#!/usr/bin/env python3
"""Writes ckdf.txt: expected values for network_keys, temp_keys and mix_entropy (card CK).

Usage: python3 -I gen_ckdf.py OUT_DIR

NOT an outside vector. No permissively licensed published vector exists for these three
functions (see the CK report), so this is a second implementation written from the S2
specification's CKDF steps with Python's `cryptography` package (OpenSSL AES-CMAC) and
no shared code with the Rust. It checks the Rust against an independent reading of the same
rules. The constants and steps follow the Z-Wave Alliance Security 2 specification
(CKDF-NetworkKey-Expand, CKDF-TempExtract, CKDF-TempExpand, CKDF-MEI-Extract/-Expand),
as also implemented by Z-Wave JS packages/core/src/crypto/operations.ts (MIT).
"""
import sys

from cryptography.hazmat.primitives.ciphers import algorithms
from cryptography.hazmat.primitives.cmac import CMAC


def cmac(key, data):
    c = CMAC(algorithms.AES(key))
    c.update(data)
    return c.finalize()


def expand(key, const, n):
    out, prev = [], b""
    for i in range(1, n + 1):
        prev = cmac(key, prev + const + bytes([i]))
        out.append(prev)
    return out


def network_keys(nk):
    t = expand(nk, b"\x55" * 15, 4)
    return t[0], t[1] + t[2], t[3]


def temp_keys(secret, including, joining):
    prk = cmac(b"\x33" * 16, secret + including + joining)
    t = expand(prk, b"\x88" * 15, 4)
    return t[0], t[1] + t[2], t[3]


def mix_entropy(sender, receiver):
    prk = cmac(b"\x26" * 16, sender + receiver)
    t1 = cmac(prk, b"\x88" * 15 + b"\x00" + b"\x88" * 15 + b"\x01")
    t2 = cmac(prk, t1 + b"\x88" * 15 + b"\x02")
    return t1 + t2


def seq(start, n):
    return bytes((start + i) & 0xFF for i in range(n))


if __name__ == "__main__":
    lines = [
        "# Expected CKDF outputs from an independent Python implementation (gen_ckdf.py).",
        "# Not an outside vector; see the header of gen_ckdf.py.",
        "# network: key -> ccm personalization mpan",
        "# temp:    shared including joining -> ccm personalization mpan",
        "# mei:     sender_ei receiver_ei -> mei",
    ]
    for start in (0x00, 0x80, 0xA5):
        k = seq(start, 16)
        c, p, m = network_keys(k)
        lines.append(f"network {k.hex()} {c.hex()} {p.hex()} {m.hex()}")
    for s in (0x00, 0x40, 0xC3):
        sh, inc, joi = seq(s, 32), seq(s + 1, 32), seq(s + 2, 32)
        c, p, m = temp_keys(sh, inc, joi)
        lines.append(f"temp {sh.hex()} {inc.hex()} {joi.hex()} {c.hex()} {p.hex()} {m.hex()}")
    for s in (0x00, 0x10, 0xF0):
        a, b = seq(s, 16), seq(s + 16, 16)
        lines.append(f"mei {a.hex()} {b.hex()} {mix_entropy(a, b).hex()}")
    open(sys.argv[1] + "/ckdf.txt", "w").write("\n".join(lines) + "\n")
