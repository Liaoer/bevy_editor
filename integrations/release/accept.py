import json, os, sys, subprocess, time, shutil, re, traceback, uuid, hashlib
from pathlib import Path
from urllib.request import Request, urlopen
from itertools import count

if not __debug__:
    raise RuntimeError("Acceptance requires assertions")
if len(sys.argv) != 4:
    raise SystemExit("accept.py RELEASE SOURCE_ROOT EVIDENCE_DIR")
base = Path(sys.argv[3]).resolve()
host = Path(sys.argv[1]).resolve()
repo = Path(sys.argv[2]).resolve()
g = repo / "ShanHaiWu"
game = g / "assets"
target = host / "tools"
for filename in ("compile_building_recipe.exe", "ShanHaiWu.exe"):
    hashes = json.loads((target / "manifest.json").read_text())
    with (target / filename).open("rb") as binary:
        assert hashlib.file_digest(binary, "sha256").hexdigest() == hashes[filename]
run = base / ("interaction-" + uuid.uuid4().hex[:10])
project = run / "sandbox"
assets = project / "assets"
cfg = project / ".jackdaw"
hand = run / "handoff"
for d in [assets, cfg, hand]:
    d.mkdir(parents=True, exist_ok=True)
print("RUN", run, flush=True)


def save(f, value):
    f.write_text(json.dumps(value, indent=2, ensure_ascii=False), encoding="utf8")


def read(f):
    return json.loads(f.read_text(encoding="utf-8-sig"))


def cp(src, dest):
    dst = assets / dest
    dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(src, dst)


save(hand / "session.json", dict(session=hand.name))
save(
    cfg / "project.json",
    dict(
        name="Release 11 validation",
        last_open_tabs=["assets/stone.bsn"],
        last_active_tab=0,
    ),
)
shutil.copyfile(g / ".jackdaw/schema.json", cfg / "schema.json")
(project / "Cargo.toml").write_text(
    '[package]\nname="release_acceptance"\nversion="0.1.0"\nedition="2024"\n[workspace]\n'
)
(project / "src").mkdir()
(project / "src/main.rs").write_text("fn main() {}")
(project / "jackdaw.toml").write_text(
    'native_pie = true\n[asp]\nsurface_profile="white.aspmat"\n[flatkit]\nsurface_profile="flat.json"\n'
)
cp(
    repo
    / "bevy_ability/editor/jackdaw/.jackdaw/game/assets/skills/three_hit_combo.skill.json",
    "test.skill.json",
)
for path in [
    "weather/seasons.json",
    "bevy_inventory/items.inventory.ron",
    "tutorials/field-guide.tutorial.json",
    "demo/native-kilometer.glb",
    "demo/buildings/builder/furniture/workbench.glb",
]:
    cp(game / path, path)
for src in game.rglob("*"):
    if src.is_file() and (
        src.suffix in [".ron", ".json", ".bin", ".ftl", ".wesl", ".bsn"]
        or src.name in ["limestone.jpg", "limestone-normal.png"]
        or (src.suffix == ".glb" and "buildings" in src.parts)
    ):
        cp(src, src.relative_to(game))
cp(game / "demo/materials/mythic-surface.json", "flat.json")
cp(
    repo
    / "bevy_toon/assets/materials/asp/Demo/Materials/CommonDemo/WhitePBRExtend.aspmat",
    "white.aspmat",
)
cp(g / "tests/fixtures/bsn/legacy-camp/camp-buildings.bsn", "camp.bsn")
cp(game / "demo/buildings/builder/authoring/cottage.bsn", "cottage.bsn")
(assets / "stone.bsn").write_text(
    """#Stone
bevy_transform::components::transform::Transform
bevy_camera::visibility::Visibility::Inherited
jackdaw_scene_types::node_id::SceneNodeId(123)
jackdaw_scene_types::types::GltfSource { path: "demo/buildings/builder/material_storage/equipment/stone.glb", scene_index: 0 }
"""
)
town = repo / "townscaper_grid_bevy/assets/modules/unified_ramp_wfc_v1"
for f in ["tileset.glb", "tileset.auto.wildtile"]:
    cp(town / f, f)
doc = read(town / "editor_fixture.townscaper-grid.json")
doc["snapshot"]["spec"]["output"]["collider"] = True
(assets / "grid.bsn").write_text(
    """#Grid
bevy_transform::components::transform::Transform
bevy_camera::visibility::Visibility::Inherited
jackdaw_scene_types::node_id::SceneNodeId(124)
townscaper_jackdaw::workbench::TownscaperTerrain { snapshot_json: """
    + json.dumps(json.dumps(doc, separators=(",", ":")))
    + """, tileset: "tileset.auto.wildtile", module_library: "tileset.glb", scale: 1.0 }
"""
)
port = 19873
env = dict(
    os.environ,
    JACKDAW_OPEN_PROJECT=str(project),
    JACKDAW_CONFIG_DIR=str(run / "profile"),
    JACKDAW_SDK_DIR=str(host),
    JACKDAW_REMOTE_PORT=str(port),
    JACKDAW_SKIP_SETUP_CHECK="1",
    JACKDAW_PIE_PREBUILD="0",
    JACKDAW_DEV_RESTART_DIR=str(hand),
    JACKDAW_CAMP_PROVIDER=str(target / "ShanHaiWu.exe"),
    RUST_MIN_STACK="33554432",
    RUST_LOG="warn,jackdaw_loader=info,jackdaw_api_internal::lifecycle=info,jackdaw_builder=info,jackdaw_editor_remote=info",
)
shutil.copytree(host / "profile", run / "profile")
env["JACKDAW_BUILDER_COMPILER"] = str(target / "compile_building_recipe.exe")
env["PATH"] = (
    str(host)
    + ";"
    + str(host / "sdk/x86_64-pc-windows-msvc")
    + ";"
    + str(host / "sdk/x86_64-pc-windows-msvc/deps")
    + ";"
    + env["PATH"]
)
log = Path(os.environ["LOCALAPPDATA"]) / "jackdaw/logs/editor.log"
proc = subprocess.Popen([str(host / "jackdaw.exe")], cwd=project, env=env)
ids = count(1)


def rpc(method, **params):
    req = Request(
        "http://127.0.0.1:%s/" % port,
        data=json.dumps(
            dict(jsonrpc="2.0", id=next(ids), method=method, params=params)
        ).encode(),
        headers={"Content-Type": "application/json"},
    )
    with urlopen(req, timeout=20) as res:
        obj = json.load(res)
    if "error" in obj:
        raise RuntimeError(obj["error"])
    return obj["result"]


def status():
    s = rpc("jackdaw/status")
    assert s["pid"] == proc.pid
    if s.get("project"):
        assert Path(s["project"]).resolve() == project.resolve()
    return s


def wait(fn, seconds=14):
    stop = time.monotonic() + seconds
    last = None
    while time.monotonic() < stop:
        if proc.poll() is not None:
            raise RuntimeError(("editor exited", proc.returncode))
        try:
            last = fn()
            if last:
                return last
        except (OSError, RuntimeError) as err:
            last = err
        time.sleep(0.23)
    raise AssertionError(("wait timed out", str(last)[:350]))


def op(action, expected="finished", **params):
    status()
    v = rpc("jackdaw/call_operator", id=action, params=params)
    print(action, params, str(v)[:260], flush=True)
    with (run / "operators.jsonl").open("a", encoding="utf8") as out:
        out.write(json.dumps([action, params, v]) + "\n")
    if expected:
        assert v["result"] == expected, (action, v)
    return v


def scene(file):
    path = assets / file
    if Path(status().get("scene") or "").resolve() != path.resolve():
        op("scene.open", path=str(path))
    wait(
        lambda: Path(status().get("scene") or "").resolve() == path.resolve()
        and not status().get("progress")
    )
    time.sleep(0.55)


def rows():
    def flat(tree):
        for r in tree:
            yield r
            yield from flat(r["children"])

    return list(flat(rpc("jackdaw/scene_tree", depth=12)["tree"]))


def find(name):
    return next((r["entity"] for r in rows() if r["name"] == name), None)


def on_disk(file):
    return (assets / file).read_text(encoding="utf-8-sig")


def proxy(label):
    name = "bevy_ecs::name::Name"
    return [
        r["entity"]
        for r in rpc(
            "world.query",
            data={"components": [name]},
            filter={"with": ["bevy_mesh::components::Mesh3d"]},
        )
        if label in str(r["components"][name])
    ]


results = {}


def test(name, body):
    try:
        body()
        results[name] = "pass"
    except Exception as e:
        results[name] = str(e)[:500] or traceback.format_exc()[-500:]
        traceback.print_exc()
    print(name, results[name], flush=True)
    save(run / "results.json", results)


def edit(id, file, key, value, check):
    op("window.open", window_id=id)
    op(id + ".open", path="assets/" + file)
    before = on_disk(file)
    op(id + ".edit", "cancelled", field="__unknown__", value="bad")
    op(id + ".edit", field=key, value=value)
    assert before == on_disk(file)
    op(id + ".save")
    after = on_disk(file)
    assert after != before and check(after)
    op(id + ".open", path="assets/" + file)


def surface(key):
    scene("stone.bsn")
    stone = wait(lambda: find("Stone"))
    op("selection.select", entity=stone)
    op("window.open", window_id=key + ".materials")
    isasp = key == "asp"
    label = ("ASP" if isasp else "FlatKit") + " surface preview"
    file = "white.aspmat" if isasp else "flat.json"
    before = on_disk(file)
    prefix = key + ".surface."
    op(prefix + "preview")
    try:
        wait(lambda: proxy(label), 20)
        field = "shade_steps" if isasp else "_SelfShadingSize"
        op(prefix + "set", "cancelled", field=field, value=99.0)
        op(prefix + "set", field=field, value=6.0 if isasp else 0.64)
        if isasp:
            op(prefix + "undo")
            op(prefix + "set", field=field, value=5.0)
        assert on_disk(file) == before
        op(prefix + "save")
        after = on_disk(file)
        assert before != after
        if isasp:
            assert re.search(r"shade_steps:\s*5\b", after)
        else:
            assert abs(json.loads(after)["material"]["floats"][field] - 0.64) < 0.0001
    finally:
        op(prefix + "end")
    wait(lambda: not proxy(label))


def town():
    op("townscaper.probe_sdk")
    scene("grid.bsn")
    grid = wait(lambda: find("Grid"))
    wait(
        lambda: op("townscaper.export", None, entity=grid, folder="proof")["result"]
        == "finished"
    )
    dst = assets / "proof"
    assert (dst / "terrain.collider").read_bytes().startswith(b"SHWTERR1")
    assert (dst / "terrain.glb").read_bytes()[:4] == b"glTF"
    assert read(dst / "snapshot.json")["snapshot"]["spec"]["output"]["collider"]
    op("townscaper.export", "cancelled", entity=grid, folder="proof")


def builder():
    scene("cottage.bsn")
    op("window.open", window_id="jackdaw.viewport")
    op("builder.edit_points", "running")
    try:
        wait(
            lambda: re.search(
                r"Builder preview rebuilt: [1-9][0-9]* instances",
                log.read_text(encoding="utf8", errors="replace"),
            ),
            22,
        )
    finally:
        reply = rpc("jackdaw/cancel")
        print("builder cancelled", reply, flush=True)
        assert reply["cancelled"] == "builder.edit_points"


def camp():
    scene("camp.bsn")
    op("window.open", window_id="shanhaiwu.camp")
    op("camp.placement.apply", "cancelled")
    op("camp.placement.preview", "cancelled", row=999, axis="x", delta=0.25)
    assert "-6.75" not in on_disk("camp.bsn") and "x: -7.0" in on_disk("camp.bsn")
    op("camp.placement.preview", row=0, axis="x", delta=0.25)

    def applied():
        return op("camp.placement.apply", None)["result"] == "finished"

    wait(applied, 25)
    wait(lambda: status()["dirty"])
    before = on_disk("camp.bsn")
    op("scene.save")
    wait(lambda: not status()["dirty"] and on_disk("camp.bsn") != before)
    assert "-6.75" in on_disk("camp.bsn")
    op("camp.placement.apply", "cancelled")


def cine():
    op("window.open", window_id="cinemachine.workbench.native")
    op("cinemachine.workbench.probe_sdk")


def render():
    scene("stone.bsn")
    op("shanhaiwu.preview.open_play_scene")
    wait(lambda: status().get("scene") is None)


def testall():
    wait(lambda: status().get("scene") and not status().get("progress"), 60)
    time.sleep(1)
    save(run / "start.json", status())
    paths = subprocess.check_output(
        [
            "pwsh",
            "-NoProfile",
            "-Command",
            f"(Get-Process -Id {proc.pid}).Modules.FileName | ConvertTo-Json",
        ],
        encoding="utf8",
    )
    mods = json.loads(paths)
    save(run / "modules.json", mods)
    entries = read(host / "plugins.json")
    assert len(entries) == len(set(e["id"] for e in entries)) == 11
    for entry in entries:
        folder = host / "extensions" / entry["id"] / entry["version"]
        assert any(
            Path(m).parent == folder
            and hashlib.sha256(Path(m).read_bytes()).hexdigest() == entry["dll_sha256"]
            for m in mods
        ), (entry["id"], [m for m in mods if "extension" in m])
    save(run / "operators.json", rpc("jackdaw/operators"))
    scene("stone.bsn")
    test(
        "Ability",
        lambda: edit(
            "bevy_ability.authoring",
            "test.skill.json",
            "name",
            "Proof Combo",
            lambda s: json.loads(s)["name"] == "Proof Combo",
        ),
    )
    test(
        "Inventory",
        lambda: edit(
            "bevy_inventory.authoring",
            "bevy_inventory/items.inventory.ron",
            "demo:wood/name",
            "Proof Wood",
            lambda s: "Proof Wood" in s,
        ),
    )
    test(
        "Tutorials",
        lambda: edit(
            "bevy_tutorials.authoring",
            "tutorials/field-guide.tutorial.json",
            "/steps/0/activation_delay",
            "1.25",
            lambda s: json.loads(s)["steps"][0]["activation_delay"] == 1.25,
        ),
    )
    test(
        "Weather",
        lambda: edit(
            "bevy_weather.authoring",
            "weather/seasons.json",
            "/day_minutes",
            "9",
            lambda s: json.loads(s)["day_minutes"] == 9,
        ),
    )
    test("FlatKit", lambda: surface("flatkit"))
    test("ASP", lambda: surface("asp"))
    test("Cinemachine", cine)
    test("Townscaper", town)
    test("Builder", builder)
    test("Camp", camp)
    test("Render", render)
    assert len(results) == 11 and set(results.values()) == {"pass"}, results


try:
    testall()
finally:
    if proc.poll() is None:
        try:
            if status()["dirty"]:
                op("scene.save", None)
            save(
                hand / "next.json",
                dict(
                    action="restart",
                    expires=int(time.time() + 60),
                    request_id="proof",
                    session=hand.name,
                ),
            )
            (hand / "next.json").replace(hand / "request.json")
            print("exit", proc.wait(timeout=12), flush=True)
        except Exception as ex:
            print("cleanup", ex, flush=True)
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=12)
    if log.is_file():
        shutil.copyfile(log, run / "editor.log")
assert proc.returncode == 0
