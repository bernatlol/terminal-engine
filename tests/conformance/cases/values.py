# Every method and property of the values, and what wrong calls say.
import copy

import te
from te import color, mat4, quat, vec2, vec3, vec4


def check(call):
    try:
        print(call())
    except Exception as e:
        print(type(e).__name__ + ":", e)


a, b = vec2(3, 4), vec2(1, 2)
print(a + b, a - b, a * b, a / b, a * 2, 2 * a, a + 1, 1 - a, 12 / a, -a, +a, a == b, a != b)
print(a.length(), a.length_sq(), a.normalized(), a.dot(b), a.distance(b), a.lerp(b, 0.25))
print(a.angle(), a.rotated(1.5), a.xy, a.yx, a.xx, list(a), a[1], a[-2], len(a))
c = vec3(1, 2, 3)
print(c.cross(vec3(0, 1, 0)), c.xz, c.zyx, c.z, c[2], c.copy(), vec3(c))
d = vec4(1, 2, 3, 4)
print(d, d.w, d.z, d.xyzw, d.length_sq(), vec4(d))
d.w = 9
d.z += 1
d[0] = 7
print(d)
for wrong in [
    lambda: vec2(1),
    lambda: vec2(1, 2, 3),
    lambda: vec2("a", 2),
    lambda: vec2(q=1),
    lambda: vec3(5),
    lambda: vec4(2),
    lambda: vec3(vec2(1, 2), 3),
    lambda: vec4(c, 1),
    lambda: a + "x",
    lambda: a + c,
    lambda: a[2],
    lambda: a[-3],
    lambda: a["x"],
    lambda: a.dot(1),
    lambda: a.dot(),
    lambda: a.dot(b, c),
    lambda: a.lerp(b),
    lambda: a.rotated("a"),
    lambda: a.cross,
    lambda: c.angle,
    lambda: c.rotated,
    lambda: a.z,
    lambda: a.missing,
    lambda: setattr(a, "x", "no"),
    lambda: vec2(0, 0) / vec2(1, 0),
    lambda: 1 / vec2(0, 0),
    lambda: a < b,
]:
    check(wrong)

a += vec2(1, 1)
a -= 1
a *= vec2(2, 2)
a /= 4
print(a)

q = quat.from_euler(0.1, 0.2, 0.3)
r = quat.look_at(vec3(1, 0, 0), vec3(0, 1, 0))
print(q, r, q.x, q.y, q.z, q.w, q == r, q == quat(), quat(0, 0, 0, 1) == quat())
print(q * r, q @ r, q @ vec3(1, 2, 3), q.slerp(r, 0.5), copy.copy(q) == q)
for wrong in [
    lambda: quat(1),
    lambda: quat(0, 0, 0, 0),
    lambda: quat("a", 0, 0, 0),
    lambda: quat.from_euler(1),
    lambda: quat.look_at(vec2(1, 0)),
    lambda: quat.look_at(vec3()),
    lambda: q.slerp(1, 0.5),
    lambda: q @ 2,
    lambda: q * vec2(),
    lambda: setattr(q, "x", 1),
]:
    check(wrong)

m = mat4.perspective(1.0, 1.5, 0.1, 100)
t = mat4.translation(vec3(1, 2, 3))
print(t, mat4.rotation(q), m @ t @ vec4(1, 2, 3, 1), t @ vec3(1, 1, 1), t.inverse())
for wrong in [
    lambda: mat4(1),
    lambda: mat4.perspective(1, 1, 1),
    lambda: mat4.perspective(1, 1, 5, 1),
    lambda: mat4.translation(1),
    lambda: mat4.rotation(1),
    lambda: t @ vec2(),
    lambda: t * 2,
]:
    check(wrong)

red = color("red")
print(red, red.rgb, color("#abc0ff").lerp(color(0, 0, 0, 0), 0.3), red == te.RED, red == "red")
for wrong in [
    lambda: color(),
    lambda: color("nope"),
    lambda: color(1, 2),
    lambda: color(1, 2, "3"),
    lambda: color(-1, 0, 0),
    lambda: color(1.5, 0, 0),
    lambda: red.lerp("x", 1),
    lambda: red.lerp(red),
    lambda: setattr(red, "r", 1),
    lambda: red + red,
]:
    check(wrong)

box = te.rect(1, 2, 3, 4)
print(box, box.contains((2, 3)), box.intersects(te.rect(0, 0, 2, 3)), box.intersects([9, 9, 1, 1]))
for wrong in [
    lambda: box.contains(1),
    lambda: box.intersects((1, 2)),
    lambda: te.rect(1, 2),
    lambda: te.rect("a", 2, 3, 4),
    lambda: te.rect(1, 2, 3, 4, 5),
]:
    check(wrong)

camera = te.Camera3D(position=vec3(0, 1, 5), current=True)
ray = camera.screen_to_ray(10, 10)
origin, direction = ray
print(origin, direction, ray.origin, ray.direction, ray.at(2), len(ray), ray[0] == origin)
check(lambda: ray[2])
check(lambda: ray.at())

for wrong in [
    lambda: te.lerp(1, 2),
    lambda: te.lerp("a", 1, 2),
    lambda: te.remap(1, 1, 1, 0, 1),
    lambda: te.sign("x"),
    lambda: te.approach(0, 1, -1),
    lambda: te.fbm(1, octaves=0),
    lambda: te.noise(),
    lambda: te.ease("linear"),
    lambda: te.deg(1, 2),
    lambda: te.clamp(x=1, low=0, high=2),
]:
    check(wrong)
print(te.clamp(15, 0, 10), te.clamp(-3, 0, 10), te.clamp(True, 0, 10), te.clamp(15, 0, 10.0), te.clamp(2.5, 0, 10))
check(lambda: te.clamp(1, 2, 0))
print(te.smoothstep(0, 1, 2), te.fbm(1.5, 2.5, z=1, octaves=2, lacunarity=3, gain=0.25))
