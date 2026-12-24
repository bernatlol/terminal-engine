"""What the engine asks of Python that is simpler to say here, and the streams of a program.

Nothing here is part of the API of `te`.
"""

import builtins
import inspect
import io
import logging
import os
import signal
import sys
import threading
import traceback
import weakref

from . import _core

_HERE = os.path.dirname(os.path.abspath(__file__)) + os.sep


class Restart(BaseException):
    """F5 on the error screen: the program is to run again from the start."""


class ScriptBlocked(BaseException):
    """The watchdog stopped a callback that ran too long (`watchdog_ms` in tern.toml)."""

    def __str__(self):
        return (
            "script blocked: it ran too long without coming back (watchdog_ms in tern.toml)"
        )


class Wait:
    """What an `await` of something of the engine gives to the scheduler."""

    __slots__ = ("kind", "value")

    def __init__(self, kind, value=None):
        self.kind = kind
        self.value = value

    def __await__(self):
        return (yield self)


class NotCopied:
    """What `te` hands out stands for something of the engine: as in Tern, it is not copied."""

    __slots__ = ()

    def __reduce_ex__(self, protocol):
        raise TypeError(f"cannot copy or pickle a {type(self).__name__}")


class ReadOnly(property):
    """A property that can only be read, with the same message in every version of CPython."""

    def __set_name__(self, owner, name):
        self.name = name

    def __set__(self, obj, value):
        kind = type(obj).__name__
        raise AttributeError(f"property '{self.name}' of '{kind}' object has no setter")


# ----- Errors -----


def _ours(filename):
    return filename.startswith(_HERE) or filename == "<frozen runpy>"


def _frames(exc):
    """Where an exception went through, outside this package."""
    frames = [f for f in traceback.extract_tb(exc.__traceback__) if not _ours(f.filename)]
    site = getattr(exc, "_te_site", None)
    if site is not None:
        frames.insert(0, traceback.FrameSummary(site[0], site[1], site[2]))
    return frames


def report(exc):
    """The traceback of an exception as Python prints it, without the frames of this package."""
    frames = _frames(exc)
    lines = []
    if frames:
        lines.append("Traceback (most recent call last):\n")
        lines += traceback.format_list(frames)
    lines += traceback.format_exception_only(type(exc), exc)
    return "".join(lines)


def describe_error(exc):
    """`(message, traceback, frames, class, status)` of an exception, for the engine."""
    status = 0
    if isinstance(exc, SystemExit):
        kind = "exit"
        code = exc.code
        status = 0 if code is None else code if isinstance(code, int) else 1
        status &= 0x7FFFFFFF
    elif isinstance(exc, KeyboardInterrupt):
        kind = "interrupt"
    elif isinstance(exc, ScriptBlocked):
        kind = "blocked"
    elif isinstance(exc, Restart):
        kind = "restart"
    else:
        kind = "error"
    frames = [(f.filename, f.lineno or 0, f.name) for f in _frames(exc)]
    try:
        message = "script blocked" if kind == "blocked" else str(exc)
    except Exception:
        message = "<exception str() failed>"
    return message, report(exc), frames, kind, status


def call_site():
    """The line of the program that is running: an error of something that runs later says it."""
    frame = sys._getframe()
    while frame is not None:
        code = frame.f_code
        if not _ours(code.co_filename):
            return code.co_filename, frame.f_lineno, code.co_name
        frame = frame.f_back
    return None


def add_call_site(exc, site):
    exc._te_site = site
    if hasattr(exc, "add_note"):
        file, line, function = site
        exc.add_note(f'  File "{file}", line {line}, in {function}')


# ----- Objects -----


def is_coroutine(value):
    return inspect.iscoroutine(value)


def overrides(obj, name):
    """Whether an object defines `name` itself, and not only through a class of the engine."""
    if name in getattr(obj, "__dict__", ()):
        return True
    for klass in type(obj).__mro__:
        if name in klass.__dict__:
            return not klass.__dict__.get("_te_builtin", False)
    return False


def keep(owner, value):
    """`owner` keeps `value` alive, where Python's collector sees it."""
    owner.__dict__.setdefault("_te_kept", []).append(value)


def unkeep(owner, value):
    kept = owner.__dict__.get("_te_kept", ())
    for at in range(len(kept) - 1, -1, -1):
        if kept[at] is value:
            del kept[at]
            return


def downgrade(obj):
    """A weak reference, or what stands for one for an object that cannot be referenced so."""
    try:
        return weakref.ref(obj)
    except TypeError:
        return lambda: obj


def node_of(value):
    """The handle of a node object, or `None`."""
    return getattr(value, "__dict__", {}).get("_te_node")


def shape_of(value):
    return getattr(value, "__dict__", {}).get("_te_shape")


# ----- The streams of a program -----

_real = [None, None]


class _Stream(io.TextIOBase):
    """`sys.stdout` or `sys.stderr` while the engine watches them: to the real stream while there
    is no window, else to the console of the engine (F2) and its log."""

    def __init__(self, error):
        self._error = error

    @property
    def encoding(self):
        return "utf-8"

    @property
    def errors(self):
        return "replace"

    def writable(self):
        return True

    def close(self):
        """It stays usable: the interpreter closes streams as it ends."""

    def isatty(self):
        real = _real[self._error]
        return bool(real) and not _owned and real.isatty()

    def fileno(self):
        real = _real[self._error]
        if real is None or _owned:
            raise io.UnsupportedOperation("fileno")
        return real.fileno()

    def write(self, text):
        if not isinstance(text, str):
            raise TypeError(f"write() argument must be str, not {type(text).__name__}")
        here = _core.on_engine_thread()
        # With the terminal free, what needs no console goes straight to the real stream.
        if not _owned and (self._error or not here):
            real = _real[self._error]
            if real is not None:
                real.write(text)
        else:
            _core.console_write(text.encode("utf-8", "replace").decode("utf-8"), self._error)
        return len(text)

    def flush(self):
        if not self._error and _core.on_engine_thread():
            _core.console_flush()
        elif not _owned and _real[self._error] is not None:
            _real[self._error].flush()


_streams = (_Stream(False), _Stream(True))


def write_real(text):
    real = _real[0] or sys.__stdout__
    if real is not None:
        real.write(text)


def flush_real():
    real = _real[0] or sys.__stdout__
    if real is not None:
        real.flush()


class Streams:
    """Puts the engine's streams in the place of `sys.stdout` and `sys.stderr`."""

    def __enter__(self):
        self.saved = None
        if not isinstance(sys.stdout, _Stream):
            self.saved = sys.stdout, sys.stderr
            _real[0], _real[1] = self.saved
            flush_real()
            sys.stdout, sys.stderr = _streams
        return self

    def __exit__(self, *exc):
        if self.saved is not None:
            sys.stdout.flush()
            flush_real()
            sys.stdout, sys.stderr = self.saved
        return False


class _NoInput(io.TextIOBase):
    def _refuse(self, *args, **kwargs):
        raise RuntimeError(_REFUSED)

    read = readline = readlines = __next__ = _refuse

    def readable(self):
        return True

    def isatty(self):
        return False


_REFUSED = "input() and sys.stdin cannot be read while the game has the terminal"
_owned: list = []


def _refuse_input(*args, **kwargs):
    raise RuntimeError(_REFUSED)


def _loggers():
    yield logging.root
    for logger in list(logging.Logger.manager.loggerDict.values()):
        if isinstance(logger, logging.Logger):
            yield logger


def terminal_owned(owned):
    """The engine took the terminal or gave it back. While it has it, nothing may write to it or
    read from it."""
    if owned and not _owned:
        streams = Streams()
        streams.__enter__()
        saved = builtins.input, sys.stdin
        builtins.input, sys.stdin = _refuse_input, _NoInput()
        # A logging handler holds the stream it was made with.
        moved = []
        terminal = [s for s in (*_real, sys.__stdout__, sys.__stderr__) if s is not None]
        for logger in _loggers():
            for handler in logger.handlers:
                if type(handler) is logging.StreamHandler and any(
                    handler.stream is s for s in terminal
                ):
                    moved.append((handler, handler.stream))
                    handler.setStream(_streams[1])
        _owned.append((streams, saved, moved))
    elif not owned and _owned:
        streams, saved, moved = _owned.pop()
        for handler, stream in moved:
            handler.setStream(stream)
        builtins.input, sys.stdin = saved
        streams.__exit__(None, None, None)


# ----- The watchdog -----


def interrupt(thread):
    """Sends the thread of the engine a SIGINT, which ends a wait such as `time.sleep`. Only where
    that gives a `KeyboardInterrupt` in it: on Unix, on the main thread, with Python's own handler.
    Says whether it was sent."""
    if (
        not hasattr(signal, "pthread_kill")
        or thread != threading.main_thread().ident
        or signal.getsignal(signal.SIGINT) is not signal.default_int_handler
    ):
        return False
    signal.pthread_kill(thread, signal.SIGINT)
    return True


# ----- Forks -----


def forked():
    """In the child of a fork: if `te` had been used, the streams go back to the real ones."""
    if not _core.forked():
        return
    for handler, stream in [pair for owned in _owned for pair in owned[2]]:
        handler.stream = stream
    if _owned:
        builtins.input, sys.stdin = _owned[0][1]
    _owned.clear()
    if isinstance(sys.stdout, _Stream) and _real[0] is not None:
        sys.stdout = _real[0]
    if isinstance(sys.stderr, _Stream) and _real[1] is not None:
        sys.stderr = _real[1]


def leave_fork(error):
    """A fork made inside a callback cannot go back into the game: it ends here, with the status
    that the program asked for."""
    status, said = 0, None
    if isinstance(error, SystemExit):
        code = error.code
        if isinstance(code, int):
            status = code
        elif code is not None:
            status, said = 1, f"{code}\n"
    elif error is not None:
        status, said = 1, report(error)
    try:
        stream = sys.__stderr__
        # On a terminal it would be written over the parent's game.
        if said and stream is not None and not stream.isatty():
            stream.write(said)
            stream.flush()
        for stream in (sys.stdout, sys.stderr):
            if stream is not None:
                stream.flush()
    finally:
        os._exit(status & 0x7F)


if hasattr(os, "register_at_fork"):
    os.register_at_fork(after_in_child=forked)


# ----- The program -----


def main_script():
    """The file that was run, if there is one."""
    main = sys.modules.get("__main__")
    path = getattr(main, "__file__", None)
    if isinstance(path, str) and os.path.isfile(path):
        return os.path.abspath(path)
    return None


#: Set by `python -m te`, which runs the program again itself after F5.
runner_active = [False]


class Window:
    """Around the loop of a window (`te.run`, `app.run`): the engine's streams while it runs, and
    what F5 does afterwards."""

    def __enter__(self):
        self.streams = Streams().__enter__()
        return self

    def __exit__(self, kind, value, trace):
        self.streams.__exit__(kind, value, trace)
        # Under `python -m te` it is the runner that starts the program again.
        if kind is None or not issubclass(kind, Restart) or runner_active[0]:
            return False
        # F5 in a program run as `python game.py`: start it again with the runner, then end.
        from . import __main__ as runner

        script = main_script()
        if script is None:
            raise RuntimeError("te: only a program in a file can start again") from None
        raise SystemExit(runner.again(script)) from None


def _exit():
    _core.shutdown()


import atexit  # noqa: E402

atexit.register(_exit)
