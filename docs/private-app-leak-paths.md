# Private apps: what is written today, and the Windows calls (C-3 spike, #1884)

Input for the C-3 contract text (a private app flag). No code changes come with this note.

Read at commit `c84e46a0`. Line numbers are from that commit; paths are under `crates/`.

Each fact is one of:

- **code**: read in the source. Nothing was run.
- **documented**: what Microsoft Learn (or the winit source) says. Not tried on a PC.
- **unknown**: neither. Nothing here was measured on a running app or window.

"Hub" is the `hideout` process and its crates. The Workbench is a separate app process
(`hideout-workbench`), listed apart because it holds the only thumbnail cache.

## In short

- The hub writes no panel cache and no asset cache to disk (code).
- The repo has no call for recent files, jump lists or capture exclusion (code). Windows itself
  may still record what the hub's file and folder pickers return (documented).
- The one thumbnail cache is the Workbench's Generate section (code).
- The `visibility = "private"` manifest key is about publishing (contract section 13). There is
  no flag yet that means "leave no traces" (code).

## Panel and asset caches

| What | Where | State (code) |
|---|---|---|
| `cache\panels\<id>\` | `docs/hideout-contract.md` section 2.4 | No writer. The doc says so, and a test pins it (`hideout-contract/src/lib.rs:444`). |
| Panel trees | hub memory | Not written to disk. |
| `ui.asset.put` assets | `hideout-panels/src/assets.rs:35` | Memory only, at most 64 MiB (`:13`). |
| Source catalogs (signed app lists, not app content) | `hideout-registry/src/catalogs.rs:131` | Written to disk; path from `stored_path`, `:106`. |
| Toast icon `hideout.png` (the hub's own mark) | `hideout-shell/src/notify.rs:153` | Written once per run, before the first toast. |

## Thumbnails (Workbench)

| What | Write | Note (code) |
|---|---|---|
| `<data>\generate\thumbs\<job>-<side>-<size>-<time>.png` or `.jpg` | `hideout-workbench/src/generate/files.rs:242`, `:279` | Made from a result picture or a video's poster. Removed with the job (`:324`). |

`Surface::thumb_cache` (`generate/mod.rs:77`, passed on at `:794`) turns the cache off, and
`Surface::records` stops the job records. Only `Surface::NORMAL` (`:82`), with both on, is
defined. Reply pictures and earlier-conversation thumbnails go to the hub with `ui.asset.put`;
no disk cache of them was found.

## Recent files, jump lists and lists of recent things

### Windows' own

The repo never calls `SHAddToRecentDocs` or `ICustomDestinationList` (code). These paths can
still leave an entry:

| Trigger | Where | What Windows does |
|---|---|---|
| File picker (a `file` setting) | `hideout-shell/src/platform.rs:620`, options at `:639`; called from `hideout-panels/src/sections.rs:265` | No `FOS_DONTADDTORECENT`. The common file dialog calls `SHAddToRecentDocs` for the app (documented). |
| Folder picker (Add an app, `pick` buttons) | `hideout-shell/src/platform.rs:683`, options at `:697` | No `FOS_DONTADDTORECENT`. Folders show only in File Explorer's jump list (documented). Whether a folder pick adds one here: unknown. |
| Play a video | `hideout-workbench/src/generate/files.rs:85` | Opens the default player. What the player and Windows record: unknown. |
| Show file, Open folder | `hideout-workbench/src/service.rs:789`, `:622` | Opens File Explorer. What it records: unknown. |
| Open a link | `hideout-shell/src/platform.rs:561` | Opens the browser, which keeps its own history (unknown per browser). |

The hub sets one process AppUserModelID (`hideout-shell/src/platform.rs:31`), so the dialog's
entries go to the hub's jump list (documented). Toasts (`hideout-shell/src/notify.rs:102`) are
also kept by Windows in the notification centre; how long is unknown.

### Files that work as "recent" lists

| File | Write | What it holds (code) |
|---|---|---|
| Hub `tabs.toml` | `hideout-shell/src/shell.rs:3988`, `:364`; `shell_column.rs:476` (writer: `tabs.rs:441`) | Open tabs. A child page's title is never kept, its id is (`tabs.rs:60`). |
| Hub `hideout.toml`, `[column]` | `hideout-shell/src/prefs.rs:159` | Hidden columns, folded groups, the tab each entry showed last. |
| Per-app `settings.json` | `hideout-router/src/router.rs:1372` | Setting values, including picked paths. |
| `<data>\conversations.json` and `.bak` | `hideout-workbench/src/store.rs:723` | Titles, folders, last-active times. |
| `<data>\transcripts\<id>.jsonl` | `store.rs:752` (from `service.rs:2589` and others) | Every event, pictures inline. |
| `<data>\generate\jobs.json` | `generate/store.rs:684` | Titles (first line of the description), result file names. |
| `<data>\generate\jobs\<id>.json` | `generate/store.rs:745` | The full description and settings. |
| `<data>\undo\<id>\` | `undo.rs:618` (copies), `:868` (journal) | Copies of the user's files from before an edit. |
| `Pictures\Hideout\` | `saved.rs:115` | Pictures the user chose to save. |

## Other places app content can reach disk

C-3 also says "no tree text or event values in logs", so these matter:

- Hub log: `hideout-shell/src/logfile.rs:87`.
- Each app's log, from what it prints: `hideout-supervisor/src/host.rs:111`, `:335`,
  `stderr_cap.rs:102`.
- Lab screen capture: `hideout-shell/src/capture.rs:138`. It is off unless it is a lab folder
  with `HIDEOUT_LAB_CAPTURE=1`. It reads the hub's own rendered frame (`read_screen_rgba`), so
  `WDA_EXCLUDEFROMCAPTURE` would not be expected to stop it (unknown, not tried). C-3 has to
  refuse a private page here itself.

Not listed: inventory, permissions, updates, model downloads and other state that holds no page
content; engines and search tools that keep their own files; tests and `foxglove-*` tools.

The search was a text search for file-write and shell calls in `hideout*` Rust sources. A write
made by a dependency or a child program would not show up in it.

## Windows calls C-3 would use

None of these is in the hub today. All rows are documented, not tried.

### Capture exclusion

- `SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)`, and `WDA_NONE` to undo it. The
  window must be top-level and belong to the calling process. Windows 10 2004 or later; older
  versions treat it as `WDA_MONITOR`. Microsoft says it is not a security guarantee.
- winit 0.30.13 already wraps it: `Window::set_content_protected`, reached from egui with
  `ViewportCommand::ContentProtected(bool)`. The setting is per window, so the whole hub window
  is excluded while a private page is in front.

### Window previews

- `DwmSetWindowAttribute` with `DWMWA_FORCE_ICONIC_REPRESENTATION` and
  `DWMWA_HAS_ICONIC_BITMAP`: DWM shows a static bitmap the app supplies (answering
  `WM_DWMSENDICONICTHUMBNAIL` with `DwmSetIconicThumbnail`, and the live-preview message with
  `DwmSetIconicLivePreviewBitmap`).
- `DWMWA_DISALLOW_PEEK`: no full-size peek from the taskbar.
- Neither attribute's page mentions Alt-Tab or Task View.

### Recent files and jump lists

- Pickers: add `FOS_DONTADDTORECENT` to `SetOptions` for a private app's `pick`.
- `SHAddToRecentDocs(SHARD_PATHW, path)` is the call that adds an entry (Recent folder and the
  app's jump list). A private app simply never calls it; there is no call that suppresses one
  item afterwards. `SHAddToRecentDocs(_, NULL)` clears all usage data for everything, so C-3
  should not use it.
- A custom jump list is `ICustomDestinationList`; the hub builds none. `DeleteList` removes a
  custom list, and `IApplicationDestinations::RemoveAllDestinations` clears the app's automatic
  one, both for the whole AppUserModelID, so they would also drop non-private entries.
- `System.AppUserModel.PreventPinning` on a window stops pinning and relaunch. It is not a
  per-page history switch.

### Clipboard

- Registered formats (`RegisterClipboardFormat`): `CanIncludeInClipboardHistory` with a DWORD 0,
  `CanUploadToCloudClipboard` with a DWORD 0, or `ExcludeClipboardContentFromMonitorProcessing`
  with any data to do both. How this goes through egui's copy path is unknown.

## The two open facts (generation-architecture section 12 C)

### C.12, typing suggestions and clipboard history: unknown

- Clipboard history: the formats above are documented. Their effect on this PC: unknown.
- Typing suggestions: `SetInputScope(hwnd, IS_PRIVATE)` exists (`IS_PRIVATE` = 61, Windows 10,
  "working with private data"). Microsoft does not say that it stops suggestions or learning,
  and notes that support varies. winit handles text input through IMM32, and egui draws every
  field into one window, so a scope would cover the whole window. Whether Windows offers
  suggestions or learns words in the hub's fields, with or without the scope: **unknown**.

To measure: with text suggestions on, type a made-up word several times into a hub text field and
see whether it is offered, there and in Notepad; repeat with `IS_PRIVATE` set.

### C.13, window preview settings against Alt-Tab and Task View: unknown

The DWM attributes are documented for the taskbar thumbnail and peek only. Whether Alt-Tab and
Task View then show the static bitmap, and what they show under `WDA_EXCLUDEFROMCAPTURE`:
**unknown**.

To measure: set each on a test build, then look at Alt-Tab, Task View, the taskbar thumbnail and
peek by eye. A screenshot does not prove it, since capture is what one of them blocks.

## Sources

- <https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwindowdisplayaffinity>
- <https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/ne-dwmapi-dwmwindowattribute>
- <https://learn.microsoft.com/en-us/windows/win32/api/shlobj_core/nf-shlobj_core-shaddtorecentdocs>
- <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/ne-shobjidl_core-_fileopendialogoptions>
- <https://learn.microsoft.com/en-us/windows/win32/shell/appids>
- <https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-icustomdestinationlist-deletelist>
- <https://learn.microsoft.com/en-us/windows/win32/api/inputscope/ne-inputscope-inputscope>
- <https://learn.microsoft.com/en-us/windows/win32/dataxchg/clipboard-formats>
