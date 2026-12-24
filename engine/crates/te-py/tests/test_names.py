"""Every name of `docs/API.md`, as the engine lists them, is in the package, and the type stubs are
up to date."""

import subprocess
import sys
import unittest
from pathlib import Path

import te
from te import _core

# The types that the list names and `te` hands out without naming.
CLASSES = {
    "Event": _core.Event,
    "Task": _core.Task,
    "Voice": _core.Voice,
    "Bus": _core.Bus,
    "Ray": _core.Ray,
    "Synth": te.synth.Voice,
    "rect": type(te.rect(0, 0, 1, 1)),
    "Hit": te.physics.Hit,
    "Gamepad": te.Gamepad,
}
# What a `Hit` is given when it is made.
HIT = ("node", "point", "normal", "distance")


def exists(name):
    parts = name.split(".")
    if parts[0] == "te":
        found = te
        for part in parts[1:]:
            if found is te and part in ("time", "dt", "frame", "fps"):
                return True
            # An object such as `te.screen` is asked by its class, which needs no engine.
            holder = found if isinstance(found, (type, type(te))) else type(found)
            if not hasattr(holder, part):
                return False
            found = getattr(holder, part)
        return True
    if parts[0] == "ui":
        cls = te.ui._Widget if parts[1] == "Widget" else getattr(te.ui, parts[1])
        return hasattr(cls, parts[2])
    owner, member = parts
    if owner in ("vec2", "vec3", "vec4"):
        # Swizzles such as `v.xy` are only on an object.
        return hasattr(getattr(te, owner)(), member)
    if owner == "Hit":
        return member in HIT
    # `Timer` is both a node and what `te.after` gives.
    owners = [CLASSES[owner]] if owner in CLASSES else [getattr(te, owner)]
    if owner == "Timer":
        owners.append(_core.Timer)
    return any(hasattr(cls, member) for cls in owners)


class Names(unittest.TestCase):
    def test_every_name_of_the_api_is_there(self):
        missing = [name for name, _ in _core.api_names() if not exists(name)]
        self.assertEqual(missing, [])

    def test_the_stubs_are_what_the_generator_writes(self):
        crate = Path(__file__).resolve().parents[1]
        done = subprocess.run(
            [sys.executable, "-B", str(crate / "stubgen.py"), "--check"],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(done.returncode, 0, done.stderr)


if __name__ == "__main__":
    unittest.main()
