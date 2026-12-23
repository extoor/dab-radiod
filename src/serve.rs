//! `radiod serve`: the receiver (`hub::run`) and the HTTP side.
//!
//! - `GET /stations` — the ensemble, its stations (id, label, bit rate, the audio's format
//!   once decoded, listeners) and the receiver's state, JSON;
//! - `GET /stations/<SId>.loas` — a station live: LOAS frames of HE-AAC as they come off the
//!   air (no length, no seeking), until the listener goes or no audio comes for `IDLE`;
//! - `GET /stations/<SId>.json` — how it comes in and what it says now (its text, its
//!   picture's address), `GET /stations/<SId>/<name>` — the picture;
//! - `GET /health` on its own address — 200 while the service runs (whether the dongle is
//!   there or not: its absence is in `/stations`, not a reason to restart the pod).
//!
//! It serves the site's application inside the cluster, not visitors: no authentication of
//! its own, the network policy decides who reaches it.

use crate::args::Args;
use axum::Router;
use axum::body::Body;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use bytes::Bytes;
use radiod::codes;
use radiod::hub::{self, Hub, Reception, Refused, Snapshot};
use serde_json::{Value, json};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::broadcast::error::RecvError;

/// A stream with no audio this long ends (the dongle gone, no signal).
const IDLE: Duration = Duration::from_secs(30);

pub fn run(args: Args) -> anyhow::Result<()> {
    let hub = Arc::new(Hub::new(args.hub.clone()).map_err(anyhow::Error::msg)?);
    qlog::info!(
        "radiod {}: rtl_tcp {}, канал {}, слушает {}, проверки {}, журнал {}",
        env!("CARGO_PKG_VERSION"),
        args.hub.rtl,
        args.hub.channel.to_ascii_uppercase(),
        args.listen,
        args.health,
        format!("{:?}", args.level).to_lowercase()
    );
    {
        let hub = hub.clone();
        std::thread::Builder::new()
            .name("receiver".into())
            .spawn(move || hub::run(hub))?;
    }
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    rt.block_on(serve(hub, args))
}

async fn serve(hub: Arc<Hub>, args: Args) -> anyhow::Result<()> {
    let app = Router::new()
        .route("/stations", get(stations))
        .route("/stations/{file}", get(station))
        .route("/stations/{id}/{name}", get(picture))
        .with_state(hub);
    let health = Router::new().route("/health", get(|| async { "ok" }));
    let listener = tokio::net::TcpListener::bind(&args.listen)
        .await
        .map_err(|e| anyhow::anyhow!("не слушается {}: {e}", args.listen))?;
    let checks = tokio::net::TcpListener::bind(&args.health)
        .await
        .map_err(|e| anyhow::anyhow!("не слушается {}: {e}", args.health))?;
    let main = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(stop());
    let probes = axum::serve(checks, health).with_graceful_shutdown(stop());
    tokio::try_join!(main.into_future(), probes.into_future())?;
    qlog::info!("radiod: остановлен");
    Ok(())
}

/// SIGTERM (Kubernetes) or Ctrl+C.
async fn stop() {
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending().await,
        }
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term => {}
    }
}

/// An answer of this moment.
fn json_now(body: Value) -> Response {
    let mut res = axum::Json(body).into_response();
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

async fn stations(State(hub): State<Arc<Hub>>) -> Response {
    json_now(stations_json(&hub.snapshot()))
}

fn stations_json(s: &Snapshot) -> Value {
    let stations: Vec<_> = s
        .stations
        .iter()
        .map(|(id, st, listeners)| {
            json!({
                "id": format!("{id:04X}"),
                "label": st.label,
                "dab_plus": st.dab_plus,
                "kbps": st.kbps,
                "format": st.format.map(|f| json!({
                    "rate": f.rate(),
                    "sbr": f.sbr,
                    "ps": f.ps,
                    "stereo": f.stereo || f.ps,
                    "text": hub::describe(&f),
                })),
                "listeners": listeners,
                "language": st.language,
                "genre": st.programme.and_then(|code| {
                    codes::programme(code).map(|name| json!({ "code": code, "name": name }))
                }),
                "applications": st
                    .applications
                    .iter()
                    .map(|&a| codes::application(a).map_or_else(|| format!("{a:#05x}"), str::to_owned))
                    .collect::<Vec<_>>(),
            })
        })
        .collect();
    let r = &s.receiver;
    let b = &s.beside;
    json!({
        "channel": s.channel,
        "ensemble": {
            "id": s.ensemble_id.map(|i| format!("{i:04X}")),
            "label": s.ensemble_label,
            "country": s.country,
        },
        // what is on the air besides the stations: each kind of FIC group, and whether radiod
        // reads it
        "air": {
            "groups": b.groups.iter().map(|k| {
                let (name, read) = k.what();
                json!({ "fig": k.to_string(), "name": name, "read": read })
            }).collect::<Vec<_>>(),
            "data_services": b.data_services.iter().map(|i| format!("{i:04X}")).collect::<Vec<_>>(),
            "other_subchannels": b.subchannels,
        },
        "stations": stations,
        "receiver": {
            "connected": r.connected,
            "synced": r.synced,
            "snr_db": (f64::from(r.snr_db) * 10.0).round() / 10.0,
            "offset_hz": r.offset_hz.round(),
            "tuner": r.tuner,
            "error": r.error,
        },
    })
}

/// The station id of `<SId><ext>`: four or eight hex digits.
fn station_id(file: &str, ext: &str) -> Option<u32> {
    let hex = file.strip_suffix(ext)?;
    (matches!(hex.len(), 4 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(hex, 16).ok())
        .flatten()
}

/// `<SId>.json`: how the station comes in now — the bars of a signal indicator (`level`, 0
/// to 5), the sync, the SNR and the station's errors over the last seconds (`errors`: none
/// when it is not being decoded) — and what it says: its text, its picture's address.
fn reception(hub: &Hub, id: u32) -> Response {
    let Some(r) = hub.reception(id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    json_now(reception_json(id, &r))
}

fn reception_json(id: u32, r: &Reception) -> Value {
    json!({
        "level": r.level,
        "synced": r.synced,
        "synced_s": r.synced_for.map(|d| d.as_secs()),
        "snr_db": (f64::from(r.snr_db) * 10.0).round() / 10.0,
        "window_s": hub::WINDOW,
        "errors": r.errors.map(|(au, rs)| json!({ "au": au, "rs": rs })),
        "text": r.text.as_ref().map(|t| json!({
            "text": t.text,
            "title": t.title,
            "artist": t.artist,
            "album": t.album,
            "running": t.running,
        })),
        // beside this address
        "picture": r.picture.as_ref().map(|p| format!("{id:04X}/{p}")),
    })
}

/// `<SId>/<name>`: the picture the station shows now, by the name its `.json` gave; of any
/// other name (gone by, or never there) — 404.
async fn picture(
    State(hub): State<Arc<Hub>>,
    Path((id, name)): Path<(String, String)>,
) -> Response {
    let Some(slide) = station_id(&id, "").and_then(|id| hub.picture(id, &name)) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mime = HeaderValue::from_static(slide.kind.mime());
    let mut res = slide.data.into_response();
    res.headers_mut().insert(header::CONTENT_TYPE, mime);
    res
}

/// Says when a listener goes: how long, how much.
struct Listener {
    id: u32,
    who: String,
    started: Instant,
    bytes: AtomicU64,
}

impl Drop for Listener {
    fn drop(&mut self) {
        qlog::info!(
            "станция {:04X}: слушатель {} ушёл через {} с, {} КБ",
            self.id,
            self.who,
            self.started.elapsed().as_secs(),
            self.bytes.load(Ordering::Relaxed) >> 10
        );
    }
}

async fn station(
    State(hub): State<Arc<Hub>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(file): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Some(id) = station_id(&file, ".json") {
        return reception(&hub, id);
    }
    let Some(id) = station_id(&file, ".loas") else {
        return StatusCode::NOT_FOUND.into_response();
    };
    // the visitor's address as the proxy in front says it, else the peer's (only for the log)
    let who = headers
        .get("x-real-ip")
        .and_then(|v| v.to_str().ok())
        .filter(|v| v.len() <= 64 && v.parse::<std::net::IpAddr>().is_ok())
        .map_or_else(|| peer.ip().to_string(), str::to_owned);
    let (recent, rx) = match hub.listen(id) {
        Ok(r) => r,
        Err(Refused::Unknown) => return StatusCode::NOT_FOUND.into_response(),
        Err(Refused::Full) => {
            qlog::warn!(
                "станция {id:04X}: слушатель {who} не принят: слушателей уже {}",
                hub.settings.max_listeners
            );
            let mut r = StatusCode::SERVICE_UNAVAILABLE.into_response();
            r.headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("30"));
            return r;
        }
    };
    qlog::info!("станция {id:04X}: слушатель {who}");
    let listener = Listener {
        id,
        who,
        started: Instant::now(),
        bytes: AtomicU64::new(0),
    };
    // the air of the last seconds first: its player starts at once, with them ahead
    let head = futures_util::stream::iter(recent.into_iter().map(Ok::<Bytes, Infallible>));
    let live = futures_util::stream::unfold((rx, listener), |(mut rx, l)| async move {
        loop {
            match tokio::time::timeout(IDLE, rx.recv()).await {
                Ok(Ok(b)) => {
                    l.bytes.fetch_add(b.len() as u64, Ordering::Relaxed);
                    return Some((Ok::<Bytes, Infallible>(b), (rx, l)));
                }
                Ok(Err(RecvError::Lagged(n))) => {
                    qlog::warn!(
                        "станция {:04X}: слушатель {} отстал, пропущено суперкадров {n}",
                        l.id,
                        l.who
                    );
                }
                Ok(Err(RecvError::Closed)) => return None,
                Err(_) => {
                    qlog::warn!(
                        "станция {:04X}: {} с без звука, поток слушателя {} закрыт",
                        l.id,
                        IDLE.as_secs(),
                        l.who
                    );
                    return None;
                }
            }
        }
    });
    let mut res = Body::from_stream(futures_util::StreamExt::chain(head, live)).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("audio/aac"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every value's address in `v`: `stations[].format.rate`.
    fn addresses(v: &Value, at: &str, out: &mut std::collections::BTreeSet<String>) {
        match v {
            Value::Object(o) => {
                for (k, v) in o {
                    let at = if at.is_empty() {
                        k.clone()
                    } else {
                        format!("{at}.{k}")
                    };
                    addresses(v, &at, out);
                }
            }
            Value::Array(a) => {
                out.insert(format!("{at}[]"));
                for v in a {
                    addresses(v, &format!("{at}[]"), out);
                }
            }
            v => {
                let kind = match v {
                    Value::String(_) => "string",
                    Value::Number(_) => "number",
                    Value::Bool(_) => "bool",
                    _ => "null",
                };
                out.insert(format!("{at}: {kind}"));
            }
        }
    }

    /// The API's promise (README, "The API"): a field once given stays, by its name and type.
    /// `api/*.txt` lists them; a new field is a line more, no line ever goes or changes.
    #[test]
    fn the_api_only_grows() {
        let format = radiod::dabplus::Format {
            dac_48k: true,
            sbr: true,
            ps: false,
            stereo: true,
        };
        let station = hub::Station {
            label: Some("A".into()),
            kbps: Some(64),
            dab_plus: true,
            format: Some(format),
            language: Some("uk"),
            programme: Some(26),
            applications: vec![2, 0x7ff],
        };
        let mut beside = hub::Beside::default();
        beside.groups.insert(radiod::fic::Kind {
            fig: 0,
            extension: 18,
            data: false,
            other: false,
        });
        beside.data_services.insert(0xe410_0001);
        beside.subchannels.insert(30);
        let all = Snapshot {
            channel: "11D".into(),
            ensemble_id: Some(0x6200),
            ensemble_label: Some("E".into()),
            country: Some("UA"),
            beside,
            stations: vec![(0x6006, station, 1)],
            receiver: hub::Receiver {
                tuner: Some("R828D"),
                error: Some("e".into()),
                ..Default::default()
            },
        };
        let text = radiod::pad::Text {
            text: "t".into(),
            title: Some("t".into()),
            artist: Some("a".into()),
            album: Some("b".into()),
            running: Some(true),
        };
        let reception = Reception {
            synced: true,
            snr_db: 15.0,
            synced_for: Some(Duration::from_secs(1)),
            errors: Some((0, 0)),
            level: 4,
            text: Some(text),
            picture: Some("0.png".into()),
        };
        let v = stations_json(&all);
        assert_eq!(v["stations"][0]["genre"]["name"], "National Music");
        assert_eq!(
            v["stations"][0]["applications"],
            json!(["slideshow", "0x7ff"])
        );
        assert_eq!(v["air"]["groups"][0]["read"], false);
        for (what, v, promised) in [
            ("stations", v, include_str!("../api/stations.txt")),
            (
                "station",
                reception_json(0x6006, &reception),
                include_str!("../api/station.txt"),
            ),
        ] {
            let mut given = Default::default();
            addresses(&v, "", &mut given);
            let promised = promised.lines().map(str::to_owned).collect();
            assert_eq!(given, promised, "api/{what}.txt");
        }
    }

    #[test]
    fn station_ids() {
        assert_eq!(station_id("6007.loas", ".loas"), Some(0x6007));
        assert_eq!(station_id("e1c0ffee.loas", ".loas"), Some(0xE1C0_FFEE));
        for bad in [
            "6007",
            "607.loas",
            "+607.loas",
            "../6007.loas",
            "60070.loas",
            "zzzz.loas",
        ] {
            assert_eq!(station_id(bad, ".loas"), None, "{bad}");
        }
        assert_eq!(station_id("6007.json", ".json"), Some(0x6007));
        for bad in ["6007.loas", "6007.json.loas", "607.json"] {
            assert_eq!(station_id(bad, ".json"), None, "{bad}");
        }
    }
}
