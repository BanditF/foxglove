# Platform overview: Foxglove and Hideout

One repository holds two products that share a Windows tray, a Rust toolchain and a gate.
This page says which is which, who owns what, and what keeps working when an optional piece is
missing. It describes what exists today; planned work is marked **planned**.

## The two products

| | Foxglove | Hideout |
|---|---|---|
| What | ZMK firmware plus a Windows app for a keyboard and the lights and screens around it ([scope](scope.md)) | A small Windows hub that hosts apps ("modules") on one page, and the apps it hosts |
| Where | `config/`, `boards/`, `app/`, `crates/foxglove-*`, `crates/devices`, `crates/flash`, `integrations/` | `crates/hideout*` (hub, shell, registry, router, supervisor, services, panels, contract), `crates/hideout-workbench`, `crates/hideout-acp` |
| Needs the other | No. The keyboard types on its own; the Foxglove app runs without Hideout | No. Hideout starts empty, with only the Modules page. The Workbench runs without the keyboard |

Hideout hosts Foxglove as one app among others; it does not replace it, and the names stay.

## Who owns what

| Layer | Owns | Does not own |
|---|---|---|
| **Firmware** (`config/`, `boards/`) | Typing, layers, the split link, screens, host link on the keyboard | Anything on the PC |
| **Foxglove app** (`app/`) | Layer overlay, keymap editing, scenes, lights, flashing, its tray icon | Other apps' pages; the hub's permissions |
| **Hub and shell** (`hideout`, `hideout-shell`) | Tray, window, single instance, theme, the Modules page | App logic |
| **Registry, router, supervisor, services** | What is installed and allowed; messages between apps (the contract); starting and stopping each app in its own Job Object; network and microphone brokers | What an app does with its own data |
| **Apps** (Workbench, Foxglove, plugins) | Their own page (a panel tree the hub draws), data and logic | Drawing windows of their own for ordinary pages |
| **Contract** (`hideout-contract`, [hideout-contract.md](hideout-contract.md)) | The one agreement between hub and apps: manifest, permissions, panel schema, messages | |

## If an optional piece is missing

| Missing | What still works | What stops |
|---|---|---|
| The keyboard (unplugged, not paired) | The Workbench, the Modules page, scenes for PC lights | Layer overlay, screens, keyboard lights; the app says "Keyboard not connected" |
| Hideout (not installed) | The keyboard; the Foxglove app on its own | The Workbench and other hosted apps |
| Foxglove app | Hideout and its other apps; the keyboard types | Overlay, scenes, keymap editing from the PC |
| A local model server (LM Studio) | Everything except local replies; Hideout says where it looked | Local conversations |
| A Claude key (Anthropic) | Local conversations | Replies from Claude |
| Wallpaper Engine, OBS, OpenRGB, SignalRGB, iCUE | Foxglove without them | The matching integration only |
| Internet | Everything local | Updates, catalogs, hosted replies (each can be turned off) |

Rows are intended behaviour and are covered by the journey check in [hideout-lab.md](hideout-lab.md);
a row that has not been run on a real PC there is marked UNVERIFIED, not assumed.

## Current and planned

- **Today:** hub, shell, registry, router, supervisor, services, panels, contract v1.x, the Workbench
  (conversations through a helper program for Claude and local models).
- **Planned:** a Hideout-owned conversation layer replacing the helper, with an event store kept in
  SQLite (tracked in #2123); tiered memory and an interaction log (#2116). Neither exists yet.
- **Parked** until the reliability cycle ends: image and video generation, Bramble, replacing the
  OMEN gaming hub.

## Where to look

- Repository layout and build: [README](../README.md). Scope charter: [scope.md](scope.md).
- Hub idle behaviour: [hideout-footprint.md](hideout-footprint.md). Lab and real-PC checks: [hideout-lab.md](hideout-lab.md).
- Agents and process: [agents.md](agents.md).
