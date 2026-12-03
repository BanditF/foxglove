# Vendored from Thicket (repo BanditF/Arete)

`vulpes.json` is `tests/panel_vectors/vulpes.json` and `vulpes.module.toml` is
`src/thicket_ai/hideout/module.toml` of BanditF/Arete (the app is now Thicket) at commit `65df5ab`
(AI page words, Arete#738: vulpes.json only, module.toml unchanged; earlier: `d68912f`, Arete becomes Thicket, Arete#736; `ffe8be4`, refreshed vulpes.json vectors, +~2500 lines, and module.toml; earlier: `93622cd`, `6fb1853`, `5b78344`, `7620a55`). Copied unchanged; `run[0]` in the manifest is Thicket's
placeholder path (the real one is data, see `hideout.exe --adopt`). Refresh by copying again
from a newer commit and updating this note.
The file names keep `vulpes`. The manifest's id is `thicket`; the vector's `module` field is still
`vulpes`. Tests use `thicket` and cover the old id `vulpes`, which Hideout still accepts.
