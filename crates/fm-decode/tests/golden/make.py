"""Writes the reference pictures. Needs Pillow, which decodes with libjpeg-turbo and libpng.

Run from the repository root: python crates/fm-decode/tests/golden/make.py
"""

import struct
import zlib
from pathlib import Path

from PIL import Image

HERE = Path(__file__).parent
CORPUS = Path("corpus")


def fnv1a(data):
    value = 0xCBF29CE484222325
    for byte in data:
        value = (value ^ byte) * 0x100000001B3 & 0xFFFFFFFFFFFFFFFF
    return value


def chunk(name, data):
    crc = zlib.crc32(name + data)
    return struct.pack(">I", len(data)) + name + data + struct.pack(">I", crc)


def interlaced_png(image):
    """Pillow cannot write Adam7, so this does, without row filters."""
    width, height = image.size
    raw = image.tobytes()
    passes = [(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4)]
    passes += [(0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)]
    data = bytearray()
    for x0, y0, dx, dy in passes:
        for y in range(y0, height, dy):
            data.append(0)
            for x in range(x0, width, dx):
                at = (y * width + x) * 4
                data += raw[at : at + 4]
    header = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 1)
    body = chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(bytes(data), 9))
    return b"\x89PNG\r\n\x1a\n" + body + chunk(b"IEND", b"")


for name in ("a", "b"):
    Image.open(CORPUS / f"{name}.jpg").convert("RGB").save(HERE / f"{name}.png", optimize=True)
    small = Image.open(CORPUS / f"{name}.jpg")
    small.draft("RGB", (160, 120))
    small.load()
    assert small.size == (160, 120)
    small.save(HERE / f"{name}-2of8.png", optimize=True)

png = Image.open(CORPUS / "c.png")
assert png.mode == "RGBA"
print(f"c.png pixels: {fnv1a(png.tobytes()):#018x}")
(HERE / "c-interlaced.png").write_bytes(interlaced_png(png))
