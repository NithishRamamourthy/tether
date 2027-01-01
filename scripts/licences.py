"""Collects the licence texts of everything that is built into Tether's downloads, for a file beside them.

    python scripts/licences.py OUT.txt

It reads the sources that Cargo has downloaded, so run `cargo fetch --locked` first. It stops at a library whose
licence it cannot give in full, so that none is missed.
"""
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TARGETS = ["x86_64-pc-windows-msvc", "aarch64-linux-android"]
NAMES = re.compile(r"(licen[cs]e|copying|copyright|notice|ofl|ufl|hack-regular\.txt)", re.I)
NOT_TEXT = (".rs", ".toml", ".c", ".h", ".cc", ".go", ".pl", ".py", ".json", ".yml", ".html", ".png", ".ttf")
# Asks for nothing, not even for its own text.
FREE = "WTFPL"


def built_in():
    """The packages that end up in the programs, without those only used to build or test them."""
    found = {}
    for target in TARGETS:
        command = ["cargo", "metadata", "--locked", "--offline", "--format-version=1", "--filter-platform", target]
        data = json.loads(subprocess.run(command, cwd=ROOT, check=True, capture_output=True).stdout)
        packages = {p["id"]: p for p in data["packages"]}
        nodes = {n["id"]: n for n in data["resolve"]["nodes"]}
        ours = [p["id"] for p in data["packages"] if p["name"] in ("tether", "android") and p["source"] is None]
        assert len(ours) == 2, ours
        waiting, seen = ours, set()
        while waiting:
            at = waiting.pop()
            if at in seen:
                continue
            seen.add(at)
            for dep in nodes[at]["deps"]:
                if any(kind["kind"] is None for kind in dep["dep_kinds"]):
                    waiting.append(dep["pkg"])
        found |= {i: packages[i] for i in seen if packages[i]["source"]}
    return sorted(found.values(), key=lambda p: (p["name"], p["version"]))


def read(file):
    return file.read_text("utf-8", "replace").replace("\r\n", "\n").strip()


def texts(package):
    folder = Path(package["manifest_path"]).parent
    files = (f for f in sorted(folder.rglob("*")) if f.is_file() and NAMES.search(f.name))
    found = [read(f) for f in files if f.suffix.lower() not in NOT_TEXT]
    # A link to a file that did not come along is no text.
    return [text for text in found if len(text) > 40]


def standard(name):
    """The usual text of a licence, which comes with Rust's own documentation."""
    root = subprocess.run(["rustc", "--print", "sysroot"], check=True, capture_output=True, text=True).stdout.strip()
    return read(Path(root) / "share/doc/rust/licenses" / f"{name}.txt")


def main(out):
    groups = {}

    def add(text, name):
        names = groups.setdefault(re.sub(r"\s+", " ", text), (text, []))[1]
        if name not in names:
            names.append(name)

    packages = built_in()
    boost = next(t for p in packages if p["license"] == "BSL-1.0" for t in texts(p))
    for package in packages:
        licence = package["license"] or "see its text"
        name = f"{package['name']} {package['version']} ({licence})"
        found = texts(package)
        # Some come without a text. Where there is a choice, Tether takes them under Apache 2.0.
        if not found and "Apache-2.0" in licence:
            found = [standard("Apache-2.0")]
        elif not found and licence == "BSL-1.0":
            found = [boost]
        elif not found and licence == "MIT":
            holders = ", ".join(package["authors"]) or f"the authors of {package['repository']}"
            found = [standard("MIT").replace("<year> <copyright holders>", holders)]
        elif not found and licence != FREE:
            sys.exit(f"no licence text for {name}")
        for text in found or [f"{FREE}: no conditions."]:
            add(text, name)
    add(standard("Apache-2.0"), "The Rust standard library")
    add(standard("Apache-2.0"), "In the Android app: AndroidX, Jetpack Compose, Kotlin and ZXing")
    for font in ("Figtree", "Literata"):
        add(read(ROOT / f"android/licenses/{font}-OFL.txt"), f"The font {font}, in the Android app")
    add(standard("GPL-3.0-or-later"), "FFmpeg, whose licence, the LGPL 3.0 in FFmpeg-LICENSE.txt, builds on this one")

    line = "=" * 100
    parts = ["Licences of the software by others that is built into Tether. THIRD-PARTY.md in the repository says how\n"
             "Tether uses each. FFmpeg and the display driver also bring their own licence files along."]
    for text, names in sorted(groups.values(), key=lambda group: -len(group[1])):
        parts.append("\n".join([line, *names, line, "", text]))
    Path(out).write_text("\n\n\n".join(parts) + "\n", "utf-8", newline="\n")
    print(len(packages), "libraries,", len(groups), "texts")


if __name__ == "__main__":
    main(sys.argv[1])
