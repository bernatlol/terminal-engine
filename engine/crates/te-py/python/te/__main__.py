"""`python -m te run game.py`: runs a program with the options of `tern run`."""

import argparse
import os
import random
import sys
import types

from . import _core, _runtime


def _size(text):
    cols, x, rows = text.lower().partition("x")
    if not x or not cols.isdigit() or not rows.isdigit():
        raise argparse.ArgumentTypeError(
            f"'{text}' is not a size in cells: write something like 80x24"
        )
    return int(cols), int(rows)


def _allow(text):
    name, equals, path = text.partition("=")
    if name != "files" or not equals or not path:
        raise argparse.ArgumentTypeError("write files=PATH")
    return path


def _parser():
    parser = argparse.ArgumentParser(prog="python -m te", description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    run = commands.add_parser("run", help="run a program (a .py file, or a folder with main.py)")
    add = run.add_argument
    add("--headless", action="store_true", help="run without a terminal: virtual time, no window")
    add("--frames", type=int, metavar="N", help="stop after this many frames")
    add("--size", type=_size, metavar="COLSxROWS", help="the screen in cells, such as 80x24")
    add("--mode", help="the drawing mode: auto, ascii, half, quadrant, sextant, braille, ...")
    add("--colors", help="the colors: auto, truecolor, 256, 16 or mono")
    add("--snapshot", metavar="DIR", help="write the last frame to this folder; runs headless")
    add("--every", type=int, metavar="N", help="with --snapshot, also write every Nth frame")
    add("--keys", metavar="SPEC", help='keys of a headless run, as "10:space,20:+right"')
    add("--seed", type=int, metavar="N", help="the seed of `random` (0 in headless runs)")
    add("--no-reload", action="store_true", help="do not reload files that change")
    add("--no-audio", action="store_true", help="run without sound")
    add("--allow", type=_allow, action="append", metavar="files=PATH",
        help="allow a file or folder without asking")
    add("--overlay-on-error", action="store_true",
        help="with --snapshot, draw the error screen into the picture of a script that fails")
    add("file", nargs="?", default="", help="the program")
    add("args", nargs=argparse.REMAINDER, help="what it finds in sys.argv")
    return parser


def _script(path):
    if os.path.isdir(path or "."):
        return os.path.join(path, "main.py")
    return path


def _forget_modules(folder):
    """The modules of the program, so that they are read again."""
    package = os.path.dirname(os.path.abspath(__file__)) + os.sep
    for name, module in list(sys.modules.items()):
        file = getattr(module, "__file__", None)
        if (
            name != "__main__"
            and file
            and os.path.abspath(file).startswith(folder + os.sep)
            and not os.path.abspath(file).startswith(package)
            and "site-packages" not in file
        ):
            del sys.modules[name]


def _execute(path):
    """Reads and runs the program as `__main__`."""
    with open(path, "rb") as file:
        source = file.read()
    code = compile(source, path, "exec", dont_inherit=True)
    main = types.ModuleType("__main__")
    main.__file__ = path
    sys.modules["__main__"] = main
    exec(code, main.__dict__)


def _attempt(path):
    """Runs the program once: its exit code, or `None` to run it again (F5)."""
    error = None
    try:
        _execute(path)
    except _runtime.Restart:
        return None
    except SystemExit as exit:
        code = exit.code
        if code is None or isinstance(code, int):
            return code or 0
        sys.stderr.write(f"{code}\n")
        return 1
    except KeyboardInterrupt as interrupt:
        sys.stdout.flush()
        _core.close()
        sys.stderr.write(_runtime.report(interrupt))
        return 130
    except BaseException as failed:  # noqa: B036 - reported, as Python does
        error = failed
    if error is None:
        return 0
    sys.stdout.flush()
    status = 1
    # With the terminal still open, after F5, the error is shown there until it is put right.
    if _core.window_open():
        after = _core.show_error(error)
        if after == "restart":
            return None
        if after == "interrupted":
            status = 130
    _core.close()
    if isinstance(error, _core.Blocked):
        sys.stderr.write(
            "script blocked: it ran too long without coming back (watchdog_ms in tern.toml)\n"
        )
    sys.stderr.write(_runtime.report(error))
    if status == 130:
        sys.stderr.write("KeyboardInterrupt\n")
    return status


def _loop(path):
    """Runs the program until it ends without asking to start again."""
    path = os.path.abspath(path)
    was = _runtime.runner_active[0]
    _runtime.runner_active[0] = True
    try:
        with _runtime.Streams():
            while True:
                code = _attempt(path)
                if code is not None:
                    return code
                _core.restart()
                _forget_modules(os.path.dirname(path))
    finally:
        _runtime.runner_active[0] = was
        _core.close()


def again(path):
    """F5 in a program that was run as `python game.py`."""
    _core.restart()
    _forget_modules(os.path.dirname(path))
    return _loop(path)


def main(argv=None):
    options = _parser().parse_args(argv)
    path = _script(options.file)
    if not os.path.isfile(path):
        sys.stderr.write(f"error: cannot read {path}: no such file\n")
        return 2
    settings = vars(options).copy()
    settings["args"] = options.args
    headless = options.headless or options.snapshot is not None
    seed = options.seed if options.seed is not None else (0 if headless else None)
    try:
        _core.configure(os.path.abspath(path), settings)
    except (OSError, ValueError) as error:
        sys.stderr.write(f"error: {error}\n")
        return 2
    sys.argv = [options.file or path, *options.args]
    sys.path[0] = os.path.dirname(os.path.abspath(path))
    if seed is not None:
        random.seed(seed)
    try:
        return _loop(path)
    except KeyboardInterrupt:
        return 130


if __name__ == "__main__":
    sys.exit(main())
