# Adapter plan: DeckCraft against the RFC-0020 contracts

This page is the source for the next pass: it records what the first app-side increment delivers,
which of the six surfaces it meets and what stays for the contracts. The full inventory of the
legacy branch (`crates/collab`, `crates/collab-proto`, `crates/collab-web`, `ui-egui/collab.rs`) is
in `collab/pr16`, which remains the source and is not pushed.

## First increment (2026-12-07)

One new crate, `crates/collab-adapter` (workspace layer 6), carved onto a reachable fork base
(`fork/main`, `48e22031`) instead of the rebased branch. The crate is not wired into the app: no
existing crate, command or file format changes, and single-user mode is untouched. `collab/pr16`
is the textual source for the cases, not a parent commit.

### The seam (`contract.rs`)

The RFC-0020 vocabulary, app-side, with no wire byte:

- `Class` — `Command` or `Structural`, answered per operation. A structural set needs the head it
  was authored against; a command may apply on any base.
- `Scope` — the opaque lock target a session's lock table keys on: `presentation`, `slide:<key>`,
  `shape:<key>.` The table itself belongs to the session contract and is not here.
- `Role`/`RoleGate` — `owner`/`editor`/`viewer`; the host's `commenter` maps to `viewer`, never to
  `editor`. The gate runs in the session before any engine call, so the backend — not the UI — is
  the gate.
- `Presence` — latest-wins per `(actor, kind)` (slide, shapes, cursor, viewport) on a logical
  clock; never part of the version, journal or snapshot.
- `Commit` — bytes → version/etag, with `CommitError::Conflict` for a stale etag (`409`). The
  cabinet gets the built `.pptx`; a mismatch changes no etag and writes no bytes.
- `Session`/`Applied` — ordered submission with `opId` dedup, a join version, an atomic apply
  (all operations or none) and a journal.

When the shared trait lands in `craft-libs`, it wraps this seam; it does not re-cut the adapter.

### Change sets (`ops.rs`, `session.rs`)

A `ChangeSet` carries `id`, the author, the base `version`, an `Origin` (edit/undo/redo) and an
ordered list of `Op`s. Keys are session-scoped and derived from the runtime slide/shape ids
(`keys.rs`): a reorder does not retarget an edit, and the writer's positional renumbering never
sees them.

| operation | class | engine command |
|---|---|---|
| `slideInsert {layout, at}` | structural | `slide.new` |
| `slideDelete {slide}` | structural | `slide.delete` |
| `slideMove {slide, to}` | structural | `slide.move` |
| `shapeInsert {slide, preset, rect, text?}` | structural | `shape.insert` |
| `shapeDelete {shape}` | structural | `edit.delete` |
| `textSet {shape, text}` | command | `text.set` |

Delegation is the rule: the adapter resolves the key to the model id, puts the engine selection on
the addressed slide (so a replica whose own active slide differs applies the same operation), and
runs the command. A slide insert has no addressed slide, so it anchors the selection on the slide
before the insertion point (`at - 1`, clamped to the document): `slide.new` takes the master from
the selection, and a document-derived index resolves the same layout name to the same master on
every replica. The session also clears the engine's local "set as default" shape look, because
`shape.insert` would otherwise paint a new shape with a look that is local and absent from the
change set; a look that has to travel is a formatting operation, not part of this increment.
It never edits the model itself and never re-encodes a part it does not model.
A refused set is rolled back to the `Arc<Presentation>` taken before its first operation.

## Second increment (2026-12-08)

On top of the first increment, still one crate and no wire byte:

- **Lock-free `Texts`.** `TextInsert { shape, at, text }` and `TextDelete { shape, from, to }` are
  commands addressed by a whole-body character offset (a paragraph break is one character, RFC
  §4.4). The session rebases an offset against the journal entries accepted after its base:
  insertions at or before it push it right, a deletion before it pulls it left, a point inside a
  removed range collapses to the range's start, and ties go to the earlier operation. An
  insertion advances an offset by the length the engine writes after normalizing `\r\n`/`\r` to
  one break, and an insertion past the end is clamped against the body each set step sees and
  journaled at that effective offset, so a second caret at the end ties with the first. When a set carries several edits to one body, a
  concurrent step is moved through the earlier steps of the same set before the offsets are
  compared, so a batch keeps its order. Two people typing at one caret both keep their text, and
  an empty range is refused as `Invalid` instead of moving to another span. A whole-body
  `TextSet` that arrived after the base makes an older offset meaningless, so that step is
  `Stale` (retryable, hint = head) and the author resyncs — unless the target was since deleted,
  which is a tombstone, not a stale base (see guarantee 1). The journal records the set as
  applied (`version` = the head it was rebased onto), so a replay cannot move an offset twice.
  Preserving a concurrent insertion strictly inside an explicitly deleted range needs the CRDT
  `Texts` contract behind this address; until it lands the transform widens the deletion and
  every replica still converges on the same (removed) result.
- **Recoverable copy (guarantee 1).** When a structural step removed the addressed shape or its
  slide, a late text step is still refused as `Dead` and moves nothing, but the refusal carries
  `RecoveredText { shape, text }` — the characters the refused step typed (or the whole body of a
  `TextSet`) — so the host can offer them for pasting elsewhere. A set is atomic: if a later step
  hits a tombstone, the earlier steps are rolled back and the copy is the refused step's text; the
  author resubmits the rest. A deletion carries nothing new. The typed text is never applied to
  another object and never enters the journal.
- **Determinism.** A collaborative session disables local AutoCorrect, smart quotes and
  as-you-type lists: the same typed characters must not become different text on two replicas.

Rebase transform and offset helpers live in `src/texts.rs`; the CRDT/`Texts` contract still
arrives behind this address, not as a local fork.

## The six surfaces after this increment

1. **Session.** Ordered sets, `opId` dedup, join version and the structural base check are in.
   The scope-lock table and the lock-free `crdt.*` passthrough wait for the session contract.
2. **Presence.** Latest-wins state is in and moves no version; the host transport and the
   `craft_ui::presence::PresenceBar` projection are unchanged and out of this crate.
3. **Texts.** Whole-body `text.set` and offset-addressed `text.insert`/`text.delete` are in with
   a deterministic rebase and the deleted-scope recoverable copy (guarantee 1). The CRDT `Texts`
   contract, run formatting at an offset and table-cell text are the next step; until they land
   this address is the plug point, not a completed CRDT.
4. **The deck model.** Edits go through engine commands only; opaque content, kept parts and
   inheritance stay with the engine. File identity and session identity stay separate.
5. **Commit and the cabinet.** `Session::commit` builds the package with `deckcraft_pptx::export`
   and applies the etag compare-and-set; `Conflict` keeps the previous version. The cabinet
   callback and the desktop "save to cabinet" command remain outside this repository.
6. **Roles.** The viewer is refused at the session and still receives; the owner-only close is
   part of the seam (`Role::may_close`) and lands with the room.

## Conformance (`tests/conformance.rs`)

Ported by name and assertion from the branch's `two_clients.rs` and `restarted_room.rs`, run
headless against two `deckcraft-engine` replicas:

- two clients converge on a slide insert, a shape insert and a text set;
- a room restarted from the same file replays its journal to the same document and version;
- a structural step authored against an old head is refused (`Stale`, retryable, hint = head) and
  moves nothing; the retry on the head succeeds;
- a viewer is refused at the session (`Forbidden`) and still applies the editor's accepted set;
- a commit `409` keeps the original etag and version; a matching etag commits;
- presence is latest-wins and moves no version; a late text step on a deleted slide is `Dead`;
- two inserts at one caret both survive and the replicas converge; a delete re-based past an
  earlier insert removes the characters it meant, not the new ones;
- a late insert on a deleted shape is `Dead` with the typed text in `RecoveredText`, moves no
  version and leaves every replica's document equal; an offset edit based before a whole-body
  replace is `Stale` with hint = head.

## Deliberately not here

Grouping, z-order, formatting, tables, charts, SmartArt, media, notes, undo/redo, the CRDT
`Texts` engine, the scope-lock table, the presence transport, the web host bridge and snapshots.
They need the contract surface, not a local fork; the next increments above are the order.

## The fork base (2026-12-08)

The lint that kept the fork CI red lived in the base, not the adapter. `fork/main` now carries it
(fork PR `copoka/deckcraft#3`, merge `dcc39cb3`): `needless_bool` in `crates/hevc/src/filter.rs`
and `crates/pptx/src/opc.rs` is fixed with no behaviour change, and the push CI on `main` is green.
`gate/adapter-increment1`, rebased onto that base (`git rebase --onto fork/main 48e22031`), is
**8/8** in run `47968155044` (head `0d3b6763`) — the adapter is green once the base is fixed.

The PR branch keeps the upstream-shaped, mergeable diff: `origin/main 680f2bb9` deleted
`crates/hevc` and `crates/pptx/src/opc.rs`, so folding the base fix into #2791 would be a
modify/delete conflict. The next increment starts from `fork/main`; #2791 stays the click artifact.

## Verification

`cargo xtask ci` was not run for either increment: the build host `agents` refused the configured
key on 2026-12-07 and again on 2026-12-08 (`~/.ssh/id_craft_build` is absent and the password path
answers `Permission denied`). The branch is **ungated**; this page and `STATUS.md` record that, and
CI on the pull request is the next measurement. No `.github/workflows` file is touched
(`git diff --name-only <base>..HEAD -- .github/workflows` is empty).
