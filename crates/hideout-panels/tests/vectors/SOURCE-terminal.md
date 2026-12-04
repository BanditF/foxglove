# Vendored from Thicket (repo BanditF/Arete): the Terminal pane

Kept beside `SOURCE.md`.

`workbench-terminal.json` is what Thicket at `df74c73` (Arete#753 as merged)
really sends for a project conversation's Terminal pane and command cards: 35 `pages`, for hub
1.12 and, named `hub111_*`, for hub 1.11, each with the `ui.children` list of that moment in
`lists`. It was captured by driving the module with that commit's own test rig
(`tests/test_hideout_terminal_pane.py` and the rigs it builds on): a fake hub over pipes, a
scripted model, stand-in commands (no PowerShell is started), a made-up key in memory, temporary
folders and clocks the capture moves. `ui.patch` ops are applied to the trees. A page with a
`stream` also holds what the command wrote afterwards on its output channel. The folder path is
replaced by `C:\dev\recipe-box`, and random conversation, card and run ids by counted ones.
`vulpes.json` and `vulpes.module.toml` are the same as that commit's files.
