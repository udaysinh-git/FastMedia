"""Computes the reference pictures of compositor.rs on the CPU. Needs numpy and Pillow."""

from pathlib import Path

import numpy as np
from PIL import Image

W, H = 160, 100
CANVAS = np.array([20, 22, 26]) / 255
BROWSER = np.array([60, 90, 40]) / 255
TEXT = [
    "aaaaa.......",
    "a...........",
    "a.....a5a5a.",
    "aaaa..a.a.a.",
    "a.....a.a.a.",
    "a.....a.a.a.",
    "a.....a.a.a.",
]
PIXELS = np.stack(np.meshgrid(np.arange(W) + 0.5, np.arange(H) + 0.5), axis=-1)


def decode(c):
    return np.where(c <= 0.04045, c / 12.92, ((np.maximum(c, 0.04045) + 0.055) / 1.055) ** 2.4)


def encode(c):
    c = np.clip(c, 0, 1)
    return np.where(c <= 0.0031308, c * 12.92, 1.055 * np.maximum(c, 0.0031308) ** (1 / 2.4) - 0.055)


def steps(c):
    """What an 8-bit target stores."""
    return np.round(np.clip(c, 0, 1) * 255) / 255


def picture(width, height):
    y, x = np.mgrid[0:height, 0:width]
    red = 40 + x * 200 // width
    green = 30 + y * 200 // height
    blue = (x + y) * 160 // (width + height) + 40
    return np.stack([red, green, blue], axis=-1) / 255


def bilinear(texels, uv):
    size = np.array(texels.shape[1::-1])
    at = uv * size - 0.5
    first = np.floor(at).astype(int)
    part = at - first
    out = 0
    for dx, dy in [(0, 0), (1, 0), (0, 1), (1, 1)]:
        corner = np.clip(first + [dx, dy], 0, size - 1)
        weight = (part[..., 0] if dx else 1 - part[..., 0]) * (part[..., 1] if dy else 1 - part[..., 1])
        out = out + texels[corner[..., 1], corner[..., 0]] * weight[..., None]
    return out


def mips(stored):
    levels = [decode(stored)]
    while max(levels[-1].shape[:2]) > 1:
        height, width = (max(side // 2, 1) for side in levels[-1].shape[:2])
        x, y = np.meshgrid((np.arange(width) + 0.5) / width, (np.arange(height) + 0.5) / height)
        smaller = bilinear(levels[-1], np.stack([x, y], axis=-1))
        levels.append(decode(steps(encode(smaller))))
    return levels


def cubic(texels, uv):
    size = np.array(texels.shape[1::-1])
    at = uv * size
    centre = np.floor(at - 0.5) + 0.5
    f = at - centre
    weights = [
        f * (-0.5 + f * (1 - 0.5 * f)),
        1 + f * f * (-2.5 + 1.5 * f),
        f * (0.5 + f * (2 - 1.5 * f)),
        f * f * (-0.5 + 0.5 * f),
    ]
    first = np.floor(at - 0.5).astype(int) - 1
    out = 0
    for i in range(4):
        for j in range(4):
            texel = np.clip(first + [i, j], 0, size - 1)
            weight = weights[i][..., 0] * weights[j][..., 1]
            out = out + texels[texel[..., 1], texel[..., 0]] * weight[..., None]
    return np.maximum(out, 0)


def smooth(stored, uv, src, dst):
    height, width = stored.shape[:2]
    ratio = max(width * src[2] / dst[2], height * src[3] / dst[3])
    if ratio <= 1:
        return cubic(decode(stored), uv)
    levels = mips(stored)
    lod = min(np.log2(ratio), len(levels) - 1)
    low = int(lod)
    high = min(low + 1, len(levels) - 1)
    return bilinear(levels[low], uv) * (1 - (lod - low)) + bilinear(levels[high], uv) * (lod - low)


def box(rect):
    x, y, w, h = rect
    covered = np.minimum(PIXELS + 0.5, [x + w, y + h]) - np.maximum(PIXELS - 0.5, [x, y])
    return np.prod(np.clip(covered, 0, 1), axis=-1)


def rounded(rect, radius):
    if radius <= 0:
        return box(rect)
    x, y, w, h = rect
    half = np.array([w, h]) / 2
    beyond = np.abs(PIXELS - [x, y] - half) - half + radius
    outside = np.linalg.norm(np.maximum(beyond, 0), axis=-1) + np.minimum(beyond.max(axis=-1), 0) - radius
    return np.clip(0.5 - outside, 0, 1)


def blend(target, color, alpha):
    return steps(color * alpha[..., None] + target * (1 - alpha[..., None]))


def text_coverage(left, top):
    cover = np.zeros((H, W))
    for row, line in enumerate(TEXT):
        for column, c in enumerate(line):
            value = 0 if c == "." else int(c, 11) / 10
            cover[top + row * 3 : top + row * 3 + 3, left + column * 3 : left + column * 3 + 3] = value
    # The layer has 8 bits as well.
    return steps(cover)


def background(scrim):
    browser = blend(np.ones((H, W, 3)) * BROWSER, np.ones(3), text_coverage(4, 4))
    return blend(browser, CANVAS, np.full((H, W), scrim))


def save(name, rgb):
    out = np.full((H, W, 4), 255, dtype=np.uint8)
    out[..., :3] = np.round(rgb * 255)
    Image.fromarray(out).save(Path(__file__).with_name(name + ".png"))


def text_over_picture():
    target = background(0.5)
    whole = np.zeros((H, W, 3))
    whole[20:80, 30:130] = picture(100, 60)
    target = blend(target, whole, box((30, 20, 100, 60)) * 0.9)
    save("text-over-picture", blend(target, np.ones(3), text_coverage(60, 40)))


def flight(position):
    t = position / 4

    def between(a, b):
        return a + (b - a) * t

    dst = (between(10.25, 20), between(60, 10), between(30, 120), between(30, 80))
    src = (between(1 / 6, 0), 0, between(2 / 3, 1), 1)
    part = np.clip((PIXELS - dst[:2]) / dst[2:], 0, 1)
    uv = np.array(src[:2]) + part * src[2:]
    small = smooth(picture(36, 24), uv, src, dst)
    full = smooth(picture(90, 60), uv, src, dst)
    color = encode(small * (1 - t) + full * t)
    coverage = np.minimum(box(dst), rounded(dst, between(8, 0))) * between(0.8, 1)
    save(f"flight-{position}", blend(background(t), color, coverage))


text_over_picture()
for index in range(5):
    flight(index)
