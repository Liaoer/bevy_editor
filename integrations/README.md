# Independent Jackdaw extensions

Start a native tool with the upstream `jd new <name> --extension` template.
Keep its Cargo workspace, lockfile, `jackdaw.toml` and business logic in
the tool's repository. The SDK toolchain and Bevy commit must match the
target editor. The game can keep its own toolchain.

## What belongs here

* `extension_support` is an optional plugin-side library for unsaved scene
  reads, detached validation, typed decoding and undo groups. It has no
  dependency on an individual game. See [its contract](extension_support/README.md).
* [asset_fields](asset_fields/README.md) supplies form controls shared by asset editors.
* [release](release/README.md) builds a signed Windows distribution outside
  the editor process. Neither support library nor the release helper belongs
  in the host dependency graph.
* The upstream module catalog and `bundle-modules` cover the modules the
  editor ships. Third-party tools do not need entries there.

Use `jackdaw_extension` for operators, registration and selection. Use
`jackdaw_api` for public types the focused facade does not export, such as
`DefaultArea` and `PlayState`. Legacy callers of the fork-only document
snapshot APIs must migrate to the companion library. Do not link an
editor extension from the game or the editor executable.

## From source to a running tool

1. Check the standalone extension workspace with its locked graph. Build
   with the intended SDK's `jd build --project <directory>`.
2. Sign with `jd extension pack`. Verify the package and its publisher before
   installation. Install and enable it through the upstream extension manager.
   Keep private signing keys outside source trees.
3. Use the existing `[extensions]` table in the game's `jackdaw.toml` for
   per-project enablement. It maps extension IDs to booleans. It does not
   fetch, build or install source projects.
4. The open extension project watches the build recorded by `jd build`.
   A reload retaining its App plugin name keeps the original startup systems.
   Restart after changing those systems. Game projects can consume signed
   packages without running a source watcher.
5. Check startup with and without the tool, exercise one operator and its
   refusal path, then verify disable/re-enable and document persistence.
   A successful CLI load alone does not prove operator registration.

Both shared and shipped packages must pass signature, ABI and target checks.
An incompatible entry can fail discovery of the entire shared list. Changing
`JACKDAW_CONFIG_DIR` isolates settings, not the shared binary index.
The index holds one active version per ID. A user installation can shadow
a bundled copy. Inspect the loaded DLL paths when validating a distribution.
Use `jd extension uninstall <id>` for obsolete entries and restart the editor
to collect retired files. Keep release bundles and development builds separate.
