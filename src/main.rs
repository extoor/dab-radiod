//! radiod: a DAB+ receiver. `radiod serve` — the service (`serve.rs`): one
//! ensemble from rtl_tcp, every station a live stream; `radiod sweep` — which channels of
//! Band III carry an ensemble; `radiod scan|dump <file.iq>` — a recording read offline.

#![forbid(unsafe_code)]

// musl's malloc (the static build in the image) keeps far more than it uses
#[global_allocator]
static ALLOC: dlmalloc::GlobalDlmalloc = dlmalloc::GlobalDlmalloc;

mod args;
mod serve;

use anyhow::{Context, Result, bail};
use radiod::codes;
use radiod::dabplus::Assembler;
use radiod::fic::{Ensemble, Fic};
use radiod::msc::SubchannelDecoder;
use radiod::ofdm::Demod;
use radiod::pad::Pad;
use radiod::tables::CIF_BITS;
use std::collections::BTreeMap;
use std::io::Read;
use std::io::Write;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [v] if v == "--version" => {
            println!("radiod {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        [cmd, rest @ ..] if cmd == "serve" => {
            let a = args::parse(rest, |k| std::env::var(k).ok()).map_err(anyhow::Error::msg)?;
            qlog::set_level(a.level);
            serve::run(a)
        }
        [cmd, rest @ ..] if cmd == "sweep" => {
            sweep(args::parse_sweep(rest, |k| std::env::var(k).ok()).map_err(anyhow::Error::msg)?)
        }
        [cmd] if cmd == "health" => health("127.0.0.1:8091"),
        [cmd, addr] if cmd == "health" => health(addr),
        [cmd, file] if cmd == "scan" => scan(file),
        [cmd, file, dir] if cmd == "dump" => dump(file, dir),
        _ => bail!("{}", args::USAGE),
    }
}

/// The container's health check (no shell or curl in the image): `GET /health` at `addr`
/// must answer 200 within 3 s.
fn health(addr: &str) -> Result<()> {
    use std::net::{TcpStream, ToSocketAddrs};
    let timeout = std::time::Duration::from_secs(3);
    let to = addr
        .to_socket_addrs()?
        .next()
        .with_context(|| format!("адрес {addr} не найден"))?;
    let mut s = TcpStream::connect_timeout(&to, timeout)?;
    s.set_read_timeout(Some(timeout))?;
    s.set_write_timeout(Some(timeout))?;
    s.write_all(b"GET /health HTTP/1.0\r\nHost: localhost\r\n\r\n")?;
    let mut head = [0u8; 12];
    s.read_exact(&mut head)?;
    if &head[9..12] != b"200" {
        bail!("{addr}: ответ {}", String::from_utf8_lossy(&head));
    }
    Ok(())
}

fn scan(path: &str) -> Result<()> {
    let mut f = std::fs::File::open(path).with_context(|| format!("не открыть {path}"))?;
    let mut demod = Demod::new();
    let mut fic = Fic::new();
    let mut ensemble = Ensemble::default();
    let mut chunk = vec![0u8; 1 << 20];
    let started = std::time::Instant::now();
    loop {
        let n = f.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        demod.push(&chunk[..n], |frame| fic.frame(&frame.fic, &mut ensemble));
    }
    let s = demod.status();
    println!(
        "кадров {}, частота {:+.1} Гц, пик PRS {:.0}, SNR ~{:.1} дБ, FIB {} (с ошибкой CRC {}), {:.1} с",
        s.frames,
        s.offset_hz,
        s.peak,
        s.snr_db,
        ensemble.fibs,
        ensemble.fib_errors,
        started.elapsed().as_secs_f32()
    );
    print_ensemble(&ensemble, "");
    print_air(&ensemble);
    Ok(())
}

/// The ensemble's name and its services, each line after `indent`.
fn print_ensemble(ensemble: &Ensemble, indent: &str) {
    println!(
        "{indent}ансамбль {} {:04X?} {}",
        ensemble.label.as_deref().unwrap_or("?"),
        ensemble.id,
        ensemble.country().unwrap_or("страна ?")
    );
    for s in ensemble.services.values() {
        let sub = s.subchannel.and_then(|id| ensemble.subchannels.get(&id));
        println!(
            "{indent}  {:08X} {:16} DAB+ {:5} подканал {:?} {:?} {} кбит/с, язык {}, жанр {}, приложения {:?}",
            s.id,
            s.label.as_deref().unwrap_or("?"),
            s.dab_plus,
            s.subchannel,
            sub.map(|x| (x.start, x.size, x.protection)),
            sub.and_then(|x| x.bitrate())
                .map_or("?".into(), |b| b.to_string()),
            ensemble.language(s).unwrap_or("—"),
            s.programme.and_then(codes::programme).unwrap_or("—"),
            s.applications
                .iter()
                .map(|&a| codes::application(a).map_or_else(|| format!("{a:#05x}"), str::to_owned))
                .collect::<Vec<_>>()
        );
    }
}

/// Everything the FIC carries: each kind of its groups, how many came and whether radiod
/// reads it; the services without sound, the subchannels no station has.
fn print_air(ensemble: &Ensemble) {
    println!("в эфире, группы FIC:");
    for (kind, n) in ensemble.heard() {
        let (name, read) = kind.what();
        let read = if read {
            ""
        } else {
            "  — не читается"
        };
        println!("  FIG {:10} {n:6}  {name}{read}", kind.to_string());
    }
    for id in &ensemble.data_services {
        println!("  служба без звука {id:04X}");
    }
    for c in ensemble.other_subchannels() {
        println!(
            "  подканал {} без станции: {} CU с {}, {:?}",
            c.id, c.size, c.start, c.protection
        );
    }
}

/// `radiod sweep`: every channel asked for, a line each as it is done, the ensembles found
/// under theirs.
fn sweep(a: args::Sweep) -> Result<()> {
    let timeout = std::time::Duration::from_secs(5);
    let (mut rtl, dongle) = radiod::rtl::Rtl::connect(&a.rtl, timeout).with_context(|| {
        format!(
            "rtl_tcp {}: нет ответа (он держит одного клиента: не занят ли radiod serve?)",
            a.rtl
        )
    })?;
    println!(
        "тюнер {}, усиление {}, поправка {} ppm, каналов {} (~{} с)",
        dongle.tuner_name(),
        a.gain,
        a.ppm,
        a.channels.len(),
        a.channels.len() * 3
    );
    println!("канал  МГц       уровень  перегруз  DAB");
    let mut found = 0;
    radiod::sweep::sweep(&mut rtl, &a.channels, a.gain, a.ppm, |c| {
        let dab = if c.synced {
            format!("да, SNR ~{:.1} дБ, {:+.0} Гц", c.snr_db, c.offset_hz)
        } else {
            "—".into()
        };
        println!(
            "{:5}  {:8.3}  {:5.1} дБ  {:6.2}%  {dab}",
            c.name,
            f64::from(c.khz) / 1000.0,
            c.level_db,
            100.0 * c.clipped
        );
        if let Some(e) = &c.ensemble {
            found += 1;
            print_ensemble(e, "       ");
            if !e.complete() {
                println!("         (список неполный: FIC не досказал за 10 с)");
            }
        }
        let _ = std::io::stdout().flush();
    })?;
    println!("мультиплексов найдено: {found}");
    Ok(())
}

/// Every DAB+ service of the recording to `<dir>/<SId>.loas`.
fn dump(path: &str, dir: &str) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut f = std::fs::File::open(path).with_context(|| format!("не открыть {path}"))?;
    let mut demod = Demod::new();
    let mut fic = Fic::new();
    let mut ensemble = Ensemble::default();
    struct Out {
        label: String,
        dec: SubchannelDecoder,
        asm: Assembler,
        file: std::fs::File,
        units: u64,
        bad: u64,
        corrected: u64,
        uncorrectable: u64,
        format: Option<radiod::dabplus::Format>,
        pad: Pad,
        pictures: u32,
    }
    let mut outs: BTreeMap<u32, Out> = BTreeMap::new();
    let mut chunk = vec![0u8; 1 << 20];
    let mut error: Option<anyhow::Error> = None;
    loop {
        let n = f.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        demod.push(&chunk[..n], |frame| {
            fic.frame(&frame.fic, &mut ensemble);
            for s in ensemble.services.values() {
                if outs.contains_key(&s.id) || !s.dab_plus {
                    continue;
                }
                let Some(sub) = s.subchannel.and_then(|id| ensemble.subchannels.get(&id)) else {
                    continue;
                };
                let Some(dec) = SubchannelDecoder::new(*sub) else {
                    continue;
                };
                match std::fs::File::create(format!("{dir}/{:04X}.loas", s.id)) {
                    Ok(file) => {
                        let label = s.label.clone().unwrap_or_default();
                        outs.insert(
                            s.id,
                            Out {
                                label,
                                dec,
                                asm: Assembler::new(),
                                file,
                                units: 0,
                                bad: 0,
                                corrected: 0,
                                uncorrectable: 0,
                                format: None,
                                pad: Pad::new(),
                                pictures: 0,
                            },
                        );
                    }
                    Err(e) => error = Some(e.into()),
                }
            }
            for cif in frame.msc.as_chunks::<CIF_BITS>().0 {
                for (id, o) in &mut outs {
                    let Some(bytes) = o.dec.cif(cif) else {
                        continue;
                    };
                    let Some(sf) = o.asm.frame(bytes) else {
                        continue;
                    };
                    o.format = Some(sf.format);
                    o.bad += sf.bad_units as u64;
                    o.corrected += sf.corrected as u64;
                    o.uncorrectable += sf.uncorrectable as u64;
                    for u in &sf.units {
                        o.units += 1;
                        if let Err(e) = o.file.write_all(&radiod::latm::frame(&sf.format, u)) {
                            error = Some(e.into());
                        }
                        // every picture as it comes, whatever its time
                        let said = o.pad.unit(u, i64::MAX);
                        if said.text {
                            println!("{id:04X} текст: {:?}", o.pad.text());
                        }
                        if let Some(p) = o.pad.slide().filter(|_| said.slide) {
                            let file =
                                format!("{dir}/{id:04X}.{}.{}", o.pictures, p.kind.extension());
                            println!("{id:04X} картинка: {file}, {} Б", p.data.len());
                            o.pictures += 1;
                            if let Err(e) = std::fs::write(file, &p.data) {
                                error = Some(e.into());
                            }
                        }
                    }
                }
            }
        });
        if let Some(e) = error.take() {
            return Err(e);
        }
    }
    for (id, o) in &mut outs {
        if let Some(l) = ensemble.services.get(id).and_then(|s| s.label.clone()) {
            o.label = l;
        }
        println!(
            "{id:04X} {:16} суперкадров {} (пропущено кадров {}), AU {} (плохих {}), RS исправил {} байт, не смог {} слов, {:?}; данных: AU {}, текста {}, картинок {}, плохих {}",
            o.label,
            o.asm.superframes,
            o.asm.skipped,
            o.units,
            o.bad,
            o.corrected,
            o.uncorrectable,
            o.format,
            o.pad.stats.units,
            o.pad.stats.labels,
            o.pad.stats.objects,
            o.pad.stats.bad
        );
    }
    Ok(())
}
