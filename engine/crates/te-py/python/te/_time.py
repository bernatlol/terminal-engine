"""Timers, tasks, tweens, what a task can await, and signals (`docs/API.md` §6 and §8)."""

from . import _core
from ._bind import bind
from ._runtime import NotCopied, Wait, is_coroutine


def wait(*args, **kwargs):
    return Wait("seconds", _core.wait_seconds(*args, **kwargs))


def next_frame(*args, **kwargs):
    bind(args, kwargs, "te.next_frame", ())
    return Wait("frame")


def until(*args, **kwargs):
    (test,) = bind(args, kwargs, "te.until", ("fn",), 1)
    if not callable(test):
        raise TypeError(f"te.until: fn must be callable, not {type(test).__name__}")
    return Wait("until", test)


class Tween(NotCopied):
    """What `te.tween` gives: it can be awaited and cancelled."""

    __slots__ = ("_te_id",)

    def __init__(self, number):
        self._te_id = number

    def __await__(self):
        return (yield Wait("tween", self._te_id))

    def cancel(self, *args, **kwargs):
        bind(args, kwargs, "Tween.cancel", ())
        _core.tween_cancel(self._te_id)

    @property
    def done(self):
        return _core.tween_done(self._te_id)


def tween(*args, **kwargs):
    return Tween(_core.tween(*args, **kwargs))


class Signal(NotCopied):
    """`te.Signal()`: functions connect to it, and tasks can await it. Written in a class body, it
    is one signal per object."""

    def __init__(self, *args, **kwargs):
        bind(args, kwargs, "Signal", ())
        self._te_ref = None
        # By the number of the connection, and so in their order.
        self._te_slots = {}
        # The connections by the hash of their function, which tells most others apart without
        # comparing them; `None` for those that cannot be hashed.
        self._te_by_hash = {}
        self._te_made = 0
        self._te_name = None

    def __set_name__(self, owner, name):
        self._te_name = name

    def __get__(self, obj, owner=None):
        if obj is None:
            return self
        if self._te_name is not None:
            table, key = obj.__dict__, self._te_name
        else:
            table, key = obj.__dict__.setdefault("_te_signals", {}), id(self)
        signal = table.get(key)
        if signal is None:
            signal = table[key] = Signal()
        return signal

    def _ref(self):
        if self._te_ref is None:
            self._te_ref = _core.new_signal()
        return self._te_ref

    def _find(self, function, hashed):
        """The connection of a function, as its number and the hash it is filed under. It runs
        the `__eq__` of the program, which may connect and disconnect meanwhile."""
        if hashed is None:
            # One without a hash may be equal to any.
            found = [(i, key) for key, ids in self._te_by_hash.items() for i in ids]
        else:
            found = [(i, key) for key in (hashed, None) for i in self._te_by_hash.get(key, ())]
        for number, key in sorted(found, key=lambda pair: pair[0]):
            connected = self._te_slots.get(number)
            if connected is not None and (connected is function or connected == function):
                return number, key
        return None

    @staticmethod
    def _hash(function):
        try:
            return hash(function)
        except TypeError:
            return None

    def connect(self, *args, **kwargs):
        (function,) = bind(args, kwargs, "Signal.connect", ("fn",), 1)
        if not callable(function):
            kind = type(function).__name__
            raise TypeError(f"Signal.connect: fn must be callable, not {kind}")
        hashed = self._hash(function)
        if self._find(function, hashed) is not None:
            return
        self._te_made += 1
        self._te_by_hash.setdefault(hashed, []).append(self._te_made)
        self._te_slots[self._te_made] = function

    def disconnect(self, *args, **kwargs):
        (function,) = bind(args, kwargs, "Signal.disconnect", ("fn",), 1)
        found = self._find(function, self._hash(function))
        if found is None:
            return
        number, key = found
        ids = self._te_by_hash.get(key)
        if ids is not None:
            if number in ids:
                ids.remove(number)
            if not ids:
                del self._te_by_hash[key]
        # Comparing may have disconnected it already.
        self._te_slots.pop(number, None)

    def emit(self, /, *args, **kwargs):
        if kwargs:
            raise TypeError("Signal.emit() takes no keyword arguments")
        ref = self._ref()
        # Those connected now: what connects or disconnects meanwhile counts from the next time.
        for function in list(self._te_slots.values()):
            result = function(*args)
            if result is not None and is_coroutine(result):
                result.close()
                raise TypeError(
                    "a function connected to a signal must be a plain function, not an async "
                    "one: start a coroutine with te.spawn()"
                )
        _core.signal_wake(ref, args)

    def __await__(self):
        return (yield Wait("signal", self._ref()))
