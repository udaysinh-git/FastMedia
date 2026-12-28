"""Writes an animated GIF for the scripts of smoke.sh: gif.py <file> <frames>.

A bar goes from left to right over stripes. The numbers are not packed: a clear code comes before
the table of the reader would need longer codes.
"""

import struct
import sys

WIDTH, HEIGHT = 480, 320
SIZE = 7
CLEAR, END = 1 << SIZE, (1 << SIZE) + 1


def packed(pixels):
    codes = bytearray()
    for start in range(0, len(pixels), 100):
        codes.append(CLEAR)
        codes += pixels[start : start + 100]
    codes.append(END)
    blocks = (codes[start : start + 255] for start in range(0, len(codes), 255))
    return bytes([SIZE]) + b"".join(bytes([len(block)]) + block for block in blocks) + b"\0"


def main(file, count):
    greys = b"".join(bytes([40 + step] * 3) for step in range(127)) + bytes([242, 193, 46])
    out = [b"GIF89a", struct.pack("<HHBBB", WIDTH, HEIGHT, 0xF6, 0, 0), greys]
    out.append(b"\x21\xff\x0bNETSCAPE2.0\x03\x01\0\0\0")
    row = bytes(x * 126 // WIDTH for x in range(WIDTH))
    for frame in range(count):
        left = frame * (WIDTH - 40) // max(count - 1, 1)
        line = row[:left] + bytes([127] * 40) + row[left + 40 :]
        out.append(struct.pack("<BBBBHBB", 0x21, 0xF9, 4, 4, 10, 0, 0))
        out.append(struct.pack("<BHHHHB", 0x2C, 0, 0, WIDTH, HEIGHT, 0))
        out.append(packed(line * HEIGHT))
    out.append(b"\x3b")
    with open(file, "wb") as target:
        target.write(b"".join(out))


main(sys.argv[1], int(sys.argv[2]))
