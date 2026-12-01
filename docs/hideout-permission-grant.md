# Module permission grant (#1178)

Status: the registry layer, the control pipe with its caller check, the `hideout modules`
CLI, router narrowing and the hub-side updater hook are built and tested. The Modules-page dialog
and Permissions section are **not built yet**; this page records what they must do, from
`docs/hideout-permission-dialog-ux.md`.

## What exists

- `Registry::permission_list(id)` returns the list the dialog and CLI show: items with group,
  plain line, state (asked, never, overlap) and the **list code** (16 hex digits of the SHA-256
  over id, version, manifest hash, program path, program hash and the items).
- `Registry::approve_listed(id, code, chosen, declined, now, by)` records a grant only if `code`
  is the list now (else `permission.list_changed`, nothing written). Never-listed and overlapping
  items are refused and recorded as declined. Items in neither set stay pending.
- `Registry::revoke_items(id, items)` only narrows.
- `Registry::attest_update(id, version, by, now)` is reached only through
  `Supervisor::attest_verified_update(id, &Verified)` (hub-side, no path argument: the new program is
  `run[0]`), and a `Verified` exists only for a `latest.json` whose Ed25519 signature checked out; it keeps a grant across a new program file in the same install
  folder and records the history (`bound.attested`). Any other program change voids the grant.
  This is weaker than binding to one hash; see contract section 6.4.
- `Supervisor::turn_on` refuses with "Hideout needs your OK first. Press Turn on… to review."
  while permissions are pending or the binding is void.
- `Supervisor::review_approved(id, code, chosen, declined, by)` grants for the list the user saw.

## Built in the Apps page

- `crates/hideout/src/permission_actions.rs` (`PermUi`) opens the dialog from Turn on, the row's
  Review button, the Permissions header line and Change... Allow calls `grant_listed_in` (router
  widened after the file write) and then turns the module on or lets the pending update swap run
  (`Supervisor::review`). Turn off and Turn all off call `revoke_items_in` (router narrowed first).
- A list that changed while the dialog was open is refused (`permission.list_changed`) and the
  dialog reopens on the new list with the reason on top. After a void, Review then Allow starts
  from the last choice.
- A live-stream item (`channel.open`) says what the stream carries on a line under it, in the
  dialog, on the app's page, on the Apps page and in `hideout modules permissions <id>`. A sensitive or
  unknown stream is listed with the Sensitive items; a stream of key presses sits under "Keys in
  every app" on the Apps page. The states and words are in contract section 6.2.
- The Permissions section shows Allowed / Off / Can't be allowed. Tests live in
  `permission_actions.rs` and `crates/hideout-registry/tests/permission_grant.rs`; the render test
  writes `review/built-permission-*.png`.

## CLI grants queue and wait for the user (#1183)

`hideout --modules grant <id> ... --listed <code>` no longer writes anything. The control pipe
checks the code against the list now and the named items against the grantable ones, then records
a request in the hub's memory (`crates/hideout/src/grant_queue.rs`: module id, list code, items)
and answers exit 3 with "Queued ... Nothing is allowed yet". A stale code, an item that is not in
the list and `--keyboard` (which has its own window) are not queued. A newer request for the same
module replaces the older one; restarting the hub drops them all.

The Apps page shows a header line "A command asked for permissions for X" (no count: the
dialog's own count is the true one) with Review
and Not now. Review opens the normal dialog (`PermUi::open_queued`) as it normally would,
whatever the command named; anything the command asked for that isn't ticked is marked "Asked by
a command", listed even when it is an everyday item, and explained in two lines under the reason.
Only the user's Allow writes the grant, for the list code
the dialog shows (the same `grant_listed_in` as any Allow, recorded as `by = "dialog"`). If the
list changed since the command, the request is dropped and the dialog opens on the new list with
the reason on top. Not now on the header line drops the request; any Allow in the dialog for
that module answers it. A module that holds the user's token can therefore
still run the CLI, but all that does is put a line in the hub's window.

`deny` and `revoke` only narrow, so they still apply at once.

Test seam: a lab hub (`lab_control::enabled`: its own folder and lab mode allowed, never the
user's default folder) is served with `auto_confirm`, and there `grant` applies directly as it did
before, so lab runs stay headless. The user's hub always queues. Tests use the same parameter
(`serve(..., auto_confirm)`): `control::tests::cli_grant_leaves_permission_unchanged_until_confirmed`
and `permission_actions::tests::a_queued_cli_grant_opens_with_the_normal_ticks_and_confirming_applies_what_is_ticked`.

Residual limit: the queue is only a request; a module outside an AppContainer can still synthesise
the click in the hub window (see Design limit below).

## Still to build

- The attestation history in the section, the "Waits for your OK" row wording, and the Review
  button on the module page's own update line (still greyed).
- Signer-bound grants (#383 / row D), the tightening of contract section 6.4.

## The updater's hand-off (built)

The app can't call the hub to attest (it runs inside the module's Job Object, and the control
pipe and router refuse that). Instead, before an install in module mode, `update.rs` leaves the
verified release's `latest.json` and `latest.json.sig` in `%LOCALAPPDATA%/Foxglove/updates/attest-handoff.json`
(`foxglove_update::handoff`). The file is only a carrier. After the legacy `foxglove` module's
planned exit, once the installer helper has finished and before the restart, the supervisor
(`attest::attest_from_handoff`) takes the file (read once, deleted, ignored when older than an hour),
checks the Ed25519 signature itself with the update key, requires the release to be newer than any
version already attested for the module, and calls `attest_installed`, which still needs a bound,
not void grant and the same install folder. Any other module's planned exit never reads it. A failure
anywhere means the change voids at the next check as before (the user is asked again).

Guards added after the security review: the version rule always applies (strictly newer than the
installed and every attested version; if neither parses, refused); the hand-off must be newer than the
module's current instance; and the signed manifest must carry `exe_sha256` and the program at
`run[0]` must match it (a release without the hash is refused, F3). The control pipe keeps the caller check on retired jobs (children that outlive their
module), opens the client once, refuses a bad caller without reading, and reads with a 2 s deadline.
An Allow widens the router only by what it granted, never by what `inventory.json` says, and a
binding also records the program's arguments (a change voids).

The hash-in-manifest is the real fix and is now required (F3): a version alone says nothing about
the file in the folder, so a signed release without `exe_sha256` is refused (fail closed, no
version-only fallback). The release pipeline (`.github/workflows/app.yml`) already emits it via
`foxglove-update manifest --exe-sha256 <hex>`. A refused update voids at the next check and the
user is asked once again.

### Design limit

A module outside an AppContainer has the user's token: it can inject into or drive `hideout.exe`,
synthesise input to the hub's dialog, or write `inventory.json`. "A module never grants itself" is
full only for AppContainer modules unless the hub home and install folders get ACLs and every grant
needs a real click in the hub window. Follow-ups: DACL on the hub home. Done: job UI-limit flags (#1194); queue-and-confirm for CLI
grants (#1183); #1184: the CLI client asks the kernel who serves the
control pipe (`GetNamedPipeServerProcessId`, on the connection it then uses) and sends nothing
unless that is `hideout.exe` in its own install folder, same user, Medium integrity or above, no
AppContainer (`foxglove_plugin::owner::open_verified`); a squatter gets exit 1 `hideout.pipe.foreign`.

Hub-home DACL (#1181): evaluated, not shipped. Same user token means the module is the owner of
`inventory.json` and holds `WRITE_DAC`, so any ACE meant to keep it out is undone by it (test:
`same_user_dacl_does_not_keep_the_owner_out`). Effective routes need another principal: run
outside-container modules at Low integrity with Low-labelled `data\` (breaks `files` modules), a
restricted token, or a hub-side service owning the file. See contract §6.4.

Known limit: this proves "a signed release was installed by the updater", not that the file on disk is
that release's file (the hash isn't in `latest.json`); the signer-bound grant below closes that.
