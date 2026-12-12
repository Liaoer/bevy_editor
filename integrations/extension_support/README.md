# Extension support

This library is linked into an extension. The editor does not register it as
a tool or depend on it at runtime. Use `jackdaw_extension` for registration,
operators, windows and selection. Use this companion only for operations
which the focused facade does not expose.

## Documents

`document::AuthoredComponents` reads the in-memory scene. `snapshot` returns
an owned value, so retaining a baseline across an edit does not retain a
borrow of the document. `snapshot_with_text` produces both views from the
same read. `document::snapshot` is the equivalent for an exclusive operator.
`decode` uses the caller's reflection registry and does not resolve asset
handles. Missing documents, components and invalid tuple positions return
`None`. Apply changes through editor operators.

## Undo

Use `command_transaction` for synchronous actions that already record undo
commands. A successful batch becomes one undo step. An error reverses the
recorded edits, restores selection and preserves the redo stack. A no-op
also preserves redo. This helper does not take scene snapshots or roll back
unrecorded changes, asynchronous work or panics.

## Compatibility

The adapter uses `jackdaw_bsn` and `jackdaw_commands` internally. These are
version-sensitive dependencies. Keep the adapter beside the target checkout's
`crates` tree, under `integrations/extension_support`. Build each extension
against that editor's exact SDK. The adapter does not require changes to the
host's extension trait or to the signed bundle format.
