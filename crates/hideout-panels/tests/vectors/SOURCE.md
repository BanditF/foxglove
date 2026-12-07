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

`workbench-projects.json` is what Thicket at `3961ee6` (Arete#751 as merged; includes
Arete#750) really sends for conversations with a project: `pages` for hub 1.11 (no
project, a refused folder, approval cards waiting, answered, long, partly shown and not showable,
Changes with its states, Files, long and crafted names) and one, `hub110_waiting`, for hub 1.10;
three `ui.children` lists; one reply's panel and text so far. It was captured by driving the module
with that commit's own test rig (`tests/test_hideout_panes.py` and the rigs it builds on): a mock
model, a made-up key in memory, temporary folders. Folder paths are replaced by `C:\dev\...`, and
random conversation, approval, project and snapshot ids by counted ones. The not-showable card was
reached by letting the page's own send offer commands, which it doesn't; `pages.answered` is taken
between the verdict and the call's result. `vulpes.json` and `vulpes.module.toml` were compared
with `3961ee6` and are unchanged.

`workbench-engines.json` is what Thicket at `a8c74ed` (Arete#752; includes Arete#746, the
server on this PC, and #752, Claude Code as plain chat) really sends for the engines, hub 1.11:
`engine_pages` (the Engines content with no key, a key being checked, saved and refused, all
three sections found and not found, a refused address, the GPU set aside for a game), `pages`
(conversations on each engine and their failures; with a project on the server on this PC and on
Claude Code), three `ui.children` lists, the refused address's error and one reply's text so far.
It was captured by driving the module with that commit's own test rigs
(`tests/test_hideout_local_engine.py`, `tests/test_hideout_claude_code.py` and the rigs they
build on): a made-up key in memory, a mock Anthropic, a mock server on this PC, a Python
stand-in for the program, temporary folders. Folder paths are replaced by `C:\dev\fox-den` and
random conversation and project ids by counted ones. `pages.cc_writing` is the page as first sent after a
message (it still shows the empty conversation's line); `pages.cc_writing_again` is the same
reply after the page came on screen again. No approval card for Claude Code: that is not built.
`vulpes.json` and `vulpes.module.toml` were compared with `a8c74ed` and are unchanged.

`workbench-terminal.json` is what Thicket at `df74c73` (Arete#753 as merged) really sends for the
Terminal pane and command cards; see `SOURCE-terminal.md`. `vulpes.json` and `vulpes.module.toml`
were compared with `df74c73` and are the same.

`workbench-plugins.json` holds the plugin loop (foxglove#1699) and its slice 8 words (foxglove#1700).
`plugin_pages` and `plugin_lists` are what Thicket at `7d145b6` (Arete#760 as merged, T16: "Apps
you make", "New app", the card's Web page step, the section closed once an app exists) really sends
for the Workbench page's Apps you make section: the form, with and without Rust, each refusal, the
created card on hubs 1.14 (six steps), 1.13 (`hub113_created`, seven: it says to update Hideout
first) and 1.11, what follows Done (the section closed), a second app, long names and folders, and
hub 1.10. They were captured by driving the module with that commit's own rigs
(`tests/test_hideout_starter.py`'s `Section` and the rigs it builds on): temporary folders, no
process, no socket, no network. The user folder is replaced by `C:\Users\fox` (a project's list
note is cut from that made-up folder, as Thicket cuts the real one) and project ids by counted ones.
`pages` and `lists` (the Terminal pane of an app project, hubs 1.12 and 1.11: no command saved,
saved, refused and cleared, a 300-character command, Build and Run tests in each state) are the
`0ea9893` capture (Arete#758 before merge) with the words `7d145b6` changed in them, taken from that
commit's `terminal_pane` constants: "Build or Run tests" in the no-command line; on hub 1.11 the
fields' ". Enter saves it." and the note's " Empty a field and press Enter to clear it."; and a
refused save named by its field ("Build command: ..."; the capture refused the Build field). Nothing
else that page draws changed between the two commits. `vulpes.json` and `vulpes.module.toml` are
unchanged at `7d145b6`.

The file names keep `vulpes`. The manifest's id is `thicket`; the vector's `module` field is still
`vulpes`. Tests use `thicket` and cover the old id `vulpes`, which Hideout still accepts.
