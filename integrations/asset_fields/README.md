# Asset forms

Use this plugin-side crate for text assets with a list of editable fields.
Ability, Inventory, Tutorials and Weather provide their own parsers. The host
does not need to know their formats.

Implement `AssetForm` with a default path, a path predicate, a field reader,
a validated change function and a preview. Register `install::<T>` once
and use `panel::<T>` in the extension window. Call `open`, `edit` and
`save` from the extension's operators. Use a distinct type per form.

Opening requires a saved scene and an accepted asset inside its project.
An edit updates the draft, retaining up to 32 undo entries. Saving checks
the canonical path and the original text before writing atomically. If a
different process changed the file, surface the conflict and reopen only
after the user has decided what to do with the draft.

For unsaved scene components use [extension_support](../extension_support/README.md).
Keep file formats, live previews and game-specific validation in the consuming
plugin. UI primitives here depend on the SDK's `jackdaw_feathers`.
