"""Writes the small test models. All of them were made for FastMedia, licence CC0-1.0.

Needs Pillow. Run from the repository root: python corpus/models/make.py

cube.glb     a cube with a letter F on each side, which shows a mirrored texture or a wrong corner
spheres.glb  one sphere drawn eight times, metal above and paint below, rougher to the right
cone.stl     binary, Z up: a plate with a cone near its right front corner
ring.ply     binary, a ring with a colour for each vertex and no normals
cloud.ply    text, points on a sphere
house.obj    walls and a red roof from house.mtl
"""

import colorsys
import io
import json
import math
import struct
from pathlib import Path

from PIL import Image, ImageDraw

FOLDER = Path(__file__).parent


def glb(name, document, binary):
    document = {"asset": {"version": "2.0", "generator": "make.py"}, **document}
    document["buffers"] = [{"byteLength": len(binary)}]
    text = json.dumps(document, separators=(",", ":")).encode()
    text += b" " * (-len(text) % 4)
    binary += b"\0" * (-len(binary) % 4)
    size = 12 + 8 + len(text) + 8 + len(binary)
    data = struct.pack("<4sII", b"glTF", 2, size)
    data += struct.pack("<I4s", len(text), b"JSON") + text
    data += struct.pack("<I4s", len(binary), b"BIN\0") + binary
    (FOLDER / name).write_bytes(data)


class Buffer:
    def __init__(self):
        self.data, self.views, self.accessors = b"", [], []

    def view(self, data):
        self.data += b"\0" * (-len(self.data) % 4)
        self.views.append({"buffer": 0, "byteOffset": len(self.data), "byteLength": len(data)})
        self.data += data
        return len(self.views) - 1

    def floats(self, rows):
        width = len(rows[0])
        data = b"".join(struct.pack(f"<{width}f", *row) for row in rows)
        columns = list(zip(*rows))
        accessor = {
            "bufferView": self.view(data), "componentType": 5126, "count": len(rows),
            "type": f"VEC{width}", "min": [min(c) for c in columns], "max": [max(c) for c in columns],
        }
        self.accessors.append(accessor)
        return len(self.accessors) - 1

    def indices(self, values):
        view = self.view(struct.pack(f"<{len(values)}H", *values))
        self.accessors.append(
            {"bufferView": view, "componentType": 5123, "count": len(values), "type": "SCALAR"}
        )
        return len(self.accessors) - 1

    def parts(self):
        return {"bufferViews": self.views, "accessors": self.accessors}


def letter():
    """Yellow at the upper left, blue at the lower right, and an F."""
    image = Image.new("RGB", (64, 64), (225, 225, 225))
    draw = ImageDraw.Draw(image)
    draw.rectangle((0, 0, 63, 63), outline=(40, 40, 40), width=2)
    draw.rectangle((2, 2, 13, 13), fill=(240, 200, 0))
    draw.rectangle((50, 50, 61, 61), fill=(20, 70, 220))
    draw.rectangle((22, 14, 29, 50), fill=(40, 40, 40))
    draw.rectangle((22, 14, 44, 21), fill=(40, 40, 40))
    draw.rectangle((22, 29, 40, 36), fill=(40, 40, 40))
    out = io.BytesIO()
    image.save(out, "PNG", optimize=True)
    return out.getvalue()


def cube():
    # For each side: to the right and up as seen from outside, and a tint.
    sides = [
        ((1, 0, 0), (0, 1, 0), (1, 1, 1)),
        ((0, 0, -1), (0, 1, 0), (1, 0.45, 0.45)),
        ((-1, 0, 0), (0, 1, 0), (1, 1, 0.4)),
        ((0, 0, 1), (0, 1, 0), (0.4, 1, 1)),
        ((1, 0, 0), (0, 0, -1), (0.45, 1, 0.45)),
        ((1, 0, 0), (0, 0, 1), (0.5, 0.5, 1)),
    ]
    positions, normals, uvs, colors, indices = [], [], [], [], []
    for right, up, tint in sides:
        out = (
            right[1] * up[2] - right[2] * up[1],
            right[2] * up[0] - right[0] * up[2],
            right[0] * up[1] - right[1] * up[0],
        )
        first = len(positions)
        for x, y in [(-1, -1), (1, -1), (1, 1), (-1, 1)]:
            positions.append(tuple(o + x * r + y * u for o, r, u in zip(out, right, up)))
            normals.append(out)
            uvs.append(((x + 1) / 2, (1 - y) / 2))
            colors.append(tint)
        indices += [first + i for i in (0, 1, 2, 0, 2, 3)]
    buffer = Buffer()
    attributes = {
        "POSITION": buffer.floats(positions), "NORMAL": buffer.floats(normals),
        "TEXCOORD_0": buffer.floats(uvs), "COLOR_0": buffer.floats(colors),
    }
    primitive = {"attributes": attributes, "indices": buffer.indices(indices), "material": 0}
    picture = buffer.view(letter())
    glb("cube.glb", {
        "scene": 0, "scenes": [{"nodes": [0]}], "nodes": [{"mesh": 0}],
        "meshes": [{"primitives": [primitive]}],
        "materials": [{"pbrMetallicRoughness": {
            "baseColorTexture": {"index": 0}, "metallicFactor": 0, "roughnessFactor": 0.6}}],
        "textures": [{"source": 0}],
        "images": [{"bufferView": picture, "mimeType": "image/png"}],
        **buffer.parts(),
    }, buffer.data)


def sphere(rows, columns):
    points, indices = [], []
    for row in range(rows + 1):
        for column in range(columns + 1):
            down, round_ = math.pi * row / rows, 2 * math.pi * column / columns
            ring = math.sin(down)
            points.append((ring * math.sin(round_), math.cos(down), ring * math.cos(round_)))
    for row in range(rows):
        for column in range(columns):
            a = row * (columns + 1) + column
            b = a + columns + 1
            if row > 0:
                indices += [a, b, a + 1]
            if row < rows - 1:
                indices += [a + 1, b, b + 1]
    return points, indices


def spheres():
    points, indices = sphere(24, 32)
    buffer = Buffer()
    attributes = {"POSITION": buffer.floats(points)}
    attributes["NORMAL"] = attributes["POSITION"]
    index = buffer.indices(indices)
    nodes, meshes, materials = [], [], []
    for row, (color, metal) in enumerate([([0.9, 0.62, 0.25, 1], 1), ([0.1, 0.3, 0.75, 1], 0)]):
        for column, roughness in enumerate([0.05, 0.3, 0.6, 1]):
            materials.append({"pbrMetallicRoughness": {
                "baseColorFactor": color, "metallicFactor": metal, "roughnessFactor": roughness}})
            number = len(nodes)
            meshes.append({"primitives": [
                {"attributes": attributes, "indices": index, "material": number}]})
            nodes.append({"mesh": number, "translation": [column * 2.2, -row * 2.2, 0]})
    glb("spheres.glb", {
        "scene": 0, "scenes": [{"nodes": list(range(8))}],
        "nodes": nodes, "meshes": meshes, "materials": materials, **buffer.parts(),
    }, buffer.data)


def cone():
    facets = []

    def polygon(*corners):
        facets.extend((corners[0], b, c) for b, c in zip(corners[1:], corners[2:]))

    low = [(0, 0, 0), (40, 0, 0), (40, 30, 0), (0, 30, 0)]
    high = [(x, y, 5) for x, y, _ in low]
    polygon(*reversed(low))
    polygon(*high)
    for i in range(4):
        j = (i + 1) % 4
        polygon(low[i], low[j], high[j], high[i])
    steps = 48
    ring = [
        (30 + 8 * math.cos(2 * math.pi * i / steps), 10 + 8 * math.sin(2 * math.pi * i / steps), 5)
        for i in range(steps)
    ]
    for i in range(steps):
        polygon(ring[i], ring[(i + 1) % steps], (30, 10, 30))
    data = b"cone of FastMedia".ljust(80) + struct.pack("<I", len(facets))
    for facet in facets:
        data += struct.pack("<12fH", 0, 0, 0, *(value for corner in facet for value in corner), 0)
    (FOLDER / "cone.stl").write_bytes(data)


def ring():
    around, across = 48, 24
    vertices, faces = b"", b""
    for i in range(around):
        for j in range(across):
            a, b = 2 * math.pi * i / around, 2 * math.pi * j / across
            far = 2 + 0.7 * math.cos(b)
            place = (far * math.sin(a), 0.7 * math.sin(b), far * math.cos(a))
            color = [int(255 * c) for c in colorsys.hsv_to_rgb(i / around, 0.75, 0.9)]
            vertices += struct.pack("<3f3B", *place, *color)
            at = lambda x, y: x % around * across + y % across
            corners = (at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1))
            faces += struct.pack("<B4i", 4, *corners)
    header = [
        "ply", "format binary_little_endian 1.0", "comment made for FastMedia",
        f"element vertex {around * across}",
        *(f"property float {axis}" for axis in "xyz"),
        *(f"property uchar {color}" for color in ("red", "green", "blue")),
        f"element face {around * across}", "property list uchar int vertex_indices", "end_header", "",
    ]
    (FOLDER / "ring.ply").write_bytes("\n".join(header).encode() + vertices + faces)


def cloud():
    count = 2000
    lines = []
    for i in range(count):
        y = 1 - 2 * (i + 0.5) / count
        turn = i * math.pi * (3 - math.sqrt(5))
        x, z = (math.sqrt(1 - y * y) * f(turn) for f in (math.sin, math.cos))
        color = [int(127.5 * (1 + value)) for value in (x, y, z)]
        lines.append("{:.4f} {:.4f} {:.4f} {} {} {}".format(x, y, z, *color))
    header = [
        "ply", "format ascii 1.0", f"element vertex {count}",
        *(f"property float {axis}" for axis in "xyz"),
        *(f"property uchar {color}" for color in ("red", "green", "blue")), "end_header",
    ]
    text = "\n".join(header + lines) + "\n"
    (FOLDER / "cloud.ply").write_text(text, newline="\n")


HOUSE = """# A house of 6 x 4, made for FastMedia
mtllib house.mtl
v -3 0 2
v 3 0 2
v 3 0 -2
v -3 0 -2
v -3 3 2
v 3 3 2
v 3 3 -2
v -3 3 -2
v -3 5 0
v 3 5 0
usemtl walls
f 1 2 6 5
f 3 4 8 7
f 2 3 7 10 6
f 4 1 5 9 8
f 4 3 2 1
usemtl roof
f 5 6 10 9
f 7 8 9 10
"""
LIST = """newmtl walls
Kd 0.75 0.7 0.6
Ns 10
newmtl roof
Kd 0.6 0.08 0.05
Ns 60
"""

cube()
spheres()
cone()
ring()
cloud()
(FOLDER / "house.obj").write_text(HOUSE, newline="\n")
(FOLDER / "house.mtl").write_text(LIST, newline="\n")
