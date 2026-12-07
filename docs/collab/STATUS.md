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
