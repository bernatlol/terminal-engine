"""Make the sample 3D models in examples/assets/: a textured crate and a low-poly house.

Each model is an .obj with its .mtl and small .png textures, written by this script from plain geometry.
Every face has its normal set to its outward direction, and its corners run counter-clockwise when seen
from outside. Each part is convex, so a face is outward when its normal points away from the centre of its
part; the generator flips any face that does not, and the check at the end reads the written files back and
verifies, without trusting the generator:

- each face's stated normal agrees with the winding of its corners and points away from its part's centre;
- every edge is used once in each direction (closed mesh with consistent winding);
- texture coordinates are in 0..1 and the materials, textures and normals exist.

Run from the repository root or anywhere: python scripts/make-sample-models.py
Needs Python with Pillow.
"""

from __future__ import annotations

import sys
from collections import Counter
from dataclasses import dataclass, field
from pathlib import Path

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "examples" / "assets"

Vec = tuple[float, float, float]
Face = tuple[list[Vec], list[tuple[float, float]]]
# A face and the material it uses instead of the one of its part.
Other = tuple[int, str]

UV_QUAD = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]
UV_TRI = [(0.0, 0.0), (1.0, 0.0), (0.5, 1.0)]


# Vector helpers ---------------------------------------------------------------------------------------

def sub(a: Vec, b: Vec) -> Vec:
    return (a[0] - b[0], a[1] - b[1], a[2] - b[2])


def dot(a: Vec, b: Vec) -> float:
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]


def unit(a: Vec) -> Vec:
    length = dot(a, a) ** 0.5
    return (a[0] / length, a[1] / length, a[2] / length)


def mean(points: list[Vec]) -> Vec:
    n = len(points)
    return (sum(p[0] for p in points) / n, sum(p[1] for p in points) / n, sum(p[2] for p in points) / n)


def newell(points: list[Vec]) -> Vec:
    """Unit normal of a planar polygon, by the right-hand rule: counter-clockwise seen from its tip."""
    nx = ny = nz = 0.0
    for i, a in enumerate(points):
        b = points[(i + 1) % len(points)]
        nx += (a[1] - b[1]) * (a[2] + b[2])
        ny += (a[2] - b[2]) * (a[0] + b[0])
        nz += (a[0] - b[0]) * (a[1] + b[1])
    return unit((nx, ny, nz))


# Geometry ---------------------------------------------------------------------------------------------

def box_uv(p: Vec, lo: Vec, hi: Vec, axis: int, side: float) -> tuple[float, float]:
    """Texture coordinates of a corner of a box face, so that the picture is upright seen from outside:
    on the four sides u goes to the right and v goes up."""
    x, y, z = ((p[i] - lo[i]) / (hi[i] - lo[i]) for i in range(3))
    if axis == 0:  # the sides facing -X and +X
        return (1.0 - z if side > 0 else z, y)
    if axis == 2:  # back and front
        return (x if side > 0 else 1.0 - x, y)
    return (x, 1.0 - z if side > 0 else z)  # top and bottom

@dataclass
class Part:
    """One named object, made of convex faces with one material (and a few exceptions)."""

    name: str
    material: str
    faces: list[Face] = field(default_factory=list)
    others: dict[int, str] = field(default_factory=dict)  # face number to material

    def box(self, lo: Vec, hi: Vec) -> None:
        for axis in range(3):
            u, v = (axis + 1) % 3, (axis + 2) % 3
            for side, value in ((-1.0, lo[axis]), (1.0, hi[axis])):
                corners = []
                for cu, cv in ((lo[u], lo[v]), (hi[u], lo[v]), (hi[u], hi[v]), (lo[u], hi[v])):
                    p = [0.0, 0.0, 0.0]
                    p[axis], p[u], p[v] = value, cu, cv
                    corners.append((p[0], p[1], p[2]))
                self.faces.append((corners, [box_uv(p, lo, hi, axis, side) for p in corners]))

    def polygon(
        self, points: list[Vec], uvs: list[tuple[float, float]] | None = None, material: str | None = None
    ) -> None:
        if material is not None:
            self.others[len(self.faces)] = material
        self.faces.append((list(points), list(uvs or (UV_QUAD if len(points) == 4 else UV_TRI))))

    def outward_faces(self) -> list[Face]:
        """Flip every face whose normal points at the centre of the part, so all normals point outward."""
        centre = mean([p for pts, _ in self.faces for p in pts])
        out: list[Face] = []
        for pts, uvs in self.faces:
            if dot(newell(pts), sub(mean(pts), centre)) < 0:
                pts, uvs = pts[::-1], uvs[::-1]
            out.append((pts, uvs))
        return out


def crate_parts() -> list[Part]:
    crate = Part("crate", "crate")
    crate.box((-0.5, 0.0, -0.5), (0.5, 1.0, 0.5))
    return [crate]


def house_parts() -> list[Part]:
    walls = Part("walls", "brick")
    walls.box((-1.0, 0.0, -1.0), (1.0, 1.2, 1.0))

    # Roof: a prism with a ridge along Z. Eaves at x = +-1, ridge at y = 1.9, gables flush with the walls.
    a, b, c, d = (-1.0, 1.2, -1.0), (1.0, 1.2, -1.0), (1.0, 1.2, 1.0), (-1.0, 1.2, 1.0)
    ridge_back, ridge_front = (0.0, 1.9, -1.0), (0.0, 1.9, 1.0)
    roof = Part("roof", "roof")
    roof.polygon([a, b, c, d])                       # underside, hidden by the walls
    roof.polygon([d, a, ridge_back, ridge_front])    # left slope
    roof.polygon([b, c, ridge_front, ridge_back])    # right slope
    # The gables are part of the walls: bricks of the same size as below, upright seen from outside.
    gable = [(0.0, 0.0), (1.0, 0.0), (0.5, 0.7 / 1.2)]
    roof.polygon([d, c, ridge_front], gable, "brick")  # front gable
    roof.polygon([b, a, ridge_back], gable, "brick")   # back gable

    door = Part("door", "door")
    door.box((-0.25, 0.0, 1.0), (0.25, 0.8, 1.08))
    return [walls, roof, door]


# Textures ---------------------------------------------------------------------------------------------

def crate_texture() -> Image.Image:
    img = Image.new("RGB", (64, 64), (170, 120, 70))
    d = ImageDraw.Draw(img)
    for y in (16, 32, 48):
        d.line([(0, y), (63, y)], fill=(105, 70, 38), width=2)
    d.line([(4, 4), (59, 59)], fill=(90, 60, 30), width=3)
    d.line([(59, 4), (4, 59)], fill=(90, 60, 30), width=3)
    d.rectangle([0, 0, 63, 63], outline=(90, 60, 30), width=4)
    return img


def brick_texture() -> Image.Image:
    img = Image.new("RGB", (64, 64), (200, 195, 180))
    d = ImageDraw.Draw(img)
    for row in range(4):
        offset = 0 if row % 2 == 0 else 16
        for i, x0 in enumerate(range(-offset, 64, 32)):
            shade = (i * 37 + row * 23) % 24
            d.rectangle([x0 + 1, row * 16 + 1, x0 + 30, row * 16 + 14], fill=(160 + shade, 70 + shade // 2, 48))
    return img


def roof_texture() -> Image.Image:
    img = Image.new("RGB", (64, 64), (80, 85, 95))
    d = ImageDraw.Draw(img)
    for row in range(8):
        offset = 0 if row % 2 == 0 else 8
        shade = ((row * 5) % 3) * 8
        for x0 in range(-offset, 64, 16):
            d.rectangle([x0, row * 8, x0 + 15, row * 8 + 7], fill=(70 + shade, 75 + shade, 88 + shade),
                        outline=(45, 48, 58))
    return img


def door_texture() -> Image.Image:
    img = Image.new("RGB", (32, 64), (120, 76, 38))
    d = ImageDraw.Draw(img)
    for x in range(0, 32, 8):
        d.line([(x, 0), (x, 63)], fill=(80, 50, 25), width=1)
    d.ellipse([22, 30, 26, 34], fill=(220, 190, 60))
    return img


# Writing ----------------------------------------------------------------------------------------------

def write_obj(path: Path, mtl_name: str, parts: list[Part]) -> None:
    lines = ["# Sample model made by scripts/make-sample-models.py. Do not edit by hand.", f"mtllib {mtl_name}"]
    next_vertex = 1
    next_normal = 1
    for part in parts:
        lines.append(f"o {part.name}")
        material = None
        for number, (pts, uvs) in enumerate(part.outward_faces()):
            wanted = part.others.get(number, part.material)
            if wanted != material:
                material = wanted
                lines.append(f"usemtl {material}")
            n = newell(pts)
            lines.extend(f"v {p[0]:.6f} {p[1]:.6f} {p[2]:.6f}" for p in pts)
            lines.extend(f"vt {u:.6f} {v:.6f}" for u, v in uvs)
            lines.append(f"vn {n[0]:.6f} {n[1]:.6f} {n[2]:.6f}")
            k = len(pts)
            base = next_vertex
            # Quads become two triangles; triangles stay as they are. Same winding, same normal.
            triangles = [(0, 1, 2), (0, 2, 3)] if k == 4 else [(0, 1, 2)]
            for tri in triangles:
                tokens = " ".join(f"{base + i}/{base + i}/{next_normal}" for i in tri)
                lines.append(f"f {tokens}")
            next_vertex += k
            next_normal += 1
    path.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")


def write_mtl(path: Path, materials: dict[str, str]) -> None:
    lines = ["# Materials of the sample models, made by scripts/make-sample-models.py."]
    for name, texture in materials.items():
        lines += [
            f"newmtl {name}",
            "Ka 1.000 1.000 1.000",
            "Kd 1.000 1.000 1.000",
            "Ks 0.100 0.100 0.100",
            "Ns 20.000",
            "d 1.000",
            "illum 2",
            f"map_Kd {texture}",
            "",
        ]
    path.write_text("\n".join(lines), encoding="utf-8", newline="\n")


# Checks -----------------------------------------------------------------------------------------------

def check_obj(path: Path) -> list[str]:
    """Read the written .obj back and return a list of problems (empty when all checks pass)."""
    problems: list[str] = []
    positions: list[Vec] = []
    uvs: list[tuple[float, float]] = []
    normals: list[Vec] = []
    objects: dict[str, list[list[tuple[int, int, int]]]] = {}
    current = None
    materials: set[str] = set()
    mtl_files: list[str] = []
    for raw in path.read_text(encoding="utf-8").splitlines():
        parts = raw.split()
        if not parts or parts[0] == "#":
            continue
        key = parts[0]
        if key == "v":
            positions.append((float(parts[1]), float(parts[2]), float(parts[3])))
        elif key == "vt":
            uvs.append((float(parts[1]), float(parts[2])))
        elif key == "vn":
            normals.append((float(parts[1]), float(parts[2]), float(parts[3])))
        elif key == "o":
            current = parts[1]
            objects.setdefault(current, [])
        elif key == "usemtl":
            materials.add(parts[1])
        elif key == "mtllib":
            mtl_files.append(parts[1])
        elif key == "f":
            corners = [tuple(int(i) - 1 for i in token.split("/")) for token in parts[1:]]
            objects[current].append(corners)
        else:
            problems.append(f"unknown line: {raw}")

    faces_checked = 0
    for name, faces in objects.items():
        if not faces:
            problems.append(f"{name}: no faces")
            continue
        centre = mean([positions[v] for face in faces for v, _, _ in face])
        edges: Counter[tuple[tuple[float, ...], tuple[float, ...]]] = Counter()
        for face in faces:
            # Triangles of a quad share its normal; check each triangle against the same stated normal.
            vs = [positions[v] for v, _, _ in face]
            stated = normals[face[0][2]]
            if abs(dot(stated, stated) - 1.0) > 1e-4:
                problems.append(f"{name}: normal is not unit length")
            geometric = newell(vs)
            if dot(geometric, stated) < 0.999:
                problems.append(f"{name}: stated normal does not match the winding of its corners")
            if dot(stated, sub(mean(vs), centre)) <= 0:
                problems.append(f"{name}: a face points inward")
            for _, t, _ in face:
                u, w = uvs[t]
                if not (0.0 <= u <= 1.0 and 0.0 <= w <= 1.0):
                    problems.append(f"{name}: texture coordinate outside 0..1")
            faces_checked += 1
            for i, v in enumerate(vs):
                a = tuple(round(c, 6) for c in v)
                b = tuple(round(c, 6) for c in vs[(i + 1) % len(vs)])
                edges[(a, b)] += 1
        for (a, b), count in edges.items():
            if count != 1 or edges.get((b, a), 0) != 1:
                problems.append(f"{name}: edge is not shared once in each direction")
                break

    for mtl in mtl_files:
        mtl_path = path.parent / mtl
        if not mtl_path.exists():
            problems.append(f"missing material file {mtl}")
            continue
        defined: set[str] = set()
        for raw in mtl_path.read_text(encoding="utf-8").splitlines():
            parts = raw.split()
            if parts and parts[0] == "newmtl":
                defined.add(parts[1])
            if parts and parts[0] == "map_Kd":
                texture = path.parent / parts[1]
                if not texture.exists():
                    problems.append(f"missing texture {parts[1]}")
                else:
                    with Image.open(texture) as img:
                        if img.format != "PNG":
                            problems.append(f"{parts[1]} is not a PNG")
        for used in materials - defined:
            problems.append(f"material {used} is not defined in {mtl}")
    print(f"  {path.name}: {len(objects)} objects, {faces_checked} faces, {len(positions)} vertices")
    return problems


def main() -> int:
    ASSETS.mkdir(parents=True, exist_ok=True)

    # Textures: small PNGs, one per material.
    crate_texture().save(ASSETS / "crate.png", optimize=True)
    brick_texture().save(ASSETS / "house-brick.png", optimize=True)
    roof_texture().save(ASSETS / "house-roof.png", optimize=True)
    door_texture().save(ASSETS / "house-door.png", optimize=True)

    write_mtl(ASSETS / "crate.mtl", {"crate": "crate.png"})
    write_obj(ASSETS / "crate.obj", "crate.mtl", crate_parts())

    write_mtl(
        ASSETS / "house.mtl",
        {"brick": "house-brick.png", "roof": "house-roof.png", "door": "house-door.png"},
    )
    write_obj(ASSETS / "house.obj", "house.mtl", house_parts())

    print("Checking the written files:")
    problems: list[str] = []
    for name in ("crate.obj", "house.obj"):
        problems += check_obj(ASSETS / name)
    if problems:
        print("FAILED:")
        for problem in problems:
            print(f"  - {problem}")
        return 1
    print("All checks passed.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
