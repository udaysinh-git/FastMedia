"""Writes one of each file for bench.sh: bench-files.py <folder>

Needs numpy, pillow, pillow-heif, cjxl, ImageMagick and ffmpeg. The pictures are noise with the
spectrum of photos, so their files are about as large as those of cameras.
"""

import io
import struct
import subprocess
import sys
from pathlib import Path

import numpy
import pillow_heif
from PIL import Image

out = Path(sys.argv[1])
random = numpy.random.default_rng(7)


def photo(width, height):
    """Octaves of noise, each half as strong as the one before it, and the grain of a sensor."""
    sum_ = numpy.zeros((height, width, 3), numpy.float32)
    cells, strength = 3, 90.0
    while cells < width // 2:
        small = random.integers(0, 256, (max(2, cells * height // width), cells, 3), numpy.uint8)
        large = Image.fromarray(small).resize((width, height), Image.BICUBIC)
        sum_ += (numpy.asarray(large, numpy.float32) / 127.5 - 1) * strength
        cells, strength = cells * 2, strength * 0.55
    # As much grain as makes a JPEG as large as that of a camera: 0.4 bytes for each pixel.
    for grain in range(1, 20):
        noise = random.normal(0, grain, (1024, 1024, 1))
        part = numpy.clip(sum_[:1024, :1024] + 128 + noise, 0, 255).astype(numpy.uint8)
        file = io.BytesIO()
        Image.fromarray(part).save(file, "JPEG", quality=90)
        if file.tell() > 0.4 * 1024 * 1024:
            break
    print(f"grain {grain}, {file.tell() / 1024 / 1024:.2f} bytes for each pixel")
    for top in range(0, height, 500):
        rows = sum_[top : top + 500]
        rows += random.normal(0, grain, (*rows.shape[:2], 1)) + 128
    return Image.fromarray(numpy.clip(sum_, 0, 255).astype(numpy.uint8))


def exif(picture):
    """A block with a picture of 160 x 120, as cameras write it: with black bars for other shapes."""
    small = io.BytesIO()
    fitted = picture.copy()
    fitted.thumbnail((160, 120))
    framed = Image.new("RGB", (160, 120))
    framed.paste(fitted, ((160 - fitted.width) // 2, (120 - fitted.height) // 2))
    framed.save(small, "JPEG", quality=80)
    small = small.getvalue()
    entry = lambda tag, kind, value: struct.pack("<HHII", tag, kind, 1, value)
    first = struct.pack("<H", 1) + entry(0x112, 3, 1) + struct.pack("<I", 26)
    second = struct.pack("<H", 3) + entry(0x103, 3, 6) + entry(0x201, 4, 68)
    second += entry(0x202, 4, len(small)) + struct.pack("<I", 0)
    return b"Exif\0\0II*\0\x08\0\0\0" + first + second + small


def save(picture, name, **options):
    path = out / name
    path.parent.mkdir(parents=True, exist_ok=True)
    picture.save(path, **options)
    return path


def run(*command):
    subprocess.run([str(part) for part in command], check=True, stdout=subprocess.DEVNULL)


huge = photo(8000, 6000)
p24 = huge.crop((0, 0, 6000, 4000))
p12 = huge.crop((0, 0, 4000, 3000))
p8 = huge.crop((0, 0, 3264, 2448))
p6 = huge.crop((0, 0, 3000, 2000))
p2 = huge.crop((0, 0, 1600, 1200))

# Folders of one kind. bench.sh fills them with copies.
save(p24, "jpg-24mp/a.jpg", quality=90, exif=exif(p24))
save(p12, "jpg-12mp/a.jpg", quality=90, exif=exif(p12))
save(p12, "jpg-12mp-progressive/a.jpg", quality=90, progressive=True)
save(p2, "jpg-2mp/a.jpg", quality=85)
save(p12, "png-12mp/a.png", compress_level=6)
save(p2, "png-2mp/a.png", compress_level=6)
save(p8, "webp-8mp/a.webp", quality=82, method=4)
save(p6, "tif-6mp/a.tif")
save(p12, "avif-12mp/a.avif", quality=70, speed=8)
pillow_heif.register_heif_opener()
save(p12, "heic-12mp/a.heic", quality=70)
source = save(p6, "source/6.png")
(out / "jxl-6mp").mkdir()
run("cjxl", source, out / "jxl-6mp/a.jxl", "-d", "1", "-e", "4")

# Large files, to see which of them get a thumbnail.
save(p12, "large/progressive-420-12mp.jpg", quality=90, progressive=True)
save(p24, "large/progressive-420-24mp.jpg", quality=90, progressive=True)
save(huge, "large/progressive-420-48mp.jpg", quality=90, progressive=True)
save(huge, "large/baseline-48mp.jpg", quality=90)
save(p8, "large/progressive-444-8mp.jpg", quality=90, progressive=True, subsampling=0)
save(p12, "large/progressive-444-12mp.jpg", quality=90, progressive=True, subsampling=0)
save(p24, "large/progressive-444-24mp.jpg", quality=90, progressive=True, subsampling=0)
save(p8, "large/8-bit-8mp.tif")
save(p12, "large/8-bit-12mp.tif")
save(p24, "large/8-bit-24mp.tif")
save(p12, "large/lossy-12mp.webp", quality=82, method=2)
save(p12, "large/lossless-12mp.webp", lossless=True, method=0)
save(p12, "large/12mp.png", compress_level=3)
save(p24, "large/24mp.png", compress_level=3)
save(p24, "large/8-bit-24mp.heic", quality=70)
twelve = save(p12, "source/12.png", compress_level=1)
full = save(p24, "source/24.png", compress_level=1)
for size, name in ((p6, "6mp"), (p12, "12mp"), (p24, "24mp")):
    deep = numpy.asarray(size, numpy.uint16) << 8
    heif = pillow_heif.from_bytes("RGB;16", size.size, deep.tobytes())
    pillow_heif.options.SAVE_HDR_TO_12_BIT = False
    heif.save(out / f"large/10-bit-{name}.heic", quality=70)
run("cjxl", twelve, out / "large/12mp.jxl", "-d", "1", "-e", "4")
run("cjxl", full, out / "large/24mp.jxl", "-d", "1", "-e", "4")
run("convert", source, "-depth", "16", "-define", "quantum:format=unsigned", out / "large/16-bit-6mp.tif")
run("convert", full, "-interlace", "PNG", out / "large/interlaced-24mp.png")
run("convert", full, out / "large/8-bit-24mp.psd")

# Ten seconds of a camera that moves over a picture.
codecs = {
    "h264": ("mp4", ["-c:v", "libx264", "-preset", "veryfast", "-crf", "21"]),
    "hevc": ("mp4", ["-c:v", "libx265", "-preset", "ultrafast", "-crf", "24", "-tag:v", "hvc1"]),
    "av1": ("mkv", ["-c:v", "libsvtav1", "-preset", "11", "-crf", "35"]),
}
for name, (container, options) in codecs.items():
    for size, area in (("1080p", "1920:1080"), ("4k", "3840:2160")):
        folder = out / f"film-{name}-{size}"
        folder.mkdir()
        run(
            "ffmpeg", "-v", "error", "-loop", "1", "-framerate", "24", "-i", full,
            "-vf", f"crop={area}:x='t*60':y='t*30'", "-t", "10", "-pix_fmt", "yuv420p", "-g", "48",
            *options, folder / f"a.{container}",
        )  # fmt: skip
