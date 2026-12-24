"""Programs of the package on a real terminal (a pseudo terminal of Unix): nothing but the engine
writes on the screen, the terminal is given back on every way out, and the error screen works.

    python -m unittest discover -s engine/crates/te-py/tests
"""

import os
import re
import select
import signal
import sys
import tempfile
import textwrap
import time
import unittest
from pathlib import Path

if os.name != "nt":
    import fcntl
    import pty
    import struct
    import termios

F5 = b"\x1b[15~"
# What leaves the screen of the game.
RESTORED = b"\x1b[?1049l"


def plain(data):
    """The text of what was written, without the sequences of the terminal."""
    text = data.decode("utf-8", "replace")
    text = re.sub(r"\x1b\[[0-9;?<>=]*[ -/]*[@-~]", " ", text)
    text = re.sub(r"\x1b\][^\x07\x1b]*(\x07|\x1b\\)", "", text)
    return re.sub(r"  +", " ", text)


@unittest.skipIf(os.name == "nt", "pseudo terminals of Unix")
class Terminal(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="te-pty-")
        self.addCleanup(temporary.cleanup)
        self.folder = Path(temporary.name)

    def write(self, source):
        (self.folder / "game.py").write_text(textwrap.dedent(source), "utf-8")

    def run_program(self, steps, runner=False):
        """Runs `game.py`. Each step is `(text to wait for, what to do then)`."""
        argv = [sys.executable] + (["-m", "te", "run"] if runner else []) + ["game.py"]
        pid, terminal = pty.fork()
        if pid == 0:
            os.chdir(self.folder)
            environment = dict(os.environ, TERM="xterm-256color")
            environment["TERN_DATA_DIR"] = str(self.folder / "data")
            environment["PYTHON_COLORS"] = "0"
            os.execve(argv[0], argv, environment)
        fcntl.ioctl(terminal, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
        self.terminal = terminal
        written = bytearray()
        seen = 0
        deadline = time.monotonic() + 60

        def read():
            if not select.select([terminal], [], [], 0.1)[0]:
                return
            try:
                chunk = os.read(terminal, 65536)
            except OSError:
                return
            written.extend(chunk)
            # A terminal answers the question about what it is.
            if b"\x1b[c" in chunk:
                os.write(terminal, b"\x1b[?62;22c")

        status = None
        steps = list(steps)
        while time.monotonic() < deadline:
            read()
            if steps:
                wanted, action = steps[0]
                if wanted in plain(bytes(written[seen:])):
                    seen = len(written)
                    steps.pop(0)
                    if callable(action):
                        action(pid)
                    else:
                        os.write(terminal, action)
            done, state = os.waitpid(pid, os.WNOHANG)
            if done:
                status = os.waitstatus_to_exitcode(state)
                read()
                break
        if status is None:
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)
        os.close(terminal)
        self.assertEqual(steps, [], plain(bytes(written))[-2000:])
        self.assertIsNotNone(status, "the program did not end")
        self.assertIn(RESTORED, bytes(written))
        return status, plain(bytes(written))

    def test_only_the_engine_writes_and_input_refuses(self):
        self.write(
            """
            import logging, sys, threading, time
            import te

            logging.basicConfig(format="%(message)s")
            ticks = [0]

            def work():
                while True:
                    time.sleep(0.005)
                    ticks[0] += 1
                    if ticks[0] % 20 == 0:
                        print("PRINTED-BY-A-THREAD")
                        logging.warning("LOGGED-BY-A-THREAD")

            def report(args):
                open("thread.txt", "w").write(repr(args.exc_value))

            threading.excepthook = report

            threading.Thread(target=work, daemon=True).start()
            steps = [0]

            def update(dt):
                steps[0] += 1
                if steps[0] == 3:
                    print("PRINTED-IN-GAME")
                    print("ERROR-IN-GAME", file=sys.stderr)
                    logging.warning("LOGGED-IN-GAME")
                    try:
                        input()
                    except RuntimeError as error:
                        open("input.txt", "w").write(str(error))
                if te.key_pressed("q"):
                    te.quit()

            def draw():
                te.text(1, 1, "ON-SCREEN")

            before = ticks[0]
            te.run(update, draw)
            print("AFTER", ticks[0] - before > 10, sys.stdout is sys.__stdout__)
            """
        )
        code, out = self.run_program([("ON-SCREEN", lambda pid: time.sleep(0.5)), ("", b"q")])
        self.assertEqual(code, 0, out)
        self.assertIn("AFTER True True", out)
        game = out[: out.index("AFTER True True")]
        game = game[game.index("ON-SCREEN") :]
        for leak in ("PRINTED-IN-GAME", "ERROR-IN-GAME", "LOGGED-IN-GAME", "BY-A-THREAD"):
            self.assertNotIn(leak, game)
        self.assertFalse((self.folder / "thread.txt").exists())
        self.assertIn("cannot be read", (self.folder / "input.txt").read_text())

    def test_the_error_screen_f5_and_a_file_that_does_not_compile(self):
        broken = "import te\ndef update(dt:\n"
        fixed = textwrap.dedent(
            """
            import te

            def update(dt):
                if te.key_pressed("q"):
                    te.quit()

            te.run(update, lambda: te.text(1, 1, "MENDED"))
            open("done.txt", "w").write("ok")
            """
        )
        failing = """
            import te

            def update(dt):
                raise ValueError("first-failure")

            te.run(update)
            """

        def rewrite(source):
            def act(pid):
                (self.folder / "game.py").write_text(source, "utf-8")
                os.kill(pid, 0)

            return act

        for runner in (False, True):
            with self.subTest(runner=runner):
                self.write(failing)
                steps = [
                    ("Esc quit", rewrite(broken)),
                    ("", F5),
                    ("SyntaxError", rewrite(fixed)),
                    ("", F5),
                    ("MENDED", b"q"),
                ]
                code, out = self.run_program(steps, runner)
                self.assertEqual(code, 0, out)
                self.assertEqual((self.folder / "done.txt").read_text(), "ok")
                (self.folder / "done.txt").unlink()

    def test_esc_on_the_error_screen_raises_the_error(self):
        self.write(
            """
            import te

            def update(dt):
                raise ValueError("first-failure")

            te.run(update)
            """
        )
        code, out = self.run_program([("Esc quit", b"\x1b")])
        self.assertEqual(code, 1, out)
        self.assertRegex(out.rstrip(), r"ValueError: first-failure$")

    def test_ctrl_c_typed_and_sent(self):
        self.write(
            """
            import te

            try:
                te.run(draw=lambda: te.text(1, 1, "WAITING"))
            except KeyboardInterrupt:
                raise SystemExit(5)
            """
        )
        for action in (b"\x03", lambda pid: os.kill(pid, signal.SIGINT)):
            code, out = self.run_program([("WAITING", action)])
            self.assertEqual(code, 5, out)

    def test_ctrl_c_typed_while_a_callback_goes_on(self):
        self.write(
            """
            import te

            def update(dt):
                open("looping", "w").close()
                while True:
                    pass

            try:
                te.run(update)
            except KeyboardInterrupt:
                raise SystemExit(5)
            """
        )
        (self.folder / "tern.toml").write_text("[debug]\nwatchdog_ms = 0\n")

        def press(pid):
            deadline = time.monotonic() + 20
            while not (self.folder / "looping").exists() and time.monotonic() < deadline:
                time.sleep(0.05)
            time.sleep(0.3)
            os.write(self.terminal, b"\x03")

        code, out = self.run_program([("", press)])
        self.assertEqual(code, 5, out)

    def test_a_loop_that_never_ends_is_stopped(self):
        self.write(
            """
            import te

            def update(dt):
                while True:
                    pass

            te.run(update)
            """
        )
        (self.folder / "tern.toml").write_text("[debug]\nwatchdog_ms = 300\n")
        code, out = self.run_program([("Esc quit", b"\x1b")])
        self.assertEqual(code, 1, out)
        self.assertIn("script blocked", out)

    def test_a_call_that_waits_is_stopped(self):
        self.write(
            """
            import threading
            import te

            def update(dt):
                threading.Event().wait()

            te.run(update)
            """
        )
        (self.folder / "tern.toml").write_text("[debug]\nwatchdog_ms = 300\n")
        code, out = self.run_program([("Esc quit", b"\x1b")])
        self.assertEqual(code, 1, out)
        self.assertIn("script blocked", out)

    def test_a_callback_that_cannot_be_stopped_gives_the_terminal_back(self):
        self.write(
            """
            import signal, time
            import te

            # Its own handler: the watchdog does not send it a signal.
            signal.signal(signal.SIGINT, lambda *args: None)

            def update(dt):
                time.sleep(60)

            te.run(update)
            """
        )
        (self.folder / "tern.toml").write_text("[debug]\nwatchdog_ms = 300\n")
        # `run_program` asserts that the screen of the game was left.
        code, out = self.run_program([])
        self.assertEqual(code, 1, out)
        self.assertIn("could not be stopped", out)

if __name__ == "__main__":
    unittest.main()
