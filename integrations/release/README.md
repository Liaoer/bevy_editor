# Windows extension releases

This standalone workspace uses the editor checkout's shim generator, dependency
planner, linkage check and package installer. It is not a host module. Use
PowerShell 7, Python 3.11+, the matching Rust toolchain and a Windows x64 SDK.
Run the commands through your build manager with a shared Cargo target for
the editor tools. Use the game's own build environment for its native tools.

## Build a candidate

Place sibling repositories as listed in [plugins.json](plugins.json).
The catalog paths are relative to the checkout parent or `--sources`.
Use a trusted SDK directory with its binaries, toolchain and sdk folder.
Keep the signing key outside it. Supply fresh absolute paths for the output
and scratch directories. The SDK must match the current editor checkout.

```powershell
python integrations/release/release.py --sdk $sdk --output $candidate --work $scratch --key $key --publisher $publisher
```

The output contains the host, SDK, enabled profile, and signed extensions.
The helper builds one cdylib per plugin under one resolved graph. Cargo
features are unified. A successful batch does not prove standalone builds.
The build compares the generated lock with [plugins.lock](plugins.lock) and
stops on drift. Review changes to the scratch batch lock, especially SDK
versions, before updating the catalog lock. Do not rewrite the generated
extern map to force different Rust types to agree. Keep plugin-specific
patch tables compatible and library names unique.

For another catalog, pass `--catalog PATH.json` and supply its sibling
`PATH.lock`. Adding a plugin also requires adding an interaction case to
this distribution's acceptance suite. The generic packaging command uses
the catalog length. The supplied game tests require the eleven named plugins.

Only use candidates with a completed `plugins.json` receipt. The command
does not change global installation, publisher trust or launcher settings.
A shared installation with the same ID can mask a bundled plugin.

## Native tools and checks

Build both programs in a single ShanHaiWu checkout. Capture stdout as UTF-8
JSON lines in a new file and check the process exit code before staging.

```powershell
cargo build --locked --release --no-default-features --features native,third_person --bin ShanHaiWu --example compile_building_recipe -j1 --message-format=json-render-diagnostics > $log
```

From the editor checkout, use the verified candidate and the same group of
sibling repositories as the catalog.

```powershell
python integrations/release/native.py $candidate $log
python integrations/release/test_release.py
python integrations/release/contracts.py $candidate
python integrations/release/accept.py $candidate $sources $evidence
```

The native manifest records SHA-256 digests for the two Release executables.
Set `JACKDAW_BUILDER_COMPILER` and `JACKDAW_CAMP_PROVIDER` to their absolute
paths in the candidate's tools folder. Use the packaged profile with
`JACKDAW_CONFIG_DIR`. The local launcher under BSN-Editor does this for a
bundled tools manifest unless the environment already specifies overrides.
The optional Start-Editor.ps1 depends on that external launcher. If the
distribution moves, run contracts.py with `--relocate` to refresh the SDK's
native library search path.

Run acceptance with port 19873 free and no other Jackdaw writing the same
editor log. It creates disposable project and profile copies from real local
assets, pins RPC requests to the launched editor PID and checks loaded module
hashes, operator results and saved files. Preserve the evidence directory.
The test exercises game validation without launching gameplay. It does not
prove full PIE, visual fidelity or interactive shortcuts.
