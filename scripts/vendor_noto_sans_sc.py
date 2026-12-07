#!/usr/bin/env python3
"""Vendor the bundled Simplified Chinese font used by the GPUI Web prototype.

Source: Google Fonts CSS API, `Noto Sans SC` regular, `chinese-simplified` subset
(served as TrueType to legacy user agents). The download is a static instance of
Noto Sans SC (OFL-1.1, derived from Source Han Sans) whose `name` table still
says "Thin" although the outlines and OS/2 weight are the regular cut. This
script only rewrites those name records so GPUI can address the family as
"Noto Sans SC"; glyph data is left untouched.

Usage: python3 scripts/vendor_noto_sans_sc.py
Outputs: crates/nas-web/assets/fonts/NotoSansSC-Regular.ttf
         crates/nas-web/assets/fonts/Noto-Sans-SC-OFL.txt
"""

import hashlib
import pathlib
import struct
import subprocess
import sys

CSS_URL = "https://fonts.googleapis.com/css?family=Noto+Sans+SC&subset=chinese-simplified"
LEGACY_UA = "Mozilla/5.0 (Windows NT 5.1)"
LICENSE_URL = "https://raw.githubusercontent.com/google/fonts/main/ofl/notosanssc/OFL.txt"

FONT_OUT = pathlib.Path(__file__).resolve().parent.parent / "crates/nas-web/assets/fonts/NotoSansSC-Regular.ttf"
LICENSE_OUT = FONT_OUT.with_name("Noto-Sans-SC-OFL.txt")

RENAMES = {
    1: "Noto Sans SC",
    3: "2.004-H2;ADBO;NotoSansSC-Regular",
    4: "Noto Sans SC Regular",
    6: "NotoSansSC-Regular",
}


def fetch(url, headers=None, binary=False):
    cmd = ["curl", "-sS", "--fail", "--location", "--max-time", "180"]
    for name, value in (headers or {}).items():
        cmd += ["-H", f"{name}: {value}"]
    out = subprocess.run(cmd + [url], check=True, capture_output=True)
    return out.stdout if binary else out.stdout.decode()


def read_tables(data):
    num = struct.unpack(">H", data[4:6])[0]
    tables = {}
    for index in range(num):
        base = 12 + index * 16
        tag = data[base:base + 4].decode("latin1")
        checksum, offset, length = struct.unpack(">III", data[base + 4:base + 16])
        tables[tag] = (checksum, data[offset:offset + length])
    return data[:4], tables


def rewrite_names(name_table):
    version, count, string_offset = struct.unpack(">HHH", name_table[:6])
    records = []
    for index in range(count):
        base = 6 + index * 12
        records.append(list(struct.unpack(">HHHHHH", name_table[base:base + 12])))

    blob = bytearray()
    for record in records:
        platform_id, _, _, name_id, length, offset = record
        raw = name_table[string_offset + offset:string_offset + offset + length]
        if name_id in RENAMES:
            text = raw.decode("utf-16-be") if platform_id == 3 else raw.decode("latin1")
            if platform_id == 3:
                raw = RENAMES[name_id].encode("utf-16-be")
            else:
                raw = RENAMES[name_id].encode("latin1")
            print(f"  name {name_id}: {text!r} -> {RENAMES[name_id]!r}")
        record[4] = len(raw)
        record[5] = len(blob)
        blob += raw

    header = struct.pack(">HHH", version, count, 6 + count * 12)
    body = b"".join(struct.pack(">HHHHHH", *record) for record in records)
    return header + body + bytes(blob)


def checksum(data):
    padded = data + b"\0" * ((4 - len(data) % 4) % 4)
    return sum(struct.unpack(f">{len(padded) // 4}I", padded)) & 0xFFFFFFFF


def write_font(header, tables):
    tags = sorted(tables)
    num = len(tags)
    entry_selector = max(i for i in range(16) if (1 << i) <= num)
    search_range = (1 << entry_selector) * 16
    directory = struct.pack(">IHHHH", 0x00010000, num, search_range, entry_selector,
                            num * 16 - search_range)
    offset = 12 + num * 16
    body = bytearray()
    entries = []
    for tag in tags:
        payload = tables[tag]
        entries.append((tag, checksum(payload), offset + len(body), len(payload)))
        body += payload
        body += b"\0" * ((4 - len(payload) % 4) % 4)
    for tag, sum_value, table_offset, length in entries:
        if tag == "head":
            sum_value = 0
        directory += tag.encode("latin1") + struct.pack(">III", sum_value, table_offset, length)
    font = bytearray(directory + body)
    head_offset = next(o for tag, _, o, _ in entries if tag == "head")
    adjustment = (0xB1B0AFBA - checksum(bytes(font))) & 0xFFFFFFFF
    struct.pack_into(">I", font, head_offset + 8, adjustment)
    return bytes(font)


def main():
    css = fetch(CSS_URL, {"User-Agent": LEGACY_UA})
    url = next((part.split(")")[0] for part in css.split("url(")[1:]), None)
    if not url:
        sys.exit("no font url in css response")
    original = fetch(url, binary=True)
    print(f"downloaded {len(original)} bytes from {url}")

    header, tables = read_tables(original)
    tables["name"] = (0, rewrite_names(tables["name"][1]))
    patched = write_font(header, {tag: payload for tag, (_, payload) in tables.items()})

    FONT_OUT.parent.mkdir(parents=True, exist_ok=True)
    FONT_OUT.write_bytes(patched)
    LICENSE_OUT.write_text(fetch(LICENSE_URL), encoding="utf-8")
    print(f"wrote {FONT_OUT} ({len(patched)} bytes) sha256={hashlib.sha256(patched).hexdigest()}")
    print(f"wrote {LICENSE_OUT}")


if __name__ == "__main__":
    main()
