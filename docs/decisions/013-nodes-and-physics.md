# 013 · Node tree and physics

**Status:** accepted (2026-12-23)

## Context

`docs/DESIGN.md` §5.7 and §5.8 and `docs/API.md` §8 name the node types, signals and physics, but leave open how shapes
collide, how 2D and 3D share code, and what several names do exactly. The Tern and Python bindings
will expose the same Rust code, so these answers are part of the contract.

## Decision

### Physics (`te-physics`, our own, `f64`)

- Every shape is an axis-aligned box grown by a radius: `Rect` and `Box` (radius 0), `Circle` and `Sphere`
  (no box), `Capsule(r, h)` (a segment along Y; `h` is the total height). **Shapes are centered on their node
  and are not turned or scaled with it.**
- A 2D shape is a 3D one that is endlessly deep, so both share all the code. 2D and 3D are separate worlds.
- Movement is always a sweep of the shape, never a jump followed by a test, so nothing tunnels.
- The character controller does a level pass (walls, slopes, steps) and then a vertical pass (floor,
  ceiling), with defaults: steepest floor 46 degrees; step 0.3 and floor snapping 0.3 in 3D, 3 and 4 pixels
  in 2D; up is +Y in 3D and -Y in 2D.
- A round bottom (circle, sphere, capsule) that rests on the edge of a walkable top stands on it, as a box
  would, and rolls up or down over that edge. So a step is climbed at any speed and angle of approach, and going
  down stairs does not leave the floor.
- A slope is a box cut along a diagonal (`Shape::ramp`, slope tiles of a `TileMap`). The script API has no
  name for slopes yet; only Rust can make them.
- The collisions of a tile map are a grid over the rectangle around its solid tiles. If that rectangle has more
  than four million cells, the grid has no bounds and keeps only the chunks with tiles, so that one tile far
  away costs nothing.
- A body sees the layers of its `mask`. `dynamic` bodies only get gravity and stop on what they meet: no
  forces or pushing between bodies (`rapier`, if ever). Areas notice bodies, not tiles or areas. They test where bodies are after each
  step and do not sweep: a very fast body can cross a thin area unnoticed.

### Nodes (`te-scene`)

- Arena with generational identifiers. A node type is a Rust type implementing `NodeKind`; new types need no
  change to the tree (a `Control` node for interfaces can be added this way). The tree calls no user code: it queues `ready`, `exit` and
  emitted signals for its owner (`Stage` in Rust, `te-api` for scripts).
- `ready` runs once, children before parents; `exit` each time the node leaves the running tree.
- A node without a position (`Node`, `Timer`) is passed through: its children are placed relative to the
  nearest ancestor that has one.
- `find("A/B")` follows direct children (`..` is the parent); a bare name searches the whole subtree, nearest
  level first. `get_group` returns only nodes of the running tree, in the order they joined the group.
- A node that is freed, removed or paused in the middle of a frame gets no more frame methods in it. `exit`
  still runs; after `Tree::free`, which frees at once, the node is already gone when it does (`queue_free`,
  what scripts use, runs it first).
- `add` refuses a node that already has a parent, and cycles.
- `paused` stops a subtree: virtual methods, timers, animations, cameras, particles and dynamic bodies. Its
  bodies are still obstacles. `visible = false` only stops drawing.
- `z` of a 2D node is added to its parent's; equal values are drawn in tree order.
- `AnimatedSprite` animations repeat and emit `finished` at the end of each pass.
- `Camera2D` keeps its position in the middle of the screen; the first one in tree order is used.
  `follow(node, smooth)`: `smooth` is how fast it catches up, 0 being at once.
- `DirectionalLight` and `SpotLight` shine the way their node looks (-Z).
- `input(ev)` reaches the last node of the tree first and stops at the first that consumes it; paused nodes
  do not hear.
- An `AudioSource` only says what should sound; `Speakers` plays it. A spatial one is where its nearest
  ancestor with a position is, heard from the camera (ADR 009).

### Signals

- A cascade of emissions is cut off, with an error in the log, 128 emissions deep or after 100,000 handlers:
  nodes that answer each other cannot overflow the stack or hang the game.

### Time

- Logic steps only. `after(s)` is due `ceil(s * fixed_hz)` steps later; `every` does not drift and runs at
  most once per step; a coroutine first runs in the next step; a signal wakes coroutines in the next step.
  Everything due in one step runs in the order (due step, creation).
- In Rust a coroutine is a closure that returns `Step::Wait(..)` or `Step::Done`. The scheduler is generic
  over what it calls and what it resumes, so the same one can drive Tern and Python coroutines. Tweens are
  not in it yet.

## Consequences

- No rotated boxes and no mesh colliders: levels are built from boxes, ramps and tiles.
- One `Tree` is followed by one `Space` (it consumes the list of changed nodes).
- A tile map with slopes, a moving platform that carries its rider, one-way platforms and `rapier` are not
  done.

Names of API.md section 8 that have no field on the Rust side:

- `Camera3D.renderer`: there is none yet. A stage always draws a node scene with the rasterizer (the
  raycaster draws grid maps, not nodes). Choosing a renderer per camera is left for when the API is
  exposed.
- `DirectionalLight(direction=...)`: a light shines the way its node looks, so the binding turns the node to
  look along `direction`.

## In the scripting API

The names that scripts use for these nodes are those of API.md section 8, in `te-api`:

- A node draws its own picture and then its `draw` method, in one order by `z` and tree order (`te-scene` gives
  that order, so that whoever draws can put something of its own at each node's place). `draw` uses screen
  coordinates.
- A body or an area starts with no shape, and without one it meets nothing. A `TileMap` without a tileset too.
- An area keeps the script object of each body inside it until `body_exited` has been called, so that a body
  that was freed is still given to it. An area that leaves the tree or loses its shape calls it for every body it
  had, and notices them again if it comes back.
- A ray or an overlap takes the body to leave out, since a ray from inside a body can meet it.
- Gravity has no script name. Slopes, one-way platforms and pushing between bodies are still not made.

