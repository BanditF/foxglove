# Hideout module contract, v1

Status: spec, contract version **1.56** (v1.55 plus `opens: "child:<id>"` on a page `button`, which opens the child page of the app's own list row as a picture's `opens` does, hub 1.20, #2123; v1.55 was v1.54 plus `asks` on a `column`, the mark of a card that asks in a `follow_end` area for a module that declares `hub` 1.19 or later, hub 1.19, #2076; v1.54 was v1.53 plus `focus_on_show` on a `live` value or a one-line `markdown` heading, announced and, when the keyboard is free, focused as it appears, hub stays 1.18, #2059; v1.53 was v1.52 plus `gap` on a `column`, an optional tighter spacing so a caption stays with its picture, hub stays 1.18; v1.52 was v1.51 plus `module.log`, a module's one line for the hub's own log, hub stays 1.18; v1.51 was v1.50 plus `from` on `ui.child.open`, the page and the button of a page `new` button press, hub 1.18, #1774; v1.50 was v1.49 plus the hub fact `hub.gaming.games`, the names of the running games and whether the hub can see them, the reason `not_gaming`, the user's "I'm not gaming" and `--gaming` exit 6, hub stays 1.17, #1987; v1.49 was v1.48 plus the `opens` prop of an `image`, `child:<id>`, so a gallery tile opens its child page, hub stays 1.17, #1879; v1.48 was v1.47 plus `HIDEOUT_DATA_ROOT`, a per-module-id data folder the hub makes and hands a started module, hub stays 1.17; v1.47 was v1.46 plus `stop = "end"` on a `[[local_service]]`, the hub ending the one process it started and recorded, hub 1.17; v1.46 was v1.45 plus the `activity` prop of a `text_input` and the notification `ui.activity`, so an app can start work as the user takes a field or types in it, hub stays 1.16; v1.45 was v1.44 plus the `repick` prop of a `choice`, so a pick of the option already shown is sent too, hub stays 1.16; v1.44 was v1.43 plus `stop_with_app` on a `[[local_service]]`, the hub stopping the service it started when Hideout quits, hub 1.16; v1.43 was v1.42 plus the `indent` prop of a `label`, an optional step in from the leading edge so a state line groups with the control above it, hub stays 1.15, #1788; v1.42 was v1.41 plus game detection for `hub.gaming` and the games list `games.toml`, hub stays 1.15; v1.41 was v1.40 plus the hub fact `hub.gaming`, the user's Gaming mode toggle and `hideout.exe --gaming`, hub stays 1.15; v1.40 was v1.39 plus the `new` and `group` props of a page `button`, which start a new child page as the list's New does, hub stays 1.15, #1760; v1.39 was v1.38 plus `[[local_service]]`, a program on this PC an app
uses but does not own, which the hub starts for it apart from every job when the app asks
(`local.service.start`) and stops only if the hub started it (`local.service.stop`), under the
permission `local.service:<id>`, hub 1.15, #1762; v1.38 was v1.37 plus a row's one `action` in a child list, a
button Hideout draws on the row with a confirm of its own, `ui.child.action`, the confirmed
press, and `ui.child.gone`, a thing gone however it went, whose tabs close at once; v1.37 was v1.36 plus `hosted` and `address` on a `[[launch]]`
entry, a program of the app that Hideout keeps for the user, `[[launch]]` in a `service` app file,
the `hideout.toml` keys `[ribbon] added` and `start_with_hideout`, and the facts
`module.<id>.launch.<entry>`, #1700; v1.36 was v1.35 plus the `[dev] on` key of `hideout.toml`, which
the hub's Settings > Developer switch writes to turn dev folders on in any build, #1699; v1.35 was v1.34 plus `send` on a one-line `text_input`, `rows` on
streamed text, `keys` on `tabs` and the button target `opens: "here#<node id>"`, #1698; v1.34 was v1.33 plus the `split` and `diff` nodes, `pick` on a
button, `report` on `tabs`, `home` on `text_input`, `follow_end` on a split's first pane and a New
button on a child group, #1695; v1.33 was v1.32 plus child pages, a list under a `page` panel
whose rows open as pages, the `follow_end` prop of a page and `panel` and `node` on
`channel.create`, #1694; v1.32 was v1.31 plus the `send` prop of `text_input` and the button
target `panel:<id>#<node id>`, #1711; v1.31 was v1.30 plus more props on `slider` and `color` and the button
targets `apps` and `panel:<id>`, #1696, and `secret` on `text_input`, #1693; v1.30 was v1.29 plus the optional `label` of a `[[launch]]` entry and the
hub-made cold page of an app that has not drawn its page yet, #1218; v1.29 was v1.28 plus `[[launch]]` and the button prop `launch`,
a program an app declares that the user starts from the app's page, #1218; v1.28 was v1.27 plus a provider event sent to one lease reaching
its holder only while it has the event's permission, #1534; v1.27 was v1.26 plus the hub closing the network connections and listeners an app may no longer use, #1534; v1.26 was v1.25 plus asked and not allowed meaning off: a declaration in the manifest does nothing for an app that asks for the permission covering it and isn't allowed it, #1534; v1.25 was v1.24 plus the hub sending `channel.closed` also when an app may no longer open or offer a channel it handed out, #1534; v1.24 was v1.23 plus `channel.closed`, the hub telling a provider that a consumer lost a channel it was handed, so Forget ends the stream, #1470; v1.23 was v1.22 plus `owed` on `lease.holders`, a provider telling the hub it still owes a family a resume, so the tray keeps offering Resume after a failed one, #1420; v1.22 was v1.21 plus `module.grants`, the hub telling a running module that the user's Allow widened what it holds, so a denied `facts.subscribe` is sent again; v1.21 was v1.20 plus `lease.holders`, a provider naming the callers it holds leases for outside the hub, #1142; v1.20 was v1.19 plus `facts.demand`, the hub telling the module that owns a fact pattern when the first subscriber arrives and the last leaves, #1328 follow-up; v1.19 was v1.18 plus `hub.show` and the app's read of `module.foxglove.state` over the verified hub pipe, H5.5; v1.18 was v1.17 plus the hub telling a provider about the tray's Resume, #1248; v1.17 was v1.16 plus who holds a provider's leases as a hub fact
and the user's Resume that ends them, #1142; v1.16 was v1.15 plus the tray menu's quick actions: an `action`
panel is a tray menu item, a press on a cold module starts it and is delivered, and `tray` is a
user source, #1234; v1.15 was v1.14 plus a cap on the leases one caller holds at one
provider, #1120; v1.14 was v1.13 plus provider lease ids: only a lease's holder
may name it, and `lease.closed` reaches a provider that restarted, #1229; v1.13 was v1.12 plus the
hub's `apps.watch`, the SDK's wait for an
app, answered on top of the app watch's facts, #1108; v1.12 was v1.11 plus the hub's host services: the network broker
`net.*` and the microphone, `mic.*` and `audio.inputs.set_mute`, #1102; v1.11 was v1.10 plus a
catalog entry's optional `min_hub_release`, the Hideout release Update Hideout links, #991; v1.10
was v1.9 plus the manifest's `[limits]` and the rules of
the activation events `open`, `fact:`, `app:` and `device:`, #983; v1.9 was v1.8 plus the state
`revoked` and its card's fact `module.<id>.check`, #1026; v1.8 was v1.7 plus the last spec items of #918: the canvas-shape
and table-row caps, which stream overs are refused and which closed, when the backoff run resets,
and the page caps in the schema; v1.7 was v1.6 plus the routed `ui.asset.put` answer and the app
watch's `apps.running.<name>`, #991; additive, no breaking change; every v1.1 addition is marked
"(v1.1)", every v1.2 one "(v1.2)", every v1.3 one "(v1.3)", every v1.4 one "(v1.4)", every v1.5
one "(v1.5)", every v1.6 one "(v1.6)", every v1.7 one "(v1.7)", every v1.8 one "(v1.8)", every
v1.9 one "(v1.9)", every v1.10 one "(v1.10)", every v1.11 one "(v1.11)", every v1.12 one "(v1.12)", every v1.13 one "(v1.13)", every v1.14 one "(v1.14)", every v1.15 one "(v1.15)", every v1.16 one "(v1.16)", every v1.17 one "(v1.17)", every v1.18 one "(v1.18)", every v1.19 one "(v1.19)", every v1.20 one "(v1.20)", every v1.21 one "(v1.21)", every v1.22 one "(v1.22)", every v1.23 one "(v1.23)", every v1.24 one "(v1.24)", every v1.25 one "(v1.25)", every v1.26 one "(v1.26)", every v1.27 one "(v1.27)", every v1.28 one "(v1.28)"; v1.1 was v1.0 plus the decisions of #918), originally **1.0** (#905), hub-first design (re-scoped 11/09). Nothing in it
is built yet beyond what Foxglove's plugin system already does. Rationale lives in the Hideout
design, `review/hideout-modular-design.md` ("the design"); this spec links to it by section and
does not repeat it. Test vectors: `tests/hideout-vectors/` (#906).

**Changelog.**
- **1.56** (#2123, a button opens a conversation's page), hub **1.20**: the `button` prop `opens`
  (§5.2) also takes `child:<id>` (v1.49's form for an `image`): the child page (§5.10) of the app's
  own list row with that id, opened as the row opens it. Only on a `page` panel. Same lookup and
  same lines as the picture's when the row is missing. No new message, call, permission, manifest
  key or error id. An older hub refuses the page (`ui.prop`), so an app that sends it declares
  `hub = "1.20"`.
- **1.55** (#2076, a card says it asks), hub **1.19**: the `column` prop `asks` (§5.2). For a
  module that declares `hub = "1.19"` or later, only a `column` with `asks: true` directly in a
  `follow_end` area is a card that asks; for older ones the layout rule stays. No message, call,
  permission, manifest key or error id. `asks` grants and answers nothing.
- **1.53, clarification** (#1875), hub-side drawing only: a tight `column` in a `row` is no wider
  than its picture, so its words wrap (§5.2). No message, prop or version.
- **1.54, clarification** (#1875), a note in §5.2 that `focus_after` can't name a `button`, and
  what naming one would mean: nothing in the contract changes, no message, prop or version.
- **1.54** (#2059, a card that appears can take the focus), hub stays **1.18**: the prop
  `focus_on_show` on a `live` value or a one-line `markdown` heading (§5.2). Drawing and focus
  only: no new message, call, field, permission, manifest key or error id. An older hub ignores
  it, so no app needs a newer hub for it, and no app may rely on it.
- **1.53** (#2065, a caption stays with its picture), hub stays **1.18**: the `column` prop `gap`
  (§5.2). Drawing only for the hub: no new message, permission or manifest key. An older hub
  ignores it and draws the usual gap, with the page still in order, so no app needs a newer hub
  for it. An app treats it as spacing only: it MUST NOT rely on it to say which caption belongs to
  which picture, and keeps each caption right after its picture.
- **1.53, clarification** (#2063, see-through pictures get a plate), hub-side drawing only: no
  message, prop, manifest key or version.
- **1.52** (Workbench: why Claude's program wasn't found reaches `hideout.log`), hub stays **1.18**:
  one new module-to-hub notification, `module.log` `{line}` (§7.5, §8.8). The hub writes `line` to
  its own log as a warning named by the sending module's id, hidden characters removed, cut to
  1000 characters, at most 20 lines per module and 60 from all modules in 600 s (then one "more
  lines dropped" line). It is never forwarded, never shown to the user, and carries no prompt,
  chat text, key or token. A hub
  older than 1.52 drops it as a hub-owned `module.*` name (and logs that it did), so a module needs
  nothing newer to send it.
- **1.51** (#1774, a page's `new` button tells the app where it was pressed), hub **1.18**: one
  optional field and one hub behaviour, no new message, prop, manifest key, error id or
  permission. What must hold:
  - `ui.child.open` (§5.10) gains `from: {panel, node}`, sent only for the press of a page `button`
    with `new: true` (§5.2), never for the list's New, a group header's New, a row, a tile or
    **Try again**. `from.panel` is the page the button is drawn on (a child page `<parent>.<child>`
    or the top-level page) and `from.node` is the button's node id; the hub takes both from its own
    draw of the pressed node, never from text an app sends at the press, and sends them only to the
    app that owns the page. They are opaque ids: the hub never carries, reads, stats or opens a
    path or a folder, and an app that wants a folder for the button looks it up itself, from its
    own state for that page and button, at the press. The hub sends `from` only when `from.node`
    is 1 to 128 bytes with none of the characters a drawn name hides (controls, bidi, zero-width);
    for any other id it sends the plain New a hub of 1.17 sends, without `from`, and logs the id's
    length (never the text).
  - An app's refusal of such a press (an error answer with `data.reason`, or no words) now shows on
    the page the button is on as well as on the page that holds the list, and goes when the next
    New goes out, as the hub's own 1.40 refusals do.
  - Old apps keep working: unknown fields in messages are ignored (§8.1), so an app built before
    1.51 drops `from`, and a hub of 1.50 or older, which sends none, is read as a plain New. An app
    that relies on `from` declares `hub = "1.18"`.
- **1.50, clarification** (#2022, the games a PC runs are not a program outside Hideout's to
  read), hub-side only: `facts.read:hub.gaming.games` is never-class for a program outside Hideout
  and for an MCP client, as the app facts (`apps.*`) are: it is not asked, not granted, a kept Allow
  of it is dropped, and a read of it by such a program is refused or left out, also under a wide
  grant such as `hub.*` or `*`. An app (a module) asks for it like any status: its review shows
  "see which games are running" and the user's Allow decides. `hub.gaming` stays free and
  `hub.gaming.why` is only a token, no name. No new message, field, manifest key or version.
- **1.50** (#1987, gaming v2, hub part), hub stays **1.17**: an additive fact, one more reason, one
  more exit code; no new message, call, manifest key, error id or permission word, so an app has
  nothing to require, and an app that doesn't know them reads the same `hub.gaming` as before (§8.8,
  §7.4). What must hold:
  - the hub publishes **`hub.gaming.games`**, `{"check": "ok" | "checking" | "unavailable",
    "running": [name, ...], "set_aside": [name, ...]}`. A name is the last folder of the `games.toml`
    line the game's program matched (`...\common\Escape from Tarkov` is `Escape from Tarkov`), also
    for the user's own lines, cut to 30 characters with "…". Two processes of one folder are one
    game. `running` lists only the games that hold compute, in start order; `set_aside` lists the
    games the user set aside that still run. It is not in the free set (§6.4): an app asks
    `facts.read:hub.gaming.games`. A hub older than 1.50 has no value, which a reader treats as
    unknown names, never as no game;
  - `hub.gaming.why` also reads **`not_gaming`**: nothing is held (`hub.gaming` is false) and a game
    the user set aside still runs. A reader that doesn't know a token treats it as no reason;
  - "I'm not gaming" (the tray item, shown only while a game holds) sets every game that runs now
    aside until **that process** exits. It is never saved and never touches the toggle: the user's
    own Gaming mode always still holds. A new process (the same game started again, or the same
    process id with a new creation time), a second game, or a restart of Hideout holds again; the
    set-aside list lives in memory only. Turning Gaming mode off while a game holds it does the same,
    so one click always ends the hold;
  - `check` is `checking` from the start of the hub until the app watch (§4.6) reports its first scan,
    also with no game running; `ok` while the watch runs; `unavailable` once it ended or could not
    start, with every set-aside entry cleared. A hub that never watches games (a lab hub) says `ok`.
    While the check is not `ok`, `hub.gaming` holds only for the user's toggle, and `hideout --gaming`
    says `unknown`: a missing reading is never off;
  - `hideout.exe --gaming` has a third answer: `unknown (<what to do>)` and exit **6**, for `checking`
    or `unavailable` with the toggle off (a caller that may not grant gets the bare `unknown`). It is
    not exit 4, which stays the pipe being busy. The line names the games: `on (Escape from Tarkov is
    running)`, `on (Escape from Tarkov and Rust are running)`, `on (Escape from Tarkov and 2 other
    games are running)`, `on (you turned it on; Escape from Tarkov is running)`, and `off (you said
    you're not gaming; Escape from Tarkov stays set aside until it closes)` (exit 0). A caller that
    reads only 0 and 3, as every script in this repository does, reads 6 as "can't tell", and does
    not hold work for it;
  - the hub's log says each change of the check (`gaming: the game check is now unavailable (was ok)`)
    and each "I'm not gaming" with the games it set aside; the earlier lines of #2013 are unchanged.
  - this supersedes v1.42's "the hub keeps no name of any game": it keeps the game's folder name, for
    these words only. The exe file name is still only for the hub's log.
- **1.49** (#1879, contract item C-4: a tile opens its page), hub stays **1.17**: the `image` prop
  `opens` (§5.2), `child:<id>` (v1.56 gives a page `button` the same form). Hub-only: no new message, permission, manifest key or error id.
  A hub that has it opens the child page `<id>` of the app's own list when the user clicks the
  picture or presses Enter or Space on it; a hub that lacks it ignores the prop (the hub already
  ignores a prop it does not know on a node, §5.2) and draws the picture as always, which opens
  larger over the page. So no app needs a newer hub for it, and `hub = "1.17"` does not promise it
  (a 1.17 hub from before 1.49 lacks it). The rule for an app: the page has to work with a tile
  that only enlarges, as the list row with the same title still opens the page, and the picture's
  `label` says what it is either way.
- **1.48, clarification** (#1994, Part of #1987), hub-side only, no wire, manifest, permission,
  error id or version change: `hub.gaming` means "compute is held" and the keyboard's game layer
  (`keyboard.game_mode`) no longer turns it on, because the layer is no evidence that the GPU or CPU
  is in use (§8.8, §7.4). `hub.gaming.why` may read `keyboard` while `hub.gaming` is false: that
  is a hint for Hideout's own tray and `--gaming`. A reader of `hub.gaming` needs no change; an app
  that wants the layer for its own UI reads `keyboard.game_mode`. Measured load (a later slice) will
  join the hold, and the games list and the user's toggle stay. The hint line of `--gaming` reads
  `off (keyboard game layer is on; it pauses nothing)`; the tray's **Gaming mode** item and the
  strip say "game running" only for a running game, and the user's off click no longer hides the
  hint (the hub has no layer override any more).
- **1.48** (`HIDEOUT_DATA_ROOT`: a data folder per module id, handed at launch), hub stays
  **1.17**: a started module gets one more launch variable (§7.5), `HIDEOUT_DATA_ROOT`, the
  absolute path of a folder the hub made for that module id. No new message, call, permission,
  manifest key or error id, so an app has nothing to require and `hub = "1.17"` does not promise
  it. What must hold:
  - the folder is `<hub folder>\app-data\<module id>\` (§2.3), **per module id, not per
    version**: unlike `initialize.data_dir` (the per-version `data\`), it is long-lived. An update,
    a version folder swap and the removal of one version leave it as it is;
  - the hub makes it before the launch when it can, with an ACL for the current user only (§2.3)
    (an existing folder gets that ACL too), and never writes into it. A hub that can't make it, or
    can't vouch for it (the path or the folder is a link, or not a plain local path), leaves the
    variable out and starts the module all the same; a module that talks over the legacy stdio
    bridge (§8.2) never gets it. Only the module writes there. The same value goes to every instance of that id, so a
    hand-over's old and new instance share it (the module picks its one writer, for example with a
    lock file of its own);
  - a contained module's own container SID also gets write access to it, as for `data\` (§7.7).
    The folder is not virtualized: the path is the real one;
  - Remove keeps it unless the user picks **Delete my data too** in the Apps page's confirm
    (#1972): the choice shows for an app whose `[lifecycle] data` is `ask` or `remove`, with
    **Keep my data** selected; for `keep` it does not show and the data stays. Only that pick
    deletes this one module id's folder (never `app-data\` itself or another id's), after the
    app is stopped and its record and secrets are gone. Any other Remove (no one to ask) keeps it;
  - a `[[launch]]` program and a local service get no `HIDEOUT_` variable, this one included
    (§4.11, §4.12);
  - an older hub does not set it. A module MUST treat it as absent then and fall back to what it
    did before, and MUST NOT use a value that is not an absolute local path.
- **1.47** (`stop = "end"`: a local service the hub stops by ending the process it started), hub
  **1.17**: the `[[local_service]]` key `stop` (§4.12) may be the word `"end"` instead of a list of
  commands. For a service that has no stop command, the hub then stops it, on `local.service.stop`,
  for `stop_with_app` at a quit and for an app's own idle stop alike, by ending the one process its
  own record names (§8.13). No new message, call, permission or error id (any other string, or a
  value that is neither a string nor a list of commands, is `manifest.local-service`; a file that
  writes `"end"` without `hub = "1.17"` is `manifest.hub`). What must hold:
  - nothing changes for a manifest that writes a list of commands, or no `stop`: its commands run
    as before;
  - **only the process the hub started and recorded.** The record line the hub wrote when the
    service came up names the process that answered on the `health` port: its pid, its creation
    time and the path of the program it runs, in the boot it was written in. A service the hub
    found already running has no such line, and a stop of it ends nothing (`ours` false), exactly
    as for stop commands;
  - **checked again right before, on the open handle.** The hub ends the process only if all of
    these hold at that moment: the line is the hub's and from this boot; the process listening on
    the `health` port is the recorded pid with the recorded creation time; the recorded program is
    not under `%SystemRoot%` nor in a folder an app can write (the rules a start command's program
    meets, §4.12); and the hub, holding one open handle to the pid, reads the same creation time
    and the same program path (case ignored) from that handle. Another pid, another creation
    time, another program, another boot, an unreadable value or a line made before the hub
    recorded a program: nothing is ended, the answer says it was left as it is, and a stale line
    goes as for stop commands;
  - **never by name, never by port alone, never a tree.** Exactly one process is ended
    (`TerminateProcess`, no graceful step: a process without a stop command has no graceful way
    in). What it started itself is left to it. The process the record names is the one that
    answered on the port, which for a program that starts another (a Python virtual environment's
    launcher starts the interpreter) is the inner one. For `"end"` the hub records it only when it
    is a program the hub started or a descendant of one (the parent chain reaches a process the
    hub spawned, which still runs with the start time it had); any other listener is not recorded,
    so the start answers `running` with `ours` false and nothing is ended for it later;
  - **bounded.** After the end the hub waits for the `health` address to stop answering, reading
    it at growing gaps, for no longer than `stop_s` (the quit's own limits apply as for stop
    commands); then it answers or logs as a stop does. An end that fails, or a service that still
    answers, is one log line, and the record line follows the rule of stop commands (kept at a quit until the
    service is seen down);
  - a start that never answered has no recorded process, and a `"end"` service has no stop
    command to run for a failed start. Instead, a start that fails or runs past `start_s` ends
    each program it spawned, by the pid, creation time and program path read when it was spawned,
    on the same terms as the end above (the program outside `%SystemRoot%` and the folders an
    app can write; the runner ends it only if all three still match; a program that ended, or
    whose pid another program took, is not ended; within `stop_s`; never by name, port or tree,
    so what such a program started itself is left to it; after the end the hub reads `health` once and logs a line if the service still answers). A start that spawned nothing, or
    found the port answering already, ends nothing. No wire shape changes;
  - the Allow dialog's sentence for such a service ends with "When {app} no longer needs it, Hideout stops it at once, like End task in Task Manager, so it gets no chance to save first"
    (§4.12), and a changed `stop` is a changed program line, so the hub asks again.
  An older hub reads the manifest's `hub = "1.17"` first and says it needs a newer Hideout, as for
  1.44. An app that must also run on a 1.16 hub writes stop commands instead.
- **1.46** (an app that wants to know the user is about to write, `activity` and `ui.activity`), hub
  stays 1.16: the `text_input` prop `activity` (§5.2) and the notification `ui.activity {panel, node,
  kind}` (H → M, §5.3, §5.9), `kind` being `focus` (the field gained the keyboard focus) or `typing`
  (its text changed). No new call, permission or manifest key; an older hub ignores the prop and
  never sends the notification, and an app that does not know it drops it (JSON-RPC). What must hold:
  - the notification carries no text, no length of text and no key: `panel`, `node` and `kind`
    only;
  - it is sent only to the app that owns the panel, only for a `text_input` that app has marked
    `activity: true` at that moment, and never for a `secret` field;
  - it is sent only while the panel is on screen (`visible`, §5.9) and the hub's window has the
    focus: never for a `hidden` or `closed` panel;
  - at most one per field in any 5 seconds: the first event after 5 seconds have passed since the
    last one sent for that field is sent, and an event inside that time is dropped, not kept for
    later (no trailing report is queued, and no timer is set for it); `focus` and `typing` share the
    one limit;
  - the app learns only that the field is in use, at 5 second resolution: never how much was typed,
    what, or when within the 5 seconds;
  - it is event-driven and best effort: nothing polls, and one for an app that is not connected is
    dropped;
  - an app MUST NOT rely on it. An older hub never sends it and an app cannot tell that apart
    (`hub = "1.16"` alone does not promise it), so an app that starts work on it MUST also start
    that work on `ui.visibility` `visible` and on the user's own send, and treat `ui.activity` as a
    head start only. An app SHOULD ignore a `ui.activity` for a panel or node it does not know.
- **1.47, clarification** (#1826, text that disagreed with the hub), no wire, manifest, permission,
  error id or version change: §8.13 said a failed start always runs the stop commands; the hub
  runs them only when at least one start command started, and none when not even the first did
  (#1820). The install-folder note no longer calls the per-user `%LOCALAPPDATA%\Programs\Hideout`
  install planned; it is in use, and only the signed, published release is still planned. The
  `cache\panels\<id>\` panel cache of §2.4 is specified but not yet written to disk by the hub,
  and the text now says so. A test pins each of the three.
- **1.46, clarification** (#1825, which job a started program may stay in), hub-side only: §8.13
  said a program the hub starts is started "apart from every job" and checked to have left; on
  Windows 11 every start context (an Explorer shortcut, Task Scheduler, an agent's shell) sits in
  a job and the program the hub makes stays in one, so every start was refused. What holds is the
  heuristic in §8.13 about the hub's own job: refused only when that job has kill-on-close and
  holds no process outside the hub's tree; a breakaway Windows refuses (error 5) is made again
  without. It does not read jobs above the hub's own, and it does not stop the owner of a job
  from ending it. A `launch` button starts the same way (§4.11, which also notes the
  job's other limits). No message, manifest key,
  permission, error id or version changes.
- **1.46, clarification** (#1806, how much a `secret` field sends), hub-side only: a `submit` from
  a `secret` field is at most **4,096 bytes** (UTF-8). A longer paste is refused where it is typed:
  the hub sends no `ui.event`, empties the field and says why in the line under the panel (the
  same line a refused event uses, §5.3). It is a bound on a limit the wire already had (a line is
  at most 256 KiB, §8.1, and a key or password is far shorter); no app that sends a real key or
  password meets it. The SDK's `Session::request_secret`, and its reads and parses, keep a secret out
  of buffers that are freed unzeroed (module side, no wire change). No message, no manifest key,
  no permission, no new error id and no new version.
- **1.45** (an app that needs a pick of the shown option, `repick`), hub stays 1.16: the `choice`
  prop `repick` (§5.2). Hub-only: no new message, permission or manifest key. An older hub ignores
  it and sends no change for a pick of the option shown, which is how a `choice` always behaved.
  There is no call that tells an app which contract its hub has, and `hub = "1.16"` alone does
  not promise `repick` (a 1.16 hub from before 1.45 lacks it), so the rule for an app is: a page
  that sets `repick` MUST still make sense when a pick of the shown option does nothing, by
  also offering a way out that works on every hub (for a choice, a pick of any other option), and treat `repick` as
  a convenience, never as the only way to leave the state.
- **1.44** (`stop_with_app`: a local service that stops when Hideout quits), hub **1.16**: the
  optional `[[local_service]]` key `stop_with_app` (§4.12), a boolean, default `false`. When it
  is `true`, the hub stops the service when Hideout quits, but only a service its own record says
  it started (§8.13), never one it found running. No new message, call, permission or error id
  (a non-boolean value is `manifest.local-service`; a file that writes the key without
  `hub = "1.16"` is `manifest.hub`). What must hold:
  - nothing changes for an app that doesn't write it: the service stays up after Hideout quits,
    as before;
  - the stop is the same one `local.service.stop` runs (the same rules, the same commands, the
    same record), for every ordinary end of Hideout: Quit in the tray or the window menu, a
    console signal, Windows ending the session (best effort there: Hideout gets 2 seconds, so
    the stop commands may not finish). Several services stop at once. A start that is still
    running at the quit is waited for (at most half the quit's time), then what it brought up
    is stopped;
  - the permission and withdrawal rules of `local.service.stop` apply at the quit too, read
    from what the hub holds for the app, so an app that is not connected at the quit is
    judged the same way: the hub stops the service only if the app's manifest asks for it, the
    app's version is not withdrawn, and the user's grant on file still holds
    `local.service:<id>`. If the user has taken the permission back, or the version was
    withdrawn, the hub does not run the stop; the record line stays, so the next start still
    knows it started the server, and the server stays up. The record alone is never enough to
    stop a service at a quit;
  - the quit never waits on it past a limit (15 s for a Quit, 4 s on a console signal, and
    Windows' own session-end wait of 2 s, each also capped by the service's `stop_s`): a stop that
    isn't done by then is left to finish and Hideout ends anyway;
  - the service's record line stays on disk until the service is seen down after its stop
    commands. A service that still answers, or whose stop didn't finish in time, is one log
    line and its record line is still there, so the next start still knows the hub started it;
  - the key stops the server. Whether a model loaded in it is freed by that is not
    guaranteed (nothing in the hub knows a model exists, and the tray's Quit does not first
    ask the app to unload);
  - a hub that crashes or is killed stops nothing (it runs no code); the service's own idle
    time-to-live is the backstop, and the next hub still has the record;
  - the hub keeps no GPU lock and doesn't know what a service holds: an app that must unload
    a model first does that itself before it quits, and the hub's stop is as blind to it as
    `local.service.stop` is.
  An older hub does not ignore the key: it refuses a manifest with an unknown key, so a file
  that writes `stop_with_app` says `hub = "1.16"` and a hub older than that reads it as needing
  a newer Hideout (as 1.39 did for `[[local_service]]`). An app that must also run on a 1.15 hub
  leaves the key out; its service then simply stays up after Hideout quits.
- **1.43** (#1788, an indent for a text line), hub stays 1.15: the `label` prop `indent` (§5.2).
  Hub-only: no new message, permission or manifest key. An older hub ignores it and draws the
  line at the margin, which is how the line was always drawn, so no app needs a newer hub for
  it. There is no call that tells an app which contract its hub has, and `hub = "1.15"` alone
  does not promise `indent` (a 1.15 hub from before 1.43 lacks it), so the rule for an app is:
  write the line so it reads true with no indent (a full sentence that makes sense as a note under the
  control just above it, as an unindented line always has: it may say "this folder" for that control
  and name other controls by their visible words, but it never points at the indent or its own
  place, as in "the indented line" or "the line below"), and treat the indent as spacing only.
- **1.42** (the gaming fact, slice 1b), hub stays 1.15: `hub.gaming` is also true while a game
  runs, and `hub.gaming.why` then reads `game` (§8.8). A game is a process whose program file is in
  a folder of the games list, a data file (§8.8, "The games list"). No message, no permission, no
  manifest key and no new error id. What must hold:
  - the list is data: the built-in list, plus the user's own `games.toml` in `%LOCALAPPDATA%\Hideout`,
    which only adds folders to it (a built-in folder always stays);
  - a launcher, a helper or a crash handler never counts, also when it lies in a game's folder, and a
    launcher whose folder is not listed (the Battlestate launcher) never counts on its own;
  - a list file that can't be used is refused whole, the built-in list stays, and Hideout's log says
    what to do (fix the line or delete the file, then restart Hideout);
  - reading the file can never stop the hub from starting, whatever the file holds, and is bounded
    (64 KiB, 256 `games` lines, 64 `not_games` words);
  - if the watch stops while a game runs, the hub is told no game runs, so `hub.gaming` is never
    held on by a watch that can't say any more;
  - the game's exit takes it back, from the process ending and with no poll; the hub keeps no name
    or path of any game, and publishes nothing but the bool;
  - turning Gaming mode off while a game holds it on ignores that game until it exits (memory only),
    as it does for the game layer;
  - a hub started for a lab run never reads the games of the user's PC.
- **1.41** (the gaming fact, slice 1a), hub stays 1.15: the hub fact `hub.gaming` (§8.8), a bool the
  hub always publishes, `false` included, that is true while the user has Gaming mode on or the
  keyboard's game layer is on; `hub.gaming.why` (§8.8) says which; the `[gaming] on` key of
  `hideout.toml` (§7.3), written only by the user's click on the tray's **Gaming mode**; and
  `hideout.exe --gaming` (§7.4), a read of the fact for a program that doesn't speak the pipe.
  What must hold:
  - the hub alone writes `hub.gaming` (a `facts.set` on it is refused, as on every `hub.*` fact);
  - a program outside Hideout reads it with no approval (§6.4): it is a bool and names nothing;
  - the keyboard's game layer counts only while a connected app owns the `keyboard.*` fact route,
    so an app that quit in game mode never holds gaming on;
  - "keyboard game layer" (the `why` word) means the keyboard itself reported a GAME or GAME+
    layer active (`keyboard.game_mode`), not a game running; it is read only from a layer report
    the keyboard sent on the current link (#1987): the layers last reported are forgotten when the
    link drops, so a reconnect is on the default layer until the board reports GAME again. The
    tray's **Gaming mode** off switch overrides it, as the next item says;
  - the user can always turn gaming off from the one tray item, also while the game layer holds it
    on: the hub then ignores the layer until it goes off or its app leaves, and not after a hub
    restart (the saved toggle does survive one);
  - an app that finds no value for `hub.gaming` is on a hub older than 1.41 and MUST treat that as
    not gaming. A hub build handed out between 1.40 and 1.41 has no such fact, so an app should not
    rely on `hub = "1.15"` alone for it.
  Game mode itself still presses, hides and greys no action (§8.9). No message, no manifest key, no
  permission kind and no new error id; Hideout's own programs and the apps that read the fact are
  the ones that pause local model loads. Game detection by a running game's process is a later
  slice and adds a reason to `hub.gaming.why` only.
- **1.40** (#1760, a page button that starts a new child page), hub stays 1.15: the `button` props
  `new` and `group` (§5.2, §5.10). Hub-only: no new message, no permission and no manifest key.
  An older hub ignores them and draws a plain button that sends `ui.event`, so the button needs no
  newer hub; an app that must work on an older one answers the click. Hub 1.15 is not released
  before #1760 (it arrived with 1.39, in the same unreleased 0.3), so no shipped 1.15 hub lacks
  `new`; a hub build handed out between 1.39 and 1.40 would, and an app should not rely on
  `hub = "1.15"` alone for it. Also: a group's New button now stands at the end of the
  group's header, after its note, when it does not fit beside the title; and §2.3 says the
  module's `data\` folder is per version, as the hub has always made it.
- **1.39** (#1762, A3 S2b: a local service the hub starts for an app), hub **1.15**:
  - the manifest table `[[local_service]]` (§4.12): `id`, `name`, `start` (commands), `stop`
    (commands), `health` (an address on this PC), `start_s`, `stop_s`;
  - the permission `local.service:<id>` (§6.1), which names one of them; each needs the other;
  - the calls `local.service.start {service}` and `local.service.stop {service}` and the event
    `local.service.state` (§8.13). The hub starts the commands apart from every job, hidden; a
    service that answers already is never the hub's; the hub stops only what its record says it
    started;
  - new error ids `manifest.local-service`, `local.denied` and `local.argument` (§15).
  A manifest that declares `[[local_service]]` says `hub = "1.15"`, so an older hub reads it as
  needing a newer Hideout. Nothing else changes for an app that doesn't declare one.
- **1.38** (a row's one action, such as Delete, and things gone for good), hub stays 1.14:
  `action {label, ask, confirm}` on a row of `ui.children`, the call `ui.child.action {panel}`
  and the notification `ui.child.gone {panel}` (§5.10). Hideout draws the row's button and its
  confirm; only the confirm sends the call. The answer `{}`, `ui.child.gone`, and now also a
  `ui.gone` answer to `ui.child.open`, close every tab of that child at once, with no click, and
  forget it: no Ctrl+Shift+T, and its title is kept nowhere. A child page's title is no longer
  saved with the hub's tabs at all, and a restored child tab is dropped unseen when a whole list
  (no `more`) arrives without it. Additive for apps: an older hub ignores `action` and
  `ui.child.gone` and never sends the call. No manifest key, no permission and no new error id.
- **1.38, clarification** (A3 S0, job memory for big apps), hub-side only: `[limits]
  memory_mb` may now ask for **more** than the hub's default of 4,096 MiB, up to the hub's most
  an app may ask, **8,192 MiB**; the supervisor honours it. A larger ask is refused with a log
  line and the default holds (it is no longer clamped); so is one under 16 MiB that reached the
  hub. `cpu_percent` is unchanged: clamped to the default 50 %. The ask is the manifest's data
  only: it is not a permission and the user is not asked. No message, no manifest key, no new
  version.
- **1.37** (#1700, a program Hideout keeps for an app), hub 1.14: `hosted` and `address` on a
  `[[launch]]` entry (§4.11); a `service` app file added by the user may declare `[[launch]]` (§3);
  `[ribbon] added` and `[modules.<id>] start_with_hideout` in `hideout.toml`, written only for the
  user's own click (§7.3); the facts `module.<id>.launch.<entry>` (§7.8). No message, no
  permission and no new error id.
- **1.37, clarification** (#1743, an app's pages on the ribbon before it runs), hub-side only:
  the cold page (§2.4) is also made for a `page` panel that the app's installed file declares and
  the hub's copy does not, when that file names the same id, version and program; and a cold page
  is not on the ribbon while the app is off. No message, no manifest key, no new version.
- **1.37, clarification** (#1700, slice 8b: Hideout hosts every app), hub-side only:
  - every app's pages are on the one ribbon. `[ribbon] added` in `hideout.toml` is **ignored on
    read** and no longer written (removing an app still takes its id out of an old list); a
    dev-folder app's item only carries a pencil mark (§7.3);
  - `[dev] on` reads as **on when absent**: dev folders are on by default and `on = false` turns
    them off. The Settings > Developer switch shows only while they are off and only turns them
    on; only a hand edit of `hideout.toml` turns them off. Each app still needs
    the user's Allow, and nothing else changes about the checks on a dev folder (§3, §12.6);
  - after a dev-folder app's rebuild settles, and once the app is not restarting, stopping or
    updating, the hub uses its changed app file by itself when the file asks for nothing the user
    has not answered and keeps the same program line (`run[0]`, its arguments, and each hosted
    entry's `run` and address); otherwise the row keeps **Update in Hideout**. Nothing is said;
  - the cold-page clarification above also leaves out a `page` panel of the hub's copy that the
    installed file no longer declares, when that file names the same id and program, whatever
    its version, except that a newer file that would leave the app with no page keeps the copy's
    pages until the update.

  No message, no manifest key, no new version.
- **1.36** (#1699, a switch for dev folders), hub 1.13: `[dev] on` in `hideout.toml`, written only
  by the hub's Settings > Developer switch, turns dev folders on in any build; `HIDEOUT_DEV_MODE=1`
  keeps doing so in builds with lab switches, and the installed hub still ignores it and
  `HIDEOUT_DEV_UNSIGNED` (§3, §7.3, §7.6, §10, §12.6). It changes nothing about unsigned sideload
  or about any check on a dev folder. No message, no manifest key, no permission and no new
  error id.
- **1.35** (#1698, what a terminal pane needs), hub 1.12: `send` on a one-line `text_input`,
  `rows` on a streamed `text` or `markdown`, `keys` on `tabs` and the button target
  `opens: "here#<node id>"` (§5.2, §5.4). All additive: no message, no manifest key, no
  permission and no new error id.
- **1.34** (#1695, a page in two panes and what a side pane shows), hub 1.11: the node types
  `split` and `diff`, the button props `pick` and `pick_title`, `report` on `tabs`, `home` on
  `text_input` and `follow_end` on a split's first pane (§5.2), the `ui.event` kinds `picked` and
  `tab` (§5.3), `new` on a group of `ui.children` and `group` on `ui.child.open` (§5.10). All
  additive: no manifest key, no permission and no new error id.
- **1.33** (#1694, a list under a page and pages opened from it), hub 1.10: `ui.children`,
  `ui.child.open` and `ui.child.set` (§5.10), the `page` root prop `follow_end` (§5.2), the
  optional `panel` and `node` of `channel.create` (§8.4) and the error id `ui.gone` (§15). A
  panel id with a `.` in `ui.register` is `ui.undeclared`, as it was: it names a child page. No
  manifest key and no permission.
- **1.28, clarification** (#1640, an app's own entry): an installed app uses its own source's
  entry (§12.5), at a launch, for what it provides and when going back. A kept previous version
  its source no longer lists, or can't be asked about now, is not offered; new hub facts
  `module.<id>.unlisted` and `module.<id>.unchecked` (§7.8). So going back needs the app's source
  to keep listing the earlier version (§12.4). The app starts after going back, and "Went back" is
  said, only once going back succeeded. No message, no manifest key, no new version.
- **1.28, clarification** (#1575, a withdrawal follows the version that runs), hub-side only: a
  withdrawal ends once an accepted catalog no longer revokes the withdrawn version, whichever
  version is installed; an instance taken back after a hub restart gets no channel until the
  version it runs is known not to be withdrawn; a withdrawn version gets no new lease; and a
  process of such a version stays refused while another version starts (§7.9, §8.4, §8.5).
  No new message, field or manifest key.
- **1.28, clarification** (#1634, what a live stream carries): §6.2 now states the four states
  of a `channel.open` item, the words said for each, which catalog entry vouches for a stream,
  and that the list code covers them. A stream whose risk class or capability line is missing or
  unreadable is unknown.
- **1.28, clarification** (#1570, refusals in words), hub-side only: the `data.reason` a module
  gets from a refused `net.open`, `audio.inputs.set_mute`, `apps.watch`, `lighting.lease` or
  `facts.set` says what it wanted to do and shows no permission's id; a refused `facts.set` now
  carries one. Codes and `message` are unchanged. No new message, field, manifest key or version.
- **1.28, clarification** (#1574, a host name has DNS's bounds): a `net.connect:` host is at
  most 253 characters and each of its labels at most 63; a longer one is
  `permission.argument` (§6.1). No new message, field, manifest key or version.
- **1.28, clarification** (#1518, which programs run is not an outside program's to read),
  hub-side only: `apps.watch:` and the `facts.read:` patterns inside the app facts (`apps.*`) are
  never-class for a program outside Hideout, a kept Allow of one is dropped, and a
  `facts.read:*` it was allowed leaves the app facts out (§6.4, S1); `channel.create`'s
  `consumer` carries a program's name cleaned and cut (§8.4); readers decide nothing by a lease
  holder's name (§8.5). No new message, field, manifest key or version.
- **1.28, clarification** (#1584, an app's events need an app that may send them), hub-side only:
  a provider's event is passed on only while the sending connection is ready, its version isn't
  withdrawn, and it may provide the event's name (§6.3) by a grant still switched on; a `to`
  that is present and isn't a live lease of the sender's drops the event; and a connection of a
  withdrawn version (§12.4) is sent no provider event, `facts.changed` or `app.window.*` (§8.5).
  No new message, field, manifest key or version.
- **1.28, clarification** (#1516, a stop ends what a module started before a hub restart),
  hub-side only: a restarted hub opens a module's own Job Object again, so a later stop, turn-off
  or Remove ends what the module started before the restart too, and the jobs ended instances
  left with processes in them stay listed across restarts (§7.9, with the limits). No message,
  no manifest key, no new version.
- **1.30** (#1218, the cold page), hub 1.7: the optional `label` key of `[[launch]]` (§4.11)
  and the page the hub itself draws for an app that has not registered one (§2.4). No message
  and no error id.
- **1.31** (#1696, panel controls), hub 1.8: `name`, `suffix`, `step` and `commit` on `slider`,
  a slider with no value, `label`, `name`, `swatches` and `picker` on `color`, and the button
  targets `opens: "apps"` and `opens: "panel:<id>"` (§5.2, §5.3). No message and no error id.
  Added before the first release of 1.31 (#1693): the `secret` prop of `text_input`, a masked
  field for a password or key (§5.2). No message and no error id.
- **1.32** (#1711, send and open at a node), hub 1.9: the `send` prop of a multiline
  `text_input`, a send button the hub draws beside it, and the button target
  `opens: "panel:<id>#<node id>"`; a node an `opens` names is brought into view through its
  `tabs`; a plain `text_input`'s `label` is drawn and names the field; a refused send keeps the
  text (§5.2, §5.3). No message and no error id.
- **1.29** (#1218, a start button for a program the app declares), hub 1.6: the manifest table
  `[[launch]]` (§4.11), the button prop `launch` on a `page` panel (§5.2), the `ui.event`
  kinds `launched` and `launch-failed` (§5.3), the error ids `manifest.launch` and `ui.launch`
  (§15), and §5.8 lets the Vulpes web server start on the user's press.
- **1.28** (#1534, an event follows its permission): `devices.changed`, `key.event` and
  `gpu.changed` reach a connection only while it holds the event's permission, whether the
  provider broadcasts them or sends them `to` a lease (§8.5). An addressed one whose holder
  doesn't hold it is dropped; the lease stays, and it is delivered again once the permission is
  held. Addressed events that take no permission are unchanged. No new message, field or
  manifest key; `hub` stays 1.5.
- **1.27** (#1534, a connection ends when it is no longer allowed): the network broker's grant
  is checked after `net.open` too (§8.10). When what a connection may do narrows, the hub ends
  every stream that `net.open` would no longer allow, a listener together with the connections it
  accepted, with one `net.closed` each, and answers an open still connecting with error 5
  `net.denied`. Streams still covered stay open. Nothing is sent when a grant widens. While an
  app's running version is revoked (§12.4), none of its connections may hold such a stream:
  they end the same way and `net.open` answers error 5 `net.denied`. A connection a module made
  by itself, not through the hub, is not one the hub can end (§7.7). No new message, field or
  manifest key; `hub` stays 1.5.
- **1.26, clarification** (#1534, a revoked version gets no new channel): while an app's version
  is revoked (§12.4), no connection of the app gets a new channel, whether it was made before or
  after the revocation (§8.4). Of two reads of what an app asks for, an older one never replaces
  a newer one (§6.4). No message, no manifest key, no new version.
- **1.26** (#1534, asked and not allowed means off): an app that asks for a permission covering
  something its manifest's declaration does, and isn't allowed it, gets nothing from the
  declaration (§6.4): the declared channel is not offered (§8.4), the `facts:` provide writes
  nothing and the values the app wrote are removed (§8.3), and a fact it may not read does not
  start it (§4.6). Its `lighting.lease` calls answer 5 while it asks for `lighting.lease` and
  isn't allowed it. An app that never asked keeps what it did. A "no" to `channel.offer:`,
  `facts.write:`, `facts.read:`, `apps.watch:` or `lighting.lease` outlasts an update that
  stops asking. No message, field or manifest key.
- **1.25, clarification** (#1534, a restart claims nothing it couldn't check): only a process
  its record positively identifies is taken back or ended (§7.9); any other stays on record and
  nothing starts beside it. How an app runs is never said to be limited unless it was checked.
  New hub facts `module.<id>.earlier` and `module.<id>.relaunched`, and
  `module.<id>.failed` can be `earlier` (§7.8). No message, no manifest key, no new version.
- **1.25** (#1534, app channels end): the hub also sends `channel.closed` (§8.4) when an app may
  no longer open a channel it was handed, and when a provider may no longer offer one, the
  panel host's streams included. A channel being made at that moment is not handed out, a
  revocation of either app's running version included. Past the bound on all handed-out
  channels, whoever holds the most gives way first. No new message or field, and `reason` stays
  `"revoked"`. A provider older than v1.24 ignores the notification, so its stream stays open
  until either side closes it.
- **1.24, clarification** (#1534, saved secrets need the permission): `secrets.get` and
  `secrets.set` are served only while the app holds `secrets`, as every other gated method is
  (§6.3). Otherwise they answer 5, "Not allowed in Hideout yet. The user can allow it there.",
  and nothing is read or changed. Saved values are kept. No message, no manifest key, no new
  version.
- **1.24, clarification** (#1517, safe mode's buttons): the hub fact `module.<id>.held` (§7.8,
  §7.10) says safe mode holds a module back, so Hideout hides the buttons that cannot start it
  and says why. Additive: a hub fact, no message, no manifest key, no new version.
- **1.24** (#1470, Forget ends channels): `channel.closed {channel, consumer_pid?, reason}`,
  a new H → M notification (§8.4). The frames of a channel never pass through the hub, so only
  the provider can end a stream: when the user forgets a program outside Hideout, the hub
  tells the provider of every channel that program file was handed under what it lost. The
  provider closes every pipe of that channel it made for that consumer, connected or still
  waiting. `reason` is `"revoked"`. Additive: a provider older than v1.24 ignores the
  notification, and its open stream then lasts until the provider or the program closes it;
  both SDKs handle it by themselves for the pipes they made. No other message changes.
- **1.23** (#1420, Resume after a failed resume): `lease.holders {family, names, owed?}` takes
  an optional `owed`, a JSON bool, false when absent. With `owed: true` and no names the
  family stays in the fact `module.<provider>.lease_holders` as `[]` ("nobody holds it, but
  the provider still owes a resume"), so the tray's Resume item stays for a retry; with
  `owed: false` and no names the family is removed as before. Within a provider's
  fact, names (its own or the hub's callers') replace the `[]`; a reader that combines
  providers, like the tray, shows names when any provider lists one. A
  reader MUST NOT read `[]` as "held by someone". `owed` is not a lease and not a holder: it
  ends with the module's connection, shares the 8-family cap, the 100 ms rate limit and the
  route check of v1.21, and the hub never clears it by itself (the provider resends once the
  retry settles). Anything but a JSON bool is −32602 ("owed is true or false"). Additive: a
  hub older than v1.23 reads `lease.holders` by field and ignores `owed`, so the family
  vanishes from the fact when the names do, as before. Contract crate: `LeaseHolders.owed`.
  `hub` stays 1.5 (§8.7).
- **1.22** (an Allow reaches a running module): a module connection's capabilities are read
  from the module's grants at `initialize` and now follow the grants the hub holds in memory
  while the module runs. Wider: after the user's Allow the calls the module makes next are
  checked against the wider grant, with no restart, on each connection whose verified program
  (path and hash, §7.5) is the one the Allow was bound to; an instance of another build, or
  one with no verified identity, keeps what it has until its next start. A bridged connection
  (§8.2) has no identity from `initialize` (#1558): at each such Allow the hub looks up the
  program of the process it started or took back for the app, only when that process is the
  connection's, and compares it. A withdrawn version is not looked up, and the answer is not
  kept, so it never serves a keyboard grant. Narrower: after a
  turn-off (or a narrowing from the file) the next calls of every connection are checked
  against the narrower grant at once, and a fact subscription or app watch the connection may
  no longer hold ends. Not touched by this: leases the module holds as a caller, channels it
  has open and calls already under way. `module.grants {added, ended}` (H → M notification,
  §8.8) tells the connections it is about, and nobody else: `added` is what an Allow just gave
  the connection, `ended` the connection's own subscription ids a narrowing just ended. The
  notification grants nothing: `added` only says a call that was denied is worth sending
  again, and the hub checks that call as any other. The module SDKs keep each
  `facts.subscribe` the hub denied or ended (64 at most, the oldest dropped) and send them
  once more per `module.grants` with a non-empty `added`, with no timer. A module that no longer
  wants one calls the SDK's `forget_denied(pattern)`. Not sent on a v1
  connection. Additive: the hub version stays 1.5; an older hub never sends it and an older
  module ignores it.
- **1.21** (#1142, who holds a pause): a provider can name the callers it holds leases for
  outside the hub. `lease.holders {family, names}` → `{}` (M → H, §8.8): the hub keeps the list
  per module and family and adds the names to the fact `module.<provider>.lease_holders`
  (§8.5), so the tray's Resume item and the provider's own page read one list. The latest call
  replaces that module's list for the family, an empty list removes it, and every list ends
  with the module's connection. Each name is cleaned like a holder name (hidden characters
  dropped, at most 32 characters; one that is empty after that is "An app"), at most 16 are
  kept, each once. The names are the callers' own words and nobody checked them: they are shown
  as names, never as an app the hub vouches for; a name may imitate a module's or an app's, so a
  reader treats every holder name as untrusted text. A module lists at most 8 families (names
  up to 64 bytes) and only a family it has a route in (else −32602); a call that changes its
  lists within 100 ms of its last change is refused with error 8 `rate limited` (the
  provider resends on its next change), and one repeating the current list is a no-op. A
  connection's lists end with it, so a swap's new instance never inherits the old one's.
  No new permission: it only names holds of the module's own. Contract crate:
  `lease::LEASE_HOLDERS`, `LeaseHolders`; schema type `lease.LeaseHolders`. `hub` stays 1.5
  (§8.7): an older hub answers `lease.holders` −32601, which a provider takes as "the hub lists
  hub callers only". (v1.23) `owed` is described under 1.23 above.
- **1.20** (OMEN sensors, the subscriber-demand signal): a module that owns a fact pattern
  learns whether anyone listens to it, so it can sample only then. `facts.demand {pattern,
  subscribers}` (H → M, §8.8) is a notification the hub sends to the module that registered
  `pattern` (§8.3), only when the number of live `facts.subscribe` subscriptions that overlap
  `pattern` goes from 0 to non-zero or from non-zero to 0 (a second subscriber or a leaving one
  of two sends nothing), and once after the module's `module.register` result when the count is
  already non-zero (a start or restart of the provider). The module's own subscriptions are not
  counted. A closed connection counts as leaving. `subscribers` is a count only: who subscribed
  is never sent, so there is no new permission and no manifest key; every `facts:` owner gets it
  for its own patterns, and a module that doesn't know it ignores it (JSON-RPC notification).
  Contract crate: `messages::FACTS_DEMAND`, `FactsDemand`; schema type `messages.FactsDemand`.
  `hub` is 1.5 (§8.7): a provider that needs the signal declares `hub = "1.5"`.
- **1.19** (H5.5, the sign-in double start): the hub can be asked to show a module's page, and an
  outside tool can read the hub's state fact for one module. (a) `hub.show {id}` (C -> H, §8.8):
  the hub brings the page of module `id` to the front, as the Open button on a notification
  does. It carries no secret and needs no permission: the check is the caller. Only a process
  the hub verified on the router pipe (same user, the pipe's own admission, §2.3, §7.7) that
  runs in no AppContainer may send it; a bridged plugin, a connection whose process is unknown
  and a contained process are refused with error 5, and an id that is not a module the hub
  knows is -32602 (the one exception is `hub.modules`, the hub's Apps page; no other hub page is
  accepted). It changes which page shows and nothing else. Contract crate:
  `messages::HUB_SHOW`, `HubShow`; schema type `messages.HubShow`. (b) No new message for the
  state: a tool granted `facts.read:module.<id>.state` reads it with `facts.get` as any fact
  (§6.1, §8.6), which is how `foxglove.exe` learns that the hub runs Foxglove (`"running"`)
  before it decides to defer to it (§8.6, one-owner rule). `hub` is 1.4 (§8.7): a client that
  sends `hub.show` to an older hub gets -32601, which it takes as "can't ask" and starts
  normally.
- **1.18** (#1248): the tray's Resume reaches the provider. After the hub ends a family's leases
  for the user (the tray's *Resume wallpapers*), it sends the provider `lease.end {family}`
  (H → M, §8.8), a notification, so the provider ends the holds it keeps itself, such as
  Foxglove's local API callers, which the hub can't see. The provider answers nothing and MUST
  NOT send `lease.end` back for it. A provider that doesn't know it ignores it. `lease.end`
  stays M → H as a request too (v1.17); the two directions don't meet. `hub` stays 1.3 (§8.7).
- **1.17** (#1142): who holds a provider's leases, and a way for the user to end them (§8.5).
  The hub keeps the fact `module.<provider>.lease_holders` = `{"<family>": ["<name>", ...]}`
  while somebody holds a lease there: each holder by the name people know it by (a module's
  display name, a tool's `initialize` name; hidden characters dropped, at most 32 characters),
  never lease ids or reasons; absent while nothing is held. The hub's tray offers Resume for a
  family it has words for (`wallpaper-engine`), and a provider ends its own leases of a family
  with `lease.end {family}` → `{ended}` (M → H, §8.8) on the user's word in its page; either
  way each lease closes `revoked`, the holders aren't told and their next call naming one
  answers `lease.unknown`. `lease.end` is a hub-owned name (§8.3). Contract crate:
  `lease::LEASE_END`, `LeaseEnd`, `HOLDERS_FACT`, `holders_key`, `family`; schema type
  `lease.LeaseEnd`. `hub` stays 1.3 (§8.7): an older hub answers `lease.end` −32601, which a
  provider takes as "no Resume here".
- **1.16** (#1234): the tray menu's quick actions, built. An `action` panel (§5.1) is one tray
  menu item in the frame's pinned quick actions place; its id names the `[[actions]]` entry it
  presses (one that names none shows no item, so no manifest that read before is refused), its
  `title` is the words, its `when` decides whether it shows, from the hub's facts cache. While
  the module runs, the first `button` of its registered `action` tree may change the words and
  grey the item. A press is `action.invoke {action, source: "tray"}`. Three rules (§4.6, §8.8):
  (a) a press on a module with no connection starts it and is delivered once it is ready, at most
  10 s later, else the hub tells the user in a notification; (b) an `action` panel does not
  start its module at enable (the UX3 rule now covers bound keys only); (c) `tray` is a user
  source, accepted wherever `key` is. Nothing but the user's click presses an item (§8.9).
  Additive: no message, field or manifest key; `hub` stays 1.3 (§8.7).
- **1.15** (#1120): a caller holds at most 16 live leases at one provider (§8.5), counted by
  the router's caller key (a module's id, a tool's name), so a second connection buys no room;
  a result over it isn't passed on (error 8, `lease.limit`) and the provider hears
  `lease.closed {reason: "revoked"}` for it. Foxglove's legacy module serves
  `wallpaper-engine.pause/release/status` through the router with string lease ids. New error id
  (§15): `lease.limit`. Contract crate: `lease::MAX_PER_CALLER`. `hub` stays 1.3 (§8.7): one
  refusal, no message and no manifest key.
- **1.14** (#1229): provider lease ids, the hub's half of §6.3 open item (d) (§8.5). A lease id
  is a string of 1 to 128 bytes without control characters, never handed out twice by one
  provider connection; a `lease` that isn't one is passed through and never recorded. Every
  caller reaches a provider over the hub's one connection, so the hub is what keeps them apart:
  a routed call whose params carry a string `lease` is forwarded only when the calling
  connection holds that lease at that provider, else it answers −32602 `lease.unknown` and the
  provider never sees it (a forged, guessed, ended or another caller's id). A result naming a
  lease another connection holds is not passed on (error 6, `lease.reused`; the first holder
  keeps it). A lease handed out to a caller whose connection ended meanwhile is closed at once
  (`disconnect`). A routed call's params must be an object: positional params answer −32602,
  since they could carry a lease past the check. When a provider's connection ends, its live leases end with it, and its next
  connection gets `lease.closed {lease, reason: "restart"}` for each when it sends
  `module.ready`, before any waiting call, so a provider process that outlived its connection
  drops them. A provider MUST treat a `lease.closed` reason it doesn't know as ended.
  `lease.closed` is a hub-owned name (§8.3): a module can't send it. New error ids (§15):
  `lease.unknown` and `lease.reused`. Contract crate: `lease` (`LeaseClosed`, the reasons, the
  id rule); schema type `lease.LeaseClosed`. `hub` stays 1.3 (§8.7): one new reason value and
  two refusals, no message and no manifest key. Vector:
  `transcripts/lifecycle/lease-unknown-refused.json`.
- **1.13** (#1108): the hub answers `apps.watch {exe}` (§8.12), the call the SDK's `watch_app`
  makes (Foxglove API 1.3), which the hub answered −32601, so Broadcast Status couldn't tell
  when OBS opens. It is served on top of the app watch (§4.6), with the facts' permission
  `apps.watch:<name>.exe`: the answer is Foxglove's `{exe, open}`, `open` 1 while
  `apps.running.<name>` is true and 0 otherwise, and each flip of that fact sends
  `app.window.appeared` (`open` 1) or `app.window.closed` (`open` 0) to the connections that
  watch the app, nobody else. Event-driven: the events ride the fact's change, nothing waits on
  a timer. Modules only; a watch ends with its connection. `apps.*` and `app.window.*` join the
  hub-owned names (§8.3). New error ids (§15): `apps.denied` and `apps.argument`. `hub` stays
  1.3 (§8.7): an older hub answers −32601, which the SDK's callers already take as "can't say"
  (Broadcast Status then connects only at start), so nothing has to be negotiated. Vector:
  `transcripts/apps/watch.json`.
- **1.12** (#1102): the hub's host services: the calls the first-party plugins already make
  through Foxglove's API (1.2, 1.3), which the hub answered −32601. **Network** (§8.10):
  `net.open {kind, host, port}` → `{stream}`, `net.send {stream, data}`, `net.close {stream}`
  and the events `net.data`, `net.accepted` and `net.closed`, on the wire Foxglove API 1.3 and
  the SDK use. The hub opens what the caller's grant names (`net.connect:<host>:<port|*>`,
  `net.listen:udp|tcp:127.0.0.1:<port>`, or `net`), so a contained module (§7.7) reaches exactly
  that; at most 16 streams a connection and 256 in the hub; every stream ends with its
  connection. Security review (#1107): a whole open takes at most 20 s and an open nobody
  waits for is closed; a granted name never reaches loopback or the LAN after it resolves
  (only a grant naming the address does); listens are exclusive; a wildcard over a numeric
  label is no permission (vectors in `permissions/permissions.json`); modules can't send
  hub-owned notifications; the microphone's event context is random per run. **Microphone** (§8.11): the hub follows the default communications microphone
  through Core Audio's callbacks and publishes `mic.state`, `mic.endpoint_id`,
  `mic.endpoint_name` and `mic.error` (hub facts, read with `audio.inputs.read`);
  `audio.inputs.set_mute {muted}` needs `audio.inputs.mute`. `net.*` and `audio.inputs.*` join
  the methods only the hub answers (§8.3), `mic.*` the facts only the hub writes. New error ids
  (§15): `net.denied`, `net.argument`, `net.stream`, `net.io`, `net.limit`, `audio.denied`,
  `audio.unavailable` and `audio.backend`. `hub` is 1.3 (§8.7): new hub messages, no manifest
  key; a module that needs them says `hub = "1.3"`, and an older hub lists it needs-hub instead
  of running it into −32601. Spec 1.11 (#991) stayed `hub` 1.2. Vectors: `transcripts/net/open-refused.json`,
  `transcripts/net/stream-refused.json` and `transcripts/audio/set-mute-refused.json`;
  `manifests/invalid/hub-newer-minor*.toml` now say `1.4`, and the hub's `initialize` results
  say `1.3`.
- **1.11** (#991): the Hideout release a module version needs. A catalog entry may carry the
  optional `min_hub_release` `{version, url}`: the first Hideout release that serves this
  module version, and that release's page (§12.4). **Update Hideout** on a Needs a newer
  Hideout card and Apps page row opens that page when the installed version's entry in its own
  source's accepted catalog has one and its `url` is on the allow-list (`https`, host
  `github.com`, path `/BanditF/foxglove/releases` or below; no query, fragment, escape or `..`);
  anything else opens the releases page, as before (§7.8). A field that can't be read is
  ignored, never a catalog error, so it can't cost a catalog its revocations. The manifest gets
  no key: the hub a module needs a newer one than reads only its head (`id`, `name`,
  `version`, `hub`, §4.1), never a key added later, so only the catalog can say which release. Vectors: `trust/hub-release.json`; schema
  type `release.HubRelease`. One optional catalog field, which an older reader ignores, no
  message and no manifest key: `hub` stays 1.2 (§8.7).
- **1.10, clarifications** (#983): the supervisor's last states, made exact. **Waiting** (§4.4, §7.8): a running
  module whose `requires` or `channel.open:` provider is down reads `waiting` and names the
  root of the chain in the new fact `module.<id>.waiting` (an id); nothing is restarted or
  stopped for it, and it reads `running` again once the root is back. **needs-hub** is found at
  hub start or at a launch; nothing but Go back starts it. **quarantined** (§5.5) stops the
  module: it doesn't run while its panels are quarantined, and only Start again or Go back
  starts it. **Hot swap** (§7.6): Force sends `module.drain {reason: "force"}` and swaps
  whatever it answers; an error answer to a drain counts as done; the old instance has 5 s to
  exit after `module.exit` before its job is ended (not a crash); both `swap` modes stop the
  old instance before the new one starts for now; a crash while an update waits for Review
  restarts into the new version with the old grants and shows Update waiting for you again.
  **needs-hub is listed** (§4.1, §7.8, #1096): a reader checks `hub` before unknown keys, and a
  module whose manifest asks for a newer hub is listed from its head (`id`, `name`, `version`,
  `hub`) for every source, lab included, never dropped; installing such a version stays refused.
  Vector `manifests/invalid/hub-newer-minor-new-key.toml`.
  No message, manifest key or error id is new; it adds one hub fact and stays `hub` 1.2. Vectors: the supervisor
  transcripts `state-waiting`, `root-cause-once`, `state-needs-hub`, `state-quarantined`,
  `state-update-busy`, `state-update-waiting`, `state-updating` and
  `update-waiting-permission` now run.
- **1.10** (#983): resource limits and activation events. A manifest's new `[limits]` table
  (`memory_mb`, `cpu_percent`) sets the module's Job Object caps; the supervisor clamps each to
  the hub's maximum (4,096 MiB and 50 % today), and a module without it gets the maximum, as
  every module did before (§4.2, §7.7). A manifest using it says `hub = "1.2"`; a bad value is
  the new error id `manifest.limits` (§15). The activation events `open`, `fact:`, `app:` and
  `device:` get their rules (§4.6): a fact event starts the module when a matching fact turns
  true by the `when` rule (set and not `false`, `null`, `0` or `""`), or is already true when
  the module is armed (hub start, Turn on, Start normally); `app:<name>.exe` is the app watch's
  `apps.running.<name>` turning true; `open` is a page of the module coming on screen (a tab or
  a pop-out, its panels registered or not). An event for a module that is connected, off or
  held by safe mode starts nothing. Vectors: `manifests/valid/limits*.toml`,
  `manifests/invalid/limits-*.toml`; `manifests/invalid/hub-newer-minor.toml` now says `1.3`, and
  the hub's `initialize` results say `1.2`. One manifest key: `hub` is 1.2 (§8.7).
  Also (#983, #1092): the opt-in AppContainer (§7.7), with stdio modules, `secrets` and direct
  channels contained; `channel.create`'s optional `consumer_pid` and `consumer_sid`, the
  grant's optional `pid`, and the contained provider's pipe name (§8.4). Vectors:
  `channels/channel-wire.json`'s new pipe rows.
- **1.9** (#1026): a version its publisher withdrew. When an accepted catalog revokes the
  installed version of a module (§12.4), the supervisor stops it and publishes the new state id
  `revoked` (§7.8): at hub start (the shallow verify refuses the launch, §12.5), when a catalog
  is accepted, and at any launch. It reads "Withdrawn" in the UI, with "Its publisher withdrew
  this version, so Hideout stopped it." (not "for safety": Hideout doesn't know why) and the
  version in the card's title. Nothing starts it until another version is installed or gone back
  to; a Turn on is refused with `trust.revoked`; it stays enabled, so a fixed version starts by
  itself. The publisher's `reason` is drawn on the card only, as plain text, cleaned and capped
  at 160 characters (the full text in Copy diagnostics). One notification per withdrawn
  version, ever. New fact `module.<id>.check` (`checking`, `none`, `failed` or `null`): the
  card's **Check for updates**. `module.<id>.previous` names Go back's version for this state
  too, and `module.<id>.revoked` also clears when the installed version is no longer withdrawn.
  Vectors: `transcripts/supervisor/state-revoked.json`, `facts/supervisor-facts.json`. A new
  state id and one fact, no message, no manifest key: `hub` stays 1.1 (§8.7); a reader that
  doesn't know `revoked` shows it as a module that doesn't run.
- **1.8** (#918): the spec items #918 still held. Canvas shapes and table rows get numbers: at
  most 1,000 shapes in one `canvas` and 10,000 rows in one `table` (§5.2, §5.5; the numbers the
  crate already enforced, so no shipped panel changes result). The page caps are published in the
  schema as `limits` (`schema/hideout-v1.json`), as §5.5 always said they were: `nodes`, `depth`,
  `text_bytes`, `canvas_shapes`, `table_rows`, `streams`, `frame_bytes`, `frames_per_s` and
  `message_nesting`. A stream over a cap (§5.5): over the stream count is refused (the panel is
  `ui.limits` at `ui.register`, or the patch at `ui.patch`, and no channel opens); a frame over
  4 MiB or over 60 frames a second is closed (the hub closes that channel, shows "This preview
  couldn't be shown." and doesn't reopen it until the module's next instance). The backoff run
  (§7.7): a crash with no other crash in the ten minutes before it starts a new run at the 1 s
  step; Start again, Start with defaults and a rollback by itself start one too (what the
  supervisor already did). Vectors: `panels/valid/at-cap-*.json` and
  `panels/invalid/over-cap-*.json`, each page cap at the cap and one over (§16), and
  `transcripts/supervisor/backoff-resets-after-quiet.json`. The vectors generator #914 used was
  never committed and no copy survives; vectors are edited by hand (§16). One schema key, no
  message, no manifest key: `hub` stays 1.1 (§8.7).
- **1.7** (#991): two router leftovers. `ui.asset.put` is answered by the hub's panel host: the
  router hands the call over and sends the panel host's answer back to the module, `{}` or a
  refusal as error -32602 with the §15 id in `data.id` (`ui.limits`) and the reason; an answer
  that doesn't come in 30 s is error 4 (§5.3, §8.8). The app watch, `hideout.appwatch`, is the
  hub's own and watches only the apps a manifest asks about (its `when` clauses, `enriches`,
  `app:<name>.exe` activation and `apps.watch:<name>.exe` permissions); it publishes the new
  optional fact `apps.running.<name>` (`true` while the app runs, `false` while it doesn't) and
  `apps.seen.<name>`, now "has run on this PC", kept in `apps-seen.txt` (§2.3, §4.6). A module
  holding `apps.watch:<name>.exe` may read both facts of that app; `apps.*` facts are the hub's,
  never a module's (§4.6, §8.8). A `when` may name `apps.running.<name>` with the same one-label
  rule. Vectors: `facts/app-facts.json`, `manifests/invalid/when-apps-running-with-exe.toml`,
  `transcripts/ui/asset-put-refused.json`. No message, no manifest key: `hub` stays 1.1 (§8.7).
- **1.6** (#998): the seven pop-out spec gaps of the pop-outs plan
  ([hideout-popouts-ux.md](hideout-popouts-ux.md)), for hub windows (§2.5). Closing a pop-out
  (×, Ctrl+W, Alt+F4) docks the page back quietly: it is never `closed` and never asks; only
  Close page sends `closed` and asks about unsaved work (§2.5, §5.9). A pop-out on screen stays
  `visible` while the hub's main window is in the tray; only the main window's tabs go `hidden`
  (§5.9). Pop-outs are unowned top-level windows (§2.5). They come back at once after a hub
  restart or when the user opens Hideout; a start in the tray at sign-in waits for the user's
  first open (§2.5). Placement is kept per page and per screen layout, at most 4 layouts per
  page, a screen known by its display target path (§2.5), in a new hub-owned `hideout.toml`
  table, `[windows]` (§2.3, §7.3; crate `config::Windows`, schema, vectors `config/windows.*`)
  with the id `config.windows` (§15), which drops one page's entry and never the file. Docking
  by dragging a pop-out onto the tab strip is optional (MAY; it may ship later). Module windows
  keep the title, AUMID and placement rules themselves, under their `data\`; Keep on top
  is the hub's, for pop-outs only (§2.5, §5.7). A ↗ Pop out button for the active tab is named as
  one way to pop out (hub UI, no wire). No message, no manifest key: `hub` stays 1.1 (§8.7).
- **1.5** (#976): the nine stream spec gaps of the live streams plan
  ([hideout-streams-ux.md](hideout-streams-ux.md)), for panel streams (§5.4). Panels (§5.2): a
  `canvas` declares its unit size (`width`, `height`) and an `image` its `aspect` (and optionally
  `width`), so the hub lays the box out before the first frame; an `image` takes
  `scaling: "smooth" | "pixel"` (default `smooth`, an unknown word draws `smooth`); a `text` takes
  `mono`. Streams (§5.4): `markdown` takes a `stream` too; an optional `stale_after_ms` on a
  canvas or image stream is the gap after which the hub says "No new frames" (without it, never);
  a streamed `image` needs a `label`. Written down, not new wire: a `ui.patch` of a streamed
  node's `text` replaces everything shown and the stream keeps appending after it (§5.3, §5.4);
  stream-appended text has its own cap, 1 MiB per node, oldest whole lines dropped first (§5.5);
  the hub keeps a text node's text while hidden, sends `ui.visibility visible` before it reopens
  the panel's streams, and a module restores text appended while hidden by patching before it
  answers the stream's `channel.create` (§5.4, §5.9); a text frame MUST end on a character
  boundary, and one that isn't whole UTF-8 is dropped (§8.4, as v1.1 readers already did); the
  hub reopens a stream its provider closed up to three times (1, 2, 4 s), then shows "Stopped
  updating"; removing `stream` closes the channel cleanly; visibility stays per panel (§5.4).
  Informative, hub-only: with reduced motion the hub draws streams at 2 frames a second and shows
  a Live dot. Tightenings, none of which a shipped module hits (no module streamed before H2.9): a
  tile's stream cap is 0 (`ui.limits`, §5.5), and a size, `scaling`, `mono` or `stale_after_ms` of
  the wrong type, or a streamed image without a `label`, is `ui.prop` (§15). `hub` stays 1.1: no
  manifest key, only optional panel props, which an older hub ignores (§8.7).
- **1.4** (#975): the spec gaps S1–S11 of the module tiles and pages plan
  ([hideout-plugin-modules-ux.md](hideout-plugin-modules-ux.md)). Panels (§5.2): a `tone` on
  `value` and `label` (`neutral`, `active`, `live`, `ok`, `attention`, `off`; unknown draws
  `neutral`); a `button` may say where it `opens` (`page`, `page#<node id>`, `settings`) or which
  declared `action` it is, never both; a published icon list (§5.1), shipped with the schema. Tiles
  get small fixed caps (§5.5: 12 nodes, depth 3, one button, 64 bytes of text) and `ui.visibility`
  (§5.9). The hub draws a Keys section on every page of a module with `[[actions]]` (§4.7). A
  `file` setting kind with an optional `filter` (§4.7) is the one manifest addition, so **`hub`
  becomes 1.1** (§8.7): a manifest using it says `hub = "1.1"`; every `hub = "1.0"` manifest is
  still served. The optional fact `apps.seen.<name>` (§4.6). Written down, not new wire: an
  outside app that is missing or a busy port is a module state, not a crash (§7.7); legacy plugins
  declare panels in a `module.toml` that keeps `transport = "stdio"`, and the stdio bridge carries
  `ui.*` both ways (§4.10, §8.2). New ids `ui.prop` and `ui.action` (§15). The one tightening:
  tile trees over the tile caps are now `ui.limits`; no module shipped a tile before this.
  Also (#982): the supervisor's facts `module.<id>.restart` and `module.<id>.recovery` (§7.8).
  Also (#986), hub-side only: how a restarted hub takes modules back (§7.9). A record in
  `run\instances.json` names a process by pid and start time; a survivor goes into a fresh Job
  Object (v1.28 clarification, #1516: only when its own can't be opened); one supervisor per hub
  folder.
  Also (#977), written down, not new messages: the direct channel's wire (§8.4). The nonce is
  the consumer's first frame, at most 256 bytes, compared byte for byte; a frame is at most
  64 MiB; the pipe takes one client ever and the provider waits 30 s for it; a channel pipe is
  `\\.\pipe\hideout-ch-<rest>`, and the hub refuses any other `{pipe}` with error 6, `data.id`
  `channel.pipe` (new id in §15). Vectors: `channels/channel-wire.json`,
  `transcripts/stream/channel-create-bad-pipe.json`.
  Also (#959, #985), additive: a catalog revoking a running module's version ends the leases it
  holds with `lease.closed {reason: "revoked"}` (§8.5), and the hub fact `module.<id>.revoked`
  carries the catalog's reason (§7.8). A legacy `plugin.toml`'s `api` is checked against the
  Foxglove plugin API version, not `hub` (§4.10). Vector:
  `transcripts/lifecycle/lease-closed-revoked.json`.
- **1.3, added** (#959): router gaps the first router build found (#958). Lease end (§8.5, §8.8): `lease.closed {lease, reason}` (H → M) tells a provider that a lease it handed out ended, and a provider event with `to: <lease>` goes only to that lease's holder. Who is an MCP client, who is the first-party `hideout` CLI, and who runs the `initialize` pid and exe-hash check are now written down (§8.2). `hub` stays 1.0: one optional notification and one optional event field, which a peer that does not know them ignores.
- **1.3** (#953): open page panels are tabs (§5.9). Two optional notifications: `ui.badge` (M → H) sets a tab's badge (`none`, `attention`, `dirty` or `count`), and `ui.visibility` (H → M) tells a module when its panel is `visible`, `hidden` or `closed`, so it can stop work the user can't see. A tab uses the panel's existing `title` and `icon`. Pop-outs dock back to their tab (§2.5). `hub` stays 1.0: both are optional notifications, and a peer that does not know one drops it (JSON-RPC), so nothing has to be negotiated.
- **1.2** (#918): two wire rules the transcript vectors found missing (§8.1). A request id that is still in flight on the same connection answers error -32600 `rpc.duplicate-request-id` with id null, and the first call is unaffected. A line over 256 KiB answers -32600 `rpc.frame-too-large` with id null, then the hub closes that channel; the supervisor counts it as a crash (§7.7). Also written down, not new behaviour: a result arriving after the caller's error 4 is dropped. New ids in §15. The trust vectors' `seen_after` is keyed by source id, as §7.3 has it, not by family.
- **1.1.1** (#941): a message nests at most 128 deep (arrays and objects, counted before parsing; was 4096, which overflowed the stack). Over it is `ui.limits`, the whole message refused. Every reader MUST check the depth before it recurses, or parse without recursion. The same cap holds for brackets in a TOML file (`module.toml`, legacy manifests, `hideout.toml`): over it is `manifest.syntax`. Not a wire change for any message that was within the panel caps.
- **1.1** (#918): closes nine gaps the test vectors found: panel caps (§5.5), `width_or_count` of
  text frames (§8.4), `[[ui.windows]]` and MCP `method` checks (§4.7, §9), the never-list ids
  for `facts.write` (§6.6), supervisor backoff steps (§7.7), developer mode (§12.6), the legacy
  root's scope (§12.2), user-anchored catalogs without `family` (§12.4), `hideout.toml` checks
  (§13.4, §13.6); new ids in §15.
- **1.0** (#905): first version.

**What Hideout is.** One resident hub, `hideout.exe`, and many modules, each its own process. The
hub draws the window and the tray, keeps the registry, routes control messages and restarts
modules. Every feature (the keyboard link, lights, scenes, screens, art, overlay, keymap editor,
integrations, Vulpes) is a module. Design §0, §3.

**Sources this spec grows out of.** Foxglove's plugin system ([local-api.md](local-api.md),
`crates/plugin-api`, `crates/plugin-trust`) and Thicket's (formerly Arete) component installer
(`src/thicket_ai/components.py`, `footprint.py`, `selfupdate.py`). Where they agree with this spec,
their code is the reference.

**Words.**
- MUST, MUST NOT, SHOULD, SHOULD NOT and MAY are used as in RFC 2119.
- **Hub:** the `hideout.exe` process.
- **Module:** an installable unit with a `module.toml` (§4). A running one is an **instance**.
- **Panel:** UI a module declares and the hub draws (§5).
- **Reader:** any program that parses manifests, catalogs or the inventory: the hub, the
  `hideout` CLI, the `hideout-core` crate, Vulpes's pydantic models.
- **Outside tool:** a client of the hub's pipe that the hub did not start: scripts, Stream Deck,
  `foxglove-cli`, the `hideout` CLI, an MCP adapter.
- **Module source:** a configured place modules come from (§13).
- **Shared output:** anything that leaves the PC or is copied for someone else: Copy diagnostics,
  crash reports, health signals, telemetry (§13.5).

## 1. Decisions this spec follows

User decisions of 11/09 (design §9).

| Pick | Decision | Where |
|---|---|---|
| A | A new thin `hideout.exe`, built from Foxglove's shell code | §2 |
| B | Live panels in the hub with streams; only wizards and editors open their own window | §5.4, §5.7 |
| C | Vulpes gets a native UI in the hub that can pop out; the browser UI is for the phone and the tailnet only | §5.8 |
| D | LampArrays: re-register the package with the Hideout Applications on a go | §4.8 (`[identity]`) |
| E | One sparse package, one Application per exe that needs identity | §4.8 |
| F | Foxglove ships as 0.3.0 (app-main's version is right; main's `app/Cargo.toml` is bumped from 0.2.0 to match); the Hideout cut-over follows | §1 (no rule depends on the number) |
| G | Opt-in preview on the user's PC from phase 3, with the one-owner rule | §8.6 |
| H | "Modules" and "panels" in the UI; the keyboard's left screen is the "Info screen" | §14 |

Kept from the first scope:
- **One Hideout root key** delegates a catalog key per family (§12).
- **Arete becomes Vulpes** in phase 6. `arete` stays an alias; `C:\AI` is unchanged (§4.3).
  Later the app took the name Thicket (BanditF/Arete#736); the family stays `vulpes` (§4.3).
- **Lagopus, Zerda and Velox** are module profiles (editions) of one Vulpes build (§4.9).

User requirement of 11/09: **public and private modules** (§13).

Superseded by hub-first (do not reintroduce):
- "Library + CLI, no daemon." The hub is the resident process and the supervisor.
- "Foxglove features are built-in modules." Every feature is its own process.
- "Foxglove's tray gets a Vulpes section." The hub owns the one tray.
- Per-core pipes, run files and cross-core grants. There is one router pipe (§8).

## 2. The hub

### 2.1 Six jobs

The hub MUST do these six things and nothing else (design §3):

1. **Tray icon:** the glyph and its states; a menu of the hub's items plus the modules' declared
   actions; the tray panel, which hosts `tile` panels.
2. **Window frame:** the sidebar, the status strip, the Apps page; placement and DPI; theme
   tokens; the command palette (§2.6).
3. **Module registry:** what is installed, enabled and running, at which version and instance;
   the shallow trust check before every launch (§7.4); permission grants.
4. **Panel host:** draws declared panels (§5) and sends the user's input back to the owner.
5. **IPC router:** the pipe (§8.2), the routing table, the last-value facts cache, a permission
   check on every call, channel grants (§8.4).
6. **Light supervisor:** starts, contains and restarts modules (§7.7).

### 2.2 Not in the hub

The hub MUST NOT contain:
- device code, keyboard protocols, lighting, scenes or AI;
- module installers or updaters (they live in `hideout-core`, used by the `hideout.modules`
  module and the CLI);
- settings values (each module keeps its own; the hub draws the form);
- health checks, heartbeats or timers on modules;
- vendor knowledge;
- **a hard-coded list of module ids** (§13.3). What the hub shows comes from manifests, the
  registry and facts.

### 2.3 The hub's files

```
%LOCALAPPDATA%\Hideout\
  hideout.toml            the hub's own preferences (§7.3); written only by the hub;
                          (v1.6) its [windows] table keeps pop-out placement (§2.5)
  games.toml              (v1.42) the user's additions to the games list (§8.8); written only by the user; read at start
  inventory.json          machine state: install records and grants (§7.3); written only by hideout-core
  modules\<id>\<version>\ an installed version; manifest at the top
  modules\<id>\<version>\data\
                          the module's own state, per version (each installed version gets its
                          own folder); writable; not hashed (#1760)
  app-data\<id>\          (v1.48) the module's data root, per module id and not per version;
                          the hub makes it for the current user only, hands it in
                          HIDEOUT_DATA_ROOT (§7.5) and never writes in it; survives updates;
                          Remove keeps it unless the user picks Delete my data too (#1972)
  modules\<id>\.staging\  an install or update being staged
  cache\panels\<id>\      (not yet written by the hub) last panel trees and facts (§2.4)
  catalogs\<source>\      last accepted root, catalogs and signatures, per source (§12, §13)
  run\instances.json      live instance tokens, for taking modules back after a hub restart (§7.9)
  run\hub-run.json        the running hub's mark and its last 3 unclean closes (§7.10)
  apps-seen.txt           (v1.7) the apps the app watch has seen run, one label a line (§4.6);
                          Settings' Forget seen apps clears it and the running watch's list
  logs\                   hub and module logs (stderr captured per module)
%APPDATA%\Hideout\modules\<id>\settings\   the module's settings folder, assigned by the hub
```

- (v1.6) Window placement: a pop-out's (popped out or not, Keep on top, its places per screen
  layout) is `hideout.toml`'s `[windows]` table (§2.5, §7.3); the main window's is the hub's own
  part of the same file. A module window's placement is the module's, under its `data\`
  (§2.5).
- **`catalogs\<source>\` (clarification, #1049).** One file per source,
  `catalogs\<source>\accepted.json`: the last catalog accepted from that source, byte for byte,
  with its signature, its family, epoch, sequence and expiry, and when this hub accepted it (UTC).
  For a root-anchored source it also holds the `root.json` (and signature) that catalog was
  verified against, never another one: when a newer root is accepted, every saved root-anchored
  catalog is verified again under it and saved with it, or no longer used. The file is replaced
  in one atomic rename, written before `seen` is raised (§12.4), and verified again in full at
  every hub start. Its sequence and accepted time go to Copy diagnostics only once verified.
- **Install folder (note, no rule change).** The files above are the hub's data, not its program
  files. The hub's own exe installs per user in `%LOCALAPPDATA%\Programs\Hideout`, a folder of
  its own beside Foxglove's `%LOCALAPPDATA%\Programs\Foxglove` (two products, two UpgradeCodes).
  It runs there today from a locally built installer; what stays planned is the signed, published
  release (see
  [packaging.md](packaging.md#two-products-hideout-and-foxglove-planned-not-yet-shipped)).
  Nothing in `%LOCALAPPDATA%\Hideout` or `%APPDATA%\Hideout` moves with an install or an
  uninstall, and Foxglove's data stays in `%APPDATA%\Foxglove`.
- `HIDEOUT_HOME`, when set, replaces `%LOCALAPPDATA%\Hideout` and `%APPDATA%\Hideout` (tests).
  The installed hub (built without the `lab-switches` feature) ignores it and `HIDEOUT_CONFIG_DIR`.
- Every file and pipe here MUST have a current-user-only ACL.
- (v1.10, #983) One exception, only while modules run in AppContainers (§7.7): the router pipe
  also lets each such container's SID in (client rights, no create-instance) and carries a Low
  mandatory label, which Windows has one of per object, not per SID. A Low-integrity process of
  the user's then passes Windows' check too; the router refuses it (below Medium it admits only
  the hub's own containers, and never a client whose process or token it can't read), a module
  talks only to the pipe server whose pid is `HIDEOUT_HUB_PID`, and it opens the pipe at
  identification level (`SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION`), so a server can't act
  as it. What stays open is in §7.7. (#1092) A channel pipe (§8.4) has the same exception for
  one consumer only: its own container's SID, with client rights and the Low label, only when
  the consumer runs in an AppContainer.
- A module's files outside `data\`, `settings\` and (v1.48) its `app-data\<id>\` are written only by `hideout-core`.

### 2.4 Draw first (UX2)

- The hub MUST draw every page and tile before any module answers.
- **(Not yet implemented; spec only.)** The hub writes nothing under `cache\panels\` today: a
  cold panel draws from what the hub holds in memory, and from the cold page below, and a hub
  restart starts with none. The rules of this section are what a hub that writes the cache MUST
  do, and a private app's trees MUST NOT be written to disk by any other means.
- It persists each module's last panel trees and last facts under `cache\panels\<id>\`, keyed by
  module id and version. A version change discards the cache. (v1.31) What is typed in a `secret`
  field is never part of it (§5.2).
- A cold panel draws from the cache at once, with "Starting…" in its header and its controls
  disabled until `module.ready`. Then the live tree replaces it in place.
- (v1.33) The list under a page and the trees of its open child pages (§5.10) belong to the
  cache. A cached list is drawn without marks until the app sends a list again; a row's note
  (its `said` when it has no mark) stays, and the words of a mark go with it.
- **The cold page (v1.30):** an app whose manifest declares a `page` panel but which has not
  registered one (it is not running, or has not drawn yet) has that page drawn by the hub from
  the manifest: its title and icon, one line that says why nothing is drawn yet, and one button
  for each `[[launch]]` entry (§4.11) so that the user can start it. The hub draws it from the
  module's state facts only, sends the app nothing, and keeps nothing of it across a restart.
  When the app registers its own page under the same id, that page replaces it in place, with
  the same scroll and open sections, and keyboard focus on a Start button moves to the app's
  button for the same entry when it has one. A registration of another panel (a tile) does not
  replace it. A press on a Start button of the cold page tells the app nothing, not even the
  outcome (`ui.event`); the page shows it. The cold page never counts as something that needs
  attention. A button is drawn but does nothing while the app is off, withdrawn, waiting for the
  user's OK or for a newer hub, and while a card of the hub's own holds the way to start it: the
  app stopped after crashes, is restarting, could not be started, or is updating. It does
  nothing either while safe mode holds the app (`module.<id>.held`, #1517); the hub then refuses
  a `launch` press with "Safe mode is on. Press Start normally in the Apps page." and starts
  nothing, whatever page the press came from. (v1.37) The button of a `hosted` entry starts it as
  a hosted one (§4.11).
- **The cold page on the ribbon (clarification, #1743):** the hub's copy of an adopted app's file
  is taken when the app is added or updated, and an update is offered only for another version
  or program. So at its start, and when an app joins, the hub also reads the installed file it
  would find for the app (the same finder as its Found card) and, when that file names the same
  id, version and program, makes a cold page for each `page` panel without `when` that the file
  declares and the copy does not: its `id`, and its `title` and `icon` cleaned and cut like other
  text another program wrote (a page whose title is empty once cleaned is not taken). (Slice 8b)
  When that file names the same id and program, whatever its version, a `page` panel of the copy
  that the file no longer declares (with or without `when`) gets no ribbon item. It writes
  nothing, changes no page both have, and takes nothing else from that file; how the app
  starts, its grants and its record stay the copy's. A cold page is not on the ribbon while the
  app is `off` (the user's choice; its row in the Apps page is the way back); in every other
  state it keeps its greyed item and its line, "needs your OK" included. Showing it is the
  `open` activation (§4.6), so a press starts an app that declares `open`, through the same
  checks as any start (§7.6); the page then says it is starting, and a failed start shows the
  "Couldn't start" card with its reason and **Try again**.
- **Optimistic input:** toggles, choices and sliders change at once in the hub and send
  `ui.event`. If the module refuses, the hub restores the old value and shows the reason inline.
  A node with `confirm: true` opts out (for example Flash).
- Slider drags send at most ~20 events a second, and always the final value.
- The hub keeps its egui context warm while hidden.
- **Budgets** (lab cases in phase 2): tray panel open < 100 ms; page switch < 1 frame from cache;
  input to visible change < 16 ms locally, < 100 ms confirmed.

### 2.5 Windows: pop-outs and module windows (UX19)

UX, states and wording (v1.6): [hideout-popouts-ux.md](hideout-popouts-ux.md).

Two kinds of window, one rule set:
- **Pop-out:** any page drawn by the hub in a second viewport of the hub process (§5.7).
- **Module window:** a top-level window a module draws itself (editors and wizards, §5.7).

Both MUST:
- use the title form `Hideout · <page or window name>`;
- share Hideout's AUMID, so they group under one taskbar button;
- remember their placement per screen layout (v1.6; was: per monitor), by the rules below;
- ask on close only if work would be lost. (v1.6) For a pop-out that is never: closing it docks
  the page back with its view state, so nothing is lost. Only Close page and Quit Hideout ask
  (§5.9).

Pop-outs also:
- (v1.6) are **unowned top-level windows** of the hub process. No pop-out is owned by the main
  window, so none minimises, hides or closes with it: with the main window in the tray, pop-outs
  stay open and live (`visible`, §5.9). Quit Hideout closes every window, after one ask that
  lists the pages with unsaved work.
- open from a tab's menu (Pop out), Ctrl+Shift+O, (v1.6) a ↗ **Pop out** button at the tab
  strip's right end for the active tab, the command palette, or dragging a tab out of the window.
  Popping out leaves a placeholder tab; a page is in one place at a time.
- go back to their tab when closed (v1.3; was: the sidebar). (v1.6) Spelt out:
  - **×** (and Ctrl+W, Alt+F4): the page docks back **quietly**, at its placeholder's place, as
    a tab that isn't activated. The main window is left as it is (in the tray stays in the tray,
    behind stays behind). Not `closed`, no ask.
  - **Dock back** (title row, More, window menu, Ctrl+Shift+O): the page lands at its
    placeholder's place as the active tab, and the main window is shown and brought forward.
  - **Close page** (More): the page closes as its tab would: `closed` (§5.9), after the ask if
    its badge is `dirty`.
- (v1.6, optional) MAY dock back when the user drags the window by its title row onto the main
  window's tab strip, landing where the drop shows. This needs the hub to see one of its windows
  move over another, which a viewport toolkit may not report; a hub without it leaves the drag
  out (it may ship later), and Dock back and × are the required ways. A drop on another pop-out
  does nothing (no tab groups).
- reopen at their places (v1.6, when):
  - after a hub restart (a crash, a GPU reset, §7.9): every page saved as popped out comes back
    in its window at once, drawn from the cache with "Starting…" (§2.4);
  - when the user opens Hideout (Start menu, tray): every saved pop-out comes back with it;
  - when the hub starts in the tray at sign-in: pop-outs do **not** open. They wait as
    placeholder tabs (`hidden`, §5.9) and come back the first time the user opens Hideout.
- offer "Keep on top", off by default, remembered per page (v1.6). It never puts the window above
  an exclusive full-screen app and never takes focus by itself.

Module windows (v1.6) follow the title, AUMID and placement rules, but the module keeps them: it
owns its window, saves its places by the rules below under its own `data\`, and restores
them itself. The hub never moves another process's window and adds no Keep on top to it; a module
MAY offer its own. The overlay (§5.7) is topmost by nature and keeps no placement beyond its own.

**Placement (v1.6).**
- **Screen.** A screen is known by its Windows display target path
  (`DISPLAYCONFIG_TARGET_DEVICE_NAME.monitorDevicePath`), compared without case. It carries the
  monitor's EDID maker and product code and its connector, so it stays the same when the screen
  is unplugged and plugged back into the same port. When no connected screen has a saved path, a
  connected screen whose EDID id (the path's second `#` part) matches, and is the only one that
  does, counts as the same screen (the same monitor on another port).
- **Screen layout.** The set of connected screens, each with its position and size in the
  virtual desktop and its scaling. Its id is the first 16 lowercase hex digits of the SHA-256 of
  one line per screen, `<path> <x> <y> <width> <height> <dpi>` (path lowercased; physical
  pixels; effective DPI), sorted, joined by `\n`. Only the hub computes and compares it.
- **Kept:** per page, popped out or not, Keep on top, and up to **4 places**, one per screen
  layout. A place is the layout, the screen, the position from that screen's top-left and the
  size, both in device-independent units (per-monitor DPI v2), the state (`normal`, `maximized`,
  or `snapped` with the snapped rectangle) and when it was saved. A fifth layout drops the place
  saved longest ago.
- **Saved** when the window stops moving or resizing and when it closes; never during a drag,
  never on a timer.
- **Restoring:** the place for the current layout; else the newest place on a screen that is
  connected now (from another layout); else the main window's screen, offset 32 px, the same size
  in device-independent units, clamped fully on screen. The title row is always on a screen. A
  pop-out is at least 360 × 240.
- **Screen unplugged while open:** Windows moves the window; the hub saves a place for the new
  layout and keeps the old one for when the screen is back.
- **File:** `hideout.toml`'s `[windows]` table, one entry per page, keyed `<module id>/<panel
  id>` (schema `config.Windows`, vectors `config/windows.*`):

```toml
[windows."example.chat/chat"]
popped_out = true
keep_on_top = false

[[windows."example.chat/chat".places]]
layout = "0123456789abcdef"
screen = '\\?\DISPLAY#TST0001#5&1a2b3c&0&UID1#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}'
x = 32.0          # from the screen's top-left, device-independent units
y = -8.0
width = 640.0     # above 0
height = 480.0
state = "normal"  # normal | maximized | snapped
saved = "2026-11-09T12:00:00Z"
```

  A reader checks each entry: a key that isn't `<module id>/<panel id>` (§4.3, §5.1), more than
  4 places or two for one layout, a `layout` that isn't 16 lowercase hex digits, an empty
  `screen`, a position that isn't a finite number, a size not above 0, an unknown `state` or key,
  or a `saved` not in the form `YYYY-MM-DDTHH:MM:SSZ` is `config.windows` (§15). The hub then
  drops that page's entry (it opens with the fallback place) and logs; it never refuses
  `hideout.toml` or stops for it, and the sources reader (§13.4) passes over `[windows]`.

### 2.6 Command palette

- Ctrl+K in the hub window opens a palette of every enabled module's declared `[[actions]]` and
  `[[ui.panels]]` pages whose `when` is true (§4.6).
- It is built from manifests and the registry only. It MUST NOT start a module to list it.

## 3. Module kinds

Every module has exactly one kind. All code runs out of process; there are **no in-process
plug-ins** (no dylibs, no scripts in the hub).

| Kind | What it is | Has `run` | Started by |
|---|---|---|---|
| `service` | A process in any language. It connects to the router and is supervised by the hub. | yes | the hub, on activation (§4.6) |
| `runtime` | A pinned third-party program a service launches. No API of its own. | no | the service that owns it |
| `content` | Data only: board profiles, catalogs, art, agent packs, editions. | no | never runs |
| `firmware` | Digitalis images, under `crates/flash`'s rules. Installed and verified, never enabled or started. | no | never runs on the PC |
| `adopted` | An install the hub registers but did not make (Thicket today). Checked by path and version only. | yes (absolute `run[0]`) | the hub, on activation |

- There is no `core` and no `builtin` kind.
- Only `service` and `adopted` modules are processes the hub starts and stops.
- **Registering an adopted module (#1117).** `hideout.exe --adopt <folder>` reads
  `<folder>\module.toml` (`kind = "adopted"`, an absolute `run[0]` that exists, `hub`), copies
  the manifest into the hub's record, prints one line and exits; it opens no window and starts
  nothing. Any adopted module registers this way; which program and id is the file's data. A
  running hub picks up the new inventory and shows the module's tile and page. Registering again
  updates the version and keeps the grants. For Thicket: its installer renders
  `hideout\module.toml` in the install folder (`%LOCALAPPDATA%\Programs\Thicket`); by hand, copy
  `src/thicket_ai/hideout/module.toml` to a folder, set `run[0]` to this PC's `thicket.exe`, keep `hub` as the second argument.
- **Self-registration and discovery (#1292).** An app's installer may write
  `HKCU\Software\Hideout\Modules\<id>`; the hub also reads a bundled `products.json`. Found apps
  show on a Found card, and **Add an app...** takes a folder. Adding opens the same first-run OK;
  nothing is allowed or started before it.
- **Service app files in Add an app.** **Add an app...** and a self-registered folder also accept
  an app file with `kind = "service"`. Hideout resolves the relative `run[0]` next to the file
  (no `..`, root or drive; the resolved program must stay inside that folder, on a local fixed
  drive) and registers the app as `adopted` with that absolute path: the staged file is the
  original text with only `kind` and `run[0]` changed. A folder inside the hub's own folder,
  or a program inside it, is refused. Nothing is granted at add; the first-run OK asks for the permissions.
  (v1.37) Such a file may declare `[[launch]]` (§4.11) under `hub = "1.14"` or later
  (`manifest.hub` below it) when every entry's `run[0]` is the same
  text as the file's own `run[0]` (the same characters: another spelling or letter case is
  `manifest.launch`). The staged file then also has each entry's `run[0]` changed to the resolved
  program, and nothing else of an entry changed. This holds for every way the user adds an app
  from a folder: **Add an app...**, a folder an app registered for itself and an app beside
  `hideout.exe` (below), each read again when the user presses Add. A `service` app that arrives
  any other way (a catalog, a sideload folder, a lab folder) may not declare one.
- **Apps next to Hideout.** The Found card also lists apps shipped beside `hideout.exe`: each
  `<folder of hideout.exe>\apps\<x>\module.toml`, one level, read-only, at most 32 folders (by
  name). Each file goes through the same checks as a browsed one (`adopted` or `service`), and its
  folder and program must still resolve below that `apps` folder (a link that leads out is skipped).
  An id Hideout already has, or another source found, is not listed again; an app whose program is
  missing is not offered. Adding registers it as `adopted`; nothing is allowed or started before the
  first-run OK. When the file's version or program differs from the record of an app added this way,
  the card offers **Update in Hideout**; re-registering voids the grant and the Allow is asked again.
- **Dev folders (#1297).** With dev folders on (the user's **Use dev folders** switch, or in a
  build with lab switches `HIDEOUT_DEV_MODE=1`; a separate thing from unsigned sideload, §12.6),
  an adopted app inside a folder the user marked keeps its grants across a rebuild; sensitive
  growth and leaving the folder still ask again.
  (v1.36) The switch is off by default and only the user turns it on, adds a folder and allows
  an app: nothing else, an installer or a migration included, does any of the three.
  (v1.37, slice 8b) Dev folders are **on by default**: `[dev] on` absent reads as on, and the
  switch shows only while `on = false` turned them off. Adding a folder and the Allow per app
  stay the user's own steps. Turning it
  off counts at once: nothing is watched, carried over or restarted after a rebuild, and the next
  build of an app allowed from a dev folder asks again. Copies already running are not stopped.
  Known limit of the trust model (#1362): a folder counts as cloud-synced only when its sync
  tool registers a Windows sync root (or the files carry a cloud placeholder attribute). A tool
  that registers none, such as a Syncthing-style mirror, is not detected, and no rule that names
  no vendor could detect it; the user's choice of folder is the control there. Plug-in, network
  and virtual drives are refused by drive kind whatever the tool.
- **Remove from Hideout (#1293).** Stops the app, forgets its grants and deletes the secrets
  stored for it in Hideout (every name saved under its id in this hub folder, the ones set aside
  included, §7.4, Retired names); an adopted app keeps its own install and settings. A later app with the same id starts with none, also when
  that deletion failed or the app was removed while the hub wasn't running (§7.4, Secret names).
  It removes the app listed when it was asked (#1553): one added again under the id meanwhile
  stays listed with its own secrets, and the Apps page says so. The check that the app is gone
  and the deletion happen with `inventory.lock` held; while it can't be held, nothing is deleted.
- **Finish removing (#1496).** Offered when a Remove from Hideout failed after the app's record
  went. It deletes the secrets stored for the app, set-aside ones included, forgets the app's `hideout.toml` table and,
  for an app Hideout installed, deletes its folder under `modules` as Remove does (its data and
  settings stay). For an `adopted` app it deletes no files, so Hideout's copy of its manifest may
  stay. It is refused while the app runs or is listed, or while the list of apps can't be read
  or is being saved.
  It reports success only when every one of those secrets was deleted too.
- **Sign-in fact (#1307).** `module.<id>.starts_at_sign_in` (read-only) says whether the hub starts
  at sign-in.
- A `runtime`'s processes belong to the service that launched them, inside that service's Job
  Object (§7.7).

## 4. The manifest: `module.toml`

### 4.1 File and syntax

- A module's manifest is `module.toml` at the top of its version folder.
- It MUST be TOML 1.0, UTF-8, readable by Rust's `toml` crate and Python's `tomllib`.
- It is a **superset of plugin.toml**: every plugin.toml key keeps its meaning.
- **Unknown keys are refused** at every level (`manifest.unknown-key`), as `Manifest::parse` does
  today. New keys come only with a new `hub` minor (§8.7); a module that uses them sets `hub` to
  that minor, so an older reader refuses it with `manifest.hub`.
- (v1.10 clarification, #1096) A reader checks `hub` **first**: a file whose `hub` is a
  `MAJOR.MINOR` it doesn't serve fails with `manifest.hub` before any other check, even when it
  has keys the reader doesn't know. For a newer `hub` (a higher minor, or a higher major) the
  reader may still take the file's **head**: `id` (§4.3), `name`, `version` (SemVer) and `hub`,
  each checked alone, nothing else read. The head is only for listing the module as
  `needs-hub` (§7.8), and its name is cut to 64 characters. Every reader (full, legacy and
  head) draws a module's `name` with C0/C1 controls, bidi marks and controls (U+061C,
  U+200E/F, U+202A–202E, U+2066–2069), zero-width and invisible characters (U+00AD, U+180E,
  U+200B–200D, U+2060–2064, U+FEFF), interlinear annotation marks (U+FFF9–FFFB) and tag
  characters (U+E0000–E007F) dropped, whitespace runs as one space, and the id when nothing is
  left.
- Strings compare exactly (case-sensitive) unless a rule says otherwise.

### 4.2 Keys

| Key | Type | Required | Meaning |
|---|---|---|---|
| `id` | string | yes | Identity and folder name (§4.3). |
| `name` | string | yes | Shown in the UI. 1–64 characters, a plain function name (§14). |
| `version` | string | yes | SemVer `MAJOR.MINOR.PATCH`, optional `-prerelease`, no `+build`. |
| `kind` | string | yes | §3. |
| `family` | string | yes | `hideout`, `foxglove`, `vulpes`, `digitalis` or `third-party` (§4.3). |
| `hub` | string | yes | Contract version it was written for, `MAJOR.MINOR` (VS Code's `engines`). v1 readers accept `1.0`; (v1.4) readers of hub 1.1 accept `1.0` and `1.1`. |
| `visibility` | string | no | `public` (default) or `private` (§13). |
| `description` | string | no | Plain words for the Apps page. |
| `api` | table, or string | no | Method-family API versions it calls, `{ foxglove = "1.13", vulpes = "1.0" }`. A plain string means `{ foxglove = "<string>" }`. |
| `requires` | array of strings | no | Modules needed at enable (§4.4). |
| `enriches` | array of strings | no | Third-party programs it works with, as `<name>.exe`. Missing ones give one hint; never block. |
| `run` | array of strings | `service`, `adopted` | Program and arguments. For `service`, relative and inside the version folder. For `adopted`, `run[0]` is absolute. Absent for other kinds (`manifest.run`). |
| `transport` | string | no | `pipe` (default) or `stdio` (legacy plugins, bridged by the hub). |
| `swap` | string | no | `overlap` (default) or `handover` (§7.6). |
| `provides` | array of strings | no | What it offers (§4.5). |
| `permissions` | array of strings | no | What it may touch (§6). |
| `[activation]` | table | no | When it starts (§4.6). |
| `[limits]` | table | no | (v1.10, hub 1.2) Its Job Object caps (§7.7): `memory_mb` (integer, 16 to 1,048,576: all its processes together, in MiB) and `cpu_percent` (integer, 1 to 100: a hard cap, in percent of the whole machine). Each absent value is the hub's default. (v1.38 clarification) `memory_mb` may ask above the default, up to the hub's most (8,192 MiB). |
| `[lifecycle]` | table | no | `data = keep | remove | ask` (default `ask`): what remove does with `data\`. (#1972: the supervisor reads it and takes the user's answer; `keep` never deletes, `remove` and `ask` do what the user picks, no answer or an unreadable manifest keeps. The Apps page asks: **Keep my data** (selected) or **Delete my data too**, no choice for `keep` (a line says its data stays) or when the rule can't be read (a line says so; the data stays), and `remove` asks like `ask`; without a person to ask, every Remove keeps `data\` and the v1.48 `app-data\<id>\` root.) |
| `[identity]` | table | no | Package identity (§4.8). |
| `[[ui.panels]]`, `[[ui.windows]]` | arrays of tables | no | UI contributions (§4.7). |
| `[[settings]]`, `[[actions]]`, `[[secrets]]` | arrays of tables | no | As plugin.toml, plus `when` (§4.7); (v1.4, hub 1.1) settings also take `kind = "file"` and `filter`. |
| `[[mcp.tools]]` | array of tables | no | Tools for the MCP bridge (§9). |
| `[[launch]]` | array of tables | no | (v1.29, hub 1.6) Programs an adopted app lets the user start from its page (§4.11); (v1.37, hub 1.14) with `hosted` and `address`. |
| `[[pin]]` | array of tables | `runtime` only | Upstream archives (§4.8). |
| `[edition]` | table | edition content only | §4.9. |

Checks every reader MUST make (error ids in §15):
- `id`, `family` and `kind` agree (§4.3): `manifest.id`, `manifest.family`, `manifest.kind`.
- `version` is SemVer as above: `manifest.version`.
- `hub` is `MAJOR.MINOR` and served (§8.7): `manifest.hub`.
- Every `api` value is `MAJOR.MINOR`: `manifest.api`. Whether a provider serves it is checked at
  enable (`lifecycle.api`).
- `run[0]` of a `service` stays inside its folder: only normal names or `.`; no `..`, root, drive
  or prefix (`manifest.run`). Today's rule.
- `visibility` is `public` or `private`: `manifest.visibility`.
- `[[secrets]]` needs `secrets` in `permissions`, and no `name` starts with `@` (the hub's own
  mark in a saved secret's name, §7.4): `manifest.secrets`.
- Ids of `[[actions]]`, `[[ui.panels]]`, `[[ui.windows]]`, `[[mcp.tools]]` and names of
  `[[settings]]` are unique in their list and use `a-z`, `0-9`, `-`: `manifest.actions`,
  `manifest.ui`, `manifest.settings`, `manifest.mcp`.
- Every `when` and `activation.on` entry parses (§4.6): `manifest.activation`.
- (v1.10) `[limits]` has only `memory_mb` and `cpu_percent` (`manifest.unknown-key`), each an
  integer in its range (`manifest.limits`), and needs `hub = "1.2"` or later (`manifest.hub`). A
  value over the hub's maximum is valid: the supervisor clamps `cpu_percent`, and (v1.38
  clarification) refuses a `memory_mb` over its most and keeps the default (§7.7).
- (v1.4) A `kind = "file"` setting needs `hub = "1.1"` or later (`manifest.hub`); `filter` is for
  `file` settings only and follows §4.7 (`manifest.settings`).
- (v1.29) `[[launch]]` needs `hub = "1.6"` or later (`manifest.hub`) and follows §4.11
  (`manifest.launch`). (v1.37) An entry with `hosted` or `address` needs `hub = "1.14"` or later
  (`manifest.hub`), and so does any `[[launch]]` in a `service` app file being added (§3).

Example, a public first-party service module (from the design's inventory, §2):

```toml
id = "foxglove.art"
name = "Art"
version = "0.4.0"
kind = "service"
family = "foxglove"
hub = "1.0"
api = { foxglove = "1.13" }
requires = ["foxglove.link>=0.4"]
run = ["foxglove-art.exe"]
swap = "overlap"
provides = ["method:art.*", "facts:art.*", "channel:previews"]
permissions = ["facts.read:keyboard.*", "channel.open:foxglove.link/art", "hub.notify"]

[activation]
on = ["fact:keyboard.connected", "open", "call"]

[[ui.panels]]
id = "art"
slot = "page"
title = "Art"
icon = "image"
when = "keyboard.connected"

[[actions]]
id = "next-art"
name = "Next art"
```

### 4.3 Ids and families

- An `id` is labels joined by `.`. Each label MUST match `[a-z0-9][a-z0-9_-]*`; the whole id is
  at most 128 characters.
- **One-label ids** (such as `vulpes`, `digitalis`, `obs`) are allowed for first-party modules
  only: family `hideout`, `foxglove`, `vulpes` or `digitalis`, listed as an exact id in that
  family's root scope (§12.3). Every other id has two or more labels (`manifest.id`).
- **Reserved first labels:** `hideout`, `foxglove`, `vulpes`, `digitalis`, `thicket` (family
  `vulpes`), and `arete` (alias of `vulpes`). A module whose id starts with one MUST have the
  matching `family`.
- **`hub` as a first label is refused for every family** (`manifest.id`): `hub.*` ids are the
  hub's own pages (`hub.modules`, `hub.settings`), and `family` is declared in the manifest, so
  no family can be trusted to claim one.
- A `third-party` module MUST NOT use a reserved first label, and its id MUST be reverse-DNS
  (two or more labels).
- The legacy prefix `org.foxglove.` (today's plugins) is family `foxglove`.
- Readers MUST accept `arete` as an alias of `vulpes` in ids, `family` and `api` keys, and MUST
  write `vulpes`. `C:\AI` stays Vulpes's home.
- Thicket's adopted module id is `thicket`; its family, `api` key and method names stay `vulpes`.
  The earlier id `vulpes` is still accepted, and readers MUST NOT rewrite `thicket`. Adding
  `thicket` moves an adopted `vulpes` record (permissions, on state, settings) to it. Nothing moves
  while `vulpes` runs; saved secrets are not carried; and if the program path changed (`arete.exe`
  to `thicket.exe`) the Allow is void and is asked again.
- A `private` module's id MUST NOT start with a reserved first label (§13.2).

### 4.4 `requires`

- Each entry is `<id>` or `<id>>=<version>`. `<version>` may be shortened to `MAJOR` or
  `MAJOR.MINOR`. No other operators (`manifest.requires`).
- Checked at enable (`lifecycle.requires`). Cycles are refused.
- At runtime a required module that is gone is only "provider gone": calls get error 2 and the
  dependent shows "Waiting for <module>" (§7.8). The hub never restarts a module because another
  needs it.
- Disabling a module that an enabled module requires MUST be refused with
  `lifecycle.required-by`, naming the dependents, unless they are disabled too.
- The dependency graph for root-cause states (§7.8) is `requires` plus `channel.open:`
  permissions.
- **Who waits (v1.10).** A provider is *down* while its state is `off`, `restarting`,
  `crash-stopped`, `install-failed`, `revoked`, `needs-hub` or `quarantined`; not while it is
  `starting`, `updating`, waiting for a call (no state) or itself `waiting`. A module that is
  `running` with a down module anywhere along what it needs reads `waiting`; one in any other
  state keeps that state. The root it names is the first down module on the way, or, if that
  one needs a down module itself, the deepest such one (Lights opens a channel on Art, Art
  requires Link, Link crashed: both Lights and Art name Link).
- A `public` module MUST NOT require a `private` one (§13.2).

### 4.5 `provides`

Each entry is `<what>:<argument>`. Unknown `<what>` is refused (`manifest.provides`).

| Entry | Means | Kinds |
|---|---|---|
| `method:<pattern>` | Serves these methods through the router. A method name or a prefix ending in `.*`. Fixed by the catalog (§6.3). | service, adopted |
| `facts:<pattern>` | Publishes these facts. | service, adopted |
| `channel:<name>` | Offers a direct channel `<id>/<name>` (§8.4). Its capability line comes from the catalog (§6.2). | service, adopted |
| `content:<type>` | Holds content: `board-profile`, `art-pack`, `lighting-preset`, `lighting-catalog`, `wallpaper-manifest`, `agent-pack`, `style-pack`, `eval-pack`, `template-pack`, `edition`. | content |
| `firmware:<board>` | Holds firmware images for a board. | firmware |

- (v1.26) `facts:` and `channel:` do nothing for an app that asks for the permission covering
  them and isn't allowed it (§6.4).
- A `content` module MUST provide at least one `content:` entry; a `firmware` module at least one
  `firmware:` entry.
- plugin.toml's `Provides` values (`facts`, `panel-layout`, `lighting-effect`, `action`,
  `backend`) are still read in legacy manifests (§4.10).

### 4.6 Activation events and `when` clauses

`[activation] on` lists when the hub starts the module. Default `["enable"]`.

| Event | Starts the module when |
|---|---|
| `enable` | it is enabled (and at hub start, if enabled) |
| `open` | one of its panels is shown |
| `call` | a method it provides is called |
| `fact:<pattern>` | a fact matching the pattern is set |
| `app:<name>.exe` | that app's window appears (reported by `hideout.appwatch`) |
| `device:<class>` | short for `fact:devices.present.<class>` (UX12) |

Rules:
- A module with a key bound to one of its actions MUST be started at enable, whatever `on` says
  (UX3). (#1121) The hub starts such a module when the hotkeys start and when a key is bound (an
  `Activate`, not a timer); a press on a module with no connection is not queued, it answers
  "disconnected" and starts the module for the next one.
- **Tray quick actions (v1.16, #1234).** An `action` panel (§5.1) does **not** start its module
  at enable or at sign-in: an on-demand module stays on demand. Its item is drawn from the
  manifest and the cached facts while the module is cold. A press on a module with no connection
  starts it (an `Activate`) and is delivered, once, when the module sends `module.ready`, at most
  10 s after the press; past that the press is dropped and the hub shows one notification
  (**<Module> didn't start**, with **Open <Module>**). A second press of the same item while one
  waits is the same press (busy, not queued twice), and a press must name one of the module's
  declared `[[actions]]`. A module answering the press with an error gets one notification too
  (**Couldn't <words>**, its `data.reason` cleaned and cut to 64 bytes, **Open <Module>**); a
  success says nothing (the item's next words say it).
- Activation is by events only, never timers.
- A module started by an event stops by its own decision (exit code 0); the hub does not stop
  idle modules.
- **How each event fires (v1.10).** An event starts the module only while it is enabled, not
  running or starting, and not held by safe mode (§7.10); an event for any other module does
  nothing, so a second event while it starts never starts a second instance.
  - `fact:<pattern>`: a fact matching the pattern (§8.3 patterns) changes to a value that is
    true by the `when` rule (set and not `false`, `null`, `0` or `""`). Setting it to the same
    value again is no change. A matching fact that is already true when the module is armed
    (hub start, once the supervisor knows its modules; Turn on; Start normally) starts it then.
  - `app:<name>.exe`: the app watch's `apps.running.<name>` turns true (same `<name>` rule as
    `apps.seen`). A hub without the app watch never fires it.
  - `device:<class>`: `devices.present.<class>` turns true. The hub publishes no device facts
    itself: it fires once the first-party device module publishes them.
  - `open`: a `page` panel of the module comes on screen (the active tab of a shown hub window,
    or a shown pop-out), whether or not the module registered it yet. A tile in the tray panel
    is not `open`.
  - Once it has stopped by itself (exit code 0), the next event starts it again.
  - (v1.26) `fact:`, `app:` and `device:`: a fact the module asks to read (`facts.read:`, or
    `apps.watch:` for the app facts) and isn't allowed starts nothing (§6.4). Its other events
    still start it, and once it is allowed the fact does too.

`when` (on `[[ui.panels]]`, `[[ui.windows]]`, `[[actions]]`, `[[settings]]`) decides whether the
item shows:
- Grammar v1: one fact name, optionally prefixed by `!`. No operators.
- True when the fact is set and its value is not `false`, `null`, `0` or `""`.
- The hub evaluates it from its facts cache (§2.4 includes cached facts), so a cold module's
  items still show or hide correctly.
- A module whose devices aren't present (all its `page` panels false) shows no sidebar page, only
  a row on the Apps page (UX12).
- `devices.present.<class>` facts are published by the first-party device module from
  catalog data, never by the hub.
- **`apps.seen.<name>` (v1.4, optional fact).** `true` once the app `<name>.exe` has had a window
  on this PC, kept across restarts; published by `hideout.appwatch`, never by the hub. `<name>` is
  the exe name without `.exe`, lowercased, as one label (`[a-z0-9_-]`; other characters become
  `-`): `apps.seen.obs64`. A `when` naming `apps.seen.` with more than one label after it is
  `manifest.activation`. The fact is **optional**: a hub without `hideout.appwatch` never sets it,
  so `when = "apps.seen.<name>"` is false there and the item stays hidden until the user shows it
  (an `enriches` app's tile is a typical use). A module MUST NOT depend on it for anything but
  showing or hiding. (v1.7) `hideout.appwatch` sets it once a process `<name>.exe` has run.
- **`apps.running.<name>` (v1.7, optional fact).** `true` while a process `<name>.exe` runs,
  `false` while none does; same `<name>` rule as `apps.seen`. A module uses it to tell "the app
  refused" from "the app isn't open": not set means no app watch, which is neither.
- **The app watch (v1.7).** `hideout.appwatch` is part of the hub. It watches only the apps some
  installed manifest asks about: an app fact in a `when`, an `enriches` entry, an
  `app:<name>.exe` activation event or an `apps.watch:<name>.exe` permission. App names come
  only from manifests. It is event-driven (a process snapshot at start, the watched processes'
  exits, and new top-level windows), never a timer; an app counts as started once it creates a
  window, a hidden one included. With nothing to watch it does not run.
- (v1.7) `apps.*` facts are the hub's: a module can't register them (`permission.provider`) or
  `facts.set` them (error 5). A module holding `apps.watch:<name>.exe` (never a program outside
  Hideout) may `facts.get` and `facts.subscribe` `apps.running.<name>` and `apps.seen.<name>`
  (exact keys); `facts.read` covering them also works.
- (v1.13) The same permission lets a module call `apps.watch {exe}` (§8.12): the app's
  `apps.running.<name>` as Foxglove API 1.3's answer and events, `app.window.appeared` and
  `app.window.closed`.

### 4.7 Contributions (data, VS Code-style)

Contributions are declared in the manifest so the hub can show them before the module runs.

**`[[ui.panels]]`:** `id`, `slot`, `title`, `icon`, `when?`.
- `slot` is `page`, `tile`, `status`, `settings` or `action` (§5.1).
- The tree comes later in `ui.register` (§5.1) or from the cache. A `ui.register` panel id not
  declared here is rejected (`ui.undeclared`).

**`[[ui.windows]]`:** `id`, `title`, `when?`. A module window (§5.7). A hub that serves
module windows shows an Open button and sends `ui.window.open`; this hub serves none yet.
Needs the `ui.window` permission: a manifest with a
`[[ui.windows]]` entry and no `ui.window` in its permissions is refused (`manifest.window-missing`,
v1.1).

**`[[settings]]`:** as plugin.toml, plus `when?`.
- The hub draws the form, generated when the module gives no `settings` tree.
- Values live in the module's settings folder (§2.3). The hub reads and writes them only through
  `settings.get` and `settings.set` (§8.8).
- **`kind = "file"` (v1.4, hub 1.1):** a path the user picks. The form shows the current file name
  and a **Choose file** button that opens the native file picker; the value is the full path as a
  string, `""` for none (the `default` is a string). An optional `filter` lists the file names the
  picker offers: patterns with `*` and `?`, joined by `;`, 1 to 128 characters, no `/`, `\`, `:`,
  quotes, `<`, `>` or `|` (`filter = "ExampleSDK*.dll"`). The hub sends the chosen path with
  `settings.set`, so it takes effect at once; the module checks the file and refuses with
  `data.reason` as for any setting. A legacy `plugin.toml` keeps its three kinds (`bool`, `int`,
  `text`); to a plugin.toml reader a `file` setting is `text`.

**`[[actions]]`:** as plugin.toml, plus `when?`.
- The user binds keys in the hub. The hub sends `action.invoke`.
- The module's page shows each bound key next to its action (UX3).
- **Keys section (v1.4):** the hub draws it, not the module. Every `page` panel of a module with
  `[[actions]]` (those whose `when` is true) gets a generated **Keys** section after the module's
  tree, like the settings form: one row per action with its `name` and the bound key, or
  **Set key**. A module MUST NOT draw its own key list.
- **Bound keys (#991, hub behaviour, no wire change):** a key is F13 to F24 (modifiers
  allowed), or any other key with two of Ctrl, Alt and Shift; a chord that types a character
  on the current keyboard layout (AltGr) and the chords Windows keeps are refused. The hub keeps them in `hideout.toml`'s `[keys]` table
  (`"<module>/<action>" = "Ctrl+Alt+M"`), registers them system-wide, and a press sends
  `action.invoke {action, source: "key"}` (§8.8), with the window in the tray too.

**`[[secrets]]`:** as plugin.toml. A `name` can't start with `@` (`manifest.secrets`).

**`[[mcp.tools]]`:** §9.

### 4.8 `[[pin]]` and `[identity]`

`[[pin]]` (runtime modules; Thicket's component pins, now signed through the catalog):

| Key | Type | Required | Meaning |
|---|---|---|---|
| `url` | string | yes | `https://` URL of an immutable upstream file |
| `sha256` | string | yes | 64 lowercase hex characters |
| `size` | integer | no | Size in bytes; the download limit |
| `unpack` | string | no | `zip` (default) or `none` |
| `strip_top` | bool | no | Drop the archive's top folder. Default `true` |

`[identity]` (picks D, E): `application = "<name>"`. The module's exe gets that Application in
the one Hideout sparse package. Only modules that need package identity (today the hub and
`hideout.lights`) set it. Allowed only for `public` first-party modules.

### 4.9 Editions

An edition (Lagopus, Zerda, Velox) is a `content` module with `provides = ["content:edition"]` and
an `[edition]` table:

```toml
[edition]
family = "vulpes"
modules = ["<id>", "<id>"]
```

- `modules` lists the family's modules the edition has **enabled**. Every other module of that
  family is disabled when the edition is chosen.
- Choosing an edition MUST only enable and disable. It MUST NOT install, update or remove. A
  listed module that isn't installed is reported (`lifecycle.edition`); the rest still applies.

### 4.10 Legacy manifests: `plugin.toml` and `kit.toml`

They keep working. A reader looks for `module.toml`, then `plugin.toml`, then `kit.toml`. A legacy
file:
- is parsed exactly as `Manifest::parse` does today;
- MUST NOT contain keys new in this spec (they are unknown keys there);
- reads as: `kind = "service"`, `transport = "stdio"`, `swap = "overlap"`, `hub = "1.0"`,
  `visibility = "public"`, `api = { foxglove = "<its api>" }`, `[activation] on = ["enable"]`,
  `[lifecycle] data = "remove"`, and `family = "foxglove"` for `org.foxglove.*` and
  `foxglove.*` ids, otherwise `third-party`.
- **The legacy root's scope (v1.1):** a legacy `foxglove-plugin-root` (§12.2) reads as one family,
  `foxglove`, whose scope is exactly the ids `foxglove.*` and `org.foxglove.*`, nothing else.
- **Panels for a legacy plugin (v1.4).** A plugin.toml can't declare `[[ui.panels]]` (no new keys).
  A plugin that wants a tile or a page ships a `module.toml` next to its plugin.toml, the
  superset: the same `id`, `name`, `version`, `run`, `permissions`, `[[settings]]`, `[[actions]]`
  and `[[secrets]]`, plus `kind = "service"`, `family`, `hub`, `transport = "stdio"`, `api`
  (its plugin.toml `api`) and its `[[ui.panels]]`. A reader takes the `module.toml` (precedence
  above); Foxglove, which reads only plugin.toml, keeps working. The plugin's program does not
  change transport: it still speaks the v1 wire on stdin and stdout, and the hub's stdio bridge
  carries its `ui.*` messages (§8.2).
- **Which API a legacy `api` names (v1.6).** A plugin.toml's `api` is the Foxglove plugin API
  version (`crates/plugin-api`'s `API_VERSION`, the one `plugin-host` serves), and a reader
  checks it against that version (`lifecycle.api` when not served), never against `hub`.

### 4.11 `[[launch]]` (v1.29, hub 1.6)

A program the app declares, which the user starts with a button on the app's page. Keys: `id`
(`a-z`, `0-9`, `-`, unique in the list), `run` (the program, then its fixed arguments) and,
new in v1.30 (`hub = "1.7"`), `label`: the words on the button that starts it, plain text of 1 to
32 characters with no control or hidden characters (`manifest.launch`), untrusted. Without it the
button reads "Start" and the app's name. A `label` in a manifest that says a `hub` below 1.7 is
`manifest.hub`.

- For `adopted` apps only (any other kind is `manifest.launch`; (v1.37) except a `service` app
  file the user is adding, which becomes adopted, §3). `run[0]` ends in `.exe` and is the app's
  own `run[0]`; the entry's other arguments are fixed. Anything else is `manifest.launch`. A hub
  refuses a press for an app that is not adopted.
- What starts is not sandboxed: it is an ordinary program of the user, outside the app's
  AppContainer even when the app itself runs contained. That is why only the user's own
  press in the hub's UI, the one verified `run[0]` of an adopted app and fixed arguments
  qualify.
- What starts has no window: the program is started hidden, so it suits a program that serves
  or works in the background.
- The hub starts it only on the user's own press of a `launch` button (§5.2) in the hub's own
  UI: never on a request or method call of an app, a registration, patch or redraw, a timer,
  a tray or key action, the palette, or an outside program. A hub that serves lab control
  refuses every press.
- At each press the hub MUST check the program as it checks the app's own start, holding the
  file it checked until it has started it, and MUST refuse when it can't: the app is off,
  withdrawn or not installed, or its files can't be verified. An `adopted` app additionally
  needs a current Allow for that file, and an app allowed for one run only starts nothing this
  way.
- What starts is not supervised: it runs outside the hub's Job Objects (or in a job that can't
  end it with the hub, the rule of §8.13), inherits no handle
  and gets no variable whose name starts with `HIDEOUT_` (so none of `HIDEOUT_PIPE`,
  `HIDEOUT_TOKEN`, `HIDEOUT_INSTANCE`, `HIDEOUT_HUB_PID` or (v1.48) `HIDEOUT_DATA_ROOT`). The hub neither stops nor restarts it. A hub that can't start it that way refuses. Where it stays inside the hub's own job, it keeps that job's other limits (such as a memory or CPU cap), which the rule does not read.
- The hub tells the app the outcome (§5.3). The app shows the refusal's words and finds out
  for itself whether its program is running.
- Another press of the same entry while it is being started, or within 1 s of a start, is the
  same press: it starts nothing and sends nothing.

**Hosted entries (v1.37, hub 1.14).** Two more keys:
- `hosted` (boolean, default `false`): Hideout keeps this program for the app. The user can stop
  and restart it, read what it says and let it start with Hideout.
- `address` (string, only with `hosted = true`): where the program serves its page on this PC.
  Exactly `http://`, then `127.0.0.1`, `localhost` or `[::1]`, then `:` and a port from 1024 to
  65535 written in digits with no leading zero, then a path that starts with one `/` (not `//`) and holds only
  ASCII letters, digits and `/-._~?=&#`. At most 200 bytes. Anything else, and an `address`
  without `hosted = true`, is `manifest.launch`.

Using either key, `hosted = false` written out included, under a `hub` below 1.14 is
`manifest.hub`. The address is untrusted text: a reader shows and opens only the URL it rebuilds
from the parsed parts, and the hub itself never connects to it.

What holds for a hosted entry, in every build, with no environment variable changing it:
- It is only ever the app's own allowed program (the same path and bytes as the Allow) with the
  entry's fixed arguments, checked as above with the file held at every start.
- It starts only on the user's own press in the hub's own UI (a `launch` button of the app's
  page or of the cold page included), on the user's own **Start with Hideout** switch for that
  entry when the hub starts (§7.3), or again after the app was rebuilt in its dev folder if it
  was running then. Never on an app's request or method call, a registration or redraw, a
  timer, a tray or key action, the palette, MCP, lab control or an outside program. This
  replaces, for these two cases only, the rule above that nothing but a press starts it.
- Nothing starts while the app is off, withdrawn, not installed, waiting for the user's OK or
  held by safe mode, or while a newer build of a running app waits to be started, and a hub
  that serves lab control starts none. A saved switch is only a wish: the start at hub start
  and the start after a rebuild make every one of these checks, and the file check, again.
- It gets no variable whose name starts with `HIDEOUT_` (so none of `HIDEOUT_PIPE`,
  `HIDEOUT_TOKEN`, `HIDEOUT_INSTANCE`, `HIDEOUT_HUB_PID` or (v1.48) `HIDEOUT_DATA_ROOT`), and inherits only two pipe ends: the one that carries its own output and an input with nothing
  in it. It runs without a window, in the app's own folder (the nearest folder at or above the
  program holding this app's manifest, else the program's own folder).
- The user can stop it, which ends every process it started. Turning the app off, removing it,
  a withdrawal and the hub ending do the same, and so does the program's own end: what it
  started does not outlive it.
- What it writes is untrusted: shown as plain text, capped per line and in total, kept in
  `logs\<id>@<entry>.log` (a name no app's own log has).
- It is its app's own code: it, and what it starts, count as the app's processes for every
  check that refuses a module's processes (the control pipe's caller check,
  `permission.caller`, §6.4).
- The user's choices about it (§7.3) allow nothing.

### 4.12 `[[local_service]]` (v1.39, hub 1.15)

A program on this PC that an app uses but doesn't own, such as a model server that other tools
use too. The app can't start it itself without the program landing in the app's job (no
breakaway, §7.7), and it must outlive the app. So the hub starts it, when the app asks
(§8.13), apart from every job, and stops it only if the hub started it.

```toml
permissions = ["local.service:lm-studio"]

[[local_service]]
id = "lm-studio"
name = "LM Studio"
start = [['%USERPROFILE%\.lmstudio\bin\lms.exe', "daemon", "up"],
         ['%USERPROFILE%\.lmstudio\bin\lms.exe', "server", "start", "--port", "1234"]]
stop = [['%USERPROFILE%\.lmstudio\bin\lms.exe', "server", "stop"]]
health = "http://127.0.0.1:1234/api/v1/models"
start_s = 90
stop_s = 60
```

- `id`: lowercase letters, digits and `-`, at most 32 characters, unique in the file.
- `name`: plain text, 1 to 40 characters. The permission dialog names it with the file of every
  program its start and stop commands run, each once ("(a.exe and b.exe)"), and says what Allow
  means: "start {name} ({files}) on this PC when it needs it. It runs outside {app}'s limits and
  can keep running after {app} closes. Hideout stops it only if Hideout started it". A grant is
  for these commands: an update that changes a start or stop command, its program or only its
  arguments, asks again.
- `start`: one to four commands, run in order. `stop`: at most four, or (v1.47, hub 1.17) the
  word `"end"` (below). Each command is a program
  and at most 15 fixed arguments, each word at most 260 bytes with no control character, and no
  argument has a `%` in it. The program is an absolute path to an `.exe`, `C:\...\x.exe`, or one
  that starts with `%USERPROFILE%`, `%LOCALAPPDATA%` or `%PROGRAMFILES%` and a `\`; no `..`, no
  `/`, no other `%`. The hub expands the variable from its own environment. Never a shell or
  script host (`cmd`, `powershell`, `pwsh`, `wscript`, `cscript`, `mshta`, `rundll32`,
  `regsvr32`, `wsl`, `bash`), never in Windows' own folder (`X:\Windows\...`, whose programs
  such as `conhost`, `forfiles`, `schtasks` and `msiexec` start others from their arguments), and
  never under `%LOCALAPPDATA%\Hideout` or `%LOCALAPPDATA%\Packages` (folders an app can write).
  Before each start and stop the hub reads the program's real path, links resolved, and refuses
  (`failed`) a program whose real path it can't read, or that is under `%SystemRoot%`, its own
  folder or `%LOCALAPPDATA%\Packages`; it never runs a path as written instead.
- `health`: where it answers once it is up, written as a `[[launch]]` `address` is (§4.11): this
  PC, a port of 1024 or more, a plain path. Up means a `2xx` answer to one GET.
- `start_s`: 1 to 300, default 90: the longest a start may take, its commands and the wait for
  `health` together. `stop_s`: 1 to 120, default 60.
- At most four per file. Each needs `local.service:<id>` in `permissions`, and each such
  permission names one. Anything else is `manifest.local-service`.
- (v1.44, hub 1.16) `stop_with_app`: `true` or `false` (default `false`), written without quotes.
  When `true` the hub stops the service when Hideout quits, if the hub started it (§8.13).
  Anything but a boolean is `manifest.local-service`, with words that say to write `true` or
  `false` or remove the line. A file that writes it needs `hub = "1.16"` (`manifest.hub`
  otherwise); an older hub reads such a file as needing a newer Hideout.
- (v1.47, hub 1.17) `stop = "end"` instead of a list: the service has no stop command, and the
  hub stops it by ending the one process it started and recorded (§8.13), for `local.service.stop`
  and for `stop_with_app` alike. A start that never answers within `start_s` (or fails after a
  command started) ends the programs that start spawned, and only those, so nothing of it is left
  running unrecorded; a service that would have answered later does not (§8.13). Any other string, and any value that is not a list of commands,
  is `manifest.local-service`, with words that say to write `stop = "end"` or a list. A file that
  writes it needs `hub = "1.17"` (`manifest.hub` otherwise); an older hub reads such a file as
  needing a newer Hideout. Nothing is run to stop it, so no program is named by `stop`: the
  permission sentence names only the start programs, and adds "When {app} no longer needs it, Hideout stops it at once, like End task in Task Manager, so it gets no chance to save first"
  after "Hideout stops it only if Hideout started it". Only the program the hub started and
  recorded is ever ended (§8.13).
- The file needs `hub = "1.15"` (`hub = "1.16"` with `stop_with_app`, `hub = "1.17"` with
  `stop = "end"`). A changed
  `[[local_service]]` counts as a changed program line: a dev folder's app with one waits for the
  user's press (§7.3). That includes `stop_with_app` and `stop = "end"`, which change what the hub
  runs.

## 5. Panels across the process boundary

Pick B. Design §4.3.

### 5.1 Registration and slots

A module registers its panels after `initialize`:

```
ui.register {instance, panels: [{id, slot, title, icon, tree}]}
```

| Slot | Where it shows |
|---|---|
| `page` | a sidebar page |
| `tile` | the tray panel |
| `status` | the status strip |
| `settings` | the module's settings (generated from `[[settings]]` if no tree) |
| `action` | a tray menu item |

- **Tiles (v1.4).** A `tile` is a small fixed card in the tray panel. The hub draws its frame
  (icon, title, the ··· menu, the module's state, the stale view) from the manifest and
  `module.<id>.state`; the module's tree is only the body, under the tile caps (§5.5). A click
  outside the body's button opens the module's first `page` panel.
- **Tray menu items (v1.16, #1234).** An `action` panel is one item in the tray menu's pinned
  quick actions place: after Open Hideout (and a running search's items), between two
  separators; no items, no separators. Its `id` MUST name one of the module's `[[actions]]`
  (an item that names none is not shown; the manifest still reads). The item's words are the
  panel's `title`, and its `when` (§4.6) decides whether it shows, evaluated from the hub's facts
  cache, so a cold module's item shows the right words (never "Not running"). While the module
  runs, the first `button` of its registered `action` tree gives the words (`label`) and greys the
  item (`disabled`); `ui.patch` `set` ops on that button change them in place, and the item keeps
  its position. The hub cleans the words (no control or format characters, so no tab can fake a
  key; at most 40 characters) and shows a bound key right-aligned (`Free GPU    Ctrl+Alt+G`).
  The item shows while the module is installed and not off, crash-stopped, install-failed,
  revoked, needs-hub or quarantined, and not while safe mode holds it; Pause Hideout greys it. A
  click sends `action.invoke {action, source: "tray"}` with no confirm (§4.6 for a cold module).
  The status line and the tooltip never change for an item (the quiet rule).
- **Icons (v1.4).** `icon` names one of the published icons, listed with the schema
  (`schema/hideout-v1.json`, key `icons`; `ICONS` in the Rust crate and the Python models):
  `module`, `battery`, `bell`, `bluetooth`, `book`, `brush`, `calendar`, `camera`, `chart`,
  `chat`, `cloud`, `folder`, `gamepad`, `gear`, `headphones`, `image`, `info`, `key`,
  `keyboard`, `lights`, `link`, `lock`, `mic`, `music`, `palette`, `play`, `screen`, `sparkle`,
  `speaker`, `terminal`, `timer`, `video`, `wifi`. Any other name is not an error: it draws the
  generic `module` icon, so a newer name degrades on an older hub. The list grows only with a
  spec minor; the hub draws each icon from its theme, never from module files.

### 5.2 The tree

Nodes are `{type, id, props, bind?, stream?, children}`.

- **Layout:** `column`, `row`, `grid`, `section`, `tabs`, (v1.34) `split`.
- **Widgets:** `label`, `value`, `button`, `toggle`, `slider`, `choice`, `color`, `text_input`
  (multi-line, optional attachments), `list`, `table`, `meter`, `image`, `gallery`, `log`,
  `markdown` (safe subset, code blocks, no HTML), `text`, (v1.34) `diff`.
- **`canvas`:** a retained set of shapes (rect, rounded key, circle, text) with ids, (v1.8) at most
  1,000 in one canvas (§5.5; each shape is a node too). A click returns the shape id.
- **Box sizes (v1.5).** A `canvas` declares its unit size, `width` and `height` (the units its
  shapes use; numbers above 0). The hub scales the canvas uniformly to the node's width, so the
  box's aspect is `width / height`; without them it is the shapes' bounding box. An `image`
  declares `aspect` (width / height, a number above 0) and optionally `width` (its natural width
  in layout pixels, above 0). Without `aspect`, an image with an asset takes the asset's aspect
  and a streamed image takes the first frame's, once; later frames of another size are fitted
  inside the same box (letterboxed), never stretched or cropped, so the page never moves.
- **`scaling` (v1.5)** on `image`: `"smooth"` (filtered, the default, for photos and art) or
  `"pixel"` (whole-number steps, no blur, for pixel art and 1-bit screens). An unknown word draws
  as `smooth`; a `scaling` that isn't a string is `ui.prop`.
- **See-through pictures (drawing only, nothing to send; #2063):** an `image` or `gallery`
  picture whose asset is at least 5 % see-through, and whose marks would stand at less than 3:1
  against the surface it is drawn on, is drawn on a plate the size of the picture in the other
  theme's page colour. So a black drawing on a clear background reads on the dark theme, and a
  white one reads on the light theme. The plate is not part of the picture's name, size, focus or
  click. The larger view has it too. A streamed image is drawn as sent. An app can't turn it off
  and needs nothing newer.
- **`mono` (v1.5)** on `text`: `true` draws it in the theme's monospace face (logs, code); `false`,
  the default, in the body face. Not a boolean: `ui.prop`. Where the hub wraps a line of `mono`
  text that has no `stream`, it paints a mark at the end of the row; the words are read and copied
  as sent.
- **Blocks with buttons (drawing only, nothing to send):** in a `column`, two children next to
  each other that are each a `column` with a `row` of `button`s of its own have a line between
  them. (This line follows the layout whatever a module declares; the `asks` mark of v1.55 only
  says which column is a card.) A card that waits in a `follow_end` area (below) is drawn with an
  edge.
- **`bind`:** points a prop at a fact (`fact:keyboard.layer`). The hub fills it from its cache and
  redraws only on change.
- `id` MUST be unique in the panel and stable across registrations (view state is keyed by it).
- A `button` that a patch inserts, or that a whole new tree (a registration, `ui.child.set` or
  the answer to `ui.child.open`) brings from a new `instance` or under another parent, is a new
  button, also under an id used before: neither the keyboard focus nor a press under way passes
  to it from another button.
- The vocabulary is versioned with `hub`. An unknown node type draws as "needs a newer Hideout".
- **`tone` (v1.4)** on `value` and `label`: what the text means, so the hub can colour it without
  knowing the domain. One of `neutral` (text colour, the default), `active` (following,
  counting), `live` (muted, recording, on air), `ok` (resting, done), `attention` (needs something
  from the user) and `off` (idle, outside app closed). The hub maps each word to a theme token at
  4.5:1 or better on its surface. An unknown word draws as `neutral`; a `tone` that isn't a string
  is `ui.prop`. Colour never stands alone: the text says the state.
- **`indent` (v1.43)** on `label`: the whole number `1` or `2`, how many steps the line is drawn in
  from the leading edge (the left in a left-to-right page, the right in a right-to-left one). One
  step is the width of a toggle's box and the gap after it, taken from the theme's spacing, so one
  step puts the line under the words of a `toggle` above it, and two steps under a second
  level. It is spacing only: no colour, no rule line and no change to `tone`, and the node's
  accessible name is its text, as without it, with the same place in the keyboard order (a
  `label` takes no focus). A line longer than the room left wraps inside the indent, at every
  width. **What must hold:** `indent` is the integer `1` or `2` on a `label`, else `ui.prop` (`0`, `3`,
  `1.5`, `1.0`, `1e0`, a string or a boolean is refused: an integer only). A `ui.patch` that sets it is
  checked the same, as the whole tree is, and a bad one is refused whole; a node of another type ignores it. A hub of contract 1.42 or
  older ignores it and draws the line unindented. An app cannot tell that apart, so its line has to
  make sense unindented (see the 1.43 changelog entry); it MUST NOT rely on the indent to say what
  the line is about.
- **`gap` (v1.53)** on `column`: the string `"tight"`, to group things that belong together, such
  as a picture and its caption. The column's own children are drawn half the theme's usual gap
  apart (what is inside each child keeps the usual gap). When the column has a sibling after it in
  a vertical stack (a column, a section body, a split pane), one more usual gap is added before
  that sibling, so it stands twice the usual gap away. Nothing is added before the column, after
  the last child of a stack, or in a `row` or `grid` (there only the gap inside applies). It is
  spacing only: no colour, no rule line, and the names, roles and keyboard order are as without
  it. **What must hold:** `gap` on a `column` is `"tight"`, else `ui.prop` (`"loose"`, `""`,
  `"TIGHT"`, a number, a boolean, a list, and `null` in a registration are refused; in a
  `ui.patch` a `null` removes the prop, as it does for every prop). A patch is checked the same as
  the whole tree, and a bad one is refused whole. A node of another type ignores it. A hub of
  contract 1.52 or older ignores it, so an app MUST NOT rely on it to say which caption is whose.
  **In a `row` (clarification, no version change):** a tight column that is a child of a `row` is
  drawn no wider than its `image`'s `width` (without one, than that of a tight column beside it,
  else an even share of the row), so long words wrap under the picture. Words, names, roles and order are unchanged.
- **Long `choice` values (clarification, no version change):** a value longer than 28 characters is shown whole when it fits the line (the cell, inside a `grid`), else cut with an ellipsis, with the full text as the tooltip and in the open list; the accessible name is the full value either way.
- **`repick` (v1.45)** on `choice`: `true` or `false`, default `false`. A `choice` sends `change`
  only when the pick differs from the `value` it shows; with `repick: true` it sends `change` for
  any pick, including the option already shown. For a state where the shown `value` is a stand-in
  for a setting the app could not read, so that choosing it is still a choice. Set it only for as long as that state lasts; an
  app that keeps it on gets a change for every pick, and answers each one. It changes nothing
  else: the node's accessible name, the list and the keyboard order are as without it.
  **What must hold:** `repick` is a boolean on a `choice`, else `ui.prop` (a string, a number,
  `null` or a list is refused in a registration; leave the prop out for `false`, and in a
  `ui.patch` a `null` removes the prop, as it does for every prop). A `ui.patch` that sets it is
  checked the same, as the whole tree is: a bad one is refused and the tree keeps its old value
  (a patch held back for the rate is checked when it is applied and, if bad, dropped with a line
  in Hideout's log); a node of another type ignores it. A hub of contract 1.44 or older ignores it, so there a pick of the shown option still
  sends nothing. An app cannot tell that apart, so it MUST NOT rely on `repick` as the only way out
  of a state (see the 1.45 changelog entry).
- **`opens` (v1.49)** on `image`: `child:<id>`, the child page (§5.10) of the app's own list that a
  click on the picture, or Enter or Space on it when it has the keyboard focus, opens as a tab,
  as the list row with that id does: the same page, the row's title, and an app asked
  (`ui.child.open`) the same way. `<id>` is a row id: `a-z`, `0-9` and `-`, 1 to 64, as every child
  id. It names a page of the app that drew the picture and no other: the hub looks `<id>` up only
  in the list that app sent for this page (for a picture on a child page, for that page's parent),
  never in another app's, and a path, a URL, a panel id or any other form is not an id. If the list has no such row
  nothing opens and the page shows a line: "<App name> is still sending its list. Try again in a moment." when the
  app has not sent the list yet, and "<App name> no longer lists that page. Open it from the list instead." when it has and the row is
  gone. The line goes when a later tile or row opens, and when a list arrives that makes it untrue
  (any list for "still sending", one with the row for "no longer lists"). An app sets `opens` only for a row it
  sent: a list holds at most 500 rows (§5.10), so a tile for a job past them carries no `opens` and keeps its picture's larger view.
  Only on a `page` panel and only with a `hash`; the picture is drawn, named, focused and ordered as before: the
  accessible name is the `label` (or "Picture"), so a screen reader hears the same words
  and the click does what the row with the same title does. With a valid `opens` the picture
  is clickable and focusable in every state it can be in (coming, shown, or failed, whose words stay its name), and
  does not open larger. **What must hold:** `opens` on an `image` is a string `child:<id>` of the shape above,
  on a `page` panel and not on a streamed image, else `ui.prop` whose text names the fix
  ("opens on an image is child:<id>, with an id of 1 to 64 of a-z, 0-9 and -; write it that way or
  leave opens out"); a `ui.patch` that sets it is checked the same, as the whole tree is; a node of another type ignores
  it (a `button`'s `opens` is its own, below). A hub of contract 1.48 or older ignores it, so there the
  picture opens larger; an app cannot tell that apart (see the 1.49 changelog entry). It grants nothing: it opens a page the user could
  open from the list.
- **`opens` (v1.56)** on `button`: `child:<id>`, the child page of the app's own list row `<id>`,
  as the `image` form above (v1.49): the same lookup in the list the app sent for this page (for a
  button on a child page, that page's parent's), never another app's; the same page, title and
  `ui.child.open`; the same two lines when the row is missing ("<App name> is still sending its
  list. Try again in a moment." / "<App name> no longer lists that page. Open it from the list
  instead."). No `ui.event` is sent. **What must hold:** the id is of 1 to 64 of `a-z`, `0-9` and
  `-`, the button is on a `page` panel (else `ui.prop`: "opens child:<id> is for a page panel;
  leave opens out here"), and it has none of `action`, `launch`, `pick` and `new`. A hub of
  contract 1.55 or older refuses the whole panel (`ui.prop`), so an app sends it only to `hub` 1.20.
- **`opens` (v1.4)** on `button`: the hub navigates without a round trip to the module.
  `"page"` opens the module's first `page` panel (as a tab, §5.9), `"page#<node id>"` opens it
  scrolled to that node (a `section` is expanded, and (v1.32) the `tabs` and sections that hold
  the node show it, once, so the user can leave them again; a node that isn't there opens the
  page at the top), `"settings"` opens the module's settings. (v1.31) `"apps"` opens the hub's Apps page at
  the module's own row, and `"panel:<id>"` opens the module's `page` panel with that id (as a
  tab; naming none, it opens nothing; `<id>` is `a-z`, `0-9`, `-` as for `[[launch]]`), and
  (v1.32) `"panel:<id>#<node id>"` opens that panel at the node, as `page#<node id>` does (the
  node id is not empty, at most 128 bytes, without a second `#`). Only
  what concerns the module itself; any other value is `ui.prop`. No `ui.event` is sent. A hub of
  contract 1.4 to 1.30 refuses a panel with either v1.31 value (`ui.prop`), so a module sends
  them only to a hub of 1.8 or later (`hub` in the handshake), and a button that sends
  `ui.event` to an older one. The same holds for `panel:<id>#<node id>` and a hub below 1.9
  (`panel:<id>` is its fallback on 1.8). (v1.35) `"here#<node id>"`, with a node id as for
  `panel:<id>#<node id>`, brings that node of the button's own panel into view: the hub shows the
  `tabs`, sections and `split` pane that hold it and scrolls to it, once. It works in a child page
  (§5.10), whose id `panel:` can't name. A node that isn't there: nothing happens. The button
  sends no `ui.event`; a `tabs` with `report` that changes tab this way tells its new tab, as
  below. A hub below 1.12 refuses a panel with `here#` (`ui.prop`), so a module sends it only to
  `hub` 1.12.
- **`action` (v1.4)** on `button`: the button is that `[[actions]]` entry. A click sends
  `action.invoke {action, source: "panel"}` (§8.8), the same call a bound key sends, and is
  queued like a key press while the module restarts (UX3). The hub shows the bound key as a chip
  next to the button. An id that isn't action-shaped (`a-z`, `0-9`, `-`) is `ui.prop`; one that
  names no `[[actions]]` entry of the module is `ui.action`. No `ui.event` is sent.
- **`launch` (v1.29)** on `button`, in a `page` panel only: the button starts that
  `[[launch]]` entry (§4.11) when the user presses it. No `click` event is sent; the outcome
  comes as `launched` or `launch-failed` (§5.3). In another slot, or not id-shaped, it is
  `ui.prop`; naming no `[[launch]]` entry of the module is `ui.launch`. A hub of contract 1.28
  or older ignores the prop (the button then sends `ui.event`), so such an app declares
  `hub = "1.6"`.
- **`new` and `group` (v1.40)** on `button`, in a `page` panel only: `new: true` makes the
  button do what the hub's New button on the app's list does, with no `click` event and no new
  message. Only the user's own press of the enabled button counts. The list is the page's own,
  or, on a child page `<parent>.<child>`, the one under `<parent>`: the hub sends
  `ui.child.open {panel: <parent>, new: true}` and opens the page the app answers with (§5.10).
  `group`, optional, is the id of a group in that list, and goes out as `ui.child.open`'s `group`,
  as a group's own New button does. **What must hold:** the page is a `page` panel, `new` is
  `true` (else `ui.prop`), `group` is an id of 1 to 64 of `a-z`, `0-9` and `-` and is given only
  with `new` (else `ui.prop`), and the button has none of `opens`, `action`, `launch` and `pick`
  (`ui.prop`). At the press the app must be running and its last list must carry the list's own
  `new` words, and the list must hold `group` when one is named; otherwise the hub sends nothing
  and says on the page, as the page's notice line (on a child page, on that page and on its
  parent), in these words, `{App}` being the app's name and `{new}` the list's own `new` words:
  "`{App}` isn't running. Start it, then try again." (the app is away); "`{App}` hasn't sent its
  list yet. Wait a moment, then press the button again." (no list); "`{App}` can't start a new
  page from here. Restart `{App}`, then press the button again." (a list with no `new`); "That
  group is no longer in `{App}`'s list. Press `{new}` at the top of the list instead." (`group`
  is not in the list). The words stay until a New goes out, from this button or the list's, and
  then go from both pages. A press while the app is still answering an earlier New does
  nothing, as for the list's New. The button's accessible name is its `label`; a `name` prop is
  not used on it. A hub of contract 1.39 or older, which can still be hub 1.15, ignores `new`
  and `group` and draws a plain button that sends `ui.event` `click`. An app that must work
  there answers that click, for example with a line saying to press its list's New.
  (v1.51) The hub adds `from`, the page and the button, to the call; an app's error answer shows
  on that page as well as on the list's page.
- A button has at most one of `opens`, `action`, `launch`, (v1.34) `pick` and (v1.40) `new` (two: `ui.prop`);
  with none it sends `ui.event` as before. `tone`, `opens` and `action` are optional props: a hub of contract 1.3 or
  older ignores them (the button then sends `ui.event`), so a module that must run there also
  answers that `ui.event`.
- **`disabled` (#1117)** on `button`: `true` draws the button greyed and unclickable; it sends
  nothing, and no bound key's chip changes. The node stays and keeps its id (a disabled button can't hold focus), and the
  module says in a `label` beside it why (for example "Start the web UI first"). Not a boolean:
  `ui.prop`. Optional, so a hub that doesn't know it draws the button enabled, and a module that
  must run there also answers the `ui.event` of a click it meant to refuse.
- **`live` (#1142)** on `value`: `true` makes the value a status line for a screen reader: a
  focusable node with the polite live role, announced when its words change (use it for the one
  line that says what just happened, such as "Resumed. <name> can pause them again."). When it has a `name`,
  that name is what is announced. Anything but `true` is a plain value (the hub does not
  validate it). Optional; a hub that doesn't know
  it draws a plain value.
- **`focus_after` (#1142)** on `button` (one that sends `ui.event`; not with `opens` or `action`):
  the id of a `live` value in the same panel; it takes the keyboard focus once the button is pressed
  from the keyboard (a click with the mouse leaves the focus alone), so a button that goes away
  after its press does not drop the focus to the page's root. The `live` value is the one that
  carries the outcome; any other node (or an id that names none) takes no focus, and a value that
  isn't a string is ignored (the hub does not validate it). The focus
  request lasts a few frames, so a node drawn later does not take it. Optional, so an older hub
  ignores it.
- **Note (#1875), not part of the contract yet: `focus_after` naming a `button`.** `focus_after`
  can't name a button, so a button that answers a question and goes (**Keep it** under a delete
  question) can't give the focus back to the button that asked (**Delete**): the focus falls to
  the page's root, or the app points it at a `live` line instead. A later, additive version may
  let `focus_after` also name a `button` of the same panel. It would move only the focus, never
  press the button, and only after a keyboard press, as above. To settle when it is built: a
  target that is `disabled`, not drawn, or in a closed section. An older hub takes no focus for
  such an id, so an app MUST NOT rely on it.
- **`focus_on_show` (v1.54, #2059)** on a `value` with `live: true`, or on a `markdown` node that
  is one heading line: `true` asks the hub to tell the user about the node when it first appears,
  and, when the keyboard is free, to move the focus to it. Anything but `true`, or on any other
  node, is ignored. What must hold:
  - **First appearance only.** A node's id arriving in a panel's tree in an update after the first
    tree the panel showed in this hub run (an id that was not in the tree before, or came back
    after it left). A node in the first tree (the cached draw at start, §2.4, or the first
    registration), a re-registration that keeps the id, a patch that keeps it, a patch that only
    adds the prop, and a page the user opens on it are not appearances, nor is a node that a
    re-registration moves under another parent. The hub acts in the first
    draws of the appearance (the window `focus_after` already has), and never later: a node in a
    closed section, an unselected tab or a page that is not shown when it arrives is never
    focused, also when the user shows it later.
  - **Announced.** At its appearance the hub has a screen reader say the node's words (its `name`
    when it has one) politely: it waits for what is being said, it does not interrupt. When the
    focus moves to the node, the focus itself says them: the node is then no live region until
    its words change, so they are not read twice.
  - **The focus moves only when all hold:** the panel is shown in front (its page or pop-out window
    is on screen and is the window with the system focus); no dialog, menu or list of the hub is
    open; the last input in that window was a key, not a pointer; and the keyboard focus is nowhere
    or still on the node the hub moved it to in that panel (`focus_after` or an earlier
    `focus_on_show`), not moved since. Never while the focus is in a text field anywhere in the
    window, on the hub's own controls, or in another panel. A take in the same draws as a pending
    `focus_after` of that panel wins over it. Two such nodes in one draw: the first in tree order
    is focused, the other is only announced.
  - **Never more:** the hub never raises, restores or activates a window for it, never moves the
    focus between windows, never presses, clicks or sends anything, and tells the app nothing (no
    event says whether the focus moved).
  - **Limits per panel:** at most one move in any 10 seconds and three moves until the user's next
    own key or click in that panel; at most one announcement in any 5 seconds (the two nodes of one
    draw above share one). A move or announcement over a limit is dropped, not kept for later.
  - An older hub ignores the prop. An app MUST NOT rely on it: what is asked must make sense and
    be reachable with Tab without it, and a button that starts the work keeps its own
    `focus_after`.
- **`value` (#1429)** on `meter`: absent or `null` means no reading. The bar keeps its place and
  isn't drawn, so a missing reading never shows as 0; a `label` is drawn as plain text there
  instead. Send `null`, never 0, for a reading you don't have.
- **`slider` (v1.31)** takes `name` (its accessible name, when the words beside it are not
  enough: "Left brightness"; it should contain the visible words), `suffix` (a unit drawn after
  the value, such as `" %"`; the value is plain text, not a box to type in), `step`
  (a number above 0; arrow keys move one step, Page Up and Page Down five) and `commit`:
  with `"release"` it sends only when a drag or press ends, or at a keyboard step (§5.3); any
  other word, and none, sends as it moves (§2.4). **With `value` absent, `null` or not a number
  there is no reading:** the hub draws the `label` and "not reported yet" where the slider would
  be, with no handle, and sends nothing. Never send `min` for a value you don't have.
- **`color` (v1.31)** takes `label` (drawn before it), `name` (the picker's accessible name,
  otherwise the `label`), `swatches`, a list of `{name, value}` with `#rrggbb` values, each drawn
  as a button named by its `name` (", selected" added on the current one), whose press sends
  `change` with that `value`, and `picker`: `false` offers the swatches only; the default is
  `true`. A `name`, `suffix`, `commit` or `label` that isn't a string, a `step` that isn't a
  number above 0, a `picker` that isn't a boolean or a malformed `swatches` is `ui.prop`. A hub of
  contract 1.30 or older (hub 1.7 or earlier) ignores these props: its slider sends as it moves,
  its colour is the picker alone, without the `label`, and it draws a slider with no `value` **at
  `min`** and can send from there. So when a module has no reading and `hub` is below 1.8, it
  sends a `label` node in the slider's place.
- **`label` on `text_input` (v1.32)** is drawn above the field and is its accessible name, as
  on a `secret` field. A hub of contract 1.31 or older ignores it on a plain field, so a `hint`
  should still make sense alone there.
- **`send` (v1.32)** on a `text_input`: the words of a send button the hub
  draws beside the field, or below it where they would not fit beside it (for example "Send"; the
  module draws none). The words are the button's accessible name. The button is enabled when the
  field holds more than blank space. A press, or Ctrl+Enter, sends the text once as the `submit`
  value of `ui.event`; with blank text neither sends anything. Ctrl+Enter keeps working, and after
  a press from the keyboard the focus goes back to the field. The field empties once the event
  is queued; a send that is not queued, refused, or unanswered when the module goes away keeps the
  text (§5.3), so the module need not put it back. A `send` that isn't a string with a
  non-blank word, or on a `secret` field, is `ui.prop`. A hub of contract 1.31 or older ignores
  the prop (Ctrl+Enter still sends there), so a module MAY send it on a multiline field to any
  hub, and one that relies on the hub to keep refused text asks `hub` 1.9.
  (v1.35) On a field of one line, Enter or a press sends the text once, with blank text neither
  sends anything, the field empties and the focus stays in it (after a press too), ready for the
  next line. Hubs of 1.9 to 1.11 refuse `send` on a field that isn't `multiline: true`
  (`ui.prop`), so a module sends that only to `hub` 1.12.
- **`secret` (v1.31)** on `text_input`: `true` draws a masked single-line field for a password or
  key, with a **Save** button of the hub's own beside it, enabled when something is typed (the
  module draws none). `label`, drawn above it, is its accessible name; `hint` and `description`
  (its accessible description) are as given. The hub keeps what is typed in memory for that field
  only: not in view state (§5.6), not in the panel cache (§2.4), not in any log or crash text, and
  it never draws it in clear, gives it to assistive technology or lets it be copied or cut. It is
  dropped when sent, when the panel hides or closes, and when the panel is registered again (a
  patch that removes the node or its `secret` drops it too). Enter or **Save** sends it once as the
  `submit` value of `ui.event`; after that the keyboard goes to the `live` value `focus_after`
  names, if any. A paste over 4,096 bytes is not sent (#1806): the hub refuses it with a line under
  the panel and empties the field. `secret` is read from the tree, never from `bind`. A `secret`
  node can't have `value`, `multiline: true` or (v1.35) `send`, and `secret` must be a boolean:
  otherwise `ui.prop`. A module MUST
  NOT send `secret` to a hub below 1.8 (an older hub ignores the prop and would draw the text in
  clear).
- **`follow_end` (v1.33)** on the root of a `page` panel's tree: `true` opens the page at its
  end and keeps it at the end while it grows, until the user scrolls up; scrolled back to the
  end, it follows again. A card that asks (see **`asks` (v1.55)** below) that
  is new and would be cut at its start by the end is shown from its
  start instead, once; when it is gone the hub follows the end again, unless the user scrolled
  back past where the card was shown. While the keyboard is in a text field of that area that
  holds unsent text, or on a control there that the move would take off screen, or while a
  pointer button is down, the card waits: it is brought up once that is over. Away from its end,
  the area offers **Jump to latest** in its bottom right corner. A page that was at its end when it
  was hidden comes back at its new end; otherwise it comes back where it was. (v1.34) It may also be on the first child of the
  page's `split`: that pane follows its end. A value that isn't a boolean, or the prop on any
  other node or slot, is `ui.prop`. So a module sends it on the root only to `hub` 1.10 or
  later (an older hub ignores it and opens the page at the top) and on a pane only to `hub`
  1.11.
- **`asks` (v1.55, #2076)** on a `column` that is a direct child of a `follow_end` area (the
  root of a `page` panel's tree, or the first pane of its `split`): the mark of a card that asks,
  such as an approval. The hub reads it by the `hub` the module's manifest declares (§4.1; the
  manifest the hub holds, not `initialize.hub`). For a module that declares `hub = "1.19"` or
  later, a `column` there is a card only with `asks: true`; without it, or with `false`, it is not
  a card whatever its layout, and the page keeps following its end past it. The card's buttons may
  sit at any depth in it (no `row` of its own is needed). It gets the whole card rule above: shown
  from its start once, at the edge, waiting for typing, focus or a pointer button, and the area
  follows its end again when the card is gone. For a module that declares `hub` 1.18 or older, or
  whose manifest the hub does not hold, the layout rule stays exactly as before (a `column` with a
  `row` of `button`s of its own) and `asks` is ignored, so such a module behaves the same on a
  1.18 and a 1.19 hub. A value that isn't a boolean on a `column` is `ui.prop`, for every module;
  on a `column` anywhere but directly in a `follow_end` area `asks` makes no card, but the type
  check still applies (a non-boolean `asks` on any `column` is `ui.prop`); on any other node it is
  ignored. `asks` only changes where the page scrolls and the edge: it never moves the keyboard
  focus, changes the Tab order (the tree's order) or adds an announcement (`focus_on_show` does
  that, v1.54), and it grants, answers and routes nothing: a press is the same `ui.event` in a
  card or not. A module that relies on it declares `hub = "1.19"`; that manifest on an older hub
  lists as needing a newer one (§4.1, §7.8).
- **`split` (v1.34)** lays a page out in two panes that fill it and scroll on their own, with a
  handle between them. It has exactly two children and is the root of a `page` panel's tree or the
  root's only child; anywhere else, or with another number of children, it is `ui.prop`. Props:
  `ratio` (a number from 0.2 to 0.8, default 0.6: the first pane's share), `name` (the handle's
  accessible name, default "Resize side panes") and `hide` (up to 30 characters of words, default
  "side panes": the hub draws its own button, "Hide <words>" or "Show <words>", which hides or
  shows the second pane). The handle is dragged, or moved 5% by the left and right arrow keys
  while it has the focus; beside the second pane the first is never under 420 layout pixels
  wide. A page narrower than 720 shows one pane at a time, with a switch whose words are each
  child's `title` (or `label`). The share, whether the second pane is hidden, the pane on screen
  while narrow and where each pane is scrolled are view state (§5.6) by node id. A node an
  `opens` names puts its pane on screen. The hub's **Keys** and **Settings** sections (§4.7) follow
  the second pane. A hub below 1.11 does not know `split` (it draws "needs a newer Hideout", or
  refuses the whole page when a pane holds `follow_end`), so a module sends `split` only to `hub`
  1.11.
- **`diff` (v1.34)** shows lines of a change, in the monospace face, one row each. `lines` is a
  list of `[kind, text]` with `kind` one of `add`, `del`, `same` and `gap`; `start`, optional, is
  `[old, new]`, the line numbers of the first line in the old and new file, from which the hub
  words a header ("lines 41 to 48") over the lines before the first `gap`; `name`, optional, is
  the node's accessible name ("Changes to list.py"). Added and removed lines have a `+` or `−`
  in front, so that colour never stands alone, their text is at 4.5:1 or better on their fill,
  and a screen reader hears "added: …", "removed: …" or "unchanged: …". A `gap` with empty text
  draws "…". The text is untrusted: a tab draws as four spaces, control, format and bidi
  characters and spaces other than the plain one draw as visible escapes (`⟨U+202E⟩`), and a line
  over 400 characters is cut with "…". Another shape is `ui.prop`; over 400 lines, or more text
  in them together than the node text cap (§5.5), is `ui.limits`. A hub below 1.11 draws "needs
  a newer Hideout", so a module sends `diff` only to `hub` 1.11.
- **`pick` (v1.34)** on `button`, in a `page` panel only: `"folder"`. The user's own press opens
  the hub's folder dialog, owned by the hub's window, titled `pick_title` when given (up to 60
  characters of words). A folder chosen there is sent as `ui.event` with `kind = "picked"` and
  its full path as the value; closing the dialog sends nothing. No `click` event is sent, and no
  message from a module opens the dialog. Another value, another slot or a `pick_title` of
  another shape is `ui.prop`. A hub below 1.11 ignores the prop (the button then sends
  `ui.event`), so a module sends it only to `hub` 1.11 or also answers that click.
- **`report` (v1.34)** on `tabs`: `true` has the hub tell the module which tab is on screen: a
  `ui.event` with `kind = "tab"` and the child's id as the value when the user picks another tab,
  and once each time the panel comes into sight (`ui.visibility`, `visible`) with the tabs drawn.
  When the pane of a `split` that holds them goes off screen while the panel stays in sight (hidden,
  or the narrow switch moves to the other pane), the value is empty (`""`), once; the tab is told
  again when the pane comes back.
  Not a boolean: `ui.prop`. An older hub ignores it.
- **`keys` (v1.35)** on `tabs`: `true` gives the first nine children **Alt+1** to **Alt+9**
  while the focus is anywhere in that panel's page, a text field in it included, or nowhere. The
  key shows that child, moves the focus to the first control in it (to nothing, when it has none)
  and scrolls to it; each tab's tooltip names its key. Only Alt with a digit counts: with Ctrl
  (AltGr too) or Shift the key is not the page's, and **Ctrl+1** to **Ctrl+9** stay the hub's.
  The keys do nothing while a dialog, menu or list of the hub is open, or while the focus is
  outside the page. A `report` `tabs` sends its `tab` event as for a click. At most one per
  panel; a second one, or a value that isn't a boolean, is `ui.prop`. An older hub ignores it.
- **`activity` (v1.46)** on a `text_input`: `true` or `false`, default `false`. With `true` the hub
  tells the owning app, with `ui.activity {panel, node, kind}` (§5.3), when the field gains the
  keyboard focus (`focus`) and when its text changes (`typing`), so the app can get ready for a
  message before it is sent. Nothing else about the field changes. **What must hold:** `activity`
  is a boolean on a `text_input`, else `ui.prop` (a string, a number, `null` or a list is refused
  in a registration; leave the prop out for `false`, and in a `ui.patch` a `null` removes it), and
  `true` on a `secret` field is `ui.prop`. A `ui.patch` that sets it is checked the same, as the
  whole tree is, at the root and nested; a bad one is refused and the tree keeps its old value (a
  patch held back for the rate is checked when applied and, if bad, dropped with a line in
  Hideout's log); a node of another type ignores it. The notification never carries text or its
  length, is sent at most once per field in 5 seconds and only while the panel is on screen (see the
  1.46 changelog entry). A hub of contract 1.45 or older ignores the prop and never sends
  `ui.activity`, so an app MUST NOT rely on it (see the 1.46 changelog entry).
- **`home` (v1.34)** on a `text_input`, at most one per panel: **Esc** with the focus in the page,
  but not in a text field, moves the focus to this field. **Esc** that closes an open menu or list
  does only that. Not a boolean, or a second field with `true`, is `ui.prop`. An older hub
  ignores it.

### 5.3 Updates, input and assets

- (v1.46) `ui.activity {panel, node, kind}` (notification, H → M): a `text_input` marked
  `activity: true` (§5.2) gained the keyboard focus (`kind = "focus"`) or its text changed
  (`kind = "typing"`). It carries no text and no length, goes only to the owning app, at most one
  per field in 5 seconds, and only while the panel is on screen. Text the app itself patched, and
  text the hub puts back after a refused send, are not typing. The app learns only that the field
  is in use, at 5 second resolution.
- `ui.patch {panel, ops}` changes nodes in place. At most ~20 per second per panel; the hub
  coalesces beyond that. Patches carry state; anything that moves uses a stream.
- (v1.5, written down) A `set` op merges its `props` into the node: each named prop is replaced,
  and a prop set to `null` is removed; props it doesn't name stay. On a streamed `text` or
  `markdown` node, setting `text` replaces everything shown, the appended text included; the
  stream keeps appending after it (§5.4).
- `ui.event {panel, node, kind, value}` goes to the owning module only, checked like any call.
  An error result means "refused": the hub reverts optimistic input and shows `data.reason`.
- (v1.32) The `submit` of a field with `send` (§5.2) that is refused gets its text back: the hub
  puts it in the field again, above anything typed since, with the caret at the end. So does one
  still unanswered when the module goes away or registers as a new instance. A module that takes
  the message answers `ui.event` with a result. (v1.35) A field of one line gets the refused text
  in front of anything typed since, with a space between them.
- (v1.31) A `slider` with `commit: "release"` sends one `change` when the pointer lets go, none
  while it is dragged, and one for each keyboard or assistive step. Escape during a drag does not
  cancel it: the value under the pointer is sent.
- (v1.29) After a press of a `launch` button the hub sends the module `ui.event` with the
  button's `panel` and `node`: `kind = "launched"`, `value = null`, or
  `kind = "launch-failed"`, `value` a line of at most 64 bytes saying what to do next.
- (v1.34) A folder chosen with a `pick` button comes as `ui.event` with the button's `panel` and
  `node`, `kind = "picked"` and `value` the full path (§5.2). It is a path on the user's disk, so
  neither side logs it. A `tabs` node with `report` sends `kind = "tab"`, `value` the id of the
  child on screen. (v1.35) When an `opens` or **Alt+N** changes the tab, the event follows at the
  next draw; of nested `tabs`, the outer one's comes first.
- `ui.asset.put {hash, mime, data}` uploads an image once, keyed by SHA-256, at most 256 KiB.
  Nodes refer to it by hash. (v1.7) The hub's panel host answers it: the router passes the call
  on and sends its answer back, `{}` once stored, or error -32602 with `data.id` `ui.limits`
  and `data.reason` (not an image, not 64 hex digits, over 256 KiB, bad base64). Params of the
  wrong shape are -32602 from the router; no answer within 30 s is error 4. The whole message
  is still at most 256 KiB (§8.1), so an asset sent over the pipe is at most about 190 KiB.

### 5.4 Live streams

Some nodes take a `stream` prop naming one of the module's channels (§8.4):

| Node | Stream carries |
|---|---|
| `canvas` | colours for shapes, by shape id |
| `image` | small frames |
| `text` | appended text (chat tokens) |
| `markdown` (v1.5) | appended markdown source (a reply as it is written); the hub redraws it |

- The hub opens the stream as a normal channel with the same grant. Frames never pass through the
  router.
- The stream runs only while the panel is visible and the window isn't minimised, at most 30
  frames a second. The hub closes the channel otherwise.
- (v1.3) The hub also tells the module, with `ui.visibility` (§5.9), so work that feeds no stream
  (polling a device, rendering previews) can stop too.
- The hub knows nothing of the domain: it colours shapes or appends text the module declared.
- Rule: a page that shows what your devices (or your AI) are doing stays in the hub.
- **Where (v1.5).** Streams are for `page` panels (and their pop-outs). A `tile` has none: its
  stream cap is 0 (§5.5); a tile that changes uses patches (a countdown at 1 a second is well
  under the patch rate).
- **"No new frames" (v1.5).** A channel has no keep-alive, so a still scene and a stalled stream
  look the same. A `canvas` or `image` stream node may say how long a gap is normal with
  `stale_after_ms` (a whole number of milliseconds above 0): when no frame arrives for longer,
  the hub dims the last frame and says when it was seen. Without it the hub never does. On `text`
  and `markdown` it is accepted and ignored (silence is normal for text). Not a whole number above
  0: `ui.prop`.
- **Text streams (v1.5).** Frames append (§8.4 kind 3); replacing or clearing is a patch of the
  node's `text` (§5.3), and the stream keeps appending after it. Appended text has its own cap
  (§5.5), past which the hub drops the oldest whole lines.
- **`rows` (v1.35)** on a streamed `text` or `markdown`: the height of its box in lines of its
  face (monospace with `mono`), a whole number from 6 to 60; without it the box is 240 layout
  pixels high at most. Another value, or `rows` on a `text` or `markdown` without a `stream`, is
  `ui.prop`. An older hub ignores it.
- **Hidden and back (v1.5).** The hub keeps a text node's text while the panel is hidden; what the
  module appended meanwhile never arrived. The hub sends `ui.visibility visible` (§5.9) before it
  opens the panel's streams again, and applies a patch the module sent before its answer to a
  stream's `channel.create` before that stream's first frame. So a module that appends while
  hidden SHOULD, on `visible`, patch the node's full text before it answers `channel.create`, then
  stream appends again. Text over the 16 KiB node cap: patch `text` to `""` and send it all as
  the first frames of the new stream (up to the stream text cap).
- **When the provider closes (v1.5).** A stream the provider closes while the panel stays visible
  and the module is `running` is reopened (a new `channel.create`) after 1, 2 and 4 s
  (`STREAM_REOPEN_S`). When the third reopen ends too, the node shows "Stopped updating" with
  Try again, which reopens once. A module restart, or the panel turning `visible` again, starts
  the count afresh. A stream refused or closed for `ui.limits`, or one whose grant fails, is not
  reopened. A patch that removes a node's stream (`stream` set to `null`, or the node removed or
  replaced) closes its channel cleanly: no state is shown and nothing is reopened; a patch that
  names another channel closes the old one and opens the new one.
- **Visibility is per panel (v1.5).** `visible` (§5.9) is the panel's. A stream node scrolled out
  of view, or a window covered by another, still streams; the hub may skip drawing it. A
  node-level rule may come in a later minor.
- **Screen reader (v1.5).** A streamed `image` MUST have a `label` (a non-empty string): its
  accessible name, which frames never change. Without one it is `ui.prop`. A canvas is named by
  its `label` too when it has one; its shapes by their text.
- **Reduced motion (informative, hub-only).** With the system's animation effects off the hub
  draws canvas and image streams at most 2 frames a second and shows a small "Live" dot on a live
  one (at that rate motion no longer says live); without reduced motion there is no mark. The
  module isn't told and sends frames as usual; the hub may read the channel less often. UX:
  [hideout-streams-ux.md](hideout-streams-ux.md).

### 5.5 Validation and the panel guard (UX5)

- `ui.register` and `ui.patch` MUST be validated: node count, depth, string length, canvas shape
  count and table rows each have a cap, published with the schema. (v1.4) The `tone`, `opens` and
  `action` props (§5.2) are checked the same way, on the tree after a patch too; so are (v1.5) the
  box sizes, `scaling`, `mono`, `stale_after_ms` and a streamed image's `label` (§5.2, §5.4). (v1.31)
  So are the `slider` and `color` props and `secret` (§5.2), (v1.32) `send`, (v1.34) `split`,
  `diff`, `pick`, `report` and `home`, and (v1.35) `rows` and `keys`. Over a cap: that panel is
  rejected (`ui.limits`), the others register.
- **`diff` caps (v1.34):** at most 400 lines in one node, and the text of its lines together at
  most the node text cap.
- **Caps (v1.1):** per panel, at most 2,000 nodes per tree, depth 32, 16 KiB (16,384 UTF-8 bytes)
  of text per node, 8 live streams, 4 MiB per stream frame and 60 frames a second per stream. A
  value at the cap passes; one over it is `ui.limits`. A stream over its count, frame size or rate
  is refused or closed with the same error (the hub still draws no more than 30 frames a second,
  §5.4).
- **Canvas and table caps (v1.8):** at most 1,000 shapes in one `canvas` (its children) and 10,000
  rows in one `table` (its `rows`), per node. Shapes count as nodes too, so the 2,000-node cap
  still holds for the panel. At the cap passes; one over is `ui.limits` for that panel.
- **Published (v1.8):** the page caps are the schema's `limits` (`nodes`, `depth`, `text_bytes`,
  `canvas_shapes`, `table_rows`, `streams`, `frame_bytes`, `frames_per_s`, `message_nesting`) and
  the tile caps its `tile_limits`. A reader takes the numbers from there; this section and the
  schema agree.
- **Refused or closed (v1.8):** the stream count is a tree cap: a 9th stream node makes that panel
  `ui.limits` at `ui.register` (the other panels register), or refuses that `ui.patch`, and no
  channel opens for it. Frame size and rate are checked on the channel: a frame over 4 MiB, or a
  61st frame inside one second, makes the hub close that channel. It logs `ui.limits` with the
  reason, the node shows "This preview sent more than Hideout shows and was stopped. It comes
  back when the app starts again." with Open log (a text node shows the line only), and the stream
  is not reopened (§5.4), not even when the panel turns `visible` again, until the module's next
  instance registers (a restart or a swap). The module is not told by message; its end of the
  channel closes. Nothing is counted as a crash.
- **Stream text cap (v1.5):** text a stream appends to one `text` or `markdown` node is capped
  separately at 1 MiB (1,048,576 UTF-8 bytes; `streams.text_bytes` in the schema). Past it the
  hub drops the oldest whole lines (up to and including a line feed) until the rest fits, and
  shows that earlier text was trimmed; a single line over the cap keeps its newest bytes, cut at a
  character boundary. Trimming is not an error. Text in the tree or set by a patch keeps the
  16 KiB per-node cap.
- **Tile caps (v1.4):** a `tile` panel's tree is the tile body only, at most 12 nodes, depth 3,
  64 UTF-8 bytes of text per string, one `button` and (v1.5) no stream; its other caps are the
  page caps. Over any of
  them that tile is `ui.limits` and the module's other panels register. The frame is hub-drawn and
  not counted. A tile body is meant to be one `value` (the glance, with a `tone`), at most one
  `label`, at most one `meter` and at most one `button`.
- **Message nesting (v1.1.1):** one wire message nests at most 128 brackets deep (arrays and
  objects together, strings ignored). A reader counts this on the raw text without recursion and
  refuses a deeper message whole with `ui.limits` before any recursive parser runs, so a hostile
  frame cannot overflow the stack. A panel tree at the depth cap (32) needs about 70 of the 128.
- Each panel draws in its own guarded scope. A panic greys that panel ("<Module>'s page couldn't
  be shown"), not the hub.
- The hub keeps a breadcrumb of the panel being drawn. Two hub restarts within a minute with the
  same breadcrumb start the hub with that module's panels **quarantined**, offering Start again
  or Go back to <previous version>.
- (v1.10) A module whose panels are quarantined is stopped and not started by anything (hub
  start, activation, a restart) until **Start again** (panels released, the module started
  with a fresh crash count) or **Go back** (the rollback, then the start). Its stop is not a
  crash; its state is `quarantined` (§7.8).

### 5.6 Live rebuild

- A new registration (a new instance after a swap or restart) replaces that module's panels in one
  step.
- The hub keeps each panel's view state by node id: scroll position, open sections, selected tab,
  text being typed. (v1.31) What is typed in a `secret` field is not view state: it is dropped
  (§5.2).
- A module that goes away greys its panels with its state (§7.8). It does not remove them.

### 5.7 Pop-outs and module windows

- **Pop-out:** any page can pop out into a hub viewport (same panel, same AUMID). It needs no
  module code, so it works for every language.
- **Module window:** only where free-form editing can't be expressed as panels: the keymap editor,
  the LED wizard, the calibrator, and the overlay (a topmost click-through layer, not a page).
  These are the module's own windows and follow §2.5 (v1.6: the module keeps their placement;
  Keep on top is for pop-outs).

### 5.8 Vulpes in the hub (pick C)

- The Vulpes module (`thicket hub` today) is a Python process on the hub's pipe. It calls
  Thicket's core in process (broker, agents, chat, image, vault).
- It MUST NOT start the web server by itself. It starts on the user's press of Start web UI
  (this PC only) and is shared beyond this PC only by Thicket's own sharing choice.
- Its full UI is native panels, and each page can pop out: AI (tile and status), Chat, Images,
  Agents, Models, Schedules, Settings (design §4.3.1 has the node list per page).
- Chat tokens stream through a `text` stream, never patches.
- Chat draws from the panel cache first (§2.4), never waiting on Python's start-up.
- Exception until a `paint` node exists: "Change part" opens in the browser, marked as such.
- Safety stays in Thicket's core: the GPU lock, the under-18 rule and the privacy filter apply to
  every UI path.

### 5.9 Tabs (v1.3)

Open `page` panels show as tabs above the page area, like editor tabs in VS Code. The sidebar
stays the launcher; the tabs are what is open. UX, states and wording: [hideout-tabs-ux.md](hideout-tabs-ux.md).

- **Title and icon:** a tab shows the panel's `title` and `icon` from `ui.register` (§5.1). No
  new field. Before the module answers, the hub draws them from the cache (§2.4).
- **Badge:** `ui.badge {panel, badge, count?}` (notification, M → H) sets the tab's badge:
  - `none`: no badge (the default);
  - `attention`: a dot, "something new wants a look";
  - `dirty`: unsaved work. Closing the tab, Close page, or Quit Hideout asks first (§2.5).
    (v1.6; was: closing its pop-out too) Closing a pop-out docks the page back and never asks;
  - `count` with `count` ≥ 1: a number; the hub shows `99+` above 99.
  A new `ui.register` from a new instance resets the badge to `none`. A badge for a panel the
  module didn't register, or for a slot other than `page`, is ignored and logged. Badges follow the
  patch rate (§5.3). The hub may also show the badge on the panel's sidebar entry.
- **Visibility:** `ui.visibility {panel, state}` (notification, H → M), sent after `ui.register`
  and then only on change:
  - `visible`: on screen (the active tab, or a pop-out that isn't minimised). (v1.6) A pop-out
    on screen stays `visible` while the hub's main window is in the tray;
  - `hidden`: still open but not on screen (a background tab, a minimised window, (v1.6) a tab
    or placeholder of the hub's main window while that window is in the tray; was: "the hub
    hidden in the tray"). The hub has closed the panel's streams (§5.4) and keeps what they drew (v1.5:
    the last frame, a text node's text). On the way back the hub sends `visible` before it opens
    the streams again;
  - `closed`: the user closed the page: its tab, or (v1.6) Close page in its pop-out. Closing a
    pop-out (×) docks the page back and is never `closed` (§2.5). The module SHOULD stop work for
    that panel. It keeps running; the panel stays registered and opens again from the sidebar.
  (v1.6) Through a pop-out: popping out sends nothing new if the page was the active tab (it
  stays `visible`), else `visible`; minimising it `hidden`; docking back `visible` if it lands as
  the active tab of a shown main window, else `hidden`.
  A module needs no answer and MAY ignore both messages.
- **Tiles (v1.4).** `ui.visibility` is sent for `tile` panels too: `visible` while the tray panel
  is open (and the tile isn't hidden by the user), `hidden` otherwise. A tile is never `closed`.
  A module that patches a tile on a timer (a countdown) SHOULD stop while its tile is `hidden`.
  `ui.badge` stays page-only.
- **Hub-owned, not in the contract:** tab order, the active tab and which tabs to restore after
  a restart live in the hub's own files (§2.3). (v1.6) Pop-out placement is hub-owned too, but its
  file shape is written down (`[windows]`, §2.5) so the hub's readers agree; no module reads it. A module can't open, close
  or reorder tabs; it can ask for attention with a badge or `hub.notify`. (v1.33) A child page
  (§5.10) is opened by the user; the app only answers for it.
- **States:** a tab shows its module's state (§7.8) from `module.<id>.state`: a spinner for
  `starting`, `updating` and `restarting`, a warning mark for `crash-stopped`, `install-failed`,
  `needs-hub` and `quarantined`, greyed for `off`. The panel's header has the reason and the ways
  out. A removed module's tabs close.

### 5.10 Child pages (v1.33)

An app may give one of its `page` panels a list: titled groups of rows, each with a title and
perhaps a mark. A row opens as a page of its own, a **child page**. The hub gives no meaning to a
row: it is a title, a mark and words from the app. Every word is untrusted plain text.

- **`ui.children {panel, new?, groups, more?}`** (M → H, notification) is the list under the page
  panel `panel`; it replaces the list before it. `groups` is at most 32 of `{id, title, note?,
  rows}`, and `rows` at most 500 over all groups, of `{id, title, mark?, said?}`. Ids are 1 to 64
  of `a-z`, `0-9` and `-`; group ids are unique in the list and row ids in their group (one row
  may be in two groups). `title` is at most 60 characters, `said` 40, `note` 120, `new` and `more`
  40; the hub cleans control, format and bidi characters (as for tray items, §5.1) and cuts what is
  longer. A title with nothing left is `ui.prop`. `mark` is `none` (the default), `running`,
  `attention` or `ok`; a mark other than `none` without `said`, the words that say it, is
  `ui.prop`, so that a mark never stands on its colour alone. The hub draws `said` under the title
  of every row that has one, marked or not (a row with no mark may carry a note of its own), and
  the row's accessible name is `title, said`. `new` is the words of a button for a
  new child, `more` the words of a last row that asks for more; absent: no button, no row. A list
  over a count is `ui.limits`. A list that fails a check, or names a panel that is not one of the
  app's registered pages, is dropped whole and logged; the list before it stays. A module
  SHOULD send no more than the patch rate (§5.3). While the app is away the hub draws the last
  list without marks: a marked row loses its `said` with its mark (it says what is going on, and
  may be stale), and a row with no mark keeps its note.
- **A child page** is the page panel `<panel>.<child id>`. Item ids have no `.`, so it never
  collides with a declared panel. Everything per panel applies to it unchanged: `ui.patch`,
  `ui.event`, `ui.visibility`, `ui.badge`, streams, view state, pop-out and `[windows]` (§2.5).
  Its tree is checked as any page tree is, with the page caps (§5.5), each page on its own.
- (v1.34) A group may carry `new`, the words of a New button on that group's header (at most 40
  characters, cleaned like the others). (v1.40) The button stands right of the group's title when
  both fit whole, and else at the end of the header, on its own line under the group's note.
- (v1.40) A page `button` with `new: true` and optionally `group` (§5.2) is the same New: the hub
  asks `ui.child.open {panel, new: true, group?, from?}` and nothing else. (v1.51) `from` is
  `{panel, node}`, the page the button is on and the button's id, sent for this button only.
- **`ui.child.open {panel, new?, group?, from?}`** (H → M, call) asks for a child page's tree: when the
  user opens a row, with `{panel: <parent>, new: true}` when the user presses the New button,
  (v1.34) with `group`, the group's id, too when it is a group's, and again for every open child
  page after the module registers as a new instance. The result is
  `{title, tree}`, and for `new` also `child`, the new child's id, whose page `<parent>.<child>`
  the hub then opens. The hub sends the page's `ui.visibility` after the answer. An error carries
  `data.reason`, at most 64 bytes that say what to do, shown on the page with the hub's **Try
  again**. With `data.id` `ui.gone` the thing is gone: (v1.38) its tabs close at once and are
  forgotten (see "Gone for good"; up to v1.37 the page showed `data.reason` with the hub's
  **Close tab**), and a patch to it is refused. For `new`, a reason is shown on the parent
  page and no page opens; (v1.51) when a page `new` button was pressed on another page, a child
  page, it is shown there too. (v1.51) `from`, with `new: true` only, is `{panel, node}` and is
  sent for the press of a page `new` button only (§5.2): `panel` is the page the button is on,
  `node` its id. Both are the hub's own ids, opaque to the hub: it never carries or reads a path,
  and the app finds anything else it needs, such as a folder, in its own state at the press. An
  app that does not know `from` ignores it.
- **`ui.child.set {panel, title?, tree}`** (M → H, notification) replaces the tree, and the title
  if given, of one open child page. View state stays by node id (§5.6). For a page that is not
  open and answered, or a tree that breaks the contract, it is ignored and logged.
- **Registration.** `ui.register` doesn't list child pages and doesn't drop the open ones of the
  same instance. A patch to a child page that is not open and answered is `ui.undeclared`.
- **Closing.** On `closed` the hub drops the page's tree and ends its streams. It keeps the view
  state (scroll, typed text) of the last 20 child pages closed, in memory, so that one opened
  again is where it was.
- **Caps.** At most 32 child pages of one app are open at once. Opening one more closes the page
  least recently shown, never one whose badge is `dirty`; when all are, nothing opens and the
  parent page says why.
- **A row's action (v1.38).** A row may carry `action {label, ask, confirm}`: its one action
  that ends the row's thing for good, such as Delete. `label` is the words of the row's button
  and `confirm` of the confirm's button that does it, at most 40 characters each; `ask` is the
  confirm's question, at most 240 bytes. All three are cleaned like the others and cut (`ask` on
  a character, ending in "…"); one with nothing left is `ui.prop`. The hub draws the button, a
  trash can, on the row while the row is hovered or has the keyboard focus; its name and its
  hover words are "`<label>` `<row title>`". Pressing it opens the hub's own confirm under the
  row: `ask`, the hub's **Cancel**, which has the focus, and `confirm`. Cancel and Escape close
  it and send nothing, and the focus goes back to the row; only `confirm` sends
  **`ui.child.action {panel}`** (H → M, call), `panel` the child page `<parent>.<child>`, once
  while one is in flight, and the focus moves to the next row. The answer `{}` says the thing is
  gone: the hub closes the child page and its tab, open or not yet shown, drops its kept view
  state, and takes the row off the list it shows until the app's next `ui.children`, which
  SHOULD follow without it. An error carries `data.reason`, at most 64 bytes that say what to
  do, shown on the parent page; without one the hub says "The app didn't do that. Try again."
  While the app is away nothing is sent and the parent page says to start it. The hub gives the
  action no other meaning and never sends it for a row without one.
- **Gone for good (v1.38).** **`ui.child.gone {panel}`** (M → H, notification), `panel` a child
  page `<parent>.<child>`, says the thing is gone however it went: deleted outside Hideout, or a
  wiped history (one per child). An app SHOULD send it for every child it knows was open or
  listed, and then a list without them. The hub, at once and with no click, closes every tab of
  that child, shown, restored and not yet shown, or popped out, without asking even when it was
  `dirty`; ends a confirm or call in flight for it; takes its row off the list shown; and forgets
  it, so Ctrl+Shift+T can't bring it back. A `ui.gone` answer to `ui.child.open` does the same
  (before v1.38 the page stayed with **Close tab**). A name that is no child page is ignored and
  logged.
- **Titles of children are not kept (v1.38).** The hub saves which tabs are open between runs,
  but never a child page's title: a restored child tab is named by its row in the app's list,
  else by the page it is under, until the app answers for it; the tab of a thing that is gone
  never shows its old title. A restored child tab that is not open yet is dropped unseen when
  the app sends a list with no `more` that doesn't hold its row.
- **Older hubs.** A hub of contract 1.32 or older (`hub` 1.9 or earlier) drops `ui.children` and
  `ui.child.set` and never sends `ui.child.open`, so a module keeps its page usable without the
  list there. A hub of contract 1.33 (`hub` 1.10) ignores `new` on a group. A hub of contract
  1.37 or older ignores a row's `action` and never sends `ui.child.action`, so a module keeps
  its own way to do it (a button on the child page) where it needs one.

## 6. Capabilities and permissions

### 6.1 Grammar

- One namespace; the hub checks every call. No provider prefix. (The pre-hub draft's
  `foxglove:`/`vulpes:` prefixes are dropped; readers MAY strip a known prefix from a legacy
  string.)
- **Kept from Foxglove API v1** (`crates/plugin-api/src/permission.rs`): `facts.read:<pattern>`,
  `facts.write:<pattern>` (never `device.*` or `*`), `devices.read`, `lighting.write`,
  `lighting.lease`, `behaviors.invoke`, `screens.write`, `art.write`, `key.events`, `hid.raw`,
  `profiles.write`, `focus.write`, `net`, `net.connect:<host>:<port|*>`,
  `net.listen:udp|tcp:127.0.0.1:<port>`, `files`, `audio.inputs.read`, `audio.inputs.mute`,
  `secrets`, `app.windows`, `wallpaper.control`, `apps.watch:<name>.exe`.
- **(v1.39)** `local.service:<id>`: have the hub start the app's `[[local_service]]` `<id>`
  (§4.12, §8.13). The user allows it with the app, as any permission; with the containment
  setting it is marked as something an app running as an ordinary program can do on its own.
  A program outside Hideout is never served it.
- **New:**

| Permission | Lets the holder |
|---|---|
| `provide:<method pattern>` | register as provider of those methods (only if the catalog allows it, §6.3) |
| `channel.open:<module>/<channel>` | open that channel |
| `channel.offer:<channel>` | offer that channel |
| `device.hid:<usage or catalog class>` | open that class of HID devices |
| `gpu.status` | read the GPU broker's state |
| `gpu.request:<class>` | be a GPU tenant of `chat`, `image` or `any` |
| `ai.ask:<agent>` | ask a Vulpes agent (`*` for any) |
| `image.generate` | start an image job |
| `secrets.ref:<scheme>` | pass secret references for Vulpes's vault; never values. Listed with no switch: the hub serves nothing for it. Allow records it as not allowed, whoever asks (#1586); an "allowed" saved before stays. A hub that starts serving it must ask again; an earlier answer does not count. |
| `net.connect:<host>:<port>`, `net.listen:<udp\|tcp>:127.0.0.1:<port>` | one exact host and one fixed non-zero port (no wildcard host, no `*` or `0` port), while the app runs as an ordinary program by its setting and grants and no network answer was ever saved for the app (#2062): no box in the dialog, no "I understand". It says "Uses the network. Hideout doesn't limit a program's own network use. Allow also lets it connect here through Hideout; you can turn that off later in Apps." Allow records it as allowed and counts it in "Allow N"; it has its switch in Apps afterwards. "Allow none" is offered only when no such row is shown. Any saved network decline or allow (a decline is kept across an update that no longer asks for it) keeps the box of every network item of the app; a saved decline is never deleted or migrated. Bare `net` and wide asks always have their box. |
| `hub.notify` | send a notification through the hub |
| `ui.window` | open its own top-level window. Listed with no switch: the hub serves nothing for it. Allow still records an answer. A hub that starts serving it must ask again; an earlier answer does not count. |
| `modules.manage` | install, enable, disable, reload modules (§6.6) |

- A `net.connect:` host is at most 253 characters, each label (the part between dots) at most
  63; a longer one is `permission.argument`.
- Unknown body: `permission.unknown`. Bad argument: `permission.argument`.
- **Sensitive** (red in the dialog): `key.events`, `hid.raw`, `net`, `ai.ask:*`, `secrets.ref:*`,
  and any channel of risk class `keys` (§6.2).
- **Giving a listed item a switch** (`ui.window`, `secrets.ref:*`): the build that does it MUST
  ignore once, for that item, a saved "allowed", a saved "off", a remembered choice
  (`last_choice`) and any outside program's answer, and MUST mark that it did, so it asks only
  once. The item then waits for the user's OK (the row reads "Waits for your OK", the command says
  "waiting"), is never pre-checked or marked "Allowed before", and the app holds nothing until
  Allow. Hideout changed, not the app, so no text says an update asks for more or "Since its
  update": the header has its own title ("{name} has 1 thing waiting for your OK", or
  "{n} things") and body ("Hideout can now turn this on or off, so it asks you again.", "these"
  for several), and the dialog its own reason. `crates/hideout-registry/tests/no_switch_guard.rs`
  fails for an item that gets a switch without this.

### 6.2 Channels say what they give (UX7)

- Each offered channel has a catalog entry with a **plain-language capability line** and a
  **risk class**: `normal`, `sensitive` or `keys`.
- The permission dialog, the Apps page and `hideout modules permissions <id>` MUST say what the stream
  carries, never the channel name alone. A `channel.open` item is in one of four states (#1634):

  | State | Said under the item | Sensitive |
  |---|---|---|
  | `normal` | "It carries: <capability line>" | no |
  | `sensitive` | "Sensitive. It carries: <capability line>" | yes |
  | `keys` | "Sensitive. It carries: <capability line>" | yes |
  | `unknown` | "Sensitive. Unknown data from <app>. Hideout can't say what this stream carries." | yes |

- A stream is `unknown` when no catalog entry vouches for it, when its risk class is missing or
  is not one of the three words, or when nothing is left of its capability line after cleaning.
  The line is cleaned like an app's name and cut at 160 characters; a `normal` line that had to
  be cut is shown as `sensitive`. `<app>` is the providing app's installed name, cleaned and cut,
  else "another app".
- A catalog entry vouches for an installed provider only when it is in the accepted catalog of
  the source and trust anchor that provider was installed from, lists its version with exactly
  the files recorded at that install, and that version isn't revoked. The router takes a
  channel's class from the same lookup.
- A list that has a `channel.open` item covers each one's class and said line in its list code,
  so an Allow for a list shown before either changed is refused (`permission.list_changed`). A
  list without one has the code it had before.
- A channel that carries key presses (the link's events feed, and any bridge that forwards it,
  such as the Wallpaper Engine feed) is class `keys`: the same class as `key.events`.

### 6.3 Providers are fixed by the catalog

- The catalog entry of a module lists the method patterns it may `provide`. The hub refuses any
  other registration: `module.register` lists it under `rejected` with `permission.provider`.
- A third-party or private module MUST NOT provide a method area a first-party catalog assigns
  (`lighting.*`, `screens.*`, `art.*`, `gpu.*` …), so it can't capture other modules' calls.
  (#1156) Every area of Foxglove's v1 method table is reserved this way (`lights.*`, `overlay.*`,
  `tray.*`, `health.*`, `scenes.*`, `pc_lighting.*`, `wallpaper-engine.*`, `key.*`, `secrets.*`
  as well), as methods and as facts; a test derives the list from the table. Temporary
  exception (#1155 replaces it with an explicit user grant): the adopted module `foxglove`
  keeps the 11 v1 methods it serves today, each exact name, only with its manifest declaring it
  and the user's `provide:` naming that method exactly (a wildcard grant does not carry it);
  the id alone grants nothing.
  (P9) The routes the legacy module holds give way to a module that may provide the same
  method: its `module.register` takes the method over, the legacy module's route for it is
  removed and `module.<id>.provides` (§7.8) is republished for both, so there is one writer.

  (#1155-B) The user's keyboard grant: the adopted module `foxglove` also provides the areas
  `devices.*`, `lighting.*`, `art.*`, `screens.*`, `behaviors.*`, `profiles.*` and `focus.*`
  while a per-install record in `inventory.json` (`modules.foxglove.keyboard`: `state`, the
  canonical full `path` of `run[0]`, its `sha256`, `at`) is `on` and the connection's verified
  program image (the one the launch check of §7.5 just verified: pid, path, SHA-256) is exactly
  that path and hash; with two live instances every one must match, checked again when a
  connection of the module registers or becomes ready. The hub writes state `on` only for the
  user's Allow, never on upgrade, autostart or restart, but this is not enforceable against a
  process of the same user that edits `inventory.json` itself. So the router treats a change of
  that file as narrowing only: a grant that is `on` in the router stays `on` only while the
  file names the same path and hash and otherwise drops (to `void` or `off`); a grant the router
  does not hold `on` never becomes `on` from the file. It widens only from the user's Allow in
  this hub, or when the hub starts and loads the file (a restart carries an existing grant
  over). A changed path or hash voids it: at launch the supervisor writes state `void` (and the
  hash is cleared); at `initialize` and `module.register` the router only refuses (nothing is
  written there). Putting the old file back does not revive it, only Allow records a new one. A
  path on the network (UNC) is never granted. A taken-back instance (found running at the hub's
  start) has no verified identity and gets the grant at its next restart. Foxglove updates ask again (one
  click) until a signed catalog entry exists. Turn off (state `off`, path and hash cleared) acts
  at once and fails safe: the router drops the grant first, then the file is written, and a
  failed write is reported without undoing it. The routes are dropped, leases handed out through them end with `lease.closed`
  (`revoked`), and Foxglove keeps running with its own window, tiles, page, facts and the 11
  methods above. The areas must be declared in the manifest; a method whose name contains
  `reset`, `bootloader`, `flash`, `erase`, `dfu` or `bond` (case and separators ignored, so
  `factoryReset` and `clearBonds` count; `preset` and `respond` do not) is never provided through the grant (refused at
  `module.register`, answered -32601 at `route`); a catalog or root assignment still wins; no
  other adopted module gets them. `FIRST_PARTY_AREAS` is unchanged for adopted modules in
  general. The grant is off by default, and a decline (`[modules.foxglove] keyboard =
  "declined"` in `hideout.toml`, a hub preference, not a grant) is never asked again by itself.
  The record is user-writable machine state: a process running as the same user can edit it;
  what holds is the live check of the verified image, and the program file is held open
  write-locked (no overwrite, rename or delete) from its hash until the instance ends. The
  supervisor pins the program of every module it starts, not only this one, so an update that
  would overwrite a running program fails as it already does (§7.2).
  Open items (#1155-B): (a) a catalog entry for the legacy module (Hideout root and catalog keys,
  #90 row D) is the long-term path; the grant is then migrated silently (§6.4: existing grants
  carry over) and the row goes away. (b) Name the exact answer a caller gets when nothing
  provides a reserved area (today: -32601 "method not found" from `route`; error 2 when a
  provider is down), so `foxglove-cli status` can say "Foxglove isn't sharing your keyboard in
  Hideout". (c) A panel button needs an `a11y_label` (accessible name different from the label;
  P8's "Open Foxglove settings, Lights page"). (d) `wallpaper-engine.*` through the router needs
  string lease ids and a `lease.closed` the provider can see. (v1.14, #1229) The hub's half is
  done (§8.5: lease ids, only the holder names a lease, `lease.closed` on disconnect, release,
  revoke and provider restart). Foxglove's own `wallpaper-engine.*` still numbers its leases and
  keeps them per pipe connection, which every routed caller shares, so it stays standalone-only
  and out of this grant until Foxglove serves it with string ids and handles `lease.closed`
  (#1120).
- (#1118) An `adopted` module has no catalog entry; registering it is the user's act (§7.4). It
  may provide only the `method:` patterns of its registered manifest that its `provide:` grant
  covers, and never a first-party area (the list above) except `gpu.*` (Thicket's hub is the GPU
  broker, §8.9), and never an area any root-signed catalog assigns to another module (§13.6),
  installed or not, whatever id the adopted module carries (§6.5). One check serves
  `module.register`, routing and a registry reload: a reload drops an adopted route the catalog
  now assigns elsewhere. A call waiting for a started module is forwarded only once a registered
  route points at it, else it ends with error 2. While the provider is down, calls to its
  allowed methods answer 2 (or wait for activation by `call`), not -32601. A caller module (or
  tool) may have 64 calls waiting at once, checked before any module is started; more answer
  error 3. (#1156) A caller may also have 4 calls forwarded to a provider and not yet
  answered, and all callers together 12 at one provider; a call over either answers error 3 and
  is not forwarded (a `*.release` is exempt). A call counts until the provider answers it or its
  deadline passes, even when the caller has disconnected meanwhile, so reconnecting buys no
  room. Calls held for a starting module count the same once it is ready (the extras answer
  error 3). A forwarded call's params MAY carry `_deadline_ms` (a reserved, optional key), the
  time left before the hub fails it with error 4; a provider SHOULD drop a call it has not
  started by then and MUST ignore the key otherwise. Conformance transcripts ignore it.
- (#1118) Only one adopted module may provide an area: if two adopted modules both declare an
  area and hold its `provide:` grant, neither gets it (no id or start order decides), a route
  already held is dropped, and the registry refuses a second adopted `provide:` grant that
  overlaps one already granted (`permission.provider`).
- (#1534) A change of grants is applied to every provider, adopted or not. A route its module's
  `provide:` no longer covers is dropped, `module.<id>.provides` follows, and the leases handed
  out through it end with `lease.closed {reason: "revoked"}`, including one the provider returns
  afterwards for a call already under way. A new call to a method whose provider is not allowed
  it answers 5, "Not allowed in Hideout yet", and starts or queues nothing. When the user allows
  it again, a module that is connected and ready gets the route back without registering again
  (an instance that is not the program the Allow is for gets it at its next start). A provider
  that registers again without a method, and may still provide it, keeps its leases.
- (#1534) **Saved secrets need `secrets`.** The hub answers an app's `secrets.get` and
  `secrets.set` only while the app holds `secrets`: not while it waits for the user's Allow,
  after Not now, after Turn off, or once the install record no longer lists it. Otherwise both
  answer 5, "Not allowed in Hideout yet. The user can allow it there.", before the name is
  looked at, and nothing is read, written or removed. Saved values are kept, and the user's own
  Save and Remove in the app's settings work either way; the settings say that Hideout doesn't
  give the app what is saved, and, while a running instance connected without it, to turn
  the app off and on again. This is what the hub answers, not what an app that runs as an
  ordinary program can do on its own: for such an app the permission is marked as not limited
  (#1529), and as not checked while Hideout couldn't check how it runs (#1534, §7.9). A value an app read earlier stays with that running instance. An Allow reaches a
  running instance under the rule for a wider grant (v1.22), a bridged one (§8.2) included
  (#1558): an instance whose program the hub can't check against the one the Allow is for reads
  from its next start.

### 6.4 Approval

- An Allow or Not now on a record whose grants are void first moves those grants back to waiting,
  so the dialog always shows everything it binds.
- Apps in the `apps` folder next to hideout.exe are shown on the Found card and asked at Add; nothing is granted
  without the user's Allow.
- Catalog, private and sideloaded modules show the permission dialog at enable.
- An update that adds permissions keeps the old version running and shows "Update waiting for
  you" (§7.8). Never a modal at sign-in.
- Outside tools ask in `initialize`. (#1142) Until the user reviews a tool, the
  hub grants it only the free set, which is read-only device and PC state
  (`devices.read`, `gpu.status`, and the fact reads in the hub's free list, `mic.state` and (v1.41) `hub.gaming` among them),
  and leaves everything else out. Each permission has a class for a tool: free, ask (the user may allow it in the
  tool dialog below; until then it is refused in words that say what to do next) or never (key-level
  permissions, `secrets`, network, files, `apps.watch:`, the app facts (every `facts.read` pattern
  inside `apps.*`), `facts.read:hub.gaming.games` (#2022), wildcard agents and keys-class or unknown-class
  channels; only an app can hold these). The channel's class comes from the catalog, never from
  the tool. A tool's own name never grants anything: a name that says it is an MCP client only
  narrows what it may get. The name is only text to show, untrusted, cleaned and cut. What the
  hub remembers it allowed is tied to the program: the image file of the connecting process
  (its canonical path and the SHA-256 of the file), taken from a process handle the hub opens
  when the connection is accepted (the file is read and hashed at the first line), so a reused process id cannot pass for another program. The
  same name from another file, or the same path with other bytes, inherits nothing. When the
  program cannot be told, or is a script runner (a data list of image names such as an
  interpreter or shell, `TOOL_SCRIPT_RUNNERS`, whose list holds `autohotkey` as its only
  name prefix; `python3` and `python3.13t` match through the rule that drops trailing
  digits and dots, and a version letter such as `t` or `d`; `python_d` and `pwsh-preview` are
  listed), nothing is remembered: each connection is
  decided afresh. The same holds for a peer that runs contained in an AppContainer: it is
  never remembered. A low-integrity peer never gets this far: it is refused when it is admitted. A lab hub (§8.2) keeps the older rule, which grants every
  non-sensitive permission, and says so once at start. Only this user's own processes reach
  the pipes (not remote clients, not low-integrity ones).
  What the dialog and `tools.json` hold against: a program that only speaks the pipe protocol
  cannot allow itself anything. A program running as the same user can edit `tools.json` or
  operate the hub window, and Hideout does not defend against that.
- (S1) **The outside-tool dialog.** A tool that asks for more than the free set is queued
  (at most 5, one per program file, newest first). The Apps page shows a header line, "A program
  outside Hideout asks for {n} permission{s}", with the body "It calls itself “{name}”.
  Nothing is allowed until you review it." and the buttons Review… and Not now. A tool that
  gives no name (empty, spaces or hidden characters only) is never shown as "An app": the body
  is "It gives no name. Nothing is allowed until you review it." The header
  never opens a dialog by itself; only Review… does. The dialog is hub-drawn (never by a
  module panel) and titled "Allow a program outside Hideout?". It says "It calls itself
  “{name}”. Hideout can't confirm that name.", "Program file: {file}" (or "not known"),
  and "It asks to:" with one line per item. With no name the first line is "It gives no name,
  so check the program file below." The file line drops hidden characters (controls, direction
  marks, zero-width); a path over 160 characters shows its first 40, "…" and its last 110.
  A tool must list a permission in `initialize` to ever be offered it. The footer is "Hideout remembers your answer for
  this program file. If the file changes, it asks again.", or for a script runner "This program
  runs scripts, so Hideout asks again the next time it connects." The identity is the program
  that opened the connection, so other programs that start it can use what the user allows
  (the dialog says: "Other programs that start this one can use what you allow too."). Buttons: **Not
  now** (default, focused; Enter, Esc and closing answer it) and **Allow** (armed after 1 s).
  Not now has the focus when the dialog opens; Enter answers the focused button, Esc and
  closing always answer Not now. Before Allow is armed, Tab keeps the focus on Not now.
  Not now drops the ask. It asks again the next time the program connects.
  Allow stores the grants in `tools.json` (format `hideout-tools/1`) in the hub folder, bound
  to the program file's canonical path and SHA-256. At most 64 programs are kept. When a 65th
  is allowed, the program allowed longest ago is forgotten and asks again the next time it
  connects. Each record holds the time of the Allow (`allowed_at`, UTC, optional: a record
  written before the time was kept has none and still loads). The user forgets a program with
  Forget on the Apps page (below). Only a
  user's Allow (or the loaded record) is kept: a connection that got only the free set leaves
  no record. Every connection from that program file that is open now gets the allowed items
  it asked for in `initialize`. A v2 connection is told with `module.grants {added}`; a v1
  connection is not told, and its next call simply works. A tool only gets an item it listed
  in `initialize`. For a script runner the Allow reaches only the connection that asked. A
  path whose bytes change is voided and asks again, and so is an ask waiting for the old
  bytes. The name is cleaned and cut to 40 characters, always quoted. The dialog and
  `tools.json` protect against a program that only speaks the pipe protocol; a program running
  as the user can edit `tools.json` or operate the hub window, and Hideout does not defend
  against that.
- (#1470) **Programs outside Hideout, and Forget.** At the bottom of the Apps page the section
  "Programs outside Hideout" lists every kept program file, newest Allow first: the file name,
  "Program file: {file}" (the file line rules above), "{n} allowed", "Allowed in Hideout on
  {date}" (or "Allowed in Hideout, date not known", never a zero date), "It may:" with one line
  per kept item in the dialog's words, and one **Forget** button. A sensitive item says so in
  words, in the list and in the dialog: "• Sensitive: {does}", never by colour alone. With
  nothing kept the section is not drawn. A program that runs scripts is never listed.
  **Every answer the hub honours has a row.** The rows are what the router holds now, one per
  program file, so an Allow that could not be saved is listed too (its date not known) and
  can be forgotten; so is an answer with no item Hideout can word now (its app is gone), which
  reads "Hideout can't show what this program was allowed. Press Forget to remove it." A
  record in `tools.json` that the router does not hold is listed as "Not allowed now", so it
  can be removed. The 64 are counted in kept programs, listable or not; with 64 kept the page
  adds "Hideout keeps 64 programs. Allowing another one forgets the last one in this list."
  A file that was looked for and is not there says so. The page never reads or hashes a
  program. It looks only for a path on one of this PC's internal fixed drives, never follows
  a link on the way, and says "not here" only when Windows answers that the file does not
  exist; anything it can't tell shows nothing. The look runs off the window's thread and
  never while the router is held, once per reading of the list. The Apps page scrolls, and
  the row that takes the focus is scrolled into view. A key held down forgets one program:
  only a fresh press counts. Forget has no confirm: it only takes away. The router forgets
  first, then the record is written, as an app's Turn off. Every answer kept for that path
  goes. Every connection of that program file that is open now keeps only the free set, at
  once; the fact subscriptions and app watches that needed more end, and so do the leases it
  holds under what it lost (`lease.closed`, reason `revoked`). For each channel that file was
  handed under it, the provider is told to end it (`channel.closed`, §8.4), whether or not the
  program still has a connection to the hub. A v2 connection is told with `module.grants
  {added: [], ended}`; a v1 connection is not told. Calls already under way finish, but what
  they return is checked against what the connection holds then: no lease and no channel
  reaches a connection under what it lost. The program is asked about again the next time it connects,
  and an Allow then gives the open connections their items back. An ask that waits for the
  user stays. **The record never says more than the router.** `tools.json` is written from
  what the router holds, read while the record's lock is held, for an Allow, a voided file
  and a Forget alike, so a write that comes late cannot bring back a program the user forgot.
  A lock left behind by a writer that is gone does not block later saves. If the hub could
  not read `tools.json` at its start (it tries for about a second), it holds none of the
  records in that run and never writes the file from what it holds: an Allow, a voided file
  and a Forget then change only their own record, and the other programs' records stay. If the record
  cannot be written the row stays, marked "Not allowed now", and the page says "Hideout
  forgot {name} for now but couldn't save that. Press Forget again."; a second failure for
  the same program says "Hideout still couldn't save that. Quit Hideout and open it again,
  then press Forget." What the router took away is not given back. Forget is reached only
  from the hub's own page: no method on any pipe forgets a program, so neither a tool nor an
  app can call it. The section reads `tools.json` again only when the hub wrote it or the
  list of apps changed, never on a timer.
- (S1) **Words for a refused tool call.** R3 (ask-class, not yet reviewed): "Hideout hasn't let
  “{name}” {does} yet. Open Hideout, go to Apps and press Review… on its line. If there
  is no line, close this program and start it again, then try again." With no name it reads
  "Hideout hasn't let this program {does} yet. …" R4 (program not known): "Hideout can't confirm this program, so it may only read,
  even if you allowed it before. There is nothing to allow." (one set of words for every
  cause: no process, no program file the hub can read and confirm, a contained program; no
  step is suggested, since none works for all of them). R2 (never-class): "Hideout
  never lets a program outside Hideout {does}. Only an app you allowed in Hideout can."
  A write to a device's own status (`device.*`), which no permission covers, reads "Hideout
  never lets a program outside Hideout {does}. Only the app that runs your devices sets this,
  so there is nothing to allow." and is never put up for review.
  (#1492) Host services answer a tool with the same words and show no permission's id:
  `apps.watch` is R2 with "start watching another program"; `net.open` is R2 with
  "connect to “{host}” on port {port}" ("connect to an unnamed host on port {port}"
  when no host is left; "listen on port {port} on this PC" for `udp` and `tcp-listen`);
  `audio.inputs.set_mute` is R3, R4 or R5 with "mute and unmute your microphone".
  (#1518) An outside program never reads the app facts (`apps.*`): `apps.watch:` and
  `facts.read:` patterns inside them are never-class, a `facts.read:*` it was allowed leaves
  them out, and a read of one is R2 with “see which other programs are running”.
  (#1492) Everything a tool sent is shown cleaned, on one line, cut and inside “ ” quotes:
  its name (40 characters), a status key or pattern and a host (60). Double quote marks in
  it are dropped, so the words after the closing mark are always Hideout's; an apostrophe
  stays ("Bob's Tool.exe"). When nothing is left the words say so and never show empty
  quotes: "this program", "see an unnamed status" / "share an unnamed status",
  "see every status with an unreadable name" (a pattern ending in `*`), and for a
  permission with no plain words "use “{permission}”" or "use something unreadable".
  R5 (#1470; ask-class, on a connection that was open when the user pressed Forget for its
  program and lost something; also the answer to its `channel.open`): "Hideout no longer lets “{name}” {does}. This program was
  forgotten on Hideout's Apps page. Close this program and start it again, then allow it in
  Hideout." With no name it reads "Hideout no longer lets this program {does}. …" It holds
  until that program is allowed again; a connection opened after Forget gets R3.
- The cut-over from Foxglove carries every existing grant over silently. Only new permissions ask.
- Grants are machine state: they are stored in `inventory.json` (`granted`), in canonical form,
  sorted, never in `hideout.toml`.
- (#1155-B) The permission dialog is hub-drawn, never by a module panel. Its first section is the
  keyboard grant of §6.3 (title, plain list, footer, binding line with the path, **Allow** /
  **Not now**); Not now is the default, focused, and Enter, Esc and closing all answer it. The
  dialog opens only on the user's own act (Turn on, Review…), never at sign-in, autostart, a
  hub restart or an update; a start without that act gets a header line instead. "Update waiting
  for you" reuses the dialog.
- (#1178) **The grant is bound to the list that was shown.** The dialog and `hideout modules
  permissions <id>` show a **list code** (the first 16 hex digits of SHA-256 over canonical JSON
  `{format: "hideout-permission-list-v1", id, version, manifest_sha256, exe_path, exe_sha256,
  items}`, items sorted with their state `asked | never | overlap`; for modules that are not
  adopted `exe_sha256` is the hash of the signed `files` map). `Registry::approve_listed` re-reads
  the hub's manifest copy, re-hashes the program and recomputes the code under the registry's
  write; it refuses with `permission.list_changed` unless it equals the code shown (a 16-digit
  prefix or the full 64 digits), and writes nothing. The chosen items must be in the shown list.
  Items the user declines, and items that cannot be granted (never-list, overlap), go to
  `declined_permissions`; items in neither set stay pending. There is no "grant whatever is
  pending" step.
- (#1182) **UI limits on every module Job Object.** `Job::create` sets `JOB_OBJECT_UILIMIT_HANDLES`
  (no USER handles of processes outside the job: a module cannot `SendMessage` / post input into
  hub dialogs), `DESKTOP`, `SYSTEMPARAMETERS`, `GLOBALATOMS` and `EXITWINDOWS`. **Left out:**
  `READCLIPBOARD` / `WRITECLIPBOARD` (Foxglove's Copy diagnostics and any module's own paste need
  the clipboard) and `DISPLAYSETTINGS` (the legacy Foxglove module reads monitor layout for its
  overlay). A fresh take-back job (§7.9, `Job::create_nested`, only when the first job can't be
  opened) sets none: Windows refuses (error 50) to nest an already-jobbed process into a job with
  UI limits, and the first job's limits keep holding. The AppContainer limit stays the main one; this closes the cross-process window path
  for non-contained modules.
- (#1178) **Bound to the install.** An allow records `bound` (manifest hash, the canonical
  `run[0]` path and its SHA-256 for an adopted module, the list code, the time and `by` =
  `dialog` or `cli`). Paths are compared as Windows names them (either slash, case folded, no
  `\?\` prefix). At every turn on and launch the program's path and hash are compared with
  `bound`. A difference **voids** unless it was **attested**: `granted` moves back to
  `pending_permissions` (the old choices are kept as `last_choice` for the dialog's default),
  the keyboard record goes void, the module is not started, and putting the old file back does
  not revive the grant. A new program file does **not** need a new Allow when the update or
  install path vouches for it: after it has verified the signed `latest.json` / package it calls
  the hub-side `attest_update` (no router method, module request or CLI verb reaches it), which
  accepts only a bound, not void grant and a new file in the **same install folder**, and
  appends `{from_sha256, to_sha256, from_path, to_path, version, at, by}` to `bound.attested`
  (the history the Apps page shows; the last 20 are kept). A hash that no attestation names,
  or a file in another folder, voids. A grant with no `bound` record (made before #1178) is not
  voided by this rule.
  *Tradeoff:* this is **weaker than binding to one file hash**. Whoever can call the update
  path, or write the hub's `inventory.json`, can move a grant to a new file in the same folder;
  and a swapped file is caught only when it is not attested. Until Foxglove has a signed
  publisher key, the attestation trusts the updater's own verification and not a key held by the
  grant; with the key, the check becomes "signed by that publisher" instead of "attested by the
  updater". Signer-bound grants (#383 / row D) are the tightening.
- **An Allow is keyed to the app, not to one build (gap 3).** An Allow made in the hub's own
  dialog on an adopted app sets `bound.keyed` (the program's canonical folder and file name,
  `by: "dialog"`; the arguments are already part of the binding). A new build of that same file
  keeps the Allow, Sensitive items and the keyboard record included, and is recorded in
  `attested` with `by: "identity"`. This replaces the per-build hash as the thing the user's OK
  is for; the hash is still recorded at every step and still checked at launch against the
  pinned bytes, so a file that is not the one at the bound path is never started on the key.
  What does not keep it, and asks again as before: another folder, another file name, other
  arguments, a folder a cloud service syncs or that is not on a fixed local drive, a binding
  that is void, an Allow set by the CLI (`by` is not `dialog`), and a wider list of requested
  permissions (the new items wait as pending; the key carries only what was allowed). Revoking
  stays where it was: taking a permission away in the app's settings removes it from the
  grant, and `stop_keeping` clears the key together with the folder choice (the app's Keep my OK
  for new builds row, Turn off, ends it). Turn on… there sets the same key through
  `keep_keyed`, with the checks of a dialog Allow. A folder other accounts can change is not
  carried. The dialog has no box any more; an older folder choice still works until it is turned
  off or a new Allow replaces it. No setting changes its default.
- (#1667) **A link inside the install folder.** The app's identity path is the declared path as
  registered, not where a folder link below the install folder leads (`keyboard::place_of`). What
  must hold: the file the link leads to stays inside the install folder, on a local drive no cloud
  service syncs, and neither it nor the install folder can be changed by another account; else
  the path is read as resolved and a different path asks again. Bindings stored with a resolved
  path ask once more. The hub's own Add and update refresh (`find_installed`) register the
  record's declared `Exe` under the same rule (the link and its target inside the record's own
  `App` folder, local, not synced); otherwise the resolved path, as before.
- (#1465) **Keep my OK after updates in this folder.** The Allow dialog can set a `follow`
  record on an adopted app's grant (only the dialog sets it). It lets a new build saved at the
  same path in the same folder carry the grant without a new Allow, with these limits:
  - **Signed updates are not affected.** `attest_update` moves the binding to the new file
    first, so the folder step finds the bytes already bound and does nothing. A signed update
    keeps everything, Sensitive items and the keyboard included, with no prompt.
  - **Changed bytes with no attestation** carry only what is not held back. Held back are every
    Sensitive item, `files`, `secrets`, every `channel.open:*` (the registry cannot know a
    channel's catalog risk, so all opens wait), and every offer (`channel.offer:*` and
    `provide:*`). The folder step
    moves each held item from `granted` to `pending_permissions` and `last_choice`, voids
    the keyboard record (reason `changed`), and never tells the router to follow the keyboard to
    the new file (`attested_keyboard_move` ignores folder steps). The module keeps running with
    what carried over. The Apps row reads "On, changed since you allowed it" with Review…,
    and the header and Allow dialog reuse the asks-for-more flow, with those items pre-checked
    as "Allowed before" and unconfirmed until the user confirms them. No new modal.
  - **An Allow never rebinds old Sensitive grants to new bytes.** `approve_listed` runs the
    folder step first, so an Allow made before the step ran cannot carry them over.
  - **Bytes that land after the step are not carried by the launch check.** The check on the
    pinned bytes treats any new hash as changed (only a dev-folder enrolment excuses it); the
    launch then runs the folder step and the check once more, on the new bytes. The router's
    in-memory grants are narrowed to the file after the step, and before an Allow widens them.
  - **A folder that syncs** with a cloud service, or whose state cannot be read, carries
    nothing: the step is refused (fail closed) and the existing changed flow runs, which stops
    the app. The Keep row stays On with Turn off, and shows why nothing carries.
  - **Folder steps recorded before this rule get it once.** A folder step that held items
    back carries `held_back` in its attestation. When the registry opens, a binding whose
    newest step is a folder step without it has its held items moved to waiting and its `on`
    keyboard record voided, as above, and the step is marked, so it happens once; other grants,
    updater, installer and dev-folder steps are not touched. An unmarked step is always read
    as not held back yet (fail closed: at most one extra ask).
  - Dev-folder steps (`dev-folder` attestations) are a separate carry and are unchanged.
- (#1178) **After a grant only narrowing.** Turn off (one item or all) acts at once and needs no
  confirmation: the router drops the grant (routes and the leases through them end) before the
  file is written. (v1.27) The network streams the grant no longer covers end at the same time
  (§8.10). Turning an item back on is a new Allow through the dialog. A permission with no switch
  (`ui.window`, `secrets.ref:*`) has no Turn off and no box to turn it on, and Turn off all
  leaves its saved answer as it is. A change of
  `inventory.json` by another process never widens a running hub's grants.
- (v1.26, #1534) **Asked and not allowed means off.** A manifest's declaration is enough for an
  app to offer a declared channel (§8.4), write the facts it provides (§8.3) and be started by
  a fact (§4.6). When the app asks for a permission covering one of these and holds none that
  covers it (waiting, Not now, turned off or void), the declaration does not count for what
  that permission covers:

  | The app asks for | While it isn't allowed it |
  |---|---|
  | `channel.offer:<channel>` | the declared `channel:<channel>` is not offered |
  | `facts.write:<pattern>` | neither the `facts:` provide nor a registered pattern writes a key the pattern covers |
  | `facts.read:<pattern>`, `apps.watch:<name>.exe` | no fact the permission covers starts the app |
  | `lighting.lease` | a `lighting.lease` call answers 5, as any call the app lacks the permission for; nothing is forwarded or started |

  An app **asks** for a permission when its installed manifest lists it, when its record holds
  it as waiting or declined, or when the user turned it off in the running hub. An app that
  never asked keeps what its declaration does, and there is nothing to switch. A key no
  `facts.write` covers (§6.6) is never switched off. The rule is read at every use, so an Allow
  needs no restart and no second registration. (v1.26, clarification) Of two reads of what an
  app asks for, an older one never replaces a newer one: it only adds to it. An update that
  newly asks for one of these permissions takes the declaration back until the user allows it. A
  declined
  `channel.offer:`, `facts.write:`, `facts.read:`, `apps.watch:` or `lighting.lease` stays
  declined in the record when an update stops asking for it; one still waiting is dropped with
  the update, as any other.
- (#1178) **Who may grant.** Only an input event in the hub's own dialog, or a request on the
  hub's control pipe from the user's own `hideout.exe` that is not inside any module's Job
  Object. No router method, panel event, action, setting or module call reaches
  `approve_listed`; `modules.manage` is not enough.
- (#1179) **Attestation guards.** The hub-side attestation (`attest_installed`) always requires
  the release's version to be strictly greater than the module's recorded installed version
  and every version already attested (neither parsing: refused). The signed `latest.json`
  must carry `exe_sha256` (SHA-256 of `foxglove.exe` in that release) and the program
  at `run[0]` must hash to it, case-insensitively, else refused; a release without it is
  refused (F3, fail closed: no version-only fallback, the change then voids at the next check
  and the user is asked again). The hand-off file is
  also ignored when it is older than the module's current instance (the hub's own record).
  The release pipeline (`.github/workflows/app.yml`) already emits `exe_sha256`
  (`foxglove-update manifest --exe-sha256 <hex>`). A binding also records
  `run[1..]` (the program's arguments); a later difference voids the grant (an empty list
  included: adding an argument voids). An adopted record that holds grants but has no binding
  (old data) counts as void.
- (#1179) **Design limit.** A module that runs outside an AppContainer has the user's token. It
  can inject into or drive `hideout.exe`, synthesise input to the hub's dialog, or write
  `inventory.json`. The guarantee that a module never grants itself is therefore **full only
  for AppContainer modules**, unless the hub home and install folders carry ACLs and every
  grant needs a real click in the hub window. Follow-ups: a DACL on the hub home, job UI-limit
  flags (no desktop handles, no input to other windows), queue-and-confirm for CLI grants (the
  CLI only queues; the click in the hub confirms), and a pipe-server identity check
  (`GetNamedPipeServerProcessId`) in the CLI client.
- (#1181) **A DACL on the hub home cannot close this, and none is shipped.** The hub and a
  non-AppContainer module run under the same user token, so no ACE tells them apart: the user
  (the owner) always holds `WRITE_DAC`, so a deny or read-only ACE on `inventory.json` or the
  hand-off folder is removed by the module itself (tested in `hideout-acl`,
  `same_user_dacl_does_not_keep_the_owner_out`). Only a different principal helps: a restricted
  or Low-integrity token for the module (a Low process cannot write the Medium-labelled
  `inventory.json` and cannot open the hub for write), a service that owns the files, or the
  AppContainer. Spawning outside-container modules at Low integrity is the one effective option
  left; it needs the module's `data\` and install folders labelled Low and would break modules
  that use `files` (the iCUE mirror), so it is not done here. Until then the
  `inventory.json` and hand-off guarantees hold **only for AppContainer modules**; the hand-off
  stays safe because its content is Ed25519-signed and checked in the hub (a carrier only), and
  grants are re-bound to the shown list code and program hash.

### 6.5 Signing is provenance, not permission

A catalog signature (any trust anchor, §12, §13) proves where files came from. It never grants,
widens or skips a permission prompt.

### 6.6 The never-list

Never grantable to a third-party module, a private module from an unsigned source, an outside
tool or MCP:
- behaviours marked `Confirm` (bootloader, reset, clearing Bluetooth);
- another module's secrets;
- starting or ending a gaming reservation (only the user's own click, §8.9);
- `key.events`, `hid.raw` and `keys`-class channels **over MCP**, always;
- `wallpaper.control` **over MCP**, always (#1120);
- `modules.manage`, except to `hideout.modules` and the first-party `hideout` CLI.

`facts.write:*` and `facts.write:device.*` (§6.1) are never-list items: asked for in a manifest or
`initialize` they are left out of `granted` and reported as `permission.never` (v1.1), not
`permission.argument`.

A third-party or private module MAY hold `key.events`, `hid.raw` or a `keys` channel only when
sideloaded or signed by a user key, with the red warning. A manifest or `initialize` asking for a
never-list item gets it left out of `granted` (`permission.never`); calls needing it answer
error 5.

## 7. Lifecycle

### 7.1 Who does what

- **`hideout-core`** (Rust crate) implements install, verify, update, rollback and remove, and is
  the only writer of `inventory.json` (under `inventory.lock`). Each save reads the file again
  under the lock and applies only its own change to it; a save that can't take the lock is
  refused.
  - (#1553) Whoever creates `inventory.lock` holds the list. On Windows the holder keeps the
    file open for writing, writes the line `hideout-lock-v1: held while open` into it, and has
    Windows delete it when it is closed, so a hold ends with its process, however that ends.
    The name of a deleted file can stay while something still has it open; a save is then
    refused as for a held list. A folder the user may not add files to is reported as the
    access error it is.
  - On Windows, an ordinary file (never a link) that is still there with that line, and that
    nothing has open for writing (the PC stopped while the list was held), is held by nobody:
    the next writer deletes it and takes the list. The file's age is never asked, and nothing
    checks for it between saves. A PC that stops before the line reached the disk can leave a
    file without it, which stays.
  - Any other `inventory.lock` may be held and is left. Earlier builds write nothing into
    theirs and don't keep it open: a newer build never deletes one, and while either build holds
    the list the other is refused. So a file an earlier build left behind stays until it is
    deleted by hand, after **Quit Hideout** in the tray menu and with no `hideout` command
    running. A build that holds the list in another way writes another line.
  - When an `adopted` app is registered as another version, the hub's copy of the earlier
    version's manifest is deleted after the list is saved and before the lock is released.
- **`hideout.modules`** (a module) and the **`hideout` CLI** are its front ends.
- **The hub** reads `inventory.json` (it notices changes by a file-change notification, never by
  polling), owns `hideout.toml`, enables and disables, starts, swaps and stops.
- The CLI's `enable`, `disable` and `reload` go through the hub (`modules.*`, §8.8). File steps
  work without the hub running.
- Status never starts anything: `list`, `verify` and every status call are read-only.

### 7.2 Versioned folders

- Each version installs into `modules\<id>\<version>\`. The running version is never overwritten.
- The previous version folder is kept until the new one has run cleanly for a day (for automatic
  rollback, §7.8); then it is removed. At most two versions per module.
- Dev builds go to a shadow folder (Windows locks a running exe), and only in lab hubs (§7.6).

### 7.3 `inventory.json` and `hideout.toml`

`inventory.json` (what is installed; UTF-8 JSON, written atomically):

```json
{
  "format": "hideout-inventory-v1",
  "modules": {
    "<id>": {
      "version": "0.4.0",
      "kind": "service",
      "family": "foxglove",
      "visibility": "public",
      "source": "<source id>",
      "anchor": "<trust anchor id>",
      "channel": "stable",
      "installed": "2026-11-09T12:00:00Z",
      "files": { "<path>": "<sha256>" },
      "footprint": [],
      "previous": "0.3.2",
      "granted": ["<permission>"],
      "pending_permissions": [],
      "addition": "<16 hex digits>"
    }
  },
  "seen": { "<anchor id>": { "root_version": 1, "epoch": 0, "catalogs": { "<source id>": 12 } } }
}
```

- `files` maps every file outside `data\` to its SHA-256. `footprint` lists OS changes to undo on
  remove (`{what, kind, path}`, kind `path | credential | shortcut | setting`).
- `source` and `anchor` name the module source and trust anchor it came from (§13). `sideload`
  is a source id reserved for developer mode.
- `seen` is anti-rollback state per anchor. It never goes down.
- (#1496) `addition` is made when the app is added, by every route that records it, and kept
  while it stays added: an update, repair or go back of the same app, turning it off and on, a
  restart. It goes with the record. The app's secrets are filed under it (§7.4, Secret names).
  - Adding over an app that is still added starts a new one when it is not the same app: another
    source, trust anchor, kind or sideload folder (the changes that void its grants), and for
    `adopted` also other arguments, or another program path than the record's. New bytes at the
    same path are the same app, and so is a program elsewhere inside the dev folder the app is
    enrolled in. When neither the record's copy of the file nor a binding says what it ran, it
    is not known to be the same.
  - So an `adopted` app registered again with a changed program path or changed arguments, an
    update included (the dev folder case above aside), needs its secrets entered again in its
    settings: the values saved before show as not saved. Registering the earlier program again
    needs them entered again too: a value set aside is never moved back.
  - (#1541) Unless the record is there and is the same app, so also for an app that was not
    added, the secrets saved under the id are set aside (§7.4, Retired names) before the list or
    the record's copy of the file names the app being registered. If that fails, the app is not
    registered, and the person is told why and what to try again.
  - The person is told: by the note after Update in Hideout, when the `addition` changed and
    the new file or the one before it declares secrets; by a second line from `--adopt`, when a
    listed app's `addition` changed; and by a line under an empty secret field in the app's
    settings, when a value for that name is saved under a name other than the record's current
    one: set aside, under another `addition`, or under none when the record has an `addition`.
  - The new `addition` is saved before the record's copy of the file is replaced, so a
    registration that fails part way and is tried again never keeps the earlier one. The secrets
    are set aside both before and after that save, so a value saved in between is set aside too.
  - A record without an `addition` was added by an earlier hub and keeps none while it stays the
    same app.
  - An earlier hub that rewrites `inventory.json` drops `addition`, a field it doesn't know.
    This hub then reads that app's secrets under `<root>/<id>/<name>`: values saved under the
    dropped `addition` show as not saved, and a value under the older name that was never set
    aside (§7.4, Retired names) can show again. The user enters the app's secrets again in its settings. Removing the app and adding it
    again deletes both and starts a new `addition`.
- (#1155-B) An adopted `foxglove` may carry `"keyboard": {"state": "on" | "off" | "void", "path",
  "sha256", "at", "reason"}`, the user's keyboard grant (§6.3). Written only by the registry
  crate; an unknown or broken value reads as no grant and the file still loads.
- A reader that meets an unknown `format` MUST NOT write the file.

`hideout.toml` (the hub's own state, written only by the hub):
- `[modules.<id>] enabled`; (#1155-B) `[modules.foxglove] keyboard = "declined"`, a remembered
  Not now (a preference, never a grant);
- (v1.37) `[modules.<id>] start_with_hideout`, the ids of the app's `hosted` entries (§4.11) the
  user switched **Start with Hideout** on for, and `[ribbon] added`, the ids of the apps the user
  chose **Add to ribbon** for (slice 8b: **ignored on read** and no longer written; every app is
  on the one ribbon). Only the handler of the user's own click writes either (adding
  an app may only take names off **Start with Hideout**, below): no app,
  method, pipe, lab control, command line, adoption, update or installer step. A list that is
  anything but valid ids reads as empty. Removing an app removes both for it. Adding an app
  afresh (not the same program again) clears its `start_with_hideout`, and adding it again clears
  each name whose entry is gone, no longer `hosted`, or has another `run`. Neither is a
  permission: a name in `start_with_hideout` starts nothing that fails the checks of §4.11;
- `autostart`, the main window's placement, theme;
- (v1.41) `[gaming] on`: the user's **Gaming mode** (the tray item). Absent or `false` is off,
  `true` is on, and any other value is **on** (the side that loads no model), until the user's
  next click rewrites it. Written only by the handler of that click: no app, method, pipe,
  lab control, command line, installer step or detection writes it. It survives a hub restart,
  a hub update and a restart of the PC. A `gaming` that is not a table is replaced by the click;
- `[dev]`: `on` (v1.36, the **Use dev folders** switch; v1.37 slice 8b: absent or `true` is on,
  anything else is off), `folders` (the
  dev folders the user added) and `restart_after_rebuild` (§3, §12.6);
- (v1.6) `[windows]`: per page, popped out or not, Keep on top and its places per screen layout
  (§2.5). Checked on its own (`config.windows`); a bad entry is dropped, never the file;
- `[[sources]]` and `[[trust.anchors]]` (§13);
- `[privacy]` sharing settings (§13.5);
- `safe_mode` flag (§7.10).

### 7.4 Steps

Every step can be run as `hideout modules <step> <id>` (`--json` for machine output). Steps stop at
the first failure, with its error id.

| Step | What happens |
|---|---|
| **install** | (1) Fetch the archive from a configured source's accepted catalog (§12, §13), or a local folder or zip (private source or developer mode). (2) SHA-256 MUST match the catalog entry; not yanked or revoked (`trust.*`). (3) Unpack to `.staging\`; refuse `..`, absolute paths and Windows-reserved names. (4) Exactly the entry's files with their hashes (`trust.files`). (5) Parse the manifest; `id`, `version`, `kind` and `visibility` MUST match the entry (`trust.mismatch`). (6) Check `hub` (`manifest.hub`). (7) Runtime: download every pin, check `sha256` and `size`, unpack. (8) Move `.staging\` to `<version>\` atomically. (9) Record it, not enabled, with `pending_permissions` set to its permissions. Unless the record under the id is the same app (§7.3, for `adopted` registrations too), the secrets saved under the id are set aside before the app's folder or the list names the new one; if that fails, nothing is registered (Retired names, below). |
| **verify** | **Shallow, before every launch:** the version is in an accepted catalog of its source and not revoked (yanked still runs), and the folder holds exactly the signed files (`data\` skipped). For `adopted`: `run[0]` exists; at connect, the `version` in `initialize` MUST equal the registered manifest's `version`, or the instance is stopped (`trust.mismatch`, state `install-failed`). **Deep, on demand** (`--deep`): every file hash, and runtimes' unpacked files. Never changes anything. A failed shallow verify MUST stop the launch. |
| **enable** | Check `requires` and `api` (`lifecycle.*`). Show the permission dialog for `pending_permissions` (§6.4); stop if declined (`lifecycle.declined`). Record the grants in `inventory.json` (through `hideout-core`) and `enabled` in `hideout.toml`. Arm activation events. |
| **disable** | Drain and stop the instance (§7.6). Its leases, holds and channels end; its panels hide. Files, data, settings, secrets and grants stay. |
| **update** | Install the new version beside the old. If it adds permissions, wait (§6.4). Then hot swap (§7.6) at the right moment (§7.6, "when"). Record `previous`. |
| **rollback** | Only if the previous folder exists: hot swap back to it, shallow verify first. A revoked version is refused (`trust.revoked`), and so is one the app's own source no longer lists (`trust.unknown-archive`, §12.5). The record then holds that version's signed files. |
| **remove** | Stop it and end its Job Object. Delete its secrets (set-aside ones too), undo its `footprint`, delete its version folders, then `data\` per `[lifecycle] data` (`ask` without a terminal is `keep`). (#1972: the supervisor deletes `data\` and the module id's `app-data\<id>\` root with `Registry::delete_app_data` only after the app is stopped and its record and secrets are gone, and only when the user's answer is Delete and the policy allows it; the Apps page's confirm is where the user answers, and every Remove that was not started from it keeps them. When the data stays after a Delete was asked for (a file in use, a link in the way, or a rule that couldn't be checked), the removed app's card says why and what to do next; a Delete is never reported as done when it was not carried out.) Remove the records. First-party modules installed by Hideout itself (not ones added from the `apps` folder next to hideout.exe, which are adopted) offer **Turn off**, not Remove (UX7). |

**Secret names (#1496).** In Credential Manager a secret is `<root>/<id>/@<addition>/<name>`,
or `<root>/<id>/<name>` for an app whose record has no `addition` (§7.3); a declared name never
starts with `@` (§4.2). `<root>` is `Hideout` only for the hub on the installed hub's own folder
(`Hideout` in the Local AppData folder Windows has for the user) and `Hideout<suffix>` (the
folder suffix of §8.2) for a hub on any other folder, so a lab or test hub never reads, writes
or deletes the installed hub's secrets. `LOCALAPPDATA` doesn't decide this: a developer hub
started with it redirected has its own names. Windows works the installed folder out from
`USERPROFILE`, so a hub started with one that doesn't name the user's own profile folder uses
`Hideout<suffix>` too, as does a hub that gets no answer from Windows. The hub reads
`addition` from `inventory.json` each time it uses a secret, so an app added again reads nothing
an earlier addition left behind. It also notes the `addition` the list holds when an app connects
(`initialize`) and serves that connection's `secrets.get` and `secrets.set` only while the list
still holds the same one: a connection opened before another took the id neither reads nor
writes the other's values, and is told to quit Hideout and open it again. When it can't tell
which addition an app has, `secrets.get` and
`secrets.set` are refused with what to do next, and nothing is read or changed: an app that is
no longer in the list is added again; for a list that can't be read the user tries again or
installs the latest Hideout (a newer hub may have written it). If it still fails, the user can
start a new list: choose Quit Hideout in the tray menu, move `inventory.json` out of the hub's
folder (the refusal names it), open Hideout and add the apps. A new list costs what the old one
held: each app is added again, its permissions allowed again and its secrets entered again, and
the list forgets which versions were already seen (`seen`, the rollback memory, §7.3). An open
settings form asks again which secrets are saved when its app gets a new `addition`, and after
each try of the running hub to set that app's secrets aside, failed or not. A lab app (in memory
only) has no `addition`: its names are its lab folder's own and stay while that folder does.

**Retired names (#1541).** Setting an app's secrets aside moves every credential under
`<root>/<id>/`, except those of the `addition` being given, to
`<root>-retired/<id>/<tag>/<rest>`: `<tag>` is 16 hex digits and `<rest>` is what followed
`<root>/<id>/`. No version of the hub forms a name of that shape to read or write a secret, so no
app is handed a set-aside value, also after an earlier hub dropped `addition`. Nothing is
overwritten: a name that is taken gets another `<tag>`, and an identical copy already there is
used. An original is removed only after its copy was read back byte for byte. When any step
fails, or the names can't be listed, the registration is refused, for an app that declares no
secrets too; values already moved stay under their retired names, so the earlier app may need
some entered again. The names are set aside twice: before and after the record already under the
id, if there is one, is saved with the new `addition`. When the list can't be saved there, the
registration is refused as well, values may have moved by then, and the refusal says to try
again and to enter them again. A hub moves names under its own `<root>` only. Remove and Finish removing
delete the retired names as well, and report secrets kept when that fails. Not reached:

- a change of app registered by an earlier hub, and later updates of that same app;
- what an earlier hub saves after this one registered the app, and the retired names an earlier
  hub's Remove leaves behind;
- the names under `Hideout/<id>/` that hubs from before #1496 share between hub folders, for a
  hub whose `<root>` is another;
- an instance of the earlier app that is still running after `--adopt` registered another app
  under its id: any connection it opens afterwards, including one a later hub takes back, is
  served the new names until that instance ends; and a call already under way, or a value saved
  in the settings form meanwhile, lands under the `addition` read for it, the earlier or the new
  one;
- `--adopt` run in an environment that gives another `<suffix>`: it moves that root's names, not
  the hub's;
- lab apps held in memory, which are never registered this way;
- other programs of the same Windows user, which can read Credential Manager themselves: this
  rule decides only what Hideout hands to an app.

**Permission steps (#1178).** `hideout modules permissions <id>` (read-only, works without the hub)
prints every item (group, raw string, plain line, state), the program path and hash and the **list
code**. `hideout modules grant <id> <permission>... --listed <code>` and `... --all-listed
--listed <code>` grant exactly that list; `deny <id> (<permission>... | --all-listed) --listed
<code>` records items as declined; `revoke <id> (<permission>... | --all)` narrows and needs no
code. A permission with no switch is not queued by `grant`; a lab hub records a secret
reference as declined, and refuses, changing nothing, a `grant` that names only secret
references. (#1586) `revoke` refuses, changing nothing, a request that names an item that has no
switch, can't be allowed or isn't allowed; `revoke --all` skips the items with no switch, and
`permissions` also names the allowed ones. (#1570) `grant` and `deny` of an app id Hideout
doesn't have exit 1, say there is no such app and change nothing. A `revoke` of such an id says
the same only when the running hub held no permission under it (allowed, or kept for an app it
had not learnt yet) and no keyboard permission, and the request stopped nothing that ran;
otherwise it turns off or stops what there is, with the replies of a turn-off. An app list that
can't be read doesn't count as not having the id. A `revoke` with `--keyboard` turns the keyboard
permission off even when the turn-off of the items it names can't be saved.
`grant`, `deny` and `revoke` are requests to the
**running hub** (its control pipe): without
a hub they exit 5 and change nothing. There is no `--yes` and no `--all` for grant; a missing code
prints the full list and exits 3; a stale code prints "Not allowed: the list changed since you
read it (permission.list_changed). Read it again." and exits 3. Every grant prints every item it
granted, declined or refused, one per line, with the path it is bound to. `hideout.exe --modules
<step> <id> ...` takes the same words until a separate `hideout` binary exists. See
`docs/hideout-permission-grant.md`.

(v1.41) `hideout.exe --gaming` reads `hub.gaming` from the running hub's control pipe, for a
program that doesn't speak the router pipe (a script, a local model queue, an app's own
command line). It is read-only, and unlike `grant` it answers a caller inside a module's Job
Object too. That is by design: any process of the user can read whether Hideout is gaming this way,
so an app's `facts.read:hub.gaming` consent line is informational, not a gate. A caller that may
not grant gets only `on`, `off` or (v1.50) `unknown` (the pipe reads at most 16 bytes of its request, within about
200 ms, so it cannot hold the pipe from a grant). `hideout.exe` prints `off`, or `on (<reason>)` with
the reason in words (`you turned it on`, or the games: `Escape from Tarkov is running`; both
are joined as `you turned it on; Escape from Tarkov is running`), and exits **0** when gaming is
off and **3** when it is on. (v1.50) While the hub is still checking for games, or can't, and the toggle is
off, it prints `unknown (<what to do>)` and exits **6**: not off, and nothing is held for it. It names
a running game (`on (Escape from Tarkov is running)`) and says when the user set one aside. While only the keyboard's game layer is on it prints `off (keyboard game
layer is on; it pauses nothing)` and exits 0: the layer is no reason to hold work. Any argument
after `--gaming` (`--help` included) prints a short usage block and exits 2, never 0. **Only 0 means off and only 3 means on; every other code means "can't
tell"** and MUST NOT be read as off: **6** (v1.50) the hub is still checking for games or can't check,
**5** no hub is running (nothing changed), **2** a usage
error or a running hub too old to know the word, **4** the pipe was busy, **1** a foreign pipe or an
answer that couldn't be read. An older `hideout.exe` (before 1.41) doesn't know `--gaming` and does
not exit 2: it starts Hideout, or brings up the running Hideout's window. A caller MUST only run
`--gaming` from a `hideout.exe` it knows is 1.41 or later (or when the running hub already
publishes `hub.gaming`), and otherwise fall back to its own check.

**CLI exit codes:** 0 done; 1 refused (error id printed, `error.id` in `--json`); 2 usage; 3 needs
approval; 4 busy (lock held); 5 the hub isn't running (for steps that need it).

### 7.5 Launch and registration

LSP-style: capabilities and versions are exchanged once.

1. **Launch.** The hub shallow-verifies, then starts the exe in a Job Object (§7.7) with:
   - `HIDEOUT_PIPE`: the router pipe name, the one this hub serves (§8.2: a hub on another
     folder than the default serves a name of its own);
   - `HIDEOUT_TOKEN`: a launch token;
   - `HIDEOUT_INSTANCE`: the instance id;
   - (v1.10, #983) `HIDEOUT_HUB_PID`: the hub's process id. Before it sends anything (the token
     least of all), a module checks that the pipe's server is that process
     (`GetNamedPipeServerProcessId`); the SDK's `connect_env` does. A launch without it (an older
     hub) skips the check.
   - (v1.48) `HIDEOUT_DATA_ROOT`: the absolute path of the module's data root,
     `<hub folder>\app-data\<module id>\`, per id and not per version (§2.3). The hub made it
     before the launch, for the current user only, and never writes in it. A hub that can't make
     it or can't vouch for it leaves the variable out, and a stdio-bridge module (§8.2) never gets
     it. An older hub does not set it either, so a module without it uses its own earlier place. It is not `initialize.data_dir`
     (the per-version `data\`).
2. **Connect.** The module sends `initialize {id, version, instance, token, hub, api}`. The hub
   checks the token, the pid and the exe hash (#1155-B: the verified path and hash are kept for
   the connection, and a keyboard grant of §6.3 holds only while they match its record). The
   result gives `granted`, `settings_dir`,
   `data_dir` and the served `hub` and `api` versions.
3. **Import** (handover only): the hub sends `state.import {blob, from_version}` if the old
   instance exported state.
4. **Register.** `module.register {methods, facts, channels}`, then `ui.register {…}`.
5. **Ready.** `module.ready {instance}`. Only now does the router send it traffic, and its panels
   go live.

A module that doesn't send `module.ready` within 30 s of start is treated as crashed.

**A line for the hub's log (v1.52).** A running module may send `module.log {line}` (a notification) when
the user sees a problem whose cause the module knows (for the Workbench: why Claude's helper program
couldn't be used, and every place it looked). The rules:

- Only a registered module's connection is heard. The hub names the line by **that connection's
  module id**, never by anything in the message, and writes it to its own log (`hideout.log`) as a
  warning. A `module.log` from an outside tool, an MCP client or a connection not yet registered is
  ignored.
- The hub keeps one line: control characters, bidirectional controls and marks, zero-width and other
  hidden characters, and line or paragraph separators are removed (the same cleaning as every other
  text a program hands the hub to log); runs of white space become one space; the line is cut to
  **1000 characters** with "…". An empty line is dropped.
- At most **20 lines per module id in 600 s**, and **60 from all modules together** (the window is read from the clock each message brings;
  no timer). The 21st writes one line saying more were dropped; the rest of that window is dropped
  without a line. A restart of the module does not reset its window.
- It is never forwarded, broadcast, answered or shown to the user, and it changes nothing.
- A module **MUST NOT** put a prompt, chat text, file contents, a key, a token or a variable's value in it,
  and **MUST NOT** depend on it: its own stderr line and its page say the same thing to the user.
- A hub older than 1.52 drops it as a hub-owned `module.*` name, with a warning of its own.

### 7.6 Hot swap

An upgrade, a rollback, a reload or a dev rebuild. Four steps (design §4.5):

1. **Stage.** The new version is in its own folder and passes the launch check.
2. **Drain.** The hub sends `module.drain {reason}` to the old instance.
   - Answer `{state: "done"}`: go on.
   - Answer `{state: "busy", reason}` (a flash running, unsaved edits, a wizard open): the swap
     waits. The module's header shows "Update ready: waits until you finish <reason>", with a
     **Force** button. The hub sends `module.drain` again only on the module's `module.idle`
     notification or the user's Force, never on a timer (UX6).
   - After `done`, the old instance finishes calls in flight (5-second cap) and gets no new ones.
3. **Start or stop, by `swap` mode:**
   - **`overlap`** (no exclusive resource): start the new instance beside the old; on
     `module.ready`, route new calls to it; send `module.exit` to the old.
   - **`handover`** (an exclusive OS resource: Raw HID, LampArrays, the topmost overlay): call
     `state.export {}` on the old (result `{blob}`, at most 256 KiB, or `null`); send
     `module.exit`; start the new one; send it `state.import`.
   - Callers see at most one error 2 and retry. A key action is queued up to 2 s, delivered once,
     then dropped with a named status line ("Mic mute didn't run: Mic restarting") (UX3).
4. **Rebuild.** New panels replace old ones, keeping view state (§5.6). Facts are published
   again. The routing table changes in one step.

**When a swap may run (UX6):**
- Catalog updates apply when the module is idle (drain says `done`) and no game is running.
- Modules with `swap = "handover"` that own lights or the keyboard link update together, only at
  sign-in or with the hub's own update, never mid-session.
- During a planned swap the header says "Updating…" (blue) for at most a second, and input is held
  and replayed after `module.ready`. Only an unplanned exit shows "Restarting".

**Clarifications (v1.10, #983):**
- **Force** sends `module.drain {reason: "force"}` once and the swap goes on whatever it
  answers. **Not now** keeps the old version running; the new one runs at the module's next
  start, or when Review (for an update that adds permissions) is pressed later.
- An error answer to `module.drain` (no handler, the module gone, the call timed out) counts as
  `done`: there is nothing to wait for.
- After `module.exit` the old instance has 5 s to exit; then its Job Object is ended. Neither
  is a crash, and the new instance starts on its exit. The state stays `updating` from drain
  `done` until the new instance's `module.ready`; it reads `starting` at no point.
- Both `swap` modes stop the old instance before the new one starts for now (the supervisor
  runs one instance per module); `overlap` starting the new one beside the old is a later
  step. `handover`'s `state.export` / `state.import` is the router's.
- A crash while an update waits (for Review, a busy drain or Not now) restarts into the
  installed (new) version, which connects with the grants already given. For an update that
  adds permissions, the module reads Update waiting for you again once it is ready, and Review
  swaps it once more so it connects with the new grants.
- The game check in "when a swap may run" is the caller's: the update step calls the
  supervisor only once no game runs.
- The dev loop runs only in isolated lab hubs; (v1.36) with dev folders on it also runs in the
  installed hub, for apps in the dev folders the user listed (§10, §12.6).

### 7.7 The supervisor

Design §3.1.

- **Contains** each instance in its own Job Object: memory and CPU caps, no breakaway, and an
  AppContainer when the permissions allow it.
- **Caps (v1.10)** come from the manifest's `[limits]` against the hub's default (4,096 MiB
  for all the module's processes, a hard 50 % of the machine's CPU); an absent value is the
  default. `cpu_percent` is clamped to the default; a clamp is logged, not refused. (v1.38
  clarification) `memory_mb` is honoured up to the hub's most an app may ask, 8,192 MiB, so a
  big app (the Workbench and its engines) can ask above the default; a larger ask, or one under
  16 MiB, is refused with a log line and the default holds. The ask is data, not a permission. A module taken back after a hub restart gets
  them again on the job it is taken back with (§7.9).
- **AppContainer (v1.10, #983)** is opt-in for now: the hub setting `[supervisor] appcontainer =
  true` in `hideout.toml` (off when absent), until the first-party modules have run in one.
  With it on, the plan is made from the module's **granted** permissions (an ungranted one
  counts for nothing):
  - **Contained** (the usual case): its own AppContainer (`CreateAppContainerProfile`, profile
    `hideout.<id>`, or `hideout.<first 38 of the id>._<16 hex of its SHA-256>` when that would be
    longer than 64 characters; no id label starts with `_`, so the two forms never meet and two
    ids never share a profile; removed with the module). What the
    hub brokers (facts, lights, `net.connect`, `net.listen`, GPU, app watches)
    needs nothing inside. A permission the module carries out itself through a device gets the
    matching capability in `SECURITY_CAPABILITIES`: `device.hid:` gives `humaninterfacedevice`.
    (#1466) Its environment is not the hub's: it gets a short fixed list of Windows' own
    variables (where the system and the user's folders are, `PATH`, `TEMP`) plus the ones
    Hideout gives it (§7.5), and nothing else the hub was started with.
  - **Outside**, logged: a granted `net` or `files`, whose permission lines already told the
    user it runs without the sandbox or with their files.
  - **Refused** (`install-failed`, "It can't run in a sandbox, and Hideout is set to sandbox
    modules."): a module whose plan can't be made (a grant that doesn't parse). Nothing runs
    without a sandbox unless the user approved something that says so.
  - **Contained too (#1092),** each for a reason that holds for any module of its kind:
    - **A stdio module** (§8.2's bridge). Its stdin and stdout are two anonymous pipes the hub
      makes (`CreatePipe`, neither end inheritable), and the child's ends and its log are the
      whole `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`, made inheritable only while it starts, under
      the same spawn lock. An anonymous pipe has no name, so nothing else can open it, and an
      inherited handle needs no access check, so the container needs no ACE and no label for
      it. The bridge knows it by its handle (and records its pid and SID, for channels). It
      never opens the router pipe, so its SID is not a guest there and the pipe keeps its
      Medium label for it.
    - **`secrets`.** The hub keeps a module's secrets in Credential Manager and answers
      `secrets.get` and `secrets.set` (§4.7) while the module holds `secrets` (§6.3); the module
      never touches the store, which a container would block (rightly) if it tried.
    - **Direct channels** (`channel.open:`, `channel.offer:`, a declared `channel:`), by the
      rules in §8.4: a contained provider makes its pipe in its own namespace, and a contained
      consumer's SID is let into the provider's pipe.
    So the first-party bridged plugins run contained with the setting on: Broadcast Status
    (`net.connect`, `apps.watch`, `secrets`, all brokered), Focus timer (its state in
    `data\`), Mic mute (the hub does the Core Audio work) and OpenRGB (`net.listen`,
    brokered). The iCUE mirror runs **outside** because its user grants `files`: it loads
    Corsair's SDK DLL from wherever the user put it, and that SDK talks to iCUE over channels
    a container blocks.
  The container may read and run its version folder and write its `settings\`, `data\` and (v1.48) its `app-data\<id>\` root,
  nothing else of the user's; stdin and stdout are NUL (a stdio module: its two pipes), stderr
  is its log; the three handles are inheritable only while it starts, with no other start of
  the supervisor meanwhile. The
  router pipe lets its SID in with read and write but not `FILE_APPEND_DATA` (on a pipe, the
  right to create an instance, so a contained module never serves the hub's pipe), and a Low
  mandatory label; a client opens the pipe with exactly those rights (`0x0012019B`; the SDK's
  `open_pipe` does), not `GENERIC_WRITE`. The hub changes the pipe's descriptor through its
  first instance, which it holds itself; the instances share it. A removed module's SID is
  taken off, and with no guest left the label is Medium again. A container that can't be set
  up fails the launch; it never runs the module uncontained instead. Taken back after a hub
  restart, a contained process keeps its container and is let in again only if it is its own
  profile's.
- **What stays open while modules are contained (v1.10, #983).** The Low label is per pipe, so
  a Low-integrity process of the user's that isn't a container (a browser's or PDF reader's
  sandbox) can open the router pipe and make instances of it. The router refuses it as a
  client. As a server it can catch a module's connect: a module that checks
  `HIDEOUT_HUB_PID` sends it nothing and fails to start (a denial of service, counted as a
  crash), and an outside tool that doesn't check the server could talk to it. Without the
  setting, or with no contained module running, the pipe keeps Windows' Medium floor and none
  of this applies. (#1092) A channel pipe that is Low (its consumer or its provider is
  contained) can likewise be connected to first by such a process: the provider admits only
  the consumer's pid, so that client gets nothing and the channel is spent (a denial of service,
  the consumer opens again).
- **Restarts** a crashed instance with backoff from 1 s up to 60 s. Five crashes in ten minutes
  stops it (one notification per module per sign-in). Exit code 0 is a stop, not a crash. A
  channel closed for an oversized line (§8.1, v1.2) counts as one crash.
- **Planned exit (#1143 P7, no version bump):** a process that ends itself to be started again
  (Foxglove's GPU reset and its manual update install, in `--module` mode) exits with code
  **75** (`hideout_contract::PLANNED_EXIT_CODE`, EX_TEMPFAIL) after handing its devices back.
  The supervisor reads the code from the exit of the process *it* launched (the instance it
  tracks), never from a message, so no other module can set it for this one. It shows
  `restarting` (no crash bar, no `module.<id>.restart` fact, no notification), restarts after
  2 s (if processes the module started, such as the update installer's helper, still run in its
  job, the restart waits until the job is empty, at most 60 s, then goes ahead and is logged) and counts no crash and uses no backoff step. A module keeps its own budget (the GPU reset:
  3 in 10 minutes); more than 6 planned exits in ten minutes count as crashes from the next one
  on, so a loop can't dodge the stop at five. Exit 75 from a process the supervisor didn't
  launch, or any other code, changes nothing: other non-zero codes are crashes as before.
- **Backoff steps (v1.1):** fixed delays of 1, 2, 4, 8, 16, 32 and 60 s for the 1st, 2nd, ... 7th
  restart in a run, then 60 s for every one after. No jitter: the delay is exactly the step.
- **A run (v1.8)** is the restarts since the ten-minute crash window was last empty. A crash with
  no other crash in the ten minutes before it starts a new run: its restart waits 1 s and it is
  crash 1 of the window. Start again, Start with defaults (§7.8) and a rollback by itself also
  start a new run and an empty window. There is no separate quiet timer: crashes closer than ten
  minutes apart keep one run going (its steps keep growing) even when the window never holds
  five, so it never stops.
- **Notices** a crash by events only: the process handle and the pipe closing. No heartbeats
  (#281).
- **Captures** each module's stderr to its log.
- **Does not** probe health, set resource policy for a domain, or restart a module because
  another needs it.
- **Outside problems are module states, not crashes (v1.4).** An outside app that is closed or
  missing, a file the user hasn't picked yet, a port another program holds, a device that is
  away: a module SHOULD keep running and say so in its own panels (a tile `value` with `tone`
  `attention` or `off`, and the page's How to connect steps), and try again on an event
  (`app:<name>.exe`, `apps.watch`, a `settings.set`, a fact) or on the user's **Try again**
  (`ui.event`). It MUST NOT exit non-zero for these: five such exits would read as "Stopped after 5
  crashes" for something the user can fix. It exits non-zero only on a real fault. Polling to find
  out when the problem clears follows the no-timers rule (§4.6): events first.
- **A hosted program (v1.37, §4.11) is not a module.** It has no state in the list of §7.8, no
  restart after a crash and none of the caps above. What the hub keeps of it is the whole tree of
  processes it started, which ends when the user stops it and when the hub ends.

### 7.8 States (UX4)

One state list, used by the panel header, the Apps page and the tray status line. The hub
publishes it as the fact `module.<id>.state` (and `module.<id>.reason`).

Two more facts carry what the crash bar and the stopped card need (v1.4), published by the
supervisor beside the state:
- **`module.<id>.restart`:** `{delay_s, crash, of}` while the module is `restarting`: the seconds
  until the restart (a §7.7 backoff step), this crash's number in the ten-minute window (1 to 4)
  and the limit (`of`, 5). Drawn as "Restarting in <delay_s> s (<crash> of <of>)". Set to `null`
  when the restart starts. No other fields.
- **`module.<id>.recovery`:** while the module is `crash-stopped`, the step of the recovery ladder
  its card offers: `start-again` (the first stop this sign-in), `defaults` (the second),
  `go-back` (the third and later, with a previous version) or `last` (the third and later with
  no previous version: Copy diagnostics and Turn off <Module>). The card shows that step's one
  main button, then Copy diagnostics. `null` once the module starts again.
- **`module.<id>.previous`:** beside `recovery`, the version "Go back to <version>" names, or
  `null` when none is kept (#983) or the kept one can't be gone back to (§12.5).
- **`module.<id>.unlisted`:** while a card shows Go back's place (`crash-stopped`, `needs-hub`,
  `quarantined`, `revoked`), the kept previous version that is not offered because the app's own
  source no longer lists it, or `null`. The card says "<version> can't be used again: its source
  no longer lists it." in place of the button. `null` once the module starts again. A source
  removed from `hideout.toml` counts as no longer listing it.
- **`module.<id>.unchecked`:** like `unlisted`, but nothing is known about the kept version: the
  app's source is still in `hideout.toml` and no verified list of it under the app's anchor is
  loaded (expired, not verified or not fetched yet). On `crash-stopped` it is set only from the
  step where Go back would be. The card says Hideout couldn't check that version just now, never
  to remove the app, and offers Go back once the check succeeds. A launch refused for the same
  reason says so too (`module.<id>.reason`). Both still refuse (§12.5).
- **`module.<id>.waiting` (v1.10):** while the module is `waiting`, the id of the root module
  its Waiting for <module> names and its **Go to <module>** opens (§4.4). `null` once it isn't
  waiting.
- **`module.<id>.failed`:** `launch` while the module is `install-failed` because launching it
  failed (the file check, or the pid or exe-hash check at `initialize`): it then reads "Couldn't
  start <Module>". `null` once it starts again (#983). (#1534) `earlier` while the module is
  `install-failed` because a copy from before a hub restart is on record, or is being looked at
  (§7.9): its row says so, with **Try again**.
- **`module.<id>.earlier` (v1.25 clarification, #1534):** what is known of such a copy:
  `unchecked`, `unidentified` or `not-ended` while it is on record (§7.9), `checking` while one
  look at it runs, `null` once nothing of it runs. Also published for a module that is off.
- **`module.<id>.relaunched` (v1.25 clarification, #1534):** set once a module runs again after
  the restarted hub ended it because it couldn't take it back: the local time of day as text, or
  `true` when the time isn't known. `null` at its next change of state.
- **`module.<id>.rebuilt` (clarification):** set once a module runs again after the hub
  restarted it for a rebuild in its dev folder: the local time of day as text. `null` at its next
  change of state.
- **`module.<id>.hand_restarted` (clarification, #1699):** set once a module runs again after the
  user chose **Restart** on its Apps row: the local time of day as text, or `true` when the time
  isn't known. `null` at its next change of state.
- **`module.<id>.restart_refused` (clarification, #1699):** the line under a running module's row
  after a **Restart** whose check before the stop failed; the running copy stays. `null` at the
  next press and at its next change of state.
- **`module.<id>.launch.<entry>` (v1.37):** what the hub knows of a `hosted` entry (§4.11):
  `{state, since, exit, by}`, all four always there, or `null` when there is nothing to say.
  `state` is `starting`, `running` or `stopped`; `since` is the local time of day it entered
  that state, as text; `exit` is the program's exit code once `stopped` and known, else `null`;
  `by` is `you` (a press) or `hideout` (the Start with Hideout switch, or the start after a
  rebuild). Read only, published by the hub alone; the app's `state` is not changed by it.
- **`module.<id>.revoked` (v1.6):** `{version, reason}` once an accepted catalog revoked the
  version that was running (§12.4): `reason` is the catalog's `reason` text, as its publisher
  wrote it (it may be empty). The hub stops the module and ends the leases it held (§8.5).
  `null` once another version of the module connects, or (v1.9) once the installed version is
  no longer withdrawn. The module's own words never reach it: `module.*` facts are the hub's.
  (v1.9) Also published for an installed version that isn't running (turned off, waiting for a
  call, or found at hub start), so its Apps page row can say so.
- **`module.<id>.provides` (v1.14, P9):** the method patterns the hub routes to the module now, an
  array, or `null` when it has none (set on `module.register`, cleared when the module goes). A
  module granted `facts.read:module.*` learns from it which other modules provide a method area.
  The legacy `foxglove` module (`--module`) uses it for the feature hand-off: a feature whose
  methods another module provides (`lights.*`, `scenes.*`, `pc_lighting.*`, `wallpaper-engine.*`)
  is switched off there and its methods are registered away; when that module goes, they are
  claimed again at once, and a feature that had to be stopped starts again with a planned restart
  of the legacy module (§7.7). Keyboard areas (§6.3, #1155-B) and the never-names are never
  handed off.
- **`module.<id>.check` (v1.9):** while the module is `revoked` (or off with a withdrawn
  version), the card's **Check for updates**: `checking` while one fetch of its source's catalog
  runs, `none` when the source had nothing newer, `failed` when it couldn't be reached. `null`
  before the first check and once the version is no longer withdrawn. One fetch per press, no
  retry loop; a newer version that isn't withdrawn takes the normal update path (`updating`,
  `update-waiting`).
- **`module.<id>.held` (v1.24 clarification, #1517):** `true` while safe mode holds the module
  back (§7.10), else `null`. Published when the hub learns of the module, before its state, and
  again when safe mode or the search's round changes it.
Both are read like any fact (`facts.read:module.*`); a reader that doesn't know them ignores them.
Values outside these shapes are a hub bug, not a module's.

| State id | UI name | Reason line | Ways out |
|---|---|---|---|
| `starting` | Starting… | — | none needed (cached view) |
| `running` | — | — | — |
| `updating` | Updating… | "Your place on this page is kept" | — |
| `update-busy` | Update ready | "Waits until you finish <reason>" | **Force**, Not now |
| `update-waiting` | Update waiting for you | the new permission, in plain words | **Review**, Not now (keeps the old version) |
| `restarting` | Restarting, try t of 5 | when it stopped | Open log |
| `crash-stopped` | Stopped after 5 crashes | "crashed 5 times in 10 minutes" | **Start again**, **Start with default settings**, **Go back to <previous>**, Copy diagnostics |
| `waiting` | Waiting for <module> | the root cause, named once | **Go to <module>** |
| `needs-hub` | Needs a newer Hideout | — | **Update Hideout**, Go back to <previous> |
| `install-failed` | Couldn't install / update | plain cause | **Try again**, Open log |
| `quarantined` | <Module>'s page couldn't be shown | §5.5 | **Start again**, Go back to <previous> |
| `revoked` (v1.9) | Withdrawn ("<Module> <version> was withdrawn") | "Its publisher withdrew this version, so Hideout stopped it." + the publisher's note | **Check for updates**, Go back to <previous>, Turn off <Module>, Copy diagnostics |
| `off` | Off | — | Turn on |

Rules:
- **Withdrawn (`revoked`, v1.9):** the module is stopped (drain and stop, §7.6) and its files,
  data, settings, secrets and grants are kept, as for **disable** (§7.4); it stays enabled.
  Nothing starts it (no Start again, no Turn on; a Turn on from a file, MCP or the CLI is refused
  with `trust.revoked`) until another version is installed or **Go back to <previous>** runs.
  Go back is offered only when a previous version is kept, its source still lists it (§12.5)
  and it isn't revoked itself (a yanked one still runs, §12.4), and is always the user's
  click. **Turn off** disables it: the state is
  `off`, and the row reads "Off · <version> was withdrawn" with **Check for updates** instead of
  Turn on. The publisher's `reason` is drawn on the card only, as plain text (never markup, a URL
  never a link), labelled "Publisher's note:", with C0/C1 controls, bidi marks, overrides and
  isolates and zero-width characters dropped, whitespace runs as one space, and at most 160
  characters (cut on a whole character, "…"); never in the notification, tray, tile, tooltip or
  Apps page row. Copy diagnostics has it in full, those characters escaped (`\u{202e}`). The
  notification comes once per withdrawn version (remembered in the hub's own state), not per
  sign-in; later sign-ins show the card and the tray's red dot only.
- **Start with default settings** renames the settings folder to `settings.bad-<time>` and starts
  the module. The hub needs no knowledge of the values.
- **Automatic rollback:** a module that reaches `crash-stopped` within 10 minutes of an update goes
  back to the previous version by itself and says so, once that succeeded. It does neither when
  that version can't be gone back to (§12.5): the `crash-stopped` card shows, without Go back.
  Going back needs the app's source to keep listing the earlier
  version (§12.4).
- **Root cause once:** a state caused by another module says "Waiting for <module>" and links
  there. The tray shows only the root.
- (v1.10) The tray draws no status line for a `waiting` module: the root's own line (its
  `restarting`, `crash-stopped` and so on) is the one. The `waiting` reason line names the
  root ("Example Link is not running."); the UI name is "Waiting for <root's name>".
- (v1.10) **needs-hub** is found at hub start (the installed manifest's `hub` isn't served, so
  it is read as `manifest.hub`) or at a launch. Nothing starts it: not hub start, an
  activation, Start again or Turn on. **Update Hideout** is the hub's own update (a newer hub
  starts it as usual); **Go back to <previous>** rolls back, then starts it, and is offered
  only with a previous version kept (`module.<id>.previous`).
- (v1.10 clarification, #1096) A `needs-hub` module is **listed, never dropped**: the hub reads
  its manifest's head (§4.1: `id`, `name`, `version`, `hub`) and names it by that `name` on the
  Apps page and in the tray. This holds for every source: an installed catalog or sideloaded
  version (the hub went back a version) and a lab module (docs/hideout-lab.md), which joins the
  lab inventory from its head with nothing granted. Installing or updating to a version whose
  `hub` isn't served is still refused at install step (6) (`manifest.hub`, §7.4) before
  anything changes, so the version that runs stays; that is why `needs-hub` arises only at hub
  start or a launch, and why no "update that caused it" notification exists.
- (v1.11) **Update Hideout** opens the page of the release the module needs: the
  `min_hub_release.url` of the installed version's entry in its own source's accepted catalog
  (§12.4), only when that `url` is allowed (`https://github.com/BanditF/foxglove/releases`, or a
  path below it made of `/` and `A–Z a–z 0–9 . _ ~ + -`, no empty segment and no `..`, at most
  512 bytes) and is a `hideout-v*` release's page (`/releases/tag/hideout-v<version>`).
  Otherwise, and for a sideload or lab module, it opens **no web page** (there is no Hideout
  release to open, and the hub makes no network check to find one): the Update Hideout rows
  say "Built on this PC. A newer app comes with the next build." instead. The hub never opens
  any other link from a catalog. The tray's Update Hideout names no module, so it says that.
  Hideout itself is updated by `scripts/ops/deploy-hideout.ps1`, once per merged batch.

### 7.9 When the hub goes

- Modules notice the pipe close and keep running for a **30-second grace period**, set once.
- The hub restarts itself after a panic or a GPU reset. It reads `run\instances.json` and takes
  back running modules: each reconnects with `initialize` and its original token; the hub checks
  pid and exe hash.
- **Taking back (#986, #1534).** Each record in `run\instances.json` holds the pid, the
  process's start time, its program path (as it was started, at device level, and as a file
  path), the exe's SHA-256 and the launch token. A process is **positively identified** as the
  recorded one only when its pid, start time and program path all match. Renaming the file under
  a running process doesn't change the path it was started from; a record from before that path
  was kept is compared by its file path. Only a positively identified process is ever taken back
  or ended, through a handle to that very process; the hub never ends a process by name or by
  likeness. It is taken back when its module may run, it can reconnect and the file at its path
  still has the recorded hash. (v1.28 clarification, #1575) The record also keeps the version
  the instance runs (a record that names none is judged by the version folder its program is
  in). A taken-back instance whose version is withdrawn gets no channel (§8.4), and one whose
  version can't be judged (none is known, or the registry or its source's catalog can't be
  read) gets none, as consumer or as provider, until a catalog the hub accepts shows it isn't
  withdrawn. Otherwise it is ended: a module no longer enabled or installed, a
  stdio module (its pipes went with the hub), a changed file, or any failure while taking it
  back. Its record goes only once it is seen to end, after one bounded wait. A module that
  should run and was ended this way starts as usual and `module.<id>.relaunched` says so. While
  a module is taken back, or its grace period runs, the hub starts no second instance of it, and
  the restart shows no crash bar, notification or crash count.
- **A copy that can't be accounted for (#1534).** A record whose process can be neither taken
  back nor ended stays, marked with why: `unchecked` (a question about the process failed),
  `unidentified` (no recorded start time, or the program path differs or can't be read; the hub
  never ends it) or `not-ended` (it is the recorded process and ending it didn't work, or the hub
  may not end it). While a record is marked:
  - Nothing starts a second copy, and a marked process is never taken back.
  - A start first looks once more, once, and never on a timer: a copy that is gone lets the
    module start; one now positively identified is ended first; any other stays.
  - The record outlives later hub restarts and removing the module, and is never written over.
  - It goes once the process is seen gone, or the PC restarts: a record from before the PC last
    started names nothing that still runs.
  - The row says that the module wasn't started and the way out: restart the PC.
- **A record file that can't be read (#1534)** isn't an empty one. A starting hub tries to read
  it a few times before it counts as unreadable. The hub keeps a copy of it aside before it writes
  anything in its place, and leaves the file where it is until the new one replaces it; while it
  can't be copied, nothing is written. Until the PC restarts the hub says that it couldn't check
  for apps left running; the way out is that restart. In a file that does read, an entry about a
  job that can't be understood is left out alone; the starting hub keeps a copy of the file as
  it was, where it can, apart from the copy of an unreadable one (#1588).
- **How an app runs (#1529, #1534)** is read from its record. Only a positively identified
  process says ordinary or limited by Windows, and "no such process" or another start time says
  not running. A record file found unreadable since the PC last started leaves modules
  unaccounted for: an earlier copy may run that no record names. Until the PC restarts, only
  ordinary and earlier are then said, and every other module, with a record or without, is not
  checked, never limited and never not running. A failed question, a marked record or an
  unreadable file is **not checked**: the permissions the module could use on its own are then
  marked as not checked, never shown as limited. Where they are already known not to be limited
  (the sandbox setting off, or a grant that runs the module outside), they stay marked not
  limited. A turn-off that restarts the module while apps are unaccounted for says it couldn't
  be checked, and doesn't say the restart applied it.
- **Job Objects across a restart (v1.28 clarification, #1516).** Jobs are made without
  kill-on-close, so the hub going doesn't end its modules (they need the grace period). Windows
  keeps a job's name only while a handle on it is open, so the hub gives a job's processes a
  handle with no access; what they start with handle inheritance holds one too.
  - What a holder can ask for beyond that handle is limited by the job's own security
    descriptor: the hub's user and SYSTEM only, under a mandatory label at the hub's level
    (Medium; High for an elevated hub) with no read, write or execute from below. A process in an
    AppContainer or at Low integrity gets no right on the job: it can do no more than keep it. An
    app outside a container runs as the user, and this does not keep it out.
  - The job can be opened again only while a process in it still holds such a handle: a module
    may close it, and what it starts without handle inheritance holds none.
  - Which processes were given a handle is written to `run\instances.json` by job name. A process
    that still holds the one it was given gets no other, however often the hub restarts (#1588).
  - A restarted hub takes a survivor back with the job it was started in, its caps set again and
    the handle given again to what runs in it. Ending a module ends everything in that job: a
    later stop, turn-off or Remove ends all the module started, before the restart too.
  - The jobs that ended instances left with processes in them are written to
    `run\instances.json`, each with those processes' pids and start times, and stay listed across
    restarts. While the hub runs, Windows tells it when processes start or end in a listed job.
    It then writes them down anew and hands them the job within about a second, once for all the
    notices that arrive in that time; when they can't be listed, or none is found, what was
    written stays (#1588). A starting hub ends the listed jobs of a module that
    is off, no longer installed or has nothing to run. A module that is on keeps them, listed,
    while its manifest can't be read or needs a newer hub (#1588). A later stop, turn-off or
    Remove ends what stays listed.
  - A written job name is opened for a module only if it has the form the hub gives that
    module's jobs: its user (with the hub folder's suffix), the module's id and a number.
  - A job is the module's only while the positively identified process of its record, or for a
    listed job one of the processes written down for it, runs in it. A job the hub itself runs in
    is never used. A new instance never takes a job name still in use. When the name made from
    its instance number is taken, by a job or anything else, it tries a few more of the same
    form with numbers nobody can know beforehand, so it still starts (#1588).
  - A survivor whose job can't be opened (it was started by an earlier Hideout, or no process in
    the job held the handle any longer) goes into a fresh job, nested in the old one (Windows 8
    and later), and is ended through that; what it started before stays only in the old job. If
    Windows refuses the fresh job, the hub tracks the process by its handle and logs that it has
    no job.
  - Limits: the hub can't identify, so doesn't end, what a survivor with such a job started
    before the restart; what an instance left whose own process ended while the hub was away; or
    a listed job in which none of the written-down processes runs any more, because they all
    ended while no hub ran, or before a hub wrote the newer ones down (Windows' notice didn't
    reach it, or it went within that second). It logs what it finds
    of these. A process started for a module by something outside its job (a Windows service, a
    scheduled task) isn't in it.
  - Keeping the job by a second holder process was rejected: one more process to supervise.
- **One supervisor per hub folder.** A second hub on the same folder only shows the first one's
  window; it starts neither router nor supervisor, so it never starts or takes back a module.
- With no hub back within the grace period, each module exits cleanly (lights handed back, the
  Info screen handed back to the firmware).
- Pop-outs reopen at their places (§2.5).

### 7.10 Safe mode and bisect (UX5)

- After three hub restarts in five minutes the hub starts in **safe mode**: only the Apps page,
  no module started, a banner with **Start normally**. Safe mode is a flag the hub sets for itself
  in `hideout.toml`, logged, cleared by **Start normally**. A restart counts when the last run
  ended without a clean exit: the running hub's mark in `run\hub-run.json` is still there.
  Quit Hideout, `WM_ENDSESSION` and a console Ctrl+C or close clear it; a second hub on the same
  folder never touches it (#1033).
- **Find the module that breaks Hideout** (bisect, from safe mode; clarification, #1033,
  `docs/hideout-safe-mode-ux.md`): the hub starts half of the modules **Start normally** would
  start (a module that `requires` another goes with it, as one entry) and halves again. A round
  ends **closed** when the hub closes without a clean exit (the mark above) or the user says It
  closed, and **fine** after 5 minutes open with the PC awake or on It's fine. After a close the
  hub starts with nothing on, and the next round starts only on a click. A clean exit pauses the
  round; an end the hub can't read (no readable `run\hub-run.json`, or Windows started after
  that run did) asks whether it closed by itself. A module on alone in a round that closed is
  named, with Turn off <Module>, Copy diagnostics, Start normally anyway, and Go back to
  <previous> when one is kept; every round fine names none, a close with nothing on names Hideout
  itself. Progress lives in `run\bisect.json` and survives restarts; the result's choice or Stop
  finding clears it, and only Turn off or Go back changes what is saved. The 3-in-5-minutes rule
  is off while a search runs.
- **Held modules (v1.24 clarification, #1517):** in safe mode a module that isn't on in the
  running search round is held: the hub doesn't start it, also not by hand (Turn on, Start
  again, Start with default settings, Go back, an Allow). While `module.<id>.held` (§7.8) is
  set, Hideout hides the buttons that only start it (Start again, Try again, Start with default
  settings, Go back) and says to press Start normally, or Stop finding and then Start normally
  while the search bar offers it. Turn on and Allow still save their choice, and an Allow leaves
  a copy of the app that is open on its own running. Start normally leaves a stopped module
  stopped; Start again, offered once the hold is gone, starts it.
- **Bar note (#1033):** a search shows as a bar at the top of Hideout's pages (a landmark region,
  first in tab order) and in the tray's status line and menu, never as a window of its own.

## 8. IPC

### 8.1 Wire and error codes

- **JSON-RPC 2.0**, one UTF-8 message per line, at most 256 KiB. Foxglove's v1 wire, unchanged.
- Requests have an `id` and get exactly one response. Notifications have none.
- `initialize` comes first on every connection; anything else first answers error 5.
- **Error codes:** JSON-RPC's own (−32700, −32600, −32601, −32602, −32603), then 1 unsupported,
  2 disconnected (provider gone or swapping), 3 busy, 4 timeout, 5 denied, 6 backend, 7 version,
  8 rate-limited. New codes only with a `hub` minor. A refusal's `data.reason` is plain words for
  the UI.
- A method no module provides answers −32601. A provided method whose module isn't running answers
  2 (after activation by `call`, if declared).
- A call with no answer fails after 30 s on the caller's side (error 4). A result that arrives
  after that is dropped, and the id is free again.
- **Request ids (v1.2):** an `id` is unique among the requests in flight on one connection. A
  request whose id is already in flight is not routed. The hub answers it with error -32600,
  `data.id` `rpc.duplicate-request-id`, and **id null** (an echoed id would be taken for the first
  call's answer). The first call is unaffected and gets its own response. An id may be reused once
  its response (a timeout included) has been sent.
- **Oversized line (v1.2):** the hub does not buffer past 256 KiB (262,144 bytes). It sends error
  -32600, `data.id` `rpc.frame-too-large`, id null, then closes that channel. For a module's
  channel the supervisor counts it as one crash toward the crash bar (§7.7); an outside tool is
  just disconnected.
- A line that isn't valid JSON answers -32700 with id null.

### 8.2 The router pipe and who connects

- **`\\.\pipe\hideout-<user>`**, `<user>` = `%USERNAME%` keeping ASCII letters, digits, `-`, `_`.
  Current-user ACL, `PIPE_REJECT_REMOTE_CLIENTS`.
- **One name per hub folder (clarification, #1010).** The name above is the default hub
  folder's (`%LOCALAPPDATA%\Hideout`), unchanged. A hub on any other folder (`HIDEOUT_CONFIG_DIR`
  or `HIDEOUT_HOME`, a lab or test hub) appends `<suffix>` = `.` and 16 lower-case hex digits:
  FNV-1a 64 of the folder's key, its canonical path when it exists (else its absolute path),
  without `\\?\`, lower case, `/` separators, no trailing `/`. So a lab hub serves
  `\\.\pipe\hideout-<user><suffix>` and never meets the user's hub. An override that names the
  default folder is the default hub, with no suffix. The same `<user><suffix>` names the hub's
  other per-user objects: the `foxglove-<user><suffix>` alias, the lab-only
  `hideout-capture-<user><suffix>` (#1008) and `hideout-lab-<user><suffix>` (#1014) pipes, the
  single-instance and supervisor locks, and the modules' Job Objects; `<suffix>` is also part of
  its saved secrets' names (§7.4). A module never derives
  the name: it opens `HIDEOUT_PIPE` (§7.5), which the hub sets to the pipe it serves. An
  outside tool that wants a lab hub is given that hub's name.
- **Modules** connect with their launch token.
- **Outside tools** (`foxglove-cli`, the `hideout` CLI, `hideout mcp`, scripts) connect without a
  token. Each is granted the free set until the user allows more in the tool dialog (§6.4); a
  refused call is answered with words that say what to do next (R2, R3, R4, R5 of §6.4).
  The user takes back what a tool was allowed with Forget on the Apps page (§6.4); no pipe
  method does that.
  Whatever the hub remembers for one is keyed by its program file and that file's hash (§6.4),
  never by the name it sends.
- **Tool identity is read lazily from one handle (S1).** The router opens one process handle
  on the pipe's client when it accepts the connection. The admission check (token) and the
  program's identity (path, then a size- and time-bounded SHA-256 re-checked against the path)
  both come from that handle, so a reused process id cannot mix them. The file that is hashed
  must be the one Windows says the process image was mapped from (asked on that handle, with
  the file opened for execution); otherwise there is no identity. That includes a program the
  hub may not query (an elevated or protected one) or whose file it may not open for execution
  (most packaged apps). The program is read only when the first line is an `initialize` without
  a launch token; an app's connection is never read or hashed.
  The tool dialog and `tools.json` protect against a program that only speaks the pipe protocol;
  a program running as the user can edit `tools.json` or operate the hub window, and Hideout does
  not defend against that.
- **Legacy stdio plugins** (`transport = "stdio"`) are bridged by the hub.
- **The bridge carries panels (v1.4).** A bridged connection is the module's connection: the
  hub reads its identity from the bridge, not a token, and treats its messages as any module's.
  `ui.register` and `ui.patch` from the plugin, and `ui.event`, `action.invoke`, `settings.set`
  and `ui.visibility` to it, pass unchanged. A bridged plugin MAY skip `module.ready`; calls to it
  are delivered without it, and the hub counts it ready once its `initialize` is answered, so
  the 30 s ready timer (§7.5) never ends it (clarification, #1001). Its panels are the
  `[[ui.panels]]` of its `module.toml` (§4.10).
- **Client identity (v1.3).** What an outside tool is comes from the signed catalog, not from
  what it calls itself. An MCP client is a catalog entry with `kind = "mcp-client"`; the
  `mcp:<client>` name prefix (§9) is a lab-only fallback until the catalog lists clients (H2.2).
  The first-party `hideout` CLI, the only client that may hold `modules.manage` without asking,
  is identified by its exe hash in the signed root catalog, checked at `initialize`.
- **Who checks `initialize` (v1.3).** The pid and exe-hash check at `initialize` (§7.5) is the
  supervisor's (H2.5), which started or recognises the process, not the panel host's. Until the
  permission dialog exists, routers keep the lab-only behaviour: approval by name.
- The old `\\.\pipe\foxglove-<user>` is served as an alias once `foxglove.exe` no longer owns it
  (§8.6).
- **No network listener** in the hub. Loopback WebSockets stay opt-in adapters inside modules,
  with a per-install token. (v1.12) The one exception is a module's own granted loopback
  listen, which the network broker opens for it (§8.10): `127.0.0.1` only, the port its grant
  names, and the connections go to that module alone. Tailnet exposure is Vulpes-only and MUST NOT forward to the hub's
  pipe.

### 8.3 Routing (control plane)

- **Methods** go to the module that provides them (§6.3). Foxglove v1 names keep their meaning
  (`lighting.*` → `hideout.lights`, `screens.*` → `foxglove.screens`, `art.*` → `foxglove.art`),
  so existing plugins and `foxglove-cli` work unchanged.
- **Facts** go through the hub's cache: modules publish with `facts.set`, subscribers and panels
  get `facts.changed`. Fact patterns are owned like method areas (#1150): a module that isn't
  first-party registers a `facts` pattern only when its manifest (which the hub has read)
  `provides` a covering `facts:<pattern>` (§4.5); `module.*`, `hub.*`, `apps.*`, `mic.*` (a bare
  `apps` too) and `*` are never registered and `device.*` only by a first-party module. A module
  with no catalog entry (adopted, sideloaded or private) also gets no first-party area but
  `gpu.*`, and that only while it holds the user-granted `provide:gpu.*` (§8.9); nothing a
  root-signed catalog assigns to another module (first registration does not win); and nothing
  another such module would also qualify for (both are refused, `permission.provider`; a
  bare declaration without the grant counts for nothing). A registry reload drops a fact route
  no longer allowed. A `facts.write:<pattern>` grant is the user's own and still writes into an
  area whose route was refused or revoked (v1 semantics); the route only decides who is the
  registered owner. While a route stands, only its owner writes the keys it covers: another
  holder's `facts.write` does not (#1466). A module with no catalog entry registers no area
  another module was granted `facts.write` into: what the user allowed is not shut out by a
  declaration. A program outside Hideout never writes a fact of the free read set (§6.4),
  whatever it was allowed. `facts.set` needs `facts.write:<pattern>` covering the key, or a registered
  pattern the manifest's `facts:` provide covers (§8.8); registering alone writes nothing,
  except that a first-party module owns the patterns it registered (the link's `device.*`, which
  `facts.write` never covers, §6.6). (v1.26) None of that writes a key covered by a
  `facts.write` the app asks for and isn't allowed (§6.4), and a registration covering only
  such keys holds nothing against another app's. When that comes about (Turn off, a voided
  grant, an update that newly asks), the hub removes each value the app wrote there since the
  hub started (`facts.changed` with `null`).
- The hub carries control and status only. Fast data uses channels.
- **Host services (v1.12)** are methods the hub answers itself: the network broker `net.*`
  (§8.10) and the microphone `audio.inputs.*` (§8.11); (v1.13) also the app watch's
  `apps.watch` (§8.12). No module may provide them (§6.3: they are
  rejected at `module.register` with `permission.provider`), and a hub without one answers
  −32601. `mic.*` facts are the hub's: `facts.set` on one is refused (error 5). A module's
  notification whose name is hub-owned (`net.*`, `audio.inputs.*`, (v1.13) `apps.*` and
  `app.window.*`, (v1.14) `lease.closed`, `facts.*`, `channel.*`,
  `ui.*` beyond `ui.patch` and `ui.badge`, `module.*` beyond `module.ready`,
  `module.idle` and (v1.52) `module.log` …) is dropped, never forwarded to a lease holder (§8.5) or broadcast: a module
  can't forge another stream's `net.data` or a `mic.*` change.

### 8.4 Direct channels (data plane)

- A provider declares channels (`provides = ["channel:<name>"]`, `channel.offer:<name>`).
  (v1.26) The declaration offers the channel unless the app asks for `channel.offer:<name>`
  and isn't allowed it (§6.4). `module.register` then lists the channel under `rejected` with
  `permission.provider`; an Allow serves it without a second registration.
- A consumer calls `channel.open {module, channel}`. The hub checks `channel.open:<module>/<channel>`,
  then calls `channel.create {channel, consumer, nonce}` on the provider. The provider creates a
  one-time named pipe with a current-user ACL and answers `{pipe}`. (#1518) `consumer` is for
  the provider's log only: `module:<id>`, or `tool:` and the program's own name, cleaned to one
  line and at most 40 characters; a provider decides nothing by it.
- The hub returns `{pipe, nonce}` to the consumer and steps out.
- The consumer connects and sends the nonce first. Then frames flow directly:
  `u32 little-endian length` + payload. Either side closing ends the channel.
- **A channel taken away (v1.24, #1470; more cases v1.25, #1534).** The frames never pass
  through the hub, so only the provider can end a stream. The hub tells it to with
  `channel.closed {channel, consumer_pid?, reason: "revoked"}`, where `consumer_pid` is the
  one `channel.create` carried. The provider MUST close every pipe of that channel it made
  for that consumer, connected or still waiting for it, and MUST NOT send it another frame;
  a pipe it made with no consumer process is closed whatever `consumer_pid` says. A provider
  with no such pipe ignores the message. It grants nothing and has no answer. The hub sends
  it for a channel it handed out:
  - when the user forgets a program outside Hideout: every channel that program file was
    handed under what it lost;
  - (v1.25) when an app may no longer open it (its `channel.open:<module>/<channel>` was
    taken away, its running version was revoked, or the app was removed), whether or not the
    app still has a connection to the hub;
  - (v1.25) when the provider may no longer offer it (neither a `channel.offer:<channel>` it
    holds nor its declared `channel:<name>` offers it, §4.5; (v1.26) the declaration counts
    as §6.4 says), for every consumer, the panel host included.
  The hub checks again when the provider answers `channel.create`: a consumer that may no
  longer open the channel is refused (error 5), a channel the provider may no longer offer is
  answered as one it doesn't have (−32601), and in both cases the provider is told
  `channel.closed` for the pipe it just made. (v1.25) While an app's running version is revoked
  (§12.4), none of its connections gets a new channel, as consumer or as provider: neither one
  it had at that moment nor (v1.26, clarification) one it makes afterwards. This ends, for
  connections made from then on, when an accepted catalog no longer revokes the withdrawn
  version, whichever version is installed (v1.28 clarification, #1575), or when the hub starts
  a version that isn't revoked. In the second case a process of the withdrawn version that
  hasn't ended stays refused, and its launch token opens no new connection. The hub keeps
  track of a bounded number of handed-out channels: 16 for one app or one program file and 256 in all (the
  panel host counts toward the total only). Past 16, that consumer's oldest is ended the same
  way. Past 256, the oldest of whoever holds the most is ended, the panel host counted
  separately for each app that provides to it. When a provider's connection ends, the hub
  forgets the channels that provider made: its pipes are gone with it.
- **What the hub does not end.** A channel handed out before the hub restarted is not on its
  list. A program file that changed, or a 65th Allow that dropped the oldest answer, ends
  none of that program's channels: the answer is gone and the program is asked again, but a
  stream that is open lasts until either side closes it (the same holds for a lease). Both
  SDKs close the pipes their `serve` helpers made by themselves; a provider that makes its
  pipes another way does it in its notification handler. A provider older than v1.24 ignores
  the notification: its stream stays open until either side closes it. The notification has
  no answer, so the hub does not learn that a stream ended, and nothing may report one as
  closed for a provider older than v1.24.
- **The channel's wire (v1.4, #977).** Written down from the first SDKs; no new message.
  - **Pipe name.** A provider answers `channel.create` with `\\.\pipe\hideout-ch-<rest>`:
    exactly that prefix (the local machine, lower-case `pipe`), then one or more ASCII letters,
    digits, `.`, `_` or `-`, at most 256 characters in all (a contained provider: the second
    form, below, v1.10). The SDKs make
    `hideout-ch-<pid>-<n>-<module>-<channel>`. The hub checks the answer before passing it on:
    any other `pipe`, or none, answers the consumer error 6 (backend) with `data.id`
    `channel.pipe`, so a consumer is never sent to another machine's pipe or to the router's.
    A consumer MUST NOT connect to a name that fails this rule, and connects with
    identification-level impersonation only.
  - **One time.** The pipe is created with one instance, the first-instance flag, remote
    clients rejected, and a current-user-only DACL (one allow ACE, the user's SID; as the router
    pipe, §8.2). It takes one client ever: the provider never makes a second instance, so a
    second connect fails (pipe busy while the first holds it, not found after). A new channel
    needs a new `channel.open`.
  - **Nonce.** The consumer's first frame is the nonce's UTF-8 bytes (the hub's nonces are 32
    lower-case hex digits). The provider reads at most 256 bytes for it and compares in
    constant time. A missing, longer or different first frame closes the pipe at once, with no
    answer, and the channel is spent. Nothing acknowledges a good nonce: frames simply flow.
  - **Deadline.** The provider waits at most 30 s (the call timeout, §8.1) from its
    `channel.create` answer for the consumer to connect and send the nonce, then closes the
    pipe.
- **Who the pipe is for (v1.10, #1092).** Additive fields; a side that doesn't send them is
  treated as before (the nonce decides).
  - `channel.create` carries `consumer_pid` (the consumer's process id when the hub knows it:
    the router pipe's client, a bridged child, or the hub itself for its panel host) and, when
    the consumer runs in an AppContainer (§7.7), `consumer_sid` (its SID, from its token).
  - The provider's pipe lets `consumer_sid` in, and only it: an allow ACE with client rights
    (`0x0012019B`, no create-instance) and a Low mandatory label, which an AppContainer needs to
    open it. Without `consumer_sid` the DACL is the user's alone and no label is set.
  - On connect, before it reads a byte, the provider admits only `consumer_pid`
    (`GetNamedPipeClientProcessId`), or without one only a client whose token has
    `consumer_sid` (a token it can't read is a refusal). Anyone else is dropped and the
    channel is spent, as for a wrong nonce.
  - The grant (`channel.open`'s result, the panel host's answer) carries `pid`, the provider's
    process id when the hub knows it. The consumer opens the pipe with client rights only and
    identification-level impersonation, and sends nothing, the nonce least of all, unless the
    pipe's server is that process (`GetNamedPipeServerProcessId`), as a module checks
    `HIDEOUT_HUB_PID` (§7.5). The SDK's `connect_to` and the panel host do.
  - **A contained provider's pipe.** An AppContainer may make pipes only in its own
    namespace: it creates `\\.\pipe\LOCAL\hideout-ch-<rest>`, which every other process opens
    as `\\.\pipe\Sessions\<session>\AppContainerNamedObjects\<its SID>\hideout-ch-<rest>`, and
    answers `channel.create` with that full name (at most 256 characters; the SDK cuts the
    end of `<rest>`). This is the second form of a channel pipe name: the session in digits
    (no leading zero), the SID `S-1-15-2-` and dash-separated digits, then exactly one segment,
    `hideout-ch-` and `<rest>` by the rule above. Its pipe is Low by Windows' rule (made by a
    Low process).
  - **The whole name, strictly (#1092 review).** Both forms are parsed in full: the exact
    prefix, then exactly one segment. No further `\` or any `/`, no `.` or `..` segment, and
    `<rest>` doesn't end in `.` (Windows drops a trailing dot). Nothing Windows could normalise
    into another path passes, a remote UNC share least of all (opening one would send the
    user's credentials). A second-form name counts only in the reader's own session: the hub
    checks its session, and a consumer checks its own. As defence in depth, a consumer opens
    only a name that `GetFullPathNameW` leaves unchanged under `\\.\pipe\`, at identification
    level (`SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION`). The vectors' table states the
    reader's session (`"session": 1`).
  - **The router's check.** A contained provider's answer passes only in the second form with
    its own SID (from its token) in the hub's session, and a provider outside a container only
    in the first form: no provider can send a consumer to another module's pipe.
  - **Frames.** Both directions may carry frames; what they mean is the channel's own
    business. A payload may be empty and is at most 64 MiB; a longer length prefix closes the
    channel unread. A stream that stops inside a length prefix or a payload ends the channel;
    the whole frames before it count. Panel stream frames (below) are payloads with their own
    4 MiB cap.
- **Panel stream frames** (§5.4) are binary, never JSON. Each payload is a 12-byte header and a
  body. Header, little-endian: `u8 kind`, `u8 flags` (0), `u16 width_or_count`, `u16 height`
  (0 unless `kind` 1), `u16 reserved` (0), `u32 seq`.
  - `kind` 1, **image:** raw RGBA, 8 bits per channel, `width × height × 4` bytes, row-major.
  - `kind` 2, **canvas (packed LED array):** `count × 4` bytes of RGBA, one per shape in the
    order the canvas declared them.
  - `kind` 3, **text:** UTF-8 bytes to append. `width_or_count` (v1.1) is the UTF-8 byte length
    of the text body; `height` is 0. A mismatch drops the frame like any other length mismatch.
    (v1.5) A text frame MUST end on a character boundary: a sender splits long text between
    characters, never inside one. A body that isn't whole UTF-8 is dropped like any bad frame
    (as v1.1 readers already did) and counted in the log, never drawn. The same frames feed a
    `markdown` stream.
  - A frame whose body length doesn't match its header is dropped.
- The hub's panel host opens streams the same way (§5.4) and is just a channel end.
- Realtime paths (scene to keyboard LEDs, key events to the overlay, art pushes, LED wizard
  frames, live previews) are channels; the hub only grants them (design §4.6 table).

### 8.5 Connections, leases and liveness

- Anything a connection holds ends when it ends: lighting leases, Info screen holds, GPU tenancy,
  subscriptions, app watches, channels (a provider's: the pipes it made go with it; a stream a
  consumer holds open does not end with the consumer's hub connection, §8.4).
- Liveness is the connection, not a heartbeat.
- **Leases (v1.3).** A lease is an id (`lease`) a provider hands out in a call's result, for
  example `lighting.lease {...}` answering `{lease}`. The hub records the connection that made
  the call as the lease's **holder**, keyed by provider and lease id.
- **`lease.closed` (v1.3).** When a lease ends, the hub sends its provider the notification
  `lease.closed {lease, reason}` so it can drop the state behind it. `reason` is
  `"disconnect"` (the holder's connection ended), `"released"` (the holder gave it back with the
  provider's release call, a method named `<family>.release` with `lease` in its params; the hub
  forwards that call first, then sends `lease.closed`) or `"revoked"` (the hub ended it, for
  example when the holder's permission was withdrawn, or (v1.17) the user's Resume). Each
  lease sends it once. A provider
  whose own connection ended gets nothing on it and its leases end with it; (v1.14) see
  provider restart below.
- **Who holds them (v1.17, #1142).** While any lease at a provider is live, the hub keeps the
  fact `module.<provider>.lease_holders` = `{"<family>": ["<name>", ...]}`, the family being
  the handing-out method without its last part (the `<family>` of `<family>.release`), each
  holder once, sorted, by the name people know it by: a module's display name (§4.1), a tool's
  `initialize` name, hidden characters dropped (as a module's name, §4.1) and cut at 32
  characters. Never lease ids or a caller's reasons. It is removed when the last lease there
  ends. Readers hold `facts.read` on it like any `module.*` fact; a provider reads its own to
  name who holds it. (v1.21) The list also has the names the provider itself reported with
  `lease.holders {family, names}` (M → H) for callers that reach it outside the hub; they are
  cleaned the same way, merged with the hub's own (each name once, sorted), and dropped with
  the provider's connection. They are the callers' own words, so a reader shows them as
  names only. (v1.23) `lease.holders` may also say `owed: true`: the provider still owes the
  family a resume (the last one failed). With no names anywhere the family is then kept as
  `[]` instead of removed, which the tray reads as "Resume is still worth offering"; it is
  never "held by someone", and names from any provider replace the `[]` as usual. It ends
  with the provider's connection. (#1518) Readers show a holder name as text and decide nothing
  by it; a typed holder is not planned until a reader needs to act on the kind.
- **Resume (v1.17, #1142).** The user can end every live lease of one family at a provider at
  once: from the hub's tray (for a family the hub has words for, `wallpaper-engine`: *Resume
  wallpapers*), or in the provider's own page, which calls `lease.end {family}` (M → H); the
  hub ends only the calling module's own leases and answers `{ended}`, the number. Each lease
  closes with `lease.closed {reason: "revoked"}`. Holders aren't told; their next call naming
  one answers `lease.unknown`, which a holder MUST treat as ended. There is no time limit on a
  lease: it lasts while its holder's connection does, until released or ended. (v1.18) After the
  hub's own Resume (the tray's) it also sends the provider the notification `lease.end
  {family}` (H → M), once the `lease.closed` notices: the provider ends the holds it keeps
  outside the hub (Foxglove: its local API's callers), so the tray's Resume ends the same
  pauses as the provider's own page.
- **Lease ids (v1.14, #1229).** Every routed caller reaches a provider over the hub's one
  connection, so the provider can't tell callers apart; the hub does, by the rules below. The
  hub keeps no lock while it calls out: the router decides and returns the messages, the driver
  sends them after.
  - *The id.* A lease id is a JSON string of 1 to 128 bytes with no control characters. A
    provider MUST NOT hand out the same id twice on one connection, and SHOULD make ids
    unguessable (64 random bits or more), though the hub's check below doesn't rely on it. A
    `lease` that isn't such a string isn't a lease to the hub: it is passed through, never
    recorded, checked or closed. A provider serving leases through the router MUST use
    string ids.
  - *Only the holder names it.* A routed call whose params carry a string `lease` is forwarded
    only when the calling connection holds that lease at the provider the call routes to (any
    method, not only `<family>.release`). Otherwise (never handed out, ended, another caller's,
    another provider's, or the provider isn't running) it answers −32602 with `data.id`
    `lease.unknown`, and nothing is forwarded or started. A guessed id is worth nothing.
  - *A reused id.* A result whose `lease` another connection holds live at that provider is not
    passed on: the caller gets error 6 with `data.id` `lease.reused`, and the first holder keeps
    the lease (nothing is closed: the provider gave out one id twice). The holder getting its
    own id again is no change.
  - *A holder that left meanwhile.* A result that hands out a lease to a caller whose
    connection ended while the call ran is closed at once: `lease.closed {reason:
    "disconnect"}` to the provider that answered.
  - *Provider restart.* When a provider's last connection ends, its live leases end. Holders
    aren't told; their next call naming one answers `lease.unknown`. A provider MUST treat
    every lease it handed out through a connection as ended when that connection ends. The
    hub also keeps the ids (at most 1,024 per module; past that the oldest are dropped, logged)
    and sends `lease.closed {lease, reason: "restart"}` for each to the module's next
    connection when it sends `module.ready`, before any waiting call is forwarded to it, so a
    provider process that outlived its connection (a link that reconnects) drops them too. A
    fresh process that never knew an id ignores it. The ids are forgotten when the module
    leaves the inventory. During a swap (§7.6) the new instance already holds the module, so
    nothing ends then. A `lease.closed` due while no connection of the provider is ready (a
    new instance is starting) waits with these and goes at its `module.ready`.
  - *By-name params.* A routed call's params are an object (or absent); positional params
    answer −32602 and are not forwarded, since they could carry a lease past the check above.
    Only the top-level `lease` key is a lease to the hub.
  - *Reasons.* `disconnect`, `released`, `revoked` and `restart`. A provider MUST treat a
    reason it doesn't know as ended; a minor may add reasons.
  - *Forgery.* `lease.closed` is a hub-owned name (§8.3): a module that sends it, as a
    notification or with `to:`, is dropped, so no module can make another provider end a
    lease.
  - *A cap per caller (v1.15, #1120).* A provider sees every routed caller as the hub's one
    connection, so its own per-connection cap would be shared and one caller could fill it: the
    hub caps instead, at 16 live leases per caller (its caller key, as the in-flight caps count)
    per provider. A result that would go over answers error 8 `lease.limit` and the provider
    hears `lease.closed {reason: "revoked"}` for that lease; a provider keeps only a backstop
    for all routed callers together (Foxglove: 64).
- **Wallpaper Engine's pause (#1120).** Foxglove serves `wallpaper-engine.pause`,
  `wallpaper-engine.release` and `wallpaper-engine.status` on its pipe (permission
  `wallpaper.control`, never over MCP) with the lease rules above; (v1.15) its legacy module
  serves them through the router too, with string lease ids: `lease.closed` (any reason) ends
  that lease, a `release` the close overtook still answers what ending it did, and the hub
  link dropping ends every routed lease, so a dead caller never leaves the wallpaper paused.
  The `wallpaper-engine` service module (H6.2) later serves the same methods with no change
  for callers.
- **No new lease for a withdrawn version (v1.28 clarification, #1575).** A lease a provider
  returns to a connection of a withdrawn version, whenever the call was made, is not that
  connection's: the provider hears `lease.closed {reason: "revoked"}` for it and the caller
  gets error 5.
- **Revoked holders (v1.6).** When an accepted catalog revokes the running version of a module
  that holds leases, the hub ends each of them with `reason: "revoked"` before it stops the
  module; the disconnect that follows sends nothing more for them. (v1.28, #1584) From then on
  no connection of that version, one it makes while withdrawn included, is sent a provider
  event (broadcast or `to` a lease), `facts.changed` or `app.window.*`. What tells it that
  something it holds or serves ended (`lease.closed`, `channel.closed`, `net.closed`) still
  reaches it.
- **Narrowed holders (#1534).** A lease lives only while its holder has the permission it was
  got with. With each lease the hub keeps what the call that handed it out needed, read from
  that call's own params (a `gpu.request {class: "chat"}` lease needs `gpu.request:chat` or
  `gpu.request:any`), together with what a lease the call named needed. When a connection's
  grant narrows (Turn off, a narrowing of `inventory.json` after an update, a voided approval
  or an edit, or Forget), each lease it holds under a permission it no longer has ends at once
  with `reason: "revoked"`; its other leases and other holders' leases stay. A call waiting for
  its provider to start is checked again before it is sent: the caller gets error 5 and the
  provider never sees it. A call under way finishes, but if the caller no longer holds what it
  needed, a lease in its result is not the caller's: the provider hears `lease.closed {reason:
  "revoked"}` for it and the caller gets error 5. A lease got by a call that needs no
  permission is not affected. (v1.26) A `lighting.lease` method is such a call for an app that
  never asked for `lighting.lease`; for one that asks, the permission counts as what the call
  needed, so these rules hold for its lease (§6.4).
- **Addressed events (v1.3).** A provider event whose params carry `to: <lease>` is delivered
  only to that lease's holder, whatever permissions other connections hold. An event to a lease
  the hub does not know (ended, never handed out, or another provider's) is dropped. (v1.28) An
  event that takes a permission (`devices.changed`: `devices.read`; `key.event`: `key.events`;
  `gpu.changed`: `gpu.status`) reaches the holder only while it holds that permission, judged as
  for the broadcast form, whatever the lease was got with: otherwise the hub drops it. The lease
  itself stays (its end is the rule above), and such events arrive again once the permission is
  held. Events without `to` are broadcast to the holders of the event's permission, as before.
  (v1.28, #1584) A `to` that is present decides the audience whatever its value: one that is
  not a lease id string (`null` included) names no lease, and the event is dropped, never
  broadcast.
- **Who may send (v1.28, #1584).** The hub passes on a module's event, addressed or broadcast,
  only while all of this holds for the connection that sends it: it has sent `module.ready`
  (§8.2; the bridge says it for a bridged plugin), its version isn't withdrawn (§12.4), the
  module may provide the event's name (§6.3, as for registering it) with what the connection
  holds now, so a grant switched off covers nothing until it is allowed again, and no other
  module's route covers the name. Anything else is dropped without an answer. For an `adopted`
  module (no catalog entry, §6.3) an event therefore passes only if its name is under a
  `method:` line of its manifest's `provides`: a manifest that lists only exact call names
  sends no event under any other name. `module.ready`, `module.idle`, (v1.52) `module.log`,
  `ui.patch` and `ui.badge` are messages to the hub, with their own rules.

### 8.6 Discovery

- **There is one endpoint.** A client finds the hub by opening its fixed pipe; if it isn't there,
  the hub isn't running.
- A module learns that a provider is there from the `module.<id>.state` facts, never by polling.
- Modules come only from manifests in configured module sources (§13.4). The hub has no built-in
  list.
- **One-owner rule (pick G):** at start, `foxglove.exe` and `hideout.exe` each try the other's
  pipe. If the other answers, the starting app asks it to show its window, then exits.
  (v1.19) Built for the app's side, in this order, every doubt starting normally: `foxglove.exe`
  first verifies who serves `foxglove-<user>` (the server's process, never a reply, §8.7's
  `owner` check) and only over that same verified connection initialises as a tool asking
  `facts.read:module.foxglove.state`. It defers to the hub only when that fact is `"running"`
  (the row of a module-mode Foxglove that is up); any other value, a refusal, a timeout or an
  unverified server starts the app as before. A start by hand (no `--tray`) then sends
  `hub.show {id: "foxglove"}` before it exits 0; a `--tray` start exits quietly. The opt-in is
  module mode itself: with it off the hub's row is not `running`, so nothing defers.
  (#1705) The way back: while an app that can run on its own is on in Hideout, the tray offers
  **Run Foxglove on its own**. One press saves the row off first (if that fails nothing else
  happens), stops the app inside the hub, and only once its process has exited starts the same
  installed program with `--tray` and no `HIDEOUT_` environment values. Before that start the hub
  lets go of the `foxglove-<user>` alias if it serves it, so the copy can take the name, and a hub
  that was not started at sign-in sets its sign-in event, so the copy does not wait for it. A copy
  that is open already is left as it is, with the row off. An app that doesn't close, or a start
  that fails, is said in a notification with the next step. Neither Startup entry is read or
  written.
  (#1703) The hub's side, when it starts while an app that is on has a standalone copy open: the
  app is not started beside it. The row is saved on and held, then a verified copy is asked to
  quit over that verified connection (`app.hand_over`), and the app starts once the copy has gone.
  A copy that stays (it refused, did not answer, or its server did not check out, which is never
  asked) gets the **Start again** note, also as a notification while the hub's window is hidden.
  Nothing is started; at a hub start the row stays on, so the next start tries again. A Turn off
  during the wait wins. The same step runs for a Turn on while a copy is open, and for **Start
  again**; one of those that fails saves the row off. Neither Startup entry is read or written.

### 8.7 Versioning

- **`hub`** (this contract, `MAJOR.MINOR`): manifests, the inventory, catalogs, the panel
  vocabulary and the hub messages below. (v1.19) Spec 1.19 is `hub` 1.4: the hub message
  `hub.show` (§8.8); an older hub answers it -32601. (v1.20) Spec 1.20 is `hub` 1.5: the notification
  `facts.demand` (§8.8); an older hub never sends it, so a provider that needs it asks for `hub = "1.5"`. Spec versions and `hub` move separately: spec 1.0 to 1.3
  are `hub` 1.0; spec 1.4 is `hub` 1.1 (a new setting kind and key), and so is spec 1.5 (only
  optional panel props and stream rules, no manifest key), and so is spec 1.6 (hub window rules
and a hub-owned `hideout.toml` table, no message or manifest key). The hub answers `initialize`
  with its own `hub`. (v1.10) Spec 1.7 to 1.9 stay `hub` 1.1; spec 1.10 is `hub` 1.2 (the
  manifest key `[limits]`). A hub 1.2 reader accepts `1.0`, `1.1` and `1.2`. (v1.11) Spec
  1.11 stays `hub` 1.2: its one addition is an optional catalog entry field, which a reader
  that doesn't know it ignores (catalog entries ignore unknown fields, §12.4). (v1.12) Spec
  1.12 is `hub` 1.3 (the host services' messages, §8.10, §8.11). A hub 1.3 reader accepts `1.0`
  to `1.3`. (v1.13) Spec 1.13 stays `hub` 1.3: `apps.watch` is Foxglove API 1.3's call, which
  modules already make, and a hub without it answers −32601, which its callers take as "can't
  say" (§8.12); no manifest key. (v1.14) Spec 1.14 stays `hub` 1.3: a new `lease.closed`
  reason, which providers take as ended, and two refusals of calls naming a lease the caller
  doesn't hold (§8.5); no message and no manifest key. (v1.15) Spec 1.15 stays `hub` 1.3: one
  more refusal, `lease.limit` (§8.5). (v1.16) Spec 1.16 stays `hub` 1.3: the `action` slot and
  the `tray` source were in the vocabulary since 1.0; it adds hub behaviour only (§4.6, §5.1).
  (v1.19 to v1.30) Spec 1.19 is `hub` 1.4 and 1.20 is `hub` 1.5 (above); spec 1.29 is `hub` 1.6
  (`[[launch]]`, the button prop `launch`, §4.11); spec 1.30 is `hub` 1.7 (the `label` of a
  `[[launch]]`, §4.11). (v1.31) Spec 1.31 is `hub` 1.8 (the button targets `apps` and
  `panel:<id>`, the new `slider` and `color` props and `secret`, §5.2). (v1.32) Spec 1.32 is `hub`
  1.9 (the `send` prop of `text_input` and the button target `panel:<id>#<node id>`, §5.2).
  (v1.33) Spec 1.33 is `hub` 1.10 (child pages, §5.10, `follow_end`, §5.2, and `panel` and
  `node` on `channel.create`, §8.4). (v1.34) Spec 1.34 is `hub` 1.11 (`split`, `diff`, `pick`,
  `report`, `home` and `follow_end` on a split's first pane, §5.2, and a group's `new`, §5.10).
  (v1.35) Spec 1.35 is `hub` 1.12 (`send` on a one-line `text_input`, `keys` on `tabs` and the
  button target `here#<node id>`, §5.2, and `rows` on streamed text, §5.4). (v1.36) Spec 1.36 is
  `hub` 1.13 (the `[dev] on` key of `hideout.toml`, §12.6; no message and no manifest key).
  (v1.37) Spec 1.37 is `hub` 1.14 (`hosted` and `address` of a `[[launch]]` entry, §4.11,
  `[[launch]]` in a `service` app file, §3, two keys of `hideout.toml`, §7.3, and the facts
  `module.<id>.launch.<entry>`, §7.8). (v1.38) Spec 1.38 stays `hub` 1.14: a row's `action`
  and `ui.child.action` (§5.10) are additive, so no app needs to ask for them. (v1.55) Spec 1.55
  is `hub` 1.19 (`asks` on a `column`, §5.2: a module that declares `hub = "1.19"` or later gets
  a card that asks only from it; for an older `hub` the layout rule stays; no message, manifest
  key or error id). (v1.56) Spec 1.56 is `hub` 1.20 (`opens: "child:<id>"` on a page `button`,
  §5.2; an older hub refuses the panel, so an app that uses it declares `hub = "1.20"`).
- **Method-family APIs** (`api`): Foxglove's local API (1.13 today), Vulpes's (1.0 when built).
  A provider declares its API version in `module.register`.
- A minor only adds (methods, optional fields, events, manifest keys, node types, permissions).
  Unknown fields in messages are ignored (not in manifests, §4.1).
- A major breaks. The hub serves N and N−1 for one release cycle.
- "Served" = same major, server minor ≥ client minor.
- Schemas are generated from the Rust types (`schema/hideout-v1.json`) with pydantic models for
  Python, and a golden drift test.

### 8.8 Message reference

Every message named in this spec. "M" = module, "H" = hub, "T" = outside tool, "C" = any client.

**Lifecycle**

| Message | From → to | Kind | Params | Result | Needs |
|---|---|---|---|---|---|
| `initialize` | M → H | call | `{id, version, instance, token, hub, api}` | `{hub, api, granted, settings_dir, data_dir, safe_mode}` | a valid launch token |
| `initialize` | T → H | call | `{client: {name, version}, hub?, api, permissions}` | `{hub, app, api, granted}` | approval once per tool |
| `ping` | C → H | call | `{}` | `{}` | — |
| `module.register` | M → H | call | `{methods: [pattern], facts: [pattern], channels: [name], apis: {family: "MAJOR.MINOR"}}` | `{rejected: [{item, error}]}` | `provide:` and `channel.offer:` for each; catalog (§6.3); (v1.26) a declared channel as §6.4 says |
| `module.ready` | M → H | notification | `{instance}` | — | — |
| `module.drain` | H → M | call | `{reason: "update" \| "rollback" \| "reload" \| "disable" \| "remove"}` | `{state: "done"}` or `{state: "busy", reason}` | — |
| `module.idle` | M → H | notification | `{}` | — | — (after a `busy` drain) |
| `module.log` (v1.52) | M → H | notification | `{line}` (one line for the hub's log: no prompt, chat text, key or token) | — | — (cut to 1000 characters, 20 lines per 600 s per module, 60 from all modules) |
| `state.export` | H → M | call | `{}` | `{blob}` (≤ 256 KiB, base64) or `null` | — |
| `state.import` | H → M | call | `{blob, from_version}` | `{}` | — |
| `module.exit` | H → M | notification | `{reason}` | — (exit 0 within 5 s, or the Job ends it) | — |
| `lease.end` (v1.17) | M → H | request | `{family}` | `{ended}` | −32602 without a family; denied for a tool |
| `lease.holders` (v1.21) | M → H | request | `{family, names, owed?}` (the provider's own callers' names; latest replaces, empty removes unless `owed: true` (v1.23) keeps the family as `[]`) | `{}` | −32602 for a bad family, names or `owed`; denied for a tool |
| `lease.end` (v1.18) | H → M | notification | `{family}` (after the user's Resume at the hub's tray: end the holds you keep outside the hub too) | — | — |
| `lease.closed` (v1.3) | H → M | notification | `{lease, reason: "disconnect" \| "released" \| "revoked" \| "restart"}` ((v1.14) `restart`; an unknown reason means ended) | — | — |

**Panels and UI**

| Message | From → to | Kind | Params | Result | Needs |
|---|---|---|---|---|---|
| `ui.register` | M → H | call | `{instance, panels: [{id, slot, title, icon, tree}]}` | `{rejected: [{panel, error}]}` | panels declared in `[[ui.panels]]` |
| `ui.patch` | M → H | notification | `{panel, ops: [{op: "set" \| "insert" \| "remove", node, props?, index?, tree?}]}` | — | — |
| `ui.event` | H → M | call | `{panel, node, kind, value}` | `{}`, or an error with `data.reason` (refused) | — |
| `ui.asset.put` | M → H | call | `{hash, mime, data}` (base64, ≤ 256 KiB) | `{}`; (v1.7) the panel host's refusal as -32602 with `data.id` (§5.3) | — |
| `ui.window.open` | H → M | call | `{window}` | `{}` | `ui.window` |
| `ui.badge` (v1.3) | M → H | notification | `{panel, badge: "none" \| "attention" \| "dirty" \| "count", count?}` (`count` ≥ 1 with `count`) | — | the panel is the module's |
| `ui.children` (v1.33) | M → H | notification | `{panel, new?, groups: [{id, title, note?, rows: [{id, title, mark?, said?, action?}], new?}], more?}` (§5.10; `new` of a group v1.34; `action {label, ask, confirm}` of a row v1.38) | — | the panel is the module's |
| `ui.child.open` (v1.33) | H → M | call | `{panel, new?, group?, from?}` (`group` v1.34, `from` v1.51) | `{title, tree, child?}`, or an error with `data.reason` and, when the thing is gone, `data.id` `ui.gone` | — |
| `ui.child.set` (v1.33) | M → H | notification | `{panel, title?, tree}` | — | the panel is the module's |
| `ui.child.action` (v1.38) | H → M | call | `{panel}`, the child whose row action the user confirmed | `{}` (the thing is gone), or an error with `data.reason` | — |
| `ui.child.gone` (v1.38) | M → H | notification | `{panel}`, a child whose thing is gone however it went: every tab of it closes and is forgotten | — | the panel is the module's |
| `ui.visibility` (v1.3) | H → M | notification | `{panel, state: "visible" \| "hidden" \| "closed"}` (v1.4: `page` and `tile` panels) | — | — |
| `ui.activity` (v1.46) | H → M | notification | `{panel, node, kind: "focus" \| "typing"}`: a `text_input` with `activity: true` took the focus or changed; no text; at most one per field in 5 s (§5.2, §5.3) | — | — |
| `action.invoke` | H → M | call | `{action, source: "key" \| "tray" \| "palette" \| "panel"}` (v1.4: `panel` for a button with `action`; (v1.16) `tray` is the user's click on a tray menu item, a user source: a module MUST accept it wherever it accepts `key`) | `{}` | — |
| `settings.get` | H → M | call | `{}` | `{values: {name: value}}` | — |
| `settings.set` | H → M | call | `{name, value}` | `{}`, or an error with `data.reason` | — |
| `hub.notify` | M → H | call | `{title, body, level: "info" \| "warn" \| "error"}` | `{}` | `hub.notify` |
| `hub.show` (v1.19) | C → H | call | `{id}` | `{}`; -32602 for an id that is not a module the hub knows or the hub page id `hub.modules` (and only that) | — (the caller must be a verified same-user process on the router pipe outside an AppContainer; else error 5; at most one takes effect every 2 s hub-wide, else error 8 `rate-limited`) |

**Facts and channels**

| Message | From → to | Kind | Params | Result | Needs |
|---|---|---|---|---|---|
| `facts.get`, `facts.list`, `facts.subscribe`, `facts.unsubscribe` | C → H | call | as Foxglove API v1 | as v1 | `facts.read:<pattern>`; (v1.7) `apps.watch:<name>.exe` for that app's `apps.*` facts (§4.6) |
| `facts.set` | M → H | call | as v1 | as v1 | `facts.write:<pattern>`, or `facts:` in `provides` (v1.26: §6.4) |
| `facts.changed` | H → C | notification | as v1 | — | the subscription |
| `module.grants` (v1.22) | H → M | notification | `{added, ended?}` (`added`: the grant items the user's Allow just gave this connection, sorted; `ended`: this connection's subscription ids that a narrowing ended) | — | sent only to the connections it is about (never v1 ones): on an Allow, those running the program the Allow is bound to; on a narrowing, those that lost a subscription (`added` empty); grants nothing by itself |
| `facts.demand` (v1.20) | H → M | notification | `{pattern, subscribers}` (`pattern` one the module registered; `subscribers` = live subscriptions overlapping it, the module's own excluded) | — | sent only to the owner, on the 0 ↔ non-zero edges and once after its register result if already non-zero |
| `channel.open` | C → H | call | `{module, channel}` | `{pipe, nonce}` | `channel.open:<module>/<channel>` |
| `channel.create` | H → M | call | `{channel, consumer, nonce, consumer_pid?, consumer_sid?, panel?, node?}` (v1.33: `panel` and `node` name the stream node that asks, when the hub's panel host consumes; a provider may ignore them, and an older hub doesn't send them) | `{pipe}` | the provider offers it |
| `channel.closed` (v1.24) | H → M | notification | `{channel, consumer_pid?, reason}` (the consumer may no longer hold the channel, or (v1.25) the provider may no longer offer it: the provider closes its pipes of it for that consumer; `reason` is `"revoked"`) | — | the provider made the pipe |

**Host services (v1.12)**

| Message | From → to | Kind | Params | Result | Needs |
|---|---|---|---|---|---|
| `net.open` | C → H | call | `{kind: "tcp" \| "udp" \| "tcp-listen", host, port}` | `{stream}` | `net.connect:<host>:<port>` (tcp), `net.listen:udp:127.0.0.1:<port>` (udp), `net.listen:tcp:127.0.0.1:<port>` (tcp-listen), or `net` |
| `net.send` | C → H | call | `{stream, data}` (base64) | `{}` | the stream is the caller's |
| `net.close` | C → H | call | `{stream}` | `{}` | — |
| `net.data` | H → C | notification | `{stream, data, from?}` | — | the stream's holder only |
| `net.accepted` | H → C | notification | `{listener, stream, from}` | — | the listener's holder only |
| `net.closed` | H → C | notification | `{stream, reason}` | — | the stream's holder only |
| `audio.inputs.set_mute` | C → H | call | `{muted}` | `{}` | `audio.inputs.mute` |

**App watch (v1.13)**

| Message | From → to | Kind | Params | Result | Needs |
|---|---|---|---|---|---|
| `apps.watch` | M → H | call | `{exe}` (`<name>.exe`) | `{exe, open}` (`open` 1 or 0) | `apps.watch:<name>.exe` |
| `app.window.appeared` | H → M | notification | `{exe, open: 1}` | — | the watch |
| `app.window.closed` | H → M | notification | `{exe, open: 0}` | — | the watch |

**Module management**

| Message | From → to | Kind | Params | Result | Needs |
|---|---|---|---|---|---|
| `modules.list` | C → H | call | `{}` | `{modules: [{id, name, version, kind, visibility, source, enabled, state}]}` | `modules.manage` |
| `modules.enable` | C → H | call | `{id}` | `{}` | `modules.manage` |
| `modules.disable` | C → H | call | `{id}` | `{}` | `modules.manage` |
| `modules.reload` | C → H | call | `{id}` | `{}` | `modules.manage` |

**Addressed provider events (v1.3).** Any provider event may carry `to: <lease>` in its params
(§8.5); the hub delivers it only to that lease's holder, (v1.28) and an event that takes a
permission only while the holder has it. (v1.28, #1584) Which of a module's events the hub
passes on at all is §8.5's *Who may send*.

**Facts the hub publishes:** `module.<id>.state`, `module.<id>.reason`, `module.<id>.version`,
(v1.4) `module.<id>.restart` and `module.<id>.recovery` (§7.8), (v1.6) `module.<id>.revoked` (§7.8), (v1.24 clarification) `module.<id>.held` (§7.8), `hub.safe_mode`, (v1.41) `hub.gaming` and `hub.gaming.why`, (v1.50) `hub.gaming.games`, (v1.12) `mic.state`, `mic.endpoint_id`, `mic.endpoint_name` and `mic.error` (§8.11). Facts about private modules never reach MCP or the tailnet by default (§13.5).

**`hub.gaming` (v1.41).** A bool the hub always publishes, `false` included. It means compute is
held, and is true while either of these holds: the user's own **Gaming mode** (the tray item, saved as
`[gaming] on`, §7.3), or (v1.42) a game from the games list runs. (v1.41 and v1.42 also counted
Foxglove's game mode, `keyboard.game_mode`; since the #1994 clarification it is a hint only and
never turns `hub.gaming` on: it is no evidence that compute is tied up.) What must hold:
- only the hub writes it (`facts.set` on `hub.*` answers error 5);
- it is true or false, never missing, on a hub that has it; no value means a hub older than 1.41,
  which a reader treats as not gaming;
- `keyboard.game_mode` is a hint only, and shows (as `hub.gaming.why` `keyboard`) only while a live
  app owns the route. An app that loses its last connection (or is removed) takes its value back:
  the hub clears `keyboard.game_mode` then (unknown, not off). So an old value never shows a hint,
  and it never comes back when the app reconnects: only a fresh `true` from the app does;
- a change is a `facts.changed` to each subscriber of `hub.gaming`, the same call and event as any
  fact, so a reader needs no poll;
- turning Gaming mode off while a game runs ignores that game until it exits. The layer holds
  nothing, so there is nothing for an off click to override: the hint (`hub.gaming.why` `keyboard`)
  is never hidden by it, and shows while the layer is on and its app is connected. The ignore of a
  game is held in memory only.

(v1.42) **The games list.** What counts as a game is data, not code. The hub holds two lists and
joins them: the built-in one (shipped inside Hideout: the Steam folders of Escape from Tarkov,
Escape from Tarkov Arena, Arc Raiders, Call of Duty HQ, Deep Rock Galactic, Destiny 2, Rust, ZERO
Sievert and Zenless Zone Zero under `C:\Program Files (x86)\Steam\steamapps\common`), and the user's own
`games.toml` in `%LOCALAPPDATA%\Hideout`, next to `hideout.toml`, which may be absent. Both are TOML with
two keys: `games`, a list of full folder paths; `not_games`, a list of words. What must hold:
- a process is a game when its program file lies inside one listed folder, at any depth, and its
  file name has none of the `not_games` words anywhere in it (upper and lower case alike). A folder
  is matched whole: `...\Escape from Tarkov` does not match `...\Escape from Tarkov Arena`. Any program in a listed
  folder counts, so a folder others can write to lets any program of the user hold gaming on (it
  can only pause local model loads);
- the built-in words keep launchers, Steam's helpers (`steamwebhelper`, `steam`, `GameOverlayUI`),
  redistributables and crash handlers out; a user's words add to them. A user's word can keep a program
  out, and never removes a built-in folder;
- a Steam library folder as a whole is not a game folder, because it also holds tools (Wallpaper
  Engine, SteamVR) that no word list can tell apart. A game is listed by its own folder;
- each `games` line is a full path that starts with a drive letter, at least two folders deep (three
  under Users, and never under Windows), with no
  `.` or `..` part, wildcard or empty part. Write the folder the way the game's own shortcut shows
  it: short names, junctions and network paths are not followed, and case is folded for ASCII
  letters only. A `not_games` word is at least four characters, with no folder and no dot in it. The
  file holds at most 64 KiB, 256 `games` lines and 64 `not_games` words, and no other key is allowed;
- a file that breaks any of these is refused whole: the built-in list is used alone, and the log
  says "The games list <path> isn't used: <what is wrong>. Hideout uses its built-in list only. Fix
  that line or delete the file, then restart Hideout.";
- the file is read at start only; a change takes effect after Hideout restarts.

How it is seen: the app watch (§4.6) already wakes for each new top-level window and for the end of
each process it waits on; a window's process whose program file is a game is then waited on the same
way, and its end clears it. No timer runs. The hub holds the names of the games that run (v1.50,
`hub.gaming.games` below), and nothing else about them.

`hub.gaming.why` is a string, `toggle`, `game`, `keyboard` or (v1.50) `not_gaming`. `toggle` and `game` come with
`hub.gaming` true; `keyboard` is the hint and `not_gaming` says a set-aside game still runs, and both come with `hub.gaming` false (nothing is held). It has no
value when none applies, and none while the game check (below) is unknown. It is for Hideout's own tray and `--gaming`; it is not in the free set (§6.4), so
an app asks `facts.read:hub.gaming.why` like any fact. The pipe is a different path: any process
of the user can read `hub.gaming` through `hideout.exe --gaming` (§7.4), so the consent line for
`facts.read:hub.gaming` is informational. A process that may not grant gets only `on`, `off` or `unknown` there,
never the reason. An app that only needs to know whether to
pause reads `hub.gaming` (`facts.read:hub.gaming`, existing grammar; its consent line is "see whether
you're gaming").

(v1.50) **`hub.gaming.games`** is an object, `{"check": "ok" | "checking" | "unavailable", "running":
[name, ...], "set_aside": [name, ...]}`, always published on a hub that has it. The names are the last
folder of the `games.toml` line each game matched, at most 30 characters. `running` lists the games
that hold, `set_aside` the games the user set aside that still run, never the same game in both. It is
not in the free set (§6.4): an app asks `facts.read:hub.gaming.games` and the user's Allow decides
(its consent line is "see which games are running"). A program outside Hideout and an MCP client
are never granted it (#2022); a read is refused ("Only an app you allowed in Hideout can") and a
wide read (`hub.*`, `*`) leaves it out. A hub without a value is older than 1.50. `check` is `checking` until the app watch's first scan, `unavailable` once the watch
ended (or could not start), `ok` otherwise. A game is set aside by **I'm not gaming** until its own
process exits (§7.4); the set-aside list is in memory only and never beats the user's toggle.

**Provider methods** (lighting, screens, art, GPU and the rest) are the providers' own API and
are listed in their API docs (local-api.md for Foxglove; §8.9 for the GPU).

### 8.9 Vulpes GPU methods

Provided by the Vulpes module.

| Method | Kind | Params | Needs |
|---|---|---|---|
| `gpu.status` | call | `{}` | `gpu.status` |
| `gpu.request` | call | `{class, why}` | `gpu.request:<class>`; error 3 while reserved for gaming |
| `gpu.release` | call | `{}` | the tenancy; also ends with the connection |
| `gpu.changed` | event | `{tenant, vram, reserved}` | `gpu.status` |
| `ai.ask` | call | `{agent, prompt}` | `ai.ask:<agent>` |

- A gaming reservation is never a method. It changes only through the user's own click on Vulpes's
  Free GPU action or panel button (`action.invoke` or `ui.event` with a user source).
- Gaming is a shared signal: Vulpes publishes `gpu.reserved`, the link publishes
  `keyboard.game_mode`; neither acts on the other's alone. (v1.41, #1994) The hub's
  `hub.gaming` is the user's Gaming mode or a running game (§8.8); the game layer is only a hint
  (`hub.gaming.why` `keyboard`) and holds nothing. What must hold: `hub.gaming`
  changes nothing by itself either, since it is a fact; an app that reads it pauses its own local
  model loads only. Game mode still never presses, hides or greys an action, and never starts or
  ends a GPU reservation.
- (#1121, #1139, #1149) Foxglove's app sets `keyboard.game_mode` (a GAME or GAME+ layer is
  active) and its hub link publishes the `keyboard.*` facts, game mode included, to the hub
  (`facts.write:keyboard.*`), so the hub sees it. It still acts on nothing: a key bound to
  Vulpes's `free-gpu` sends the same `action.invoke {source: "key"}` with game mode on or off,
  and ending a reservation stays the user's own click or key. Tested window-free at the router
  (`hideout-router/tests/gaming.rs`) and from the bound key through the feed to the router pipe
  (`hideout`'s `panel_feed` tests).
- (v1.16, #1234) Vulpes's two actions are also tray menu items (§5.1): `free-gpu` with
  `when = "!gpu.reserved"` and `release-gpu-reservation` with `when = "gpu.reserved"`, so
  exactly one shows and an unset `gpu.reserved` shows Free GPU. A press is the user's own click,
  `source: "tray"`; game mode never adds, hides, greys or presses either item, and the hub's
  game mode row ("Game mode: on", Foxglove's page only) is a status, never an action. Tested at
  the router (`hideout-router/tests/tray_press.rs`), on the hub's menu model
  (`hideout-shell` `quick_actions` tests) and through the feed to the router pipe.

### 8.10 The network broker (v1.12, #1102)

The hub opens network connections for modules, so a module needs no network of its own: a
contained module (§7.7) has none, and through the hub it reaches exactly what its grant names.
The wire is Foxglove API 1.2 and 1.3's, unchanged, which the SDK (`foxglove-plugin`'s `net`) and
the first-party plugins already speak. Any connection may call it (a module, a bridged plugin,
an outside tool); the grant decides.

- **`net.open {kind, host, port}`** answers `{stream}`, a new stream of the caller's.
  - `tcp`: a TCP connection to `host`:`port`. Needs a `net.connect:<host>:<port>` or
    `net.connect:<host>:*` that covers it. `host` is matched as written, ASCII case ignored,
    never after resolving it: `127.0.0.1` and `localhost` are two hosts. `*.example.com`
    covers every name ending in `.example.com`, not `example.com` itself; a bare `*` host is
    not a permission (`permission.argument`, §6.1), and neither is a wildcard over a numeric
    label (`*.0.0.1`, `*.1`: a wildcard names a domain, never addresses). The hub resolves
    `host` and tries each address in turn, at most 10 s for each connect and **20 s for the
    whole open, name lookup included**, so the answer always comes before the caller's 30 s
    (§8.1).
  - **Resolved addresses.** A `host` written as an address (`127.0.0.1`, `192.168.1.5`) may
    reach that address. `localhost` reaches loopback only. Any other name reaches only
    addresses off this PC and its local networks: a resolved address that is loopback, private
    (RFC 1918, ULA `fc00::/7`), link-local, shared (`100.64.0.0/10`), unspecified or broadcast
    (IPv4-mapped forms included) is skipped, and a name that resolves to nothing else answers
    error 5 `net.denied`. So a granted name can't be pointed (rebound) at the hub's loopback
    neighbours or the LAN; reaching those takes a grant that names the address.
  - `udp`: datagrams sent to `127.0.0.1`:`port`, received only. `host` MUST be `127.0.0.1`.
    Needs `net.listen:udp:127.0.0.1:<port>`.
  - `tcp-listen`: accepts TCP connections on `127.0.0.1`:`port`. `host` MUST be `127.0.0.1`.
    Needs `net.listen:tcp:127.0.0.1:<port>`. Each connection arrives as `net.accepted` with a
    stream of its own, then flows as any `tcp` stream.
  - Listens (`udp`, `tcp-listen`) are bound for exclusive use (`SO_EXCLUSIVEADDRUSE` on
    Windows): no other process can share the port and take the module's connections.
  - `net` (unrestricted network, §6.1) covers each of the three.
  - Port 0, another `kind`, a missing field, or a listen on any host but `127.0.0.1` answers
    −32602 with `data.id` `net.argument`. A grant that doesn't cover it answers error 5
    `net.denied`, its `data.reason` saying in words what it needs permission to do. A host
    that doesn't resolve, a refused or timed-out connect, or a port already taken answers
    error 6 `net.io` with the OS's words.
- **`net.send {stream, data}`** writes `data` (base64) to a `tcp` stream (connected or accepted)
  and answers `{}` once written. A stream the caller doesn't hold, a `udp` stream or a listener
  answers −32602 `net.stream`; bad base64 −32602 `net.argument`; a failed write (or one blocked
  for 10 s) error 6 `net.io`, and the stream ends with `net.closed`.
- **`net.close {stream}`** ends the stream and answers `{}`, also for a stream that already
  ended (the SDK closes on drop). Closing a listener stops accepting; the connections it
  accepted stay (they end with it only when it is no longer allowed, below, v1.27). No
  `net.closed` follows a close the caller asked for.
- **Events** go only to the connection that holds the stream, never broadcast:
  - `net.data {stream, data, from?}`: bytes that arrived, base64: at most 16 KiB of bytes in one
    event for `tcp`; one datagram (at most 64 KiB) for `udp`, with `from` (`<ip>:<port>`), the
    sender.
  - `net.accepted {listener, stream, from}`: a listener accepted a connection from `from`; sent
    before any `net.data` of that stream.
  - `net.closed {stream, reason}`: the stream ended other than by `net.close`: the other side
    closed it, an error, a cap below, or (v1.27) the caller may no longer have it. Once per
    stream; `reason` is plain words for the log.

  An event MAY arrive before the `net.open` answer that names its stream; a client keeps it
  until it knows the stream (the SDK does). An open whose caller no longer waits (its call
  timed out, error 4) is closed at once, and nothing is ever sent for it. Only the hub sends
  these events: a module's notification with a hub-owned name is dropped (§8.3).
- **Stream ids** are per connection: whole numbers from 1 upward, never reused on that
  connection. Another connection's ids mean nothing on this one (`net.stream`).
- **Limits.** At most 16 open streams per connection (listeners, accepted connections and opens
  still connecting count) and 256 in the hub. A `net.open` over either answers error 8
  `net.limit`; a connection a listener accepts over a cap is closed at once and never
  announced. When more than 8 MiB of a connection's messages wait to be written to it (its
  client isn't reading), a stream whose data can't be queued ends with `net.closed` ("the
  module isn't reading"). The line cap (§8.1) bounds one `net.send` (about 192 KiB of bytes).
- **Clean-up.** Every stream a connection holds (connected, listening, accepted, or still
  connecting) ends when the connection ends: the module exits, crashes, is stopped or swapped
  (§7.6, §7.7), or a tool disconnects. Nothing is sent for them, and a connect that finishes
  afterwards is closed at once.
- **Narrowing (v1.27, #1534).** The grant is checked at `net.open` and again whenever what the
  connection may do narrows: the hub then ends every stream that `net.open` would no longer allow
  (a listener together with the connections it accepted), with one `net.closed` each, and answers
  an open still connecting with error 5 `net.denied`. Streams still covered stay open. Nothing is
  sent when a grant widens. A revocation of the running version (§12.4) narrows too: while it
  lasts (as for channels, §8.4), none of the app's connections may hold a stream, whatever it was
  granted. The hub ends those it holds as above and answers `net.open` with error 5 `net.denied`,
  its `data.reason` saying the version was withdrawn and to open the app in Hideout.
- **No polling.** Each stream waits on the OS (a blocking read, accept or receive, woken by its
  data or by its close); nothing runs on a timer. The connect and write timeouts are fallbacks
  only.

### 8.11 The microphone (v1.12, #1102)

The hub follows the **default communications microphone** (Core Audio's default `eCapture`
endpoint for the `eCommunications` role) and its endpoint mute, the switch Windows' own mute
toggles. That isn't a privacy guarantee: apps can mute themselves, and exclusive-mode streams
bypass it.

- **Facts** (the hub's: no module writes `mic.*`, §8.3), read with `audio.inputs.read` (it
  covers `mic.*`) or a `facts.read:` grant:
  - `mic.state`: `"muted"`, `"unmuted"`, `"unavailable"` (no active capture endpoint) or
    `"unknown"` (it couldn't be read; never shown as muted).
  - `mic.endpoint_id`, `mic.endpoint_name`: the endpoint's Core Audio id and friendly name;
    removed while `unavailable`.
  - `mic.error`: plain words while `unknown`; removed otherwise.

  They are set at hub start, before the supervisor starts any module, and after every change.
- **Changes come from Core Audio's callbacks, never polling.** `IMMNotificationClient`: a new
  default capture endpoint for `eCommunications`, or a device added, removed or changing state;
  the hub reads the default endpoint again, moves its `IAudioEndpointVolumeCallback` to it and
  publishes the facts. `OnNotify` on the current endpoint: its mute sets `mic.state`.
- **`audio.inputs.set_mute {muted}`** (needs `audio.inputs.mute`) mutes or unmutes the current
  default endpoint and answers `{}` once Windows took it. The hub passes its own event-context
  GUID to `SetMute`, drawn at random for each run (a fixed one would let any process hide its
  change), publishes the new `mic.state` itself, and skips the `OnNotify` echo that
  carries its GUID; a change made by anyone else (Windows' own mute, another app) arrives
  through `OnNotify`. No endpoint: error 6 `audio.unavailable`; Windows refused, or Core Audio
  can't be reached: error 6 `audio.backend`; without the permission: error 5 `audio.denied`. A
  `muted` that isn't a boolean: −32602.
- A hub that can't reach Core Audio publishes `mic.state` `"unknown"` with `mic.error`.

### 8.12 The app watch's call (v1.13, #1108)

`apps.watch` is how a module waits for an outside app instead of polling for it: Foxglove API
1.3's call, which the SDK makes (`watch_app`, then `app_windows`). The hub answers it itself, on
top of the app watch (§4.6) and its fact `apps.running.<name>`; no module may provide it (§8.3).

- **`apps.watch {exe}`** (M → H) answers `{exe, open}`. `exe` is a program's file name,
  `<name>.exe` (`obs64.exe`), matched with ASCII case ignored and answered in lower case; its
  label is `apps.running`'s (§4.6). `open` is 1 while `apps.running.<name>` is `true` and 0
  otherwise, unset included. Calling it again for the same app is the same watch and answers
  the same way.
  - Needs `apps.watch:<name>.exe` for that app, the permission that lets a module read the
    app's facts (§4.6); without it: error 5 with `data.id` `apps.denied`, its `data.reason`
    saying in words which program's opening it needs permission to know of, the name in
    quotes. An `exe` that is missing, a path, or not `<name>.exe`: −32602 `apps.argument`.
  - Modules only (their own connection or the stdio bridge): the app watch follows the apps
    manifests name, so a tool's watch could never hear anything; a tool gets `apps.denied`.
- **Events** go only to the connections that watch that app, never broadcast, with `exe` as
  the watch's answer spelled it:
  - `app.window.appeared {exe, open: 1}`: `apps.running.<name>` turned `true`.
  - `app.window.closed {exe, open: 0}`: it turned `false` (or was removed) after being `true`.
    `open` 0 is the SDK's "the app has quit".

  One event per change of the fact. Unset to `false` says nothing (the app didn't close).
- **`open` counts the app, not its windows.** Foxglove's own host counts visible top-level
  windows (local-api.md); the hub's app watch follows processes (§4.6), so `open` is 1 or 0.
  The meaning callers rely on is the same in both: 0 is "not open", and a change from 0 is
  "it opened". An app counts as started once it makes a window, a hidden one included (§4.6).
- **Clean-up.** A connection's watches end with it (the module exits, crashes, is stopped or
  swapped); nothing is kept for its next run, which asks again. A watch for an app no manifest
  installed at hub start names isn't followed until the hub restarts (the app watch reads the
  manifests at start, §4.6); it answers `open` 0 meanwhile.
- **No polling.** The events ride the fact's change, which the app watch publishes from process
  exits and window creation (§4.6); nothing in the call or its events runs on a timer.
- Only the hub sends `app.window.*`: a module's notification with that name is dropped (§8.3).

### 8.13 Local services (v1.39, hub 1.15, #1762)

`local.service.start` and `local.service.stop` start and stop an app's own `[[local_service]]`
(§4.12). The hub answers them itself; no module may provide them, and only the hub sends
`local.service.state` (`local.service.*` is hub-owned, §8.3).

- **Who may ask.** An app, on its own connection, for an `id` its manifest declares, holding
  `local.service:<id>`. Anything else is error 5 with `data.id` `local.denied` and plain words
  in `data.reason` that say what to do next: a program outside Hideout ("Hideout starts programs
  on this PC only for an app you allowed in Hideout ... Open the app in Hideout and use it
  there."), an id the app doesn't list ("Update
  {app}"), a missing permission ("Allow it in Hideout's permissions for {app}"), a withdrawn
  version. Params that aren't `{service}`: −32602 `local.argument`. The app names only the id;
  the hub takes the commands from the manifest it holds.
- **`local.service.start {service}`** answers `{service, state, ours, reason?}`, well within the
  call's 30 s:
  - one GET of `health` (at most 3 s). When it answers, nothing runs: `running`, with `ours`
    true only while the hub's record says the hub started it and the process listening on the
    `health` port is the one the record names (pid and creation time); otherwise the record's
    line goes. A service already running is never the hub's: the user's, another tool's or a
    queue's.
  - Otherwise a line of the record for it goes (what answered is gone), and each command's
    program is expanded and must be a file outside the folders an app can write (§4.12). If
    one isn't: `failed`, `ours` false, and nothing runs.
  - Otherwise the hub writes its record, answers `starting` with `ours` true, and runs the
    commands in order. Each starts apart from the hub, with no window and no inherited handle, and
    with the hub's environment minus every `HIDEOUT_` variable (as a `[[launch]]` button's start,
    §4.11). It is made suspended and out of the hub's job when Windows allows
    (`CREATE_BREAKAWAY_FROM_JOB`; when Windows refuses that with error 5 the hub makes it again
    without), then judged once, and run only if the hub's own job would not end it together
    with the hub. **The rule is a heuristic about the hub's own job, not a guarantee:** a start
    is refused only when the job the program stays in has `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`
    **and** every process in it is the hub, a program the hub started (by parent pid, at any
    depth) or the new program itself, since such a job closes with the hub. It is allowed in no
    job, in a job without kill-on-close, and in a kill-on-close job that a process outside the
    hub's tree also holds (the job outlives the hub). A job Windows won't read is refused (also
    a process list that ended on any error but the end of the list). Limits of the rule:
    jobs above the hub's own (an outer job after a breakaway, an agent's job chain) are not
    read, and the decision line says "outer jobs not read"; the owner of a job without
    kill-on-close can still end it with `TerminateJobObject`; a program the hub started whose
    parent has since ended counts as an outsider, so such a job may be allowed and end with the
    hub. A refused start's `data.reason` is plain words that say what to do next (start
    Hideout from its Start menu shortcut, then try again) and do not name the job or its
    limit; the hub log keeps one line of the decision (the job's limit flags, its process
    count, whether all are in the hub's tree, "outer jobs not read", and the result). The
    hub waits for each to end or for `health` to answer, reading `health` at growing gaps of
    250 ms up to 2 s, and stops waiting at `start_s`. It never ends a command it started.
  - Then the record's line names the process listening on the `health` port, and
    `local.service.state {service, state, ours}` goes to each connection that asked: `running`
    (`ours` true; false, and no line, when that process can't be read), or `failed` (`ours`
    false, `reason`). A failed start runs the stop commands when at least one start command
    started (what it started is the hub's), and runs none when not even the first one started
    (nothing of the hub's runs); for `stop = "end"`, which has no stop command, it ends instead
    each program this start spawned, by the pid, creation time and program path read when it
    was spawned: only a program outside `%SystemRoot%` and the folders an app can write, and
    only while all three still match, within `stop_s`; never by name, port or tree, and never
    one the hub did not spawn (one that answers late, past `start_s`, is ended with it); either way it takes its line out of the record, so a program
    that comes up later is not the hub's.
  - While a start of the same service for the same app runs, another start answers `starting`
    and that caller is told too.
- **`local.service.stop {service}`** stops only what the hub started:
  - without the hub's record, nothing runs: `running` (as far as the hub knows), `ours`
    false, and a `reason`;
  - while a start of it runs: `starting`, nothing stops;
  - with the record but the service down, or another process listening on its port than the
    one the record names: the line goes, nothing runs, `ours` false and a `reason`;
  - with the record and its process answering: the record goes first, the answer is `stopped`
    with `ours` true and
    `reason` "stopping", the stop commands run in order as the start commands do, within
    `stop_s` together, and `local.service.state {state: "stopped"}` follows.
  - (v1.47) with `stop = "end"` (§4.12) no command runs: the hub ends the one process the record
    names, after the checks of the 1.47 changelog entry (the record is the hub's, from this boot;
    the pid listening on the `health` port is the recorded one with the recorded creation time;
    the recorded program is in no folder an app can write nor under `%SystemRoot%`; and the pid,
    creation time and program path read from one open handle are the recorded ones). If any fails
    nothing is ended, and the answer is `running` with `ours` false and a `reason`. The hub then
    waits, within `stop_s`, for `health` to stop answering, and `local.service.state
    {state: "stopped"}` follows.
- **The record** is `local-services.json` in the hub's folder: the app and service ids the hub
  started, the process that answered for each (pid and creation time and, v1.47, the path of the
  program it runs and the boot the line was made in), and the boot it was written in. A record
  from another boot is dropped at hub start.
  It is the hub's only proof of what it started; the app's word never counts.
- **No lifetime of its own, unless asked (v1.44).** The hub never stops a service on its own: not
  when the app stops, and not when the hub quits, unless the service's entry says
  `stop_with_app = true` (§4.12). Then, when Hideout quits (Quit in the tray or the window menu,
  a console signal, Windows ending the session), the hub stops it as `local.service.stop` does:
  only if its record says the hub started it and the process the record names is the one
  answering; the same commands (or, v1.47, the same end of the recorded process), within the shorter of `stop_s` and the quit's own wait (15 s; 4 s
  on a console signal; 2 s when Windows ends the session, where it is best effort). Services stop
  at once, and only for an app whose manifest asks, whose version isn't withdrawn and whose
  grant of `local.service:<id>` still holds (read from what the hub holds, so an app that isn't
  connected at the quit is judged the same way). The record line stays on disk until the
  service is seen down: a stop that fails or runs out of time is one log line, the line is still
  there and the next start sees it; the quit goes on. A start still under way halfway through that
  time is cut off (#2102): it spawns nothing more, the hub cleans up as for a start that never
  answered (`stop = "end"`: ends the programs it spawned, with the same checks; else runs the stop
  commands), and the service is not started again. Connections waiting for that start get
  `failed` ("Hideout is quitting"). The quit calls it stopped, and drops the record line, only
  when nothing of it can still run (#2110): no command still being spawned, for `stop = "end"`
  every program spawned known and ended, for stop commands the service not answering one health
  read after them; otherwise it is one log line and the record line stays. The key stops the server; whether a model
  loaded in it is freed is not guaranteed (measured, SD6: LM Studio's `server stop` leaves a loaded model in
  memory, and `daemon down` frees it, so the Workbench's stop list ends with `daemon down`). Not when the hub crashes (it runs nothing then). The app still asks for its
  own stop at its own time (the Workbench's spindown); this only covers a quit before it did.
- **No polling.** Nothing runs between calls. A start's health reads stop at `start_s`.
- **Lab hubs** serve none of this: the calls are not served (−32601), so a lab hub never starts
  or stops the user's real programs.
- **Clean-up.** A connection that ends is told nothing more; what it started keeps running.

## 9. The MCP bridge

Design §4.7.

- **`hideout mcp`** is a stdio adapter and an outside tool of the router, connecting as
  `mcp:<client>` (`<client>` = the MCP client's `clientInfo.name`, ASCII letters, digits, `-`,
  `_`, `.`, at most 64). The user approves each agent client once.
- It exposes the hub's status and every enabled module's `[[mcp.tools]]`:

| Key | Type | Meaning |
|---|---|---|
| `name` | string | tool name, unique in the module; exposed as `<module name>_<name>` |
| `description` | string | for the agent |
| `method` | string | one method the module provides; its schema is the tool's input. A method the module's `provides` doesn't cover is refused (`manifest.mcp-method`, v1.1) |
| `access` | string | `read` or `write` |
| `ttl_max_s` | integer | write tools that hold something: the longest hold, at most 600 |

- **Write tools are time-limited:** leases have a TTL (≤ 600 s); holding the Info screen lasts at
  most 60 s, and a hold with no end is refused. The adapter releases at the TTL, at session end or
  when it exits.
- **Never over MCP:** the never-list (§6.6), every `keys`-class channel, and module lifecycle and
  grants (no tool installs, enables, disables or approves anything).
- **Private modules** (§13.5): their tools and status are left out unless the user turns on
  "Show private modules to AI agents" in `[privacy]`.
- **Vulpes keeps its own MCP server** (`thicket mcp`; the `arete` command is
  an alias for one release), so Claude Code and LM
  Studio work without the hub. Vulpes agents drive the desk through `hideout mcp` with their
  `mcp_client`.
- **No loop:** `hideout mcp` MUST NOT re-export Vulpes's own MCP tools.

## 10. Lab and dev loop

- The dev loop (rebuild one module, hot swap, no hub restart) runs only in isolated lab hubs with
  their own `HIDEOUT_HOME` and pipe name suffix. (v1.36) With dev folders on (§12.6), it also runs
  in the installed hub, for apps in the dev folders the user listed.
- How a lab hub loads the first-party modules as they ship, without a catalog and without
  touching trust (lab mode, `<config>\lab-modules\`): [hideout-lab.md](hideout-lab.md). Hub
  behaviour only; no wire or manifest change.
- Latency of direct channels and the Dynamic Lighting gap during a lights handover are lab cases
  before any "no flicker" claim (UX6).

## 11. Scope

- The hub adds **composition only**: the registry, panels, routing, grants and supervision.
  Domain logic stays in modules.
- **Systems, not products:** modules are written against a class (any HID LampArray, any Raw HID
  keyboard speaking the link, any GPU tenant, any MCP client). Models and vendor quirks are content
  and catalog data, never code.
- **Licences:** the contract, the SDKs and every module talk over IPC and MAY use any licence the
  author picks; first-party SDKs are MIT. The hub is MIT too, written clean-room from this spec and the design
  doc; it never uses or adapts code from `app/` (GPL-3.0), and hub crates depend only on MIT or
  Apache-2.0 code.

## 12. Trust

### 12.1 Three kinds of trust, kept apart

1. **Module provenance** (this section and §13.6): minisign chains from configured trust anchors.
   Works without Authenticode.
2. **The hub's own update:** its own Ed25519 `latest.json` (Foxglove's). Not covered here.
3. **Code signing** (Authenticode, #383): SmartScreen and package identity. No part of the module
   system waits on it.

### 12.2 The Hideout root chain

```
Hideout root key (offline, minisign; public key pinned in hideout.exe)
  └─ signs root.json (format hideout-root-v1)
       └─ names catalog keys, each bound to ONE family and a list of id scopes
            └─ each family's key signs that family's catalog.json
                 └─ pins each module version: archive SHA-256 and every file's SHA-256
                      └─ a runtime's pins, inside its signed module.toml
```

- **One root** (kept pick). Foxglove's `foxglove-plugin-root` format stays readable as a root with
  one family, `foxglove`, so existing test catalogs verify. It MUST NOT be pinned in a release once
  the Hideout root exists.
- Signatures are minisign (Ed25519) over the exact file bytes, in a `.minisig` beside it.
- Times are RFC 3339 UTC, `YYYY-MM-DDTHH:MM:SSZ`, compared as text.

### 12.3 `root.json`

```json
{
  "format": "hideout-root-v1",
  "version": 1,
  "epoch": 0,
  "expires": "2027-11-09T00:00:00Z",
  "families": {
    "foxglove":  { "keys": ["RWQ..."], "scope": ["foxglove.*", "org.foxglove.*"] },
    "vulpes":    { "keys": ["RWQ..."], "scope": ["vulpes", "vulpes.*", "arete.*"] },
    "digitalis": { "keys": ["RWQ..."], "scope": ["digitalis", "digitalis.*"] },
    "hideout":   { "keys": ["RWQ..."], "scope": ["hideout.*"] }
  }
}
```

- A scope entry is an exact id or a prefix ending in `.*`. `*` alone is refused.
- The example's `vulpes` scope does not list `thicket`. The adopted module is not affected; a root
  that is to cover a one-label `thicket` module has to list it as an exact id (§4.3).
- Third-party public modules are listed in a first-party family's catalog under a scope the root
  grants that family.
- Scopes MUST NOT overlap between families (`trust.scope-overlap`). A key appears in one family
  only (`trust.key-reuse`).
- Checked against the pinned key, `expires`, and `seen` (`trust.root-expired`,
  `trust.root-rollback`).

### 12.4 A catalog (`catalog.json`)

Format `hideout-catalog-v1` (Foxglove's `foxglove-plugin-catalog-v2` plus). `family` is optional
(v1.1): a catalog signed by a user anchor (§13.6) has none, and a reader treats an absent `family`
as family `user`.

```json
{
  "format": "hideout-catalog-v1",
  "family": "foxglove",
  "epoch": 0,
  "sequence": 3,
  "expires": "2026-12-09T00:00:00Z",
  "modules": [
    {
      "id": "<id>",
      "version": "0.4.0",
      "kind": "service",
      "visibility": "public",
      "channel": "stable",
      "hub": "1.0",
      "sha256": "<archive sha256>",
      "url": "https://…/<id>-0.4.0.zip",
      "size": 2048,
      "files": { "module.toml": "<sha256>" },
      "provide": ["art.*"],
      "channels": { "<name>": { "capability": "<plain words>", "risk": "normal" } },
      "min_hub_release": {
        "version": "0.4.0",
        "url": "https://github.com/BanditF/foxglove/releases/tag/hideout-v0.4.0"
      }
    }
  ],
  "revocations": [ { "id": "<id>", "versions": ["0.1.0"], "action": "yank", "reason": "<why>" } ]
}
```

Accepted only if:
- the signature verifies with a key the anchor lists for `family` (`trust.signature`);
- every entry and revocation id is in that family's scope (`trust.scope`); one out of scope rejects
  the catalog;
- `epoch` equals the root's (`trust.epoch`); not expired (`trust.expired`);
- `sequence` is not below `seen` (`trust.rollback`).

Entries:
- `kind` and `visibility` MUST equal the manifest's (`trust.mismatch`).
- `provide` is the method patterns the module may register (§6.3).
- `channels` gives each offered channel its capability line and risk class (§6.2).
- (v1.11) `min_hub_release` (optional) names the first Hideout release that serves this
  version: `version` (`MAJOR.MINOR` or `MAJOR.MINOR.PATCH`, an optional `-` suffix of
  `A–Z a–z 0–9 .`, at most 32 bytes) and `url`, that release's page. It is what **Update
  Hideout** opens (§7.8), and only when the `url` is allowed there. A publisher sets it when the
  entry's `hub` is newer than some released Hideout serves. A value that isn't an object with both, or a bad
  `version`, is ignored (as if absent); it never rejects the entry or the catalog. Unknown
  fields in an entry are ignored, so an older reader skips it.
- `plugins` and `kits` are read as aliases of `modules`.
- yank: no new installs; revoke: also stops running.
- Keep an entry for a version while installs may still go back to it (§7.8); a version dropped
  from the catalog can't be gone back to.

After accepting, the reader stores the new `seen` before using the catalog; if it can't, it MUST
NOT go on.

### 12.5 What verification proves

- An archive installs only if its SHA-256 is in an accepted catalog whose anchor and scope cover
  its id, and that version isn't withdrawn.
- A module runs only if its folder holds exactly the signed files and it isn't revoked.
- An installed app uses its own source's entry: the one for its id and version in the accepted
  catalog of the source (and anchor) it was installed from. Another source's entry says nothing
  about it. That entry decides what it may launch from and what it provides; without it, a
  catalog app doesn't start (`trust.unknown-archive`), provides nothing and can't be gone back
  to. The same holds while that catalog isn't loaded, with no fallback to another source; only
  what the user is told differs (§7.8). An adopted, sideloaded or lab app has no catalog entry.
- None of this grants a permission (§6.5).

### 12.6 Developer mode (unsigned sideload)

Two switches, kept apart; neither implies the other, and each variable is on only for exactly `1`:

| Switch | Turns on | Never turns on |
|---|---|---|
| `HIDEOUT_DEV_UNSIGNED=1` (or the legacy `FOXGLOVE_DEV_UNSIGNED_PLUGINS=1`) | unsigned sideload: install and launch of a module in no catalog | dev folders |
| `HIDEOUT_DEV_MODE=1` (builds with lab switches) **or** (v1.36) `[dev] on` in `hideout.toml` (any build; v1.37 slice 8b: on unless it says `false`, which only a hand edit of `hideout.toml` writes; the Settings > Developer switch only turns them back on) | the dev-folder path: an app run from a dev folder, its carry over a rebuild, the dev chip, the rebuild watch | unsigned sideload |

- Outside any catalog, a module installs only with unsigned sideload on (`HIDEOUT_DEV_UNSIGNED=1`,
  or the legacy `FOXGLOVE_DEV_UNSIGNED_PLUGINS=1`). Source id `sideload`. Without it the install is
  refused (`install.dev-mode-required`, v1.1).
- Its shallow verify compares against the inventory's hashes.
- It MUST NOT use an id in a first-party scope (`trust.sideload-scope`).
- The installed hub is built without the `lab-switches` feature and ignores both variables (and
  `HIDEOUT_LAB`, `--lab`): it logs one line when one is set, and runs as if none were.

## 13. Public and private modules (user requirement, 11/09)

### 13.1 The rule

- A module is **public** or **private** (`visibility` in `module.toml`, default `public`).
- **Public** modules live in the public repo or registry.
- **Private** modules live in a separate private repo or a local folder.
- Both are installed, verified, enabled, hot-swapped, rolled back and removed the same way (§7).
  No step may branch on visibility except where this section says so.

### 13.2 Nothing private in public

- Nothing about a private module may appear in the public repo: not its id or name in code, docs,
  tests, test vectors, schemas, examples, logs checked in, or crash reports.
- The hub and every first-party module MUST NOT hold a hard-coded module list (§2.2). Behaviour for
  a module comes from its manifest, its catalog entry and facts.
- A private module's id MUST NOT start with a reserved first label (§4.3). Private ids MUST be
  reverse-DNS under a name the user owns.
- **The gate checks it.** `scripts/check.ps1` reads a deny-list of private names held only on the
  PC, outside the repo, and fails if any appears in the tree. The list's contents and its path's
  contents never enter the repo; without the list, the check is skipped with one line.
- A public module MUST NOT `require` a private module, and a public catalog MUST NOT list one.
- Private modules MAY require and call public ones like any module.

### 13.3 What visibility changes

Only these:
- the module comes from a private source (§13.4) and verifies against that source's anchor
  (§13.6);
- shared output redacts it (§13.5);
- MCP leaves it out by default (§9).

### 13.4 Module sources and discovery

Modules are discovered **only** from configured module sources and the manifests in them.
`hideout.toml` lists them:

```toml
[[sources]]
id = "<source id>"                # a-z, 0-9, -; unique
kind = "catalog"                  # catalog | git | folder
visibility = "public"             # public | private
url = "https://…/catalog.json"    # catalog: an https URL; git: a repo URL; folder: absent
path = ""                         # folder: an absolute local path; otherwise absent
anchor = "<trust anchor id>"      # §13.6; absent only for a developer-mode folder
```

- **Kinds:**
  - `catalog`: a signed `catalog.json` at an https URL (the public registry is one).
  - `git`: a private git repo holding a signed `catalog.json` and module archives; credentials come
    from Windows Credential Manager or git's credential helper, never from a manifest, a catalog
    or `hideout.toml`.
  - `folder`: a local folder holding a signed `catalog.json` and archives, or, in developer mode,
    unsigned module folders.
- **Checks on `hideout.toml` (v1.1):** a reader refuses the file, with these ids, when
  - no `public` source is listed (`config.no-public-source`);
  - a `folder` source has a `url`, or a `catalog` or `git` source has a `path` (`config.folder-url`);
  - a source `id` isn't `a-z`, `0-9`, `-`, or two sources share one (`config.source-id`);
  - a source's `anchor` names no `[[trust.anchors]]` entry (`config.unknown-anchor`).
- There MUST be at least one `public` source (the Hideout registry, shipped in the MSI config) and
  MAY be any number of `private` ones.
- A `private` source's modules MUST have `visibility = "private"`; a `public` source's MUST be
  `public` (`trust.visibility`).
- Sources are fetched on the user's action or at the hub's update, never on a timer. A `folder`
  source is noticed by a directory-change notification.
- **Where a source's root is (clarification, #1049).** A source anchored to the Hideout root has
  its `root.json` beside its `catalog.json`: the same URL path with the last segment replaced
  (`https://…/c/catalog.json` → `https://…/c/root.json`, query and fragment dropped), or the same
  folder. Each file's signature is the file's name plus `.minisig`. A source with a user anchor
  (§13.6) has no `root.json`.
- Adding or removing a source is a user action in the Apps page or the CLI. A source is never
  added by a module or an outside tool.
- Removing a source leaves its installed modules installed; their updates stop.

### 13.5 Redaction in shared output

The hub MUST be able to redact or omit a private module's identity in anything shared:
- **Copy diagnostics, crash reports, health signals and telemetry:** by default a private module
  appears as `private-<n>`, a stable per-install alias (an HMAC of the id with a secret kept in
  `hideout.toml`, truncated). Its name, version, paths, method names, fact names, panel titles and
  source URL are left out.
- `[privacy] share_private = "alias" | "omit" | "full"` (default `alias`). `full` is a deliberate
  user choice per copy, never a saved default.
- **Logs** on disk MAY name private modules, since they stay local. Any log excerpt that becomes
  shared output is redacted by the same rule before it leaves the hub.
- The crash breadcrumb (§5.5) and module stderr captures follow the same rule when shared.
- Facts about private modules (`module.<id>.*`) are not sent over MCP or to the tailnet unless
  `[privacy] agents_see_private = true`.

### 13.6 Trust anchors

A trust anchor is a key a source's catalog must verify against. `hideout.toml` lists them:

```toml
[[trust.anchors]]
id = "<anchor id>"
kind = "root"                     # root | user
key = "RWQ..."                    # minisign public key
scope = ["<reverse-dns>.*"]       # user anchors only: the ids it may sign
```

- A source's `anchor` MUST name an anchor listed here (`config.unknown-anchor`, v1.1).
- **`root`:** the Hideout root (§12.2), pinned in `hideout.exe`. It cannot be removed or replaced
  through `hideout.toml`.
- **`user`:** a local or user signing key the user adds (for a private repo or folder). It signs a
  `catalog.json` directly; there is no `root.json` above it.
  - Its `scope` MUST NOT overlap any scope of the Hideout root (`trust.scope-overlap`), so it can
    never sign a first-party id.
  - Adding one is a user action, shown with the key's fingerprint.
- Every rule of §12.4 and §12.5 applies to user-signed catalogs (signature, scope, expiry,
  sequence, `seen` per anchor).
- Providers: a user-signed catalog may fix `provide` only for method areas no root-signed catalog
  assigns (§6.3).
- A module signed by a user anchor counts as "signed by a user key" for §6.6: it may be granted
  `key.events`, `hid.raw` or a `keys` channel with the red warning, never over MCP.

## 14. Naming (pick H, UX20)

- **UI words:** "Modules" (the page and each item) and "panels" (what a module declares). "Cards"
  and "Plugins" are not used in the UI. In code: `module`, `ui.register {panels}`.
- Each module shows a plain function name in the UI (Keyboard, Lights, Scenes, Screens, Art,
  Overlay, Keymap, Firmware, Find my LEDs, Wallpaper Engine, Mic, Batteries, AI).
- **Info screen:** the keyboard screen the PC draws on (it was the "left panel"). In code:
  `info_screen`, `crates/info-screen`. Screens are named by role, never by side.
  - The UI MUST NOT use "Info" alone as a label.
  - The first time it appears (first run and the Screens page), a small board drawing marks the
    Info screen and the Art screen.
- **Wire names stay:** `screens.panel_override`, `screens.panel_release` and the SDK's `panel_*`
  keep working for good. `screens.info_*` aliases arrive in a minor; the SDK gains
  `info_screen_*`, and the old names are deprecated, not removed.
- **Hideout** is the product. **Foxglove** names the keyboard family (`foxglove.*`, Digitalis, the
  models). **Vulpes** is the AI module; its app is **Thicket**
  (formerly Arete).
- "Style" is for image generation only; it never stands for palette, wallpaper, effect or look.

## 15. Error ids

Readers report a failed check with one of these ids (`error.id` in `--json`, the error's `id()` in
Rust, the exception's `id` in Python). Message text is free; the id is the contract.

| Id | When |
|---|---|
| `manifest.syntax` | not valid TOML, or a key has the wrong type |
| `manifest.unknown-key` | a key the reader doesn't know |
| `manifest.missing-key` | a required key is missing |
| `manifest.id` | the id breaks §4.3 |
| `manifest.family` | unknown family, or it doesn't match a reserved first label |
| `manifest.kind` | unknown kind |
| `manifest.version` | not SemVer as §4.2 |
| `manifest.hub` | `hub` isn't `MAJOR.MINOR`, or isn't served |
| `manifest.api` | an `api` value isn't `MAJOR.MINOR` |
| `manifest.run` | `run` missing, present where it mustn't be, empty, or leaving the folder |
| `manifest.visibility` | unknown visibility, or a private module with a reserved first label |
| `manifest.requires` | bad `requires` grammar, or a public module requiring a private one |
| `manifest.enriches` | an entry isn't `<name>.exe` |
| `manifest.provides` | unknown entry, or content/firmware without its entry |
| `manifest.activation` | a bad `activation.on` or `when` entry |
| `manifest.limits` | (v1.10) a `[limits]` value of the wrong type or out of range |
| `manifest.ui` | a bad `[[ui.panels]]` or `[[ui.windows]]` entry |
| `manifest.launch` | (v1.29) a bad `[[launch]]` entry (§4.11), (v1.37) a bad `address` included |
| `manifest.local-service` | (v1.39) a bad `[[local_service]]` (§4.12), or a `local.service:<id>` permission and its entry that don't name each other |
| `manifest.mcp` | a bad `[[mcp.tools]]` entry |
| `manifest.mcp-method` | (v1.1) an `[[mcp.tools]]` `method` the module doesn't provide |
| `manifest.window-missing` | (v1.1) `[[ui.windows]]` without the `ui.window` permission |
| `manifest.pin` | `[[pin]]` misplaced, missing, or bad |
| `manifest.edition` | `[edition]` without `content:edition`, or the reverse |
| `manifest.identity` | `[identity]` on a module that may not have it |
| `manifest.actions`, `manifest.settings` | as plugin.toml |
| `manifest.secrets` | `[[secrets]]` without `secrets`, or a name that starts with `@` |
| `permission.unknown` | unknown permission |
| `permission.argument` | bad argument |
| `permission.never` | a never-list item asked for where it can't be granted |
| `permission.provider` | registering a method the catalog doesn't allow |
| `permission.list_changed` | (#1178) a grant or deny named a list code that is not the list now (an item, the manifest or the program changed since it was shown); nothing was written |
| `permission.caller` | (#1178) a grant request over the control pipe from a process that may not grant (inside a module's Job Object, or not `hideout.exe`) |
| `ui.undeclared` | `ui.register` with a panel id not in `[[ui.panels]]`; (v1.33) a patch to a child page that isn't open |
| `ui.limits` | a panel tree over a cap (v1.4: and a tile over the tile caps; v1.5: a stream in a tile; v1.33: a `ui.children` list with too many groups or rows; v1.34: a `diff` with too many lines or too much text) |
| `ui.prop` | (v1.56) a button `opens` of `child:<id>` with a bad id or off a `page` panel; (v1.55) an `asks` on a `column` that isn't a boolean; (v1.46) an `activity` that isn't a boolean, or `true` on a `secret` field; (v1.35) a `rows` on a `text` or `markdown` that isn't a whole number from 6 to 60 or has no `stream`, a `keys` that isn't a boolean, a second `tabs` with `keys`, a `send` on a `secret` field; (v1.34) a `split` out of place, without two children or with a bad `ratio`, `name` or `hide`, a `diff` of another shape, a `pick` that isn't `folder` on a `page` panel or a bad `pick_title`, a `report` or `home` that isn't a boolean, a second `home` field, a button with two of `opens`, `action`, `launch` and `pick`; (v1.33) a `follow_end` that isn't a boolean or isn't on a page's root or (v1.34) its split's first pane, a `ui.children` id that isn't 1 to 64 of `a-z`, `0-9`, `-` or is used twice, a title with no words, a mark without `said`; (v1.49) an `opens` on an `image` that isn't `child:<id>`, is off a `page` panel or is on a streamed image; (v1.4) a `tone` that isn't a string, a button `opens` that isn't `page`, `page#<node id>`, `settings` or (v1.31) `apps` or `panel:<id>`, or (v1.32) `panel:<id>#<node id>`, (v1.31) a `slider` or `color` prop of the wrong shape, (v1.32) a `send` that isn't a non-blank string or (until v1.35) on a field that isn't multiline, an `action` that isn't an action id, a button with two of `opens`, `action` and `launch`, a `launch` outside a `page` panel or not id-shaped (v1.29); (v1.5) a canvas `width`/`height` or image `aspect`/`width` that isn't a number above 0, an image `scaling` that isn't a string, a text `mono` that isn't a boolean, a `stale_after_ms` that isn't a whole number above 0, or a streamed image without a `label` |
| `ui.gone` | (v1.33) a module's answer to `ui.child.open` for a child that no longer exists (`data.id`) |
| `ui.action` | (v1.4) a button `action` that names no `[[actions]]` entry of the module |
| `ui.launch` | (v1.29) a button `launch` that names no `[[launch]]` entry of the module |
| `lifecycle.api` | a needed API isn't served |
| `lifecycle.requires` | a required module is missing, too old or off, or a cycle |
| `lifecycle.required-by` | disabling would break an enabled module |
| `lifecycle.declined` | the user declined the permissions |
| `lifecycle.edition` | an edition lists a module that isn't installed (reported) |
| `lifecycle.no-hub` | a step that needs the hub, with the hub not running |
| `install.dev-mode-required` | (v1.1) an install outside any catalog without developer mode |
| `config.no-public-source` | (v1.1) `hideout.toml` lists no `public` source |
| `config.folder-url` | (v1.1) a `folder` source with a `url`, or another kind with a `path` |
| `config.source-id` | (v1.1) a source id breaks §13.4 or is used twice |
| `config.unknown-anchor` | (v1.1) a source's `anchor` names no `[[trust.anchors]]` entry |
| `config.windows` | (v1.6) a `[windows]` entry breaks §2.5's shape; the hub drops that page's entry |
| `trust.signature` | a signature doesn't verify |
| `trust.root-expired`, `trust.root-rollback` | the root expired or is older than `seen` |
| `trust.scope` | an entry is outside its family's or anchor's scope |
| `trust.scope-overlap` | two scopes cover the same id (families, or a user anchor and the root) |
| `trust.key-reuse` | one key in two families |
| `trust.epoch` | a catalog's epoch isn't its root's |
| `trust.expired` | a catalog expired |
| `trust.rollback` | a catalog's sequence is below `seen` |
| `trust.unknown-archive` | the archive isn't in any accepted catalog |
| `trust.yanked`, `trust.revoked` | the version was withdrawn |
| `trust.files` | the folder doesn't hold exactly the signed files |
| `trust.mismatch` | manifest id, version, kind or visibility differs from the entry |
| `trust.visibility` | a module's visibility doesn't match its source's |
| `trust.sideload-scope` | a sideloaded module uses a first-party id |
| `rpc.duplicate-request-id` | (v1.2) a request id already in flight on the connection: error -32600, id null (§8.1) |
| `rpc.frame-too-large` | (v1.2) a line over 256 KiB: error -32600, id null, then the channel closes (§8.1) |
| `net.denied` | (v1.12) `net.open` without the grant its kind needs: error 5; (v1.27) also an open still connecting when it stops being allowed (§8.10) |
| `net.argument` | (v1.12) a `net.open` kind, host or port the broker doesn't take, or bad base64 in `net.send`: −32602 (§8.10) |
| `net.stream` | (v1.12) `net.send` to a stream the caller doesn't hold, a `udp` stream or a listener: −32602 (§8.10) |
| `net.io` | (v1.12) the network refused: resolve, connect, bind or write failed: error 6 (§8.10) |
| `net.limit` | (v1.12) over 16 streams on the connection or 256 in the hub: error 8 (§8.10) |
| `audio.denied` | (v1.12) `audio.inputs.set_mute` without `audio.inputs.mute`: error 5 (§8.11) |
| `audio.unavailable` | (v1.12) `audio.inputs.set_mute` with no default communications microphone: error 6 (§8.11) |
| `audio.backend` | (v1.12) Core Audio refused the change or can't be reached: error 6 (§8.11) |
| `apps.denied` | (v1.13) `apps.watch` without `apps.watch:<name>.exe` for that app, or from a tool: error 5 (§8.12) |
| `apps.argument` | (v1.13) `apps.watch` with an `exe` that isn't a program's file name `<name>.exe`: −32602 (§8.12) |
| `local.denied` | (v1.39) `local.service.start` or `.stop` from a program outside Hideout, for an id the app's manifest doesn't declare, without `local.service:<id>`, or from a withdrawn version: error 5 (§8.13) |
| `local.argument` | (v1.39) `local.service.start` or `.stop` whose params aren't `{service}`: −32602 (§8.13) |
| `lease.unknown` | (v1.14) a routed call whose params carry a string `lease` the calling connection doesn't hold at that provider: −32602, not forwarded (§8.5) |
| `lease.reused` | (v1.14) a provider's result names a lease another connection holds: error 6 to the caller, the first holder keeps it (§8.5) |
| `lease.limit` | (v1.15) a provider's result would give its caller more than 16 live leases at that provider: error 8 to the caller, `lease.closed {reason: "revoked"}` to the provider (§8.5) |
| `channel.pipe` | (v1.4, #977) a provider answered `channel.create` with no pipe or one that is not `\\.\pipe\hideout-ch-<rest>`: the consumer gets error 6 with this `data.id` (§8.4) |
| `rpc.*` | JSON-RPC transcripts use the numeric codes of §8.1; the two ids above travel in the error's `data.id` |

## 16. Test vectors

`tests/hideout-vectors/` (#906) holds valid and invalid `module.toml` files, legacy `plugin.toml`
and `kit.toml` files, permission strings, roots, catalogs, `hideout.toml` source and anchor
tables, panel trees (under and over the caps), and JSON-RPC transcripts for every message in §8.8
(v1.3: `transcripts/ui/badge.json` and `transcripts/ui/visibility.json` for §5.9; v1.4: `tone`,
`opens`, `action` and tile-cap panel vectors, `kind = "file"` and `apps.seen` manifests, a stdio
module with panels, tile steps in `visibility.json`, `transcripts/supervisor/outside-app-missing.json`,
and `facts/supervisor-facts.json`; #977: `channels/channel-wire.json`, the channel wire as hex
streams with the end each reaches and the pipe names a consumer may connect to, and
`transcripts/stream/channel-create-bad-pipe.json`; v1.5: the stream props as panel vectors, valid
and invalid one each, a stream in a tile, a whole and a split multibyte text frame in
`frames/panel-frames.json`, `transcripts/stream/text-restore-on-visible.json` and
`transcripts/stream/reopen-then-stopped.json`; v1.7: `facts/app-facts.json`,
`manifests/invalid/when-apps-running-with-exe.toml` and `transcripts/ui/asset-put-refused.json`;
v1.8: `panels/valid/at-cap-*.json` and `panels/invalid/over-cap-*.json`, each page cap at the cap
and one over, and `transcripts/supervisor/backoff-resets-after-quiet.json`; v1.11:
`trust/hub-release.json`, a catalog entry's `min_hub_release` and the page Update Hideout opens; v1.12:
`transcripts/net/open-refused.json`, `transcripts/net/stream-refused.json` and
`transcripts/audio/set-mute-refused.json`; v1.13: `transcripts/apps/watch.json`; v1.14:
`transcripts/lifecycle/lease-unknown-refused.json`; v1.31: `panels/valid/controls.json`,
`panels/invalid/button-opens-empty-panel.json`, `panels/invalid/slider-step-zero.json`,
`panels/invalid/color-swatch-not-hex.json`, `panels/valid/secret.json`,
`panels/invalid/secret-with-value.json`, `panels/invalid/secret-multiline.json` and
`panels/invalid/secret-not-bool.json`; v1.32: `panels/valid/send.json`,
`panels/invalid/send-single-line.json`, `panels/invalid/send-not-words.json` and
`panels/invalid/button-opens-panel-empty-node.json`; v1.33: `panels/valid/children.json`,
`panels/invalid/children-mark-unsaid.json`, `panels/invalid/children-bad-id.json`,
`panels/invalid/children-too-many-rows.json`, `panels/invalid/follow-end-below-root.json`,
`transcripts/ui/children.json`, `transcripts/ui/child-open.json`,
`transcripts/ui/child-open-gone.json` and `transcripts/ui/child-set.json`; v1.34:
`panels/valid/split.json`, `panels/invalid/split-three-children.json`,
`panels/invalid/split-below-column.json`, `panels/invalid/split-ratio-wide.json`,
`panels/invalid/diff-too-many-lines.json`, `panels/invalid/diff-unknown-kind.json`,
`panels/invalid/button-pick-and-opens.json`, `panels/invalid/two-homes.json` and
`transcripts/ui/child-open-group.json`; v1.35: `panels/valid/terminal.json`,
`panels/valid/send-single-line.json`, `panels/invalid/send-secret.json`,
`panels/invalid/rows-too-few.json`, `panels/invalid/rows-too-many.json`,
`panels/invalid/rows-not-streamed.json`, `panels/invalid/two-keyed-tabs.json`,
`panels/invalid/tabs-keys-not-bool.json` and
`panels/invalid/button-opens-here-empty-node.json`; v1.37: `manifests/valid/launch-hosted.toml`,
`manifests/valid/launch-service-app-file.toml`,
`manifests/invalid/launch-service-app-file-other-program.toml`,
`manifests/invalid/launch-service-app-file-hub-1-13.toml`,
`manifests/invalid/launch-address-double-slash.toml`,
`manifests/invalid/launch-address-not-this-pc.toml`,
`manifests/invalid/launch-address-low-port.toml`,
`manifests/invalid/launch-address-without-hosted.toml`,
`manifests/invalid/launch-hosted-hub-1-13.toml` and rows of `facts/supervisor-facts.json`; v1.51: `transcripts/ui/child-open-from.json`; v1.53: `panels/valid/column-gap-tight.json`,
`panels/valid/label-gap-ignored.json` and `panels/invalid/column-gap-{loose,number,null,upper}.json`). The vectors are
edited by hand, each in the PR that changes its result: the generator #914 used was never
committed (`**/tools/*` is git-ignored) and no copy survives. A future generator lives at a tracked
path (`scripts/`).
A panel vector's index entry may carry `context.actions`, the module's `[[actions]]` ids, and
(v1.29) `context.launches`, its `[[launch]]` ids. (v1.37) A manifest's may carry
`context.app_file`: it is read as an app file being added (§3). The
spec version is kept in step by a drift test: this file's status line, `index.json`'s `contract`,
the vectors README and the schema's `spec` (`SPEC_VERSION` in the Rust crate) must agree.
`index.json` gives each file's expected result: `valid` (with the normalized fields) or `invalid`
(with the §15 id). The Rust crate and Vulpes's models MUST pass every vector. A spec change that
changes a result changes the vector in the same PR. Vectors MUST use placeholder ids only and
never name a private module (§13.2).
