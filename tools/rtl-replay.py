#!/usr/bin/env python3
"""A stand-in rtl_tcp for development: a recording of IQ samples instead of the dongle.

Greets as rtl_tcp does (an R828D tuner), prints the commands the client sends and plays
the recording in a loop at its real rate (2.048 MS/s, 8-bit I and Q), one client at a time,
as rtl_tcp. It listens on 127.0.0.1 only. Not for production.

    python3 -I tools/rtl-replay.py <recording.iq> [port, default 1234]
    cargo run --release -- serve --rtl 127.0.0.1:1234 --channel <channel>

The recording is one radiod can read (`radiod scan <recording.iq>`): rtl_sdr's output at
the ensemble's frequency and 2.048 MS/s. The tuning commands are only printed: the
recording is the one channel it holds.
"""
import socket
import sys
import threading
import time

RATE = 2_048_000 * 2          # bytes a second: 2.048 MS/s of I and Q bytes
TUNER_R828D = 6               # rtl_tcp's tuner type in its greeting
GAINS = 29                    # the number of gain steps it tells
PIECE = 16384 + 1             # odd on purpose: the client gets pieces of any size


def commands(conn):
    """The client's commands (one byte, a big-endian u32), printed until it closes."""
    try:
        while True:
            b = conn.recv(5)
            if len(b) < 5:
                return
            print(f"команда {b[0]}: {int.from_bytes(b[1:5], 'big')}", flush=True)
    except OSError:
        pass


def serve(path, conn):
    """The recording to one client at its real rate, again from its start at its end."""
    conn.sendall(b"RTL0" + TUNER_R828D.to_bytes(4, "big") + GAINS.to_bytes(4, "big"))
    threading.Thread(target=commands, args=(conn,), daemon=True).start()
    start, sent = time.monotonic(), 0
    with open(path, "rb") as f:
        while True:
            piece = f.read(PIECE)
            if not piece:
                f.seek(0)
                continue
            conn.sendall(piece)
            sent += len(piece)
            ahead = sent / RATE - (time.monotonic() - start)
            if ahead > 0:
                time.sleep(ahead)


def main():
    if len(sys.argv) not in (2, 3):
        sys.exit("использование: rtl-replay.py <запись.iq> [порт]")
    path, port = sys.argv[1], int(sys.argv[2]) if len(sys.argv) == 3 else 1234
    open(path, "rb").close()  # a missing file: an error now, not at the first client
    srv = socket.socket()
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind(("127.0.0.1", port))
    srv.listen(1)
    print(f"rtl_tcp-заглушка: 127.0.0.1:{port}, запись {path}", flush=True)
    while True:
        conn, peer = srv.accept()
        print(f"клиент {peer[0]}:{peer[1]}", flush=True)
        try:
            serve(path, conn)
        except OSError:
            print("клиент ушёл", flush=True)
        finally:
            conn.close()


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        pass
