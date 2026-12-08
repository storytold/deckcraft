# DeckCraft live collaboration — status

This branch carries only the first app-side increment of the RFC-0020 adapter; the legacy
protocol branch (`collab/pr16`) stays the source and is not pushed.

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
