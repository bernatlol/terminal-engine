# 008 · On Linux the terminal is also restored on signals, `abort` and `exit`

**Status:** accepted (2026-12-23)

## Context

The terminal must always be restored. On Linux only the destructor and the panic hook did it: SIGTERM, SIGHUP,
SIGQUIT and a SIGINT sent by another program ended the program in raw mode, on the alternate screen, with the mouse
being reported.

Restoring needs locks and memory, which a signal handler cannot use, and it writes to the terminal, which may have
stopped taking output.

## Decision

`te-term/src/signals.rs` (Unix only, with `signal-hook`, which `crossterm` already used, and `libc`):

- A thread receives the signals. For SIGINT, SIGTERM, SIGHUP, SIGQUIT, SIGUSR1, SIGUSR2, SIGALRM, SIGVTALRM, SIGPROF,
  SIGXCPU, SIGXFSZ and, on Linux, SIGIO, SIGPWR and SIGSTKFLT, it restores the terminal the normal way and then does
  the default action, so the program still ends by that signal.
- A restore does not wait for the frames, and nothing that leaves the screen is ever stuck in a write. A Linux pseudo
  terminal wakes a blocked write only when everything it holds has been read, some 20 KB: 20 seconds at 1 kB/s. So on
  Linux the terminal is opened a second time (`/proc/self/fd/1`), without blocking, and the writer thread sends the
  frames through that, waiting for room between two writes, where it sees that it has to stop. The sequences that
  leave the screen go the same way, and only one thread ever sends them: the one that takes the state of the terminal
  from "active".
- A terminal that is being read slowly nearly always has room for those few bytes, as long as they are written while it
  is still raw: with output processing on again it takes nothing until a whole block, 2 KB, has been read. So the
  screen is left first and the modes are put back after. With no room at all they are waited for up to three seconds,
  enough down to about 700 B/s. When the program is not ending or stopping, there is no limit: an ordinary exit waits
  for its terminal, as any program does.
- A terminal that takes no output holds a program that a signal is ending for those three seconds, and then only the
  modes are put back. One that does not take the sequences is not a reason to stop either: SIGTSTP is then ignored.
- If the normal restore takes more than one second (something else holds the standard output), the screen is left
  without it, with no locks and no memory.
- SIGTSTP leaves the engine screen and then stops the program. After SIGCONT the screen is set up again and drawn
  whole. In the background of a shell the terminal is left alone until the program is in the foreground again, which
  also covers SIGSTOP, which gives no warning. The stop is by SIGTSTP itself, so the kernel discards it when no shell
  could continue the program (`xterm -e`, a desktop launcher): the screen is then set up again at once. A SIGCONT
  that comes before the program has stopped cancels the stop, as it does by default: the handler passes each SIGTSTP
  on to the signal thread, which keeps it blocked while the screen is left, and the kernel discards a waiting stop
  when the program is continued. Only a SIGCONT that lands in the few microseconds in which the SIGTSTP itself is
  being delivered can be handled first, and then the program stays stopped until the next one.
- A program started in the background (`program &`) stops before it touches the terminal, while the signals still have
  their default actions, so `kill` ends it. Stopped halfway through the setup, a handled SIGTERM would only make the
  interrupted call try again and stop the program again.
- A closed terminal ends the program even when SIGHUP is ignored. `crossterm` reads a closed terminal in an endless
  loop, so the backend looks for the hang-up before reading, and if it was already reading, the SIGCONT that comes with
  every hang-up ends the program after one second.
- `abort()` (also after a stack overflow) is handled inside the signal handler, with system calls only. The writer
  sends no more of any frame, and then the screen is left. If another thread is already doing that, for a signal that
  came just before, the handler waits for it. `std::process::exit` is covered by `atexit`.
- A stack overflow is handled on the thread's alternate signal stack, and its `abort()` runs our handler on top of
  that. The stack the standard library makes can be too small for both on processors with large vector registers, so
  the thread that opens the terminal is given a larger one. Other threads keep theirs.
- A panic on any thread restores the terminal, as before. The backend then reports an error, so that the loop ends
  instead of running on a screen it no longer owns.
- Only signals with the default action are taken: one that is ignored (`nohup`) or handled by the host program is
  left as it is. A forked copy of the program gets the default actions back and does not restore the terminal, not
  even on a panic.

- While input is being read, on Linux, standard input is an open file of the program's own of the same terminal,
  which does not block (`/proc/self/fd/0`, put in the place of descriptor 0 and taken out again after the read).
  Pasted text is asked for apart from typing (bracketed paste), and `crossterm` reads until it has a whole event:
  from an input that blocks, a paste still on its way, or one whose end is lost, stopped the whole program, which
  then did not even see a SIGINT that the host handles. Between two reads the program, and what it starts, have the
  standard input they were given; a program started by another thread while the engine waits for input gets the
  one that does not block. The open file that the shell shares is never changed. Where this cannot be done (standard input is not a
  terminal, or cannot be opened again, and on other Unix systems) pastes are not asked for and arrive as keys.
  `crossterm` cannot be told to give up on a paste, so without its end the keys stay lost.

Handling the signals in the main loop was rejected: a game stuck in `update` could then not be ended at all.

## Consequences

- The handlers belong to the whole process and stay after the backend is closed; they then only do the default
  action.
- A program that hosts the engine and handles a signal itself (Python handles SIGINT) has to give its handler a
  chance to run during the loop, and has to close the backend or call `exit` when it ends. To do in the Python
  bindings.
- Still not covered: SIGKILL; a crash by SIGSEGV, SIGBUS, SIGILL, SIGFPE, SIGTRAP or SIGSYS; and the real-time
  signals. `reset` repairs the terminal by hand.
- A forked copy that goes on without `exec` and sets up a terminal of its own is restored on a panic and on exit, but
  not on signals: it gets the default actions back, and the handlers cannot simply be installed again (`signal-hook`
  installs each one once, and `crossterm`'s reader is shared with the parent too).
- If the terminal cannot be opened a second time (after `su` to another user), frames are written the usual way, and a
  slow terminal may be left with the engine screen on it.
- `crates/te-term/tests/linux_terminal.rs` checks all of this in real pseudo terminals.
- Windows is unchanged.
