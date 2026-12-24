# tern run: --size 40x12 --frames 80 --keys "2:a,4:+right,9:-right,12:click@3,2,15:ctrl+s" --snapshot {out}
# What the loop calls, and when: nodes, input events, signals, timers, tasks and pausing.
import te
from te import Node, Node2D, Signal, ui, vec2


class Probe(Node2D):
    hit = Signal()

    def ready(self):
        print("ready", self.name)

    def update(self, dt):
        if te.frame in (3, 7):
            print("update", self.name, te.frame, round(dt, 4), round(te.time, 4))

    def fixed_update(self, dt):
        if te.frame == 5:
            print("fixed", self.name)

    def input(self, ev):
        print("input", self.name, ev.type, ev.key, ev.pressed, ev.x, ev.y, ev.col, ev.row,
              ev.button, ev.wheel, ev.text)
        if ev.type == "text":
            ev.consume()

    def draw(self):
        if te.frame == 1:
            print("draw", self.name, te.key_down("right"), te.mouse.col)
        te.circfill(10, 10, 4, te.RED)

    def exit(self):
        print("exit", self.name)


app = te.App(mode="half")
below = app.root.add(Probe(name="below"))
above = app.root.add(Probe(name="above", position=vec2(20, 4)))


def heard(*args):
    print("heard", args, te.frame)


above.hit.connect(heard)


async def story():
    print("start", te.frame)
    values = await above.hit
    print("awaited", values, te.frame)
    await te.wait(0.1)
    move = te.tween(above, "position", vec2(30, 10), 0.2, ease="back_out")
    await move
    print("moved", above.position, move.done, te.frame)
    app.paused = True
    te.after(0.1, lambda: print("never while paused"))
    await te.wait(0.1)
    print("never either")


task = te.spawn(story())


def watch(dt=None):
    pass


class Keeper(Node):
    def update(self, dt):
        if te.frame == 6:
            above.hit.emit(1, [2, "three"])
        if te.frame == 40:
            below.queue_free()
        if te.frame == 45:
            print(task.done, app.paused, [n.name for n in app.root.children])


app.root.add(Keeper())
timer = te.every(0.3, lambda: print("tick", te.frame))
pressed = []
ui.shortcut("ctrl+s", lambda: print("saved", te.frame))
app.root.add(Node()).update = lambda dt: pressed.append(te.key_pressed("a"))
app.run()
print(pressed.count(True), task.done)
task.cancel()
print(task.done)
