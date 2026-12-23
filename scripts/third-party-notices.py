"""Writes THIRD-PARTY-NOTICES.txt: the licenses of every library that ends up in Kaye.

    python scripts/third-party-notices.py

Run it from the project folder when Cargo.lock changes. It reads what cargo has already
downloaded, so nothing is fetched apart from missing crates.
"""
import json
import re
import subprocess
from collections import defaultdict
from pathlib import Path

TARGETS = ["x86_64-pc-windows-msvc", "aarch64-apple-darwin", "x86_64-apple-darwin"]
NAMES = re.compile(r"(licen[sc]e|copying|copyright|notice|unlicense|ofl)", re.I)


def shipped():
    """Every crate that's linked into the program, and not only used to build or test it."""
    found = {}
    for target in TARGETS:
        out = subprocess.run(
            ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target],
            capture_output=True, check=True,
        ).stdout
        data = json.loads(out)
        packages = {p["id"]: p for p in data["packages"]}
        nodes = {n["id"]: n for n in data["resolve"]["nodes"]}
        todo = [i for i, p in packages.items() if p["name"] == "kaye"]
        seen = set()
        while todo:
            at = todo.pop()
            if at in seen:
                continue
            seen.add(at)
            todo += [d["pkg"] for d in nodes[at]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
            # Luau's C++ comes in as a build dependency of mlua's, but it's compiled into Kaye.
            todo += [d["pkg"] for d in nodes[at]["deps"] if packages[d["pkg"]]["name"].startswith("luau0")]
        found |= {i: packages[i] for i in seen if packages[i]["name"] != "kaye"}
    return sorted(found.values(), key=lambda p: (p["name"], p["version"]))


def texts(package):
    """The license files a crate comes with, however deep they are."""
    root = Path(package["manifest_path"]).parent
    files = [f for f in root.rglob("*") if f.is_file() and NAMES.search(f.name) and f.suffix.lower() in ("", ".txt", ".md", ".mit", ".apache")]
    files = [f for f in files if f.stat().st_size < 100_000 and not {"src", "tests", "examples"} & set(f.relative_to(root).parts[:1])]
    return [f.read_text("utf-8", "replace").replace("\r\n", "\n").strip() for f in sorted(files)]


def main():
    packages = shipped()
    # Copies that only differ in spacing are listed once.
    users, first, missing = defaultdict(list), {}, []
    for package in packages:
        name = f"{package['name']} {package['version']}"
        found = texts(package)
        for text in found:
            text = first.setdefault(" ".join(text.split()), text)
            if name not in users[text]:
                users[text].append(name)
        if not found:
            missing.append(package)
    line = "=" * 78
    out = [
        "Kaye is built with the libraries below. Each one keeps its own license, and these are",
        "their notices. Where a library offers a choice of licenses, Kaye uses it under any of them.",
        "", "The source code of each library, unchanged, is at the link beside it.", "",
    ]
    for p in packages:
        link = p["repository"] or f"https://crates.io/crates/{p['name']}"
        out.append(f"{p['name']} {p['version']}  ({p['license'] or 'see below'})  {link}")
    if missing:
        out += ["", line, "These come without a license file of their own. The licenses they name are printed in full further down:", ""]
        for p in missing:
            who = ", ".join(re.sub(r"\s*<[^>]*>", "", a) for a in p["authors"]) or f"the {p['name']} authors"
            out.append(f"{p['name']} {p['version']}: {p['license']}, by {who}")
    for text, names in sorted(users.items(), key=lambda x: (-len(x[1]), x[1])):
        out += ["", line, "For " + ", ".join(names), line, "", text]
    Path("THIRD-PARTY-NOTICES.txt").write_text("\n".join(out) + "\n", "utf-8", newline="\n")
    print(f"{len(packages)} libraries, {len(users)} license texts, {len(missing)} without a file")
    print("without:", ", ".join(f"{p['name']} ({p['license']})" for p in missing))


main()
