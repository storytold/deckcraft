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
  `gate/accessibility-panel` (`b56dc3c4`, the head rebased onto `fork/main dcc39cb3`); run
  **`48043769807`** — RESULT (font-pin plus fmt, pdf-deps, clippy, test, doctest, assets, layers,
  wasm).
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
