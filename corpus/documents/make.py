"""Writes the comic archives and the PDF. Run from the repository root: python corpus/documents/make.py

Needs Pillow, pypdf and 7-Zip (`7z`). The RAR files hold their pictures uncompressed, since only WinRAR may
compress to that format.
"""

import binascii
import io
import struct
import subprocess
import tarfile
import tempfile
import zipfile
from pathlib import Path

from PIL import Image, ImageDraw
from pypdf import PdfWriter

HERE = Path(__file__).parent


def page(width, height, paper):
    """Red at the top left, blue at the bottom right and yellow in the middle."""
    image = Image.new("RGB", (width, height), paper)
    draw = ImageDraw.Draw(image)
    w, h = width // 5, height // 5
    draw.rectangle((0, 0, w, h), fill=(255, 0, 0))
    draw.rectangle((width - w, height - h, width, height), fill=(0, 0, 255))
    draw.ellipse((width // 4, height // 4, width * 3 // 4, height * 3 // 4), fill=(250, 240, 20))
    return image


def encoded(image, format, **options):
    out = io.BytesIO()
    image.save(out, format, **options)
    return out.getvalue()


# In an order that is neither that of the pages nor that of plain text.
MEMBERS = [
    ("__MACOSX/Book/._p1.jpg", b"\0\5\x16\7 this is not a picture"),
    ("Book/p10.png", encoded(page(60, 90, (200, 240, 200)), "PNG", optimize=True)),
    ("Book/notes.txt", b"Not a page."),
    ("Book/p2.jpg", encoded(page(180, 120, (200, 200, 240)), "JPEG", quality=85)),
    ("Book/p1.jpg", encoded(page(160, 240, (240, 220, 200)), "JPEG", quality=85)),
]


def make_zip():
    with zipfile.ZipFile(HERE / "comic.cbz", "w") as out:
        for name, data in MEMBERS:
            info = zipfile.ZipInfo(name)
            # One picture of each kind.
            packed = not name.endswith("p10.png")
            info.compress_type = zipfile.ZIP_DEFLATED if packed else zipfile.ZIP_STORED
            out.writestr(info, data)


def make_tar():
    with tarfile.open(HERE / "comic.cbt", "w", format=tarfile.USTAR_FORMAT) as out:
        for name, data in MEMBERS:
            info = tarfile.TarInfo(name)
            info.size = len(data)
            out.addfile(info, io.BytesIO(data))


def make_7z():
    out = HERE / "comic.cb7"
    out.unlink(missing_ok=True)
    with tempfile.TemporaryDirectory() as folder:
        for name, data in MEMBERS:
            path = Path(folder, name)
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
        # Solid, so the cover comes after other files of the same block.
        options = ["-t7z", "-ms=on", "-mx=9", "-mtm=off", "-mqs=off"]
        subprocess.run(["7z", "a", *options, str(out.resolve()), "*"], cwd=folder, check=True, stdout=subprocess.DEVNULL)


def vint(value):
    out = bytearray()
    while value >= 0x80:
        out.append(value & 0x7F | 0x80)
        value >>= 7
    out.append(value)
    return bytes(out)


def rar5_block(body):
    sized = vint(len(body)) + body
    return struct.pack("<I", binascii.crc32(sized)) + sized


def make_rar5():
    out = b"Rar!\x1a\x07\x01\x00" + rar5_block(vint(1) + vint(0) + vint(0))
    for name, data in MEMBERS:
        name = name.encode()
        head = vint(2) + vint(2) + vint(len(data))  # a file with data behind it
        head += vint(4) + vint(len(data)) + vint(0o100644)  # with a checksum
        head += struct.pack("<I", binascii.crc32(data)) + vint(0) + vint(1)  # stored, Unix
        out += rar5_block(head + vint(len(name)) + name) + data
    out += rar5_block(vint(5) + vint(0) + vint(0))
    (HERE / "comic.cbr").write_bytes(out)


def rar4_block(kind, flags, body):
    head = struct.pack("<BHH", kind, flags, 7 + len(body)) + body
    return struct.pack("<H", binascii.crc32(head) & 0xFFFF) + head


def make_rar4():
    out = b"Rar!\x1a\x07\x00" + rar4_block(0x73, 0, bytes(6))
    for name, data in MEMBERS:
        name = name.encode()
        size, crc = len(data), binascii.crc32(data)
        # Host Unix, some date, version 2.0, stored.
        head = struct.pack("<IIBIIBBHI", size, size, 3, crc, 0x5A210000, 20, 0x30, len(name), 0o100644)
        out += rar4_block(0x74, 0x8000, head + name) + data
    out += rar4_block(0x7B, 0x4000, b"")
    (HERE / "comic4.rar").write_bytes(out)


def make_pdf():
    def scene(width, height, text):
        w, h = width / 5, height / 5
        return (
            f"1 0 0 rg 0 {height - h} {w} {h} re f\n"
            f"0 0 1 rg {width - w} 0 {w} {h} re f\n"
            f"0.98 0.94 0.08 rg {width / 4} {height / 4} {width / 2} {height / 2} re f\n"
            f"0 g BT /F1 24 Tf {width / 4 + 10} {height / 4 + 10} Td ({text}) Tj ET\n"
        ).encode()

    first, second = scene(300, 400, "Page one"), scene(400, 300, "Page two")
    stream = lambda data: b"<< /Length %d >>\nstream\n%sendstream" % (len(data), data)
    leaf = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Contents {} 0 R /Resources << /Font << /F1 7 0 R >> >> >>"
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>",
        leaf.format(300, 400, 5).encode(),
        leaf.format(400, 300, 6).encode(),
        stream(first),
        stream(second),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    ]
    out, places = b"%PDF-1.4\n", []
    for number, data in enumerate(objects, 1):
        places.append(len(out))
        out += b"%d 0 obj\n%s\nendobj\n" % (number, data)
    table = len(out)
    out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objects) + 1)
    out += b"".join(b"%010d 00000 n \n" % place for place in places)
    out += b"trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % (len(objects) + 1, table)
    (HERE / "pages.pdf").write_bytes(out)


def make_locked():
    """The same behind the password "secret"."""
    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder, "p1.jpg")
        path.write_bytes(MEMBERS[-1][1])
        for name, options in [("locked.cbz", ["-tzip"]), ("locked.cb7", ["-t7z", "-mhe=on"])]:
            out = HERE / name
            out.unlink(missing_ok=True)
            command = ["7z", "a", *options, "-psecret", str(out.resolve()), "p1.jpg"]
            subprocess.run(command, cwd=folder, check=True, stdout=subprocess.DEVNULL)
    writer = PdfWriter(clone_from=HERE / "pages.pdf")
    writer.encrypt("secret", algorithm="RC4-128")
    writer.write(HERE / "locked.pdf")


for make in (make_zip, make_tar, make_7z, make_rar5, make_rar4, make_pdf, make_locked):
    make()
