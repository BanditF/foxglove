# Implementation notes: the hub's cold page (#1218)

Branch `feat/hideout-cold-page`. Plan: `review/ux-plan-hideout-coldpage.md`. Contract 1.30, hub 1.7.

Polling: none. Every line, button state and result line is derived from events the hub already
gets (manifest, `module.<id>.state` and `.failed` facts, quarantine, the press outcome). No timer.
State lost on restart/reconnect: derived. The cold page is rebuilt from the manifest and facts
when the hub starts; only the "Started in the background." line and the last refusal are held in
memory, and a restart rightly drops them. Nothing is written to disk.

## What it is

An adopted app with a manifest `page` panel (no `when`) that has not registered a page gets a
hub-drawn page: one status line and one button for each `[[launch]]` entry. Before this, the Start
button lived inside a page that only exists after `ui.register`. The app is sent nothing for it
(no `ui.visibility`; a press on a cold Start button carries `cold: true` in `HubCall::Launch`, so
`start_pressed` skips `tell_outcome` and the app gets no `ui.event launched/launch-failed` either).

- `label` (optional, `[[launch]]`, spec 1.30, hub 1.7): at most 32 characters (the plan's limit; was 64 bytes), plain, non-blank, none
  of the hidden-in-name characters; untrusted; without one the button says "Start <name>". A label
  in a manifest below hub 1.7 is `manifest.hub`; a bad label is `manifest.launch`. Schema, Python
  SDK, vectors (4 new), docs and the existing vectors' hub numbers are updated like 1.29.
  `crates/hideout-panels/tests/vectors/vulpes.json` (Arete) is untouched and still passes.
- Review fixes (second pass): focus hand-over built (`ViewState.cold_focus` / `handover`: Tab to a cold
  Start button, then the app's own page puts the focus on its button for the same `launch` entry;
  dropped after 3 frames if it has none; the plan's "else the page heading" is NOT built, there is
  no focusable heading node in a panel body, focus is left to egui). `registered` is set only by a
  registration of a manifest `page` panel (accepted or rejected); a tile-only registration leaves
  the cold page (re-made by `sync_cold`). `update-*` states read the idle line ("isn't running
  yet"); `running` with no page keeps "Starting <name>..." (the app is up, the page is coming; the
  plan has no row for it). `launch_pressed` refuses a button whose node is `disabled`.
- Model: `PanelState::Cold { line }`, `HostedPanel.cold` and `.cold_note`, `PanelHost.registered`,
  `sync_cold`, `launch_outcome`, `Inbound::LaunchOutcome`.
- Panel feed (`panel_feed.rs`): `LaunchOutcome(None)` once a press is taken (a duplicate press
  within 1 s is not taken and so says nothing), `Some(result)` when the start ends, and
  `Some(Err(START_FAILED))` if the thread can't be spawned.
- Render: the status line is one egui node, role Status, polite, name = the visible text. The
  shell's own cards still win: when one draws, the cold line is suppressed (`panel_ui_quiet`) and
  only the buttons and the result line draw under it.
- Shell: `home_needs` skips cold panels; the tab strip maps a cold panel to Live (the facts still
  override it, as for any app).

## What must hold (and the test that holds it)

All in `crates/hideout-panels/tests/cold_page.rs` unless named.

1. Each state row of the plan has its exact line and its button on or off:
   `each_state_has_its_line_and_its_button`, `the_line_follows_the_state_and_the_failed_fact`.
2. A line is at most 64 bytes with any name (200 characters, wide characters), and names no id,
   module, grant, vendor or capability: `a_line_is_short_plain_and_never_names_the_machinery`.
3. A label (at most 32 characters; 33 is a parse error) names the button; otherwise "Start <name>"
   with the name cut at 20 characters; the longest ordinary label fits the 360-wide pop-out:
   `a_launch_label_names_the_button_and_the_default_is_start_name`,
   `the_longest_label_stays_in_a_narrow_window`. (A 32-wide-glyph label such as 32 W is about
   400 px and would run past a 360 pop-out; accepted, the drawn label is also cut at 32.)
4. Only a `page` without `when` gets a cold page; no tile; no entry means a line and no button:
   `only_a_page_without_a_when_gets_a_cold_page`.
5. Hand-over: the app's own registration replaces the cold page at the same index, keeps the
   `ViewState`, and the cold page never comes back (not on stop, crash, restart, new manifest):
   `the_apps_own_page_replaces_the_cold_one_in_place`. A rejected registration leaves a page the
   hub still shows; a removed app takes it away:
   `a_rejected_real_page_leaves_the_cold_one_and_a_removed_app_loses_it`. Keyboard focus on a cold
   Start button follows to the app's button for the same entry:
   `keyboard_focus_follows_the_start_button_to_the_apps_own_page`. A tile-only registration leaves
   the cold page: `the_tile_and_the_apps_registrations_are_not_the_cold_pages_business`.
6. A press starts one thing only when the button is enabled (the hub's `Launch` call, no
   `ui.event`); the greyed states (off, needs your OK, withdrawn, needs a newer Hideout) start
   nothing; drawing, redrawing and re-registering start nothing:
   `a_press_on_the_cold_page_asks_for_one_start_only_when_the_button_is_enabled`. A press made for
   the user (Space on a tile) starts nothing: existing `render.rs`
   `a_press_made_for_the_user_starts_nothing` (the cold button is the same node kind).
7. The result line: "Started in the background." plain; a refusal is the error-coloured notice in
   the refusal's own words; a taken press clears both; a line change clears both; a state change
   that leaves the line alone keeps it; not shown on the app's own page:
   `the_result_line_is_the_hubs_own_and_goes_when_the_next_press_or_the_state_changes`,
   `the_result_line_draws_and_a_refusal_keeps_the_notice`; the feed's pushes (clear, then result,
   none for a refused double press), and a cold press sends the app no `ui.event`:
   `panel_feed::tests::app_told_launched_and_failed`. The status line is one polite Status node
   named with the visible text and the button is named as drawn, enabled or not:
   `the_cold_line_and_button_are_named_as_drawn_for_a_screen_reader`.
8. Quarantine keeps the existing banner (no cold body); release gives the cold page back:
   `a_quarantined_app_keeps_the_existing_banner_and_release_gives_the_cold_page_back`.
9. The open activation is reachable (`take_opened`) and the app hears no `ui.visibility` for a
   page it never drew; visibility resumes with the real page:
   `showing_the_cold_page_is_the_open_activation_and_sends_the_app_nothing`.
10. Tray tile and Home's "needs you" count are unaffected (`home_needs`, the tile slot):
    `hideout-shell` `a_cold_page_is_not_counted_in_what_needs_you_and_hands_over_to_the_real_one`,
    `the_tile_and_the_apps_registrations_are_not_the_cold_pages_business`.
11. Contract: label validation and the hub 1.7 gate: `tests/hideout-vectors` (4 new vectors,
    `hideout-contract` `every_vector_matches_the_index`).

## Revert proofs

Run with `worktrees/_tools/cold-proofs.py <n>` (1 to 10) and `cold-proofs2.py <n>` (4, 11 to 24): it breaks the guard, runs the one test, restores
the file. Each failed as required (exit 101, the named test FAILED).

| # | Guard broken | Test that fails |
|---|---|---|
| 1 | `sync_visibility` no longer skips cold panels | `showing_the_cold_page_is_the_open_activation...` |
| 2 | `home_needs` no longer skips cold panels | shell `a_cold_page_is_not_counted_in_what_needs_you...` |
| 3 | an off app's button not disabled | `each_state_has_its_line_and_its_button` |
| 4 | `registered` not set (page registered) and the keep-the-real-page check removed | `the_apps_own_page_replaces_the_cold_one_in_place` |
| 5 | `release` no longer rebuilds the cold page | `a_quarantined_app_keeps_the_existing_banner...` |
| 6 | a line change no longer clears the result line | `the_result_line_is_the_hubs_own...` |
| 7 | the 20-character name cut and the 64-byte fit removed | `a_line_is_short_plain_and_never_names_the_machinery` |
| 8 | `launch_outcome` applied to the app's own page | `the_result_line_is_the_hubs_own...` |
| 9 | a taken press pushes a result instead of the clear | `app_told_launched_and_failed` |
| 10 | a label allowed below hub 1.7 | `every_vector_matches_the_index` |
| 11 | a greyed button drawn clickable, the render `!off` guard removed AND `launch_pressed`'s refusal removed | `a_press_on_the_cold_page_asks_for_one_start_only_when_the_button_is_enabled` |
| 12 | a tile registration counts as the page | `the_tile_and_the_apps_registrations_are_not_the_cold_pages_business` |
| 13 | a cold press still sends `ui.event` | `app_told_launched_and_failed` |
| 14 | no focus hand-over | `keyboard_focus_follows_the_start_button_to_the_apps_own_page` |
| 15 | `update-*` read "Starting" again | `each_state_has_its_line_and_its_button` |
| 16 | `launch_pressed` no longer refuses a greyed button | `model::launch_tests::a_greyed_launch_button_queues_nothing` |
| 18 | the 32-character label cap widened | `every_vector_matches_the_index` |
| 19 | the cold line not a Status node | `the_cold_line_and_button_are_named_as_drawn_for_a_screen_reader` |
| 20 | safe mode (`module.<id>.held`) does not grey the cold Start | `cold_page::safe_mode_greys_the_cold_start_and_releases_it` |
| 21 | the `held` fact does not re-sync the cold page | same |
| 22 | the launcher does not refuse a held app | `app_launch::safe_mode_refuses_a_held_app` |
| 23 | crash-stopped, restarting, couldn't-start, updating stay enabled | `each_state_has_its_line_and_its_button` |
| 24 | an off app's cold tab looks live | shell `an_off_apps_cold_tab_looks_off` |

The greyed-button guards are layered (disabled prop to hover-only sense, render `!off`, model refusal,
and egui's own ignoring of clicks in a disabled ui), so no single one of the first three can fail
a cold-page test alone; proof 11 breaks all three together, proof 16 pins the model refusal with its
own unit test. Removing only render's `&& ui.is_enabled()` fails nothing (proof 17 passes): egui
already reports no click in a disabled ui, so that guard is a second line, not tested alone.

Proof 4 first passed with only one of its two guards broken (they back each other up), so the test
now also checks the app's tree and a non-Cold state after each state change, which is what the guards
protect. Proof 5 breaks the `sync_cold` call in `release`: the `!p.cold` check beside it is a
second line that the call overrides.

## Rendered states for UX review

Window-free, from the real renderer (`panel_ui`), name "Example Art", light and dark:

1. idle (no state): "Example Art isn't running yet." + [Start Example Art]
2. starting: "Starting Example Art..." + enabled button
3. off: "Example Art is off. Turn it on in the Apps page." + greyed button
4. install-failed with `failed=ok`: "Example Art needs your OK. Review it in the Apps page." + greyed
5. install-failed otherwise: "Example Art couldn't start. Try again in the Apps page." + greyed (the card's own button is the one way)
6. crash-stopped / crash-looped: "Example Art stopped after 5 crashes. See the Apps page." + greyed
7. restarting: "Example Art is restarting." + greyed
8. revoked: "This version was withdrawn. Update the app." + greyed
9. needs-hub: "Example Art needs a newer Hideout. Update Hideout." + greyed
10. waiting: "Example Art is waiting for another app." + enabled
11. quarantined: the existing banner (no cold body)
    (running: "Starting <name>..."; update-busy, update-waiting: the idle line, enabled; updating: the idle line, greyed)
    safe mode (`module.<id>.held`): whatever the line, the button is greyed; the launcher also refuses a press with "Safe mode is on. Press Start normally in the Apps page."
12. after a start: the line plus "Started in the background."; after a refusal the error notice
13. a label (32 characters at most): [Open the web console] in place of [Start Example Art]
14. a 200-character name: cut at 20 characters with an ellipsis, line within 64 bytes

No PNGs were produced in this pass (nothing was launched or rasterised); the state strings and
button flags are asserted by tests 1 to 3 above, and the rows 1 to 14 can be rasterised with the
`game_mode_review.rs` pattern if the UX review wants images.

## Not done / notes

- The shell's own cards (`stopped_card_ui` and the others) still draw first for the states they
  own; the cold line is quiet under them. This is the only place the plan's "one line" has two
  sources, and it is never both.
- UX review fix: (1) safe mode greys the cold Start and the launcher refuses a held app. (2) the cold Start is
  greyed under the hub's own cards (stopped after crashes, restarting, couldn't start, updating). (3) an off
  app's tab now looks off (`Shell::panel_look`; small). (4) wording: install-failed is greyed, so the "Try again"
  line stays as is; the "5" in the crash line is tied to `CRASH_LIMIT` by a test.
- Not pushed; no PR.
