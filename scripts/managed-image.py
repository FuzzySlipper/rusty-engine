#!/usr/bin/env python3
"""managed-image.py DLL...: for each assembly, its build's id (MVID) and `precompiled` or `plain`.

Precompiling keeps the id, so a precompiled assembly names the plain one it was made from.
"""
import struct, sys


def image(path):
    data = open(path, "rb").read()
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    sections, optional = struct.unpack_from("<H", data, pe + 6)[0], struct.unpack_from("<H", data, pe + 20)[0]
    directories = pe + 24 + (112 if struct.unpack_from("<H", data, pe + 24)[0] == 0x20B else 96)

    def at(rva):
        for n in range(sections):
            size, start, raw_size, raw = struct.unpack_from("<4I", data, pe + 24 + optional + 40 * n + 8)
            if start <= rva < start + max(size, raw_size):
                return rva - start + raw
        raise SystemExit(f"{path}: not a managed assembly")

    cli = at(struct.unpack_from("<I", data, directories + 14 * 8)[0])
    metadata, native = at(struct.unpack_from("<I", data, cli + 8)[0]), struct.unpack_from("<I", data, cli + 64)[0]
    place = metadata + 16 + struct.unpack_from("<I", data, metadata + 12)[0]
    count = struct.unpack_from("<H", data, place + 2)[0]
    place += 4
    for _ in range(count):
        offset, end = struct.unpack_from("<I", data, place)[0], data.index(b"\0", place + 8)
        if data[place + 8 : end] == b"#GUID":
            return data[metadata + offset :][:16].hex(), "precompiled" if native else "plain"
        place = place + 8 + (end - place - 8) // 4 * 4 + 4
    raise SystemExit(f"{path}: has no id")


for path in sys.argv[1:]:
    print(*image(path))
