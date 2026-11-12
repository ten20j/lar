#!/usr/bin/env python3
"""Rebuilds the published-vector fixtures in this directory (card CK).

Usage: python3 -I extract_fixtures.py RFC4493_TXT RFC3610_TXT NIST_CTR_DRBG_RSP OUT_DIR

Inputs (fetched, not recalled from memory):
  RFC4493_TXT      https://www.rfc-editor.org/rfc/rfc4493.txt   section 4
  RFC3610_TXT      https://www.rfc-editor.org/rfc/rfc3610.txt   section 8
  NIST_CTR_DRBG_RSP  packages/core/src/security/ctr_drbg.test.vectors.txt in
                   github.com/zwave-js/zwave-js (MIT). It is a copy of NIST CAVP's CTR_DRBG.rsp
                   from the DRBG test vectors; NIST's own zip was not downloadable on 2026-11-11
                   (404 at csrc.nist.gov), so this copy is the source.
The script only reformats; it does not compute any expected value.
"""
import re
import sys


def hexbytes(s):
    return re.sub(r"[^0-9A-Fa-f]", "", s).lower()


def rfc4493(text, out):
    start = text.index("4.  Test Vectors")
    body = text[start:]
    key = hexbytes(re.search(r"K\s+((?:[0-9a-f]{8} ?){4})", body).group(1))
    full = {
        0: "",
        16: "6bc1bee22e409f96e93d7e117393172a",
        40: "6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e5130c81c46a35ce411",
        64: "6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e5130c81c46a35ce411"
        "e5fbc1191a0a52eff69f2445df4f9b17ad2b417be66c3710",
    }
    lines = ["# RFC 4493 section 4 (AES-CMAC test vectors), https://www.rfc-editor.org/rfc/rfc4493.txt",
             "# Fields: key, message, mac (hex)."]
    for m in re.finditer(
        r"Example \d: len = (\d+)\s+M\s+(.*?)AES-CMAC\s+((?:[0-9a-f]{8} ?){4})", body, re.S
    ):
        n = int(m.group(1))
        msg = "" if "<empty" in m.group(2) else hexbytes(m.group(2))
        assert len(msg) == 2 * n, (n, len(msg))
        assert msg == full[n]
        lines.append(f"{key} {msg or '-'} {hexbytes(m.group(3))}")
    open(out + "/rfc4493.txt", "w").write("\n".join(lines) + "\n")


def rfc3610(text, out):
    start = text.index("8.  Test Vectors")
    end = text.index("9.  Acknowledgements") if "9.  Acknowledgements" in text else len(text)
    body = text[start:end]
    lines = ["# RFC 3610 section 8, packet vectors #1-#6 (13-byte nonce, 8-byte tag),",
             "# https://www.rfc-editor.org/rfc/rfc3610.txt",
             "# Fields: key, nonce, header length, packet (header || plain), output (header || cipher || tag)."]
    parts = re.split(r"=+ Packet Vector #(\d+) =+", body)
    for i in range(1, len(parts), 2):
        num = int(parts[i])
        if num > 6:
            break
        v = parts[i + 1]
        key = hexbytes(re.search(r"AES Key =(.*)", v).group(1))
        nonce = hexbytes(re.search(r"Nonce =(.*)", v).group(1))
        hdr = int(re.search(r"Input with (\d+) cleartext", v).group(1))
        inp = re.search(r"Input with \d+ cleartext header octets\]\n(.*?)CBC IV in", v, re.S).group(1)
        outp = re.search(r"Authenticated and Encrypted Output\]\n(.*?)(?:\n\s*\n|\Z)", v, re.S).group(1)
        lines.append(f"{key} {nonce} {hdr} {hexbytes(inp)} {hexbytes(outp)}")
    open(out + "/rfc3610.txt", "w").write("\n".join(lines) + "\n")


def drbg(text, out):
    # Section "AES-128 no df", prediction resistance off, 256-bit personalization string,
    # no additional input. The 3rd header block of the first group in the file.
    blocks = text.split("\n\n")
    lines = ["# NIST CAVP CTR_DRBG.rsp, [AES-128 no df] [PredictionResistance = False]",
             "# [EntropyInputLen = 256] [PersonalizationStringLen = 256] [AdditionalInputLen = 0]",
             "# [ReturnedBitsLen = 512]. Copy from zwave-js/zwave-js (MIT),",
             "# packages/core/src/security/ctr_drbg.test.vectors.txt.",
             "# CAVP procedure: instantiate, reseed, generate, generate; the 2nd output is ReturnedBits.",
             "# Fields: count, entropy, personalization, entropy_reseed, returned_bits (hex)."]
    header = None
    taken = 0
    for blk in blocks:
        if blk.startswith("[AES-128 no df]"):
            header = blk
            continue
        if (
            header is None
            or "PersonalizationStringLen = 256" not in header
            or "AdditionalInputLen = 0" not in header
            or "PredictionResistance = False" not in header
        ):
            continue
        m = re.match(r"COUNT = (\d+)", blk)
        if not m:
            continue
        f = dict(re.findall(r"^(\w+) = ?(.*)$", blk, re.M))
        lines.append(
            f"{m.group(1)} {f['EntropyInput']} {f['PersonalizationString']} "
            f"{f['EntropyInputReseed']} {f['ReturnedBits']}"
        )
        taken += 1
        if taken == 5:
            break
    open(out + "/ctr_drbg.txt", "w").write("\n".join(lines) + "\n")


if __name__ == "__main__":
    a, b, c, out = sys.argv[1:5]
    rfc4493(open(a).read(), out)
    rfc3610(open(b).read(), out)
    drbg(open(c).read(), out)
