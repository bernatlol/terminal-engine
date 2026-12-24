#!/usr/bin/env python3
"""Runs the same programs in Tern and in CPython with the `te` package, headless, and compares
what they print and every picture they leave.

    python tests/conformance/run.py [--tern PATH] [--python PATH] [-k NAME]

The programs are the scripts of `tests/engine/` and of `cases/`, next to this file (their source
is valid Python and valid Tern, and is run as it is), and the examples of `examples/tern/`, each against the `main.py` next to its `main.tern`.
`--python` is an interpreter that has the package installed; `--tern` the `tern` binary.
"""

import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

# Keys that start each example and play it a little.
EXAMPLES = {
    "breakout": "2:space,10:space,20:+right,50:-right,60:+left,90:-left",
    "cube": "2:space,10:space,20:f,30:+left,50:-left,60:4,80:+w,90:-w",
    "fps": "2:space,10:+w,50:-w,60:+left,70:-left,80:space,90:m,100:r",
    "maze": "2:space,10:+up,50:-up,50:+left,70:-left,80:m,90:m,100:n",
    "music": "2:enter,20:p,30:p,40:n,50:-,60:+,70:r,90:b,110:p",
    "notes": "2:ctrl+n,5:a,10:enter,12:b,30:esc,40:ctrl+d,50:right,60:enter",
    "options": "2:space,10:+left,30:-left,40:esc,50:up,60:up,70:space,80:esc",
    "platformer": "2:space,10:+d,40:space,90:-d,100:r",
    "pong": "2:2,10:+w,10:+up,40:-w,60:-up,80:p,90:p",
    "snake": "2:space,20:down,40:right,60:up,80:p,90:p",
    "viewer": "2:right,10:+,20:+d,40:-d,50:c,60:x,70:2,80:left,90:0",
}


# Lines that test what only Tern does, left out of both runs: it limits its own `open` and `os` to
# the folders of `tern.toml`, and Python's are not the engine's to limit (docs/API.md, section 14).
ONLY_TERN = {
    "files": ('check(lambda: open("out.txt", "w"))', 'check(lambda: os.remove("tern.toml"))'),
}


def leave_out(path, lines):
    source = path.read_text("utf-8")
    for line in lines:
        assert line + "\n" in source, f"{path}: the line {line!r} is gone"
        source = source.replace(line + "\n", "")
    path.write_text(source, "utf-8", newline="\n")


def options(source):
    """The options of a script, as its `# tern run:` line writes them. A part in quotes is one."""
    for line in source.splitlines():
        if line.startswith("# tern run:"):
            out = []
            for at, part in enumerate(line[len("# tern run:") :].split('"')):
                out += [part] if at % 2 else part.split()
            return out
    return []


class Runner:
    def __init__(self, tern, python):
        self.commands = {
            "tern": [str(tern), "run", "--headless"],
            "python": [str(python), "-I", "-m", "te", "run", "--headless"],
        }

    def run(self, language, folder, script, args, data, base):
        command = self.commands[language] + args + [script]
        environment = dict(os.environ, TERN_DATA_DIR=str(data), PYTHONUTF8="1")
        done = subprocess.run(
            command, cwd=folder, env=environment, capture_output=True, timeout=300, check=False
        )
        out = done.stdout.decode("utf-8", "replace").replace("\r\n", "\n")
        err = done.stderr.decode("utf-8", "replace").replace("\r\n", "\n")
        # Each language runs in a folder of its own: its path is not a difference.
        out = out.replace(str(base), "<run>")
        return done.returncode, out, err


def pictures(folder):
    if not folder.is_dir():
        return {}
    return {file.name: file.read_bytes() for file in sorted(folder.iterdir())}


def compare(name, results, snapshots):
    """The differences between the two runs, as lines."""
    problems = []
    (tern_code, tern_out, tern_err), (py_code, py_out, py_err) = results
    if tern_code != 0:
        problems.append(f"tern failed with {tern_code}:\n{tern_err}")
    if py_code != tern_code:
        problems.append(f"python ended with {py_code}, tern with {tern_code}:\n{py_err}")
    if tern_out != py_out:
        import difflib

        diff = difflib.unified_diff(
            tern_out.splitlines(), py_out.splitlines(), "tern", "python", lineterm=""
        )
        problems.append("output differs:\n" + "\n".join(list(diff)[:40]))
    tern_pictures, py_pictures = (pictures(folder) for folder in snapshots)
    if sorted(tern_pictures) != sorted(py_pictures):
        problems.append(
            f"pictures differ: tern wrote {sorted(tern_pictures)}, python {sorted(py_pictures)}"
        )
    else:
        different = [f for f in tern_pictures if tern_pictures[f] != py_pictures[f]]
        if different:
            problems.append(f"pictures differ: {', '.join(different[:6])}")
    return problems


def script_case(runner, work, source_path):
    """A script of `tests/engine`, or a project folder there."""
    name = source_path.stem
    results, snapshots = [], []
    for language, suffix in (("tern", ".tern"), ("python", ".py")):
        base = work / language
        shutil.copytree(ROOT / "examples" / "assets", base / "examples" / "assets")
        folder = base / "tests" / "engine"
        folder.mkdir(parents=True)
        if source_path.is_dir():
            folder = folder / "project"
            shutil.copytree(source_path, folder)
            (folder / "data").mkdir(exist_ok=True)
            main = folder / "main.tern"
            if language == "python":
                main = main.rename(folder / "main.py")
        else:
            main = folder / (name + suffix)
            shutil.copy(source_path, main)
        if name in ONLY_TERN:
            leave_out(main, ONLY_TERN[name])
        snapshot = base / "snapshot"
        args = [a.replace("{out}", str(snapshot)) for a in options(main.read_text("utf-8"))]
        if "--frames" not in args:
            args += ["--frames", "20000"]
        results.append(runner.run(language, folder, main.name, args, base / "data", base))
        snapshots.append(snapshot)
    return compare(name, results, snapshots)


def example_case(runner, work, name, size):
    folder = ROOT / "examples" / "tern" / name
    results, snapshots = [], []
    for language, main in (("tern", "main.tern"), ("python", "main.py")):
        base = work / language
        project = base / name
        shutil.copytree(folder, project, ignore=shutil.ignore_patterns("__pycache__", "out"))
        snapshot = base / "snapshot"
        args = ["--frames", "150", "--every", "15", "--snapshot", str(snapshot)]
        args += ["--keys", EXAMPLES[name]]
        if size:
            args += ["--size", size]
        results.append(runner.run(language, project, main, args, base / "data", base))
        snapshots.append(snapshot)
    return compare(name, results, snapshots)


def cases():
    for path in sorted((ROOT / "tests" / "engine").iterdir()):
        if path.suffix == ".tern" or (path / "main.tern").is_file():
            yield path.stem, lambda r, w, p=path: script_case(r, w, p)
    for path in sorted((Path(__file__).parent / "cases").glob("*.py")):
        yield f"case {path.stem}", lambda r, w, p=path: script_case(r, w, p)
    for path in sorted((ROOT / "examples" / "tern").iterdir()):
        if (path / "main.tern").is_file():
            name = path.name
            for size in ("80x24", ""):
                label = f"example {name}" + (f" {size}" if size else "")
                yield label, lambda r, w, n=name, s=size: example_case(r, w, n, s)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    exe = "tern.exe" if os.name == "nt" else "tern"
    parser.add_argument("--tern", type=Path, default=ROOT / "engine" / "target" / "release" / exe)
    parser.add_argument("--python", default=sys.executable)
    parser.add_argument("-k", help="only the cases whose name has this in it")
    parser.add_argument("--keep", type=Path, help="keep the folders of the runs here")
    options_ = parser.parse_args()
    if not options_.tern.is_file():
        sys.exit(f"there is no {options_.tern}: cargo build --release -p tern-cli")
    probe = subprocess.run([options_.python, "-I", "-c", "import te"], capture_output=True)
    if probe.returncode != 0:
        sys.exit(f"{options_.python} cannot import te: install the wheel first")
    runner = Runner(options_.tern.resolve(), options_.python)
    failed = ran = 0
    with tempfile.TemporaryDirectory(prefix="te-conformance-") as temporary:
        root = options_.keep.resolve() if options_.keep else Path(temporary)
        for at, (label, case) in enumerate(cases()):
            if options_.k and options_.k not in label:
                continue
            work = root / f"{at:02}"
            shutil.rmtree(work, ignore_errors=True)
            work.mkdir(parents=True)
            problems = case(runner, work)
            ran += 1
            failed += bool(problems)
            print(f"{'FAIL' if problems else 'ok  '} {label}", flush=True)
            for problem in problems:
                print("     " + problem.replace("\n", "\n     "))
    print(f"{ran - failed} of {ran} the same in Tern and in Python")
    sys.exit(1 if failed or not ran else 0)


if __name__ == "__main__":
    main()
