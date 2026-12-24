"""Read by mypy, never run (see test_names.py): what the stubs must accept and refuse."""

import te


async def later() -> None:
    await te.wait(0.5)


def resized() -> None:
    video = te.media.Video("clip.mp4")
    video.play()
    video.seek(1.5)
    length: float | None = video.duration
    te.image(video, 0, 0, w=length or 10)
    te.after(1.5, resized)
    te.every(0.2, resized).cancel()
    te.spawn(later())
    half: float = te.remap(1.0, 0.0, 2.0, 0.0, 1.0)
    te.clamp(half, 0, 1)


# With --warn-unused-ignores, a line here that stops being an error fails the check.
te.after("1", resized)  # type: ignore[arg-type]
te.media.Video("clip.mp4").width = 1  # type: ignore[misc]
te.Event  # type: ignore[attr-defined]
