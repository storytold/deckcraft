# TASK §9 acceptance audit — refreshed 2026-12-22

The ten acceptance criteria of `TASK.md` (its "Критерии приёмки" section, §9 in the
work breakdown), traced to code and tests on the truth branch `collab/integration` at
`c63c73955` (merge of `origin/main` `a9214fcc4` onto `2534482fc`, which carried the
docs above the merges `b65e0876`/`7802e69fb` of `origin/main` `54bbcbda`/`1263edbb5`;
line numbers read on that head). The last green gate is on that tree:
`cargo xtask ci` 8/8 — fmt, pdf-deps, clippy, test **2836 passed, 2 skipped**, doctest,
assets, layers, wasm — log
`../.craft/artifacts/20261222/deckcraft-gate-drift-a9214fcc4.log`. The merge also
resolved a semantic conflict in `crates/engine/src/cmd/table.rs`: upstream's `with_table`
now takes a `ShapeId`, so the branch's `table.cellFormat` resolves its table with
`table_id` like the other table commands (the first gate attempt failed to compile; log
`.../deckcraft-gate-drift-a9214fcc4-attempt1.log`). The earlier green heads `7802e69fb`,
`b65e0876`, `47bc020a`/`ef3cd2a9`, the browser-acceptance head `9257fc71` and merge heads
`23739aca`, `720a13a1` are superseded; this file is a docs commit above the green merge
head and changes no code.

**Status on 2026-12-22 (truth `c63c73955` + this docs commit).** All ten criteria stay met.
The last green code head is `c63c73955` (merge of `origin/main` `a9214fcc4`; `cargo xtask
ci` 8/8, test **2836 passed, 2 skipped**); the acceptance audit and
`adapters.md`/`STATUS.md` are docs above it. None of the three merges since the 2026-12-21
refresh (`54bbcbda` → `b65e0876`, `1263edbb5` → `7802e69fb`, `a9214fcc4` → `c63c73955`)
touches `.github`, crate pins (`83724dbd`/`c87184c6`) or `Cargo.lock`; test line references
below were re-read on `c63c73955` and did not move (the upstream changes cover
`SECURITY.md`, Linux packaging scripts, `crates/render/src/tests_wild.rs` and
`crates/engine` table selection/caret affinity). TASK §7/§8/§9 are closed, and every
TASK §2 surface listed in the boundary below now has an adapter operation (increments 1–8
of the §2 slice, 2026-12-15..2026-12-18); the one open item is the four-crate re-pin
described in "Next" below.

| # | Criterion | Evidence (test → file) | Verdict |
|---|---|---|---|
| 1 | Two or more clients edit one presentation at once | `two_clients_converge_on_slide_and_text` (conformance.rs:122); `two_clients_converge_over_the_wire` (transport.rs:220); `a_room_and_two_clients_converge_through_the_shared_relay` (relay_service.rs:244); `two_clients_over_loopback_converge` (collab-server/tests/room.rs:157); `two_clients_edit_structure_and_text_and_converge` (big_deck.rs:333); desktop over `wss`: `two_desktop_windows_join_over_wss_and_share_the_deck` (apps/deckcraft/tests/live_wss.rs:214) | met |
| 2 | Cursors, selections and participants are visible | in-process: `the_participants_pane_lists_the_second_actor` (apps/deckcraft/src/collab.rs:594), `the_canvas_paints_the_second_actor_caret` (:615); panel/canvas: `the_participants_panel_is_a_named_list_of_roles_and_focus`, `the_canvas_paints_a_remote_frame_caret_and_name` (ui-egui/src/presence_tests.rs:55, 89); hosted window: `a_peer_selection_and_caret_reach_the_slide_as_marks` (ui-egui/src/collab/live.rs:2167); `an_off_presence_view_adds_no_panel` (presence_tests.rs:119); the `wss` room's pane lists the peer (`apps/deckcraft/tests/live_wss.rs`) | met |
| 3 | Slides, shapes and order converge without loss | `Op::SlideInsert/SlideDelete/SlideMove`, `ShapeInsert/Delete/Geometry/Rotation/Fill/Outline/Effects` (ops.rs:438); two-client structural convergence, delete/type race and slide move (conformance.rs:122, big_deck.rs:333); stacking order survives restores (`multiple_shape_restores_keep_their_stacking_order`, conformance.rs:2205); restarted journal replays the same document (`a_restarted_room_replays_the_journal`, conformance.rs:146; `a_restarted_room_replays_its_journal`, room.rs:369) | met, with the §2 boundary below |
| 4 | Reconnect works | `a_reconnect_resends_unconfirmed_sets_and_the_room_dedups_them`, `a_set_queued_while_offline_travels_on_the_next_connection` (transport.rs:247, 273); `a_relay_that_closes_the_room_reconnects_after_the_backoff` (relay.rs:360); `a_socket_that_outlives_its_token_is_retired` (identity.rs:250); catch-up by welcome snapshot (big_deck.rs:232) and full replay (conformance.rs:146, room.rs:369) | met |
| 5 | Per-user undo/redo | `undo_reverses_an_actors_text_insert_and_redo_replays_it` (conformance.rs:792); per-actor parity across cells (:821); a peer edit in the same body refuses the undo (:848); window takes back only its own step (`undo_takes_back_only_the_local_actors_step`, apps/deckcraft/src/collab.rs:665); host/room history moves reach every replica but only the actor's stack (`a_host_history_move_takes_back_only_its_actor_and_reaches_every_replica`, live.rs:2214; `a_windows_history_request_moves_the_room_stack_and_reaches_every_replica`, live.rs:2257); history survives a join/reconnect (big_deck.rs:283) | met |
| 6 | A viewer cannot edit | `a_viewer_is_refused_at_the_session_and_still_receives` (conformance.rs:200); `a_viewer_is_refused_on_the_wire_but_reads` (transport.rs:304); `a_viewer_is_refused_over_the_relay_and_an_editor_takes_the_lock` (relay.rs:412); `a_viewer_is_read_only_through_the_contract` (conformance.rs:2745); media `PUT` is `403` for a viewer (room.rs:723); a demoted editor's next frame is refused (transport.rs:321) | met |
| 7 | Commit creates a new version, the original survives | `Session::commit` builds the package with `deckcraft_pptx::export` and applies the etag compare-and-set (session.rs:1619, contract.rs:193–239); `a_commit_conflict_keeps_the_original` (conformance.rs:219) — a `409` accepts no etag and writes nothing; the built `.pptx` re-imports and opens in a reader (`a_room_of_two_clients_commits_a_pptx_a_reader_opens`, open_in_reader.rs:118); the sink seam round-trips (`a_snapshot_travels_through_the_commit_sink`, conformance.rs:1188). The cabinet's version store is the host's `CommitSink` (adapters.md, "Commit and the cabinet") | met at the seam; the cabinet callback is outside this repository |
| 8 | Single-user mode intact; feature behind a flag | `deckcraft-ui-egui`'s `collab` feature is off by default (ui-egui/Cargo.toml:12–16); the desktop keeps the room optional (`Option<Room>`; main.rs:68–70) and the pump is an empty `SessionPump` until a session is configured (`SessionPump::default()` / `deployment()`; main.rs:73–74, 603–605); `a_launch_without_a_session_leaves_the_single_user_editor_alone` (live.rs:2448), `the_participants_pane_needs_a_collaboration_host` (ui-egui/src/tests.rs:2133), `an_off_presence_view_adds_no_panel` (presence_tests.rs:119). The app's `default = ["collab"]` turns the feature on so `cargo xtask ci` compiles and tests it; behaviour without a session is single-user | met, with the flag nuance below |
| 9 | RFC, protocol, tests, documentation | RFC-0020 (live collaboration, merged in `storytold/craft-contrib` 2026-11-13); the wire and frame contract in `adapters.md` (§ WebSocket transport, JWT, relay, host bridge) and module docs in `src/lib.rs`; dated pass records in `STATUS.md`; suites: `conformance.rs` (4 373 lines), `transport.rs`, `relay.rs`, `relay_service.rs`, `big_deck.rs`, `arrangement.rs`, `open_in_reader.rs`, `identity.rs`, `collab-server/tests/room.rs`, `collab-server/tests/tls.rs`, `collab-client/tests/it/cabinet.rs`, `apps/deckcraft/tests/live_wss.rs`; 8/8 gate on `c63c73955` (2836 passed, 2 skipped) | met; the stale 2026-12-08 "Deliberately not here" list is corrected in `adapters.md` |
| 10 | PR in `storytold/deckcraft` | PR #2791 `feat(collab): adapter change sets for slides, shapes and text` — `OPEN`, `MERGEABLE`, head `2534482fc` when audited (live read 2026-12-22; this commit fast-forwards the same branch to the merge head `c63c73955` plus docs — read the head, don't carry it). #2790 is a separate AGENTS sync and stays untouched. ADR-0027 keeps the merge off the critical path; the truth branch lives in the fork | met |

## Boundaries and the next increment

- **Grouping and z-order editing.** Now an operation (2026-12-13): `Op::Arrange` carries
  `Move`/`Group`/`Ungroup` over slide keys on the authority and every replica, with an atomic
  `Place` and the contract's `ZOrder` anchors (`adapters.md`, "The app-side Arrangement";
  `arrangement.rs`, and the `MockHub` two-client case in `live.rs`). An untouched
  grouped/restacked slide is still byte-identical after join and convergence
  (`big_deck.rs:402–405`); an engine command outside the adapter's vocabulary is refused
  by the capture (`changes content the adapter cannot send yet`, live.rs:1042/1048) and the room
  document is restored, so nothing is silently lost. A reparent through a move is refused
  until the engine names that command; group/ungroup are the reparent path.
- **Other §2 items.** Closed 2026-12-15..2026-12-18 through increments 1–8 of the §2 slice
  (`adapters.md`, "The format surfaces left for the shared contract" and the dated sections
  under it): slide playback settings (`Op::Transition`/`Op::Animations`), table structure and
  properties (`Op::TableStructure`/`Op::TableProperty`), chart data/options
  (`Op::ChartData`/`Op::ChartOptions`), per-index animation and `applyAll`
  (`Op::AnimationEdit`/`Op::TransitionApply`), chart type (`Op::ChartType`), SmartArt edits
  (`Op::SmartArt`) and new picture bytes through the room media store (`Op::PictureInsert`).
  Remaining stated boundaries are inside those sections: replacing an empty placeholder by a
  picture or picture fills stay refused by the proof, per-series chart styling is outside the
  shared data/options payload, a SmartArt picture node names media the document's store already
  holds, and a structured-command envelope/cell-range address in shared craft-libs is still
  owed (the adapter uses its existing structural/command classes and opaque bodies).
- **Commit and the cabinet.** `Session::commit` returns the built `.pptx` and enforces
  the etag; a `409` keeps the original. The cabinet callback that stores a new version
  and the desktop "save to cabinet" command are host-side and outside this repository
  by design (`CommitSink` is the seam).
- **Media over `wss`.** Closed 2026-12-14: the native build's TLS client dials the room and
  now also fetches its media through the same tunnel (`media_fetch_over` over the adapter's
  HTTP framing, `Tls::media_fetch` in `deckcraft-collab-client`), so a desktop `wss://` session
  reads `GET /rooms/<room>/media/<id>` inside the tunnel; `a_picture_arrives_over_the_wss_tunnel`
  (`apps/deckcraft/tests/live_wss.rs`) proves two windows install the room's picture. The browser
  keeps its own `fetch`, and a `ws://` room keeps plain HTTP. An id the store does not hold still
  stays a placeholder.
- **Flag nuance (docs).** `apps/deckcraft/Cargo.toml` turns `collab` on by default so
  the gate builds and tests it; `apps/deckcraft/src/collab.rs` now says the feature
  gates the room rather than that it is off by default. The runtime is still
  single-user without a session.

## Browser run of the web half (2026-12-14)

Two tabs of the `apps/deckcraft-web` bundle (`trunk build --release`, the default `collab`
feature) on one room behind a same-origin cabinet stand-in, in headless Chromium (Playwright's
`chromium-1255`), against the real `deckcraft-collab-serve` listener and its disk store, on
`9257fc71` (before `origin/main f6060fbf` merged as `23739aca`; the drift touches no live-path
file). Ana and Bob (editors) join the same `sessionId`; the seeded sample deck and its one picture
arrive as the Welcome snapshot plus `GET /rooms/<room>/media/<id>` behind the session's ticket
(74 bytes installed into the replica); Ana's shape insert reaches Bob, Bob's new slide and shape
reach Ana (8 → 9 slides on both); the second peer appears in each pane. With the page server
freezing the client→room bytes, an edit is submitted and the socket cut (`Offline`): the client
redials, the room answers `Welcome` and the unconfirmed set is resent (room version 3 → 4, one
copy at the peer, no duplicate), the first browser evidence of criterion 4 outside the adapter's
own mock links. `file.saveBytes {format:"pptx"}` returns a 38 616-byte PK zip with
`ppt/presentation.xml` and `ppt/slides/slide1.xml`, and Save hands the host bridge the
presentation's package (the cabinet's `CommitSink` stays host-side). The presenter window
(`show.presenter` + `show.fromStart`, `#craft-link=`) loads without an exception, and a viewer
(`role=viewer`) is told `mayWrite=false`, changes nothing (`Not shared: a viewer cannot edit the
deck. The document was restored.`) and still receives an editor's next edit. No tab throws and no
tab logs a console error. Harness, fixtures, screenshots and the transcript:
`.craft/artifacts/20261214/deckcraft-browser-acceptance/`.

The run found five live-path defects, all fixed with this record: the browser auth was written
before the socket opened and lost; the feed never redialed, so a reconnect stranded its outbox;
presence was published before the room was live and recorded as announced, leaving the pane with
only the local row; the presenter popup called `std::time::SystemTime::now()` and panicked on
wasm32 (`time not implemented on this platform`); and `ui.inspect` carried no room while `view`
marked the local row by the page's name instead of the room identity. `crates/collab-server` also
gained the runnable listener (`deckcraft-collab-serve`: bind address, HS256 secret, app/room,
durable store, optional `.pptx`/`.png` seed and TLS files, idle TTL), because the crate had none.
A peer row keeps the room identity (the ticket's `sub`); the page's display name labels the local
row only, because presence frames carry actor ids.

## Next

No TASK §2 surface and no TASK §7/§8/§9 item is open on truth `c63c73955`
(this docs commit sits above it). The four
`craft-*` crates (`craft-live` #8139, `craft-crdt`/`craft-live-relay` #8201,
`craft-crdt` Texts #345, `craft-structure` #8547) are pinned at their
fork heads (`83724dbd`/`c87184c6`); live read 2026-12-22: #8139 `OPEN`/`MERGEABLE`
head `a2dacd5e`, #8201 `OPEN`/`MERGEABLE` head `83724dbd`, #345 `OPEN`/`CONFLICTING`
head `cef9e963`, #8547 `OPEN`/`MERGEABLE` head `c87184c6`. The only open item is one
re-pin of all four to the craft-libs merge commit once #8139/#8201/#345/#8547 land in
`storytold/craft-libs` (#345's conflict has to clear first). The adapter already
implements every §2 surface on the existing structural/command classes and opaque
scopes (increments 1–8, `adapters.md`), so the re-pin is a lockfile move with no wire
change.
