"""Computes the reference pictures of canvas.rs on the CPU. Needs numpy and Pillow."""

from pathlib import Path

import numpy as np
from PIL import Image

W, H = 160, 120
CANVAS = np.array([20, 22, 26]) / 255
SQUARES = np.array([0x4A, 0x5A]) / 255
CENTRE = np.array([80.3, 60.2])
PIXELS = np.stack(np.meshgrid(np.arange(W) + 0.5, np.arange(H) + 0.5), axis=-1)
TO_WORKING = np.array(
    [[0.6274039, 0.329283, 0.0433131], [0.0690973, 0.9195404, 0.0113623], [0.0163914, 0.0880133, 0.8955953]]
)


def decode(c):
    return np.where(c <= 0.04045, c / 12.92, ((np.maximum(c, 0.04045) + 0.055) / 1.055) ** 2.4)


def encode(c):
    c = np.clip(c, 0, 1)
    return np.where(c <= 0.0031308, c * 12.92, 1.055 * np.maximum(c, 0.0031308) ** (1 / 2.4) - 0.055)


def steps(c):
    """What an 8-bit texture stores."""
    return np.round(np.clip(c, 0, 1) * 255) / 255


def texture(width, height, has_alpha):
    """Linear light, premultiplied."""
    y, x = np.mgrid[0:height, 0:width]
    red = 40 + x * 200 // width
    green = 30 + y * 200 // height
    blue = 90 + 60 * ((x // 4 + y // 4) % 2)
    alpha = (55 + 200 * x // width if has_alpha else x * 0 + 255) / 255
    rgb = decode(np.stack([red, green, blue], axis=-1) / 255) * alpha[..., None]
    return np.concatenate([decode(steps(encode(rgb))), alpha[..., None]], axis=-1)


def load(texels, x, y):
    height, width = texels.shape[:2]
    return texels[np.clip(y, 0, height - 1), np.clip(x, 0, width - 1)]


def exact(texels, at):
    first = np.floor(at).astype(int)
    return load(texels, first[..., 0], first[..., 1])


def bilinear(texels, at, part=None):
    first = np.floor(at - 0.5).astype(int)
    part = at - 0.5 - first if part is None else part
    out = 0
    for dx, dy in [(0, 0), (1, 0), (0, 1), (1, 1)]:
        weight = (part[..., 0] if dx else 1 - part[..., 0]) * (part[..., 1] if dy else 1 - part[..., 1])
        out = out + load(texels, first[..., 0] + dx, first[..., 1] + dy) * weight[..., None]
    return out


def sharp(texels, at, zoom):
    part = np.clip((at - 1 - np.floor(at - 0.5)) * zoom + 0.5, 0, 1)
    return bilinear(texels, at, part)


def smooth(texels, at):
    first = np.floor(at - 0.5).astype(int)
    f = at - 0.5 - first
    weights = [
        f * (-0.5 + f * (1 - 0.5 * f)),
        1 + f * f * (-2.5 + 1.5 * f),
        f * (0.5 + f * (2 - 1.5 * f)),
        f * f * (-0.5 + 0.5 * f),
    ]
    out = 0
    for i in range(4):
        for j in range(4):
            weight = weights[i][..., 0] * weights[j][..., 1]
            out = out + load(texels, first[..., 0] + i - 1, first[..., 1] + j - 1) * weight[..., None]
    out = np.maximum(out, 0)
    out[..., 3] = np.minimum(out[..., 3], 1)
    return out


def half_size(texels):
    """The next mip of a texture with even sides."""
    mean = (texels[0::2, 0::2] + texels[1::2, 0::2] + texels[0::2, 1::2] + texels[1::2, 1::2]) / 4
    return np.concatenate([decode(steps(encode(mean[..., :3]))), mean[..., 3:]], axis=-1)


def grid(color, at, zoom):
    from_edge = (np.mod(at, 1) * zoom).min(axis=-1)[..., None]
    encoded = encode(color)
    dark = decode(encoded * 0.76)
    light = decode(encoded * 0.76 + 0.24)
    return np.where(from_edge < 1, dark, np.where(from_edge < 2, light, color))


def view(name, size, zoom, has_alpha=False, moving=False):
    size = np.array(size)
    corner = CENTRE - size * zoom / 2
    if not moving:
        corner = np.ceil(corner - 0.5)
    at = (PIXELS - corner) / zoom
    texels = texture(*size, has_alpha)
    if zoom == 0.25:
        color = exact(half_size(half_size(texels)), at / 4)
    elif zoom == 1:
        color = exact(texels, at)
    elif zoom < 4:
        color = smooth(texels, at)
    else:
        color = sharp(texels, at, zoom)
    odd = (PIXELS // 8).sum(axis=-1).astype(int) % 2
    behind = decode(SQUARES[odd])[..., None] * (1 - color[..., 3:])
    linear = color[..., :3] @ TO_WORKING.T + behind
    if zoom >= 8:
        linear = grid(linear, at, zoom)
    encoded = encode(linear @ np.linalg.inv(TO_WORKING).T)
    inside = np.clip(np.minimum(at, size - at) * zoom + 0.5, 0, 1).prod(axis=-1)[..., None]
    out = np.full((H, W, 4), 255, dtype=np.uint8)
    out[..., :3] = np.round((encoded * inside + CANVAS * (1 - inside)) * 255)
    Image.fromarray(out).save(Path(__file__).with_name(name + ".png"))


view("zoom-25", (480, 320), 0.25)
view("zoom-100", (120, 80), 1, has_alpha=True)
view("zoom-200", (60, 40), 2, has_alpha=True)
view("zoom-300", (40, 27), 3, has_alpha=True)
view("zoom-800", (15, 10), 8, has_alpha=True)
view("zoom-4800", (4, 3), 48, has_alpha=True)
view("moving-260", (45, 30), 2.6, moving=True)
view("moving-530", (22, 15), 5.3, has_alpha=True, moving=True)
