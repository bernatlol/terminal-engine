# 006 · Choices in the 3D API where the design is silent

**Status:** accepted (2026-12-22)

## Context

`docs/DESIGN.md` §5.3 describes the software 3D renderer (`engine/crates/te-3d`) and `docs/API.md` §8 names its
main nodes and properties. Building the renderer showed five points that neither document settles:

- what `Camera3D.size` means for an orthographic camera;
- what the `angle` of a spot light measures;
- whether a billboard always faces the camera or can stay upright, and what "upright" means;
- what a scene with no lights looks like;
- how the raycaster treats looking up, down and rolling.

The Rust code in `te-3d` already makes these choices. This ADR records them so that the Tern and Python
bindings use the same meaning.

## Decision

1. **`Camera3D.size` is the height of the orthographic view in world units.** The width follows from the
   viewport aspect, which includes the pixel aspect (`camera.rs`, `half_extent`). The default is `10.0`. The
   view is centred on the camera, so a size of 10 shows 10 units from the bottom edge to the top edge.
2. **The `angle` of a spot light is the half-angle of its cone**, measured from the axis to the edge, in
   radians. It is clamped to `0..pi`. Inside the cone the light fades out between `0.8 * angle` and `angle`
   with a smoothstep, so the edge is soft (`light.rs`).
3. **`Billboard.upright` is a new field, `true` by default.** An upright billboard turns only around the world
   Y axis, like a tree, and stays vertical. With `upright = false` it uses the camera's own right and up
   vectors, so it tilts with the camera. Both kinds always face the camera (`render.rs`, `billboard_corners`).
4. **A scene with no lights is drawn at full brightness.** Each colour is multiplied by 1, so the material
   colour and its texture are shown as they are. Adding any light, even an ambient one, turns on the lighting
   model (`light.rs`, `lit: !lights.is_empty()`).
5. **The raycaster turns exactly with yaw, slides the picture for pitch, and ignores roll.** Pitch is clamped to
   plus or minus 1.2 radians and moves the horizon by `tan(pitch) * focal`, so walls stay vertical. The eye
   height is clamped to 0.02..0.98 of a wall, so the eye never sits on the floor or ceiling plane (`raycaster.rs`).
6. **The 3D renderer takes sines, cosines, tangents, arc tangents and exponentials from `libm`,** and `glam` is
   built with its `libm` feature. The C libraries of Windows and Linux round some of them differently (glibc's
   `tanf` of 30 degrees is one step away from the nearest value, for example), which was enough to change a pixel
   of a reference picture. `libm` is Rust code and gives the same bits everywhere, so the reference pictures are
   compared byte for byte on both systems.

7. **OBJ and MTL files are read by the engine's own reader (`wavefront.rs`), not by `tobj`.** `tobj` 4
   panics on a colour line with fewer than three numbers and on very large face indices, gives the texture
   coordinates of a corner to another one when only some faces of a mesh have them, and rejects a byte order
   mark, comments after the numbers and continued lines. The engine only needs `v`, `vt`, `vn`, `f`,
   `usemtl`, `mtllib` and, from materials, `newmtl`, `Kd`, `Ke` and `map_Kd`. A colour of one number is a
   gray, as in the MTL format; a material line that cannot be understood is left out, while a bad vertex or
   face is an error with its line number. No file may make `Mesh.load` panic: scripts will call it. Faces with
   a notch are cut into triangles corner by corner; convex ones, and those of more than 512 corners, are
   split in a fan from the first.
8. **`"flat"` and `"gouraud"` take the light from the whole triangle of the mesh, also when it is cut** at the
   edge of the view. Gouraud lights its three corners and blends them, so the light on a surface does not
   change when only the camera moves (`render.rs`). A lamp over the middle of a large triangle that does not
   reach its corners is not seen: use `"phong"`, or a mesh with more triangles.
9. **A model cannot take memory or time without limit.** The model and the files it names (materials and
   textures) are read only if they are ordinary files with something in them and of a sensible size: 512 MiB
   for the model, 16 MiB for all its material files together, 64 MiB for a texture. An empty file is refused
   because Linux calls the files it makes up under `/proc` empty while they give bytes without end, and the
   model and material readers also stop at the limit whatever the file said about its length. A texture longer
   than 2048 pixels on a side is made smaller, and all the textures of one model share 64 million pixels: what
   does not fit is made smaller, then left out with a warning. One file is loaded once, however it is called
   (`obj.rs`). The time the readers take grows with the size of the files, also for very long names and long
   runs of continued lines (`wavefront.rs`). A model has at most 2 million triangles: a triangle takes a few
   bytes in the file and over a thousand in memory, so the size of the file alone does not protect the
   machine.
10. **A model cannot make the loader reach the network.** A material file or texture whose name starts with two
    slashes or backslashes (`\\host\share`), or with `\??\`, is left out without asking the system whether it
    exists: on Windows that question alone hands the sign-in of the user to the host named (`obj.rs`). The path
    of the model itself, which the user or the script chooses, is not restricted.

## Consequences

- The Rust names are the source of truth. `docs/API.md` §8 now lists `Camera3D.size`, `Billboard` and the
  meaning of `angle`, and says that the raycaster ignores roll. Adding these names does not change any name
  already in the contract, so no existing script breaks.
- Scripts that set `size` on a perspective camera see no effect, as before; it matters only when
  `orthographic = true`.
- A light-free scene is always bright. A game that wants a dark room must add at least an ambient light with
  low energy.
- Looking straight up or down with the raycaster is limited to about 69 degrees, and the picture slides instead of
  tilting. This is the price of the Wolfenstein style: the walls stay correct, but the floor and ceiling are
  only approximate at the limits.
- `Billboard` has no binding yet. `tern view` reads models through `te-3d` directly; the Tern and Python names
  for billboards and spot lights must follow this ADR when they are added to `te-api`.
