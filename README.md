**English** | [Українська](README.uk.md) | [Русский](README.ru.md)

# radiod

[![ci](https://github.com/extoor/dab-radiod/actions/workflows/ci.yml/badge.svg)](https://github.com/extoor/dab-radiod/actions/workflows/ci.yml)
[![release](https://github.com/extoor/dab-radiod/actions/workflows/release.yml/badge.svg)](https://github.com/extoor/dab-radiod/actions/workflows/release.yml)
[![security audit](https://github.com/extoor/dab-radiod/actions/workflows/audit.yml/badge.svg)](https://github.com/extoor/dab-radiod/actions/workflows/audit.yml)
[![license: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Rust](https://img.shields.io/badge/Rust-2024-orange.svg)

A DAB+ receiver as a small service: it takes the I/Q samples of one ensemble from an RTL-SDR dongle
behind `rtl_tcp` and gives every station of it as a live stream. Everything from the samples
to the AAC frames is this crate's own code (no SDR or DAB library): ETSI EN 300 401 (DAB) and
TS 102 563 (DAB+).

## What it does

```
rtl_tcp ──I/Q 2.048 MS/s──► OFDM (mode I) ──► FIC: ensemble, stations, subchannels
                                     │
                                     └──► MSC: subchannels of the stations listened to
                                          time de-interleaving, depuncturing, Viterbi
                                          ──► DAB+ superframes: fire code, RS(120,110), AU CRC
                                          ──► LOAS/LATM frames ──► listeners (HTTP)
```

- **OFDM**: the null symbol finds the frame, the phase reference symbol gives the timing
  (the peak of the channel's impulse response) and the frequency offset in whole carriers
  (±40 kHz), the guard intervals the fine offset; differential QPSK, frequency
  de-interleaving.
- **FIC**: depuncturing, Viterbi (K = 7), energy dispersal, CRC; the ensemble's name and
  country, the services with their labels, languages, programme types and applications, the
  subchannels and their protection (FIGs 0/0, 0/1, 0/2, 0/5, 0/9, 0/13, 0/17, 1/0, 1/1). Every
  kind of group on the air is counted, also those it does not read (0.6.0).
- **MSC**: subchannels with equal error protection (profiles A and B).
- **DAB+**: superframes of five logical frames found by the fire code, Reed–Solomon corrected,
  cut into AAC access units, each checked by its CRC.
- **PAD** (0.5.0): what a station says beside its sound, from the data element its access units
  begin with: the dynamic label (in segments, EBU Latin, UCS-2 or UTF-8), the piece it names
  (DL Plus: title, artist, album), the pictures of the slideshow (MOT objects, JPEG or PNG up to
  512 KB, shown at their time). Every group has its CRC: what was lost comes with the station's
  next repeat.
- **Output**: LOAS/LATM, not ADTS: DAB+ uses 960-sample AAC frames, which an ADTS header
  cannot say. Every LOAS frame carries the AudioSpecificConfig (HE-AAC's SBR and PS signalled
  explicitly), so a listener can join at any frame. [audiocore](https://github.com/extoor/audiocore) plays it;
  FFmpeg 7.1 cannot decode SBR with 960-sample frames (it gives only the 24 kHz core).

## The service

```
radiod serve --rtl <rtl-host>:1234 --channel <channel> [--gain <dB>|auto] [options]
```

| Flag | Variable | Default | |
|---|---|---|---|
| `--rtl` | `RADIOD_RTL` | — | `host:port` of `rtl_tcp` |
| `--channel` | `RADIOD_CHANNEL` | — | a Band III channel, `5A` … `13F` |
| `--gain` | `RADIOD_GAIN` | `auto` | the tuner's gain, dB (`29.7`) or `auto` |
| `--ppm` | `RADIOD_PPM` | `0` | the crystal's correction (OFDM corrects up to ±40 kHz anyway) |
| `--listen` | `RADIOD_LISTEN` | `0.0.0.0:8090` | the stations |
| `--health` | `RADIOD_HEALTH` | `0.0.0.0:8091` | `GET /health` |
| `--linger` | `RADIOD_LINGER` | `30` | seconds the dongle is kept after the last listener left |
| `--rescan` | `RADIOD_RESCAN` | `6` | hours between refreshes of the station list while no one listens |
| `--max-listeners` | `RADIOD_MAX_LISTENERS` | `64` | listeners in all; more get 503 |
| `--log-level` | `RADIOD_LOG_LEVEL` | `info` | `debug`, `info`, `warn`, `error` |

A flag wins over its variable. `radiod --version` prints the version; the first log line has
it too. `radiod health [address:port]` checks `/health` (the image's health check: there is no
shell in it).

Images and static programs for Linux (amd64, arm64) come with every release: see "Deployment"
below.

### The API

Fields are only added: none is taken away, renamed or given another type, so an older client
goes on working with a newer radiod. `api/*.txt` lists every field with its type, a test holds
the answers to the lists, and CI refuses a list that lost a line.

- `GET /stations` — JSON: the channel, the ensemble (id, label), its stations (id as hex,
  label, `dab_plus`, kbit/s, the audio's format once it was decoded, listeners) and the
  receiver (connected, synced, SNR, frequency offset, tuner, the last error). Since 0.6.0 also the
  ensemble's `country` (ISO 3166-1), a station's `language` (ISO 639), `genre` (`code`, `name` of
  the programme type; `null` — the station names none) and `applications` beside its sound
  (`slideshow`, `spi`, … or the code), and `air`: what the ensemble carries besides — `groups`,
  each kind of FIC group (`fig`, `name`, whether radiod `read`s it), `data_services` and
  `other_subchannels`, that no station has;
- `GET /stations/<SId>.loas` — the station live (`audio/aac`, chunked): no length, no
  seeking. It starts with the last 2.4 s of the air when the station is being decoded already
  (0.3.0): the player starts at once and keeps them ahead. A listener that falls behind by
  more than ~4 s loses superframes, not the stream; a stream with no audio for 30 s ends;
- `GET /stations/<SId>.json` — how the station comes in now (0.4.0; the player's signal
  bars): `level` 0 to 5 (no sync — 0; by the SNR in steps of 3 dB from 5 dB to 17; at most 3
  when a Reed–Solomon codeword went uncorrected in the last 10 s, at most 1 when an audio
  frame was lost), `synced`, `synced_s` (since when), `snr_db`, `window_s` (10) and `errors`
  (`au` lost frames, `rs` uncorrected codewords over that window; `null` while the station is
  not being decoded). And what it says (0.5.0): `text` — `text`, one line, and where the station
  names them `title`, `artist`, `album`, `running`; `null` — nothing, or not decoded — and
  `picture`, its address beside this one, `<SId>/<hash>.png` or `.jpg`; `null` until one came whole
  (a station repeats it for up to a minute); the last one is kept an hour after the last listener;
- `GET /stations/<SId>/<hash>.png` — that picture; one gone by — 404;
- `GET /health` on its own address — 200 while the service runs (a missing dongle shows in
  `/stations`, it is no reason to restart).

It is meant for the site's application inside the cluster, not for visitors: there is no
authentication; a network policy decides who reaches it.

### Resources

The dongle is connected only while it is needed: a station has a listener, or the station list
is due (at the start, then every `--rescan` hours). A scan has the stations
in about a second and stays for 15 s (the programme types come once in some ten); then, with no
listeners, the dongle is let go: an idle service takes no CPU, and `rtl_tcp` (one client at a
time) is free for other programs. While connected, the whole ensemble is demodulated and its
FIC read, but only the subchannels of the stations listened to are decoded. Measured on the
x86 development server, the dongle stand-in replaying a recording in real time: idle 0% CPU,
one station 14% of a core, three 21%; 7.5 MB of memory.

When `rtl_tcp` closes the connection or sends nothing for 5 s, the receiver connects again
while it is still needed: after 1 s, then twice as long each time up to 30 s (a session that
got as far as the dongle starts over at 1 s). A lost sync is logged once (with the timing
peak that lost it), then once a minute while there is none; the demodulator always takes the
next samples (0.4.1: before that, a sync lost right after a false start could keep it on the
same samples for good — a core busy, the dongle's bytes no longer read, `rtl_tcp` queuing
them until its memory ran out). When the receiver reads slower than `rtl_tcp` sends (below
97% over 10 s: the CPU cannot keep up, `rtl_tcp` queues the rest), the log says so once a
minute.

### Something new on the air

A broadcaster may begin to send what radiod does not read yet: a programme guide, announcements,
other frequencies, a data service. The first time it comes, the log says so in a line, and
`/stations` lists it under `air` with `"read": false`. `radiod scan` counts the groups of a
recording.

### Security

`rtl_tcp` has no authentication: keep it on the local network and let only this service's
node reach it (a network policy in the cluster, a firewall at the dongle's host).

## Which channel: a sweep

```
radiod sweep --rtl <host:port> [--gain <dB|auto>] [--ppm <n>] [--channels 5A,11D,…]
```

Tunes the 41 channels of Band III in turn (or those given) and prints a line each: the level
(dB below full scale), the share of overloaded samples (above 0 — lower the gain), and where a
DAB signal syncs, its SNR, frequency offset, the ensemble and its stations. A channel without
DAB takes 2.8 s, one with an ensemble until its list is complete (about a second, at most
10 s): all of them in about two minutes. It needs the dongle to itself: rtl_tcp takes one
client, so not while `radiod serve` holds it.

## Offline

```
radiod scan <file.iq>          # the ensemble, its services, every kind of group, sync
radiod dump <file.iq> <dir>    # every DAB+ service as <dir>/<SId>.loas, its texts
                               # and pictures (<SId>.<n>.png), with statistics
```

The recording: unsigned 8-bit I/Q at 2.048 MS/s, as `rtl_sdr -s 2048000` writes it.

## Deployment

The image: `ghcr.io/extoor/dab-radiod:<version>` (linux/amd64, linux/arm64) — distroless, UID
65532, no writable root file system, no capabilities. A version is built once and never
overwritten; a fix of the base image is a new patch version. Without Kubernetes:

```sh
docker run -d --name radiod --read-only --cap-drop ALL --security-opt no-new-privileges \
  --memory 64m --pids-limit 64 -p 127.0.0.1:8090:8090 \
  ghcr.io/extoor/dab-radiod:<version> serve --rtl <rtl-host>:1234 --channel <channel>
```

In Kubernetes — the Helm chart `deploy/helm/radiod`; the examples for Argo CD and its Image Updater
are in `deploy/argocd/`:

```yaml
rtl: 192.0.2.10:1234      # rtl_tcp; a host name needs rtlCidr as well
channel: 11D              # the ensemble's Band III channel
gain: "29.7"              # dB, or auto
avoidNodes: |             # nodes that cannot reach the dongle's network
  <node-1>
clients:                  # who may listen: namespace → the labels of its pods
  podcasts: { app.kubernetes.io/name: podcast-site, app.kubernetes.io/component: app }
```

- `rtl_tcp` takes one client at a time: one replica, one release, however many clients it has.
- Pod Security "restricted"; the network policies let radiod reach only `rtl_tcp`, and only the
  `clients` reach it (port 8090). Close the dongle's port on its host to everyone but the nodes
  radiod may run on.
- Its clients: [Quasar Radio](https://github.com/extoor/podcast-site) (`app.live` of its chart)
  shows the stations as a section and passes the streams on to its listeners. Mind the
  rebroadcast rights: keep such a section closed.

## Releases

`VERSION`, `Cargo.toml`, the top of `CHANGELOG.md` and the chart's `appVersion` are one version
(`tools/versions.sh`). A tag `v<version>` on `main` builds the image, the archives and
`SHA256SUMS` (GoReleaser); each has an attestation:

```sh
gh attestation verify oci://ghcr.io/extoor/dab-radiod:<version> -R extoor/dab-radiod
```

By hand: `tools/build.sh` (Rust alone, no C compiler), `tools/chart.sh` (the chart's checks), and
a dongle's stand-in that plays a recording: `tools/rtl-replay.py <file.iq>`.

## Checks

- unit tests: FFT, Viterbi with errors and erasures, Reed–Solomon up to 5 errors,
  puncturing tables, PRBS, the rtl_tcp client against a stand-in server, the settings; the
  demodulator on silence and on noise with a dip as long as a null symbol (no frame, and it
  always comes back for more samples);
- `RADIOD_IQ=<file.iq> cargo test --release --test sweep` — the sweep against a
  stand-in rtl_tcp: noise on the other channels (its level as computed, no false sync), the
  recording on its channel (the whole ensemble); against it in real time all 41 channels took
  1 min 53 s, 6% of a core;
- `RADIOD_IQ=<file.iq> cargo test --test iq` — a real recording fed in pieces of
  odd lengths, as the network gives them: the same frames and FIC as in whole pieces;
- the FIC's groups as a real ensemble sends them, data services and another ensemble's groups
  among them, cut and random ones; the codes against the tables of ETSI TS 101 756;
- on two recordings of a real ensemble (60 s each): every frame synced, no FIB with a bad CRC,
  495–496 superframes of each station a minute (from the first after the start), no access
  unit with a bad CRC (protection EEP 3-A on the air; the others by the standard's tables); the audio checked
  with faad2 and with audiocore (the same frames in LOAS and in MP4 decode bit for bit alike).
