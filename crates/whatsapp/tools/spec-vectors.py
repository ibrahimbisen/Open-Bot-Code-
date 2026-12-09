"""Builds tests/fixtures/spec-vectors.json. The RFC and Noise values are parsed from the published texts; the few AES
values are written below and were checked against OpenSSL (tools/check-aes-vectors.mjs).

Download into one folder: https://www.rfc-editor.org/rfc/rfc5869.txt, rfc4231.txt, rfc7748.txt, rfc8032.txt and
https://raw.githubusercontent.com/haskell-cryptography/cacophony/master/vectors/cacophony.txt. Then:
    python3 -I tools/spec-vectors.py <folder> tests/fixtures/spec-vectors.json
    node tools/check-spec-vectors.mjs tests/fixtures/spec-vectors.json   (parse check against OpenSSL)
    node tools/check-aes-vectors.mjs                                    (the AES values written below)
"""
import json, re, sys

src, out = sys.argv[1], sys.argv[2]

def text(name):
    with open(f"{src}/{name}") as f:
        return f.read()

def strip_pages(t):
    # Drop page footers/headers so hex continuation lines stay together.
    lines = []
    for line in t.split("\n"):
        if re.match(r"^\S.*\[Page \d+\]$", line) or re.match(r"^RFC \d{4} ", line) or line.startswith("\f"):
            continue
        lines.append(line.replace("\f", ""))
    return "\n".join(lines)

def heading(t, title, start=0):
    """The offset of a section heading (at the start of a line, not the table of contents)."""
    m = re.compile(r"^" + re.escape(title) + r"\s*$", re.M).search(t, start)
    if not m:
        raise SystemExit(f"missing heading {title}")
    return m.start()

def hex_after(block, label):
    """The hex value after 'label =' (RFC 5869/4231 style), joined over continuation lines."""
    # RFC 4231 test case 3 prints "Key" without its "=".
    m = re.search(re.escape(label) + r"(?:\s*=\s*|\s{2,})(?:0x)?([0-9a-f]*)([^\n]*)\n((?:\s{10,}[0-9a-f]+[^\n]*\n)*)", block)
    if not m:
        raise SystemExit(f"missing {label}")
    first = m.group(1)
    rest = "".join(re.match(r"\s+([0-9a-f]+)", l).group(1) for l in m.group(3).splitlines() if l.strip())
    return first + rest

hkdf = []
t = strip_pages(text("rfc5869.txt"))
for n in (1, 2, 3):
    start = heading(t, f"A.{n}.  Test Case {n}")
    end = heading(t, f"A.{n+1}.  Test Case {n+1}")
    block = t[start:end]
    salt = "" if "salt = (0 octets)" in block else hex_after(block, "salt")
    info = "" if "info = (0 octets)" in block else hex_after(block, "info")
    hkdf.append({
        "name": f"RFC 5869 A.{n}",
        "ikm": hex_after(block, "IKM"),
        "salt": salt,
        "info": info,
        "length": int(re.search(r"L\s+=\s+(\d+)", block).group(1)),
        "prk": hex_after(block, "PRK"),
        "okm": hex_after(block, "OKM"),
    })

hmac = []
t = strip_pages(text("rfc4231.txt"))
sections = {1: "4.2", 2: "4.3", 3: "4.4", 4: "4.5", 6: "4.7", 7: "4.8"}
order = ["4.2", "4.3", "4.4", "4.5", "4.6", "4.7", "4.8", "5."]
for case, sec in sections.items():
    start = heading(t, f"{sec}.  Test Case {case}")
    nxt = order[order.index(sec) + 1]
    end = t.index(f"\n{nxt}", start + 10)
    block = t[start:end]
    hmac.append({
        "name": f"RFC 4231 test case {case}",
        "key": hex_after(block, "Key"),
        "data": hex_after(block, "Data"),
        "sha256": hex_after(block, "HMAC-SHA-256"),
        "sha512": hex_after(block, "HMAC-SHA-512"),
    })

def labelled(block, label):
    m = re.search(re.escape(label) + r"\s*\n((?:\s+[0-9a-f]+\s*\n)+)", block)
    if not m:
        raise SystemExit(f"missing {label}")
    return "".join(l.strip() for l in m.group(1).splitlines())

t = strip_pages(text("rfc7748.txt"))
section = t[heading(t, "5.2.  Test Vectors"):heading(t, "6.  Diffie-Hellman")]
scalars = re.findall(r"Input scalar:\s*\n\s+([0-9a-f]+)\s*\n", section)
us = re.findall(r"Input u-coordinate:\s*\n\s+([0-9a-f]+)\s*\n", section)
outs = re.findall(r"Output u-coordinate:\s*\n\s+([0-9a-f]+)\s*\n", section)
x25519 = [{"name": f"RFC 7748 5.2 vector {i+1}", "scalar": scalars[i], "u": us[i], "output": outs[i]} for i in range(2)]
iterated = re.findall(r"After (one|1,000) iterations?:\s*\n\s+([0-9a-f]+)", section)
dh = t[heading(t, "6.1.  Curve25519"):heading(t, "6.2.  Curve448")]
x25519_dh = {
    "name": "RFC 7748 6.1",
    "alicePrivate": labelled(dh, "Alice's private key, a:"),
    "alicePublic": labelled(dh, "Alice's public key, X25519(a, 9):"),
    "bobPrivate": labelled(dh, "Bob's private key, b:"),
    "bobPublic": labelled(dh, "Bob's public key, X25519(b, 9):"),
    "shared": labelled(dh, "Their shared secret, K:"),
}

t = strip_pages(text("rfc8032.txt"))
ed = []
for n in ("1", "2", "3"):
    start = t.index(f"-----TEST {n}\n")
    end = t.index("-----TEST", start + 10)
    block = t[start:end]
    msg = re.search(r"MESSAGE \(length \d+ bytes?\):\n((?:\s+[0-9a-f]+\s*\n)*)", block)
    ed.append({
        "name": f"RFC 8032 7.1 TEST {n}",
        "secret": labelled(block, "SECRET KEY:"),
        "public": labelled(block, "PUBLIC KEY:"),
        "message": "".join(l.strip() for l in msg.group(1).splitlines()),
        "signature": labelled(block, "SIGNATURE:"),
    })

caco = json.loads(text("cacophony.txt"))
noise = [v for v in caco["vectors"] if v.get("protocol_name") == "Noise_XX_25519_AESGCM_SHA256"]
assert len(noise) == 1

# The AES vectors are short, so they are written here; scripts/aes_vectors.mjs checked each against OpenSSL.
aes_gcm = [
    {"name": "GCM spec (McGrew, Viega) test case 13", "key": "0" * 64, "iv": "0" * 24, "plaintext": "", "aad": "",
     "ciphertext": "", "tag": "530f8afbc74536b9a963b4f1c4cb738b"},
    {"name": "GCM spec (McGrew, Viega) test case 14", "key": "0" * 64, "iv": "0" * 24, "plaintext": "0" * 32, "aad": "",
     "ciphertext": "cea7403d4d606b6e074ec5d3baf39d18", "tag": "d0d1c8a799996bf0265b98b5d48ab919"},
    {"name": "GCM spec (McGrew, Viega) test case 15",
     "key": "feffe9928665731c6d6a8f9467308308feffe9928665731c6d6a8f9467308308", "iv": "cafebabefacedbaddecaf888",
     "plaintext": "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a721c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b391aafd255",
     "aad": "",
     "ciphertext": "522dc1f099567d07f47f37a32a84427d643a8cdcbfe5c0c97598a2bd2555d1aa8cb08e48590dbb3da7b08b1056828838c5f61e6393ba7a0abcc9f662898015ad",
     "tag": "b094dac5d93471bdec1a502270e3cc6c"},
    {"name": "GCM spec (McGrew, Viega) test case 16",
     "key": "feffe9928665731c6d6a8f9467308308feffe9928665731c6d6a8f9467308308", "iv": "cafebabefacedbaddecaf888",
     "plaintext": "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a721c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39",
     "aad": "feedfacedeadbeeffeedfacedeadbeefabaddad2",
     "ciphertext": "522dc1f099567d07f47f37a32a84427d643a8cdcbfe5c0c97598a2bd2555d1aa8cb08e48590dbb3da7b08b1056828838c5f61e6393ba7a0abcc9f662",
     "tag": "76fc6ece0f4e1768cddf8853bb2d551b"},
]
aes_blocks = {
    "key": "603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4",
    "plaintext": "6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e5130c81c46a35ce411e5fbc1191a0a52eff69f2445df4f9b17ad2b417be66c3710",
    "cbcIv": "000102030405060708090a0b0c0d0e0f",
    "cbc": "f58c4c04d6e5f1ba779eabfb5f7bfbd69cfc4e967edb808d679f777bc6702c7d39f23369a9d9bacfa530e26304231461b2eb05e2c39be9fcda6c19078c6a9d1b",
    "ctrIv": "f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff",
    "ctr": "601ec313775789a5b7a7f504bbf3d228f443e3ca4d62b59aca84e990cacaf5c52b0930daa23de94ce87017ba2d84988ddfc9c58db67aada613c2dd08457941a6",
}

result = {
    "description": "Published test vectors, independent of Baileys and libsignal: they check the primitives the Noise and Signal layers are built on.",
    "sources": {
        "hkdf": "RFC 5869 appendix A (test cases 1-3, SHA-256)",
        "hmac": "RFC 4231 section 4 (test cases 1-4, 6, 7)",
        "x25519": "RFC 7748 sections 5.2 and 6.1",
        "ed25519": "RFC 8032 section 7.1 (TEST 1-3)",
        "aesGcm": "The Galois/Counter Mode of Operation (McGrew, Viega), test cases 13-16 (AES-256)",
        "aesBlocks": "NIST SP 800-38A F.2.5 (CBC-AES256) and F.5.5 (CTR-AES256)",
        "noise": "cacophony test vectors (BSD-3-Clause, https://github.com/haskell-cryptography/cacophony, vectors/cacophony.txt), Noise_XX_25519_AESGCM_SHA256",
    },
    "hkdf": hkdf,
    "hmac": hmac,
    "x25519": x25519,
    # The first two are X25519's (the X448 ones follow).
    "x25519Iterated": [{"iterations": 1 if w == "one" else 1000, "output": h} for w, h in iterated[:2]],
    "x25519Dh": x25519_dh,
    "ed25519": ed,
    "aesGcm": aes_gcm,
    "aesBlocks": aes_blocks,
    "noise": noise[0],
}
with open(out, "w") as f:
    json.dump(result, f, indent=2)
    f.write("\n")
print(json.dumps({k: (len(v) if isinstance(v, list) else "ok") for k, v in result.items() if k not in ("description", "sources")}))
