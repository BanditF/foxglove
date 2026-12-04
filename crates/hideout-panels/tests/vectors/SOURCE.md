# Vendored from Thicket (repo BanditF/Arete)

`vulpes.json` is `tests/panel_vectors/vulpes.json` and `vulpes.module.toml` is
`src/thicket_ai/hideout/module.toml` of BanditF/Arete (the app is now Thicket) at commit `8a6580f`
(conversations in the list, Arete#747, not merged when copied: module.toml only, vulpes.json
unchanged; earlier: `65df5ab`, AI page words, Arete#738; `d68912f`, Arete becomes Thicket,
Arete#736; `ffe8be4`, refreshed vulpes.json vectors and module.toml; `93622cd`, `6fb1853`,
`5b78344`, `7620a55`). Copied unchanged; `run[0]` in the manifest is Thicket's placeholder path
(the real one is data, see `hideout.exe --adopt`). Refresh by copying again from a newer commit
and updating this note.

`workbench.json` is what Thicket at `8a6580f` really sends for its conversations (hub 1.10): the
`ui.children` lists, the Workbench page's own tree, `ui.child.open` answers and refusals, and one
reply's text from its channel. It has no file of that name in Thicket. It was captured by driving
the module with that commit's own test rig (`tests/test_hideout_children.py`: a fake hub over
pipes, a made-up key in memory, a mock Anthropic, temporary folders). The conversations are made
up and the random conversation ids are replaced by counted ones. One entry, `pages.waiting`, is
that commit's `conversation_tree` called for a conversation not read yet. Once #747 is merged,
capture it again if the commit changed.
The file names keep `vulpes`. The manifest's id is `thicket`; the vector's `module` field is still
`vulpes`. Tests use `thicket` and cover the old id `vulpes`, which Hideout still accepts.
