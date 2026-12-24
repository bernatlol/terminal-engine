"""What the package does that only CPython can get wrong: its collector, finalizers, cycles,
threads, exceptions and the watchdog. What it shares with Tern is in `tests/conformance/`.

    python -m unittest discover -s engine/crates/te-py/tests

Needs the package installed (`pip install` of the wheel). Each case is a program of its own, run
with `python -m te run --headless`, or as `python game.py` with `headless=True`.
"""

import os
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path


class Case(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="te-test-")
        self.addCleanup(temporary.cleanup)
        self.folder = Path(temporary.name)

    def program(self, source, *options, plain=False, manifest=None):
        """Runs `source` as `game.py`; gives `(exit code, stdout, stderr)`."""
        (self.folder / "game.py").write_text(textwrap.dedent(source), "utf-8")
        if manifest is not None:
            (self.folder / "tern.toml").write_text(textwrap.dedent(manifest), "utf-8")
        command = [sys.executable]
        if not plain:
            command += ["-m", "te", "run", "--headless", "--frames", "2000", *options]
        command.append("game.py")
        done = subprocess.run(
            command,
            cwd=self.folder,
            env=dict(os.environ, TERN_DATA_DIR=str(self.folder / "data"), PYTHONUTF8="1"),
            capture_output=True,
            timeout=120,
            check=False,
        )
        return (
            done.returncode,
            done.stdout.decode("utf-8").replace("\r\n", "\n"),
            done.stderr.decode("utf-8").replace("\r\n", "\n"),
        )

    def passes(self, source, *options, **settings):
        code, out, err = self.program(source, *options, **settings)
        self.assertEqual(code, 0, err)
        self.assertEqual(err, "")
        return out


class Lifetime(Case):
    def test_detached_nodes_and_their_cycles_are_freed(self):
        out = self.passes(
            """
            import gc, weakref
            import te

            class Enemy(te.Node2D):
                died = te.Signal()

                def __init__(self):
                    super().__init__()
                    # Cycles through the node: a connection, a callback and a child.
                    self.died.connect(self.gone)
                    self.add(te.Node2D())

                def gone(self):
                    pass

            refs = []
            for i in range(200):
                e = Enemy()
                button = te.ui.Button("b", on_click=e.gone)
                e.add(button)
                refs += [weakref.ref(e), weakref.ref(button)]
            del e, button
            gc.collect()
            print(sum(r() is not None for r in refs))

            app = te.App()
            kept = weakref.ref(app.root.add(Enemy()))
            gc.collect()
            print(kept() is not None, len(app.root.children))
            app.root.remove(kept())
            gc.collect()
            print(kept() is None)
            """
        )
        self.assertEqual(out, "0\nTrue 1\nTrue\n")

    def test_a_queued_node_leaves_the_tree_and_goes(self):
        out = self.passes(
            """
            import gc, weakref
            import te

            class Coin(te.Node):
                def update(self, dt):
                    self.queue_free()

                def exit(self):
                    print("exit")

            app = te.App()
            coin = weakref.ref(app.root.add(Coin()))

            def update(dt):
                if te.frame == 3:
                    gc.collect()
                    print(coin() is None, app.root.children)
                    te.quit()

            app.root.add(te.Node()).update = update
            app.run()
            """
        )
        self.assertTrue(out.startswith("exit\nTrue ["), out)

    def test_finalizers_that_call_back_into_the_engine(self):
        out = self.passes(
            """
            import gc
            import te

            done = []

            class Noisy(te.Node):
                def __del__(self):
                    te.text(0, 0, "bye")
                    te.Node().add(te.Node())
                    done.append(self.name)

            class Held:
                def __call__(self):
                    pass

                def __del__(self):
                    te.beep()
                    done.append("callback")

            def draw():
                for i in range(20):
                    Noisy()
                if te.frame % 3 == 0:
                    gc.collect()

            timer = te.after(100, Held())
            timer.cancel()
            te.after(0.1, Held())
            te.after(0.5, te.quit)
            te.run(draw=draw)
            gc.collect()
            print(len(done) > 100, done.count("callback"))
            """
        )
        self.assertEqual(out, "True 2\n")

    def test_the_collector_on_another_thread(self):
        out = self.passes(
            """
            import gc, threading
            import te

            app = te.App()

            def update(dt):
                for i in range(20):
                    n = te.Node3D()
                    n.loop = [n, n.position, te.Image.new(2, 2, te.RED), te.Signal()]
                if te.frame % 5 == 1:
                    worker = threading.Thread(target=gc.collect)
                    worker.start()
                    worker.join()
                if te.frame == 20:
                    te.quit()

            gc.disable()
            app.root.add(te.Node()).update = update
            app.run()
            print("ok")
            """
        )
        self.assertEqual(out, "ok\n")

    def test_other_threads_can_print_and_log(self):
        code, out, err = self.program(
            """
            import logging, sys, threading
            import te

            def work():
                print("from a thread", flush=True)
                print("its errors", file=sys.stderr, flush=True)
                logging.warning("its log")

            def update(dt):
                worker = threading.Thread(target=work)
                worker.start()
                worker.join()
                te.quit()

            te.run(update)
            print("end")
            """
        )
        self.assertEqual((code, out), (0, "from a thread\nend\n"), err)
        self.assertEqual(err, "its errors\nWARNING:root:its log\n")

    def test_the_engine_belongs_to_one_thread(self):
        out = self.passes(
            """
            import threading
            import te

            node = te.Node2D()
            seen = []

            def work():
                for call in (te.cls, lambda: node.position, lambda: te.screen.width):
                    try:
                        call()
                    except RuntimeError as error:
                        seen.append(str(error))
                v = te.vec2(1, 2) + te.vec2(1, 1)
                seen.append(repr(v))

            worker = threading.Thread(target=work)
            worker.start()
            worker.join()
            print(len(seen), seen[0], seen[-1], sep="|")
            """
        )
        self.assertEqual(
            out, "4|te can only be used from the thread that used it first|vec2(2.0, 3.0)\n"
        )


class Errors(Case):
    def test_an_error_in_a_callback_comes_out_of_run_as_it_was(self):
        out = self.passes(
            """
            import traceback
            import te

            class Mine(Exception):
                pass

            raised = Mine("oh")

            def update(dt):
                raise raised

            try:
                te.run(update)
            except Mine as error:
                print(error is raised, traceback.extract_tb(error.__traceback__)[-1].name)
            # The window is closed, and another can open.
            te.run(lambda dt: te.quit())
            print("again")
            """
        )
        self.assertEqual(out, "True update\nagain\n")

    def test_an_uncaught_error_and_sys_exit(self):
        code, _, err = self.program(
            """
            import te

            def update(dt):
                raise KeyError("nope")

            te.run(update)
            """
        )
        self.assertEqual(code, 1)
        self.assertIn("line 5, in update", err)
        self.assertTrue(err.endswith("KeyError: 'nope'\n"), err)
        self.assertNotIn("te/_", err.replace("\\", "/"))
        code, _, err = self.program(
            """
            import sys
            import te

            te.run(lambda dt: sys.exit(3))
            """
        )
        self.assertEqual((code, err), (3, ""))

    def test_an_error_of_a_tween_says_the_line_that_started_it(self):
        code, _, err = self.program(
            """
            import te

            class Thing:
                size = 1.0

            thing = Thing()

            def start():
                te.tween(thing, "size", 2.0, 1.0)
                thing.size = "large"

            te.after(0, start)
            te.after(1, te.quit)
            te.run()
            """
        )
        self.assertEqual(code, 1)
        self.assertIn("line 10, in start", err)

    def test_async_functions_and_tasks(self):
        out = self.passes(
            """
            import asyncio
            import te

            async def bad():
                await asyncio.sleep(1)

            async def fails():
                await te.next_frame()
                raise ValueError("in a task")

            te.spawn(bad())
            try:
                te.run()
            except RuntimeError as error:
                print(str(error)[:45])
            te.spawn(fails())
            try:
                te.run()
            except ValueError as error:
                print(error)
            """
        )
        self.assertIn("in a task\n", out)

    def test_ctrl_c_from_outside_closes_the_window(self):
        if os.name == "nt":
            self.skipTest("signals of Unix")
        out = self.passes(
            """
            import os, signal
            import te

            def update(dt):
                if te.frame == 3:
                    os.kill(os.getpid(), signal.SIGINT)

            try:
                te.run(update)
            except KeyboardInterrupt:
                print("KeyboardInterrupt")
            """
        )
        self.assertEqual(out, "KeyboardInterrupt\n")

    def test_the_watchdog_stops_a_callback_that_does_not_come_back(self):
        code, out, err = self.program(
            """
            import te

            def update(dt):
                try:
                    while True:
                        pass
                except Exception:
                    print("caught")

            te.run(update)
            """,
            manifest="""
            [debug]
            watchdog_ms = 200
            """,
        )
        self.assertEqual((code, out), (1, ""))
        self.assertIn("script blocked", err)
        self.assertIn("in update", err)

    def test_no_watchdog_when_the_project_says_so(self):
        out = self.passes(
            """
            import time
            import te

            def update(dt):
                time.sleep(2.3)
                te.quit()

            te.run(update)
            print("done")
            """,
            manifest="""
            [debug]
            watchdog_ms = 0
            """,
        )
        self.assertEqual(out, "done\n")


class Programs(Case):
    def test_a_plain_program_can_run_without_a_terminal(self):
        out = self.passes(
            """
            import te
            frames = []

            def draw():
                frames.append(te.frame)
                te.cls()
                if len(frames) == 3:
                    te.debug.snapshot("out/shot.txt")
                    te.quit()

            te.run(draw=draw, headless=True, size=(20, 5))
            print(frames, te.screen.cols)
            """,
            plain=True,
        )
        self.assertEqual(out, "[0, 1, 2] 20\n")
        self.assertTrue((self.folder / "out" / "shot.txt").is_file())

    def test_without_a_terminal_it_says_so(self):
        code, _, err = self.program(
            """
            import te
            te.run(lambda dt: None)
            """,
            plain=True,
        )
        self.assertEqual(code, 1)
        self.assertIn("OSError: te.run: cannot use the terminal", err)
        self.assertIn("headless=True", err)

    def test_imports_of_the_submodules(self):
        out = self.passes(
            """
            import te
            import te.ui
            import te.shapes
            from te import *
            from te.ui import Button, Panel
            from te.shapes import Rect
            from te.physics import raycast
            from te.fs import exists

            print(Button is te.ui.Button, Rect(1, 2), callable(exists), ui.theme)
            te.ui.theme = "light"
            print(ui.theme, te.time, te.dt > 0, te.frame)
            """
        )
        self.assertEqual(out, "True Rect(1.0, 2.0) True dark\nlight 0.0 False 0\n")

    def test_the_options_of_the_command(self):
        out = self.passes(
            """
            import random, sys
            import te
            print(sys.argv[1:], te.screen.cols, random.random())
            """,
            "--size", "33x7", "--seed", "5",
        )
        self.assertEqual(out.split("\n")[0].rsplit(" ", 1)[1], "0.6229016948897019")
        for wrong in (["--keys", "1:nokey"], ["--mode", "hd"]):
            code, _, err = self.program("import te\n", *wrong)
            self.assertEqual(code, 2, err)


if __name__ == "__main__":
    unittest.main()
