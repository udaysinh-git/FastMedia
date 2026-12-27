"""Writes the small test pictures and their entries for index.toml. The files a.jpg, b.jpg and
c.png are older and stay as they are.

Needs Pillow 11.3, pillow_heif, zstandard and ImageMagick 7. Run from the repository root: python corpus/make.py
The reference pictures come from crates/fm-decode/tests/golden/make.py, which runs afterwards.
"""

import io
import math
import struct
import subprocess
from pathlib import Path

import pillow_heif
import zstandard
from PIL import Image, ImageCms, ImageDraw

CORPUS = Path(__file__).parent
entries = []


def scene(width, height, alpha=False):
    """Ramps in all channels, hard edges, red at the top left and blue at the bottom right."""
    image = Image.new("RGBA", (width, height))
    for y in range(height):
        for x in range(width):
            wave = math.sin(x * 0.35) * math.cos(y * 0.3)
            r = 255 * x // width
            g = 255 * y // height
            b = int(128 + 100 * wave)
            a = 255 * (x + y) // (width + height) if alpha else 255
            image.putpixel((x, y), (r, g, b, a))
    draw = ImageDraw.Draw(image)
    w, h = width // 5, height // 5
    draw.rectangle((0, 0, w, h), fill=(255, 0, 0, 255))
    draw.rectangle((width - w, height - h, width, height), fill=(0, 0, 255, 255))
    draw.ellipse((width // 3, height // 4, width * 2 // 3, height * 3 // 4), fill=(250, 240, 20, 255))
    draw.line((0, height - 1, width - 1, 0), fill=(0, 0, 0, 255))
    if alpha:
        draw.rectangle((width - w, 0, width, h), fill=(9, 99, 199, 0))
    return image if alpha else image.convert("RGB")


def detail(width, height):
    """About as hard to compress as a photo: waves of many lengths."""
    image = Image.new("RGB", (width, height))
    pixels = image.load()
    for y in range(height):
        for x in range(width):
            v = 128.0
            for i in range(1, 9):
                angle = i * 2.4
                v += 60 / i * math.sin((x * math.cos(angle) + y * math.sin(angle)) * 0.02 * i * i)
            pixels[x, y] = tuple(max(0, min(255, int(v + shift))) for shift in (-20, 0, 30))
    return image


def record(name, format, size, features, orientation=1, **more):
    lines = [
        "[[file]]",
        f'path = "{name}"',
        f'format = "{format}"',
        f"width = {size[0]}",
        f"height = {size[1]}",
        f"features = [{', '.join(f'"{f}"' for f in features)}]",
        f"orientation = {orientation}",
    ]
    lines += [f"{key} = {value}" for key, value in more.items()]
    lines += ['origin = "generated for FastMedia"', 'license = "CC0-1.0"']
    entries.append("\n".join(lines) + "\n")


def save(name, image, format, features, orientation=1, more=None, **options):
    image.save(CORPUS / name, **options)
    record(name, format, image.size, features, orientation, **(more or {}))


def magick(name, image, format, features, *options, more=None):
    source = io.BytesIO()
    image.save(source, "PNG")
    target = CORPUS / name
    kind = options[0]
    command = ["magick", "png:-", "-strip", *options[1:], f"{kind}:{target}"]
    subprocess.run(command, input=source.getvalue(), check=True)
    record(name, format, image.size, features, **(more or {}))


def exif_orientation(value):
    exif = Image.Exif()
    exif[0x0112] = value
    return exif


def adobe_exif():
    """Uncalibrated colours with the interoperability index R03, as cameras write it."""
    def entry(tag, kind, count, value):
        return struct.pack(">HHI", tag, kind, count) + value

    block = b"MM\0\x2a\0\0\0\x08" + struct.pack(">H", 1)
    block += entry(0x8769, 4, 1, struct.pack(">I", 26)) + bytes(4)
    block += struct.pack(">H", 2)
    block += entry(0xA001, 3, 1, b"\xff\xff\0\0") + entry(0xA005, 4, 1, struct.pack(">I", 56))
    block += bytes(4) + struct.pack(">H", 1) + entry(1, 2, 4, b"R03\0") + bytes(4)
    return b"Exif\0\0" + block


def with_mpf(main, preview):
    """Puts an index in front of the first table and the preview behind the picture."""
    header = b"II\x2a\0\x08\0\0\0" + struct.pack("<H", 3)
    header += struct.pack("<HHI4s", 0xB000, 7, 4, b"0100")
    header += struct.pack("<HHII", 0xB001, 4, 1, 2)
    header += struct.pack("<HHII", 0xB002, 7, 32, 50) + bytes(4)
    length = 2 + 4 + len(header) + 32
    at = 2 + 2 + struct.unpack(">H", main[4:6])[0]
    base = at + 2 + 2 + 4
    total = len(main) + 2 + length
    header += struct.pack("<IIIHH", 0x20030000, total, 0, 0, 0)
    header += struct.pack("<IIIHH", 0x00010001, len(preview), total - base, 0, 0)
    segment = b"\xff\xe2" + struct.pack(">H", length) + b"MPF\0" + header
    return main[:at] + segment + main[at:] + preview


def rgb565_bmp(image):
    """ImageMagick leaves out the masks in this kind of file."""
    width, height = image.size
    rows = bytearray()
    for y in reversed(range(height)):
        for x in range(width):
            r, g, b = image.getpixel((x, y))
            rows += struct.pack("<H", r >> 3 << 11 | g >> 2 << 5 | b >> 3)
        rows += bytes(-2 * width % 4)
    head = struct.pack("<IiiHHIIiiII", 40, width, height, 1, 16, 3, len(rows), 0, 0, 0, 0)
    head += struct.pack("<III", 0xF800, 0x07E0, 0x001F)
    start = 14 + len(head)
    return b"BM" + struct.pack("<IHHI", start + len(rows), 0, 0, start) + head + rows


def jpeg_bytes(image, **options):
    out = io.BytesIO()
    image.save(out, "JPEG", **options)
    return out.getvalue()


SMALL = (61, 47)
rgb, rgba = scene(*SMALL), scene(*SMALL, alpha=True)
gray = rgb.convert("L")
indexed = rgb.quantize(200, dither=Image.Dither.NONE)
few = rgb.quantize(16, dither=Image.Dither.NONE)
two = gray.point(lambda v: 255 if v > 110 else 0).convert("1")
profile = ImageCms.ImageCmsProfile(ImageCms.createProfile("sRGB")).tobytes()

odd = scene(97, 61)
save("odd.jpg", odd, "jpeg", ["baseline", "4:2:0", "odd-size"], quality=92, subsampling=2)
save("gray.jpg", odd.convert("L"), "jpeg", ["gray", "odd-size"], quality=92)
save("rgb.jpg", odd, "jpeg", ["stored-as-rgb"], quality=92, keep_rgb=True)
save("cmyk.jpg", odd.convert("CMYK"), "jpeg", ["cmyk"], quality=92)
save("icc.jpg", odd, "jpeg", ["icc", "4:2:2"], quality=92, subsampling=1, icc_profile=profile)
save("adobe-rgb.jpg", odd, "jpeg", ["exif-adobe-rgb"], quality=92, exif=adobe_exif())
large = scene(640, 480)
main = jpeg_bytes(large, quality=80)
(CORPUS / "mpf.jpg").write_bytes(with_mpf(main, jpeg_bytes(large.resize((320, 240)), quality=80)))
record("mpf.jpg", "jpeg", large.size, ["mpf-preview"], thumbnail="{ width = 320, height = 240 }")
tile = detail(640, 480)
save("tile.jpg", tile, "jpeg", ["restart-every-row", "4:2:0"], quality=88, restart_marker_rows=1)

save("lossy.webp", odd, "webp", ["lossy"], quality=85)
save("lossy-alpha.webp", scene(97, 61, alpha=True), "webp", ["lossy", "alpha"], quality=85)
save("lossless.webp", rgb, "webp", ["lossless"], lossless=True)
save("lossless-alpha.webp", rgba, "webp", ["lossless", "alpha"], lossless=True, exact=True)
save(
    "turned.webp", odd, "webp", ["lossy", "icc", "exif"], 6,
    quality=85, icc_profile=profile, exif=exif_orientation(6),
)
second = rgba.transpose(Image.Transpose.FLIP_LEFT_RIGHT)
save(
    "animated.webp", rgba, "webp", ["lossless", "alpha", "animated"], more={"frames": 2},
    lossless=True, exact=True, save_all=True, append_images=[second], duration=100,
)

save("still.gif", indexed, "gif", ["interlaced"], interlace=1)
magick("transparent.gif", rgba, "gif", ["transparent"], "gif", "-channel", "A", "-threshold", "50%", "+channel")
save(
    "animated.gif", indexed, "gif", ["animated"], interlace=0,
    save_all=True, append_images=[indexed.transpose(Image.Transpose.FLIP_LEFT_RIGHT)], duration=100,
)

save(
    "animated.png", rgba, "png", ["alpha", "animated"], more={"frames": 2},
    save_all=True, append_images=[second], duration=100, loop=2,
)

save("rgb24.bmp", rgb, "bmp", ["24-bit"])
save("indexed8.bmp", indexed, "bmp", ["8-bit"])
save("bits1.bmp", two, "bmp", ["1-bit"])
magick("rle8.bmp", indexed, "bmp", ["8-bit", "rle"], "bmp3", "-compress", "RLE")
(CORPUS / "rgb565.bmp").write_bytes(rgb565_bmp(rgb))
record("rgb565.bmp", "bmp", rgb.size, ["16-bit", "masks"])
magick("rgba32.bmp", rgba, "bmp", ["32-bit", "masks", "alpha"], "bmp")

save("rgb.tga", rgb, "tga", ["24-bit"])
save("rgba-rle.tga", rgba, "tga", ["32-bit", "rle", "alpha"], compression="tga_rle")
save("indexed-rle.tga", indexed, "tga", ["8-bit", "rle"], compression="tga_rle")
save("gray.tga", gray, "tga", ["gray"])

save("rgb.ppm", rgb, "pnm", ["binary"])
save("gray.pgm", gray, "pnm", ["binary", "gray"])
save("bits.pbm", two, "pnm", ["binary", "1-bit"])
magick("text.ppm", rgb, "pnm", ["text"], "ppm", "-compress", "none")
magick("rgba.pam", rgba, "pnm", ["pam", "alpha"], "pam")

magick("rgb.qoi", rgb, "qoi", ["rgb"], "qoi")
magick("rgba.qoi", rgba, "qoi", ["alpha"], "qoi")
magick("small.hdr", rgb, "hdr", ["rle"], "hdr")

icon = scene(48, 48, alpha=True)
icon.save(CORPUS / "icon.ico", sizes=[(16, 16), (48, 48)], bitmap_format="bmp")
record("icon.ico", "ico", icon.size, ["bitmaps", "alpha"], pages=2)
icon.save(CORPUS / "icon-png.ico", sizes=[(48, 48)])
record("icon-png.ico", "ico", icon.size, ["png", "alpha"])

pillow_heif.register_heif_opener()
photo = scene(160, 120)
save("photo.avif", photo, "avif", ["4:2:0"], quality=85)
save(
    "animated.avif", scene(64, 48), "avif", ["animated"], more={"frames": 2}, quality=85,
    save_all=True, append_images=[scene(64, 48).transpose(Image.Transpose.FLIP_LEFT_RIGHT)],
    duration=100,
)
# As a phone stores it: on its side, with the turn in the container. The decoder turns the pixels.
photo.transpose(Image.Transpose.ROTATE_90).save(
    CORPUS / "photo.heic", quality=85, thumbnails=[64], icc_profile=profile,
    exif=exif_orientation(6).tobytes(),
)
record("photo.heic", "heic", photo.size, ["hevc", "irot", "icc", "thumbnail"])

magick("photo.jxl", photo, "jxl", ["lossy"], "jxl", "-quality", "85")
magick("lossless.jxl", rgba, "jxl", ["lossless", "alpha"], "jxl", "-quality", "100")

magick("strips.tif", rgb, "tiff", ["strips", "lzw"], "tiff", "-compress", "LZW")
tiles = ("-define", "tiff:tile-geometry=32x32", "-depth", "16", "-compress", "Zip")
magick("tiles.tif", rgba, "tiff", ["tiles", "16-bit", "deflate", "alpha"], "tiff", *tiles)


def tiff_file(directories, blobs, order="<", magic=b"II\x2a\0", gap=b""):
    """Directories one after the other. A value of `("at", i)` is the offset of a blob, and
    `("directory", i)` that of a directory."""
    head = len(magic) + 4 + len(gap)
    starts = []
    for directory in directories:
        starts.append(head)
        head += 2 + 12 * len(directory) + 4
    places = []
    for blob in blobs:
        places.append(head)
        head += len(blob) + len(blob) % 2
    out = magic + struct.pack(order + "I", starts[0]) + gap
    subs = {v[1] for d in directories for _, _, _, v in d if isinstance(v, tuple) and v[0] == "directory"}
    chain = [i for i in range(len(directories)) if i not in subs]
    for i, directory in enumerate(directories):
        out += struct.pack(order + "H", len(directory))
        for tag, kind, count, value in sorted(directory, key=lambda entry: entry[0]):
            if isinstance(value, tuple):
                value = (places if value[0] == "at" else starts)[value[1]]
            short = kind == 3 and count == 1
            data = struct.pack(order + ("HH" if short else "I"), *((value, 0) if short else (value,)))
            out += struct.pack(order + "HHI", tag, kind, count) + data
        follower = chain[chain.index(i) + 1 :][:1] if i in chain else []
        out += struct.pack(order + "I", starts[follower[0]] if follower else 0)
    for blob in blobs:
        out += blob + bytes(len(blob) % 2)
    return out


def box(name, data):
    return struct.pack(">I", 8 + len(data)) + name + data


# Containers as cameras write them, around a finished picture on its side. No sensor data.
main = jpeg_bytes(photo.transpose(Image.Transpose.ROTATE_90), quality=85)
upright = jpeg_bytes(photo, quality=85)
small = jpeg_bytes(photo.transpose(Image.Transpose.ROTATE_90).resize((48, 64)), quality=85)
turn = (0x112, 3, 1, 6)
strip = lambda i, blob: [(0x111, 4, 1, ("at", i)), (0x117, 4, 1, len(blob))]
thumb = lambda i, blob: [(0x201, 4, 1, ("at", i)), (0x202, 4, 1, len(blob))]
raws = {
    "cr2": tiff_file([[turn, *strip(0, main)], thumb(1, small)], [main, small], gap=b"CR\x02\0" + bytes(4)),
    "nef": tiff_file(
        [[(254, 4, 1, 1), (271, 2, 18, ("at", 0)), turn, (0x14A, 4, 1, ("directory", 1))], thumb(1, main)],
        [b"NIKON CORPORATION\0", main], ">", b"MM\0\x2a",
    ),
    "arw": tiff_file(
        [[(254, 4, 1, 1), (271, 2, 5, ("at", 0)), turn, *thumb(1, main)], thumb(2, small)],
        [b"SONY\0", main, small],
    ),
    "dng": tiff_file(
        [[(50706, 1, 4, 0x0401), turn, (0x14A, 4, 1, ("directory", 1))], strip(0, main)], [main],
    ),
    "rw2": tiff_file([[turn, (0x2E, 7, len(main), ("at", 0))]], [main], magic=b"IIU\0"),
    # The directories name nothing here, so the search has to find the picture.
    "orf": tiff_file([[turn]], [main], magic=b"IIRO"),
}
raf = b"FUJIFILMCCD-RAW 0201".ljust(84, b"\0") + struct.pack(">II", 160, len(upright))
raws["raf"] = raf.ljust(160, b"\0") + upright
cmt1 = tiff_file([[turn]], [])
raws["cr3"] = (
    box(b"ftyp", b"crx \0\0\0\1crx isom")
    + box(b"moov", box(b"uuid", bytes(16) + box(b"CMT1", cmt1)))
    + box(b"mdat", main)
)
for extension, data in raws.items():
    (CORPUS / f"photo.{extension}").write_bytes(data)
    if extension == "raf":
        record("photo.raf", "raf", photo.size, ["preview"])
    else:
        record(f"photo.{extension}", extension, (120, 160), ["preview", "turned"], 6)

drawing = """<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 80" width="100" height="80">
  <rect width="100" height="80" fill="#6a7"/>
  <rect width="20" height="16" fill="#f00"/>
  <rect x="80" y="64" width="20" height="16" fill="#00f"/>
  <ellipse cx="50" cy="40" rx="17" ry="20" fill="#faf014"/>
</svg>
"""
(CORPUS / "drawing.svg").write_text(drawing, newline="\n")
record("drawing.svg", "svg", (100, 80), ["shapes"])

magick("rgb.psd", rgb, "psd", ["rgb", "rle"], "psd", "-compress", "RLE")
magick("cmyk16.psd", rgb, "psd", ["cmyk", "16-bit"], "psd", "-colorspace", "CMYK", "-depth", "16", "-compress", "none")

half = ("-define", "exr:color-type=RGB", "-depth", "16", "-compress", "Zip")
magick("small.exr", rgb, "exr", ["half", "zip"], "exr", *half)
magick("rgba.exr", rgba, "exr", ["half", "piz", "alpha"], "exr", "-depth", "16", "-compress", "Piz")

magick("bc1.dds", scene(64, 48), "dds", ["bc1"], "dds", "-define", "dds:compression=dxt1")
magick("bc3.dds", rgba, "dds", ["bc3", "alpha", "odd-size"], "dds", "-define", "dds:compression=dxt5")
magick("plain.dds", rgb, "dds", ["masks"], "dds", "-define", "dds:compression=none")


def ktx2(image):
    """sRGB with 8 bits, packed with zstd."""
    raw = image.convert("RGBA").tobytes()
    packed = zstandard.ZstdCompressor(level=19).compress(raw)
    head = b"\xabKTX 20\xbb\r\n\x1a\n"
    head += struct.pack("<9I", 43, 1, *image.size, 0, 0, 1, 1, 2)
    head += struct.pack("<4I2Q", 0, 0, 0, 0, 0, 0)
    return head + struct.pack("<3Q", 104, len(packed), len(raw)) + packed


(CORPUS / "zstd.ktx2").write_bytes(ktx2(rgba))
record("zstd.ktx2", "ktx2", rgba.size, ["zstd", "alpha"])
index = CORPUS / "index.toml"
marker = "# The entries from here on are written by make.py.\n"
kept = index.read_text().split(marker)[0].rstrip("\n")
index.write_text(kept + "\n\n" + marker + "\n" + "\n".join(entries), newline="\n")
print(f"{len(entries)} files")
