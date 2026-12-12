"""Check manifest boundaries and the selected SDK without compiling the editor."""
import json
import sys
import tomllib
from pathlib import Path

from release import HERE, check, digest, relocate_sdk

ROOT = HERE.parents[1]
ADAPTERS = {
    "jackdaw_extension_support": {
        "bevy",
        "jackdaw_commands",
        "jackdaw_bsn",
        "jackdaw_extension",
    },
    "jackdaw_asset_fields": {"bevy", "jackdaw_extension", "jackdaw_feathers"},
}


def read(path):
    with path.open("rb") as f:
        return tomllib.load(f)


def dependencies(doc):
    for section in ("dependencies", "dev-dependencies", "build-dependencies"):
        for alias, spec in doc.get(section, {}).items():
            yield spec.get("package", alias) if isinstance(spec, dict) else alias
    for platform in doc.get("target", {}).values():
        yield from dependencies(platform)
    if "workspace" in doc:
        yield from dependencies(doc["workspace"])


def boundaries():
    for name, allowed in ADAPTERS.items():
        path = HERE.parent / name.removeprefix("jackdaw_") / "Cargo.toml"
        doc = read(path)
        check(
            doc["package"]["name"] == name and doc["package"]["publish"] is False,
            str(path),
        )
        deps = set(dependencies(doc))
        check(
            deps <= allowed and "jackdaw_extension" in deps,
            f"{name} unexpected dependencies {deps-allowed}",
        )
    projects = [
        ROOT.parent / p for p in json.loads((HERE / "plugins.json").read_text())
    ]
    forbidden = set(ADAPTERS) | {"jd_release_helper"}
    ids = set()
    for project in projects:
        doc = read(project / "Cargo.toml")
        deps = set(dependencies(doc))
        check(
            "jackdaw_extension" in deps and "jackdaw_api_internal" not in deps,
            str(project),
        )
        package = doc["package"]
        forbidden.add(package["name"])
        key = package["metadata"]["jackdaw"]["id"]
        check(key not in ids, key)
        ids.add(key)
    for path in [
        ROOT / "Cargo.toml",
        *ROOT.glob("crates/*/Cargo.toml"),
        *ROOT.glob("editor/*/Cargo.toml"),
    ]:
        bad = forbidden.intersection(dependencies(read(path)))
        check(not bad, f"{path} links plugin packages {bad}")
    print("Host and adapter boundaries OK", len(ids))
    return ids


def verify(out):
    ids = boundaries()
    check(
        {i["id"] for i in json.loads((out / "plugins.json").read_text())} == ids,
        "Incomplete release",
    )
    sdk = read(out / "Cargo.lock")
    facade = {
        tuple(line.split()[:2])
        for line in (out / "sdk/manifest.txt").read_text().splitlines()
    }

    def versions(doc, name):
        return {
            (p["version"], p.get("source")) for p in doc["package"] if p["name"] == name
        }

    for path in [
        HERE / "plugins.lock",
        ROOT.parent / "townscaper_grid_bevy/editor/jackdaw/Cargo.lock",
    ]:
        lock = read(path)
        for name in ("glam", "bevy"):
            pinned = versions(lock, name)
            check(
                len(pinned) == 1
                and pinned <= versions(sdk, name)
                and all((name, version) in facade for version, _ in pinned),
                f"{path} {name} mismatches SDK",
            )
    tools = out / "tools"
    hashes = json.loads((tools / "manifest.json").read_text())
    check(
        set(hashes) == {"ShanHaiWu.exe", "compile_building_recipe.exe"}, "Missing tools"
    )
    for name, expected in hashes.items():
        check(digest(tools / name) == expected, name)
    print("Release identities OK")


if __name__ == "__main__":
    out = Path(sys.argv[1]).resolve(strict=True)
    verify(out)
    if sys.argv[2:] == ["--relocate"]:
        relocate_sdk(out)
    paths = (out / "sdk/jackdaw_sdk_link_paths.txt").read_text().splitlines()
    check(
        paths == [str(out / "sdk/native-libs")],
        "SDK refers to a different distribution",
    )
