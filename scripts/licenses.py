"""Collects the licences of every library built into the programs into THIRD-PARTY-LICENSES.txt."""
import glob, json, os, subprocess

os.chdir(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
meta = json.loads(subprocess.run(["cargo", "metadata", "--format-version", "1", "--filter-platform", "x86_64-pc-windows-msvc"], capture_output=True, check=True).stdout)
nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
seen, todo = set(), list(meta["workspace_members"])
while todo:
    i = todo.pop()
    if i in seen:
        continue
    seen.add(i)
    # Only what goes into the programs, not what builds them.
    todo += [d["pkg"] for d in nodes[i]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
texts, none = {}, []
for p in sorted((p for p in meta["packages"] if p["id"] in seen and p["source"]), key=lambda p: p["name"]):
    name = f'{p["name"]} {p["version"]} ({p["license"] or "see its text"}) {p["repository"] or ""}'.strip()
    dir = os.path.dirname(p["manifest_path"])
    found = sorted(f for f in glob.glob(os.path.join(glob.escape(dir), "*")) if os.path.isfile(f) and os.path.basename(f).upper().startswith(("LICEN", "COPYING", "NOTICE", "UNLICENSE")))
    if not found:
        none.append(name)
    for f in found:
        texts.setdefault(open(f, encoding="utf8", errors="replace").read().strip().replace("\r\n", "\n"), []).append(name)
line = "=" * 96
with open("THIRD-PARTY-LICENSES.txt", "w", encoding="utf8", newline="\n") as out:
    out.write("The programs are built with the libraries below, each under its own licence.\nMade by scripts/licenses.py.\n")
    if none:
        out.write("\nThese state their licence but carry no file with its text:\n" + "".join(f"  {n}\n" for n in none))
    for text, names in sorted(texts.items(), key=lambda t: t[1][0]):
        out.write(f"\n{line}\n" + "".join(f"{n}\n" for n in names) + f"{line}\n\n{text}\n")
print(len(seen), "packages,", len(none), "without a text")
