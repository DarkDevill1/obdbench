#!/usr/bin/env python3
"""An ELM327 adapter on a pseudo-terminal, for working on obdbench without a car.

It opens a pty pair, prints the slave path on stdout, then answers commands the
way a 2006 petrol car with two stored codes answers them. The Rust test suite
has its own copy of this behaviour written in Rust; this script exists so a
person can drive the real binary by hand.

    python3 scripts/emulate.py &
    ./target/release/obdbench info --port /dev/pts/7
"""
import os
import sys
import tty

VIN = "1HGBH41JXMN109186"

REPLIES = {
    "ATZ": "\r\rELM327 v1.5\r\r>",
    "ATE0": "OK\r\r>",
    "ATL0": "OK\r\r>",
    "ATS0": "OK\r\r>",
    "ATH0": "OK\r\r>",
    "ATSP0": "OK\r\r>",
    "ATI": "ELM327 v1.5\r\r>",
    "ATDPN": "A6\r\r>",
    "ATRV": "12.6V\r\r>",
    "0100": "SEARCHING...\r41 00 BE 3E B8 13\r\r>",
    "0902": "SEARCHING...\r014\r" + "\r".join(
        "%d: 49 02 %02X %s" % (index, index + 1, " ".join("%02X" % ord(c) for c in VIN[index * 4:(index + 1) * 4]))
        for index in range(5)
    ) + "\r\r>",
    "03": "43 01 33 03 01 00 00 00\r\r>",
    "07": "47 01 71 00 00 00 00 00\r\r>",
    "0A": "NO DATA\r\r>",
    "0101": "41 01 83 00 65 05\r\r>",
    "0104": "41 04 66\r\r>",
    "0105": "41 05 5A\r\r>",
    "010C": "41 0C 1A F8\r\r>",
    "010D": "41 0D 32\r\r>",
    "0111": "41 11 40\r\r>",
    "0142": "41 42 30 39\r\r>",
    "012F": "NO DATA\r\r>",
    "04": "44\r\r>",
}


def main():
    master, slave = os.openpty()
    tty.setraw(master)
    path = os.ttyname(slave)
    print(path, flush=True)
    pending = b""
    while True:
        try:
            chunk = os.read(master, 256)
        except OSError:
            return
        if not chunk:
            return
        pending += chunk
        while b"\r" in pending:
            line, pending = pending.split(b"\r", 1)
            command = line.decode("ascii", "replace").strip()
            if not command:
                continue
            os.write(master, REPLIES.get(command, "?\r\r>").encode("ascii"))


if __name__ == "__main__":
    main()
