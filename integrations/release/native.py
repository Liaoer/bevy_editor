"""Stage ShanHaiWu's Release artifacts from cargo's JSON build output."""
import argparse
import json
import shutil
from pathlib import Path
from tempfile import TemporaryDirectory
from release import check, digest

TOOLS = {"ShanHaiWu": "bin", "compile_building_recipe": "example"}


def artifacts(log):
    paths = {}
    finished = False
    for line in log:
        if not line.startswith("{"):
            continue
        event = json.loads(line)
        if event["reason"] == "build-finished":
            check(event["success"], "Failed Cargo build")
            finished = True
        if event["reason"] != "compiler-artifact" or not event["executable"]:
            continue
        name = event["target"]["name"]
        if name not in TOOLS:
            continue
        check(not finished and name not in paths, "Ambiguous build proof")
        check(event["target"]["kind"] == [TOOLS[name]], name)
        profile = event["profile"]
        check(
            not profile["test"]
            and not profile["debug_assertions"]
            and str(profile["opt_level"]) != "0",
            "Expected optimized Release artifacts",
        )
        exe = Path(event["executable"])
        root = exe.parent if TOOLS[name] == "bin" else exe.parent.parent
        check(
            root.name == "release" and exe.name == name + ".exe",
            "Unexpected executable path",
        )
        paths[name] = exe
    check(finished and paths.keys() == TOOLS.keys(), "Incomplete native build")
    check(
        paths["ShanHaiWu"].parent / "examples"
        == paths["compile_building_recipe"].parent,
        "Mixed targets",
    )
    return paths


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("release", type=Path)
    parser.add_argument("log", type=Path)
    args = parser.parse_args()
    out = args.release.resolve(strict=True)
    check(
        (out / "plugins.json").is_file() and not (out / "tools").exists(),
        "Expected fresh verified plugin bundle",
    )
    with args.log.open(encoding="utf-8-sig") as f:
        paths = artifacts(f)
    with TemporaryDirectory(dir=out) as tmp:
        stage = Path(tmp) / "tools"
        stage.mkdir()
        hashes = {}
        for exe in paths.values():
            dest = stage / exe.name
            shutil.copyfile(exe, dest)
            hashes[exe.name] = digest(dest)
            check(hashes[exe.name] == digest(exe), "Copy mismatch")
        (stage / "manifest.json").write_text(json.dumps(hashes, indent=2))
        stage.rename(out / "tools")


if __name__ == "__main__":
    main()
