"""Build a fresh Windows extension distribution with the selected editor SDK."""
import argparse
import json
import os
import shutil
import subprocess
from pathlib import Path
from hashlib import file_digest

HERE = Path(__file__).resolve().parent
TRIPLE = "x86_64-pc-windows-msvc"


def digest(path):
    with path.open("rb") as f:
        return file_digest(f, "sha256").hexdigest()


def check(value, message):
    if not value:
        raise RuntimeError(message)


def relocate_sdk(root):
    sdk = root / "sdk"
    paths = sdk / "jackdaw_sdk_link_paths.txt"
    if not paths.is_file():
        return
    local = sdk / "native-libs"
    original = paths.read_text(encoding="utf-8").splitlines()
    if not original:
        return
    check(
        local.is_dir() and len(original) == 1 and Path(original[0]).name == local.name,
        "Expected a self-contained SDK with one bundled native library directory",
    )
    paths.write_text(str(local.resolve()) + "\n", encoding="utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("sdk", "output", "key", "work"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--publisher", required=True)
    parser.add_argument("--sources", type=Path, default=HERE.parents[2])
    parser.add_argument("--catalog", type=Path, default=HERE / "plugins.json")
    args = parser.parse_args()
    sdk, out, work, key = (
        p.resolve() for p in (args.sdk, args.output, args.work, args.key)
    )
    catalog = args.catalog.resolve()
    projects = [
        (args.sources / p).resolve() for p in json.loads(catalog.read_text("utf-8-sig"))
    ]
    check(
        projects and len(projects) == len(set(projects)),
        "Empty or duplicate project list",
    )
    for p in projects:
        check((p / "Cargo.toml").is_file(), str(p))
    check(
        not out.exists() and not work.exists(), "Use fresh output and work directories"
    )
    check(
        key.is_file() and not key.is_relative_to(sdk), "Expected external signing key"
    )
    check(
        not out.is_relative_to(sdk) and not work.is_relative_to(out),
        "Overlapping directories",
    )
    target = Path(os.environ["CARGO_TARGET_DIR"])
    work.mkdir(parents=True)
    out.mkdir(parents=True)
    for pattern in (
        "*.exe",
        "*.dll",
        "*.dll.lib",
        "toolchain.txt",
        "Cargo.lock",
        "Start-Editor.ps1",
    ):
        for src in sdk.glob(pattern):
            shutil.copy2(src, out / src.name)
    shutil.copytree(sdk / "sdk", out / "sdk")
    relocate_sdk(out)
    env = os.environ.copy()
    tr = out / "sdk" / TRIPLE
    env.update(
        JACKDAW_CONFIG_DIR=str(out / "profile"),
        JACKDAW_SDK_DIR=str(out),
        PATH=os.pathsep.join(map(str, [out, tr, tr / "deps", env["PATH"]])),
    )

    def run(*cmd):
        subprocess.run(cmd, check=True, env=env)

    run(
        "cargo",
        "build",
        "--locked",
        "--manifest-path",
        HERE / "Cargo.toml",
        "-j1",
        "--config",
        "profile.dev.debug=0",
    )
    helper = target / "debug/jd_release_helper.exe"
    batch = work / "batch"
    batch.mkdir()
    lock = catalog.with_suffix(".lock")
    shutil.copyfile(lock, batch / "Cargo.lock")
    run(helper, "gen", out, batch, *(p.as_posix() for p in projects))
    check(
        digest(lock) == digest(batch / "Cargo.lock"),
        "Dependency graph changed. Review the generated Cargo.lock before publishing.",
    )
    build = env.copy()
    build.update(
        JACKDAW_SDK_DYLIB=str(tr / "jackdaw_sdk.dll"),
        JACKDAW_SDK_DEPS=str(tr / "deps"),
        JACKDAW_SDK_HOST_DEPS=str(out / "sdk/host-deps"),
        JACKDAW_SDK_EXTERN_MAP=str(batch / "plan.txt"),
        JACKDAW_SDK_LINK_PATHS=(batch / "links.txt").read_text(),
        RUSTC_WRAPPER=str(out / "jackdaw-rustc-wrapper.exe"),
        CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER="rust-lld",
    )
    subprocess.run(
        [
            "cargo",
            "build",
            "--release",
            "--examples",
            "--locked",
            "--manifest-path",
            batch / "Cargo.toml",
            "--target",
            TRIPLE,
            "-j1",
        ],
        env=build,
        check=True,
    )
    jd = out / "jd.exe"
    items = json.loads((batch / "receipt.json").read_text())
    check(len(items) == len(projects), "Incomplete build")
    packages = []
    for item in items:
        name, version = item["id"], item["version"]
        lib = target / TRIPLE / "release/examples" / (item["name"] + ".dll")
        pkg = work / f"{name}-{version}.jdext"
        run(
            jd,
            "extension",
            "pack",
            "--project",
            item["project"],
            "--library",
            lib,
            "--id",
            name,
            "--version",
            version,
            "--label",
            item["label"],
            "--publisher",
            args.publisher,
            "--key",
            key,
            "--out",
            pkg,
        )
        run(jd, "extension", "verify", pkg)
        run(jd, "extension", "enable", name)
        packages.append(pkg)
    run(helper, "stage", out, batch, *packages)
    index = json.loads((out / "extensions/active.json").read_text())["extensions"]
    check(set(index) == {i["id"] for i in items}, "Unexpected index")
    for item, pkg in zip(items, packages, strict=True):
        name = item["id"]
        entry = index[name]
        folder = out / "extensions" / name / item["version"]
        check(
            entry["version"] == item["version"]
            and digest(folder / entry["bundle"]) == digest(pkg),
            name,
        )
        item["dll_sha256"] = digest(folder / entry["library"])
        item["bundle_sha256"] = digest(pkg)
        del item["source"], item["project"]
    run(out / "jackdaw.exe", "check-extensions", "--expect", ",".join(index))
    (out / "plugins.json").write_text(json.dumps(items, indent=2), encoding="utf8")


if __name__ == "__main__":
    main()
