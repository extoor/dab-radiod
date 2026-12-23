//! `radiod serve`'s settings: each a flag (`--rtl host:port` or `--rtl=host:port`) or an
//! environment variable (`RADIOD_RTL`); a flag wins.

use radiod::channels::BAND_III;
use radiod::hub::Settings;
use radiod::rtl::Gain;
use std::time::Duration;

pub const USAGE: &str = "\
использование: radiod serve --rtl <хост:порт> --channel <канал> [ключи]
  --rtl <хост:порт>       rtl_tcp (RADIOD_RTL)
  --channel <канал>       канал Band III: 5A … 13F (RADIOD_CHANNEL)
  --gain <дБ|auto>        усиление тюнера, по умолчанию auto (RADIOD_GAIN)
  --ppm <n>               поправка кварца, ppm, по умолчанию 0 (RADIOD_PPM)
  --listen <адрес:порт>   станции, по умолчанию 0.0.0.0:8090 (RADIOD_LISTEN)
  --health <адрес:порт>   проверка /health, по умолчанию 0.0.0.0:8091 (RADIOD_HEALTH)
  --linger <с>            держать приёмник после ухода слушателей, по умолчанию 30 (RADIOD_LINGER)
  --rescan <ч>            обновлять список станций без слушателей, по умолчанию 6 (RADIOD_RESCAN)
  --max-listeners <n>     слушателей всего, по умолчанию 64 (RADIOD_MAX_LISTENERS)
  --log-level <уровень>   debug, info, warn, error; по умолчанию info (RADIOD_LOG_LEVEL)
radiod sweep --rtl <хост:порт> [--gain <дБ|auto>] [--ppm <n>] [--channels 5A,11D,…]
                          — обход каналов Band III: уровень, синхронизация, мультиплексы и станции
                          (брелок нужен целиком: не вместе с serve)
radiod health [адрес:порт]  — проверка /health (по умолчанию 127.0.0.1:8091), код выхода
radiod scan <файл.iq> | radiod dump <файл.iq> <папка>  — разбор записи (u8 I/Q, 2,048 MS/s)
radiod --version";

pub struct Args {
    pub hub: Settings,
    pub listen: String,
    pub health: String,
    pub level: qlog::Level,
}

/// `radiod sweep`'s settings.
pub struct Sweep {
    pub rtl: String,
    pub gain: Gain,
    pub ppm: i32,
    /// Channel names of Band III, in its order.
    pub channels: Vec<&'static str>,
}

const SERVE_KEYS: [&str; 10] = [
    "rtl",
    "channel",
    "gain",
    "ppm",
    "listen",
    "health",
    "linger",
    "rescan",
    "max-listeners",
    "log-level",
];

const SWEEP_KEYS: [&str; 4] = ["rtl", "gain", "ppm", "channels"];

/// The flags of `args` (only `keys`), each falling back to its variable in `env`: a
/// getter of a key's value (none if empty).
fn flags<'k>(
    args: &[String],
    keys: &[&'k str],
    env: impl Fn(&str) -> Option<String>,
) -> Result<impl Fn(&str) -> Option<String>, String> {
    let mut given: Vec<(&'k str, String)> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let Some(flag) = a.strip_prefix("--") else {
            return Err(format!("лишний аргумент {a:?}"));
        };
        let (key, value) = match flag.split_once('=') {
            Some((k, v)) => (k, v.to_owned()),
            None => (
                flag,
                it.next().ok_or(format!("--{flag}: нет значения"))?.clone(),
            ),
        };
        let key = keys
            .iter()
            .find(|k| **k == key)
            .ok_or(format!("неизвестный ключ --{key}"))?;
        given.push((key, value));
    }
    Ok(move |key: &str| {
        given
            .iter()
            .rev()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.clone())
            .or_else(|| {
                env(&format!(
                    "RADIOD_{}",
                    key.to_ascii_uppercase().replace('-', "_")
                ))
            })
            .filter(|v| !v.trim().is_empty())
    })
}

fn rtl(get: &impl Fn(&str) -> Option<String>) -> Result<String, String> {
    get("rtl").ok_or_else(|| "не задан rtl_tcp: --rtl или RADIOD_RTL".into())
}

fn gain(get: &impl Fn(&str) -> Option<String>) -> Result<Gain, String> {
    get("gain").map_or(Ok(Gain::Auto), |v| v.parse())
}

fn ppm(get: &impl Fn(&str) -> Option<String>) -> Result<i32, String> {
    get("ppm").map_or(Ok(0), |v| {
        v.trim()
            .parse::<i32>()
            .ok()
            .filter(|p| p.abs() <= 1000)
            .ok_or(format!("--ppm: не число от -1000 до 1000: {v:?}"))
    })
}

/// `radiod serve`'s settings from `args` (after `serve`) and `env` (a variable's value by
/// its name).
pub fn parse(args: &[String], env: impl Fn(&str) -> Option<String>) -> Result<Args, String> {
    let get = flags(args, &SERVE_KEYS, env)?;
    let number = |key: &str, default: u64| -> Result<u64, String> {
        get(key).map_or(Ok(default), |v| {
            v.trim()
                .parse()
                .map_err(|_| format!("--{key}: не число: {v:?}"))
        })
    };
    let hub = Settings {
        rtl: rtl(&get)?,
        channel: get("channel").ok_or("не задан канал: --channel или RADIOD_CHANNEL")?,
        gain: gain(&get)?,
        ppm: ppm(&get)?,
        linger: Duration::from_secs(number("linger", 30)?),
        rescan: Duration::from_secs(number("rescan", 6)?.max(1) * 3600),
        max_listeners: usize::try_from(number("max-listeners", 64)?.max(1)).unwrap_or(64),
    };
    if radiod::channels::frequency(&hub.channel).is_none() {
        return Err(format!(
            "канал {:?}: нет в Band III (5A … 13F)",
            hub.channel
        ));
    }
    Ok(Args {
        hub,
        listen: get("listen").unwrap_or_else(|| "0.0.0.0:8090".into()),
        health: get("health").unwrap_or_else(|| "0.0.0.0:8091".into()),
        level: get("log-level").map_or(Ok(qlog::Level::Info), |v| v.parse())?,
    })
}

/// `radiod sweep`'s settings; `--channels 5A,11D,12C` (or `RADIOD_CHANNELS`), all of Band
/// III by default.
pub fn parse_sweep(args: &[String], env: impl Fn(&str) -> Option<String>) -> Result<Sweep, String> {
    let get = flags(args, &SWEEP_KEYS, env)?;
    let channels = match get("channels") {
        None => BAND_III.iter().map(|(n, _)| *n).collect(),
        Some(list) => {
            let mut want = Vec::new();
            for c in list.split([',', ' ']).filter(|c| !c.is_empty()) {
                let name = BAND_III
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case(c))
                    .ok_or(format!("канал {c:?}: нет в Band III (5A … 13F)"))?
                    .0;
                want.push(name);
            }
            // in the band's order, each once
            BAND_III
                .iter()
                .map(|(n, _)| *n)
                .filter(|n| want.contains(n))
                .collect()
        }
    };
    Ok(Sweep {
        rtl: rtl(&get)?,
        gain: gain(&get)?,
        ppm: ppm(&get)?,
        channels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn flags_win_over_env() {
        let env = |k: &str| match k {
            "RADIOD_RTL" => Some("from-env:1234".into()),
            "RADIOD_LOG_LEVEL" => Some("debug".into()),
            "RADIOD_GAIN" => Some("29.7".into()),
            _ => None,
        };
        let a = parse(
            &args(&["--channel", "11d", "--rtl=192.0.2.1:1234", "--ppm", "-3"]),
            env,
        )
        .unwrap();
        assert_eq!(a.hub.rtl, "192.0.2.1:1234");
        assert_eq!(a.hub.gain, radiod::rtl::Gain::Tenths(297));
        assert_eq!((a.hub.ppm, a.level), (-3, qlog::Level::Debug));
        assert_eq!(
            (a.listen.as_str(), a.hub.linger.as_secs()),
            ("0.0.0.0:8090", 30)
        );
    }

    #[test]
    fn mistakes() {
        let none = |_: &str| None;
        for bad in [
            &["--channel", "11D"][..],
            &["--rtl", "x:1"],
            &["--rtl", "x:1", "--channel", "14Z"],
            &["--rtl", "x:1", "--channel", "11D", "--gain", "loud"],
            &["--rtl", "x:1", "--channel", "11D", "--bogus", "1"],
            &["--rtl", "x:1", "--channel", "11D", "--ppm"],
            &["--rtl", "x:1", "--channel", "11D", "extra"],
            &["--rtl", "x:1", "--channel", "11D", "--log-level", "loud"],
        ] {
            assert!(parse(&args(bad), none).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn sweep_channels() {
        let none = |_: &str| None;
        let all = parse_sweep(&args(&["--rtl", "x:1"]), none).unwrap();
        assert_eq!(all.channels.len(), BAND_III.len());
        let some =
            parse_sweep(&args(&["--rtl", "x:1", "--channels", "12c,11D 11d"]), none).unwrap();
        assert_eq!(some.channels, ["11D", "12C"]);
        for bad in [
            &["--channels", "11D"][..],
            &["--rtl", "x:1", "--channels", "14A"],
            &["--rtl", "x:1", "--channel", "11D"],
        ] {
            assert!(parse_sweep(&args(bad), none).is_err(), "{bad:?}");
        }
    }
}
