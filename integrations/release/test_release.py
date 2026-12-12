import json
import tempfile
import unittest
from pathlib import Path

from contracts import dependencies
from native import artifacts
from release import relocate_sdk


def proof(debug=False):
    for name, kind, path in (
        ("ShanHaiWu", "bin", "release"),
        ("compile_building_recipe", "example", "release/examples"),
    ):
        yield json.dumps(
            dict(
                reason="compiler-artifact",
                target=dict(name=name, kind=[kind]),
                profile=dict(test=False, debug_assertions=debug, opt_level="s"),
                executable=f"{path}/{name}.exe",
            )
        )
    yield json.dumps(dict(reason="build-finished", success=True))


class ReleaseTests(unittest.TestCase):
    def test_companions(self):
        self.assertEqual(
            set(artifacts(proof())), {"ShanHaiWu", "compile_building_recipe"}
        )

    def test_refuse_debug(self):
        with self.assertRaisesRegex(RuntimeError, "optimized"):
            artifacts(proof(True))

    def test_refuse_incomplete(self):
        with self.assertRaisesRegex(RuntimeError, "Incomplete"):
            artifacts(list(proof())[:-1])

    def test_target_alias(self):
        doc = {
            "target": {
                "windows": {
                    "dependencies": {"shortcut": {"package": "jackdaw_api_internal"}}
                }
            }
        }
        self.assertEqual(list(dependencies(doc)), ["jackdaw_api_internal"])

    def test_relocate(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            sdk = root / "sdk"
            (sdk / "native-libs").mkdir(parents=True)
            paths = sdk / "jackdaw_sdk_link_paths.txt"
            paths.write_text("old/sdk/native-libs\n")
            relocate_sdk(root)
            self.assertEqual(
                Path(paths.read_text().strip()), (sdk / "native-libs").resolve()
            )
            paths.write_text("old/sdk/native-libs\nextra\n")
            with self.assertRaisesRegex(RuntimeError, "self-contained"):
                relocate_sdk(root)


if __name__ == "__main__":
    unittest.main()
