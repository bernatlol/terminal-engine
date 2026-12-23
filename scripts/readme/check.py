"""Checks what the README page needs to stay whole. Only needs Pillow.

    python scripts/readme/check.py

- every relative link and picture of the page and its companion files exists, and so do the headings
  that links point at;
- every picture has alternative text and is at most 3 MB;
- no picture is left over in docs/readme/;
- every launcher and every example is named in the development notes;
- no frame of an animation is mostly black: someone who looks at that moment must see something.
"""

import re
import sys
from pathlib import Path
from urllib.parse import unquote

from PIL import Image, ImageSequence

ROOT = Path(__file__).resolve().parent.parent.parent
PAGES = [
    "README.md",
    "CONTRIBUTING.md",
    "CHANGELOG.md",
    "ROADMAP.md",
    "docs/DESIGN.md",
    "docs/DEVELOPMENT.md",
]
# Of a frame, how much may be darker than any color of the engine's screens that shows something.
MOST_BLACK = 0.4


def anchors(page: Path) -> set:
    """The names GitHub gives the headings of a page."""
    text = re.sub(r"^```.*?^```", "", page.read_text(encoding="utf-8"), flags=re.M | re.S)
    return {
        re.sub(r"[^\w\- ]", "", title.strip().lower()).replace(" ", "-")
        for title in re.findall(r"^#+\s+(.*)$", text, re.M)
    }


def black_share(frame: Image.Image) -> float:
    brightest = frame.convert("RGB").resize((200, 125)).split()
    pixels = zip(*(channel.tobytes() for channel in brightest))
    dark = sum(max(pixel) < 36 for pixel in pixels)
    return dark / (200 * 125)


def unlisted() -> list:
    """The launchers and examples that the development notes leave out: the README sends its
    reader there for the ones it does not name itself."""
    notes = (ROOT / "docs" / "DEVELOPMENT.md").read_text(encoding="utf-8")
    launchers = [path.name for path in sorted((ROOT / "play").glob("*.bat"))]
    examples = [path.name for path in sorted((ROOT / "examples" / "rust").iterdir())]
    return [
        f"docs/DEVELOPMENT.md: `{name}` is not listed"
        for name in launchers + examples
        if f"`{name}`" not in notes
    ]


def check() -> list:
    wrong, shown = unlisted(), set()
    for name in PAGES:
        page = ROOT / name
        text = page.read_text(encoding="utf-8")
        links = re.findall(r"\]\(([^)\s]+)\)", text) + re.findall(r'(?:href|src)="([^"]+)"', text)
        for link in links:
            if re.match(r"[a-z]+:", link):
                continue
            path, _, anchor = unquote(link).partition("#")
            target = (page.parent / path).resolve() if path else page
            if not target.exists():
                wrong.append(f"{name}: {link} does not exist")
            elif anchor and target.suffix == ".md" and anchor not in anchors(target):
                wrong.append(f"{name}: {link} points at no heading")
        for tag in re.findall(r"<img [^>]*>", text):
            source = re.search(r'src="([^"]+)"', tag).group(1)
            picture = ROOT / source
            shown.add(picture.resolve())
            if not re.search(r'alt="[^"]+"', tag):
                wrong.append(f"{name}: {source} has no alternative text")
    for picture in sorted((ROOT / "docs" / "readme").iterdir()):
        if picture.resolve() not in shown:
            wrong.append(f"{picture.name} is not shown on the page")
            continue
        if picture.stat().st_size > 3_000_000:
            wrong.append(f"{picture.name} is over 3 MB")
        with Image.open(picture) as image:
            if getattr(image, "n_frames", 1) == 1:
                continue
            for number, frame in enumerate(ImageSequence.Iterator(image)):
                share = black_share(frame)
                if share > MOST_BLACK:
                    wrong.append(f"{picture.name}: frame {number} is {share:.0%} black")
                    break
    return wrong


if __name__ == "__main__":
    problems = check()
    for problem in problems:
        print(problem)
    if problems:
        sys.exit(1)
    print("The README page is whole.")
