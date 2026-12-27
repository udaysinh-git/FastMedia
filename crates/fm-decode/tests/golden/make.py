"""Writes the reference pictures. Needs Pillow, which decodes with libjpeg-turbo, libpng and
libwebp, and ImageMagick for HDR.

Run from the repository root: python crates/fm-decode/tests/golden/make.py
"""

import io
import struct
import subprocess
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

# Files of corpus/make.py that hold the same pixels, by the name of their reference. Animations
# count with their first frame. Pillow cannot read rgba.pam, which belongs to "rgba".
GROUPS = {
    "rgb": ["rgb24.bmp", "rgb.tga", "rgb.ppm", "text.ppm", "rgb.qoi", "lossless.webp"],
    "rgba": ["lossless-alpha.webp", "rgba.qoi", "rgba-rle.tga", "rgba32.bmp", "animated.webp"],
    "indexed": ["indexed8.bmp", "rle8.bmp", "indexed-rle.tga", "still.gif", "animated.gif"],
    "gray": ["gray.pgm", "gray.tga"],
    "bits": ["bits.pbm", "bits1.bmp"],
    "icon": ["icon.ico", "icon-png.ico"],
    "rgb565": ["rgb565.bmp"],
    "transparent": ["transparent.gif"],
    "odd": ["odd.jpg", "adobe-rgb.jpg"],
    "gray-jpg": ["gray.jpg"],
    "rgb-jpg": ["rgb.jpg"],
    "cmyk": ["cmyk.jpg"],
    "icc": ["icc.jpg"],
    "lossy": ["lossy.webp", "turned.webp"],
    "lossy-alpha": ["lossy-alpha.webp"],
}
for reference, names in GROUPS.items():
    pictures = []
    for name in names:
        picture = Image.open(CORPUS / name).convert("RGBA")
        # Hidden colours are not compared.
        hidden = picture.getchannel("A").point(lambda a: 255 if a == 0 else 0)
        picture.paste((0, 0, 0, 0), mask=hidden)
        pictures.append(picture)
    assert all(p.tobytes() == pictures[0].tobytes() for p in pictures), reference
    pictures[0].save(HERE / f"{reference}.png", optimize=True)

# The values of the file are linear, the reference has the sRGB curve.
hdr = [str(CORPUS / "small.hdr"), "-colorspace", "sRGB", "-depth", "8", "-strip"]
subprocess.run(["magick", *hdr, f"PNG32:{HERE / 'hdr.png'}"], check=True)

# The last JPEG in the file is the preview.
mpf = (CORPUS / "mpf.jpg").read_bytes()
preview = Image.open(io.BytesIO(mpf[mpf.rindex(b"\xff\xd8\xff") :]))
preview.convert("RGBA").save(HERE / "mpf-preview.png", optimize=True)
