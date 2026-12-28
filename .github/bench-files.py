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


def tiled(picture, name):
    """A HEIC file as phones write it: a grid of pictures of 512 x 512, each coded by itself."""
    side, (width, height) = 512, picture.size
    across, down = -(-width // side), -(-height // side)
    canvas = Image.new("RGB", (across * side, down * side))
    canvas.paste(picture)
    rows = [canvas.crop((0, y, across * side, y + side)) for y in range(0, down * side, side)]
    raw = b"".join(
        row.crop((x, 0, x + side, side)).tobytes() for row in rows for x in range(0, across * side, side)
    )
    path, film = out / name, out / "tiles.mp4"
    path.parent.mkdir(parents=True, exist_ok=True)
    source = ["-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{side}x{side}", "-r", "1", "-i", "-"]
    codec = ["-c:v", "libx265", "-preset", "fast", "-crf", "33", "-tag:v", "hvc1"]
    color = ["-vf", "scale=out_color_matrix=smpte170m:out_range=pc", "-pix_fmt", "yuvj420p"]
    options = ["-x265-params", "keyint=1:slices=1:info=0:log-level=error"]
    command = ["ffmpeg", "-v", "error", "-y", *source, *codec, *color, *options, str(film)]
    subprocess.run(command, input=raw, check=True)
    data = film.read_bytes()
    film.unlink()

    def inside(box):
        at = data.index(box)
        return data[at + 4 : at + struct.unpack(">I", data[at - 4 : at])[0] - 4]

    count = across * down
    sizes = struct.unpack(f">{count}I", inside(b"stsz")[12:])
    # Nothing but tiles is in the file, so they lie one after the other.
    start = data.index(b"mdat") + 4
    if struct.unpack(">I", inside(b"stco")[8:12])[0] != start:
        start = struct.unpack(">I", inside(b"stco")[8:12])[0]
    tiles = data[start : start + sum(sizes)]

    box = lambda kind, *parts: struct.pack(">I", 8 + len(b"".join(parts))) + kind + b"".join(parts)
    full = lambda kind, flags, *parts: box(kind, struct.pack(">I", flags), *parts)
    numbers = lambda form, *values: struct.pack(">" + form, *values)
    entry = lambda item, kind, flags: full(b"infe", 2 << 24 | flags, numbers("HH", item, 0), kind, b"\0")
    entries = [entry(1, b"grid", 0)] + [entry(i + 2, b"hvc1", 1) for i in range(count)]
    grid = numbers("BBBBHH", 0, 0, down - 1, across - 1, width, height)
    properties = box(
        b"ipco",
        box(b"hvcC", inside(b"hvcC")),
        full(b"ispe", 0, numbers("II", side, side)),
        full(b"ispe", 0, numbers("II", width, height)),
        box(b"colr", b"nclx", numbers("HHHB", 1, 13, 6, 0x80)),
    )
    used = [numbers("HBBB", 1, 2, 3, 4)]
    used += [numbers("HBBBB", i + 2, 3, 0x81, 2, 4) for i in range(count)]
    used = full(b"ipma", 0, numbers("I", len(used)), *used)

    def head(first):
        places = [numbers("HHHII", 1, 0, 1, first, len(grid))]
        at = first + len(grid)
        for i, size in enumerate(sizes):
            places.append(numbers("HHHII", i + 2, 0, 1, at, size))
            at += size
        links = box(b"dimg", numbers(f"HH{count}H", 1, count, *range(2, count + 2)))
        return box(b"ftyp", b"heic", numbers("I", 0), b"mif1heic") + full(
            b"meta",
            0,
            full(b"hdlr", 0, bytes(4), b"pict", bytes(13)),
            full(b"pitm", 0, numbers("H", 1)),
            full(b"iloc", 0, numbers("BBH", 0x44, 0, len(places)), *places),
            full(b"iinf", 0, numbers("H", len(entries)), *entries),
            full(b"iref", 0, links),
            box(b"iprp", properties, used),
        )

    first = len(head(0)) + 8
    path.write_bytes(head(first) + box(b"mdat", grid, tiles))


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
# The same without the small picture that cameras add.
save(p24, "jpg-24mp-plain/a.jpg", quality=90)
save(p12, "jpg-12mp-plain/a.jpg", quality=90)
save(p12, "jpg-12mp-progressive/a.jpg", quality=90, progressive=True)
save(p2, "jpg-2mp/a.jpg", quality=85)
save(p12, "png-12mp/a.png", compress_level=6)
save(p2, "png-2mp/a.png", compress_level=6)
save(p8, "webp-8mp/a.webp", quality=82, method=4)
save(p6, "tif-6mp/a.tif")
save(p12, "avif-12mp/a.avif", quality=70, speed=8)
pillow_heif.register_heif_opener()
save(p12, "heic-12mp/a.heic", quality=70)
tiled(p12, "heic-12mp-tiles/a.heic")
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

# Ten seconds of a camera that moves over a picture. The key frames of `film` have 0.9 MB at 1080p and
# 3.5 MB at 4K with H.264. Those of `phone` have a third to a half of that, which is an estimate from
# the bit rates of phones.
codecs = {
    "h264": ("mp4", ["-c:v", "libx264", "-preset", "veryfast", "-crf", "21"]),
    "hevc": ("mp4", ["-c:v", "libx265", "-preset", "ultrafast", "-crf", "24", "-tag:v", "hvc1"]),
    "av1": ("mkv", ["-c:v", "libsvtav1", "-preset", "11", "-crf", "35"]),
}
phone = {"h264": "33", "hevc": "30", "av1": "55"}
films = [("film", name, container, options) for name, (container, options) in codecs.items()]
for name, (container, options) in codecs.items():
    options = [*options]
    options[options.index("-crf") + 1] = phone[name]
    films.append(("phone", name, container, options))
for kind, name, container, options in films:
    for size, area in (("1080p", "1920:1080"), ("4k", "3840:2160")):
        folder = out / f"{kind}-{name}-{size}"
        folder.mkdir()
        run(
            "ffmpeg", "-v", "error", "-loop", "1", "-framerate", "24", "-i", full,
            "-vf", f"crop={area}:x='t*60':y='t*30'", "-t", "10", "-pix_fmt", "yuv420p", "-g", "48",
            *options, folder / f"a.{container}",
        )  # fmt: skip
