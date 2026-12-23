# Changelog

Up to 0.5.0 radiod was a part of [podcast-site](https://github.com/extoor/podcast-site), the image
`ghcr.io/extoor/podcast-site/radiod`.

## 0.6.0 — 2026-12-23

- A repository, an image (`ghcr.io/extoor/dab-radiod`), a chart and releases of its own. Versions
  are tags, each built once; the static programs for Linux come as archives as well.
- `GET /stations` says more of what the FIC tells: the ensemble's `country`, each station's
  `language`, `genre` (the programme type) and `applications` beside its sound. Nothing it said
  before has changed; the list of fields (`api/*.txt`) is a promise now, held by a test.
- What else is on the air: every kind of FIC group, the data services and the subchannels no station
  has, under `air` in `/stations`, by `radiod scan`, and in the log the first time something comes
  that radiod does not read.
- A data service in the ensemble no longer counts as a station without a name: with one, the list
  of stations would never have been complete, and the receiver would have gone on scanning without
  end. Groups about another ensemble or the configuration to come are not taken for this one's.
- A station starts at once: its decoder began at the next check of every second, now with the next
  piece of the air. From an idle dongle to the first sound 0.8 s instead of 1.5, while the dongle is
  connected (a scan, another station) 0.5 s instead of 0.6 to 1.5.
- A scan stays 15 s on the channel, not one: programme types come once in some ten seconds.

## 0.5.0 — 2026-12-23

- What a station says beside its sound (PAD): its text (the dynamic label, in every character set of
  the standard), the piece it names (DL Plus), its pictures (the MOT slideshow: JPEG and PNG up to
  512 KB, one with a time of its own at that time). `GET /stations/<SId>.json` has `text` and
  `picture`, the picture is at `GET /stations/<SId>/<hash>.png` (`.jpg`), named by its bytes. Only of a
  station being decoded; its last picture is kept an hour for the next listener. No more CPU than
  before (one station: 16% of a core).
- `radiod dump` prints the texts and saves the pictures.
- Labels of the ensemble and the stations: the whole EBU Latin set (TS 101 756), not the commonest
  letters of it.

## 0.4.1 — 2026-12-21

- A sync lost right after a false start (a dip in the signal taken for the null symbol, no
  phase reference symbol after it) no longer keeps the demodulator on the same samples for
  good: it busied a core, stopped reading the dongle — `rtl_tcp` queued its bytes until it ran
  out of memory and was killed — and never saw the connection go. A lost sync now moves on
  past that frame; a dip without a phase reference symbol after it is no frame's start and
  shifts the frequency no more (in noise the shifts were random and added up).
- The log says a lost sync once, with the timing peak that lost it, then once a minute while
  there is none (it said it up to ten times a second); a receiver that reads slower than
  `rtl_tcp` sends (below 97% over 10 s) is said once a minute.
- After a session that got as far as the dongle the next try is in 1 s, not after the
  backoff of earlier failures (up to 30 s); a read a signal interrupted is read again, not a
  broken connection.

## 0.4.0 — 2026-12-21

- `GET /stations/<SId>.json`: how the station comes in now — `level` 0 to 5 for a signal
  indicator (no sync: 0; by the SNR in steps of 3 dB from 5 dB to 17; at most 3 when a
  Reed–Solomon codeword went uncorrected in the last 10 s, at most 1 when an audio frame was
  lost), `synced` and since when, `snr_db`, and the station's errors over that window (`null`
  while it is not being decoded). No access of its own: radiod is for the site's application
  only, which asks it for whoever may have the station.

## 0.3.0 — 2026-12-20

- A new listener of a station being decoded gets its last 2.4 s of the air at once, then the
  air on, without a gap or a superframe twice (both under the lock the decoder sends under):
  the player starts at once and keeps those seconds ahead, instead of waiting for them or
  playing hand to mouth. A station no one listens to keeps none.

## 0.2.0 — 2026-12-20

- `radiod sweep`: every channel of Band III (or those given with `--channels`) tuned in turn —
  the level, the share of overloaded samples, and where a DAB signal syncs its SNR, frequency
  offset, ensemble and stations; about two minutes for all 41. The library's `sweep` module, for
  the admin pages later.

## 0.1.0 — 2026-12-20

- First version: a DAB+ receiver library and an offline tool. OFDM of transmission mode I
  (null-symbol sync, timing and whole-carrier offset from the phase reference symbol, fine
  frequency from the guard intervals, differential QPSK), the FIC (depuncturing, Viterbi,
  energy dispersal, CRC; FIGs 0/0, 0/1, 0/2, 1/0, 1/1), the MSC subchannels with equal error
  protection (time de-interleaving, depuncturing, Viterbi), DAB+ superframes (fire code,
  Reed–Solomon RS(120, 110), access units with their CRC) and LOAS/LATM framing that carries
  the 960-sample frames, SBR and PS.
- `radiod scan <file.iq>` lists the ensemble's services; `radiod dump <file.iq> <dir>` writes
  every DAB+ service as `<SId>.loas`.
- `radiod serve`: the service. A client of `rtl_tcp` (greeting, tuning, gain, crystal
  correction), connected only while needed — a station has a listener, or the station list is
  due (at the start, then every `--rescan` hours) — and let go `--linger` seconds after the
  last listener; only the subchannels of stations listened to are decoded. HTTP: `/stations`
  (JSON: ensemble, stations, formats, listeners, the receiver), `/stations/<SId>.loas` (the
  station live, LOAS), `/health` on its own address; `--max-listeners`, a stream without audio
  for 30 s ends. Settings by flag or `RADIOD_*` variable, `--log-level`, `--version`.
- I/Q in pieces of any length (a network read): the odd byte waits for the next piece.
- `radiod health [address:port]`: the image's health check; dlmalloc as the allocator, as the
  site's other programs (musl's malloc of the static build keeps far more than it uses).
- The image (`docker/Dockerfile`, target `radiod`; workflow `radiod.yml`) and the chart's
  `radiod.*`: one replica, kept off `avoidNodes`, network policies app → radiod → rtl_tcp.
