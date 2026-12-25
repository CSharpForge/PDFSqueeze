"""Writes THIRD-PARTY-NOTICES.txt: the licences of every library built into the Windows app.

Run it after changing dependencies: python3 scripts/notices.py
"""

import json
import pathlib
import subprocess

TARGET = "x86_64-pc-windows-msvc"
root = pathlib.Path(__file__).resolve().parent.parent
subprocess.check_call(["cargo", "fetch", "--locked", "--target", TARGET], cwd=root)
meta = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", TARGET], cwd=root))
packages = {p["id"]: p for p in meta["packages"]}
nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}

# Only what ends up in the app: not build tools or test helpers.
used, queue = set(), [meta["resolve"]["root"]]
while queue:
    current = queue.pop()
    if current in used:
        continue
    used.add(current)
    queue += [d["pkg"] for d in nodes[current]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
used.remove(meta["resolve"]["root"])

texts, missing = {}, []
for package in sorted((packages[i] for i in used), key=lambda p: (p["name"], p["version"])):
    folder = pathlib.Path(package["manifest_path"]).parent
    label = f'{package["name"]} {package["version"]} ({package["license"] or "see text"})'
    files = sorted(f for f in folder.rglob("*") if f.is_file() and len(f.relative_to(folder).parts) <= 2
                   and f.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE", "LICENSEREF"))
                   and f.suffix not in (".rs", ".py"))
    files += sorted(f for f in (folder / "LICENSES").glob("*") if f.is_file() and f not in files)
    if not files:
        missing.append(f'{label} {package["repository"] or ""}')
    for file in files:
        text = "\n".join(line.rstrip() for line in file.read_text("utf-8", "replace").splitlines()).strip()
        texts.setdefault(text, []).append(label)

line = "=" * 80
out = ["CSharpForge PDF Compressor is built with these open-source libraries. Thank you to everyone who works on them.",
       "The user interface is made with Slint (https://slint.dev), under its royalty-free license.", ""]
if missing:
    out += ["These don't include a licence text of their own; the licence is the one named here:", ""]
    out += [f"  {m}" for m in missing] + [""]
for text, labels in sorted(texts.items(), key=lambda item: item[1][0]):
    out += [line, *dict.fromkeys(labels), line, "", text, ""]
(root / "THIRD-PARTY-NOTICES.txt").write_text("\n".join(out), "utf-8", newline="\n")
print(f"{len(used)} libraries, {len(texts)} different texts, {len(missing)} without a text")
print("\n".join(missing))
