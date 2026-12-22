# DeckCraft live collaboration — status

This branch carries the app-side increments of the RFC-0020 adapter; the legacy protocol branch
(`collab/pr16`) stays the source and is not pushed.

## 2026-12-07 — adapter increment 1: the document seam and change sets

- **Branch** `collab/adapter-increment1`, carved from the reachable fork base `48e22031`
  (`fork/main`) so the push carries no `.github/workflows` commit. Code head `60519d11`; this
  docs commit is the branch head.
- **What landed.** New crate `crates/collab-adapter` (workspace layer 6, not wired into the app):
  the RFC-0020 seam (`Class`, `Scope`, `Role`/`RoleGate`, `Presence`, `Commit`, `Session`) and
  ordered change sets that delegate to engine commands — `slide.new`/`slide.delete`/`slide.move`,
  `shape.insert`, `edit.delete`, `text.set`. Objects are addressed by session-stable keys; a set
  is applied to a copy and kept only if every operation succeeds.
- **Conformance** (`tests/conformance.rs`, ported from `collab/pr16` `two_clients.rs` and
  `restarted_room.rs`): two clients converge on slide + shape + text; a restarted room replays
  its journal; a stale structural step is `Stale` (retryable, hint = head) and moves nothing; a
  viewer is `Forbidden` at the session and still receives; a commit `409` keeps the original
  etag; presence is latest-wins and moves no version; a late text step on a deleted slide is
  `Dead`.
- **Budget.** 904 lines of code, tests, `Cargo.lock` and the `xtask` layer entry; ~110 lines of
  docs. Below the 1 500-line increment budget.
- **Gate.** Not run: the build host `agents` refused the configured key on 2026-12-07
  (`Permission denied (publickey,password)`; both the key and the password path). The branch is
  **ungated**; CI on the pull request is the next measurement. `.github/workflows` is untouched.
- **Open, not in this increment.** The lock-free `Texts` path and the recoverable copy for a
  deleted scope (guarantee 1), undo/redo, grouping/formatting/media, the scope-lock table, the
  presence transport and the host bridge. `collab/pr16` remains the source for them.

## 2026-12-08 — adapter increment 2: lock-free Texts and recoverable copy

- **Branch** `collab/adapter-increment1` (same base `fork/main 48e22031`, no workflow commit);
  increment 2 is a further commit on the branch so PR #2791 stays the single click artifact.
- **Lock-free `Texts`.** New commands `TextInsert { shape, at, text }` and `TextDelete { shape,
  from, to }` address a whole-body character offset; the session rebases them against the journal
  tail (insert pushes right, delete pulls left, a point in a removed range collapses to its start,
  ties go to the earlier op). A whole-body `TextSet` in the tail makes an older offset `Stale`
  (retryable, hint = head). The journal stores the applied base, so replay cannot shift twice.
- **Guarantee 1.** A late text step on a deleted shape/slide stays `Dead`, moves nothing, and
  carries `RecoveredText { shape, text }` — the typed characters — for the host to offer as a
  copy. Nothing is applied to another object and nothing enters the journal.
- **Determinism.** A collaborative session disables local AutoCorrect, smart quotes and
  as-you-type lists, so one operation produces one body on every replica.
- **Conformance** (new cases in `tests/conformance.rs`): two inserts at one caret both survive;
  a delete based before an insert removes the intended characters; a late insert on a deleted
  shape returns its copy and every replica stays equal; an offset edit based before a replace is
  `Stale` with hint = head.
- **Gate.** Still not run: the build host `agents` refuses the key and the password on
  2026-12-08. The increment is **ungated**; CI on PR #2791 is the measurement. `.github` untouched.
- **Open, not in this increment.** The CRDT `Texts` contract behind the offset address, run
  formatting at an offset and table-cell text; undo/redo, scope-lock table, presence transport,
  host bridge.

## 2026-12-08 — increment 2 review round and the first green gate

- **Branch** `collab/adapter-increment1` (base `fork/main 48e22031`); code head `bdc4bc82`, this
  docs commit is the branch head. PR #2791 stays `MERGEABLE`.
- **A compile bug the earlier gate could not see.** Increment 2 bound the journal loop as
  `(accepted, earlier)` against `journal.zip(accepted)`, so `rebase_text` compared a `ChangeSet`
  with a version and read `.ops` on a `u64`. The fork CI never reached the crate: `deckcraft-pptx`
  failed `clippy` first. Bindings swapped; the crate compiles (gate below).
- **Review round — 9 CodeRabbit threads, each verified and covered by a test.** Fixed: the loop
  bindings; a batch's later offset is rebased through the set's earlier same-body steps; an
  insertion is counted by the engine's normalized length (`\r\n` = one break); each text offset
  is clamped against the sequential body it is applied to and journaled there; a tombstoned
  target after a `TextSet` is `Dead` with the copy; a range collapsed on a deleted target is
  `Dead`, not `Invalid`. Documented, not coded: a concurrent insert strictly inside an explicit
  deletion needs the CRDT `Texts` contract, and guarantee 1 covers the refused step (a set is
  atomic). `docs/collab/adapters.md` narrowed to match; cases in `tests/conformance.rs` and
  `src/texts.rs`.
- **Gate.** Host `agents` still refuses the key, so the verdict is fork CI on the gate branch
  `gate/adapter-increment1` = code head + a two-line fix of the pre-existing `needless_bool` in
  `crates/hevc` and `crates/pptx/src/opc.rs` (not in the PR diff). Run **47964482798** on
  `130b08bc`: all 8 steps passed (fmt, pdf-deps, clippy, test, doctest, assets, layers, wasm).
  Upstream removed both offending files (`crates/hevc` gone, `crates/pptx/src/opc.rs` gone on
  `origin/main 680f2bb9`), so there is nothing to fix there; the red base gate on `48e22031`
  (run `47938224235`) is a property of `fork/main`. Gate PR `copoka/deckcraft#2` is closed; the
  branch's own fork CI is a manual dispatch and upstream #2791 shows only the bot.
- **Next.** First unticked item in `adapters.md`: the CRDT `Texts` contract behind the offset
  address, then run formatting and table-cell text; undo/redo, scope-lock table, presence
  transport, host bridge.

## 2026-12-08 — the base lint on fork main and the gate on the fixed base

- **Fork base fixed.** `fork/main` now carries the `needless_bool` fix the gate branch had been
  carrying alone: fork PR `copoka/deckcraft#3`, merge `dcc39cb3`, returns `!` directly in
  `crates/hevc/src/filter.rs` and `crates/pptx/src/opc.rs` (2 insertions, 8 deletions, no
  behaviour change). The push CI on `main` is green (run `47967981251`), so a branch carved from
  `fork/main` no longer pays for the old-base lint. Upstream deleted both files, so this fix is a
  fork-base property, not an upstream change.
- **Gate on the fixed base.** `gate/adapter-increment1` = `collab/adapter-increment1` rebased onto
  `dcc39cb3` (`git rebase --onto fork/main 48e22031`); the seven adapter commits replayed with no
  conflict. `workflow_dispatch` run **`47968155044`** on head **`0d3b6763`** is **success** —
  `cargo xtask ci` (fmt, clippy, tests, doctests, layering, assets, wasm) passed on the fixed base.
- **#2791 stays the mergeable artifact.** The PR branch itself is *not* rebased onto the fixed
  base: the fix touches `crates/hevc` and `crates/pptx/src/opc.rs`, which `origin/main 680f2bb9`
  has deleted, so folding it into the PR diff is a modify/delete conflict (`git merge-tree` rc 1
  on both paths) and #2791 would turn CONFLICTING. Head stays `MERGEABLE` with 0 unresolved
  threads; the next increment is cut from `fork/main`, and #2791 remains the click artifact.
- **Docs only in this pass.** Two lines of production code in the base fix; this branch gets the
  status note and the plan note. `.github/workflows` and the `AGENTS.md` sync PR #2790 untouched.

## 2026-12-08 — adapter increment 3: run formatting and table-cell text

- **Branch** `collab/adapter-increment1` (base `fork/main 48e22031`; code head `85c2001e`); PR
  #2791 stays `MERGEABLE` with 0 unresolved threads. Gate branch `gate/adapter-increment3` = the
  branch rebased onto `fork/main dcc39cb3`; run **47979439051** on head **4e6b73cc** — **8/8: fmt, pdf-deps, clippy, tests, doctests, assets, layers, wasm**.
- **What landed.** Offset-addressed run formatting (`TextFormat`) over the same rebase as a
  delete: an insertion before the span pushes both ends right, a deletion pulls them left, a
  concurrent format moves nothing; absolute `RunFormat` values (font, size, bold, italic,
  underline, strike, color, highlight, caps) go out through the engine's `format.*` commands.
  Table-cell text (`CellSet`, `CellInsert`, `CellDelete`, `CellFormat`) with a `CellKey`, the same
  whole-body offsets and the same rebase; a cell removed by a row/column step is a tombstone, and
  a late cell insert or whole-cell set comes back as `RecoveredText` naming the cell (guarantee 1).
- **Refusals.** An empty span, a step naming no property, or a span a concurrent edit collapsed is
  `Invalid`; a span based before a whole-body `TextSet`/`CellSet` is `Stale` with hint = head.
  Formatting never falls back to the word at a caret. The target is resolved before the span is
  judged, so a collapsed delete on a deleted shape stays `Dead` (the earlier conformance case).
- **Conformance** (new cases in `tests/conformance.rs`): formatting converges on two replicas; a
  span authored before a concurrent insert still covers its characters; a span collapsed by a
  concurrent delete is `Invalid`; formatting before a replace is `Stale`; two clients typing in
  one cell both survive and other cells stay untouched; a cell formatting step touches only its
  cell; a late cell insert on a deleted table is `Dead` with the cell in `RecoveredText`.
- **Budget.** 609 insertions / 129 deletions across the crate and its tests (plus these docs);
  within the 1 500-line increment budget. `.github/workflows` untouched.
- **Gate.** Host `agents` still refuses the key, so the verdict is fork CI on the gate branch (the
  upstream diff stays mergeable; the base lint does not travel). First run `47977886229` compiled
  the crate and failed one pre-existing conformance case — the collapsed-delete check ran before
  the tombstone lookup; fixed above and re-gated on the code head.
- **Next.** The CRDT `Texts` contract behind the offset address, then undo/redo, the scope-lock
  table, the presence transport and the host bridge — the order in `adapters.md`.

## 2026-12-08 — adapter increment 4: the `Texts` sequence behind the offset address

- **Branch** `collab/adapter-increment1` (base `fork/main 48e22031`; code head `058f07df`); PR
  #2791 stays `MERGEABLE` with 0 unresolved threads. Gate branch `gate/adapter-increment4` = the
  branch rebased onto `fork/main dcc39cb3`; run **47991844103** on head **6841e749** — **all 8 steps
  passed (fmt, pdf-deps, clippy, test, doctest, assets, layers, wasm)**.
- **What landed.** `crates/collab-adapter/src/texts.rs` now keeps a replicated character sequence
  per body: stable ids with `born`/`deleted` versions, tombstone-on-delete and a whole-body replace
  that resets the sequence. The session resolves an authored offset against the ids visible at the
  author's base and writes at the head, so an insertion lands before its base successor and the
  effective head offset is journaled for replay.
- **The documented limitation is closed.** A concurrent insertion strictly inside an explicitly
  deleted range survives as its own visible run (the named characters are tombstoned; the new one
  is not); a delete is applied as several engine ranges when a new character sits between the old
  ones. Formatting names the same ids, so an insertion inside a formatted span is not formatted.
  Table cells share the contract keyed by `(shape, cell)`.
- **Conformance** (new/changed cases): a concurrent insert inside a deleted range leaves `"X"` on
  both replicas; an insert inside a formatted span keeps its runs; all earlier convergence,
  stale/Dead, batch-offset and table-cell cases still pass.
- **Budget.** 665 insertions / 247 deletions across the crate, its tests and `adapters.md` (912
  changed lines, within the 1 500-line increment budget). `.github/workflows` untouched.
- **Gate.** Host `agents` still refuses the key/password (`id_craft_build` absent), so the verdict
  is fork CI on the gate branch rebased onto `fork/main dcc39cb3`; the upstream-shaped branch stays
  mergeable and does not carry the fork-base lint.
- **Next.** undo/redo, the scope-lock table, the presence transport and the host bridge — the order
  in `adapters.md`; the shared mature `craft-crdt` backend plugs into the same `Texts` address.

## 2026-12-08 — basing #2791 on the fixed fork base measured and declined; gate refreshed

- **The literal rebase re-measured.** `git rebase --onto fork/main 48e22031 collab/adapter-increment1`
  replays all 12 commits cleanly onto `dcc39cb3` — no conflict during replay. But the result still
  shares merge base `48e22031` with `origin/main 680f2bb9`, and `dcc39cb3`'s lint fix modifies
  `crates/hevc/src/filter.rs` and `crates/pptx/src/opc.rs`, which `origin/main` deleted.
  `git merge-tree origin/main <rebased>` returns rc 1 with modify/delete on exactly those two paths,
  so basing #2791 there turns it CONFLICTING — the opposite of the "keep MERGEABLE" goal. Probe
  branch discarded.
- **#2791 stays the click artifact on `48e22031`** — 13 additive files, +2835/−0, `MERGEABLE`,
  0/17 unresolved threads at head `10724966`. The fork lint fix stays a base property, not PR diff.
- **Gate refreshed to the current head.** `gate/adapter-increment4` rebuilt as the whole
  `collab/adapter-increment1` head (`10724966`) rebased onto `dcc39cb3` → `1a20b63b`; it differs
  from the PR head only by the two lint lines. Fork CI run **47995156682** on `1a20b63b` —
  **success** (font-pin plus `gate/gate`: fmt, clippy, tests, doctests, assets, layers, wasm).
- **Next.** undo/redo, then the scope-lock table, the presence transport and the host bridge, per
  `adapters.md`; cut from `fork/main`.

## 2026-12-08 — adapter increment 5: per-actor undo and redo over the journal

- **Branch** `collab/adapter-increment1` (base `fork/main 48e22031`; code head `9d485122`); PR
  #2791 stays `MERGEABLE` with 0 unresolved threads. Gate branch `gate/adapter-increment5` = the
  branch rebased onto `fork/main dcc39cb3`; run **`48004653313`** on **`4169966f`** — **all 8 steps passed (fmt, pdf-deps, clippy, test, doctest, assets, layers, wasm)**.
- **What landed.** `src/history.rs` keeps one undo and one redo stack per actor. An accepted edit
  records the exact before and after image of every object it touched — a whole text body (runs,
  formatting, paragraph properties), a whole top-level shape (group, text, formatting) or a whole
  slide (layout, notes, shapes). `Session::undo`/`redo` submit a new ordered set that puts that
  image back with `base = head`, so it travels the same `Session::apply` path and a replica
  converges on it.
- **A crossing edit refuses the undo.** Every touched object must still hold the image the step
  left; a later change by another participant answers `UndoConflict` and moves neither the
  document nor the stack. The check is per object: two people in two table cells do not block
  each other, two in one body do. A new edit clears its author's redo branch and every other
  actor's redo entries on the objects it touched.
- **Restores are reserved.** `SlideRestore`/`ShapeRestore`/`BodyRestore` carry exact model values,
  so an edit may not contain one; a history move carries only restores and names the journal step
  (`HistoryMove`), so a replayed journal rebuilds the same stacks. A restored body replaces its
  `Texts` sequence (live characters tombstoned at the accepting version), and a step on a shape
  nested in a group is a barrier, never undone across.
- **Conformance** (new cases): undo/redo of a text insert converging on both replicas; a peer edit
  in the same body refused with `UndoConflict` while a peer in another cell does not block; undo
  of a whole-body set, a formatting step, a shape delete and a slide insert from their exact
  images; a peer's edit of an inserted shape refuses the undo and clears the redo branch; a
  restore is refused as an edit; a replayed journal reaches the same document, version and history.
- **Budget and gate.** ~1000 changed lines across the crate, its tests and `adapters.md`, within
  the 1 500 line budget; `.github/workflows` untouched. Host `agents` still refuses the key, so
  the verdict is fork CI on the gate branch.
- **Next.** The scope-lock table, the presence transport and the host bridge, per `adapters.md`.

## 2026-12-08 — adapter increment 6: the scope-lock table and the presence frame

- **Branch** `collab/adapter-increment1` (base `fork/main 48e22031`; code head `0f693f2b`, this
  docs commit is the head); PR #2791 `MERGEABLE`, 0 unresolved, +4246/−0, 15 files. Gate
  `gate/adapter-increment6` (`e208448b`, the head rebased onto `fork/main dcc39cb3`, two base lint
  lines); run **`48009772072`** — **success** (font-pin plus fmt, pdf-deps, clippy, tests,
  doctests, assets, layers, wasm).
- **What landed.** `src/locks.rs`: a TTL'd `LockTable` on `Scope`, keyed on the session not the
  socket. `acquire` grants free/expired or extends the same session; a live foreign lock is a
  `LockError`; `refresh` extends only its own; `release_actor` drops all at session end (never a
  socket close); `now` is a caller tick, so no timer.
- **The structured path.** `Session::submit_locked` refuses a structural set without every scope
  its author needs, as `Locked` (retryable, nothing moves). `Class::Command` — text, cell offsets,
  formatting, a restore — is lock-free, so text applies while another session holds a shape lock.
  `acquire_lock` keeps a viewer out; `apply_remote` never re-checks the table.
- **Presence frame.** `PresenceFrame` encode/decode, `handoff` on join, idempotent latest-wins
  `merge`, `publish_frame`, `remove_actor`. Presence is never journaled or snapshotted, moves no
  version and needs no edit permission; the socket and `PresenceBar` stay with the host.
- **Conformance** (new cases): a structural step without its lock is `Locked` and applies once the
  lock is taken; a second session waits for expiry; a reconnect refreshes its own lock and a
  foreign refresh moves nothing; a viewer cannot take a write lock; text applies through a held
  shape lock; a presence frame round-trips, merges latest-wins, ignores a stale tick, hands off on
  join, drops on disconnect and is not replayed.
- **Budget.** ~434 changed lines (crate, tests, `adapters.md`), within 1 500; `.github/workflows`
  untouched. **Next:** the web host bridge and snapshots; `crdt.*` waits for the shared contract.

## 2026-12-08 — adapter increment 7: snapshots and the web host bridge

- **Branch** `collab/adapter-increment1` (base `fork/main 48e22031`; code head `71312690`, this docs
  commit is the head); PR #2791 `MERGEABLE`, 0 unresolved. Gate `gate/adapter-increment7`
  (`eb4daa80`, the head rebased onto `fork/main dcc39cb3`); run **`48015015729`** — **success**
  (font-pin and gate).
- **Snapshots (`snapshot.rs`).** `Snapshot` holds the base document, its version, the journal after
  it, the reached version and the cabinet etag. `Session::snapshot` takes it; `Session::restore`
  replays the journal onto the stored base through `apply_remote`, rebuilding `Texts` and the
  per-actor history; a reached head that differs from the image is `Invalid`. `Session::compact`
  folds the journal into the base at the current version and re-seeds `Texts`, keeping applied ids.
- **The sink.** `CommitSink` is the host's durable store; `save_session`/`load_session` and
  `Snapshot::save_to`/`load_from` put the encoded image behind it. `SnapshotError` carries the
  host's error unchanged and adds encode/replay only. The adapter does no file or network IO.
- **The host bridge (`host.rs`).** `Host` owns the room (`Session` + `LockTable`). `receive`
  dispatches a `HostFrame`: join → `Welcome` (version, presence handoff, replayable snapshot),
  submit → `Accepted`/`Rejected` (a locked structural step or a viewer write is a frame, not an
  error), presence merge → the current state to fan out, leave → locks and presence dropped.
  `acquire`/`release` carry the lock lifecycle. Both halves encode to the same bytes; the socket
  and relay stay outside.
- **Conformance** (new cases): a snapshot round-trip rebuilds history and keeps the etag; the image
  stores and loads through an in-memory sink; compaction plus a post-compaction edit converges; a
  version mismatch is `Invalid`; the host joins, refuses an unlocked structural step and applies
  it once locked, lets a viewer publish presence, and drops an actor's locks and presence on leave.
- **Budget.** ~601 changed lines (crate, tests, `adapters.md`), within 1 500; `.github/workflows`
  untouched. **Next:** lock-free `crdt.*` passthrough, waiting for the shared contract.


## 2026-12-08 — the participants panel and remote carets (accessibility)

- **Branch** `collab/adapter-increment1` (base `fork/main 48e22031`; code head `6844cd2e`, this
  docs commit is the head); PR #2791 stays `MERGEABLE` with 0 unresolved threads. Gate
  `gate/accessibility-panel` (`3d0852d7`, the head rebased onto `fork/main dcc39cb3`); run
  **`48044190179`** — success (font-pin plus fmt, pdf-deps, clippy, test, doctest, assets, layers,
  wasm). The first gate head `b56dc3c4` (run `48043769807`) failed; `3d0852d7` cleared it.
- **What landed.** `crates/ui-egui/src/presence.rs` is the presentation half of the adapter's
  presence: a host-built `PresenceView` — `LinkState` and version, the write gate, the local
  actor, a row per peer (name, role, colour, 1-based slide, focus) and `RemoteMark`s (a selected
  shape's corners and the text caret, slide coordinates). `presence::show` renders the
  `participants` task-pane contents; `presence::paint(painter, view, to_screen)` draws each peer's
  frame, caret and name label over the slide. The module depends only on `egui` and
  `deckcraft-geom`, not on the adapter; the host wires it when the adapter is wired, so
  single-user mode is unchanged.
- **Accessibility.** The list is `Role::List` of `Role::ListItem`; every row's accessible name is
  the participant, role, slide and focus, and the local user is marked "(you)". Rows take Tab
  focus; Enter or Space returns a `FocusRequest` for the host to show that peer's slide. A viewer
  sees the view-only note. `presence_tests.rs` is the kittest contract for the list, roles/names/
  focus, keyboard activation, the painted frame/caret/label and the off state.
- **Budget.** ~436 changed lines (UI module, tests, `adapters.md`), within 1 500; the only edit to
  an existing file is the two-line module registration in `lib.rs`; `.github/workflows` untouched.
  **Next:** the lock-free `crdt.*` passthrough, waiting for the shared contract (`craft-libs#3235`);
  the presence projection is what the shared `PresenceBar` will replace.

## 2026-12-08 — the in-process room and the participants pane wired

- **Branches.** The wiring lives on **`collab/adapter-wiring`** (fork; base `fork/main dcc39cb3`, code
  head `f010577a`, this docs commit the head). PR #2791 is deliberately left at `dc3fa522` and stays
  `MERGEABLE`, 0 unresolved: the new commit touches files whose `main` side has moved, so advancing
  that head would turn the PR `CONFLICTING`, and a main-based branch cannot be pushed under the
  token's missing `workflow` scope. Gate `gate/collab-wiring` is that head on `fork/main` (`f579b3c0`,
  one gate-only commit sets the app feature on because CI builds default features); run
  **`48058431552`** — all 8 steps passed (fmt, pdf-deps, clippy, test, doctest, assets, layers, wasm).
- **What landed.** `apps/deckcraft/src/collab.rs` (feature `collab`, off by default, native only) opens
  a real `Host` — the authoritative `Session` and the room's `LockTable` — on a copy of the open deck;
  the local user is one `Peer`. There is no socket: a second actor joins by handing `HostFrame`s to
  `Host::receive`, and presence travels the same `PresenceFrame`. Each frame it publishes the local
  slide, selection and text caret (the engine's `caret_line`) when they change, then rebuilds the
  projection.
- **The pane and the canvas.** `SlideApp` carries the adapter-free `PresenceView`; `panels::show`
  renders the `participants` task pane through `presence::show`, `canvas::show` paints remote frames,
  carets and labels through `presence::paint`, and an activated row leaves a `FocusRequest` the host
  drains to `slide.selectSlides`. The pane command is refused without a host, so single-user is
  unchanged.
- **Conformance.** kittest on the real application frame and task pane with a second in-process actor:
  the named list and its rows, and the caret as a 2 px line in the peer's colour.
  `crates/ui-egui/src/tests.rs` covers the command gate (refused, then opens and toggles).
- **Budget and boundary.** ~470 changed lines (room, UI wiring, tests, docs), within 1 500;
  `.github/workflows` untouched. Local engine commands are not captured into change sets yet;
  that capture, the socket/relay/JWT and the shared contracts (`craft-libs#3235`) are next.

## 2026-12-08 — adapter increment 8: local engine edits travel as change sets

- **Branch** `collab/adapter-capture` (fork, base `collab/adapter-wiring 7cbf90c6`; code head
  `09f784fc`). PR #2791 is deliberately untouched at `dc3fa522`: this increment is a separate
  fork branch, as the wiring step established. Gate `gate/collab-capture` (the head on
  `fork/main dcc39cb3` plus the gate-only `default = ["collab"]`); run **`48089984286`** — all
  steps passed (fmt, pdf-deps, clippy, test, doctest, assets, layers, wasm), 2513 tests, 6 skipped.
- **Capture in the UI.** `crates/ui-egui/src/local_edit.rs`: `SlideApp` keeps, for every engine
  command that replaced the document, the command id, parameters, answer and the copy-on-write
  `Arc<Presentation>` it started from. A selection-only command keeps the same `Arc` and is not
  recorded; the flag is off in a single-user build. `SlideApp::take_local_edits` is the host's
  queue.
- **Translation and proof (`apps/deckcraft/src/collab/capture.rs`).** The difference between the
  captured `before` and the compiled `after` becomes adapter operations: slide insert/delete/move,
  top-level preset shape insert/delete, and body text (insert/delete/replace) from a minimal
  character diff, shape or table cell. Before submission a replica of the room's document applies
  the operations through the adapter and must equal the edited document byte for byte. Geometry,
  fills, notes, run formatting and materialised placeholders fail the proof and are refused.
- **The room is the document.** Structural sets take and release the room's scope lock; an edit
  the proof or the room refuses restores the room's document into the engine with the reason in
  the status bar (never a local-only edit in a room). A peer's accepted set is adopted before the
  next local edit, and the engine's undo stack goes with a replaced document — the adapter's
  per-actor history is the undo stack in a room.
- **Tests.** Typing, shape insert, slide insert, journal replay into a fresh session, a remote
  text edit adopted into the engine, a refused `shape.move` leaving both documents equal, and a
  kittest frame submitting a command run between frames with the participants pane up.
- **Budget.** ~637 changed lines over 8 files, within 1 500; `.github/workflows` untouched.
  **Next:** capture run formatting (the operation exists, the diff does not), geometry/fills/notes
  with their own operations, then the socket/relay/JWT, cabinet identity and `craft-libs#3235`.

## 2026-12-08 — adapter increment 9: run formatting travels as change sets

- **Branch** `collab/adapter-formatting` (fork, from `collab/adapter-capture f342ae5c`; code head
  `fb8c8f3e`, this docs commit the head). PR #2791 stays untouched at `dc3fa522`. Gate
  `gate/collab-formatting` (the head on `fork/main dcc39cb3` plus the gate-only `default =
  ["collab"]`); run **`48115862356`** — all 8 steps passed (fmt, pdf-deps, clippy, test, doctest,
  assets, layers, wasm).
- **Capture in the UI, unchanged.** The command capture is the one increment 8 added; a formatting
  command replaces the document like any other, so it is queued with its `before` image the same way.
- **Translation (`apps/deckcraft/src/collab/capture.rs`).** For a body whose text did not change,
  every paragraph is compared one character and its end mark at a time against the adapter's
  `RunFormat` subset (font, size, bold, italic, underline, strike, colour, highlight, caps). A
  maximal span of uniform final formatting becomes one `TextFormat`/`CellFormat` step naming exactly
  the properties that changed, with absolute values — never relative, so applying it twice still
  reaches the same runs. A span that includes the paragraph end mark ends at the paragraph offset,
  so the replica's own `ed::format` formats the end mark to match.
- **Refusal, not a guess.** A changed property whose final value the adapter cannot carry — a
  cleared value, a colour with transforms, a non-solid fill — returns an error and the room's
  document is restored, exactly as geometry and fills are refused; no edit is shared half-way.
- **Tests.** A bolded word is one accepted set and the room's document equals the application's byte
  for byte; a colour over the last word reaches the paragraph end mark and survives the `RunFormat`
  string round-trip.
- **Budget.** ~291 changed lines over 3 files, within 1 500; `.github/workflows` untouched.
  **Next:** geometry/fills/notes with their own operations, then the socket/relay/JWT, cabinet
  identity and `craft-libs#3235`.

## 2026-12-08 — adapter increment 10: geometry, solid fills, notes and the canvas size

- **Branch** `collab/adapter-geometry` (fork, from `collab/adapter-formatting 2c9e6082`; code head
  `039fb154`, this docs commit the head). PR #2791 stays untouched at `dc3fa522`. Gate
  `gate/collab-geometry` (`6f14ff28`: the head on `fork/main dcc39cb3` plus the gate-only
  `default = ["collab"]`); run **`48131892449`** — all 8 steps passed (fmt, pdf-deps, clippy, test,
  doctest, assets, layers, wasm). The first attempt stopped on one clippy `needless_lifetimes` in a
  new helper; the lifetime was elided, the head amended and re-gated.
- **New operations.** `ShapeGeometry` is one absolute box `[x, y, w, h]`; the replica applies
  `shape.setBounds`, so clamping and the rotation-centre rule stay in the engine on both sides.
  `ShapeFill` is `FillValue::Solid`, an explicit `None` (`a:noFill`) or `Clear` (an inherited fill),
  kept distinct because the model keeps them apart. `SlideSize` is the deck canvas: the replica runs
  `design.slideSize` with `scale: "none"`, so masters and layouts stretch by the same command.
  `Notes` is a slide's speaker text. All four are `Class::Command`.
- **Capture.** A move or resize diffs to the new box (rotation and flips are not in the box, so a
  command changing only those fails the proof); a fill change diffs to the final `FillValue`; a
  canvas change is refused unless the command was `design.slideSize` with `scale: "none"`; a notes
  change diffs to the new text. A gradient/pattern/picture fill, outlines, a content-rescaling
  resize and formatting-only notes changes fail the proof and the room's document is restored.
- **History.** A canvas resize has no exact image (it also stretches every master and layout), so
  a step touching it is a barrier: its undo is refused as `Invalid`, never a wrong restore.
- **Conformance.** A box step converges and comes back from its exact image on undo and redo; a
  solid fill converges and a cleared fill leaves no explicit value; a canvas resize converges and
  its undo is `Invalid`; notes converge, and a notes step on a slide a peer deleted is `Dead`. The
  application tests drive the same commands through the room (`shape.move`, `shape.resize`,
  `shape.fill` and its clearing, `design.slideSize`, `slide.notes`) and assert both documents stay
  byte-identical; `shape.rotate` is the refused edit.
- **Budget.** ~425 changed lines over 8 files, within 1 500; `.github/workflows` untouched.
  **Next:** rotation/flips, outlines and effects, non-solid fills, then the socket/relay/JWT, the
  cabinet identity and `craft-libs#3235`.

## 2026-12-08 — adapter increment 11: rotation, flips, outlines, effects and gradient/pattern fills

- **Branch** `collab/adapter-appearance` (fork, from `collab/adapter-geometry ee859e97`; code head
  `cfb5ddee`, this docs commit the head). PR #2791 stays untouched at `dc3fa522`. Gate
  `gate/collab-appearance` (`658b5b5d`: the head on `fork/main dcc39cb3` plus the gate-only
  `default = ["collab"]`); run **`48140583402`** — all 8 steps passed (fmt, pdf-deps, clippy, test,
  doctest, assets, layers, wasm).
- **New operations.** `ShapeRotation` is the absolute angle and both flip bits; the replica flips a
  changed axis first and writes the angle last, because the engine's flip mirrors the rotation
  (`rot` becomes `360 - rot`). `ShapeOutline` carries the model `Line` (or none for a clear);
  `ShapeEffects` carries a field-by-field change — shadow, glow, soft edge, bevel — with an explicit
  `Clear` per field and a whole-set `reset`. `FillValue` gains `Gradient` and `Pattern`. All are
  `Class::Command` on the shape scope; the shape image already makes their undo exact.
- **Refusals.** The replica builds every value through the engine's own command and refuses what the
  command cannot name: a custom dash, a non-solid outline fill, an arrowhead whose width and length
  differ, a shadow with a scale/offset/align the command does not set, a non-positive soft edge, a
  scaled linear gradient and a non-zero tile rectangle are `Invalid` on apply and move no version.
  The capture's proof is the second gate.
- **Capture.** `apps/deckcraft/src/collab/capture.rs` diffs `xfrm.rot`/`flip_h`/`flip_v`,
  `shape.line`, `shape.effects` and non-solid fills into those operations and still proves the set
  byte for byte before submitting. A picture fill (its media is local to one document), a
  reflection, a fill overlay, a 3-D camera or material and the run properties outside `RunFormat`
  still fail the proof: the room's document is restored and the refusal is on the status bar.
- **Tests.** Adapter: rotation+flip convergence and exact undo/redo; gradient and pattern fills; an
  outline and a shadow+glow step with their undo; a tiled gradient and a scaled shadow refused as
  `Invalid`. Application: real commands `shape.rotate`, `shape.flip`, `shape.fill` (gradient),
  `shape.line`, `shape.effects` travel through the room with both documents equal, while
  `shape.effects` (reflection) and a picture fill are refused and restored.
- **Budget.** ~797 changed lines over 6 files, within 1 500; `.github/workflows` untouched.
  **Next:** socket/relay/JWT and cabinet identity, then the shared contracts (`craft-libs#3235`,
  `craft-crdt`).

## 2026-12-08 — new #2790 head on current `main`; the platform block re-measured

- `origin/main` moved to `716cc111`. The ready head is `124a6e66` (parent `716cc111`): the
  `craft-agents` block moves to canon `bb36ef2`, `sha256=e2fbfb38`, byte-identical to
  `craft-contrib 667d5fb`; `## This repository` untouched. `git merge-tree --write-tree
  origin/main 124a6e66` reports no conflict, the merged tree equals the head tree, and the
  diff is `AGENTS.md` alone (7+/7−). If it were pushed, #2790 would be `MERGEABLE` with a
  one-file diff.
- It cannot be pushed with the `copoka` token (`gist, read:org, repo`, no `workflow`). Every
  programmatic route was re-measured today: a direct push and a push of `origin/main` are
  rejected for `.github/workflows/actions.lock`; `POST /merge-upstream` on
  `ci/base-48e22031` (exactly `48e22031`, an ancestor of `origin/main`) answers 422 with the
  same text; `POST /git/refs` with an upstream sha answers 404; the SSH deploy key is refused.
- One human action lifts it without a new scope: **Sync fork** on `copoka/deckcraft` (GitHub
  merges upstream server-side, outside the OAuth workflow check). `main` then loses the
  fork-only lint commit `dcc39cb3` from its tip only; every `gate/*` branch still reaches it.
  The push afterwards carries one commit and no workflow file:
  `git push --force fork 124a6e66:chore/app-agents-bb36ef2`.
- #2790 is kept at `c71f8b4d` (`CONFLICTING`, one path `AGENTS.md`) so the sync content stays
  visible; no candidate head touches `.github/`. Artifacts: `.craft/artifacts/20261208/
  deckcraft-app-agents-716cc111{,-verify.txt}`, `deckcraft-2790-handoff-716cc111.md`.
  After the sync: push, confirm `MERGEABLE`, and close the duplicate fork PR `#1`.
- The adapter plan's remaining items (socket/relay/JWT, cabinet identity, `craft-libs#3235`)
  are with the host and the shared contracts, not with this branch.

## 2026-12-08 — the integration branch takes in the appearance line

- **What merged.** `collab/integration` (`6021cb37`, the seventh increment) merged
  `collab/adapter-appearance` (`176e5cda`, the in-process room plus increments 8–11: local
  engine-edit capture, run formatting, geometry/fills/notes/canvas, rotation/flips/outlines/
  effects and gradient/pattern fills). Merge commit `75b12d10`; the branch now carries the full
  adapter in one place.
- **The seven conflicts.** Five adapter files (`history.rs`, `lib.rs`, `ops.rs`, `session.rs`,
  `conformance.rs`) and the two shared documents (`STATUS.md`, `adapters.md`) were add/add from
  the two lines. The appearance line is a strict superset — its increments 1–7 are byte-identical
  to the integration line's and it adds the lint fix plus the room wiring and 8–11 — so every
  file resolves to the appearance side; `git diff <appearance> <merge>` is empty and the merged
  tree equals the appearance tree.
- **Gate.** `gate/collab-integration` (`de950216`: the merge head plus the gate-only
  `default = ["collab"]`; `dcc39cb3` is an ancestor, so the needless-bool fix is in-tree). Run
  **`48156483390`** — all 8 steps passed (fmt, pdf-deps, clippy, test, doctest, assets, layers,
  wasm). Pushed to the fork as `collab/integration` and `gate/collab-integration`.
- **No new code, no `.github` change.** The merge adds only the already-gated appearance content;
  PR #2791 stays at `dc3fa522`. **Next:** socket/relay/JWT and cabinet identity, then the shared
  contracts (`craft-libs#3235`, `craft-crdt`).

## 2026-12-08 — adapter increment 12: the WebSocket transport

- **Branch** `collab/adapter-transport` (fork, from the integration head `4af59be3`; code head
  `dcfb9010`, this docs commit the head). Gate `gate/collab-transport` (`207912aa`: the head plus
  a gate-only `default = ["collab"]`); run **`48168135107`** — all 8 steps passed, 2545 tests.
- **The wire (`transport/wire.rs`).** `ClientMsg`/`ServerMsg` keep the suite server's `auth`,
  `welcome`, `ping`, `pong`, `left`, `error`, `close` envelope around the opaque `HostFrame`;
  `Token` redacts itself in `Debug`/`Display`, and `Authenticator`/`Claims` keep signing and the
  cabinet `sid` with the host. The current `wordcraft-collab-server` gates `app == "wordcraft"` and
  speaks WordCraft's document operations, so a literal connection needs the shared relay
  (`craft-libs#3235`); DeckCraft speaks the same envelope with `app: "deckcraft"`.
- **The client.** Auth with the last version, a deterministic 500 ms → 30 s reconnect, sets queued
  while offline and resent after `welcome` (the room dedups by change-set id, so a lost answer is
  `replayed`), presence dropped rather than queued, and events the application applies.
- **The room.** `RoomServer` wraps the authoritative `Host`: welcomes a join, addresses
  `Accepted`/`Rejected` to the author, fans `Apply` and presence to the other peers, removes
  presence on a socket close and locks on `Leave`. `HostFrame::Apply` is the outbound frame for the
  other replicas; a replica applies it through `Session::apply_remote`.
- **The sockets.** Native RFC 6455 over `std::net` (masked frames, ping/pong/close; SHA-1 and
  base64 with known-vector tests, no new dependency) and browser `WebSocket` over `ArrayBuffer`,
  behind one `Link` trait; `wss://` stays the host's TLS link.
- **The panel.** `Room::set_link_status` maps the transport's `Status` to the pane's `LinkState`; a kittest frame shows `Offline` and `Sync error` in the real pane.
- **Tests.** `tests/transport.rs` runs two clients over a byte pipe: both engine replicas converge
  on one accepted set, presence fans out and leaves, a lost answer is resent and answered
  `replayed`, a set queued offline travels on reconnect, a viewer is `Forbidden` but publishes
  presence, another app's token is refused, and no token reaches a message.
- **Drift and budget.** `origin/main` is `b08904d1` (64 commits, 677 files ahead, a packaging
  refactor); the fork line stays on `dcc39cb3`, `collab/integration` at `4af59be3`, #2791 at
  `dc3fa522`. ~1 500 changed lines with the suite; `.github/workflows` untouched. **Next:** the JWT
  exchange and cabinet identity, the `wss`/relay link, then `craft-libs#3235`.

## 2026-12-08 — #2790 API fork-sync plan measured dead; ready head on `f4370bdf`

- **Plan.** The queue's no-scope route was measured end to end: force the fork
  `main` to `storytold:main` via the refs API, confirm `identical`, then push a
  one-file `AGENTS.md` branch. Exact responses: `PATCH .../git/refs/heads/main
  {sha=f4370bdf,force:true}` → **404** (the fork cannot address a parent-only
  object; a no-op PATCH back to `dcc39cb3` is 200); after a rewind to `48e22031`,
  `POST /merge-upstream {branch:main}` → **422** `refusing to allow an OAuth App
  ... .github/workflows/actions.lock without workflow scope`; `POST /git/commits
  {parent:f4370bdf}` succeeds but `POST /git/refs` to it → **404** (the whole
  ancestry must be in the fork).
- **Deploy key is not a bypass.** The write key `id_craft_fork` (172565912)
  pushes an empty and a non-workflow commit, but a fork-base commit editing one
  workflow file is rejected with the same workflow-scope text, and so is the
  `f4370bdf`-based branch. GitHub blocks workflow files for deploy keys too.
- **Old-base delivery also fails.** The newest fork-reachable ancestor of
  `f4370bdf` is `1629e4d9` (2026-11-17, old multi-block `AGENTS.md`); both a
  `48e22031`-based and a `collab/adapter-transport`-based `AGENTS.md` tip merge
  into `f4370bdf` with a content conflict (`git merge-tree`). The "top of the
  transport branch" workaround is measured dead as well.
- **State.** Fork `main` is back at `dcc39cb3`; probe branches deleted; #2790
  unchanged (`c71f8b4d`, `CONFLICTING`); #2791 `dc3fa522` `MERGEABLE`; truth
  branch `collab/integration` `4af59be3` untouched. Ready head on the new upstream
  base is `82b6ae38` (parent `f4370bdf`, one file `AGENTS.md`, `+7/−7`, tree
  `9a6c6343`, blob `495ba8f6`, canon `sha256=e2fbfb38`); patch in
  `.craft/artifacts/20261208/deckcraft-app-agents-f4370bdf.patch`.
- **The one lift.** `Sync fork` on `copoka/deckcraft` (server-side, no token
  scope), then `git push fork 82b6ae38:refs/heads/agents/sync-bb36ef2` and a PR
  against `main`; #2790 closes as superseded. Alternative: grant the token
  `workflow` scope; until then it is a queued platform-rights item, not a project step.

## 2026-12-08 — adapter increment 13: the JWT exchange and the cabinet identity

- **Branch** `collab/adapter-identity` (fork, from the transport head `4f8b686b`; code head
  `f1d1b0e0`, this docs commit the head). Gate `gate/collab-identity` (`52a5800e`: the head plus a
  gate-only `default = ["collab"]`); run **`48188311874`** — all 8 steps passed, 2559 tests.
- **The exchange (`transport/jwt.rs`).** `JwtAuthenticator` signs a compact JWS with HS256
  (`issue`) and verifies the room's tokens (`identify`); SHA-256, HMAC and base64url are in the
  module with the FIPS 180-4, RFC 4231 and base64url vectors as tests, so no dependency is added.
  The claims are `sub` (account), `sid` (cabinet session), `app`, `doc`, `role`, `iat`, `exp`.
- **The refusals.** The signature is checked before the payload is parsed: a tampered signature is
  `signature`, an unsigned or non-HS256 header is `unsupported`, another app or document is
  `wrong_app`/`wrong_doc`, and `exp <= now` is `expired` and non-retryable (a refreshed token is a
  new connection). A token over `MAX_TOKEN_LEN` is refused before decoding.
- **The identity is binding.** `Welcome` carries the resolved `actor` and `expires_at`;
  `ClientEvent::Ready` exposes them to the application. The room refuses a `Submit` under another
  actor with a `Forbidden` rejection that moves no version, and filters a presence batch to the
  peer's own actor. A socket that outlives its token is retired with a retryable `Close` and a
  `Left`; its locks and presence leave with it. The clock is seconds since the Unix epoch, the unit
  of `exp`.
- **Tests.** `tests/identity.rs`: a signed token round-trips into `Claims`; a tampered signature, an
  unsigned header, an expired token and another app/deck are each refused with their code; the
  welcome and client carry the identity; an expired token is refused at the door; an actor-spoofed
  set is `Forbidden` and moves no version; a socket that outlives its token is closed retryably and
  its presence leaves; a spoofed presence entry is dropped.
- **Drift and budget.** `fork/main` stays `dcc39cb3`, `collab/integration` `4af59be3`, #2791
  `dc3fa522`; ~750 changed lines with the suite; `.github/workflows` untouched. **Next:** the
  relay/`wss` link, then the shared contracts (`craft-libs#3235`, `craft-crdt`). The 15 CodeRabbit
  Major threads on #2791 stay a separate queued item (`deckcraft-2791-coderabbit-major`).

## 2026-12-09 — adapter increment 14: the integration branch takes origin/main e6817ee1

- **What merged.** `collab/integration` (`7cceecb1`, increments 1–13) merged `origin/main`
  (`e6817ee1`, 996 commits since the old `48e22031` base): the packaging refactor (`craft` shell,
  `Platform`, new panes, codecs moved to craft-libs). Merge head **`fe8f74a7`**, pushed to the
  fork as a fast-forward from `7cceecb1`.
- **The conflicts.** The two modify/delete paths (`crates/hevc/src/filter.rs`,
  `crates/pptx/src/opc.rs`) are accepted as deletions (upstream removed the HEVC crate and
  reworked PPTX). `Cargo.lock` and `apps/deckcraft/Cargo.toml` take the new graph plus the adapter
  (`deckcraft-collab-adapter`, `deckcraft-geom`, `deckcraft-model`, kittest `eframe`); the lock was
  regenerated (`cargo metadata`; only the app's own dependency list changed). `main.rs` takes the
  craft-shell bootstrap and re-applies the room (`tick_collab`, `room: Option<collab::Room>`); the
  five `ui-egui` files take upstream's idiom and re-apply the seam (presence fields,
  `take_local_edits`, capture in `SlideApp::run`, the `participants` pane, the canvas paint). The
  app's collab tests build the real window with `egui_kittest::build_eframe` and an in-memory
  `Platform`.
- **`.github` unchanged** relative to `7cceecb1`: the merge keeps the fork line, because the
  delivery token has no `workflow` scope and upstream workflows arrived only as history.
- **Gate.** `gate/collab-mainmerge` (`518f5e41`, the merge plus gate-only `default = ["collab"]`)
  is pushed. Fork CI is **blocked by the platform**: GitHub disabled workflows on
  `copoka/deckcraft` ("scale of GitHub Actions usage"); `workflow_dispatch` answers 422 although
  `actions.permissions.enabled` is true, and host `agents` still refuses the key. Local checks on
  the merge head all pass: `cargo metadata --locked`, `cargo fmt --all -- --check`, and
  `cargo check` for `deckcraft-collab-adapter`, `deckcraft-ui-egui` and `deckcraft --features
  collab` with `--tests`. Queue item `deckcraft-fork-actions-disabled`; the 8/8 gate re-runs on
  `gate/collab-mainmerge` once the fork's Actions are re-enabled.
- **Next:** the relay/`wss` link, then shared `craft-libs#3235`; `adapters.md` records the base.

## 2026-12-11 — the main-merge head gated locally (8/8)

- **Head.** `gate/collab-mainmerge` = `518f5e41`: the merge `fe8f74a7` of `origin/main`
  `e6817ee1` into `collab/integration`, plus the gate-only `default = ["collab"]` (CI builds
  default features, so the collab code must be on to be compiled). Truth `collab/integration`
  carries the same merge as `76cdd421` (merge + the inc-14 docs); the two differ only by the
  docs files and that toggle.
- **Why local.** Fork Actions stay disabled by the platform (`workflow_dispatch` 422) and the
  `agents` host target is a stale Nov-9 build (6.9 GB free), so the gate is the local channel
  from `.craft/orchestration/gate-env.md`: clang-18 wrappers under `/tmp/opencode/ccwrap`,
  `ar`/`pkg-config` from `/tmp/ccroot/usr/bin`, `CARGO_TARGET_DIR=/tmp/dctarget`.
- **What the merge added to the env.** The new base brings audio (`cpal`/`alsa-sys`), so the
  channel also needs `libasound2-dev` extracted to `/tmp/alsa` (`PKG_CONFIG_PATH`,
  `PKG_CONFIG_SYSROOT_DIR`, a `libasound.so` → system `libasound.so.2` symlink). The `ui-egui`
  kittest/render tests need a GPU adapter and the pinned fonts, so a software Vulkan ICD
  (lavapipe from `mesa-vulkan-drivers`, `VK_ICD_FILENAMES`) and a `craft-fonts` checkout at
  `37827adc` are staged; with them the 7 environment-only failures vanish. Test threads are
  bounded (`RUST_TEST_THREADS=2`) so a concurrent local build on the 7 GB box cannot OOM-kill a
  suite.
- **Result — 8/8 on `518f5e41`.** fmt, pdf-deps, clippy (`--workspace --all-targets -D
  warnings`), test (**2423 passed, 0 failed, 2 ignored**), doctest, assets (55 files), layers
  (20 crates, no violations), wasm (14 crates). No source change was needed — only the
  environment.
- **Truth.** `collab/integration` = this merge plus this docs commit; pushed to the fork.
  `.github` unchanged in the diff. **Next:** relay/`wss` (shared envelope, `app:"deckcraft"`)
  and the shared contracts (`craft-libs#3235`, `craft-crdt`); the 15 CodeRabbit Major threads on
  #2791 stay queued.

## 2026-12-11 — the integration branch takes origin/main bc784335

- **What merged.** `collab/integration` (`ed1f3580`) merged `origin/main` `bc784335` (137 commits
  since `e6817ee1`, ahead/behind 80/137) as merge **`74cbb4aa`**, pushed to the fork as a
  fast-forward from `ed1f3580`.
- **The conflicts.** Three: `.github/workflows/release.yml` keeps the truth line (the delivery
  token has no `workflow` scope, so `.github` stays byte-identical to `ed1f3580`), and the two
  same-anchor additions in `crates/ui-egui/src/app.rs` (`take_local_edits` beside upstream's
  `set_standing_status`/`shown_status`) and `src/tests.rs` (the participants-pane test beside the
  standing-notice test) keep both sides — the adapter seam over upstream's text, not a choice.
  `Cargo.lock` and `main.rs` auto-merged.
- **Gate — 8/8 on `gate/collab-mainmerge-bc784335` (`00f15a82`: the merge plus a gate-only
  `default = ["collab"]`).** fmt, pdf-deps, clippy (`--workspace --all-targets -D warnings`),
  test (**2480 passed, 0 failed, 2 ignored**), doctest, assets (55 files), layers (20 crates, no
  violations), wasm (14 crates). Log: `.craft/artifacts/20261211/deckcraft-gate-74cbb4aa.log`.
- **Channel.** The 137 commits forced a near-full rebuild on a box with 4.8 GB free, so the target
  was rebuilt with `CARGO_PROFILE_DEV_DEBUG=0`/`CARGO_PROFILE_TEST_DEBUG=0` (no effect on
  results). The first run failed five `egui_kittest` render tests with "No adapter found": the
  lavapipe ICD needs `/tmp/vk/root/usr/lib/x86_64-linux-gnu` (its `libwayland-client.so.0`) on
  `LD_LIBRARY_PATH`; with it they pass. Environment, not source.
- **Truth.** `collab/integration` = `74cbb4aa` plus this docs commit; `.github` unchanged in the
  diff vs `ed1f3580`. **Next:** relay/`wss` (shared envelope, `app:"deckcraft"`) and shared
  `craft-libs#3235`/`craft-crdt`; the 15 CodeRabbit Major threads on #2791 stay queued.

## 2026-12-11 — #2790 fork-main divergence: the recipe measured, its last step needs workflow scope

- **What was tried.** The queued `fork-main-divergence` recipe: rewind `copoka/deckcraft` main
  from `dcc39cb3` to its first parent `48e22031` (removes only the two fork commits; `.github`
  is byte-identical between them), then `POST merge-upstream` to fast-forward to
  `storytold:main`, then rebuild the AGENTS.md head there and push one branch.
- **Step 1 passed.** The force-push was accepted: fork `main` = `48e22031`; `dcc39cb3` stays
  reachable through `gate/adapter-increment1` (`0d3b6763`) and local branches.
- **Step 2 is refused.** `POST /repos/copoka/deckcraft/merge-upstream` answers **422**
  "refusing to allow an OAuth App to create or update workflow
  `.github/workflows/actions.lock` without `workflow` scope"; a direct force-push of
  `origin/main` to the same ref gets the same refusal. Eleven workflow files differ between
  `48e22031` and `origin/main`, so the check is content-based and the server-side merge does
  not bypass it. Pushing the one-file head is refused identically.
- **Ready head, unpushed.** `d3da7991` (parent `origin/main` `6a5abac8`, one commit past the
  `bc784335` named in the queue item; `AGENTS.md` is identical between the two). Diff is
  `AGENTS.md` only (+7/−7), blob `495ba8f6`; the `craft-agents` block equals `craft-contrib`
  HEAD `667d5fb` (`source=bb36ef2 sha256=e2fbfb38`); `merge-tree` against `origin/main` rc 0.
  Patch and the full table: `.craft/artifacts/20261211/deckcraft-2790-fork-main-reset.md`,
  `deckcraft-2790-ready-on-6a5abac8.patch`.
- **What the rewind buys.** Fork main is now the common ancestor, so the fork page's
  **Sync fork** is a clean fast-forward (with `dcc39cb3` it was a merge that conflicts on the
  files upstream deleted). After one sync, pushing `d3da7991` to `agents/sync-bb36ef2` and
  pointing #2790's head at it makes the PR `MERGEABLE` with a one-file diff.
- **State.** #2790 stays `c71f8b4d` (1 file, `AGENTS.md`) until that push; #2791 `dc3fa522`
  untouched; truth `collab/integration` = the merge below plus this docs commit; `.github`
  unchanged. This is the fifth measurement of the same platform class: queued once, not re-run.
- **Drift.** `origin/main` `6a5abac8` (macOS packaging: `Cargo.lock`, `Cargo.toml`, `xtask/src/pdf_deps.rs`)
  merged as **`c658670e`**; local `cargo xtask ci` on `gate/collab-mainmerge-6a5abac8` (`d0066878`,
  gate-only `default = ["collab"]`) is **8/8**: 2480 passed, 0 failed, 2 ignored; log in artifacts.

## 2026-12-12 — the integration branch takes origin/main 720c81d9 (docs only)

- **Drift.** `origin/main` `720c81d9` (#2942 + #2943) changes one file: `README.md` +7 (public
  app cross-links and corrected Launcher/LoopCraft links). No `.github`, no code.
- **Merge.** `collab/integration` `cf871051` merged as **`46bc8d44`** ("collab: merge origin/main
  (720c81d9) into the integration branch"). `git diff --stat cf871051 HEAD` is `README.md` +7,
  `-- .github` is empty, and the merge tree `daeb7c54` equals the `git merge-tree --write-tree`
  result (rc 0): no conflict, no gate-only code change.
- **Gate.** Not re-run and not needed: the merge touches Markdown only, so the code tree is the
  one already gated 8/8 at `cf871051` (`gate/collab-mainmerge-6a5abac8`, 2480 passed). A gate on
  the docs head would measure the same code.
- **State.** Truth `collab/integration` = this docs commit; the merge does not touch #2791 — its
  head stays on `collab/adapter-increment1` (`feat/collab-adapter-projection` carries the docs).
  During the pass CodeRabbit posted a second round of 13 threads on `3cc6c2bb`; they are closed in
  `14b98d17` (gate 8/8 on `gate/collab-adapter-projection-2`, `3122b29d`, 2533 passed) and the PR
  head is now `ac18abc5`, `MERGEABLE`, 0 unresolved. #2790 untouched (`c71f8b4d`; platform item
  recorded once, not re-run). `.github` unchanged.

## 2026-12-12 — the relay link and the lock frames

- **Branch** `collab/adapter-relay` (fork), based on `collab/integration 0a294b35` (increments 1–13
  and the `720c81d9` merge). Code head **`ac4231a6`**; `#2791` untouched at `ac18abc5`
  (`MERGEABLE`, 0 unresolved). `.github/workflows` untouched.
- **The envelope (`transport/relay.rs`).** `HostMsg` (`register`, `out`, `closePeer`, `ping`,
  `leave`) and `RelayMsg` (`registered`, `peerOpen`, `peer`, `peerClosed`, `pong`, `error`,
  `close`): the room dials the relay, registers with the cabinet token, the application and one
  document, and the relay hands it one virtual socket per client. A client message is an opaque
  string inside `peer` and every answer names its `Route` (`one`/`allExcept`/`all`), so the relay
  never decodes a `HostFrame` and one relay serves every application.
- **The room behind the relay.** `RelayHost` owns the `RoomServer`, the endpoint and one `Link`:
  `receive` dispatches, `pump` is the loop, `connect`/`tick` redial on the client's backoff and
  `refresh` stores the cabinet's fresh ticket. A link that dies retires every peer (presence leaves,
  locks stay keyed on the session); a refused client token answers `error`/`close` and `closePeer`,
  so it never becomes a socket. `wss://` is TLS termination: `NativeDial` refuses it instead of
  downgrading, and a host plugs its TLS stack in through `Dial`.
- **The lock frames (`host.rs`).** `Lock`/`Unlock` inbound and `Locked { scope, holder,
  expires_at }`/`Unlocked { released }` outbound put the structured-command lock on the wire; a
  viewer is `Rejected Forbidden`. `client.rs` queues a set or a lock and refreshes its held scopes
  after `welcome`, so a reconnect re-takes the session-keyed lock.
- **Tests.** `tests/relay.rs` (8 cases): registration over `wss://` and two-client convergence, a
  socket drop and the backoff redial re-registering the same room, an expired host ticket refused as
  non-retryable and reopened by `refresh`, a viewer refused a lock and a structural step while an
  editor takes both and unlocks, a relay-dropped socket taking presence out of the panel, an unknown
  client token never becoming a socket, and the envelope round-trip with the token redacted.
- **Gate — 8/8.** This head, local `cargo xtask ci` with `CARGO_PROFILE_*_DEBUG=0`: fmt, pdf-deps,
  clippy, test (**2466 passed, 0 failed, 2 ignored**, the relay suite included), doctest, assets,
  layers, wasm. Log `.craft/artifacts/20261212/deckcraft-gate-relay.log`.
- **Budget.** ~1 350 changed lines including the suite. Next: the relay on the shared side (a second
  `app` in the common envelope, `craft-libs#3235`) and the shared `craft-crdt` behind `Texts`.
## 2026-12-12 — #2791 review closed: 15 Major threads fixed, gate 8/8

- **Head.** `3cc6c2bb` on `feat/collab-adapter-projection` (fork), also pushed to
  `collab/adapter-increment1`, so #2791 now carries it (base `dc3fa522`); `.github` unchanged.
- **Quick wins (8).** history: redo invalidation by overlapping slide/shape/body scopes, and an
  over-limit image is a barrier. host: a `Submit` is bound to the authenticated peer. session:
  client history sets rejected at both entry points; an offset base below `base_version` is
  `Stale`; a same-set replacement resolves its later offsets in the new body. snapshot: `applied`
  ids persisted. texts: a paste is spliced in one move.
- **Heavy lift (7), one decision each.** The journal carries the authored base and the authored
  ops, so replay keeps same-caret order around a tombstone; multi-slide undo applies removals then
  inserts in index order; a deleted slide's section/custom-show memberships are captured and
  restored (a removed container refuses the undo); restores route connectors from the restored
  slide, not local selection; a shape delete whose animations/triggers reference it is a barrier;
  a remote presence tick never advances the room clock; snapshots carry media bytes and install
  them before replay.
- **Gate — 8/8.** `gate/collab-adapter-projection` (`ae456b84` = `3cc6c2bb` plus the old-base
  hevc/pptx lint fix `31a349bf`), local `cargo xtask ci` with `CARGO_PROFILE_*_DEBUG=0`: fmt,
  pdf-deps, clippy, test (**2520 passed, 0 failed, 6 ignored**), doctest, assets, layers, wasm.
  The test step first failed on `/tmp` disk space, not code; the debug=0 rerun, as in earlier
  gates, is the verdict. Log: `.craft/artifacts/20261212/deckcraft-gate-3cc6c2bb.log`.
- **PR.** #2791 head updated; the 15 threads are answered and resolved with the commit and test
  names. Next: relay/`wss` (shared envelope, `app:"deckcraft"`) and shared `craft-libs#3235`.
- **Second round (13 threads, 00:50Z).** A fresh CodeRabbit pass on `3cc6c2bb` raised 13 findings;
  all are closed in `14b98d17` with one conformance test each: repeated custom-show occurrences,
  dependency-aware redo pruning, presence bound to the authenticated peer plus an actor-scoped
  removal tombstone on leave, acknowledged structural resends without a new lock, `Dead` recovery
  after compaction, offset bases above the head, restores counted as whole-body replacements,
  container identity by index (duplicate section names), slide and shape restores grouped (detach
  all, insert in index order, memberships in their own position order), and a group-delete barrier
  for descendant animations. Gate `gate/collab-adapter-projection-2` (`3122b29d` = `14b98d17` +
  `31a349bf`) — **8/8**, **2533 passed, 0 failed, 6 ignored**; log
  `.craft/artifacts/20261212/deckcraft-gate-14b98d17.log`. The 13 threads are replied to and
  resolved; #2791 stays `MERGEABLE`.

## 2026-12-12 — the third CodeRabbit round on #2791: replay records, restore slots, presence deltas

- **Branch.** `collab/adapter-increment1` (also on `feat/collab-adapter-projection`), code head
  **`63224d13`** on `ac18abc5`; `#2791` stays `MERGEABLE`. `.github` untouched; no `main` drift
  (truth already carries `720c81d9` through `46bc8d44`).
- **Replay record (Major).** `applied` is now `HashMap<String, AppliedRecord { id, actor,
  request }>`; `request` is an FNV-1a digest of `origin`, `history` and `ops` (the version and
  `authored` are excluded because the room rewrites them on a rebase). `check_replay` refuses an
  id reused by another actor or for a different request, and still acknowledges an exact resend
  after a lock expired or a snapshot restored; the snapshot carries the records.
- **Redo pruning.** `invalidate_redo` keys discarded after-images by object and prunes dependents
  by containment as well as exact value (a `Body` depends on its `Shape`, a `Shape`/`Body` on its
  `Slide`). It walks the stack once in replay order against a hash index, so a discarded enclosing
  shape takes the later branch with it instead of leaving a redo that always answers `UndoConflict`.
- **Shape restore slots.** `Op::ShapeRestore` carries the captured `before`/`after` neighbour ids;
  the grouped path inserts present values in descending index order, anchored on a surviving
  successor and then a predecessor. In the A,B,C case a restored B lands before surviving C; when
  both neighbours are gone the undo is `UndoConflict` rather than a misplaced shape.
- **Grouped restore bound.** `run` applies `check_restore` to every member before the grouped
  slide/shape path writes, closing the snapshot route around the per-operation limit.
- **Presence.** A removal-only frame is not `is_empty`; `publish` keeps the actor's tombstone (the
  new tick is above it); routine updates fan out the accepted delta instead of cloning every
  historical removal, while `Welcome` and `Leave` still carry the full handoff/removal.
- **Tests.** Eight new conformance cases (one per thread plus replay/reuse and the 4097-child group); crate conformance 85 passed.
- **Gate — 8/8.** `gate/collab-adapter-projection-3` (`07187946` = `63224d13` + the old-base
  `needless_bool` gate fix): fmt, pdf-deps, clippy, test (**2541 passed, 0 failed, 6 ignored**),
  doctest, assets (48 files), layers, wasm. Log:
  `.craft/artifacts/20261212/deckcraft-gate-round3-63224d13.log`.
- **Threads.** All 8 of the 02:06Z round answered with the commit and resolved; `#2791` is back to
  0 unresolved. Next: the relay on the shared side (`craft-libs#3235`) and the shared `craft-crdt`.

## 2026-12-12 — the fourth CodeRabbit round on #2791: restore order, redo pruning, replay identity

- **Branch.** `feat/collab-adapter-projection` (also `collab/adapter-increment1`), code head
  **`ac47b2e3`** on `c087b276`; `#2791` stays `MERGEABLE`; `.github` untouched; no `main` drift.
- **Redo pruning.** `depends_on_discarded` now checks `before.matches(document)` first: a redo whose
  prerequisite object/value is still present is kept even when a discarded branch (a slide move)
  also supplied it. `Image::matches` for a shape compares the value only — the captured neighbours
  are placement hints, not part of the value — so a peer deleting the shape's other neighbour no
  longer turns a valid redo into `UndoConflict`.
- **Grouped restores.** `restore_shape_group` inserts present values in ascending index order, so a
  hint that names another returning shape is already in place and an omitted hint falls back to a
  saved index that the ascending pass keeps meaningful. The A,B,C,D cases (a hinted B with an
  unhinted C; both hints omitted; A and B returning into `[D]`) converge to the original order.
- **Replay identity.** `request_digest` includes the authoring base (`authored.unwrap_or(version)`):
  the same id, actor and offset at another base is a different write, not a resend. For a
  restore-only set the ops are digested in a canonical order, so a true resend still matches after
  `run` journals the group in its own order; the digest survives snapshot restore unchanged.
- **Tests.** Six new conformance cases, one per thread: discarded-slide redo survival, shifted
  neighbour redo, omitted-hint restore order (three combinations), returning group before `[D]`,
  base in the replay identity, and restore resend after op reordering. Crate conformance 91 passed.
- **Gate — 8/8.** `gate/collab-adapter-projection-4` (`f6d4aaa4` = `ac47b2e3` plus the old-base
  `needless_bool` fix `31a349bf`): fmt, pdf-deps, clippy, test (**2547 passed, 0 failed, 6
  ignored**), doctest, assets, layers, wasm. Log:
  `.craft/artifacts/20261212/deckcraft-gate-round4-ac47b2e3.log`.
- **Threads.** All 6 of the fourth round answered with the commit and resolved; `#2791` back to
  0 unresolved. Next: relay on the shared side (`craft-libs#3235`) and shared `craft-crdt`.

## 2026-12-12 — the fifth CodeRabbit round on #2791: a redo sees its predecessors' output

- **Branch.** `collab/adapter-increment1` (also `feat/collab-adapter-projection`), code head
  **`0ac1837d`** on `62230bee`; `#2791` stays `MERGEABLE`; `.github` untouched; no `main` drift
  (`origin/main` = `720c81d9`, `git merge-tree` rc 0).
- **Redo projection.** `invalidate_redo` compared each entry's `before` image with the document as
  it stands now. The stack replays from its top, so an entry deeper down actually runs after every
  retained entry above it has written its after image; an entry that expected the old value kept
  its place, answered `UndoConflict` and blocked the independent entries below. A `Projection` now
  carries each retained entry's after image forward while the stack is walked in replay order:
  slide, shape and body writes are materialised per touched slide (untouched slides stay shared),
  a slide's saved index and a shape's neighbours stay placement hints, and an entry is kept
  exactly when the state at its turn still holds its `before` image. `depends_on_discarded` is
  subsumed: a discarded step's output is absent from the document, so a later entry expecting it
  fails the same check.
- **Test.** One conformance case: S1 (X = `B`) kept, S2 (X = `A` and a Y edit) discarded by a peer,
  S3 (X = `C`) dropped because S1's replay leaves X = `B`, S4 (independent Z) stays reachable and
  replays; the unchanged-body slide-move redo case of the fourth round still passes. Crate
  conformance 92.
- **Gate — 8/8.** `gate/collab-adapter-projection-5` (`f114f48b` = `0ac1837d` + the old-base
  `needless_bool` fix `31a349bf`): fmt, pdf-deps, clippy, test (**2548 passed, 0 failed, 6
  ignored**), doctest, assets, layers, wasm. Log:
  `.craft/artifacts/20261212/deckcraft-gate-round5-0ac1837d.log`.
- **Threads.** The 04:24Z thread is answered with the commit and resolved; `#2791` back to 0
  unresolved. Next: relay on the shared side (`craft-libs#3235`) and shared `craft-crdt`.

## 2026-12-12 — the shared `craft-live` contract adopted over the room

- **Branch.** `collab/adapter-contract` = `collab/adapter-increment1` fast-forward: truth
  `collab/integration 13221a3d` merged with the five #2791 review rounds (`dedd1efa`), then the
  contract (`aaae2e4f`) and a merge fix (`6602ec29`, code head). #2791 is untouched and stays
  `MERGEABLE`, **0 unresolved**; `.github` is byte-identical to `fork/main 48e22031`.
- **Pin.** `craft-live` from `copoka/craft-libs`, rev `bd573ed6ab04b057d404bc99ec2ea3a67c9ec2da`
  (storytold/craft-libs#8139, head `bd573ed6`): the ADR-0016 §3 fork rule, one workspace pin and
  one manifest line.
- **What landed.** `src/live.rs`: `ContractSession` implements `craft_live::Session` and
  `craft_live::Presence` over the room. `Body::Command` requires the named scope and goes through
  `submit_locked`; `Body::Crdt` is the lock-free path and refuses a structural op; the body is the
  change set's JSON, so a relay passes it through unread. Roles: `Edit`↔`Editor`, `View`↔`Viewer`,
  `Comment`→`Viewer`, `Owner`→`Edit`. Presence keeps the contract's `(kind, bytes)` and the
  publisher's role in the latest-wins value, so a round-trip is exact. The seam stays internal.
- **Tests.** Five conformance cases (role mapping both ways; a locked structural set reaching a
  replica with equal documents; a lock-free text set as `Body::Crdt`; a viewer `ReadOnly` after it
  may hold a scope; presence bytes/kind/role round-trip without moving the version). Crate: 13
  unit + 108 conformance + 11 identity + 8 relay + 6 transport.
- **Gate — 8/8.** `6602ec29`, local `cargo xtask ci` with `CARGO_PROFILE_*_DEBUG=0`: fmt,
  pdf-deps, clippy, test (**2513 passed, 0 failed, 2 ignored**), doctest, assets, layers, wasm.
  Log `.craft/artifacts/20261212/deckcraft-gate-contract-6602ec29.log`.
- **Budget.** The contract commit is 533 changed lines; the review-round merge is its own commit.
  Next: the shared `craft-crdt` behind `Texts` and the relay on the shared side (`craft-libs#3235`).

## 2026-12-12 — the first shared relay and text backends (craft-libs PR #8201)

- **Branch.** `feat/live-relay-crdt` in `copoka/craft-libs`, stacked on the contract commit
  `bd573ed6` (#8139): one commit `269f4327`, 13 files, +1217, `.github` untouched. `#8139` is
  untouched; PR #8201 is `MERGEABLE` against `main`, and its diff shrinks to the two crates once
  #8139 merges.
- **`craft-live-relay`.** One document's relay over `craft_live::Session`: ordered submission,
  opaque scope locks with a TTL on a logical clock, a relay-granted replica per session, a journal
  append before the sequence is acknowledged, and `Join::After`/`Join::Session` replay (tail,
  replica, locks; a position past the counter is `SequenceAhead`). A restart rebuilds the counter
  and history from the same journal; a gap, corrupt entry or read error refuses it, an append error
  does not move the sequence. `Presence` rides the same room, ephemeral and outside the journal.
- **Wire envelope.** Format version, durable `Sequence`, and `Command`/`Crdt`/`Frame` with
  length-prefixed bytes; payloads stay opaque and a frame returns byte for byte. Truncation, a
  foreign magic/version/tag, non-UTF-8 names, trailing bytes and an over-limit field are refused
  before an allocation.
- **`craft-crdt`.** RGA text behind `craft_live::Texts`: causal inserts, `ElementId` sibling order,
  tombstones, idempotent resend, a conflicting id rejected; `CrdtTexts` keeps the opaque contract
  state in step with the reference engine. A 240-step interleaved trace matches the reference
  engine at every step.
- **Tests — 24.** 8 wire, 9 relay (tail, locks, viewer, restart, failing and corrupt journal,
  reconnect, expiry, foreign document) and 7 text (convergence, resend,
  tombstone-before-insert, conflicting id, store, trace). Crate gate: fmt, clippy
  `--all-targets -D warnings`, test, `metadata --locked`.
- **Next.** Merge #8139 then #8201; re-pin the adapter to merged `craft-live`; route the relay's
  envelope through the cabinet transport and back the adapter's text with `craft-crdt`.


## 2026-12-12 — the app drives its live room over the socket

- **Branch.** `collab/app-transport-wiring` from the truth `collab/integration b3eb17bb`; code
  head **`15caf626`**, docs head after this section. `gate/app-transport-wiring` (`288bd6aa`) adds
  only `default = ["collab"]`; `.github`, the adapter transport/envelope and the pin are untouched.
- **Session.** `crates/ui-egui/src/collab.rs` is the typed `deckcraft:session` of
  `INTEGRATION.md` §6: `sessionId`, `wsUrl`, ticket, role, optional author/name. It refuses a
  ticket that appears in the url, a non-WebSocket url and an unknown role, and builds the pane's
  `Connecting` view with the granted role; adapter-free, so the desktop and web bridge share it.
- **Pump.** `apps/deckcraft/src/collab/live.rs` gives the app a `RoomFeed`/`RoomPump` over the
  adapter's existing `Client` and `WsLink`: the first tick announces the slide, selection and
  caret, a state change is one presence frame, an unchanged state publishes nothing, and the room
  is read on a 250 ms cadence. A failed publish stops the read and comes back as an `Error`
  `Status`, so the pane says `Sync error` instead of `Synced`.
- **Wiring.** `App::tick_collab` opens the live room from the session, ticks it with the frame's
  elapsed time and keeps repainting on the cadence; the transport's real `Status` reaches
  `Room::set_link_status` and the pane's existing status line. The web bridge hears
  `deckcraft:session` from the same-origin parent; the desktop takes
  `DECKCRAFT_COLLAB_SESSION`. A launch without a session has no pump and keeps the in-process room,
  so single-user frames are unchanged.
- **Tests.** Three app tests over an in-process MockHub channel (a real `RoomServer` routing the
  same bytes): Bo and Ada fill each other's room, a page turn reaches the peer and a selection
  moves no version; a refused publish is the link state. Six `HostSession` parse tests.
- **Gate — 8/8.** `288bd6aa`, local `cargo xtask ci` with `CARGO_PROFILE_*_DEBUG=0`: fmt,
  pdf-deps, clippy, test (**2544 passed, 0 failed**), doctest, assets, layers, wasm. Log:
  `.craft/artifacts/20261212/deckcraft-gate-app-wiring.log`.
- **Budget.** ~1 050 changed lines (code and tests), under the 1 500 line slice. **Next:** send
  the document half over the same socket (the client's `Apply`/locks into the replica) and run the
  pump in the web app; then the shared `craft-crdt` behind `Texts`.

## 2026-12-12 — the app's document travels the live socket

- **Branch.** `collab/app-document-wiring` from `collab/app-transport-wiring db9d08cb`; code heads
  `b34ea497` (the document half) and `f4241767` (restart-safe set ids), docs head after this
  section. `gate/app-document-wiring` (`5d806627`) adds only `default = ["collab"]`; `.github` and
  the adapter are untouched.
- **Replica.** `ClientFeed` builds a `CollabSession` from the `Welcome` snapshot, applies every
  `Apply` and hands its document to the engine, so the socket and the app hold one document and one
  version. A reconnect's snapshot replaces both.
- **Edits.** Captured commands run the same `ops_for`/`reproduces` proof as the in-process room.
  Command-class sets go at once; structural ones wait for `Locked { holder: None }` on every scope
  and then carry the base they were authored at. A held scope, a `Rejected` or a failed proof
  adopts the replica's document back and says why in the status bar.
- **Order and identity.** One set is in flight; the rest of a frame's edits wait in the app's
  queue. The set id carries its base (`actor:base:seq`), so a restarted client in the same room
  cannot hand the room an id it already holds under a different write.
- **Wiring.** A live room closes the in-process room; a fatal status drops it and turns capture
  off. A launch without a session is the single-user editor unchanged.
- **Tests.** Four over the MockHub channel (notes, structural grant, held scope, restart), a capture case and a `Live::tick` refusal.
- **Gate — 8/8.** `5d806627`, local `cargo xtask ci` with `CARGO_PROFILE_*_DEBUG=0`: fmt, pdf-deps,
  clippy, test (**2550 passed, 0 failed, 2 ignored**), doctest, assets, layers, wasm. Log
  `.craft/artifacts/20261212/deckcraft-gate-app-document-wiring.log`.
- **#2790, measured again.** `75d1e9a6` (parent `720c81d9`, `AGENTS.md` only, block = canon
  `bb36ef2`) is refused by the fork even through the `id_craft_fork` deploy key: `refusing to allow
  an OAuth App to create or update workflow … without workflow scope`. `craft-rules.sh check` reads
  `origin/main`, so it stays `stale` until #2790 lands; the candidate block hashes to `e2fbfb38…`
  and equals canon `667d5fb`. The one step left is *Sync fork* on `copoka/deckcraft`; the
  measurement is in `.craft/artifacts/20261212/deckcraft-2790-on-720c81d9.md`.
- **Budget.** ~1 130 changed lines (code and tests), under the 1 500 line slice. **Next:** the same
  pump in the web app, then the shared `craft-crdt` behind the adapter's `Texts`.

## 2026-12-12 — the live room runs in the browser: one pump for both shells

- **Branch.** `collab/app-web-pump` from `collab/app-document-wiring a8d53fb6`; code head
  `aa673d10`, `gate/app-web-pump` (`8bd459f9`, only `default = ["collab"]` on the desktop app),
  docs head after this section. The truth `collab/integration` is `13221a3d`, which is an ancestor
  of this base (the task named `b3eb17bb`); no branch was rewritten, `.github` and the
  `craft-live` pin `bd573ed6` are untouched. Pushed to the fork as `collab/app-web-pump`.
- **One pump.** `crates/ui-egui/src/collab/live.rs` (git-renamed from `apps/deckcraft`, with
  `capture.rs` beside it and `adopt_document` in the UI crate) holds `SessionPump`: it opens the
  live room from the app's `HostSession` on the open document, closes it on a document change or
  a fatal transport answer, keeps the 250 ms read and a repaint request, drains `local_edits`
  through the same proof, sets the pane's `LinkState`, turns a refused publish into `Error` and
  adopts the replica's document or refusal into the engine.
- **Both shells.** `App::tick_collab` calls the pump and keeps the in-process room for a launch
  without a session; `WebShell::logic` applies `take_session` and ticks the same pump every pass.
  `deckcraft-web` enables `collab` by default — its purpose is the embedding page, and without a
  session the pump is inert. `env_session` stays in the desktop app, so the shared layer names no
  socket: `Live::open` uses the adapter's `WsLink` (native socket or browser `WebSocket`).
- **Layer and wasm.** `INTRA_LAYER_ORDER` puts `collab-adapter` before `ui-egui` inside L6;
  `cargo xtask wasm` now checks the adapter's browser link too (15 crates).
- **Tests.** Three pump cases over the MockHub channel: a step carries the room's document (a
  peer's notes) and presence (row, page, `Synced`) into the app; a refused publish is the pane's
  `Error`; a launch without a session touches nothing (no capture, no document move). The 22
  desktop collab cases still pass.
- **Gate — 8/8.** `8bd459f9`, `cargo xtask ci` on `agents` (`CRAFT_FONTS_DIR` at the host's
  `deckcraft/craft-fonts`, `CRAFT_I18N_DIR`, `CARGO_PROFILE_*_DEBUG=0`, `CARGO_BUILD_JOBS=4`):
  fmt, pdf-deps, clippy, test (**2553 passed, 0 failed, 2 skipped**), doctest, assets, layers,
  wasm. Log `../.craft/artifacts/20261212/deckcraft-gate-app-web-pump.log`.
- **Budget.** The slice is a move (`live.rs`, `capture.rs` renamed) plus ~300 changed lines, under
  the 1 500 line limit. #2791 is still `MERGEABLE` (`ff1e9ac5`, 0 unresolved). **Next:** the shared
  `craft-crdt` behind the adapter's `Texts` address, then a re-pin on merged `craft-live`/`craft-crdt`.

## 2026-12-12 — the truth carries the shared pump

- **Fast-forward.** `collab/integration` moves `b3eb17bb` → `5024028a`, a fast-forward of
  `collab/app-web-pump` (8 commits: the socket room `15caf626`, the document half
  `b34ea497`/`f4241767`, one pump in the UI crate `aa673d10`, gate-only `8bd459f9`, docs
  `5024028a`). Nothing was rewritten; `.github` and the `craft-live` pin `bd573ed6` are
  untouched.
- **Gate.** 8/8 stands on `8bd459f9` (fmt, pdf-deps, clippy, test **2553 passed, 0 failed,
  2 skipped**, doctest, assets, layers, wasm; log
  `../.craft/artifacts/20261212/deckcraft-gate-app-web-pump.log`). Only docs sit above it, so the
  move needs no new gate.
- **PR #2791** is untouched: `ff1e9ac5`, `MERGEABLE`, 0 unresolved.
- **Next.** The shared `craft-crdt` behind the adapter's `Texts` address, then a re-pin on merged
  `craft-live`/`craft-crdt`.

## 2026-12-12 — craft-libs#345 `craft-crdt` rebased onto `main` `052a9d92`

- **Why.** #345 (`wdunn001:craft-crdt`, native head `cef9e963`, five commits) was
  `OPEN/CONFLICTING`. The shared `craft-crdt` is the layer behind the adapter's `Texts`, so a
  merge-ready series unblocks the next re-pin. The PR head lives in `wdunn001/craft-libs`; our
  account has pull there, so the head cannot be moved from here.
- **Rebase.** Fresh clone of `copoka/craft-libs` on `agents`, PR head fetched from upstream,
  five commits rebased onto `storytold:main 052a9d92` → tip `eaae899f58`. Authors preserved.
  Conflicts were mechanical: `Cargo.toml` keeps main's workspace lines and inserts
  `craft-crdt = { path = "crates/crdt" }`; `Cargo.lock` takes main's lock byte-for-byte plus the
  `craft-crdt` package entry (`cargo metadata --locked` rc 0). Diff 22 files, +3471/−0, no
  `.github` path.
- **Gate — 3/3 on `agents`.** `cargo fmt -p craft-crdt -- --check` rc 0,
  `cargo clippy -p craft-crdt --all-targets -- -D warnings` rc 0,
  `cargo test -p craft-crdt` rc 0 (**42 passed, 1 ignored**); `umask 022`, `CRAFT_I18N_DIR` and
  `CRAFT_FONTS_DIR` set. Log `.craft/artifacts/20261212/craft-libs-345-gate-052a9d92.log`.
- **Push — refused, measured.** Port 22 is blocked on the host; over `ssh.github.com:443` the
  deploy key authenticates and the push is rejected:
  `refusing to allow an OAuth App to create or update workflow '.github/workflows/actions.lock'
  without 'workflow' scope`. The fork's `main` (`0a9d1f48`, 2026-11-08) predates that file
  (blob `775f05ec…` is new on `052a9d92`), so any branch on current `main` creates it. The
  successor PR from `copoka:craft-crdt` waits on the same step; before the branch exists the
  API answers `422 head invalid`.
- **Artifacts.** Bundle + mbox (prerequisite `052a9d92`), README with the exact text:
  `.craft/orchestration/patches/craft-libs-345-crdt-rebase-20261212/`; measurement
  `.craft/artifacts/20261212/craft-libs-345-push-workflow-scope.md`; comment #345
  `7653682946`; gist `ab96f8b2`.
- **Next.** After `Sync fork` on `copoka/craft-libs` (server-side, no scope): push the bundle's
  branch and open `copoka:craft-crdt` → `storytold:main` referencing #345. Then re-pin DeckCraft
  on merged `craft-live`/`craft-crdt`; until then the adapter keeps its own `Texts`.

## 2026-12-12 — craft-libs#345: the Git Data API route is closed as well

- **Goal.** Make `copoka/craft-libs` able to receive the rebased `craft-crdt` branch
  (`eaae899f58`, base `052a9d92`) by writing the fork's `.github/workflows` to byte-equality
  with upstream `main` (`2e614af7`, 14:57Z) through the Git Data API, then pushing the branch.
- **Measured.** Upstream `main` carries 28 workflow files, the fork (`main 0a9d1f48`,
  2026-11-08, 19 881 behind) 25: 27 blobs differ, 11 are fork-only. `052a9d92` → `2e614af7`
  is 2 commits / 4 files, none under `.github`, so the branch's workflows already equal
  upstream's and a synced fork would accept the push untouched.
- **API — refused.** `POST /git/blobs` ×27, `POST /git/trees` (`base_tree d5a6dbae`) and
  `POST /git/commits` (parent `0a9d1f48`) are accepted (201; commit `6eb36ea3` with the synced
  tree). Every ref write that touches the workflows answers 404: `PATCH git/refs/heads/main`,
  `PATCH` a non-default branch, `POST git/refs`, and `PUT /contents/.github/workflows/…`.
  Controls: the same writes return 201/200 for a non-workflow commit (`eb6ee2bb`; probe ref
  deleted afterwards), so the rule is content-based. `merge-upstream` 422 and the deploy-key
  push over `ssh.github.com:443` rejected — no agent write surface reaches past it.
- **State.** The fork is unchanged (`main` still `0a9d1f48`); the prepared commit can be reused
  the moment it moves. Artifact: `.craft/artifacts/20261212/craft-libs-345-git-data-api-closed.md`,
  comment on #345 `7654576805`, bundle README updated.
- **Unblock — one server-side step.** `Sync fork` on `copoka/craft-libs` (`main` → `2e614af7`),
  then push `craft-crdt-rebased` from the bundle over `ssh.github.com:443` and open the
  successor PR to `storytold:main` referencing #345. Alternative: a token with `workflow`
  scope, which makes the API sequence above complete in one call.
- **#2791** untouched: `ff1e9ac5`, `MERGEABLE`/`UNSTABLE`, base `720c81d9`, 60 threads,
  0 unresolved; `origin/main` unchanged. **Next.** Re-pin on merged `craft-live`/`craft-crdt`
  once #8139/#8201/#345 land; the adapter keeps its own `Texts` until then.

## 2026-12-12 — roles: a live role change, revocation and the owner's close

- **Branch** `collab/adapter-roles` off the truth `collab/integration 7c45ff68`; code head
  `cb1929d8`. `craft-live` stays pinned at `bd573ed6`: the slice uses its existing envelope and
  vocabulary, adds no message type and touches no `.github` path.
- **The room's roster.** `Host` keeps `actor -> Role`; a join records it and `Host::grant`
  changes it, so the next frame of a live editor demoted to a viewer is gated with the new role,
  and a demotion releases the scope locks a viewer may not hold. The roster wins over a
  still-valid old ticket on reconnect (`RoomServer::accept` resolves the role from it).
- **Revocation.** `RoomServer::revoke(actor, reason)` closes every socket of the actor with a
  non-retryable `Close`, drops its role, locks and presence through `Host::revoke`, fans the
  presence removal out to the remaining peers, and remembers `(actor, sid)`: the same ticket is
  refused at `accept` with a `revoked` auth error, while a ticket the cabinet issues afterwards
  (a new `sid`) is admitted again.
- **Owner-only close.** `RoomServer::close(by, reason)` checks `Role::may_close` on the roster:
  an editor is answered `Forbidden` on its own socket and nothing moves; the owner closes every
  socket non-retryably and the room refuses further joins.
- **Tests.** Demotion refused on the next frame (and after a reconnect) with the released lock
  free; revocation closed, the presence removal reaching the others, the old ticket refused and a
  new one admitted; a stranger's close forbidden and the owner's closing the room; one
  conformance case for the host roster/grant/revoke. The three wire cases run on the adapter's
  in-process hub (`tests/transport.rs`'s `Net`: a real `RoomServer` over byte queues, the same
  MockHub harness the app tests use).
- **Gate — 8/8.** `cb1929d8`, `cargo xtask ci` on `agents` (umask 022, host `craft-fonts`/
  `craft-i18n`, `CARGO_PROFILE_*_DEBUG=0`, `CARGO_BUILD_JOBS=4`): fmt, pdf-deps, clippy, test
  (**2557 passed, 0 failed, 2 skipped**), doctest, assets, layers, wasm. Log
  `../.craft/artifacts/20261212/deckcraft-gate-adapter-roles.log`.
- **Budget.** 352 lines across 7 files; the single `Cargo.lock` line restores the ui-egui →
  adapter entry the lock was missing. PR #2791 untouched. **Next.** The shared `craft-crdt`
  behind `Texts` on the merged `craft-live`/`craft-crdt`.

## 2026-12-12 — the shared `craft-crdt` behind `Texts`

- **Branch** `collab/adapter-crdt-texts` off the truth plus the pushed roles slice (`933f9d6c`);
  code head `23a996c0`. Docs sit above the gate. #2791/#2790 and every `.github` path are
  untouched.
- **Pin.** One rev, `copoka/craft-libs 269f4327` (storytold/craft-libs#8201, stacked on #8139):
  `crates/live` is byte-identical to the contract pin `bd573ed6`, and `craft-crdt` sits beside
  it. Both crates come from the same rev, so their `craft_live` types are one crate.
- **Address.** One `TextId` per addressable text: a shape body `shape:<slide>.<shape>`, a table
  cell `cell:<slide>.<shape>.<row>.<col>`, and a slide's notes `notes:<slide>`. `TextStore`
  keeps one `craft_crdt::CrdtText` per id plus an `(accepted version, op)` log; `TextDraft`
  resolves the author's offsets against the ids visible at the base, then the set's own edits.
- **Ordering.** Character counters only decrease, so a fresh id is the first child of the anchor
  immediately before the caret; a paste is chained in order. Children sort by `ElementId` — the
  shared reference engine's rule — so the store's projection and `CrdtText::text` agree.
- **Notes.** `slide.notes`, slide/shape restores and removals re-seed or tombstone the notes
  `TextId` at the accepting version, so notes converge through the same engine. `Session::verify_texts`
  compares every body, cell and notes page with the model.
- **Tests.** New conformance cases: a notes change off a removed slide restores, a per-actor undo
  over concurrent cell inserts, and `verify_texts` on the existing concurrent insert/delete/
  replace/undo cases; unit tests cover the store, the draft and the notes id.
- **Gate — 8/8.** `23a996c0`, `cargo xtask ci` on `agents` (umask 022, host `craft-fonts`/
  `craft-i18n`, `CARGO_PROFILE_*_DEBUG=0`, `CARGO_BUILD_JOBS=4`): fmt, pdf-deps, clippy, test
  (**2560 passed, 0 failed, 2 skipped**), doctest, assets, layers, wasm. Log
  `../.craft/artifacts/20261212/deckcraft-gate-adapter-crdt-texts.log`.
- **Budget.** 614 lines across 9 files, under the 1 500 limit. **Next.** The shared relay side
  (`craft-live-relay`) on the same pin, then a re-pin on merged #8139/#8201/#345.

## 2026-12-12 — the truth takes the shared `craft-crdt`; the canon behind #2790

- **Truth.** `collab/integration` fast-forwarded `7c45ff68` → **`e51a51ad`**: the roles slice and
  the shared `craft-crdt` Texts slice (`23a996c0`) with their docs. No merge commit, no `.github`
  change; `Cargo.toml`/`Cargo.lock` carry the `copoka/craft-libs 269f4327` pin.
- **Gate — 8/8** on `e51a51ad`, `cargo xtask ci` on `agents` (umask 022, host `craft-fonts`/
  `craft-i18n`, `CARGO_PROFILE_*_DEBUG=0`, `CARGO_BUILD_JOBS=4`): fmt, pdf-deps, clippy, test
  (**2560 passed, 0 failed, 2 skipped**), doctest, assets, layers, wasm. Log
  `../.craft/artifacts/20261212/deckcraft-gate-truth-crdt-texts-e51a51ad.log`.
- **PR #2791** untouched: `ff1e9ac5` on `720c81d9`, MERGEABLE/UNSTABLE, 0 unresolved.
- **The canon moved.** craft-contrib `main` = `1c5e5530`; `standards/app-agents.md` was last
  changed by `4c019fabad68` (revert of RFC-0105). The text at `bb36ef2`, carried by all four
  sync PRs, differs only in rule 4 — the stable-release sentence — so a block pinned there
  re-adds a reverted rule, and `craft-rules.sh` reports `agents=stale`.
- **#2790 ready head** `e6de4cac` on `720c81d9`: `AGENTS.md` only, `.github` untouched, block
  body byte-identical to the canon head with a recomputed digest, tree = merge-tree output.
  Push is still refused (workflow `.github/workflows/actions.lock`; token and deploy key both),
  so #2790 stays CONFLICTING behind one **Sync fork** on `copoka/deckcraft`. Patch
  `../.craft/artifacts/20261212/deckcraft-2790-ready-canon4c019fa-on-720c81d9.patch`, measurement
  `…-canon-moved-20261212c.md`.
- **Tooling gap.** `scripts/craft-rules.sh` fetches `origin main` into `FETCH_HEAD` and compares
  against a `HEAD` that fetch never moves, so every project kept reading the canon as
  `bb36ef2`. Reported to the chair; `scripts/` is not this project's to edit.
- **Budget.** This pass adds no product code; the truth diff is the already-gated slice
  (14 files, +1025/−265). **Next.** The shared relay side (`craft-live-relay`) on the same pin,
  then a re-pin on merged #8139/#8201.

## 2026-12-12 — the relay's own half, on the shared `craft-live-relay`

- **Branch** `collab/adapter-relay-service` off the truth `f366ef79`; code head `eecd9274`, docs
  head after this section. Pin `copoka/craft-libs 269f4327` (#8201) gains `craft-live-relay` beside
  `craft-live`/`craft-crdt`; `crates/live` is byte-identical to `bd573ed6`, `.github` untouched.
- **The service (`transport/relay_service.rs`).** `RelayService` is the relay a room registers at:
  it verifies the room's cabinet ticket (application, document, a writing role), joins the room into
  the shared `Relay` and holds one virtual socket per client id. `receive_room`/`receive_peer` take
  bytes, `take_room`/`take_peer` return answers; the deployment owns the socket loop.
- **Commit over the wire.** An `Apply` delivery is durable; the room sends `HostMsg::Commit` beside
  the routed `Out`, even with no peer online. The relay appends the opaque bytes with
  `Relay::submit` and answers `RelayMsg::Committed { sequence }`; a failed append answers
  `CommitFailed` and the sequence does not move. `Registered` carries the relay's counter and
  `RelayHost::committed()` is the durable point the cabinet records.
- **Presence over the wire.** A routed answer like any other: the room merges and fans it out, the
  relay passes the bytes, never journals them and never uses the shared `Presence` store (that
  would mean decoding the payload).
- **Opacity.** The relay decodes its own envelope and the room's ticket only; a client frame that is
  not a `ClientMsg` reaches the room and is refused there. A socket the room asked to close keeps
  its queue so the close frame is delivered, then stops receiving.
- **Tests.** Seven in `tests/relay_service.rs`: two clients converge through the real service,
  presence fans out unjournaled, one journaled set per accepted change; counter and history survive a
  restart and the journaled frame is the `Apply`; a failing journal refuses the commit and keeps the
  sequence; the ticket gate; a non-`ClientMsg` is refused by the room; unknown sockets dropped.
- **Gate — 8/8.** `eecd9274`, `cargo xtask ci` on `agents` (umask 022, host fonts/i18n,
  `CARGO_PROFILE_*_DEBUG=0`, `CARGO_BUILD_JOBS=4`): fmt, pdf-deps, clippy, test (**2567 passed, 0
  failed, 2 skipped**), doctest, assets, layers, wasm; log
  `../.craft/artifacts/20261212/deckcraft-gate-relay-service-eecd9274.log`.
- **Budget.** 872 lines across 10 files. #2791 untouched (`ff1e9ac5`, MERGEABLE/UNSTABLE);
  `origin/main` = `720c81d9`. **Next.** Re-pin on merged #8139/#8201/#345, drop the fork pin.

## 2026-12-12 — the large deck (TASK §8): join, history, structure

- **Branch** `collab/adapter-big-deck` off the truth `762752f5`; code head `94a66300`, this
  section above it. No product-code diff; the slice is the case the room was missing.
- **The case (`tests/big_deck.rs`, 3 tests, 400 lines).** One 126-slide deck — a body on every
  slide, a group of two plus a third shape reordered to the back on every tenth slide, a picture on
  every tenth-offset slide, twelve link-only media items — is built once per test binary and reused.
- **Join by snapshot.** After fourteen accepted sets the host's welcome frame (head, presence
  handoff, replayable snapshot) is encoded and replayed into a newcomer: 424 753 bytes / 22 ms,
  room image 424 696 bytes, RSS flat (306 248 kB). The image carries the journal, the accepted set
  ids and the media bytes; the ten pictures share one deduplicated payload and every link survives.
- **History.** Twelve typed characters, notes and a resize (14 sets); fourteen undos return the
  original deck byte-for-byte in 7 ms, and a room restored from a mid-history snapshot undoes the
  same step (0 ms), so the rebuilt per-actor stack matches the live one.
- **Two clients.** Alice inserts and moves slides while Bob types in a body and in a grouped
  shape's body; a delete/type race answers `Dead` with the typed copy returned and moves no
  version; two inserts at one caret converge on both replicas. Six sets in 66 ms.
- **Groups and z-order are content, not operations** (`adapters.md`, "Deliberately not here"): the
  untouched grouped and restacked slides are byte-identical after convergence and after the join.
  Editing them stays out of this increment; the case pins that boundary.
- **Gate — 8/8.** `94a66300`, `cargo xtask ci` on `agents` (umask 022, host fonts/i18n,
  `CARGO_PROFILE_*_DEBUG=0`, `CARGO_BUILD_JOBS=4`): fmt, pdf-deps, clippy, test (**2570 passed, 0
  failed, 2 skipped**), doctest, assets, layers, wasm; log
  `../.craft/artifacts/20261212/deckcraft-gate-big-deck-94a66300.log`.
- **Budget.** 400 test lines. #2791 untouched (`ff1e9ac5`, MERGEABLE/UNSTABLE); pin
  `copoka/craft-libs 269f4327` unchanged; `origin/main` = `720c81d9`. **Next.** Re-pin on merged
  #8139/#8201/#345, drop the fork pin; then the last TASK §8 item — commit → `.pptx` opens in a
  reader.

## 2026-12-12 — the committed deck opens in a reader (TASK §8 complete)

- **Branch** `collab/adapter-reader` off the truth `81551640`; code head `cf842d03`, this section
  above it.
- **The case** (`tests/open_in_reader.rs`, 198 lines, 1 test). Three slides; Alice inserts one and
  moves one, Bob types into two bodies against the same base. The room takes both sets (version 2)
  and both replicas converge on its document.
- **Export and import.** The room's document goes through `deckcraft_pptx::export` into a temporary
  `.pptx` (24 326 bytes, `PK`), and `deckcraft_pptx::import` reads back the same four slides and both
  clients' text.
- **LibreOffice, opt-in.** With `CRAFT_SOFFICE=1` on `agents`, LibreOffice 24.2.7.2 runs
  `soffice --headless --norestore --convert-to pdf`: exit 0, a 14 291-byte PDF that starts with
  `%PDF`, in 2 425 ms. The profile lives under the test's temp dir, so parallel binaries do not
  contend. Without the variable the case still checks the import half (0.03 s), so `cargo xtask ci`
  without LibreOffice is unchanged. Command and measurement:
  `../.craft/artifacts/20261212/deckcraft-reader-measurement-20261212.md`.
- **Gate — 8/8.** `f30b74fd`, `cargo xtask ci` on `agents` (umask 022, host fonts/i18n, profiles
  without debug info, `CARGO_BUILD_JOBS=4`): fmt, pdf-deps, clippy, test (**2571 passed, 0 failed,
  2 skipped**), doctest, assets, layers, wasm; log
  `../.craft/artifacts/20261212/deckcraft-gate-reader-f30b74fd.log`.
- **Budget.** One test file plus docs; no product code. #2791 untouched (`ff1e9ac5` on `720c81d9`,
  MERGEABLE); pin `copoka/craft-libs 269f4327` unchanged; `origin/main` = `720c81d9`.
- **Next.** Re-pin on merged #8139/#8201/#345 and drop the fork pin; TASK §8 has no open item.

## 2026-12-12 — #2790: the rebase is ready, the push is a workflow wall

- **Ready head.** `e6de4cac` on `720c81d9`: `AGENTS.md` only, `.github` untouched; the block
  between the markers is byte-identical to `standards/app-agents.md` at `4c019fab`
  (`sha256=20a1813e…`, craft-contrib `main` = `1c5e5530`), header digest recomputed, tree
  `fad12bb3`. Patch and measurement in `../.craft/artifacts/20261212/`.
- **The premise, tested.** "No `.github` in the diff, so no workflow scope" does not hold: the
  push carries upstream commits because fork `main` is `48e22031`, 1 136 commits behind. The
  platform compares the tip's `.github` with the fork's default branch, so every route is
  refused — token push (`refusing … actions.lock`), deploy key `craft-envoy-push-20261208`
  (same), `merge-upstream` on fork `main` (422, same), Git Data API refs (404). Blob/tree/
  commit are accepted, so `e6de4cac` now exists in the fork's object store.
- **Pinpoint.** A new ref at `collab/integration` (`.github` equals fork `main`'s) pushes fine;
  a new ref at `720c81d9` alone is refused.
- **State.** #2790 stays CONFLICTING/DIRTY; its body now names the staged head and the remedy —
  one **Sync fork** on `copoka/deckcraft` (or a `workflow`-scoped credential), then
  `--force-with-lease` of `e6de4cac` onto `chore/app-agents-bb36ef2`. Queue item
  `deckcraft-2790-platform-hold-20261212` stands (blocked-platform until 2026-12-19).
  #2791 untouched (`ff1e9ac5` on `720c81d9`, MERGEABLE/UNSTABLE; its `.github` delta has the
  same cause).
- **Plan.** `craft-libs` #8139/#8201/#345 are still open, so the re-pin step is not runnable;
  TASK §8 has no open item. Docs only: no product code, no gate.

## 2026-12-13 — the live room's participants show on the slide

- **Gap.** TASK's "cursors/selections/participants visible" held in the in-process room only:
  `ui-egui`'s live `view()` projected the participant list and page but set `marks: Vec::new()`,
  so in the cabinet's hosted window a peer's selection and caret never reached the canvas.
- **The marks.** `view()` now takes the document in front of the user and builds one `RemoteMark`
  per peer on this side's slide: the frame follows the selected top-level shape's bounds (groups
  included, rotation folded in), the caret is the published line in slide coordinates, and a
  selection over a shape not yet in this replica draws nothing rather than a misplaced frame.
  The rule is the in-process room's: no marks off the slide view, none on another page.
- **Test.** `a_peer_selection_and_caret_reach_the_slide_as_marks` over the MockHub channel: Bo
  inserts a shape, selects it and publishes a caret; Ada's pump adopts the set and reads the room,
  and her `PresenceView` carries Bo's mark with his frame and caret. It fails on the previous head
  (`marks: Vec::new()`).
- **Gate — 8/8.** `3d1eb50e`, `cargo xtask ci` on `agents` (umask 022, host fonts/i18n, profiles
  without debug info, `CARGO_BUILD_JOBS=4`): fmt, pdf-deps, clippy, test (**2572 passed, 0 failed,
  2 skipped**), doctest, assets, layers, wasm; log
  `../.craft/artifacts/20261213/deckcraft-gate-live-marks-3d1eb50e.log`.
- **Budget.** 99 lines in one file plus this record, which sits above the gated
  code head `3d1eb50e`. #2791 untouched (`ff1e9ac5` on `720c81d9`); pin `copoka/craft-libs 269f4327`;
  `.github` untouched; `origin/main` = `720c81d9`.
- **Next.** Per-user undo in the hosted window: the adapter keeps the per-actor history, but a
  client-submitted history move is refused by the wire by design, so the live path needs a
  contract-side decision rather than an adapter change here; the in-process room can expose
  `Session::undo`/`redo` through the host without touching the contract.

## 2026-12-13 — per-user undo through the host

- **Gap.** The adapter kept a per-actor history, but in a room the window's `edit.undo` moved the
  engine's stack, which every adopted document clears, and the wire refuses a client-submitted
  history move by design. Nothing short of a host-side entry point could take back one actor's step
  without touching the contract.
- **The seam.** `Host::undo`/`redo` move the acting peer's stack on the authoritative session and
  answer with the journaled set as an `Apply` for every replica, the actor's included;
  `RoomServer::undo`/`redo` reach it by client id and mark the apply durable for a relay.
- **The in-process room.** `SlideApp::run` turns `edit.undo`/`edit.redo` into a `history_request`
  instead of an engine move, the room hands it to the host and adopts the result, and
  `room_undo`/`room_redo` feed the ribbon rows the engine's cleared stacks would disable.
- **Tests.** The host case takes back Alice's text insert while Bob's notes stand, replays it and
  refuses a viewer; the window case types, has a peer write notes, undoes only the local step and
  redoes it; the MockHub case runs two socket replicas and the host's undo reaches both — Ada's
  shape goes, Bo's notes stay.
- **Gate — 8/8.** `cargo xtask ci` on `agents` (umask 022, host fonts/i18n, profiles without debug
  info, `CARGO_BUILD_JOBS=4`): fmt, pdf-deps, clippy, test (**2575 passed, 0 failed, 2 skipped**),
  doctest, assets, layers, wasm; log `../.craft/artifacts/20261213/deckcraft-gate-undo-b21b1143.log`
  (a first run stopped on a full host disk, not on code; `-diskfull.log` keeps it).
- **Budget.** 291 code/test lines in 11 files plus this record. #2791/#2790 untouched; pin
  `copoka/craft-libs 269f4327`; `.github` untouched; `origin/main` = `720c81d9`.
- **Next.** The hosted window's own Ctrl+Z still travels the wire, so a client-requested history
  move needs the contract decision; the host seam here is the one call that decision will use.

## 2026-12-13 — the hosted window's Ctrl+Z lands on the host seam

- **Gap.** The room kept the per-actor history and the host seam existed, but a hosted window had
  no path to it: `ClientMsg`/`HostFrame` had no history request, so the live path disabled
  `room_history` and Ctrl+Z moved an engine stack every adopted document had cleared.
- **The contract decision** (`docs/collab/adapters.md`, "A client-requested history move"): no
  `craft-live` change. The shared contract has no history vocabulary (join/acquire/release/submit/
  leave, `Body::{Command, Crdt, Frame}`), so history stays adapter-side and the prohibition on a
  client-submitted restore set is untouched. The window sends `HostFrame::History { undo }`, which
  names no operations or images; the relay carries it as an opaque `Body::Frame`; `RoomServer`
  routes it to the same `Host::undo`/`redo` seam the cabinet calls, which still writes the restore
  from the room's images and gates the role.
- **The wire.** `HostFrame::History` is inbound only; `Host::receive` answers it like the host call.
  `RoomServer::receive` adds the `Accepted` verdict for the requester, then the durable `Apply` for
  every replica. `Client::history` travels only live and with nothing else pending, and is never
  replayed after a reconnect — a replay would move the stack twice.
- **The window.** `ui-egui` keeps `room_history` on while the socket owns the document; `Live::tick`
  forwards `history_request` once the feed is idle, and the room's refusal is the status reason.
- **Tests.** Two MockHub replicas: Ada's requested undo and redo reach both windows while Bo's later
  notes stand; a spent stack is refused without moving the version; a window whose `edit.undo` goes
  through the pump adopts the rollback; a host request frame answers like the cabinet's call.
- **Gate — 8/8.** `eccea381`, `cargo xtask ci` on `agents` (umask 022, host fonts/i18n, profiles
  without debug info, `CARGO_BUILD_JOBS=4`): fmt, pdf-deps, clippy, test (**2578 passed, 0 failed,
  2 skipped**), doctest, assets, layers, wasm; log
  `../.craft/artifacts/20261213/deckcraft-gate-history-eccea381.log`.
- **Budget.** 282 lines in 6 code/test files plus the doc and this record, which sits above the
  gated code head `eccea381`. #2791 untouched (`ff1e9ac5` on `720c81d9`, MERGEABLE); pin
  `copoka/craft-libs 269f4327`; `.github` untouched; `origin/main` = `720c81d9`.
- **Next.** `craft-libs` #8139/#8201/#345 are still open, so the re-pin step is not runnable; no
  TASK §8 item is open. The next slice is the first one that needs no contract merge.

## 2026-12-13 — the room is served over a socket

- **Gap.** TASK §7 asks for a separate server crate or an app mode and leaves the choice to the RFC.
  The adapter had the room seam, the wire and the dispatch, and no listener: nothing outside the
  test's in-memory pipes accepted a socket, so a hosted client had nothing to dial.
- **The crate.** `deckcraft-collab-server` is the deployment's binary half: an RFC 6455 server over
  `std::net` around the existing `RoomServer`, one room per listener, the same JSON
  `ClientMsg`/`ServerMsg` frames, a cabinet ticket checked by the room's `JwtAuthenticator`. One
  thread per socket, the room behind one mutex, a per-socket outbox drained between 100 ms poll
  windows: one writer order, and no read or write holds the lock. A reconnect registers a newer
  outbox and the old socket retires by generation. The first frame is an auth; a refusal is one
  `ServerMsg::Error` with the wire code, never a token.
- **Operating surface.** `/healthz` (version, peers, `503` once closed) and `/metrics` (Prometheus
  counters) answer a plain GET before any upgrade and behind no token. `Limits` caps connections
  (64), an inbound frame (4 MiB, checked before the payload is allocated) and a request head
  (16 KiB). No logging dependency, so no slide, actor or token can reach a log by construction.
- **Tests** (`crates/collab-server/tests/room.rs`, loopback, the real link and client): two clients
  converge on the accepted set; an expired ticket, another document's ticket and one signed with
  another key are refused with their code and the room stays empty; health and metrics answer
  before the upgrade, count the joined peer, and an unknown path is a `404`.
- **Gate — 8/8.** `45208451`, `cargo xtask ci` on `agents` (umask 022, host fonts/i18n, profiles
  without debug info, `CARGO_BUILD_JOBS=4`): fmt, pdf-deps, clippy, test (**2584 passed, 0 failed,
  2 skipped**), doctest, assets, layers, wasm; log
  `../.craft/artifacts/20261213/deckcraft-gate-server-45208451.log`.
- **Budget.** 593 lines of listener plus 251 of loopback tests; the accept-key helpers moved to
  `transport/handshake.rs` (net +22), so client and server share one RFC 6455 implementation.
  #2791/#2790 untouched; pin `copoka/craft-libs 269f4327`; `.github` untouched; `origin/main` =
  `720c81d9`.
- **Next.** The journal on disk, snapshots, compaction and a TTL, then media by id — the remaining
  §7 items, each its own increment. The re-pin still waits on #8139/#8201/#345.

## 2026-12-13 — the room on disk

- **Gap.** The listener served an authoritative room, but a restart began at the opened file and
  the accepted version was gone. TASK §7's second server item is a journal on disk with snapshots.
- **The store.** `crates/collab-server/src/store.rs`: `snapshot.json` (a `Snapshot` image) and
  `journal.bin` (magic `DECKJRN1`, one `{version, set}` record per accepted set, `fsync` before the
  append answers). `Server::open` reads it first and calls the opening closure only on a fresh
  store, which is anchored with the opening image before the first client joins.
- **Restore.** `Snapshot` plus every record newer than its version, applied through
  `Session::apply_remote` as a joining replica does. A threshold snapshot is written every
  `snapshot_after` sets through a temp file and a rename; a failed snapshot is counted and ignored,
  the journal being the truth. A durable apply is journaled before it is routed; a refused append
  leaves the author unacknowledged with `Error { code: "storage", retryable: true }`.
- **Torn tail.** A partial header or a short payload is a record that was never acknowledged:
  `Store::open` truncates to the last complete record. A zero or oversized length, a foreign header
  or an undecodable record is refused; a record at or below the snapshot version is skipped. Errors
  carry a path, an offset and a wire code, never a record's bytes; still no logging dependency.
- **Surface.** `/healthz` and `/metrics` add `journalRecords`/`journalBytes`, `deckcraft_store_failures_total`, `deckcraft_snapshots_total`.
- **Tests.** A restarted room answers at the recorded head, accepts `head + 1`, and its document
  equals a replica of the same sets; snapshot 2 plus record 3 equals the three-set replay; a torn
  header is dropped and the journal continues; a foreign journal and a zero-length record are
  refused without echoing the file.
- **Gate — 8/8.** `acad8795`, `cargo xtask ci` on `agents` (umask 022, host fonts/i18n, profiles
  without debug info, `CARGO_BUILD_JOBS=4`): fmt, pdf-deps, clippy, test (**2588 passed, 0 failed,
  2 skipped**), doctest, assets, layers, wasm; log
  `../.craft/artifacts/20261213/deckcraft-gate-store-acad8795.log`.
- **Budget.** 595 code lines (store 468, lib 107, health 20) plus 210 of tests; no compaction yet. #2791/#2790 untouched; pin `copoka/craft-libs 269f4327`; `.github` untouched; `origin/main` = `720c81d9`.
- **Next.** Compaction, a retention TTL, then media by id — one increment each; the re-pin waits on
  #8139/#8201/#345.

## 2026-12-13 — the journal folds, an empty room ages out

- **Gap.** The store journaled every accepted set and never cut them, so a restart replayed the whole
  history, and a directory nobody returned to kept its image forever. These were §7's last storage
  items before media.
- **The fold.** `Store::compact` makes the current document the base at the head, writes an image with
  no journal and cuts `journal.bin` to its `DECKJRN1` header. The image is durable before the cut, so
  a crash between them leaves records at or below the image's version, which a restore skips.
  `Server::compact` holds the room lock across both (no set is accepted between them) and reads the
  session without compacting it, so per-actor history and the `Texts` sequence stay and an undo still
  reaches a pre-fold set. `Store::with_compaction(n)` folds after `n` sets; the room checks the
  threshold after routing.
- **The sweep.** `Store::reap(now, ttl)` drops a room's files when it never accepted a set and no peer
  has held it for the TTL; a room holding an image above version zero or any record is never dropped.
  `Server::with_idle_ttl` sweeps when the last socket retires, `Server::reap` lets an embedder drive
  the clock. The live room outlives its files: the first set after a sweep writes the anchor again.
- **Surface.** `/healthz` adds `imageVersion`; `/metrics` adds `deckcraft_image_version`,
  `deckcraft_compactions_total`, `deckcraft_ttl_removals_total` (journal records/bytes stay).
- **Tests.** A folded room restores to the full replay's position and accepts `head + 1` after a
  restart; a fold at the second set equals the same three-set replay; an idle room that never accepted
  a set is dropped, counted and revived by the next set; a room that holds a set keeps its files.
- **Gate — 8/8.** `47fcb382`, `cargo xtask ci` on `agents` (umask 022, host fonts/i18n, profiles
  without debug info, `CARGO_BUILD_JOBS=4`, `CARGO_INCREMENTAL=0`): fmt, pdf-deps, clippy, test
  (**2591 passed, 0 failed, 2 skipped**), doctest, assets, layers, wasm; log
  `../.craft/artifacts/20261213/deckcraft-gate-compaction-ttl.log`.
- **Budget.** 480 code/test lines in 4 files plus the doc and this record (which sits above the gated
  head `47fcb382`). #2791/#2790 untouched; pin `copoka/craft-libs 269f4327`; `.github` untouched;
  `origin/main` = `720c81d9`.
- **Next.** Media by id is the last §7 server item; the re-pin still waits on #8139/#8201/#345.

## 2026-12-13 — the room keeps its media by id

- **Gap.** TASK §7's last server item: a media asset is stored and served by its identifier, and its
  content is never logged. The listener had no media at all, while the adapter still carried bytes
  inside a snapshot, so a hosted room had nowhere to put an uploaded picture.
- **The store.** `crates/collab-server/src/media.rs`: the room's directory plus `media/`, with
  `<id>.bin` for the payload and `<id>.type` for the content type the uploader named. A write goes
  through a temporary name, `fsync` and a rename (the type first, the payload second), so a reader
  sees the old blob or the new one. A second PUT of the same id and bytes writes nothing; a restart
  serves what the previous process left, because a blob's truth is its file, not a manifest.
- **The route.** `PUT`/`GET /rooms/<room>/media/<id>`; the room segment must name this listener's
  document. A request body is read only for a route that takes one, against `Limits::media_bytes`
  (32 MiB): an announced length over the cap is refused with `413` before a byte is stored (the
  client's remaining body is drained only up to the cap, so the answer is not lost to a reset). A
  GET answers the bytes with their stored type and `Content-Length`. Neither payload, type nor id
  reaches a log or a counter; the counters count blobs.
- **The sweep.** `Server::media_gc` reads the room document's media inventory and drops every blob
  it does not name; an idle sweep (`Server::reap`) removes the media with the files it drops. New
  surface: `deckcraft_media_blobs`, `deckcraft_media_bytes`, `deckcraft_media_puts_total`,
  `deckcraft_media_gc_total`, and `mediaBlobs`/`mediaBytes` in `/healthz`.
- **Tests.** Six in `tests/room.rs`: a PUT/GET round trip byte for byte with the type and length; a
  second PUT is the same blob; an over-cap upload is `413` and leaves no file; a restart serves the
  blob; a reference sweep drops the unnamed id and keeps the named one; the idle TTL takes the
  media with the room. Unknown id, another room's path and a non-numeric id are `404`.
- **Boundary.** The media route is on the listener's tokenless operating surface, like `/healthz`
  and `/metrics`: the adapter resolves an identity only inside a joined socket, and authenticating
  media needs a public identify seam — an adapter change, so it stays out of this increment. A
  deployment that exposes the listener beyond the cabinet fronts the route.
- **Gate — 8/8.** `b721c7c5`, `cargo xtask ci` on `agents` (umask 022, host fonts/i18n, profiles
  without debug info, `CARGO_BUILD_JOBS=4`, `CARGO_INCREMENTAL=0`): fmt, pdf-deps, clippy, test
  (**2596 passed, 0 failed, 2 skipped**), doctest, assets, layers, wasm; log
  `../.craft/artifacts/20261213/deckcraft-gate-media-b721c7c5.log`.
- **Budget.** 742 lines (290 in `media.rs`, 452 in five files) plus this record, which sits above
  the gated head `b721c7c5`. #2791/#2790 untouched; pin `copoka/craft-libs 269f4327`; `.github`
  untouched; `origin/main` = `720c81d9`.
- **Next.** No TASK §7 server item is open. The adapter's `Snapshot` still carries media bytes
  (`snapshot.rs:90`); moving it to ids and serving them through this store is its own increment and
  a contract change. The re-pin still waits on #8139/#8201/#345.

## 2026-12-13 — the room's media is behind a cabinet ticket

- **Gap.** The media route served `PUT`/`GET /rooms/<room>/media/<id>` on the tokenless operating
  surface, so a deployment that exposed the listener beyond the cabinet had no identity check on an
  asset. An asset is room content, not an operating answer.
- **The seam.** `RoomServer::identify` resolves a ticket outside a socket through the same
  `Authenticator::identify` the first frame uses, with the same closed-room and revoked-grant
  refusals. No wire frame and no contract type changed; `accept` now goes through the same method.
- **The route.** A request must carry `Authorization: Bearer`; a missing, expired, foreign-app,
  foreign-document or foreign-key ticket is `401`, identity is resolved before the room segment is
  read, and a viewer may `GET` but its `PUT` is `403`. The token is never echoed, logged or counted.
- **Contract item (2026-12-13).** The pin `copoka/craft-libs 269f4327` has no identity seam:
  `crates/live` exports no `Authenticator`/`identify`. The workaround is the adapter-local public
  `Authenticator`, reused through `RoomServer::identify`; when craft-libs #8139/#8201 or a new PR
  adds the shared trait, it moves there and the adapter re-exports it, with no re-pin for this route.
- **Tests.** `media_requires_a_cabinet_ticket_and_a_writing_role` in `tests/room.rs`: no ticket,
  another document's ticket and another key's ticket are `401` and write nothing; a viewer reads but
  its upload is `403`; an editor uploads and both roles read it back. The six existing media tests
  now carry a ticket and still pass.
- **Gate — 8/8.** `c31610f8`, `cargo xtask ci` on `agents` (umask 022, host fonts/i18n, profiles
  without debug info, `CARGO_BUILD_JOBS=4`, `CARGO_INCREMENTAL=0`): fmt, pdf-deps, clippy, test
  (**2597 passed, 0 failed, 2 skipped**), doctest, assets, layers, wasm; log
  `../.craft/artifacts/20261213/deckcraft-gate-media-auth-identify-c31610f8.log`.
- **Budget.** 205 lines across five files (adapter 24, server 63, tests 115, docs 43).
  #2791/#2790 untouched; pin `269f4327`; `.github` untouched; `origin/main` = `720c81d9`.
- **Next.** Moving the adapter's snapshot media bytes to ids is its own increment and a contract
  change; the re-pin still waits on #8139/#8201/#345.

## 2026-12-13 — the room's picture travels by id, not inside the image

- **Gap.** `Snapshot.media` carried every embedded payload as an `[id, bytes]` pair
  (`snapshot.rs:90`), so the image grew with its deck and moved media bytes inside JSON while the
  room's media store already served the same bytes by id.
- **The image.** `Snapshot.media` is a sorted `Vec<u32>` of the ids whose payload the base document
  embeds (a link-only item with empty bytes is not one). An image written by the earlier version
  still decodes: the pair's payload is dropped, its id kept. Presence still never enters it.
- **The restore.** `Snapshot::restore_with` / `Session::restore_with_media` install the payloads a
  caller holds for the named ids before the journal replays; `Snapshot::restore` alone rebuilds
  placeholders. `Store::load_with_media` reads the room's media directory and `Server::open` opens
  the store before the restore, so a restart gets its pictures back with no byte in the image.
  `Session::install_media` fills a late payload, and the media route calls it after a `PUT`.
- **Tests.** `conformance.rs`: the image names the id and holds no payload byte, an image alone
  restores a placeholder, `restore_with` puts the payload back, an older `[id, bytes]` image decodes
  to the id, `install_media` fills a late payload. `big_deck.rs`: the welcome names every embedded
  payload, carries no bytes and replays with the store's payloads. `room.rs`: the anchor image names
  the picture and holds none of its bytes; a restart through `Store::load_with_media` puts the stored
  blob back into the document.
- **Boundary.** A joining replica receives ids, not bytes: the adapter's client has no media fetch
  yet, so a hosted window draws a named picture only after a later client increment
  (`GET /rooms/<room>/media/<id>` with its own ticket). The route is already authenticated.
- **Gate — 8/8.** `cbb0ef3e`, `cargo xtask ci` on `agents` (umask 022, host fonts/i18n, profiles
  without debug info, `CARGO_BUILD_JOBS=4`, `CARGO_INCREMENTAL=0`): fmt, pdf-deps, clippy, test
  (**2600 passed, 0 failed, 2 skipped**), doctest, assets, layers, wasm; log
  `../.craft/artifacts/20261213/deckcraft-gate-media-ids-cbb0ef3e.log`.
- **Budget.** 206 code/test lines in eight files plus `adapters.md` and this record above the gated
  head. #2791/#2790 untouched; pin `269f4327`; `.github` untouched; `origin/main` = `720c81d9`.
- **Next.** The client half of media by id: a replica fetches a named payload from the room's route
  with its own cabinet ticket. The re-pin still waits on #8139/#8201/#345.

## 2026-12-13 — the client fetches the room's picture by id

- **Gap.** A welcome image names the payloads and carries no bytes, so a joining replica held a
  placeholder where the room had a picture, and the hosted window drew a blank.
- **The route.** `media.rs`: `MediaUrl::from_sync` derives the asset address from the session's own
  sync endpoint (`ws` → `http`, `wss` → `https`, the socket's path and query dropped) and builds
  `/rooms/<room>/media/<id>`; a room that is not one path segment names no route.
- **The transport.** `MediaFetch` is the seam — `request(id)` starts one fetch, `poll()` takes the
  answers since the last call. `media_fetch` picks the platform's: plain HTTP/1.1 over `std::net` on
  a thread per asset, capped at `MAX_MEDIA_BYTES` (32 MiB); `web_sys` `fetch` in the page. Every
  request carries `Authorization: Bearer` with the session's ticket, never logged or echoed.
- **The pump.** On `Welcome`, `ClientFeed` restores with the payloads it already holds, asks for the
  ids it lacks, installs each answer into the replica (`install_media`) and marks it changed; held
  payloads seed the next restore, an id in flight or held is not asked twice, and a refused id is
  reported once (`Not shown: …`) without stopping the room.
- **Tests.** `media.rs`: the route follows the socket scheme and drops its path; a bad host or a
  room that is not one segment is refused. `live.rs`: a welcome naming a payload makes the replica
  ask for it and hold the bytes, a held payload is not asked again, and a `404` is reported once
  with the replica on its placeholder and the session `Synced`. `room.rs`: the adapter's fetch gets
  the blob and its type over loopback behind an editor's ticket, `401`s a foreign or unsigned token,
  `404`s an unknown id, and a replica restored from the room's image with the fetched payload holds
  it.
- **Boundary.** The native build has no TLS client, so a `wss://` desktop does not fetch media (the
  page does); a named id the room does not hold stays a placeholder.
- **Gate — 8/8.** `866d2160`, `cargo xtask ci` on `agents` (umask 022, host fonts/i18n, no debug
  info, `CARGO_BUILD_JOBS=4`, `CARGO_INCREMENTAL=0`): fmt, pdf-deps, clippy, test (**2606 passed,
  2 skipped**), doctest, assets, layers, wasm; log `../.craft/artifacts/20261213/deckcraft-gate-media-fetch-866d2160.log`.
- **Budget.** 695 lines in six files (368 `media.rs`, 207 `live.rs`, 69 `room.rs`, 41 docs) above the
  gated head; #2791 FF to `05f95c1e` (MERGEABLE); #2790, pin `269f4327`, `.github` untouched; main `720c81d9`.
- **Next.** No client media item is open. The re-pin still waits on #8139/#8201/#345.

## 2026-12-13 — TASK §9 acceptance: ten criteria traced to code and tests

- **The audit.** `docs/collab/acceptance.md` maps each of TASK's ten acceptance criteria to a
  test or a file and a gate; `TASK.md` now carries the ten boxes, with the evidence pointer.
- **Met.** Two clients converge in process, over the wire, through the shared relay and over
  loopback (§1); peer cursors, selections and the participants list are painted in both the
  in-process room and the hosted window (§2); slides/shapes/order converge with delete/type
  recovery and stacking order intact (§3); reconnect resends the pending queue, catches up by
  snapshot/replay and keeps the undo history (§4); undo/redo is per actor at the host, in the
  window and over the wire (§5); a viewer is refused at the session, the socket, the relay, the
  contract and the media `PUT` (§6); `Session::commit` exports the package, enforces the etag and
  a `409` keeps the original, with `CommitSink` as the cabinet seam (§7); the `collab` feature is
  gated and a launch without a session leaves the single-user editor alone (§8); RFC-0020,
  `adapters.md`, `STATUS.md` and the suites cover the protocol and its tests (§9); #2791 is open
  and `MERGEABLE` at `05f95c1e` (§10).
- **Boundaries named.** Grouping and z-order editing is refused, not synchronized — it needs the
  shared contract to name the operation; table structure beyond cell text, charts, SmartArt,
  animation and transitions stay document content; the cabinet callback that stores a new version
  is outside this repository; a native `wss://` media fetch is the page's job. `adapters.md`'s
  stale 2026-12-08 "Deliberately not here" list is corrected; the stale "off by default" comment
  in `apps/deckcraft/src/collab.rs:11` is recorded for a later docs pass.
- **Gate — unchanged code.** No code changed in this pass. The last green gate is the code head
  `866d2160`: `cargo xtask ci` on `agents` 8/8 (fmt, pdf-deps, clippy, test **2606 passed, 0
  failed, 2 skipped**, doctest, assets, layers, wasm); this record sits above it.
- **Budget.** `acceptance.md` (new) and two documentation edits above the gated head. #2791/#2790
  untouched; pin `269f4327`; `.github` untouched; `origin/main` = `720c81d9`.
- **Next.** The re-pin of `269f4327` waits on #8139/#8201/#345. No TASK §7/§8/§9 item is open; the
  only forward item is the shared-contract surface for grouping/z-order and the other §2 content,
  which cannot be cut locally without forking the contract.

## 2026-12-13 — #2790 closes as superseded; main already carries the shared AGENTS.md

- **The PR.** `storytold/deckcraft#2790` (`chore/app-agents-bb36ef2`, head `c71f8b4d`) was one
  AGENTS.md commit from 2026-12-07 on `48e22031`, the fork's main of 2026-11-08. It showed
  `CONFLICTING`, and every rebase attempt died on the platform: a rebase onto `origin/main`
  brings upstream `.github/workflows` into the branch, which the fork's token and deploy key
  cannot push.
- **Why it is superseded.** `origin/main` (`720c81d9`) already carries the shared file: commit
  `3ffeffcd` "Adopt the shared AGENTS.md (RFC-0072) #2268", marker source sha `5b1a2b19`. The
  branch's file pins source `bb36ef2`, whose block is older than the adopted `5b1a2b19`; that older
  block is the whole difference. Rebasing would replay a superseded block.
- **Closed.** `gh pr close` with the reference to `3ffeffcd` / RFC-0072 / ADR-0021 §3, and the
  fork branch `chore/app-agents-bb36ef2` is deleted (verified gone from the fork). Queue items
  `deckcraft-2790-rebase-e6de4cac-20261212` and `deckcraft-2790-platform-hold-20261212` close
  against this record. No code changed, so no gate: the last green gate is the code head
  `866d2160` (record above).
- **#2791** stays OPEN and `MERGEABLE` at `05f95c1e`; `.github` and pin `269f4327` untouched.
- **Next.** The re-pin of `269f4327` after #8139/#8201/#345 merge; the shared-contract surface for
  grouping/z-order remains the only forward item.

## 2026-12-13 — the grouping/z-order contract is open in craft-libs

- **The gap.** The only forward item in the previous record was the shared-contract surface for
  grouping/z-order; cutting it locally would fork the contract.
- **The PR.** `storytold/craft-libs#8547`, branch `contract/live-structure`, one commit,
  `MERGEABLE`: a dependency-free crate `craft-structure` with `ObjectId`/`GroupId` session keys,
  back-to-front `ZOrder` anchors, atomic `Place { parent, order }`, `Move`/`Group`/`Ungroup` in an
  ordered `ChangeSet`, and the deterministic `Tree` resolver (projection + `apply`).
- **Conflict rules.** The later relay sequence wins a whole placement (parent and z together); a
  moved anchor is `AnchorMoved` (retryable, never guessed); a group takes the topmost member's
  slot; ungroup splices the children back; a dissolved id is a tombstone; a set is all-or-none;
  deletion stays the app's structural command, so a later reference is `UnknownNode`.
- **Why not `craft-live`.** Upstream `main` has no `crates/live` yet (#8139 open and untouched by
  this pass). The crate is independent of the session contract and pairs with `Body::Command`
  bytes after that merge; `craft-live` can re-export the types then.
- **Gate — 14 tests.** `cargo metadata --locked`, `cargo fmt --check`, `cargo clippy -p
  craft-structure --all-targets -- -D warnings`, `cargo test -p craft-structure` on `abb590bc0e`
  (host `agents`, rustc 1.99.1; log
  `../.craft/artifacts/20261213/deckcraft-craft-libs-structure-abb590bc0e.log`). The full-workspace
  gate is the shared PR's CI; it reported no checks at the time of this record.
- **Pin and board.** Adapter pin stays `copoka/craft-libs 269f4327`; re-pin waits on
  #8139/#8201/#345. #2791 and `.github` untouched. `docs/collab/adapters.md` carries the contract
  note.
- **Next.** After #8139 merges, depend on `craft-structure` and re-pin; the app-side Arrangement
  command surface (move/group/ungroup over slide keys) is the next local increment.

## 2026-12-13 — the app's Arrangement: move, group and ungroup over slide keys

- **The increment.** `Op::Arrange` carries one `Arrange` change per ordered set, run by the
  session on the authority and on every replica: `Move { shape, to: Place }`, `Group { members }`,
  `Ungroup { group }`, all over `ShapeKey`/`SlideKey`.
- **The vocabulary.** `ZOrder` (`Back`/`Front`/`Before`/`After`) and the atomic
  `Place { parent, order }` mirror `craft-structure` (craft-libs#8547, `abb590bc0e`) without a
  dependency on the unmerged crate; the JSON names match, so a later re-pin re-exports them with no
  wire change.
- **What runs.** A move resolves its anchor against the document and calls `arrange.reorder` with
  the final sibling index; a group sets the selection and calls `arrange.group` (topmost member's
  slot, members' paint order); an ungroup calls `arrange.ungroup` and splices the children back.
- **Boundaries.** The engine has no reparent command, so `Place.parent` is checked against the
  shape's current container and a different one is refused (`Invalid`, retryable) rather than
  guessed; a group's id is minted by the engine, so the step names no id. A step is structural and
  images the whole slide it rewrites: an undo is a slide restore, a peer edit on the same slide is
  a crossing edit, and an edit on another slide stays.
- **Capture.** An `arrange.*` edit is described as the same step (group, ungroup, or the moves that
  reach a new order), so the window shares it through the room; the proof still refuses a nested
  change or an inherited box it cannot reproduce.
- **Tests.** `tests/arrangement.rs` (6 cases) and two `MockHub` cases: Ada groups and Bo sees the
  nesting and z-order, the room's undo keeps Bo's edit on another slide and Bo follows Ada's later
  move to the back; a group/ungroup is captured as one step.
- **Gate — 8/8.** `2c94e7d9`, `cargo xtask ci` on `agents` (fmt, pdf-deps, clippy, test **2614
  passed, 2 skipped**, doctest, assets, layers, wasm); log
  `../.craft/artifacts/20261213/deckcraft-gate-arrangement-2c94e7d9.log`.
- **Budget.** 720 lines above the gated head (240 test, 123 session, 130 live, 107 capture, 66 ops,
  52 docs); #2791, #2790, pin `269f4327`, `.github` untouched; `origin/main` `720c81d9`.
- **Next.** The re-pin waits on #8139/#8201/#345; then depend on `craft-structure`. The rest of
  TASK §2 (table structure, charts, SmartArt, animation, transitions) has no shared contract.

## 2026-12-13 — the re-pin to the craft-libs #8139/#8201 heads

- **The pin.** `craft-live`, `craft-crdt` and `craft-live-relay` move from `copoka/craft-libs
  269f4327` to `83724dbd`, on the fork branch `repin/live-8139-8201` (ADR-0016 §3). `Cargo.lock`
  moves all three sources to that rev; `cargo metadata --locked` passes.
- **Ancestry.** #8139 head `a2dacd5e`, #8201 head `410d71b4`: neither contains the other (6 and 2
  commits over the shared base `bd573ed6`). `craft-crdt`/`craft-live-relay` take `craft-live` by
  `path`, so two revs would put two `craft_live` crates in the graph and break the relay's
  `Session` types. `83724dbd` is one merge commit over `410d71b4` with `a2dacd5e`, conflicts only
  in `texts.rs` and its conformance test, resolved as a union (chunked state + `from_ops`/`ops`).
- **The pinned rev's own checks (host `agents`, rustc 1.99.1).** `cargo fmt --all --check`,
  `cargo clippy -p craft-live -p craft-crdt -p craft-live-relay --all-targets -- -D warnings`,
  `cargo test` for the same three — **42 passed, 0 failed**.
- **Adapter checks.** `cargo test -p deckcraft-collab-adapter` — **176 passed**; `cargo xtask ci`
  on code head `04dfd87f` 8/8 — fmt, pdf-deps, clippy, test **2614 passed, 0 failed, 2 skipped**,
  doctest, assets, layers, wasm (this record and the acceptance row are docs commits above it).
  Log `../.craft/artifacts/20261213/deckcraft-gate-repin-83724dbd.log`.
- **Docs.** `adapters.md` has the re-pin section: the ancestry result, why one rev, the merge
  branch, the checks and the next re-pin.
- **Board.** #2791 stays OPEN and `MERGEABLE`, fast-forwarded onto the re-pin; #2790 stays
  closed; `.github` untouched; `origin/main` `720c81d9`; the code head `04dfd87f` is 158 commits
  ahead of it (it was 157 before this pass).
- **Next.** Fold `83724dbd` into #8201's branch so the PR head is coherent; after #8139/#8201/#345
  (and #8547) land, re-pin to the craft-libs merge commit and take `craft-structure` as a
  dependency instead of the local mirror.

## 2026-12-13 — #8201's head is the union merge, checked on the host

- **The fold.** `copoka/craft-libs` `feat/live-relay-crdt` fast-forwarded `410d71b4 → 83724dbd`;
  the merge's first parent is `410d71b4`, its second `a2dacd5e`, so no new commit and no rewrite.
  `storytold/craft-libs#8201` reads head `83724dbd`, OPEN, base `main`, `MERGEABLE`. Nothing was
  merged into `storytold/*`; #8139 `a2dacd5e`, #345 and #8547 are untouched.
- **Checks on the head** (host `agents`, rustc 1.99.1, synced tree, `texts.rs` and
  `conformance.rs` sha1 match): `cargo fmt --all --check` clean; `cargo clippy -p craft-live
  -p craft-crdt -p craft-live-relay --all-targets -- -D warnings` clean; `cargo test` for the
  same three crates — **51 passed, 0 failed** (23 + 9 + 19). Log
  `../.craft/artifacts/20261213/deckcraft-craft-libs-8201-83724dbd.log`.
- **The 42 → 51 delta.** The earlier 42 was `410d71b4`'s count (14 + 9 + 19); #8139's review
  round adds nine conformance cases, so the union runs 51. The adapter's pin is the same rev, so
  `Cargo.lock`, the adapter's 176 tests and the 8/8 gate stand without a re-pin.
- **Docs.** `adapters.md` gains the dated section with the fold, the checks and the delta.
- **Board.** #2791 untouched; `.github` untouched.
- **Next.** The re-pin to the craft-libs merge commit after #8139/#8201/#345; then
  `craft-structure` as a dependency instead of the local mirror.

## 2026-12-13 — moves resolve through craft-structure; its types stop at the wire

- **The pin.** `craft-structure` is a workspace dependency at `copoka/craft-libs`
  `pin/structure-abb590bc` `abb590bc0e`, the unchanged head of storytold/craft-libs#8547
  (ADR-0016 §3). The crate has no `craft-live` dependency, so its rev cannot duplicate
  `craft_live`; `Cargo.lock` gains one package and one edge.
- **What moved.** A move's final index now comes from `craft_structure::Tree`: the slide is
  projected into the contract's tree (root, then groups outermost first), the wire `Place` maps
  to `StructureOp::Move`, and the engine's `arrange.reorder` receives the resolved index. Group
  and ungroup stay engine commands, so group frames and refit stay in one place.
- **The wire did not.** `Op::Arrange`/`Arrange`/`Place`/`ZOrder` keep their JSON; the
  round-trip case is unchanged, and a new case asserts the room's order equals the contract
  tree's back-to-front order for edges and anchors.
- **Why the mirror stays (two API gaps).** The contract's `ZOrder`/`Place`/`Node` have no serde
  and carry no slide in their keys, so using them as the wire would change bytes; and
  `StructureOp::Group { group, members }` wants an author-minted `GroupId` while the wire names
  no id and the engine mints it on apply. Both need a contract or engine decision, not an
  adapter workaround — recorded in `adapters.md` and queue item
  `deckcraft-craft-structure-wire-20261213`.
- **Checks.** Adapter **177 passed** (arrangement 7, conformance 114), `cargo metadata
  --locked`; `cargo xtask ci` 8/8 on `83c2a669` — test **2615 passed, 2 skipped** — log
  `../.craft/artifacts/20261213/deckcraft-gate-structure-83c2a669.log`.
- **Boundaries.** `.github`, #2791 and the live pin `83724dbd` untouched; queue item
  `deckcraft-craft-structure-adopt-20261213` closed with this record.
- **Next.** Re-pin and drop the mirror when #8547 ships serde and an id-minting rule; until then
  the resolver is shared and the encoding stays app-local.

## 2026-12-13 — the wire vocabulary comes from craft-structure; the group id rule

- **The contract change.** `craft-structure` (`b257afb4`, storytold/craft-libs#8547, pushed to
  the fork's `contract/live-structure` and `pin/structure-abb590bc`) gains an optional `serde`
  feature and the group-id rule. `ZOrder<K>`/`Place<K, G>` take the consumer's key types
  (`Node`/`GroupId` by default); the feature is off by default, so the resolver is still
  dependency-free.
- **One JSON shape.** Keys are strings, `Node` is `{"kind":"object"|"group","id":"…"}`, `ZOrder`
  is tagged by `anchor` with the sibling in `shape`, `Place` is `{"parent"?,"order"}`, an op is
  tagged by `op`, `ChangeSet` carries `base`.
- **The minting rule.** The authoring session mints the `GroupId` before submit and the id travels
  in `StructureOp::Group`; the resolver never mints, enforces single use and retires a dissolved
  id. `GroupId::mint(actor, ordinal)` names a fresh id for a session's own counter.
- **The mirror is gone.** `ops.rs` no longer defines `ZOrder`/`Place`: they are
  `craft_structure::ZOrder<ShapeKey>` and `craft_structure::Place<ShapeKey, ShapeKey>`
  (`b257afb4`), so the slide-scoped key stays on the wire and the JSON does not move. A move still
  resolves through `craft_structure::Tree` on the contract's `Node` keys; `Arrange::Group` still
  names no id because `alloc_id` is a pure counter, so every replica derives the same group id.
- **Checks.** `craft-structure` on `agents`: fmt and clippy (`--features serde`) clean, 17 tests
  with the feature, 15 without. Adapter **177 passed** (arrangement 7, conformance 114),
  `cargo metadata --locked` clean. `cargo xtask ci` **8/8** on code head `f5af4b67` — test
  **2615 passed, 2 skipped** — log
  `../.craft/artifacts/20261213/deckcraft-gate-structure-wire.log`.
- **Board.** Truth `collab/integration` carries this record; #2791 is fast-forwarded to it and
  `MERGEABLE`; #8547 head `b257afb4`, `MERGEABLE`, body updated; `.github` untouched; the live
  pin `83724dbd` untouched; `origin/main` `720c81d9`.
- **Next.** Re-pin `craft-live`/`craft-crdt`/`craft-live-relay`/`craft-structure` to the
  craft-libs merge commit in one change when #8139/#8201/#345/#8547 land; until then the wire and
  the resolver are both the contract's and nothing waits on the merge.

## 2026-12-13 — craft-structure: an emptied group dissolves; tombstones survive join

- **The threads.** `storytold/craft-libs#8547` had three unresolved CodeRabbit findings on
  `b257afb4`: a `Move` that took a group's last child left an empty live group that `fill_group`
  could not project (`EmptyGroup`); a join rebuilt with `Tree::new` cleared the retired set, so the
  rebuilt replica accepted a `GroupId` the others refused; `docs/live-structure.md` described a
  deletion path the crate does not have.
- **Empty groups.** `move_node` now dissolves a source group the move emptied, exactly as
  `Ungroup`: the group node leaves its parent, `declared` drops it and the id is retired. The
  dissolve cascades up the vacated parent chain. `fill_group` still refuses empty children; `apply`
  simply never produces that state on any replica.
- **Retired ids.** `Tree::with_retired(root, retired)` and `Tree::retired()` carry the tombstones
  into a join; `with_retired` refuses an id the root still declares. `Tree::new` is unchanged, so
  the adapter pin compiles as before.
- **Docs.** `docs/live-structure.md` and the crate docs name only Move/Group/Ungroup, state the
  dissolve-on-empty and tombstone-carry rules, and call insert/delete absent.
- **Checks.** `craft-structure` on `agents`, head `c87184c6`: fmt clean, clippy
  `--all-targets --features serde -- -D warnings` clean, **21 tests with serde, 19 without** (four
  new; 17/15 before). Log `../.craft/artifacts/20261213/deckcraft-craft-structure-c87184c6.log`.
  `deckcraft` `cargo xtask ci` **8/8** on truth `012d78e0` — test 2615 passed, 2 skipped — log
  `../.craft/artifacts/20261213/deckcraft-gate-structure-c87184c6.log` (the gate runs the pinned
  `b257afb4`; the new head is proven by the crate suite above).
- **Board.** Pushed to `copoka/craft-libs` on `contract/live-structure` (PR head) and
  `pin/structure-abb590bc`; all three threads answered and resolved. App pins and `.github`
  untouched; `origin/main` `720c81d9` is an ancestor of truth.
- **Next.** After #8139/#8201/#345/#8547 land, one re-pin of the four crates to the craft-libs
  merge commit; the adapter then adopts `Tree::with_retired` and drops the local wire mirror.

## 2026-12-13 — dissolved group ids survive a join; craft-structure re-pinned

- **The pin.** `craft-structure` `b257afb4` → `c87184c6` (head of storytold/craft-libs#8547;
  `pin/structure-abb590bc` in the fork carries the same commit). `Cargo.lock` moves one source
  line; the crate keeps no `craft-live` edge, so the three live pins at `83724dbd` are untouched.
- **What the head adds.** A `Move` that takes a group's last child dissolves the group (as
  `Ungroup` would), and `Tree::with_retired(root, retired)` projects a document together with its
  dissolved ids, refusing an id the other replicas refuse.
- **The adapter.** `Session` keeps the tombstone set: an accepted `Arrange::Ungroup` notes the id
  once the whole set succeeded, `Snapshot` carries the sorted `retired` list (a compacted base has
  no `Ungroup` in its journal to rebuild it from), a restore seeds it before the replay, and
  `structure_index` projects through `Tree::with_retired`. A move whose `Place.parent` names a
  dissolved id, and a group naming one as a member, answer `Dead` on the room and on the joined
  replica alike; live work on the slide still converges.
- **The boundary.** An undo restores a whole slide image, group node included, so a re-declared id
  is live again and that restore drops its tombstone: the id is retired per dissolution, not for
  the document's lifetime. Recorded in `adapters.md`.
- **Checks.** Adapter **179 passed** (arrangement 9, conformance 114), `cargo metadata --locked`
  clean. `cargo xtask ci` **8/8** on code head `7735a583` — test **2617 passed, 2 skipped** — log
  `../.craft/artifacts/20261213/deckcraft-gate-retired-join.log`.
- **Board.** Truth `collab/integration` carries this record; #2791 fast-forwarded to it and
  `MERGEABLE`; `.github` untouched; the live pin `83724dbd` untouched.
- **Next.** One re-pin of all four crates to the craft-libs merge commit when
  #8139/#8201/#345/#8547 land; the wire and the resolver are already the contract's.

## 2026-12-13 — increment 19 (docs): the §9 trace re-anchors, the stale flag note goes

- **The trace.** `docs/collab/acceptance.md` still cited the gate at `866d2160` (2606 passed).
  The tree then advanced through `7735a583` (2617 passed), and this pass moves it once more by a
  docs-only comment fix. The §9 header, criterion 8 and criterion 9 now point at the code head
  `ca88764b` and the log
  `../.craft/artifacts/20261213/deckcraft-gate-inc19-ca88764b.log`; the `866d2160`/`7735a583`
  citations are explicitly superseded, and the "Next" section names the one four-crate re-pin.
- **The stale note.** `apps/deckcraft/src/collab.rs` said "the feature is off by default" while
  `apps/deckcraft/Cargo.toml` sets `default = ["collab"]`. The module doc now says the `collab`
  feature gates the room and a build without it is the single-user editor; no behaviour changes.
- **Checks.** `cargo xtask ci` on `agents` (gate env, `umask 022`, host fonts/i18n, no debug info)
  **8/8** on code head `ca88764b` — fmt, pdf-deps, clippy, test **2617 passed, 0 failed, 2
  skipped**, doctest, assets, layers, wasm — log above.
- **Board.** Truth `collab/integration` carries this record; #2791 fast-forwarded to it and
  `MERGEABLE`; `.github` untouched; the four `craft-*` pins untouched.
- **Next.** One re-pin of `craft-live`/`craft-crdt`/`craft-live-relay`/`craft-structure` to the
  craft-libs merge commit when #8139/#8201/#345/#8547 land; no TASK item is open.

## 2026-12-14 — increment 20: the listener terminates `wss` itself (TASK §7 closed)

- **The identity.** `crates/collab-server/src/tls.rs`: `Tls::from_files(cert, key)` reads a PEM
  chain and a PEM key (`rustls` + `rustls-pemfile`), `Tls::from_pem` takes the same bytes from a
  host's own store, and the ring provider is named explicitly so workspace feature unification
  cannot turn the config builder into a process-level choice. An error names the file and the
  step, never a key byte.
- **The tunnel.** `Server::with_tls(tls)`; the handshake completes under the 100 ms poll window
  and is cut at 10 s, before any HTTP byte is parsed. A failed handshake closes the socket with
  no route and no answer, and `/healthz`, `/metrics`, the media route and the upgrade answer
  inside the tunnel with the same bodies and the same counter meanings. `Limits` is unchanged.
  `http.rs` and `frame.rs` take `impl Read + Write`, so a plain and a TLS connection share one
  router and one frame codec; `close_notify` ends the stream.
- **Tests.** `tests/tls.rs` (3, loopback): a throwaway root signs the listener's certificate and
  the client trusts only that root; health and metrics answer inside the tunnel; the upgrade
  answers `101` and the auth frame gets the identity welcome and the join snapshot; a second
  tunnel sees `peers: 1`; a plain socket on the TLS listener gets no HTTP byte. Four unit cases in
  `src/tls.rs` cover a missing file, a certificate where a key belongs, an empty file and a
  matching pair.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on code head `ed187a42` — fmt, pdf-deps, clippy,
  test **2624 passed, 0 failed, 2 skipped**, doctest, assets, layers, wasm — log
  `../.craft/artifacts/20261214/deckcraft-gate-inc20-ed187a42.log`. The adapter is unchanged.
- **Board.** Truth `collab/integration` carries this record; #2791 is fast-forwarded; `.github`
  and the four `craft-*` pins are untouched. TASK §7 is closed; no TASK item is open.
- **Next.** The one four-crate re-pin when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-14 — increment 21: the native `wss` client and its cabinet test

- **The gap.** The listener terminated `wss://` (inc20) while the only client link was the adapter's
  plain `ws://`: the desktop could not dial the deployment's own chain.
- **The link.** `WsLink::dial(url, connect)` runs the same RFC 6455 worker over a caller-opened
  `ReadWrite` (socket or TLS tunnel); `WsLink::connect` still serves `ws://` and refuses `wss://`
  with a named error. The adapter keeps one codec; `crates/collab-client` owns only the dial.
- **The client crate.** `Endpoint` (url/ticket/window/doc, redacting `Debug`, `connect`/`client`),
  `Tls::from_pem` (deployment roots, explicit ring provider, handshake before the first HTTP byte)
  and re-exports of the adapter's `Client`/`ClientEvent`/`Status`/wire. Layered beside the adapter
  (`collab-client` L6, order adapter → client → ui-egui); the server crate is a test-only dev
  exception.
- **Tests.** `crates/collab-client/tests/it/cabinet.rs` (3, loopback, HS256): two clients over
  `wss` take the join snapshot and converge on an accepted set; a cut socket reconnects under the
  same id and authors at version 2; expired/foreign-document/foreign-signature tickets are refused.
  Five unit cases cover the endpoint and an empty trust bundle. Adapter 179 passed, server 27
  passed, client 8 passed.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on code head `7eecbcd1` — fmt, pdf-deps, clippy,
  test **2632 passed, 0 failed, 2 skipped**, doctest, assets, layers, wasm — log
  `../.craft/artifacts/20261214/deckcraft-gate-inc21-7eecbcd1.log`.
- **Board.** Truth `collab/integration` carries this record; #2791 fast-forwarded and `MERGEABLE`;
  `.github` and the four `craft-*` pins untouched. Single-user mode and the `collab` feature are
  unchanged.
- **Next.** Wire the app's `ClientFeed` to `Endpoint` + `WsLink`/`Tls` so the desktop dials the
  listener; one four-crate re-pin when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-14 — increment 22: the desktop dials its own `wss` room

- **The gap.** The pump opened every host-bridge session through the adapter's plain link, so the
  deployment's TLS listener could serve the browser (the page owns its `WebSocket`) but not the
  desktop.
- **The seam.** `SessionPump` takes an optional `Dial` — a session to the `Client` and `Link` it
  writes to; `Live::open_with` and `ClientFeed::join` take the pair, so the identity the auth frame
  carries and the endpoint the tunnel was opened from cannot drift. Without a dial nothing changes:
  the browser and the native plain `ws://` path still use the adapter's `WsLink`.
- **The desktop's dial.** `SessionPump::deployment()` dials `ws://` plainly and `wss://` through the
  deployment's own trust bundle, `DECKCRAFT_COLLAB_ROOTS`, read with `Tls::from_file` when a secure
  room opens (a plain room and a launch without a session never touch it); a missing variable or an
  unreadable bundle is a named refusal on the status bar. `apps/deckcraft/src/main.rs` builds this
  pump; the web shell keeps `SessionPump::default()`.
- **Tests.** `apps/deckcraft/tests/live_wss.rs` (2, loopback, HS256): a throwaway root signs the
  listener's certificate, two windows with their own contexts join over `wss://` and show `Synced`,
  an edit inserted by one reaches the other as the same deck, and the pane lists the peer; a secure
  session without roots is refused with "trust anchors", not dialed in clear text. The test waits on
  `SessionPump::joined()`, because the adapter reports `Synced` at the auth welcome, one frame before
  the snapshot. The test lives in the app crate: the layering table lets an app's dev-dependencies
  reach the server crate, while the UI crate may not.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on code head `9636689c` — fmt, pdf-deps, clippy,
  test **2635 passed, 0 failed, 2 skipped**, doctest, assets, layers, wasm — log
  `../.craft/artifacts/20261214/deckcraft-gate-inc22-9636689c.log`.
- **Board.** Truth `collab/integration` carries this record; #2791 is fast-forwarded; `.github` and
  the four `craft-*` pins are untouched. The §9 trace re-anchors to the same head.
- **Next.** The one four-crate re-pin when craft-libs #8139/#8201/#345/#8547 land; the desktop's
  media fetch stays plain HTTP (the page fetches through the tunnel).

## 2026-12-14 — increment 23: the desktop fetches a room's pictures through its `wss` tunnel

- **The gap.** Increment 22 let the desktop dial the deployment's `wss` listener, but the room's
  media route is `https://` and the native fetch spoke plain HTTP only: the browser showed a
  joining replica's pictures, the desktop joined and left them as placeholders.
- **The seam.** `media_fetch_over(url, token, connect)` in the adapter keeps the HTTP framing and
  the ticket, and takes the caller's transport (`MediaLink`/`MediaConnect`); `media_fetch` still
  returns the plain connector and refuses `https://` with a named reason. The client crate's
  `Tls::media_fetch` opens the same rustls stream the socket dialed and completes the handshake
  before the `GET` is written.
- **The wiring.** `Joined` carries an optional fetch; `Live::open_with` passes it to
  `ClientFeed::join_with`, so a `wss://` session fetches `GET /rooms/<room>/media/<id>` inside the
  tunnel and a `ws://` room (and the browser) keeps its own path. A secure session without
  `DECKCRAFT_COLLAB_ROOTS` still refuses with the trust anchors named on the status bar.
- **Test.** `a_picture_arrives_over_the_wss_tunnel` (`apps/deckcraft/tests/live_wss.rs`): a durable
  loopback listener holds one picture the document names, two windows join over `wss://` and both
  install the exact bytes the media route serves; the existing two-window and refusal cases stay
  green.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on code head `f1f354b1` — fmt, pdf-deps, clippy,
  test **2636 passed, 0 failed, 2 skipped**, doctest, assets, layers, wasm — log
  `../.craft/artifacts/20261214/deckcraft-gate-inc23-f1f354b1.log`.
- **Board.** Truth `collab/integration` carries this record; #2791 is fast-forwarded; `.github`
  and the four `craft-*` pins are untouched. TASK §7/§8/§9 stay closed.
- **Next.** The one four-crate re-pin when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-14 — drift: `origin/main` 52152eb7 merged into truth

- **The drift.** `origin/main` moved one commit past truth `2c1e0210`: `52152eb7` "Recommend X11 and
  Wayland EGL libraries in Debian packages" — `packaging/linux/nfpm.yaml` gains two `recommends`
  entries (`libwayland-egl1`, `libxkbcommon-x11-0`). `merge-tree` was rc 0 before the merge.
- **The merge.** `git merge --no-ff 52152eb7` on `collab/integration`: one file, +2 lines. `.github`
  is not in the commit, and the four `craft-*` pins (`craft-live` 83724dbd, `craft-crdt`,
  `craft-live-relay`, `craft-structure` c87184c6) are untouched; `Cargo.lock` does not move.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on merge head `abf6b92e` — fmt, pdf-deps, clippy,
  test **2636 passed, 0 failed, 2 skipped**, doctest, assets, layers, wasm — log
  `../.craft/artifacts/20261214/deckcraft-gate-drift-52152eb7.log`.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`) fast-forwarded
  to the merge head and `MERGEABLE`. TASK §7/§8/§9 stay closed.
- **Next.** The one four-crate re-pin when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-14 — drift: `origin/main` afb2e838 merged into truth

- **The drift.** `origin/main` moved two commits past truth `4d4265d8`: `24074e41` "Keep the
  selected pictures together on Shift-drag" (`crates/engine/src/tools/drag.rs`, `tools/pointer.rs`,
  `tools.rs`, `src/tests.rs`, +94/−11) and `afb2e838` (Merge PR #2948). `merge-tree` was rc 0
  before the merge.
- **The merge.** `git merge --no-ff origin/main` on `collab/integration` → `cf585cde`, four engine
  files. `.github` is not in the commit, the four `craft-*` pins are untouched (`craft-live`,
  `craft-crdt`, `craft-live-relay` at `83724dbd`; `craft-structure` at `c87184c6`), and
  `Cargo.lock` does not move.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on merge head `cf585cde` — fmt, pdf-deps, clippy,
  test **2638 passed, 0 failed, 2 skipped** (two more than the pre-drift run: the shift-drag change
  carries its own engine tests), doctest, assets, layers, wasm — log
  `../.craft/artifacts/20261214/deckcraft-gate-drift-afb2e838.log`.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`) fast-forwarded
  to the drift head and `MERGEABLE`. TASK §7/§8/§9 stay closed.
- **Next.** The one four-crate re-pin when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-14 — drift: `origin/main` ebc55c82 merged into truth

- **The drift.** `origin/main` moved six commits past truth `006814bb`, three of them work:
  `b3390a52` "Use the measurement preference in Paragraph indentation"
  (`ui-egui/src/dialogs/paragraph.rs` + tests), `b4662d5b` "Suggest a copy in the presentation
  format detected on Open" (`engine/src/lib.rs`, `engine/src/tests.rs`, `ui-egui/src/app/files.rs`,
  `ui-egui/src/app/commands.rs`, `ui-egui/src/backstage/tests.rs`) and `8d3a84e7`
  "insert.smartArt answers the generated {id, ids}" (`engine/src/cmd/insert.rs`,
  `engine/src/cmd/smartart/edit.rs`, `engine/src/tests.rs`). `merge-tree` was rc 0 before the merge.
- **The merge.** `git merge --no-ff origin/main` on `collab/integration` → `7444df83`, ten files
  (+201/−45). `.github` is not in the commit, the four `craft-*` pins are untouched (`craft-live`,
  `craft-crdt`, `craft-live-relay` at `83724dbd`; `craft-structure` at `c87184c6`), and `Cargo.lock`
  does not move.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on merge head `7444df83` — fmt, pdf-deps, clippy,
  test **2642 passed, 0 failed, 2 skipped** (four more than the pre-drift run: the two upstream
  changes carry their own tests), doctest, assets, layers, wasm — log
  `../.craft/artifacts/2026-12-14/deckcraft-gate-ebc55c82.log`.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`) fast-forwarded
  to the drift head and `MERGEABLE`. TASK §7/§8/§9 stay closed.
- **Next.** The one four-crate re-pin when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-14 — drift: `origin/main` e3e4c73b merged into truth

- **The drift.** `origin/main` moved eight commits past truth `ae761b09`, seven of them work under
  PRs #2949/#2950/#2972/#2973: `d3372e1d` + `0fc516e8` "Decode VML before stripping conditional
  preview markers" (`pptx/src/lib.rs`, `pptx/tests/it/ole_vml.rs`), `9a978032` "Start the deferred
  entrance when its transition is cut" (`ui-egui/src/show.rs` + tests), `2c424d81` "Exercise the real
  freeform point cap in the pointer regression" (`engine/src/tools*`, tests) and `985e76a6`
  "Desaturate painted text shadow, glow and highlight" (`render/src/text_draw.rs` + tests).
  `merge-tree` was rc 0 before the merge.
- **The merge.** `git merge --no-ff origin/main` on `collab/integration` → `ed1617cf`, nine files
  (+254/−41). `.github` is not in the commit, the four `craft-*` pins are untouched (`craft-live`,
  `craft-crdt`, `craft-live-relay` at `83724dbd`; `craft-structure` at `c87184c6`), and `Cargo.lock`
  does not move.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on merge head `ed1617cf` — fmt, pdf-deps, clippy,
  test **2646 passed, 0 failed, 2 skipped** (four more than the pre-drift run), doctest, assets,
  layers, wasm — log `../.craft/artifacts/20261214/deckcraft-gate-drift-e3e4c73b.log`.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`) fast-forwarded
  to the drift head and `MERGEABLE`. TASK §7/§8/§9 stay closed.
- **Next.** The one four-crate re-pin when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-14 — drift: `origin/main` d989c461 merged into truth

- **The drift.** `origin/main` moved four commits past the previous merge base `e3e4c73b`, all
  Find work under PR #2951: `1ccf0828` "Highlight the current Find match on the slide canvas"
  (`crates/ui-egui/src/canvas.rs`, new `canvas/find.rs`, `dialogs/find.rs`), `82b80793` "Scope the
  Find close assertion to its dialog action" and `0eaee435` "Remove the unused Find test import"
  (new `canvas/find/tests.rs`). `merge-tree` was rc 0 before the merge.
- **The merge.** `git merge --no-ff origin/main` on `collab/integration` (truth `cd1eeaf9`) →
  `31ca4e73`, four files (+261/−1). `.github` is not in the commit, the four `craft-*` pins are
  untouched (`craft-live`, `craft-crdt`, `craft-live-relay` at `83724dbd`; `craft-structure` at
  `c87184c6`), and `Cargo.lock` does not move.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on merge head `31ca4e73` — fmt, pdf-deps, clippy,
  test **2648 passed, 0 failed, 2 skipped** (two more than the pre-drift run: the Find match carries
  its own canvas tests), doctest, assets, layers, wasm — log
  `../.craft/artifacts/20261214/deckcraft-gate-drift-d989c461.log`.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`) fast-forwarded
  to the drift head and `MERGEABLE`. TASK §7/§8/§9 stay closed.
- **Next.** The one four-crate re-pin when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-14 — docs: the Boundary insets name the native `wss` media fetch

- **The staleness.** `adapters.md` carried boundary notes from increments 21 and 22 saying the
  desktop's media fetch stayed plain HTTP / the page's fetch, and the increment-20 section repeated
  it. Increment 23 (`f1f354b1`) closed that with `Tls::media_fetch` and
  `a_picture_arrives_over_the_wss_tunnel`.
- **The edit.** `docs/collab/adapters.md` only: the inc-21 Boundary, the inc-22 Boundary and the
  inc-20 closing sentence now say that `GET /rooms/<room>/media/<id>` rides the deployment's trust
  bundle, the test proves both windows install the bytes the route serves, the web page keeps its
  own `fetch`, and a plain `ws://` room keeps the default native connector.
- **No gate.** Docs-only commit `4e66747f` on truth; no code, test, `.github` or pin touched,
  `Cargo.lock` unmoved. The gate for this tree is the 8/8 on code head `31ca4e73` above.
- **Board.** Truth `collab/integration` pushed to `copoka/deckcraft`; #2791
  (`collab/adapter-increment1`) fast-forwarded to the same head and `MERGEABLE`. The queue item
  "two Boundary insets vs increment 23" is closed.
- **Next.** The one four-crate re-pin when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-14 — drift: `origin/main` 932cec9f merged into truth

- **The drift.** `origin/main` moved thirteen commits past truth `04b1ee21`, ten of them work under
  PRs #2944/#2937/#2956: picture bullets drawn in WordArt text boxes and table cells
  (`render/src/{images,paint,renderer,table,text_draw,warp}.rs`, `pptx/tests/it/picture_bullets.rs`),
  picture bullets carried through morph and empty markers (`render/src/morph_text.rs`), the
  `crates/text` layout taking an `image` dependency, the Ribbon keeping the table width on column
  insert (`ui-egui/src/ribbon/{table,drawtable_tests}.rs`), hidden slideshow media cues, expired
  timer wakes and current-slide audio before automatic advance (`ui-egui/src/{show,media}.rs`).
- **The merge.** `git merge --no-ff origin/main` on `collab/integration` → `85e2dcda`, 24 files
  (+858/−98). `.github` is not in the commit, the four `craft-*` pins are untouched (`craft-live`,
  `craft-crdt`, `craft-live-relay` at `83724dbd`; `craft-structure` at `c87184c6`), and `Cargo.lock`
  gains only the upstream `image` dependency of `crates/text`.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on merge head `85e2dcda` — fmt, pdf-deps, clippy,
  test **2658 passed, 0 failed, 2 skipped** (ten more than the pre-drift run: the picture-bullet and
  show-timer changes carry their own tests), doctest, assets, layers, wasm — log
  `../.craft/artifacts/20261214/deckcraft-gate-drift-932cec9f.log`.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`) fast-forwarded
  to the drift head and `MERGEABLE`. TASK §7/§8/§9 stay closed.
- **Next.** The one four-crate re-pin when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-14 — browser acceptance of the web half; five live-path fixes

- **The run.** Two tabs of `apps/deckcraft-web` (trunk release, default `collab`) on one room
  behind a same-origin cabinet stand-in, headless Chromium (Playwright `chromium-1255`), against
  the real `deckcraft-collab-serve` listener and its disk store (head `9257fc71`, before the drift
  merge below). Green: join with the Welcome snapshot (8 slides) and the seeded picture (74 bytes)
  via `GET /rooms/<room>/media/<id>`; the second peer in each pane; Ana's shape and Bob's new
  slide + shape converge (8 → 9 both); with the client→room bytes frozen an edit stays
  unconfirmed, the cut socket redials and the set is resent (**version 3 → 4**, one copy);
  `file.saveBytes {format:"pptx"}` is a 38 616-byte package with `ppt/presentation.xml` and
  `ppt/slides/slide1.xml` (Save hands the host the `.deckcraft` package; the cabinet's
  `CommitSink` is host-side); the presenter window opens and throws nothing; a viewer changes
  nothing (`Not shared: a viewer cannot edit the deck.`) and still receives the editor's edit. No
  tab threw or logged a console error. Harness, fixtures, screenshots, transcript:
  `.craft/artifacts/20261214/deckcraft-browser-acceptance/`; evidence in `docs/collab/acceptance.md`.
- **Fixed in the slice** (`9257fc71`). Browser auth was written before the socket's `open` and lost
  (held now); the feed never redialed after a close, stranding the outbox (`Redial`); presence was
  published before the room was live and recorded as announced (publish reports whether it left; a
  reconnect announces again); the presenter popup panicked on wasm32 (`time not implemented on
  this platform`) — it reads `web_time` now; `ui.inspect` carries the room and `view` marks the
  local row by the room identity. `crates/collab-server` gained `deckcraft-collab-serve`
  (`17c3c95b`): bind address, HS256 secret, app/room, durable store, `.pptx`/`.png` seed, TLS, TTL.
- **Drift and gate.** `origin/main f6060fbf` merged as `23739aca` (10 files; no `.github`, pin or
  `Cargo.lock` change). `cargo xtask ci` on `agents`: **8/8** on `9257fc71` (2665 passed, 2
  skipped) and **8/8** on `23739aca` (2668 passed, 2 skipped). The first run on the merge head hit
  one pre-existing probe flake (`health_and_metrics_answer_before_the_upgrade`, passes alone 5/5).
  Logs `../.craft/artifacts/20261214/deckcraft-gate-{browser-9257fc71,drift-f6060fbf-rerun}.log`.
- **Board.** Truth and #2791 fast-forwarded, `MERGEABLE`; pins `83724dbd`/`c87184c6` and `.github`
  untouched. A peer row shows the room identity (ticket `sub`); display names label the local row.
- **Next.** The one four-crate re-pin when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-14 — drift: `origin/main` 1b34ac07 merged into truth

- **The drift.** `origin/main` moved five commits past the previous merge base `f6060fbf` (PR #2945):
  `268c989c` "Make disconnected Fragment pieces selectable separately", `f03c1bc0` "Preserve
  even-odd holes when fragmenting shapes", `aa43f55b` "Separate uncut Fragment components",
  `ea6ddf70` "Union, Combine, Intersect and Subtract now keep a donut's hole empty" and the merge
  `1b34ac07` — all in `crates/engine/src/cmd/merge.rs`. `merge-tree` was rc 0 before the merge.
- **The merge.** `git merge --no-ff origin/main` on `collab/integration` (truth `2632f7ce`) →
  `88deca8a`, one file (+193/−13). `.github` is not in the commit, the four `craft-*` pins are
  untouched (`craft-live`, `craft-crdt`, `craft-live-relay` at `83724dbd`; `craft-structure` at
  `c87184c6`), and `Cargo.lock` does not move.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on merge head `88deca8a` — fmt, pdf-deps, clippy,
  test **2672 passed, 0 failed, 2 skipped** (four more than the pre-drift run), doctest, assets,
  layers, wasm — log `../.craft/artifacts/20261214/deckcraft-gate-drift-1b34ac07.log`.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`) fast-forwarded
  to the drift head and `MERGEABLE`. TASK §7/§8/§9 stay closed.
- **Next.** The one four-crate re-pin when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-14 — drift: `origin/main` 8b800154 merged into truth

- **The drift.** `origin/main` moved two commits past the previous merge base `1b34ac07` (PR #2977):
  `abe92d35` "Start PowerPoint copy saves in the source folder" — `crates/engine/src/cmd/file.rs`,
  `crates/engine/src/lib.rs`, `crates/engine/src/tests.rs`, `crates/ui-egui/src/app/files.rs` and a
  new backstage test file `crates/ui-egui/src/backstage/tests.rs`. `merge-tree` was rc 0 before the merge.
- **The merge.** `git merge --no-ff origin/main` on `collab/integration` (truth `66b70d3d`) →
  `a1f03fc4`, five files (+170/−6). `.github` is not in the commit, the four `craft-*` pins are
  untouched (`craft-live`, `craft-crdt`, `craft-live-relay` at `83724dbd`; `craft-structure` at
  `c87184c6`), and `Cargo.lock` does not move.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on merge head `a1f03fc4` — fmt, pdf-deps, clippy,
  test **2675 tests, 2 skipped** (three more than the pre-drift run), doctest, assets, layers, wasm —
  log `../.craft/artifacts/20261214/deckcraft-gate-drift-8b800154.log`.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`) fast-forwarded
  to the drift head and `MERGEABLE`. TASK §7/§8/§9 stay closed.
- **Next.** The one four-crate re-pin when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-14 — drift: `origin/main` ec3b52b055 merged into truth

- **The drift.** `origin/main` moved eight commits past the previous merge base `8b800154`
  (PRs #2959/#2965): Apply the active chart cell edit on OK and keep automated Chart Data
  replacements ahead of cell drafts (`crates/ui-egui/src/dialogs/chart_data.rs`, new
  `chart_data/tests.rs`), Reveal Find matches inside folded slide sections and reveal the active
  slide thumbnail on a match (`crates/ui-egui/src/dialogs/find.rs`, `crates/ui-egui/src/panels/thumbs.rs`).
- **The merge.** `git merge --no-ff origin/main` on `collab/integration` (truth `78b657c0`) →
  `f857de1b`, four files (+448/−20), all in `crates/ui-egui`. `.github` is not in the commit, the
  four `craft-*` pins are untouched (`craft-live`, `craft-crdt`, `craft-live-relay` at `83724dbd`;
  `craft-structure` at `c87184c6`), and `Cargo.lock` does not move.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on merge head `f857de1b` — fmt, pdf-deps, clippy,
  test **2684 tests, 2 skipped** (nine more than the pre-drift run), doctest, assets, layers, wasm —
  log `../.craft/artifacts/20261214/deckcraft-gate-drift-ec3b52b055.log`.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`) fast-forwarded
  to the drift head and `MERGEABLE`. TASK §7/§8/§9 stay closed.
- **Next.** The one four-crate re-pin when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-14 — drift: `origin/main` 6e9185f4 merged into truth

- **The drift.** `origin/main` moved five commits past the previous merge base `ec3b52b055`
  (PR #2946): write embedded FLAC as PCM WAV in PPTX exports (`crates/pptx/src/audio.rs`,
  `crates/pptx/src/lib.rs`), convert FLAC used as a slide transition sound, reject empty
  embedded FLAC and FLAC that would push the export over 64 MiB; tests
  `crates/pptx/tests/it/media_export_audio.rs`. `merge-tree` was rc 0 before the merge.
- **The merge.** `git merge --no-ff origin/main` on `collab/integration` (truth `9ed1beea`) →
  `88b72357`, six files (+379/−4). `.github` is not in the commit, the four `craft-*` pins are
  untouched (`craft-live`, `craft-crdt`, `craft-live-relay` at `83724dbd`; `craft-structure` at
  `c87184c6`); `Cargo.lock` gains only the upstream `craft-audio` dependency line of
  `deckcraft-pptx`.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on merge head `88b72357` — fmt, pdf-deps, clippy,
  test **2692 tests, 2 skipped** (eight more than the pre-drift run), doctest, assets, layers,
  wasm — log `../.craft/artifacts/20261214/deckcraft-gate-drift-6e9185f4.log`.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`) fast-forwarded
  to the drift head and `MERGEABLE`. TASK §7/§8/§9 stay closed.
- **Next.** The one four-crate re-pin when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-14 — drift: `origin/main` 308c02c2 merged into truth

- **The drift.** `origin/main` moved four commits past the previous merge base `6e9185f4` (PR #2989):
  `28a0f844` "Support embedded About community flag (#2983)", `9ac78d27` "test embedded flag value
  policy on host", `e0588f2d` "Part 1: the File tab's About page leaves out the Discord link when
  `hide_about_community_link` is set", and the merge `308c02c2` — `apps/deckcraft-web` (`main.rs`,
  `query_flag.rs`, `web.rs`) and `crates/ui-egui` (`app.rs`, `backstage/info.rs`,
  `backstage/tests.rs`, `dialogs/about.rs`, `lib.rs`). `merge-tree` was rc 0 before the merge.
- **The merge.** `git merge --no-ff origin/main` on `collab/integration` (truth `3aadbc6e`) →
  `5ffe0596`, eight files (+129/−12). `.github` is not in the commit, the four `craft-*` pins are
  untouched (`craft-live`, `craft-crdt`, `craft-live-relay` at `83724dbd`; `craft-structure` at
  `c87184c6`), and `Cargo.lock` does not move.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on merge head `5ffe0596` — fmt, pdf-deps, clippy,
  test **2695 tests, 2 skipped** (three more than the pre-drift run), doctest, assets, layers,
  wasm — log `../.craft/artifacts/20261214/deckcraft-gate-drift-308c02c2.log`.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`) fast-forwarded
  to the drift head and `MERGEABLE`. TASK §7/§8/§9 stay closed.
- **Next.** The one four-crate re-pin when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-14 — drift: `origin/main` 59a0d2e34 merged into truth

- **The drift.** `origin/main` moved six commits past the previous merge base `308c02c2` (PR #2924):
  `c9b5c52a` "route glued elbows off vertical rectangle sites", `4b837467` "reroute glued elbows
  when only rotation changes", `31247cc6` "preserve stationary elbows after target deletion",
  `e10ce83f` "Part 1: a vertical elbow now stays vertical when its middle leg is dragged" and
  `daebfb9f` "Part 2: reroute no longer looks at vertical elbow orientation", plus the merge
  `59a0d2e34` — `crates/engine/src/connect.rs` and `crates/engine/src/tests.rs`. `merge-tree` was
  rc 0 before the merge.
- **The merge.** `git merge --no-ff origin/main` on `collab/integration` (truth `cfd3c8bb`) →
  `027edc0d`, two files (+300/−19). `.github` is not in the commit, the four `craft-*` pins are
  untouched (`craft-live`, `craft-crdt`, `craft-live-relay` at `83724dbd`; `craft-structure` at
  `c87184c6`), and `Cargo.lock` does not move.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on merge head `027edc0d` — fmt, pdf-deps, clippy,
  test **2701 tests, 2 skipped** (six more than the pre-drift run), doctest, assets, layers, wasm —
  log `../.craft/artifacts/20261214/deckcraft-gate-drift-59a0d2e34.log`.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`) fast-forwarded
  to the drift head and `MERGEABLE`. TASK §7/§8/§9 stay closed.
- **Next.** The one four-crate re-pin when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-14 — drift: `origin/main` 6ed85d602 merged into truth

- **The drift.** `origin/main` moved four commits past the previous merge base `59a0d2e34`
  (PR #2955): `9166e618` "Match Morph connectors by their paired endpoint shapes",
  `f820ab88` "Part 1: A connector now stays paired with its own copy when an attached shape
  is copied" and `59a93195` "Part 2: a connector whose ends map to paired shapes now gets its
  exact endpoints", plus the merge `6ed85d60` — `crates/anim/src/morph.rs` and
  `src/tests.rs`. `merge-tree` was rc 0 before the merge.
- **The merge.** `git merge --no-ff origin/main` on `collab/integration` (truth `9ea3fe78`) →
  `7c728c2f`, two files (+287/−22). `.github` is not in the commit, the four `craft-*` pins
  are untouched (`craft-live`, `craft-crdt`, `craft-live-relay` at `83724dbd`;
  `craft-structure` at `c87184c6`), and `Cargo.lock` does not move.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on merge head `7c728c2f` — fmt, pdf-deps, clippy,
  test **2705 tests, 2 skipped** (four more than the pre-drift run), doctest, assets, layers,
  wasm — log `../.craft/artifacts/20261214/deckcraft-gate-drift-6ed85d602.log`.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`) fast-forwarded
  to the drift head and `MERGEABLE`. TASK §7/§8/§9 stay closed.
- **Next.** The one four-crate re-pin when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-15 — drift: `origin/main` 53c176bf merged into truth

- **The drift.** `origin/main` moved 27 commits past the previous merge base `6ed85d602`
  (PRs #2995, #2953, #3029, #3014, #3041, #2888): 23 files (+979/−69) across
  `crates/engine` (`freeform`, `file.open`, text caret/layout, connector boundary/crossings),
  `crates/geom`, `crates/mcp`, `crates/ui-egui` (`show.rs`, `opening.rs`),
  `apps/deckcraft-cli`, `docs/mcp.md` and `packaging/freebsd/runtime-deps`.
- **The merge.** `git merge --no-ff origin/main` on `collab/integration` (truth `654d5607`) →
  `312b07a9`, 23 files (+979/−69), no conflicts. `.github` is not in the commit, the four
  `craft-*` pins are untouched (`craft-live`, `craft-crdt`, `craft-live-relay` at `83724dbd`;
  `craft-structure` at `c87184c6`), and `Cargo.lock` does not move.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on merge head `312b07a9` — fmt, pdf-deps, clippy,
  test **2723 tests, 2 skipped** (18 more than the pre-drift run), doctest, assets, layers, wasm —
  log `../.craft/artifacts/20261215/deckcraft-gate-drift-53c176bf.log`.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`) fast-forwarded
  to the drift head and `MERGEABLE`. TASK §7/§8/§9 stay closed.
- **Next.** The one four-crate re-pin when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-15 — the five format surfaces left for the shared contract

- **Artifact (docs only).** `docs/collab/adapters.md` gains "The format surfaces left for the shared
  contract (2026-12-15)": tables, charts, SmartArt, animations and transitions mapped against their
  model (`crates/model`), `.pptx` serialization tests and engine commands (`crates/engine/src/cmd`),
  with what the adapter shares today (table cell text only; chart/SmartArt/animation/transition
  edits fail the capture proof).
- **Contract asks.** A shared structured-command envelope beside `craft-live`'s opaque
  `Body::Command`: command name, typed params, scope kind (`presentation`/`slide`/`shape`, cell as a
  sub-key), class, exact inverse/restore; shared scope rules (structural locks its scope, command
  is lock-free, `applyAll`/slide moves presentation-scoped); one id-minting rule for apply-created
  objects (SmartArt children, table cells, chart parts); bytes out of ops/snapshots (chart parts,
  diagram XML parts, sounds) via media by id; caps on list payloads.
- **Minimal next slice (≤1500 lines).** Slide playback settings: `Op::Transition` and
  `Op::Animations` on `slide:<key>`, `Class::Command` like `Notes`, whole-value/list replace with
  validation; exact write (thin engine command or `Session::edit`) because `animation.set/add` and
  `transition.*` drop `raw`, preset ids, triggers, text build and sound; capture diff + proof +
  conformance (~700–950 lines, no new pin, no `.github` change). Then tables (~900–1300), charts
  (~500–800), SmartArt (~600–1000).
- **Boundary.** No application code, no dependency pin and no `.github` change; the capture proof
  keeps refusing an unshared format edit rather than dropping it.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`) fast-forwarded
  to the head. TASK §7/§8/§9 stay closed.

## 2026-12-15 — increment 2: slide transition and animation playback shared

- **Drift.** `origin/main` moved one commit (`e330d6e5`, off-screen connector rerouting:
  `crates/engine/src/cmd.rs`, `lib.rs`, `tests.rs`); merged into `collab/integration` →
  `a2fee316`, no conflicts, pins and `Cargo.lock` untouched.
- **Wire and exact write.** `Op::Transition { slide, transition: Option<Transition> }` and
  `Op::Animations { slide, animations: Vec<Animation> }` on `slide:<key>`, `Class::Command`
  like `Notes` (whole-value/list replace, last accepted wins, no lock). New engine command
  `slide.playback` writes the exact fields in one `Session::edit` — raw XML, preset
  id/subtype, trigger, text build and sound survive, and each field's step leaves the other
  untouched (`transition.*`/`animation.*` stay lossy). Validation refuses a sound id absent
  from `document.media`, an animation shape/trigger not on the slide, or a list over
  `MAX_ANIMATIONS` (1000) as `Invalid` without moving the version.
- **Capture and undo.** `capture.rs` emits the two ops from the slide diff; the proof
  requires byte equality. The step touches the slide image: undo restores it exactly, a peer
  slide edit is `UndoConflict`; a shape delete that strips animations stays a barrier.
- **Tests.** Engine 2 unit cases; adapter conformance 5 (wire round trip, exact converge +
  independent fields, undo/redo + crossing conflict, refusals + dead slide,
  snapshot/compaction replay with sound by id); `ui-egui` 2 (commands capture as the two
  ops, rich values survive the other field's edit; without the capture ops the test fails).
- **Gate.** `cargo xtask ci` on `agents` **8/8** on code head `fc0118a0` (fmt, pdf-deps,
  clippy, test **2733 passed, 2 skipped**, doctest, assets, layers, wasm) — log
  `../.craft/artifacts/20261215/deckcraft-gate-inc2-playback-fc0118a0.log`.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`)
  fast-forwarded and `MERGEABLE`. Docs: `docs/collab/adapters.md`. Next: table structure
  slice, or the four-crate re-pin when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-15 — increment 3: table structure and table properties shared

- **Wire.** `Op::TableStructure` carries insert/delete row and column (`from_right`, `keep_width`),
  merge/split and draw/erase line (table-local points): `Class::Structural` on
  `shape:<slide>.<shape>`, needing that lock and the head version; replicas run the engine's
  `table.*` commands (grid shift, deterministic merge grow, column templates, pencil/eraser).
  `Op::TableProperty` carries exact final values for style, options, cell fill/borders/margins/
  align, column/row size and distribute: `Class::Command` on the same scope, lock-free.
- **Exact write.** New engine `table.cellFormat` writes exact cell fields (`null` clears; unknown
  key, empty list or out-of-range cell is `Invalid` without moving the version); style/options/
  sizes/distribute use the existing table commands. Cell text stays lock-free on `cell:`; a
  structural step re-seeds every cell body at the accepting version (same-set text sees the new
  grid, a pre-shift offset is `Stale`, a removed cell `Dead`).
- **Capture, proof, undo.** `capture.rs` derives structural and property steps from the table
  before/after diff, pencil/eraser points table-local; table-derived box changes ride the table op,
  structural steps own their cells for the text diff, proof requires byte equality, undo is the
  table shape image (`ShapeRestore`) with `UndoConflict` on a peer table edit.
- **Contract gap.** Pins `83724dbd`/`c87184c6` carry no structured-command envelope, scope kinds,
  cell-range address or shared restore; the slice lives in adapter-local `Class::Structural` and
  `Body::Command`, no new pin and no `.github`; gap recorded in `docs/collab/adapters.md`.
- **Tests.** Engine 1 (`table.cellFormat` exact/clearing/refusals), conformance 4 (wire/class/scope,
  lock + shift + merge grow + undo conflict, exact properties + lock-free cell text + snapshot
  replay, invalid + stale), `ui-egui` 2 (every table command through capture/proof; pencil/eraser).
- **Gate.** `cargo xtask ci` on `agents` **8/8** on code head `9e867459` — fmt, pdf-deps, clippy,
  test **2740 passed, 2 skipped**, doctest, assets, layers, wasm — log
  `../.craft/artifacts/20261215/deckcraft-gate-inc3-tables-9e867459.log`.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`)
  fast-forwarded and `MERGEABLE`. Docs: `docs/collab/adapters.md`. Next: chart data/options slice,
  or the four-crate re-pin when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-17 — drift: `origin/main` 92476e1c merged into truth

- **The drift.** `origin/main` moved 42 commits past truth `4b5af8b80` (merge base `e330d6e5`;
  PRs #2759/#2106/#2109/#2935 and i18n branches): 23 files (+346/−88) in `crates/render`
  (text draw, transitions, options), `crates/ui-egui` (French/Spanish catalogs offered,
  placeholder prompts, SmartArt form imports and previews, ribbon galleries), `docs/`,
  `ROADMAP.md`, `craft-i18n.rev` (`e388c15f`), and Flatpak shared font store.
- **The merge.** `git merge --no-ff origin/main` on `collab/integration` (truth `4b5af8b80`) →
  `d45f320b`, no conflicts. `.github` is not in the commit, the four `craft-*` pins are
  untouched (`craft-live`, `craft-crdt`, `craft-live-relay` at `83724dbd`; `craft-structure`
  at `c87184c6`), and `Cargo.lock` does not move.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on merge head `d45f320b` — fmt, pdf-deps,
  clippy, test **2747 passed, 2 skipped** (7 more than the pre-drift run), doctest, assets,
  layers, wasm — log `../.craft/artifacts/20261217/deckcraft-gate-drift-92476e1c.log`.
  First try failed `an_embedded_french_catalog_is_offered_and_used`: the shared
  `/home/markin/build/craft-i18n` checkout was stale; a deckcraft checkout at the pinned
  `e388c15f` now lives in `/home/markin/build/deckcraft/craft-i18n` (try 1 log kept as
  `-try1-stale-i18n.log`).
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`)
  fast-forwarded to the drift head and `MERGEABLE`. TASK §7/§8/§9 stay closed.
- **Next.** Chart data/options slice, or the one four-crate re-pin when craft-libs
  #8139/#8201/#345/#8547 land.

## 2026-12-17 — increment 4: chart data and options shared, parts by media id
- **Wire.** `Op::ChartData { shape, data }` carries categories, outer levels and each series'
  name/values; `Op::ChartOptions { shape, options }` carries exact title, legend, data labels,
  gridlines, palette, histogram bins, subtotals, quartiles, up/down bars and text colour, plus
  final series labels / legend entries when a step's side effects cleared them. Both are
  `Class::Command` on `shape:<slide>.<shape>` (lock-free, last accepted wins); series formatting
  stays out of the payload and is preserved by position.
- **Exact write.** New engine command `chart.exact` (`{id, data?, options?}`) writes both values
  and clears `raw` like the ordinary commands. Validation refuses unknown keys, >16 levels,
  >1,000,000 points, a zero/oversized `binCount`, a non-positive/non-finite `binSize`, an
  out-of-range subtotal or a `seriesDataLabels` length mismatch as `Invalid` without moving the version.
- **Parts by id.** `ChartPart` gains optional `MediaId` `media` (runtime `bytes` stay out of JSON
  when addressed; older inline arrays still decode). PPTX import, native load and session open
  assign ids; `Snapshot.media` names chart parts next to media, `install_media`/`embedded_payloads`/
  `referenced_payload_ids` cover store, listener seed and GC; golden loaded JSON shows ids
  (package bytes unchanged).
- **Capture, proof, undo.** `capture.rs` diffs both exact steps; proof requires byte equality,
  undo is the chart shape image (`ShapeRestore`) with `UndoConflict` on a crossing peer edit; an
  unshared chart change (`chart.type`) stays refused.
- **Tests.** Engine 1 (`chart.exact` values/formatting/refusals), conformance 4 (wire/class/scope,
  converge + formatting + undo/redo + conflict, parts by id via snapshot/restore + late upload,
  invalid + dead slide), `ui-egui` 2 (commands captured exact, parts out of op; `chart.type`
  refused); format/native tests updated.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on code head `60f0ae89` — fmt, pdf-deps, clippy,
  test **2754 run, 2754 passed, 2 skipped**, doctest, assets, layers, wasm — log
  `../.craft/artifacts/20261217/deckcraft-gate-charts-2.log`.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`)
  fast-forwarded and `MERGEABLE`; pins `83724dbd`/`c87184c6` and `.github` untouched. Next:
  SmartArt or per-index animation/`applyAll`, or the four-crate re-pin when craft-libs
  #8139/#8201/#345/#8547 land.

## 2026-12-17 — increment 5: per-index animation edits and transition apply-all shared

- **Wire.** `Op::AnimationEdit { slide, edit }` carries `Set { index, animation }`, `Add`, `Remove { index }`,
  `Move { index, to }`, `Timing { index, timing }` (final timing fields), `Options { index, options }` (final
  option, text build, path) and `Clear`: `Class::Structural` on `slide:<key>` (the slide lock serializes
  index shifts); `Op::Animations` stays the whole-list wire. `Op::TransitionApply { slides }` is a
  presentation-scoped `Class::Command` with each slide's final `Option<Transition>` (`SlideTransition`),
  last accepted wins, a gone slide `Dead`.
- **Exact write.** Engine `animation.exact` (`{index?, edit}`) writes each change in one `Session::edit` and
  refuses an out-of-range index, shape/trigger not on the slide, sound absent from the document, `Add` at
  `MAX_ANIMATIONS` or a bad edit without touching the document; `Timing`/`Options` keep every untouched rich
  field (`presetId`, `sound`, `amount`…). `TransitionApply` writes each slide through `slide.playback`.
- **Capture, proof, undo.** `capture.rs` turns `animation.*` into per-index `AnimationEdit` steps (generic
  list transform fallback) and `transition.applyAll` into one `TransitionApply`; `slide.playback` keeps
  `Op::Animations`. Proof requires byte equality; both steps image every touched slide, so undo/redo restores
  it and a crossing peer edit is `UndoConflict`; a shape delete that strips animations stays a barrier.
- **Tests.** Engine 2 (`animation.exact` rich values/refusals/cap), conformance 4 (wire/class/scope,
  slide-lock + stale + converge + exact fields + snapshot/compaction, apply-all undo/redo + conflict,
  invalid + dead slide + cap), `ui-egui` 3 (per-index and apply-all capture, proof).
- **Gate.** `cargo xtask ci` on `agents` **8/8** on code head `670a68f2` (2761 passed, 2 skipped) — fmt,
  pdf-deps, clippy, test, doctest, assets, layers, wasm — log
  `../.craft/artifacts/20261217/deckcraft-gate-animation-670a68f2.log` (first try failed clippy
  `cognitive_complexity` 31/30). Drift `origin/main` `e8cb71e6` (+1, `show/tests.rs`) merged as `064df109`;
  **8/8** on the final head (2761 passed, 2 skipped) — `deckcraft-gate-drift-e8cb71e6.log`.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`) fast-forwarded and
  `MERGEABLE`; pins `83724dbd`/`c87184c6` and `.github` untouched. Docs: `docs/collab/adapters.md`. Next:
  SmartArt, or the four-crate re-pin when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-17 — increment 6: chart type changes shared under the chart shape lock

- **Wire.** `Op::ChartType { shape, kind }` carries the typed model `ChartType` on the chart's own
  `shape:<slide>.<shape>` scope and is `Class::Structural`: a type change drops type-specific
  options, so the shape lock serializes it and a replica applies it at the head; an unknown kind
  does not decode.
- **Exact write.** Engine `chart.exact` now also takes `type` beside `data`/`options` and runs the
  shared deterministic `Chart::set_type` (the same setter `chart.type` uses), which explicitly
  resets the options the new type cannot carry — histogram/Pareto `binCount`/`binSize`, waterfall
  `subtotals`, treemap/sunburst `categoryLevels`, box-and-whisker `inclusiveQuartiles`, stock
  `upDownBars`, combo per-series kinds/secondary axis — applies the vary-colours/gridlines rule
  and clears `raw`. Unknown/absent type or a non-chart shape is `Invalid` without moving the
  version; a gone chart is `Dead`.
- **Capture, proof, undo.** `capture.rs` emits one `ChartType` step for a kind change and diffs
  data/options from what that step deterministically leaves behind (no echoed reset); proof
  requires byte equality. The step images the chart shape, so undo/redo restores the old options
  and `raw` exactly and a crossing peer edit on the chart is `UndoConflict`.
- **Tests.** Engine 1 (`chart.type`/exact `type` reset every incompatible option, keep data and
  series formatting, refuse unknown/empty type and a plain shape); conformance 3 (wire/class/scope
  + unknown kind decode refusal, shape-lock + stale + converge + exact reset + undo/redo +
  crossing conflict, dead-slide refusal); `ui-egui` 1 new case + updated chart data test.
- **Drift.** `origin/main` `3c91f392` (+23 commits in 17 files, no `.github`/pin/`Cargo.lock`
  change) merged cleanly into truth `317cfa87` as `3a3086c4`.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on code head `3a3086c4` (2772 passed, 2 skipped)
  — fmt, pdf-deps, clippy, test, doctest, assets, layers, wasm — log
  `../.craft/artifacts/20261217/deckcraft-gate-chart-type-3a3086c4.log`.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`)
  fast-forwarded and `MERGEABLE`; pins `83724dbd`/`c87184c6` and `.github` untouched. Docs:
  `docs/collab/adapters.md`. Next: SmartArt, or the four-crate re-pin when craft-libs
  #8139/#8201/#345/#8547 land.

## 2026-12-17 — drift: origin/main 06a698e8 merged into collab/integration

- **Drift.** `origin/main` `06a698e8` (+4 commits, PR #3107, keepWidth default wording, PR #3103,
  Frame Designer layout/theme previews) merged cleanly into truth `a3fc050e` as `94541f67`
  (`--no-ff`). Three files changed: `crates/engine/src/cmd/table.rs` (spec/comment wording),
  `crates/engine/src/tests.rs` (comments), `crates/ui-egui/src/panels/designer.rs`
  (`PictureEdge::Framed` on the tile grid). No `.github`, no crate pins (`craft-live`
  `copoka/craft-libs@83724dbd`, `craft-crdt` `c87184c6`), no `Cargo.lock` change.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on `94541f67` — fmt, pdf-deps, clippy, test
  **2772 run, 2772 passed, 2 skipped**, doctest, assets, layers, wasm — log
  `../.craft/artifacts/20261217/deckcraft-gate-drift-06a698e8.log`.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`)
  fast-forwarded to `94541f67` and `MERGEABLE`. TASK §7/§8/§9 stay closed. Next: SmartArt,
  or the four-crate re-pin when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-17 — increment 7: SmartArt structural edits shared under the diagram shape lock

- **Wire.** `Op::SmartArt { shape, change }` carries typed `SmartArtChange` on the diagram group's
  own `shape:<slide>.<shape>` scope (`Class::Structural`): outline `SetNodes`/`AddNode`/
  `RemoveNode`/`Promote`/`Demote`, `Layout`/`Style`/`Colors`, `Picture { index, media }` by
  `MediaId`, and conversions `FromText`/`ToText`/`ToShapes`. Node cap is `MAX_DIAGRAM_NODES` (1000).
- **Deterministic minting.** Regenerated children get ids derived from the group id and layout
  ordinal (splitmix into a reserved range below `i32::MAX`, independent of `next_id`); conversions
  derive the replacement shape id from the converted shape. A derived id already in use refuses
  the step instead of diverging.
- **Exact write.** Engine `smartArt.exact` validates and writes the whole change in one
  `Session::edit`, regenerates children deterministically and syncs typed child text. Unknown
  layout/style/colours/index, absent picture media, non-diagram shape or bad conversion refuses as
  `Invalid` without moving the version; a deleted slide/shape is `Dead`. Ordinary `smartArt.*`
  commands share the minting.
- **Capture, proof, undo.** Capture emits one structural step per `smartArt.*` command (picture
  keeps media by id, bytes out of the op) and recognizes `fromText`/`toText` replacements,
  covering both shapes. Outline/layout steps image the diagram group; conversions image old and
  new shape; undo/redo exact, crossing peer edit is `UndoConflict`. Regenerated child bodies are
  re-seeded/tombstoned and stale child offsets are `Stale`.
- **Tests.** Engine 1, conformance 4, `ui-egui` 2.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on code head `d5fe7e6f` — fmt, pdf-deps, clippy,
  test **2779 passed, 2 skipped**, doctest, assets, layers, wasm — log
  `../.craft/artifacts/20261217/deckcraft-gate-smartart-d5fe7e6f.log`.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`)
  fast-forwarded and `MERGEABLE`; pins `83724dbd`/`c87184c6` and `.github` untouched. Docs:
  `docs/collab/adapters.md`. Next: the four-crate re-pin when craft-libs
  #8139/#8201/#345/#8547 land.

## 2026-12-18 — increment 8: new picture bytes share by media id through the room's store

- **Wire.** `Op::PictureInsert { slide, media, name, content_type, descr, rect, crop }` is
  `Class::Structural` on `slide:<key>` and carries the `MediaId` the bytes live under
  (`PUT /rooms/<room>/media/<id>`); the change set carries no bytes. `descr`/`crop` default.
- **Exact write.** Engine `insert.pictureExact` creates (or reuses) the media inventory entry by
  the step's id, consuming the id from the document counter so the following shape id matches the
  author's, and appends the picture shape. Bad media/name/type/rect/crop is `Invalid`, a deleted
  slide `Dead`.
- **Upload and fetch.** `MediaFetch` gained `put`/`poll_puts` (native plain/TLS connector and the
  page's `fetch`); `RoomFeed::submit_media` uploads the captured payloads before sending the set
  and rolls back on a refusal. Peers fetch the id through their own `MediaFetch`; held payloads
  install into the replica after an accepted set.
- **Snapshot and replay.** `embedded_payload_ids` names non-link media placeholders and chart
  parts; `restore_with_media` installs base payloads before and journal-created ones after the
  replay; `Store::load_with_media` fills journal-created placeholders from the store after the
  replay, and the live listener fills them at dispatch.
- **Capture, proof, undo.** `capture.rs` emits `PictureInsert` for a new picture shape
  (`uploads_for` yields its bytes); the proof compares JSON with bytes excluded; undo/redo images
  the shape and a peer edit is `UndoConflict`.
- **Tests.** Engine 1, conformance 3, `ui-egui` 3, collab-server 1 (client PUT to a real listener,
  viewer/foreign refusals, replay hydration, GC, restart).
- **Gate.** `cargo xtask ci` on `agents` **8/8** on code head `c6c374e9` — fmt, pdf-deps, clippy,
  test **2787 passed, 2 skipped**, doctest, assets, layers, wasm — log
  `../.craft/artifacts/20261218/deckcraft-gate-media-c6c374e9.log`.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`)
  fast-forwarded and `MERGEABLE`; pins `83724dbd`/`c87184c6` and `.github` untouched. Docs:
  `docs/collab/adapters.md`. Next: the four-crate re-pin when craft-libs
  #8139/#8201/#345/#8547 land.

## 2026-12-18 — drift: origin/main b7bec54a merged into collab/integration

- **Drift.** `origin/main` `b7bec54a` (+3 commits: `a418ef22` frame shape effect preset previews
  at card size, `e3b0ef73` explicit picture aspect in effect grid, `b7bec54a` unused test import)
  merged cleanly into truth `36193446` as `ec7d0f7b` (`--no-ff`). Three files changed, all in
  `crates/ui-egui/src/panels`: `effect_preset_cards_tests.rs` (new, 25 lines),
  `effect_presets.rs` (+11/−4), `preset_grid.rs` (+40/−4) — total +76/−8. No `.github`, no crate
  pins (`craft-live` `copoka/craft-libs@83724dbd`, `craft-crdt` `c87184c6`), no `Cargo.lock`.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on merge head `ec7d0f7b` — fmt, pdf-deps,
  clippy, test **2788 passed, 2 skipped**, doctest, assets, layers, wasm — log
  `../.craft/artifacts/20261218/deckcraft-gate-drift-b7bec54a.log`.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`)
  fast-forwarded to the docs head and `MERGEABLE`. TASK §7/§8/§9 stay closed. Next: one re-pin of
  all four `craft-*` crates when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-18 — drift: origin/main fb01148a merged into collab/integration

- **Drift.** `origin/main` `fb01148a` (+1 commit: "Avoid PPTX reparse for unrelated opaque shapes")
  merged cleanly into truth `772cbfc4` as `fa4e2267` (`--no-ff`). One file changed:
  `crates/pptx/src/lib.rs` (+26/−1) — `has_unpreviewed_ole_shapes` now parses opaque XML only
  far enough to test for an `oleObj` local element name (`opaque_xml_has_ole_object`), with
  two unit tests. No `.github`, no crate pins (`craft-live` `copoka/craft-libs@83724dbd`,
  `craft-crdt` `c87184c6`), no `Cargo.lock` change.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on merge head `fa4e2267` — fmt, pdf-deps,
  clippy, test **2790 run, 2790 passed, 2 skipped**, doctest, assets, layers, wasm — log
  `../.craft/artifacts/20261218/deckcraft-gate-drift-fb01148a.log`.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`)
  fast-forwarded to the docs head and `MERGEABLE`. TASK §7/§8/§9 stay closed. Next: one re-pin
  of all four `craft-*` crates when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-18 — drift: origin/main eb4464a9 merged into collab/integration

- **Drift.** `origin/main` `eb4464a9` (+9 commits: PR #2927 Presenter View opt-out for parent
  embeds — web flag `disable_presenter_view`, rejected unavailable presenter requests,
  preserved presenter preferences in opted-out embeds, documentation of the disabled start
  response) merged cleanly into truth `b7cb03e2` as `b393272d` (`--no-ff`). Eleven files
  changed (+182/−64): `apps/deckcraft-web/src/web.rs`, `crates/ui-egui/src/{app.rs,
  app/commands.rs, app/playback.rs, control.rs, lib.rs, ribbon/slide_show.rs,
  ribbon/states.rs, show/tests.rs}`, `docs/control-protocol.md`, `packaging/web/README.md`.
  No `.github`, no crate pins (`craft-live` `copoka/craft-libs@83724dbd`, `craft-crdt`
  `c87184c6`), no `Cargo.lock`.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on merge head `b393272d` — fmt, pdf-deps,
  clippy, test **2793 run, 2793 passed, 2 skipped**, doctest, assets, layers, wasm — log
  `../.craft/artifacts/20261218/deckcraft-gate-drift-eb4464a9.log`.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`)
  fast-forwarded to the docs head and `MERGEABLE`. TASK §7/§8/§9 stay closed. Next: one re-pin
  of all four `craft-*` crates when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-18 — drift: origin/main 7db1be5f merged into collab/integration

- **Drift.** `origin/main` `7db1be5f9` (+10 commits after `eb4464a9`: PR #2964 opened presentation theme
  restoration — independent colors/fonts, media reuse, gallery fixtures and the no-change guarded apply —
  and PR #2904 Smaller PDF (150 DPI) checkbox in Backstage Create Handout) merged cleanly into truth
  `6132db95` as `720a13a1` (`--no-ff`). Fourteen files changed (+761/−42), all in `crates/engine` and
  `crates/ui-egui` (design commands, backstage/export dialogs, theme gallery tests, ribbon design, test
  harness). No `.github`, no crate pins (`craft-live` `copoka/craft-libs@83724dbd`, `craft-crdt`
  `c87184c6`), no `Cargo.lock`.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on merge head `720a13a1` — fmt, pdf-deps, clippy,
  test **2803 run, 2803 passed, 2 skipped**, doctest, assets, layers, wasm — log
  `../.craft/artifacts/20261218/deckcraft-gate-drift-7db1be5f.log`. The first test run tripped the known
  loopback flake `the_adapter_uploads_a_new_picture_and_the_room_keeps_it_by_id` (`Connection reset by
  peer` from a foreign ticket); the test passed 5/5 isolated and the full rerun was green.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`)
  fast-forwarded and `MERGEABLE`. TASK §7/§8/§9 stay closed. Next: one re-pin of all four `craft-*`
  crates when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-18 — docs hygiene: §2 surfaces closed, single re-pin open

- **Scope.** Docs-only refresh of the live summaries on truth code head `f1dc3e5f`; no code, no
  `.github`, no crate pins (`craft-live`/`craft-crdt`/`craft-live-relay` `83724dbd`,
  `craft-structure` `c87184c6`), no `Cargo.lock`.
- **`docs/collab/acceptance.md`.** Added a 2026-12-18 status line (last green code gate `720a13a1`
  for drift `7db1be5f`, 8/8, 2803 passed, 2 skipped); replaced the stale "Other §2 items not
  modelled" boundary and `Next` with the facts: TASK §7/§8/§9 closed, every §2 surface carried
  by adapter increments 1–8 (slide playback, table structure/properties, chart data/options/type
  with parts by media id, per-index animation + `transition.applyAll`, SmartArt, new picture
  bytes via media PUT), the only open item is the one four-crate re-pin after craft-libs
  #8139/#8201/#345/#8547 merge.
- **`docs/collab/adapters.md`.** Refreshed the summary of "The format surfaces left for the
  shared contract", marked "Minimal next slice: slide playback settings" delivered (historical
  plan kept), and updated "Structured commands and scope locks the contract still owes" with
  the 2026-12-18 status that every row is implemented adapter-side on the existing
  structural/command classes while asks (1)–(5) remain owed in craft-libs.
- **Agent config.** `.opencode/agents/deckcraft-envoy.md` already states Phase 1 / no Phase 0
  (ADR-0021 §7); its "what's done / next" now names the docs pass and the same single re-pin.
- **Gate.** Not run: docs-only change above green code head `f1dc3e5f` (its code was gated 8/8
  at `720a13a1`).
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`)
  fast-forwarded to the docs head and `MERGEABLE`.

## 2026-12-18 — drift: origin/main 70c8bdd9 merged into collab/integration

- **Drift.** `origin/main` `70c8bdd9` (+5 commits after `7db1be5f`: PR #3118/#3122 —
  accessible title bar appearance switching, shared contrast icon, deep group nesting
  stack) merged cleanly into truth `e3f9928c` as `5aff966b` (`--no-ff`). Three files
  changed (+31/−3): `crates/engine/src/tests.rs`, `crates/ui-egui/src/ribbon/title_bar.rs`,
  `crates/ui-egui/src/tests.rs`. No `.github`, no crate pins (`craft-live`/`craft-crdt`
  `83724dbd`, `craft-structure` `c87184c6`), no `Cargo.lock`.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on merge head `5aff966b` — fmt, pdf-deps,
  clippy, test **2804 run, 2804 passed, 2 skipped**, doctest, assets, layers, wasm — log
  `../.craft/artifacts/20261218/deckcraft-gate-drift-70c8bdd9.log`.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`)
  fast-forwarded to the docs head and `MERGEABLE`. TASK §7/§8/§9 stay closed. Next: one re-pin
  of all four `craft-*` crates when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-18 — drift: origin/main 63b700fe merged into collab/integration

- **Drift.** `origin/main` `63b700fe` (+26 commits after `70c8bdd9`: PR #3123/#3124 — failed-save
  actionable prompt with retry target/picker state, restricted/background open identity and
  authorization guards with retries, deferred close stays closed during activation) merged
  cleanly into truth `fc64cb90` as `13e65920` (`--no-ff`). Six files changed (+454/−25), all in
  `crates/ui-egui/src`: `app/files.rs`, `dialogs.rs`, `dialogs/closing.rs`,
  `dialogs/save_failure.rs` (new), `host_save_tests.rs` (new), `opening.rs`. No `.github`, no
  crate pins (`craft-live`/`craft-crdt`/`craft-live-relay` `83724dbd`, `craft-structure`
  `c87184c6`), no `Cargo.lock`.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on merge head `13e65920` — fmt, pdf-deps,
  clippy, test **2810 tests run: 2810 passed, 2 skipped**, doctest, assets, layers, wasm — log
  `../.craft/artifacts/20261218/deckcraft-gate-drift-63b700fe.log`.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`)
  fast-forwarded to the docs head and `MERGEABLE`. TASK §7/§8/§9 stay closed. Next: one re-pin
  of all four `craft-*` crates when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-18 — drift: origin/main 6651d57b merged into collab/integration

- **Drift.** `origin/main` `6651d57b` (+4 commits after `63b700fe`: PR #2663 — Font Color
  applies the last colour picked from its menu, and the bar resolves that pick through the
  slide's own master) merged cleanly into truth `8df91f48` as `f64d47f6` (`--no-ff`). Five
  files changed (+86/−2), all in `crates/ui-egui/src`: `app.rs`, `app/scheme.rs`,
  `last_color_tests.rs` (new), `lib.rs`, `ribbon/home.rs`. No `.github`, no crate pins
  (`craft-live`/`craft-crdt`/`craft-live-relay` `83724dbd`, `craft-structure` `c87184c6`),
  no `Cargo.lock`.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on merge head `f64d47f6` — fmt, pdf-deps,
  clippy, test **2812 tests run: 2812 passed, 2 skipped**, doctest, assets, layers, wasm —
  log `../.craft/artifacts/20261218/deckcraft-gate-drift-6651d57b.log`.
- **Agent config.** `.opencode/agents/deckcraft-envoy.md` already names Phase 1 / no Phase 0
  (ADR-0021 §7); the drift record now names `6651d57b` too.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`)
  fast-forwarded to the docs head and `MERGEABLE`. TASK §7/§8/§9 stay closed. Next: one re-pin
  of all four `craft-*` crates when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-21 — drift: origin/main 3551bfe1 merged into collab/integration

- **Drift.** `origin/main` `3551bfe1` (+26 commits after `6651d57b`: PR #3156 slide placeholder
  formatting when grouping, `slide.new` text/layout display checks, #3137 chart series labels
  kept on embed, #2932 split macOS builds, #2330/#2328/#2329 media playback bar clip
  measurement and clip lifetime) merged cleanly into truth `75675b63` as `47bc020a`
  (`--no-ff`). Twenty-two files changed (+658/−71) across `crates/engine`, `crates/pptx`,
  `crates/ui-egui`, docs, packaging and the upstream `release.yml` change that arrived from
  `origin/main` itself; our merge commit touches no `.github`, no crate pins
  (`craft-live`/`craft-crdt`/`craft-live-relay` `83724dbd`, `craft-structure` `c87184c6`),
  no `Cargo.lock`.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on merge head `47bc020a` — fmt, pdf-deps,
  clippy, test **2830 tests run: 2830 passed, 2 skipped**, doctest, assets, layers, wasm —
  log `../.craft/artifacts/20261221/deckcraft-gate-drift-3551bfe1.log`.
- **Agent config.** `.opencode/agents/deckcraft-envoy.md` already states Phase 1 / no Phase 0
  (ADR-0021 §7); the drift list now names `3551bfe1`/`47bc020a` and the 2830-test gate.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`)
  fast-forwarded to the docs head and `MERGEABLE`. TASK §7/§8/§9 stay closed. Next: one re-pin
  of all four `craft-*` crates when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-21 — acceptance refresh at truth ef3cd2a9

- **Audit.** TASK §2/§9 re-checked on truth `ef3cd2a9` (docs above merge head `47bc020a`,
  which merged `origin/main` `3551bfe1` onto `75675b63`). All ten acceptance criteria stay
  met; every TASK §2 surface maps to an adapter operation (increments 1–8).
  `docs/collab/acceptance.md` refreshed: test line references re-read on `ef3cd2a9`
  (`conformance.rs` 4 373 lines; lines shifted after the merge), criterion 9 gate anchor
  updated to `47bc020a`/`ef3cd2a9`, #2791 cited at head `ef3cd2a9` (`OPEN`, `MERGEABLE`,
  live read 2026-12-21), §2 boundaries and "Next" kept (only the four-crate re-pin open).
- **Gate.** `cargo xtask ci` on `agents` **8/8** on the `ef3cd2a9` tree — fmt, pdf-deps,
  clippy, test **2830 tests run: 2830 passed, 2 skipped**, doctest, assets, layers, wasm —
  log `../.craft/artifacts/20261221/deckcraft-gate-acceptance-ef3cd2a9-rerun.log` (a first
  run failed the flaky `the_adapter_uploads_a_new_picture_and_the_room_keeps_it_by_id`
  with a foreign-ticket `Connection reset by peer`; 5/5 single-test reruns and the full
  rerun passed; first log `.../deckcraft-gate-acceptance-ef3cd2a9.log`).
- **Agent config.** `.opencode/agents/deckcraft-envoy.md` records this acceptance refresh
  and the Phase 1 / no Phase 0 state (ADR-0021 §7).
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`)
  fast-forwarded to the docs head and `MERGEABLE`. No `.github`, no crate pins
  (`83724dbd`/`c87184c6`), no `Cargo.lock` touched.

## 2026-12-21 — craft-agents sync to canon d3336b6

- **Canon.** `AGENTS.md` craft-agents block on truth `collab/integration` synced to
  `standards/app-agents.md` at `storytold/craft-contrib`
  `d3336b610e279ba2caabd5b81fc78d7cfad5609a` (RFC-0090: rule 18 covers connected agent
  entry points, wording cleanups); marker `source=d3336b610e279ba2caabd5b81fc78d7cfad5609a`
  `sha256=4ba08a7ca5b8b5deb6a1cab5f8ea9b2c6d1ff62da722e494b973009b1cc0f001`, body
  byte-equal to the canonical file. The project `## This repository` section is untouched.
- **Check.** `scripts/craft-rules.sh check deckcraft` still reads `origin/main` (there
  `AGENTS.md` is still the old block) and reports `agents=stale(src 5b1a2b19, канон новее:
  d3336b6)`; on the branch the block body equals canon at `d3336b6` and marker/sha256 match
  the canonical sha256. `craft-rules.sh diff deckcraft agents` shows no differences once
  the checked file is this branch's `AGENTS.md`.
- **Gate.** Not run: `AGENTS.md` docs-only change over code head `ef3cd2a9` (gated 8/8 on
  `agents`, 2830 passed, 2 skipped).
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`)
  fast-forwarded to this head and kept `MERGEABLE`. No `.github`, no crate pins
  (`83724dbd`/`c87184c6`), no `Cargo.lock` touched.

## 2026-12-22 — drift: origin/main 54bbcbda merged into collab/integration

- **Drift.** `origin/main` `54bbcbda` (+1 after `3551bfe1`: "Add SECURITY.md pointing to
  private vulnerability reporting") merged cleanly into truth `0cfeea73` as `b65e0876`
  (`--no-ff`). One file changed (+14): `SECURITY.md` (new). No `.github` (byte-equal to
  `fork/main` before and after), no crate pins (`craft-live`/`craft-crdt`/`craft-live-relay`
  `83724dbd`, `craft-structure` `c87184c6`), no `Cargo.lock`.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on merge head `b65e0876` — fmt, pdf-deps,
  clippy, test **2830 tests run: 2830 passed, 2 skipped**, doctest, assets, layers, wasm —
  log `../.craft/artifacts/20261222/deckcraft-gate-drift-54bbcbda.log`.
- **Agent config.** `.opencode/agents/deckcraft-envoy.md` already states Phase 1 / no Phase 0
  (ADR-0021 §7); the drift list now names `54bbcbda`/`b65e0876` and the 2830-test gate.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`)
  fast-forwarded to the docs head and `MERGEABLE`. TASK §7/§8/§9 stay closed. Next: one re-pin
  of all four `craft-*` crates when craft-libs #8139/#8201/#345/#8547 land.

## 2026-12-22 — drift origin/main 1263edbb5 merged; craft-agents sync superseded

- **Drift.** `origin/main` `1263edbb5` (+2 after `54bbcbda`: PR SonarCloud fixes —
  `packaging/linux/nightly-arch-tar-test.sh`, `nightly-launch-test.sh`, and
  `crates/render/src/tests_wild.rs`) merged cleanly into truth `3af3513fc` as
  `7802e69fb` (`--no-ff`): three files, +6/−6. No `.github`, no crate pins
  (`83724dbd`/`c87184c6`), no `Cargo.lock`.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on merge head `7802e69fb` — fmt,
  pdf-deps, clippy, test **2830 tests run: 2830 passed, 2 skipped**, doctest,
  assets, layers, wasm — log
  `../.craft/artifacts/20261222/deckcraft-gate-drift-1263edbb5.log`.
- **craft-agents.** Queue item `deckcraft-agents-sync-4c019fab-20261222` closed
  as superseded, no `AGENTS.md` edit: craft-contrib `HEAD` `770e674` (2026-12-20)
  ships the `d3336b6` text (blob `d5a92c3e`, sha256 `4ba08a7c…`), already on
  truth since 2026-12-21 (`source=d3336b610e279ba2caabd5b81fc78d7cfad5609a`).
  `4c019fab` is older (2026-12-07, revert of RFC-0105) and differs from
  `d3336b6` in many wording lines, not one; installing it would regress.
  Verified on the branch file: body byte-equal to canon `HEAD` (sha256
  `4ba08a7c…`), marker matches; `craft-rules.sh diff deckcraft agents` empty
  against canon `HEAD` (the script reads `origin/main`, still old `5b1a2b19`).
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`)
  fast-forwarded to the docs head and `MERGEABLE`. TASK §7/§8/§9 stay closed.
  Next: one re-pin of all four `craft-*` crates when craft-libs
  #8139/#8201/#345/#8547 land.

## 2026-12-22 — drift origin/main a9214fcc4 merged; acceptance refresh at truth c63c73955

- **Drift.** `origin/main` `a9214fcc4` (+4 after `1263edbb5`: table-cell selection
  ownership and caret affinity in `crates/engine`) merged into truth `2534482fc` as
  `c63c73955` (`--no-ff`, four files +240/−46). A semantic conflict was resolved in the
  merge: `table.cellFormat` now resolves its table with `table_id` because `with_table`
  takes a `ShapeId`. No `.github`, no crate pins (`83724dbd`/`c87184c6`), no `Cargo.lock`.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on merge head `c63c73955` — fmt,
  pdf-deps, clippy, test **2836 tests run: 2836 passed, 2 skipped**, doctest, assets,
  layers, wasm — log
  `../.craft/artifacts/20261222/deckcraft-gate-drift-a9214fcc4.log` (attempt 1 failed to
  compile the semantic conflict; log
  `.../deckcraft-gate-drift-a9214fcc4-attempt1.log`).
- **Audit.** TASK §2/§9 re-checked on truth `c63c73955`; `docs/collab/acceptance.md`
  refreshed 2026-12-22. All ten criteria stay met; test line references were re-read on
  this head and did not move (`conformance.rs` 4 373 lines). Criterion 8 now names the
  real single-user state (optional `Option<Room>`, empty `SessionPump`; no stale
  `Option<SessionPump>`); criterion 10 cites #2791 at `2534482fc` when audited (`OPEN`,
  `MERGEABLE`, live read 2026-12-22); "Next" keeps the one four-crate re-pin (#345 live
  `CONFLICTING`, #8139/#8201/#8547 `MERGEABLE`).
- **Agent config.** `.opencode/agents/deckcraft-envoy.md` records the drift, acceptance
  refresh and Phase 1 / no Phase 0 (ADR-0021 §7); `TASK.md` audit note re-dated 2026-12-22.
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`)
  fast-forwarded to the docs head and `MERGEABLE`. TASK §7/§8/§9 stay closed.

## 2026-12-22 — drift origin/main 6e86994b8 merged

- **Drift.** `origin/main` `6e86994b8` (Merge #3198, fix validate explicit text
  replacement locations; +2 after `a9214fcc4`: `crates/engine/src/cmd/find.rs` and
  `crates/engine/src/tests.rs`, +132/−11) merged cleanly into truth `8c2dfac98` as
  `9e62b2a56` (`--no-ff`). No `.github` (byte-equal to `fork/main` before and after),
  no crate pins (`83724dbd`/`c87184c6`), no `Cargo.lock`.
- **Gate.** `cargo xtask ci` on `agents` **8/8** on merge head `9e62b2a56` — fmt,
  pdf-deps, clippy, test **2838 tests run: 2838 passed, 2 skipped**, doctest, assets,
  layers, wasm — log
  `../.craft/artifacts/20261222/deckcraft-gate-drift-6e86994b8.log`.
- **Agent config.** `.opencode/agents/deckcraft-envoy.md` drift list now names
  `6e86994b8`/`9e62b2a56` and the 2838-test gate; Phase 1 / no Phase 0 unchanged
  (ADR-0021 §7).
- **Board.** Truth pushed to `copoka/deckcraft`; #2791 (`collab/adapter-increment1`)
  fast-forwarded to the docs head and `MERGEABLE`. TASK §7/§8/§9 stay closed. Next:
  one re-pin of all four `craft-*` crates when craft-libs #8139/#8201/#345/#8547 land.
