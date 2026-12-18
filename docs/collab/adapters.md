# Adapter plan: DeckCraft against the RFC-0020 contracts

This page is the source for the next pass: it records what the app-side increments deliver, which
of the six surfaces they meet and what stays for the contracts. The full inventory of the legacy
branch (`crates/collab`, `crates/collab-proto`, `crates/collab-web`, `ui-egui/collab.rs`) is in
`collab/pr16`, which remains the source and is not pushed.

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

## Third increment (2026-12-08)

On top of the second, still one crate and no wire byte:

- **Run formatting at an offset.** `TextFormat { shape, from, to, format }` applies the final
  run properties in `RunFormat` — `font`, `size`, `bold`, `italic`, `underline`, `strike`,
  `color`, `highlight`, `caps` — to the characters in `[from, to)` of a shape's body. The span is
  rebased exactly like a delete's: an insertion at or before it pushes both ends right, a
  deletion before it pulls them left, and a concurrent formatting step moves nothing. The engine's
  own `format.*` commands are the write path, so the model is formatted as the single-user path
  formats it; the step is applied only to an explicit non-empty span, never to the word at a
  caret. An empty span, a step that names no property, or a span a concurrent edit collapsed is
  `Invalid`; a span older than a whole-body `TextSet` is `Stale` with hint = head. Values are
  absolute, so the last accepted author's values stay on the shared characters and every replay
  reaches the same runs.
- **Table-cell text.** `CellSet`, `CellInsert`, `CellDelete` and `CellFormat` carry a `CellKey`
  (row, column) and address the cell's own body with the same whole-body offsets and the same
  journal rebase as a shape body. A cell step is scoped to its shape in the lock table and never
  touches the shape's own body or a neighbouring cell. A cell removed by a structural row/column
  step is a tombstone (`Dead`), and a late cell insert or whole-cell set is refused with
  `RecoveredText`, which now names the cell (guarantee 1). Like `TextSet`, `CellSet` on a live
  cell keeps the first run's formatting (the engine's `text.set`).

Run formatting and cells need no lock; they plug into the same `Session::apply` path as all other
steps, so an authoritative room and a replica converge on the same document.

## Fourth increment (2026-12-08)

On top of the third, still one crate and no wire byte:

- **The `Texts` contract behind the offset address.** `src/texts.rs` now keeps a replicated
  character sequence per body: every character gets a stable id, `born` at the version that
  inserted it and `deleted` at the version that removed it. A whole-body `TextSet`/`CellSet`
  tombstones the old sequence and appends the new one. The offset on the wire is unchanged; the
  session resolves it against the ids visible at the author's `base`, so the author's coordinates
  survive concurrent edits.
- **A deletion names characters, it does not widen a range.** The authored span is mapped to ids
  and each named id is tombstoned; a concurrent insertion strictly inside the span is not named
  and survives as its own visible run, so a delete is applied as several engine ranges when a
  new character sits between the old ones. Formatting uses the same named ids, so a concurrent
  insertion inside a formatted span is left unformatted.
- **An insertion is placed before its base successor.** Two inserts at one caret stay in arrival
  order, a batch keeps its sequential offsets, and a paste past the end lands at the end on every
  replica. The effective head-relative offset is written back into the step, so the stored journal
  replays against the head it was accepted on without a second transform.
- **Table cells share the contract.** A cell is a body keyed by `(shape, cell)`; the same ids,
  tombstones and runs apply, and a step on the shape's own body never touches a cell.

The sequence is deterministic from the ordered journal; the mature shared `craft-crdt` backend
plugs into the same address when it lands. This increment is that seam, not a second CRDT on the
wire.

## Fifth increment (2026-12-08)

On top of the fourth, still one crate and no wire byte of its own:

- **Per-actor undo and redo over the journal.** Each accepted edit records, for every object it
  touched, the exact **before** and **after** image: a whole text body (runs, formatting,
  paragraph properties), a whole top-level shape (its group, text and formatting) or a whole slide
  (layout, notes, shapes). Undo is a new ordered set that puts the before image back; redo puts the
  after image back. It is sent with `base = head` and applied through the same `Session::apply`
  path as any edit, so a replica converges on it.
- **A crossing edit refuses the undo.** Before an undo (or a redo) applies, every touched object
  must still hold the image the step left. If another participant changed one of them, the answer
  is `UndoConflict` and neither the document nor the stack moves. The rule is per object, not per
  document: two people typing in two table cells do not block each other's undo; two people
  typing in one body do. A new edit clears its author's redo branch and every other actor's redo
  entries on the objects it touched.
- **Restores are reserved.** `SlideRestore`, `ShapeRestore` and `BodyRestore` carry an exact model
  value, so an ordinary edit may not contain one (it would bypass every command's validation). A
  history move carries only restores and names the journal step it moves (`HistoryMove`), which
  lets a room that replays its journal rebuild the same stacks; a replica that joined without the
  earlier edits applies the restores and keeps no stack.
- **The text sequence follows the restore.** A restored body is a whole-body replacement for
  `Texts` too: its live characters are tombstoned at the accepting version and the new ones are
  born there, so a concurrent offset step is judged against what its author saw instead of
  landing on a fresh sequence. A restore of a shape nested in a group is a history **barrier**:
  it keeps its place in the stack (an older step is never undone across it) but cannot restore
  the nested slot exactly.
- **Exactness needs the engine's edit path.** A restore writes the model through
  `deckcraft_engine::Session::edit`, the same copy-on-write path commands use, so group refit and
  connector routing still run; the whole set is rolled back if a later operation fails. The shared
  `craft-libs` restore commands (`shape.setField`, `shape.restore`, `slide.restore`) replace this
  internal call when the contracts land without changing the wire.

## Sixth increment (2026-12-08)

On top of the fifth, still one crate and no wire byte of its own:

- **The scope-lock table (`locks.rs`).** RFC-0020's structured-command half: a TTL'd,
  refreshable, opaque [`Scope`] lock the room holds for one session. `LockTable::acquire` grants
  a free or expired scope to its new holder and extends it for the same session; a live foreign
  lock answers `LockError { holder, expires_at }` and is left untouched. `refresh` extends only a
  lock the session already holds — it is not an acquire, so a peer that lost its lock learns that
  instead of silently taking over. `release` drops one scope, `release_actor` drops every lock of
  a session and is the *session end*, never a socket close: a reconnect reacquires under the same
  identity and keeps its locks. The table has no timer — `now` is a caller-supplied tick, so the
  behaviour is deterministic and the room decides whether its clock is wall time or a counter.
- **The structured path in the session.** `Session::submit_locked` checks the room's table before
  it applies a set: every `Class::Structural` operation must be covered by a live lock the
  authoring session holds, and a set that arrives without it is `Locked` (retryable) with the
  document and the version untouched. `Class::Command` — text and table-cell offsets, run
  formatting, a restore — passes freely: that is the lock-free path, and a text step in a shape
  another session has structurally locked still applies. `Session::acquire_lock` gates a viewer
  out of a write lock; `apply_remote` never re-checks the table, because a replica applies what
  the room accepted.
- **The presence transport frame (`presence.rs`).** The socket stays outside this crate; the data
  half is here. `PresenceFrame` is the batch a peer encodes, the relay passes through opaque and
  fans out. `Presence::handoff` is the state a joining peer is handed (no journal replay);
  `Presence::merge` folds a frame latest-wins per `(actor, kind)`, ignores an older or equal tick,
  and is idempotent under duplicate or reordered frames; `publish_frame` carries one peer's own
  values and `remove_actor` drops a disconnected peer. Presence is never journaled, never in a
  snapshot and never moves the version, and it needs no edit permission — a viewer publishes too.
- **No local timer and no host.** The wall clock and the `craft_ui::presence::PresenceBar`
  projection stay with the host. The shared `craft-libs` session contract replaces the lock table
  and the frame layout without changing the seam.

## Seventh increment (2026-12-08)

On top of the sixth, still one crate and no wire byte the host owns:

- **Snapshots (`snapshot.rs`).** A [`Snapshot`] is the serialisable image of the room: the base
  document the journal starts from, that base's version, the accepted change sets after it, the
  version they reach and the cabinet etag. `Session::snapshot` takes it; `Session::restore`
  rebuilds the room by replaying the journal onto the stored base through the same `apply_remote`
  path a live replica uses, so the replicated `Texts` sequence and the per-actor undo stacks are
  rebuilt, not trusted from bytes. A restored head that does not match the image is refused as
  `Invalid`. Media payloads are named by id, never carried: the model's `MediaItem.data` is
  `#[serde(skip)]` and the room's media store serves the bytes (`PUT`/`GET /rooms/<room>/media/<id>`);
  `restore_with`/`Session::restore_with_media` installs them, `Session::install_media` fills a
  payload that lands after the image. `Session::compact` folds the journal into the base at the
  current version and re-seeds the character sequence from the head; applied ids are kept so an
  in-flight resend stays idempotent, while the per-actor history is dropped (documented loss).
- **The sink (`snapshot.rs`).** The adapter never touches the file system. `CommitSink` is the
  host's durable store (`load`/`save` of one current image); `save_session`/`load_session` and
  `Snapshot::save_to`/`load_from` put the encoded bytes behind it. `SnapshotError` carries the
  host's own error unchanged and adds only the two modes the adapter owns (encode, replay). The
  same JSON bytes go to the cabinet, sit on disk, or feed the host bridge.
- **The web host bridge (`host.rs`).** `Host` owns the authoritative room — a `Session` and the
  room's `LockTable` — and is the transport seam: `receive(peer, frame, now)` dispatches a decoded
  `HostFrame`, `welcome` answers a join with the version, the presence handoff and a replayable
  snapshot, `acquire`/`release`/`leave` carry the lock lifecycle. A join is answered with a
  `Welcome`; a business refusal (locked structural step, viewer write) comes back as `Rejected`
  rather than a Rust error, so the host relays it. `HostFrame` encodes both halves to the same
  bytes; the socket, the relay and the JWT exchange stay outside this crate.
- **Presence stays ephemeral.** It is not in a snapshot and not replayed; the join handoff and the
  fan-out carry the live values only.

## The six surfaces after this increment

1. **Session.** Ordered sets, `opId` dedup, join version and the structural base check are in;
   per-actor undo and redo are journal moves whose `UndoConflict` refusal is in. The scope-lock
   table is in as the room's structured-command gate (`LockTable` + `Session::submit_locked`); the
   shared `craft-live` contract is adopted as `ContractSession` (2026-12-12), so a submission
   crosses it as the opaque body and the lock-free path arrives as `Body::Crdt`. The shared
   `craft-crdt` backend behind `Texts` remains.
2. **Presence.** Latest-wins state is in and moves no version; the transport frame (`PresenceFrame`,
   `handoff`, `merge`) is in as the data half. The socket and relay stay outside. The participant
   panel and remote carets are in `crates/ui-egui/src/presence.rs` over a host-built projection of
   `Presence` (names, roles, slide and caret geometry); the module does not depend on the adapter,
   so the shared `craft-libs` `PresenceBar` contract can replace it.
3. **Texts.** Whole-body `textSet`/`cellSet`, offset-addressed `textInsert`/`textDelete`, run
   formatting (`textFormat`, `cellFormat`) and the `Texts` sequence behind the address are in
   with the deleted-scope recoverable copy (guarantee 1). Concurrent inserts inside a deleted or
   formatted span survive. The shared mature CRDT backend is the remaining step; the local
   sequence is the seam it plugs into.
4. **The deck model.** Edits go through engine commands only; opaque content, kept parts and
   inheritance stay with the engine. File identity and session identity stay separate. In a room
   the UI records every document-changing engine command with the copy-on-write document it
   started from and hands it to the host, which turns it into a change set (below).
5. **Commit and the cabinet.** `Session::commit` builds the package with `deckcraft_pptx::export`
   and applies the etag compare-and-set; `Conflict` keeps the previous version. A snapshot carries
   the base document, journal and etag behind a `CommitSink` (media by id, not bytes in the image),
   and `Session::compact` bounds the journal. The cabinet callback and the desktop "save to cabinet"
   command remain outside this repository; the sink is the seam they plug into.
6. **Roles.** The viewer is refused at the session and still receives. A role change on the live
   room gates the next frame (`Host::grant`), a revocation closes the participant and blocks its
   ticket (`Host::revoke`, `RoomServer::revoke`), and the owner ends the session through
   `Role::may_close` (`RoomServer::close`) — all in, see "Roles and revocation" below.
7. **The host bridge.** `Host` dispatches `HostFrame`s into the session and the lock table and
   frames the answers back; the socket, relay and JWT stay with the host.

## The presence panel and remote carets (2026-12-08)

The adapter's presence has a UI half now, in the application's UI crate rather than next to the
session: `crates/ui-egui/src/presence.rs`. `PresenceView` is the projection the host keeps up to
date: `LinkState` and version, the write gate, the local actor, a `Participant` row per peer
(actor, name, role, colour, 1-based slide, focus) and `RemoteMark`s (a selected shape's four
corners and the text caret, in slide coordinates). The host builds it from `Session::presence()`
and `RoleGate` and passes it to `show(ui, &view)` for the `participants` task-pane contents and to
`paint(painter, &view, to_screen)` for the canvas. The module depends only on `egui` and
`deckcraft-geom` — not on the adapter — so the shared `craft-libs` contract can replace the
adapter without touching the UI. It is exported but not wired into the application yet (the
adapter is not either), so single-user mode is unchanged.

- **Accessibility.** The list is `Role::List` / `Role::ListItem`; every row's accessible name is
  the participant, their role, slide and focus (`Participant::accessible_label`). Rows are
  keyboard-focusable, and Enter or Space returns a `FocusRequest` the host drains to show that
  peer's slide. A viewer sees "View only: editing is disabled."; the write refusal stays in the
  adapter.
- **Remote carets.** `paint` draws each peer's frame, caret and name label in their colour over
  the slide; it is a no-op while the projection is off.
- **Tests.** `crates/ui-egui/src/presence_tests.rs` is the kittest contract: the named list and
  rows, the view-only note, keyboard focus and Enter activation, the painted frame/caret/label in
  the peer's colour, and no panel when the projection is off.

## The in-process room and the participants pane (2026-12-08)

The host and the pane are wired into the application now, behind the `collab` feature of
`apps/deckcraft` (off by default, native only). An ordinary build is the single-user editor:
no room is opened, the participants pane command is refused and the canvas adds nothing.

- **The room.** `apps/deckcraft/src/collab.rs` opens a real `Host` — an authoritative `Session`
  and the room's `LockTable` — on a copy of the document in front of the user, and the local user
  is one `Peer`. There is no socket and no relay: a second actor joins by handing `HostFrame`s
  straight to `Host::receive`, and presence travels the same `PresenceFrame` bytes a relay will
  pass through. Each frame it publishes the local slide, selection and text caret (through the
  engine's own `caret_line`) when they change, then rebuilds the projection.
- **The pane and the canvas.** `SlideApp` carries an adapter-free `PresenceView`.
  `panels::show` renders it as the `participants` task pane through `presence::show`, and
  `canvas::show` paints remote frames, carets and name labels through `presence::paint`. A row
  activated with Enter, Space or a click leaves a `FocusRequest`; the host drains it and selects
  that participant's slide. The pane command is refused while no host can open a room.
- **Tests.** kittest cases in `apps/deckcraft/src/collab.rs` drive the real application frame and
  task pane with a second in-process actor: the named list and its rows, and the peer's caret
  painted as a 2 px line in their colour. `crates/ui-egui/src/tests.rs` covers the command gate.
- **Boundary.** The room is opened on a copy of the document; local engine commands are not
  captured into change sets yet, so the wiring is the host, the panel and the carets, not the edit
  path. The socket and the wire are the twelfth increment; the JWT exchange and the cabinet
  identity are the next step, and the
  shared `PresenceBar` and `craft-crdt` still wait for `craft-libs#3235`.

## Local engine edits as change sets (2026-12-08)

The application's own edit path now goes through the room. The UI stays adapter-free: `SlideApp`
keeps, for every engine command that replaced the document, the command id, its parameters, its
answer and the copy-on-write `Arc<Presentation>` it started from (`crates/ui-egui/src/local_edit.rs`).
A command that only moved a selection leaves the same `Arc` in place and is not recorded. The flag
is off in a single-user build and the queue is empty.

- **The translation.** `apps/deckcraft/src/collab/capture.rs` reads the difference between the
  capture's `before` and the document the command left and describes it in the adapter's `Op`
  vocabulary: `slideInsert`/`slideDelete`/`slideMove`, `slideSize` for the canvas, `shapeInsert`/
  `shapeDelete` for top-level preset shapes, `shapeGeometry` for a moved or resized top-level box,
  `shapeRotation` for its angle and flips, `shapeFill` for a solid, gradient or pattern fill (and an
  explicit no-fill or a cleared fill), `shapeOutline` for the engine's `Line`, `shapeEffects` for a
  shadow, glow, soft edge or bevel, `notes` for the speaker-notes text, `textInsert`/`textDelete`/
  `textSet` (or the cell variants) from a minimal character diff of every shape and cell body, and
  `textFormat`/`cellFormat` for a run-formatting change over a span. Rotation and flips are their own
  step because a flip mirrors the rotation: the replica flips a changed axis first and writes the
  absolute angle last, which is exactly the engine's own rule. The formatting diff compares the
  adapter's `RunFormat` subset of each run and the paragraph end mark character by character: a
  maximal span of uniform final formatting becomes one step naming exactly the properties that
  changed, with their absolute values. A span that reaches the paragraph end also ends at the
  paragraph offset, so the replica's `ed::format` formats the end mark the same way. Two commands
  queued between frames are diffed in sequence: the next command's `before` is this command's
  `after`.
- **The proof.** Before anything is submitted, a replica of the room's document applies the
  operations through the adapter and must be byte-for-byte equal to the edited document. A command
  the vocabulary cannot reproduce — a picture fill (its media is local to one document), a
  reflection, a fill overlay, a 3-D camera or material, a custom dash, an arrowhead whose width and
  length differ, a shadow with a transform the command does not name, a scaled linear gradient or a
  tile rectangle — fails the proof and the room's document is put back into the engine, with the
  refusal on the status bar, as do a slide resize that rescales content, a materialised placeholder,
  a font or colour whose final value has no `RunFormat` string form (a cleared value, a colour with
  transforms) and a shape the capture cannot name. No edit is ever shared half-way or kept local in a
  room.
- **The room is the document.** Structural sets take the room's scope lock for their scopes and
  release it after the verdict. A peer's accepted set moving the head is adopted into the engine
  before the next local edit; a local command typed on that older document is dropped with the
  adoption. The engine's own undo stack goes with a replaced document: in a room the adapter's
  per-actor history is the undo stack, and the engine would otherwise restore a document the room
  never had.
- **Tests.** The application crate's kittest/conformance cases drive real engine commands through
  the room: typing, a shape insert, a slide insert, a shape move and a resize, a rotation and a flip,
  a solid fill and its clearing, a gradient fill, an outline, a shadow and a glow, a canvas resize,
  speaker notes, the journal replay onto a fresh session, a remote text edit adopted into the engine,
  a bolded word captured as one `textFormat` step, a colour over a paragraph's last word that carries
  the end mark, a refused reflection and a refused picture fill that leave both documents equal with
  the local document restored. The adapter's own suite adds a rotation/flip convergence and its exact
  undo, a gradient and a pattern fill, an outline and an effects step with their undo, and a gradient
  and a shadow the engine cannot rebuild refused as `Invalid`. A kittest frame submits a command run
  between frames with the participants pane still up.
- **Boundary.** A picture fill, a reflection, a fill overlay, a 3-D camera or material, a custom dash
  and an arrowhead size the engine's command cannot name still fail the proof and are refused, as do
  a slide resize that rescales content and the run properties outside `RunFormat` (spacing, baseline,
  links, outlines). The JWT exchange, the cabinet identity and the shared contracts
  (`craft-libs#3235`, `craft-crdt`) are next.

## The WebSocket transport (2026-12-08)

On top of the eleventh increment, still one crate and no new workspace dependency:

- **The wire (`transport/wire.rs`).** `ClientMsg`/`ServerMsg` keep the suite server's names —
  `auth`, `welcome`, `ping`, `pong`, `left`, `error`, `close` — around an opaque `frame` whose body
  is the existing [`HostFrame`]. `Token` redacts itself in `Debug`/`Display`, so a token cannot
  reach a log, a status bar or an error. `Authenticator` is the host's verifier: signing keys and
  JWT claims stay with the host, and `Claims` names the app, the document, the role and the
  cabinet session id.
- **The client state machine (`transport/client.rs`).** `Client` is driven by bytes and logical
  milliseconds: `begin` writes `auth` with the last version, `receive` folds `welcome`, frames,
  presence and errors into events, and `tick` returns the auth frame when the deterministic
  backoff (500 ms doubling to 30 s) has elapsed. Sets authored while the socket is down wait in
  the pending queue and are resent after the next `welcome`; the room dedups them by change-set
  id, so a lost answer is a replay, not a second edit. Presence is dropped while offline, not
  queued.
- **The room dispatch (`transport/server.rs`).** `RoomServer` owns the authoritative `Host` and
  turns an auth frame into `Welcome` + the join frame; it addresses the author's `Accepted` and
  `Rejected`, and fans the other replicas' `Apply` and the presence batch out to everyone else.
  A reconnect under the same client id keeps the actor's locks; a socket close removes presence
  only, and `Leave` removes both.
- **The frames for other replicas.** `HostFrame::Apply { version, set }` is the accepted set as
  the other peers receive it; it is outbound-only on the host, and a replica applies it through
  `Session::apply_remote`, the same path the in-process room already used.
- **The sockets (`transport/ws.rs`, `transport/web.rs`).** Native is an RFC 6455 client over
  `std::net` (masked writes, ping/pong, close; SHA-1 and base64 have known-vector tests, so the
  dependency list does not grow); the browser is `WebSocket` with an `ArrayBuffer`, kept in the
  same `Link` trait, so the state machine and the conformance suite cover both. `wss://` is the
  host's TLS-terminating link, not this crate's.
- **The shared wire, measured.** The current `wordcraft-collab-server` wire is WordCraft's own
  operation document and gates the JWT on `app == "wordcraft"` (`apps/collab-server/src/lib.rs`),
  so it cannot host a deck room literally. DeckCraft speaks the same auth/welcome/error/close
  envelope with `app: "deckcraft"` and the opaque host frame; the conformance drives the same
  bytes through an in-process `RoomServer`. The relay that accepts the second app is the shared
  contract's piece (`craft-libs#3235`); nothing on this side changes when it lands.
- **The panel seam.** `Room::set_link_status` maps the transport's `Status` to the participants
  pane's `LinkState`; a kittest frame shows `Offline` and `Sync error` in the real pane. Presence
  reaches the same projection through `PresenceFrame`, the bytes the transport carries.
- **Tests.** `tests/transport.rs` runs two clients over a byte pipe: convergence of both replicas
  on one accepted set, presence fan-out and `Left`, the reconnect that resends an unconfirmed set
  and is answered `replayed`, a set queued while offline, a viewer refused `Forbidden` but
  publishing presence, an app-mismatched token refused, and a token never printed.
- **Budget.** ~1 500 changed lines including the suite; `.github/workflows` untouched.

## The JWT exchange and the cabinet identity (2026-12-08)

The thirteenth increment closes the `Authenticator` seam the transport left open. Still one crate,
still no new workspace dependency:

- **The signer and verifier (`transport/jwt.rs`).** `JwtAuthenticator` signs a compact JWS with
  HS256 (`issue`) and verifies the room's tokens (`identify`). The claims are the cabinet identity:
  `sub` (account), `sid` (cabinet session), `app`, `doc`, `role`, `iat` and `exp`. SHA-256, HMAC
  and base64url are implemented in the module with the FIPS 180-4, RFC 4231 and base64url vectors
  as unit tests, so the dependency list does not grow.
- **The refusals.** The signature is checked before the payload is parsed; a tampered signature is
  `signature`, an unsigned or non-HS256 header is `unsupported`, and a token for another app or
  document is `wrong_app`/`wrong_doc`. An expired token (`exp <= now`) is `expired` and
  non-retryable: the cabinet must issue a new one, so the client stops instead of resending it. A
  token over `MAX_TOKEN_LEN` is refused before decoding.
- **The identity is binding.** `ServerMsg::Welcome` now carries the resolved `actor` and the
  token's `expires_at`; `ClientEvent::Ready` exposes the same to the application. The room refuses
  a `Submit` whose `set.actor` is not the authenticated subject with a `Forbidden` rejection that
  moves no version, and it filters a presence batch to the peer's own actor. A socket that outlives
  its token is retired at the next frame with a retryable `Close` and a `Left`; its locks and
  presence leave with it. The cabinet `sid` is unchanged by a reconnect, so a fresh token under the
  same subject keeps the session identity.
- **The clock.** `Authenticator::identify` takes `now` in seconds since the Unix epoch, the unit of
  `exp`, and the socket loop passes the same tick to `accept`/`receive`. The in-process room's
  logical tick and the token clock are the caller's choice; the app keeps its counter.
- **Tests.** `tests/identity.rs` drives the real verifier and a real `Host`: a signed token
  round-trips into `Claims`, a tampered signature, an unsigned header, an expired token, and a
  token for another app or deck are each refused with their code; a welcome carries the actor, the
  session id and the expiry; the client records the identity; an expired token is refused at the
  door; a set authored under another actor is `Forbidden` and moves no version; a socket that
  outlives its token is closed retryably and its presence leaves; a presence publish under another
  actor is dropped.
- **Budget.** ~700 changed lines including the suite; `.github/workflows` untouched; #2791 stays at
  `dc3fa522` and `collab/integration` at `4af59be3`. **Next:** the relay/`wss` link and the shared
  contracts (`craft-libs#3235`, `craft-crdt`).

## The relay link and the lock frames (2026-12-12)

This slice gives the authoritative room its outbound half, so the cabinet can put it behind a
shared relay. Still one crate and still no new workspace dependency.

- **The envelope (`transport/relay.rs`).** `HostMsg` is what the room sends (`register`, `out`,
  `closePeer`, `ping`, `leave`) and `RelayMsg` what the relay sends back (`registered`, `peerOpen`,
  `peer`, `peerClosed`, `pong`, `error`, `close`). The app names are the shared ones — `register`,
  `peer`, `error`, `close` — and the application is an `app` claim, not a second protocol:
  `register` names the application and the document, so the same relay serves every Craft editor.
- **The relay stays opaque.** A client message travels as a JSON string inside `peer` and the room
  answers with `out { to, message }`, where `to` is the routing audience (`one`, `allExcept`,
  `all`). The relay routes between a client id and the room and never decodes a `HostFrame`; one
  client's socket cannot speak for another because every answer names its virtual socket.
- **The room behind the relay (`RelayHost`).** It owns the `RoomServer`, the endpoint (the relay
  `ws://`/`wss://` url, the cabinet's token for this host, the host id) and one `Link`. `receive`
  dispatches a relay frame; `pump` is the whole socket loop (poll, dispatch, write) when this type
  owns the link; `connect`/`tick` dial and redial on the same deterministic backoff the client
  uses. A dial is `ws://` through the crate's own `WsLink`; `wss://` is TLS termination, so a
  native host supplies a `Dial` for its TLS stack and the browser's `WebSocket` dials it natively.
  `NativeDial` refuses a secure url instead of downgrading.
- **The two tokens.** The relay verifies the room's own cabinet token at `register`; a retryable
  `close` says the ticket is stale, a non-retryable one (the `expired` refusal) leaves the room
  `Closed` and `RelayHost::refresh` is the cabinet exchange that reopens it on the next `tick`. The
  client's token is the room's to verify (`Authenticator`), so a refused identity never becomes a
  socket: the peer gets the same `error`/`close` pair a socket would send and the relay is asked to
  drop it (`closePeer`). Every peer socket is retired with the link, its presence goes, and its
  locks stay keyed on the session for a reconnect (same room, same version).
- **The lock frames (`host.rs`).** A remote peer could not take the scope lock the structured path
  needs, so `HostFrame::Lock { scope }` and `Unlock { scope }` are inbound now, answered with
  `Locked { scope, holder, expires_at }` (a live foreign holder is named, so the peer retries after
  the expiry) and `Unlocked { released }`. A viewer is refused with the usual `Rejected
  { Forbidden }`. The client's request queue carries a set or a lock, so a lock answer never pops a
  pending set; the scopes a client believes it holds are refreshed by the first frames after a
  `welcome`, which is the session-keyed lock contract over the wire.
- **Tests.** `tests/relay.rs` runs a relay double that decodes only the host's envelope: a room
  registers over a `wss://` url and two clients converge through the relay; a socket drop retires
  every peer, the redial redials only after the backoff and re-registers the same room; an expired
  host ticket leaves the room `Closed`, `refresh` plus `tick` re-registers; a viewer is refused a
  lock and a structural step while an editor takes the lock, applies the step and unlocks; a peer
  socket the relay drops takes its presence out of the panel; an unknown client token never becomes
  a socket; and the envelope round-trips with the token redacted.
- **Budget.** ~1 350 changed lines including the suite; `.github/workflows` untouched. **Next:** the
  relay implementation on the shared side (a second `app` in the common envelope, `craft-libs#3235`)
  and the shared `craft-crdt` behind the `Texts` address.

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
  replace is `Stale` with hint = head;
- run formatting at an offset converges on both replicas; a span authored before a concurrent
  insert still covers the characters it named, and a span collapsed by a concurrent delete is
  `Invalid` on a live body; a formatting step based before a whole-body replace is `Stale`;
- a concurrent insert strictly inside a deleted range survives (`"X"` remains after the named
  `"Hello"` is tombstoned) on both replicas; a concurrent insert inside a formatted span is not
  formatted;
- two clients typing in one table cell both keep their text and the other cells stay untouched;
  a cell formatting step changes only its own cell's runs; a late cell insert on a deleted table
  is `Dead` with the text and the cell in `RecoveredText`;
- an author's text insert is undone to the before image and redone, and both replicas converge on
  each set; a peer's edit in the same body answers `UndoConflict` and moves nothing, while a peer
  in another table cell does not block the undo; a whole-body set, a formatting step, a shape
  delete and a slide insert each come back from their exact image; a peer's edit of an inserted
  shape refuses the undo; a peer's edit clears the author's redo branch; a restore is refused as
  an ordinary edit; a room that replays its journal reaches the same document, version and
  per-actor history;
- a structural step without its scope lock is `Locked`, moves nothing and applies once the lock is
  taken; a second session is refused while the lock is held and takes it after expiry; a
  reconnect under the same session refreshes its lock and a refused refresh of a foreign lock
  moves nothing; a viewer cannot take a write lock; a text step applies while another session holds
  the shape lock (the lock-free path);
- a presence frame survives encode/decode, merges latest-wins and ignores a duplicate or older
  tick; a joining peer is handed the current presence and a disconnected peer is removed; presence
  never moves the version, needs no edit permission and is not replayed from the journal;
- a snapshot round-trips through its bytes and restores to the same document, version and cabinet
  etag; the restored room rebuilds the actor's history and undoes the same step as the live room;
  an image whose journal reaches another version is refused as `Invalid`; the image stores and
  loads through an in-memory `CommitSink`;
- compaction folds the journal into the base at the current version, an edit authored against the
  compacted head still applies and two rooms converge, and a compacted snapshot restores without a
  journal;
- the host bridge answers a join with the version, the presence handoff and a replayable snapshot,
  refuses an unlocked structural step as `Locked` and applies it once the lock is taken, refuses a
  viewer as `Forbidden` while letting it publish presence, and drops an actor's locks and presence
  on `Leave`; a `HostFrame` round-trips through its bytes;
- a shape box (`shapeGeometry`) converges on both replicas and comes back from its exact image on
  undo and redo; a solid `shapeFill` converges and a cleared fill leaves no explicit value; a
  canvas resize (`slideSize`) converges and is a barrier in the per-actor history (a canvas has no
  exact image), so its undo is refused rather than wrong; a `notes` text step converges, and a
  notes step on a slide a peer deleted is `Dead` and moves no version;
- a rotation and a flip (`shapeRotation`) converge and come back from their exact image, because a
  flip mirrors the rotation and a relative replay would not; a gradient fill and a pattern fill
  converge and undo to the old fill; an outline (`shapeOutline`) and a shadow-and-glow step
  (`shapeEffects`) converge and come back from their shape image; a gradient with a tile rectangle
  and a shadow with a scale the engine's command cannot rebuild are refused as `Invalid` and move
  no version.

## Deliberately not here

Grouping, z-order, paragraph and shape-level formatting, table structure (rows, columns, merges,
fills), charts, SmartArt, media, notes, the shared `craft-crdt` backend, and the relay/`wss` link
(the transport, the JWT exchange and the cabinet identity are in). They need the contract surface,
not a local fork; the next increments above are the order.

**Corrected 2026-12-13.** That list is the 2026-12-08 state, not the current one: run formatting,
notes, media by id, the shared `craft-crdt` backend, the relay link and per-user undo landed in the
sections above, and grouping/z-order as operations landed as `Op::Arrange` (the section at the end
of this file). What actually remains outside the adapter is table structure beyond cell text
(rows, columns, merges, fills), charts, SmartArt, object animation and slide transitions, and the
cabinet's commit callback/desktop save command (`Session::commit` and `CommitSink` are the seam).
Evidence per acceptance criterion: `acceptance.md`.

## The fork base (2026-12-08)

The lint that kept the fork CI red lived in the base, not the adapter. `fork/main` now carries it
(fork PR `copoka/deckcraft#3`, merge `dcc39cb3`): `needless_bool` in `crates/hevc/src/filter.rs`
and `crates/pptx/src/opc.rs` is fixed with no behaviour change, and the push CI on `main` is green.
`gate/adapter-increment1`, rebased onto that base (`git rebase --onto fork/main 48e22031`), is
**8/8** in run `47968155044` (head `0d3b6763`) — the adapter is green once the base is fixed.

The PR branch keeps the upstream-shaped, mergeable diff: `origin/main 680f2bb9` deleted
`crates/hevc` and `crates/pptx/src/opc.rs`, so folding the base fix into #2791 would be a
modify/delete conflict. The next increments are further commits on that branch (so #2791 stays the
single artifact) and are rebased onto `fork/main` only in the gate branch; nothing in the adapter
touches the deleted files.

## Verification

`cargo xtask ci` is not run on the build host: `agents` refused the configured key on 2026-12-07
and again on 2026-12-08 (`~/.ssh/id_craft_build` is absent and the password path answers
`Permission denied`). The verdict is fork CI on a gate branch rebased onto `fork/main dcc39cb3`,
so the upstream-shaped branch does not carry the fork-base lint. The third increment ran on
`gate/adapter-increment3`, head `4e6b73cc`, run `47979439051` — `8/8: fmt, pdf-deps, clippy, tests, doctests, assets, layers, wasm`. The fourth increment ran on
`gate/adapter-increment4`, head `6841e749`, run `47991844103` — all 8 steps passed. The fifth
ran on `gate/adapter-increment5`, head `4169966f`, run `48004653313` — all 8 steps passed. The sixth
ran on `gate/adapter-increment6`, head `e208448b`, run **48009772072** — **success** (font-pin plus
the gate: fmt, pdf-deps, clippy, tests, doctests, assets, layers, wasm). The seventh ran on
`gate/adapter-increment7`, head `eb4daa80`, run **`48015015729`** — **success** (font-pin and the
gate). No `.github/workflows` file is touched (`git diff --name-only <base>..HEAD -- .github/workflows` is
empty).

## The integration branch on the new upstream base (2026-12-09)

`collab/integration` (increments 1–13, `7cceecb1`) merged `origin/main` `e6817ee1` — the `craft`
shell/packaging refactor. Merge head `fe8f74a7`, pushed to the fork. The adapter code itself is
unchanged; the app wiring is re-applied on the new surfaces:

- `apps/deckcraft/src/main.rs` keeps `room: Option<collab::Room>` beside upstream's
  `app/panels/_control` and calls `tick_collab` after `SlideApp::logic`; the app crate exposes the
  `collab` feature (off by default) with the optional adapter dependency.
- `ui-egui` keeps the adapter-free projection (`presence`, `local_edit`) and the `participants`
  task pane in the new `Pane`/`PaneContent` dock; `SlideApp::run` still captures the document
  `Arc` before an engine command and queues a `LocalEdit`; the canvas paints remote marks through
  `space.view.to_screen`.
- the app's collab tests build the real window through `egui_kittest`'s `build_eframe` with an
  in-memory `Platform` (the ui-egui test harness is crate-private).

The old fork-base note is obsolete: upstream main deleted `crates/hevc` and
`crates/pptx/src/opc.rs`, so the fork-main lint fix no longer exists in the new tree. `.github`
stays at the fork line (the delivery token has no `workflow` scope); the gate branch is
`gate/collab-mainmerge` (`518f5e41`).

**Verification (2026-12-09).** The fork's Actions are disabled by GitHub ("scale of GitHub Actions
usage"; `workflow_dispatch` 422) and host `agents` still refuses the key. Local checks on the merge
head: `cargo metadata --locked`, `cargo fmt --all -- --check`, and `cargo check` for
`deckcraft-collab-adapter`, `deckcraft-ui-egui` and `deckcraft --features collab`, each including
`--tests` where they exist, pass with a local `rust-lld` and an extracted clang. The 8/8 gate
re-runs on `gate/collab-mainmerge` once the fork's Actions are re-enabled.

**Verification (2026-12-11).** The 8/8 gate ran locally on `gate/collab-mainmerge` (`518f5e41`)
through the cc channel in `.craft/orchestration/gate-env.md`: fmt, pdf-deps, clippy
(`--workspace --all-targets -D warnings`), test (2423 passed, 0 failed, 2 ignored), doctest,
assets, layers and wasm all pass. The channel additionally stages `libasound2-dev` (the merge
brought `cpal`/`alsa-sys`), a lavapipe Vulkan ICD for the `egui_kittest` render tests, and the
`craft-fonts` checkout at `37827adc` that the `ui-egui` font tests require. This supersedes the
earlier "re-runs once Actions return": the merge content is gated, and the truth branch carries it.

**Next base (2026-12-11).** `collab/integration` (`ed1f3580`) merged `origin/main` `bc784335`
(137 commits) as **`74cbb4aa`**. Three conflicts: `release.yml` keeps the truth line (`.github`
byte-identical to `ed1f3580`), and `app.rs`/`tests.rs` keep both sides at two same-anchor spots
(the seam beside upstream's standing-status API and test) — no adapter code changed. Gate branch
`gate/collab-mainmerge-bc784335` (`00f15a82`) is 8/8 locally: 2480 tests, assets 55, layers 20,
wasm 14. The lavapipe ICD now needs `/tmp/vk/root/usr/lib/x86_64-linux-gnu` on `LD_LIBRARY_PATH`
for the five `egui_kittest` render tests.

## The shared `craft-live` contract (2026-12-12)

RFC-0020's landing order item 2 landed as `storytold/craft-libs#8139` (head `bd573ed6`), still
unmerged. `crates/collab-adapter` now pins it by the ADR-0016 §3 fork rule
(`copoka/craft-libs`, rev `bd573ed6ab04b057d404bc99ec2ea3a67c9ec2da`), so the app depends on the
contract types and never on a relay implementation. `src/live.rs` is the adoption: a thin
`craft_live::Session` and `craft_live::Presence` over the room, with the internal seam left as the
compatibility layer below it.

- **Session.** `ContractSession` wraps an opened `Session`, its `LockTable` and the authenticated
  `Peer`. The contract's `SessionId` is the actor string; `join` reports the version the room
  already has and an empty tail. A `Body::Command` must hold the named scope (and `submit_locked`
  still checks every structural operation against its own scope); `Body::Crdt` is DeckCraft's
  lock-free path and refuses a structural operation. The change set is the body's payload as its
  JSON form, so no side queue exists and a relay that passes the body through can hand it to a
  replica unchanged. `acquire`/`refresh` carry the contract's per-call TTL into the lock table.
- **Roles.** `Edit` maps to `Editor`, `View` to `Viewer`, and the contract's `Comment` to `Viewer`
  because DeckCraft has no comment write primitive. `Owner` and `Editor` share `Edit`; the
  owner-only cabinet commit stays in the adapter.
- **Presence.** The contract's opaque `(kind, payload)` pair is stored in the adapter's latest-wins
  table; the bytes, the original kind and the publisher's role are kept in the value, so a
  round-trip is exact and an application-published JSON value is reported as its own bytes.
  Presence still moves no version and a viewer may publish.
- **Tests.** Five conformance cases: role mapping both ways, a structural set under its scope lock
  reaching a replica with both documents equal, a lock-free text set through `Body::Crdt`, a
  viewer refused as `ReadOnly` after it may hold a scope, and presence bytes/kind/role round-trip.

The `craft-crdt` backend behind the `Texts` address remains the next shared step; the contract
adoption does not change the document half, the journal or any inverse.

## The app's live room over the socket (2026-12-12)

The surface-7 follow-up: the host bridge's session becomes a live room the app drives itself.
`crates/ui-egui/src/collab.rs` (adapter-free) is the typed `deckcraft:session` of
`INTEGRATION.md` §6: the cabinet's `sessionId`, `wsUrl`, ticket and role, with an optional author
and name. It refuses a ticket that also appears in the url, a url that is not `ws://`/`wss://`,
and an unknown role, and its `connecting_view` puts the granted role and `Connecting` into the
participants pane's existing status line.

`apps/deckcraft/src/collab/live.rs` is the driver over the adapter's existing transport: a
`RoomFeed` (local, status, drive, publish, read_room) implemented by `ClientFeed` over `Client` +
`WsLink`, and a time-free `RoomPump`. The first tick announces the local slide, selection and
caret; an unchanged state publishes nothing; the room is read on a 250 ms cadence. A publish
failure stops the read and comes back in `Step::room` as an error, and the app maps the transport's
`Status` through `Room::set_link_status` into the pane. The web bridge hears `deckcraft:session`
from the same-origin parent; the desktop takes `DECKCRAFT_COLLAB_SESSION`. Without a session there
is no pump and the in-process room is unchanged.

The two-client test uses a MockHub channel: a real `RoomServer` over a real `Host` routes the same
bytes between Bo's and Ada's clients, so the row, the page turn and the failed publish are checked
without a socket or a sleep. **Next:** the same pump in the web app, then the shared `craft-crdt`
behind the adapter's `Texts` address.

## The document half over the same socket (2026-12-12)

`apps/deckcraft/src/collab/live.rs` now carries the document, not only the presence.

- **The replica.** `ClientFeed` holds a `CollabSession` built from the `Welcome` snapshot and
  applies every `Apply` with `apply_remote`; its document is what the application adopts, so the
  engine and the room share one document and one version. A welcome snapshot after a reconnect
  replaces both the replica and the application's document.
- **The edit path.** A captured engine command goes through the same `capture::ops_for` +
  `reproduces` proof the in-process room uses. A command-class set is submitted at once; a
  structural one is held until the room answers `Locked { holder: None }` for every scope it
  touches, then sent with the base it was authored at. A held scope, a `Rejected` or a failed
  proof is a refusal: the replica's document goes back over the edit and the status line says why.
- **One set at a time.** The feed is idle only when nothing of this side is waiting, so the rest of
  a frame's edits stay in the application's queue and are proved against the document the answered
  set produces. A set's id carries its base as well as the counter, so a client that restarts in
  the same room never reuses an id the room already holds under a different write.
- **The room on the socket.** With a live room the in-process room is closed: the socket owns the
  document and the captured edits. A fatal transport answer (`Closed`, a non-retryable `Error`)
  drops the live room and turns capture off; a launch without a session is the single-user editor
  unchanged.
- **Tests.** Four cases over the MockHub channel (notes reach the peer's replica, a structural set
  lands after the grant, a held scope refuses it and asks for adoption, a restarted client's first
  set is accepted), plus a capture case (one set submitted, the rest queued) and the refusal path
  through `Live::tick` over a recording feed.

**Next:** the same pump in the web app (`deckcraft:session` already reaches `apply_collab_session`)
and the shared `craft-crdt` behind the adapter's `Texts` address.

## The pump shared by both shells (2026-12-12)

The live-room driver left `apps/deckcraft` for `crates/ui-egui/src/collab/live.rs`, behind the UI
crate's `collab` feature; the desktop app and the browser run the same pump and neither shell owns
a copy.

- **One driver.** `SessionPump` owns the room's lifetime: it opens `Live` from the app's session on
  the open document, closes it on a document change or a fatal transport answer, keeps the read and
  publish cadence (250 ms, with a repaint request), puts the transport's `Status` in the pane's line
  and adopts a replica document or a refusal into the engine. `None` from `tick` means no session:
  the desktop's in-process room keeps its cycle and the web page is the single-user editor.
- **No platform code.** The pump names no socket: `Live::open` dials through the adapter's
  `WsLink`, which is `std::net` on native and the browser `WebSocket` on wasm32 under one name.
  `env_session` (the desktop's `DECKCRAFT_COLLAB_SESSION`) stayed in the desktop app.
- **The shells.** `App::tick_collab` calls the pump and keeps the in-process room for a launch
  without a session. `WebShell::logic` applies `take_session` as before and ticks the pump every
  logic pass. `deckcraft-web` enables `collab` by default because its only purpose is the embedding
  page; the pump is inert without `deckcraft:session`.
- **Tests.** Three pump cases in the UI crate over the in-process MockHub channel: a step carries
  the room's document (notes of a peer's accepted set) and presence (row, page, `Synced`) into the
  app; a refused publish is the pane's `Error`; a launch without a session touches nothing.
- **Layer.** `INTRA_LAYER_ORDER` now puts `collab-adapter` before `ui-egui` inside L6, and
  `cargo xtask wasm` checks the adapter (its browser link) alongside the UI crate.

**Next:** the shared `craft-crdt` behind the adapter's `Texts` address.

## Roles and revocation (2026-12-12)

The roles half of TASK.md §5, on the contract already pinned (`craft-live` `bd573ed6`) and inside
the existing envelope: no new message type and no contract edit.

- **The room's roster.** `Host` keeps `actor -> Role`. A join records the role the host resolved;
  after that the room owns it. `Host::grant(actor, role)` changes it and every frame the actor
  sends next is gated with the new role — an editor demoted to a viewer is refused at once, no
  reconnect — and a demotion releases the scope locks a viewer may not hold. The roster wins over
  a still-valid old ticket on reconnect.
- **Revocation.** `RoomServer::revoke(actor, reason)` closes every live socket of the actor with a
  non-retryable `Close`, drops its locks and presence (`Host::revoke`) and fans the presence
  removal out to the remaining peers. The revoked grant (`actor`, cabinet `sid`) is remembered, so
  the same ticket is refused at `accept` with the `revoked` auth error; a ticket the cabinet issues
  afterwards is a new `sid` and is admitted again.
- **Owner-only close.** `RoomServer::close(by, reason)` checks `Role::may_close` on the room's
  roster: an editor's request is answered with a `Forbidden` error on its own socket and changes
  nothing, while the owner's closes every socket non-retryably and the room refuses further joins.
- **Tests.** Four: a demoted editor is refused on its next frame and after a reconnect, and its
  released lock is free; a revoked editor is closed, its presence removal reaches the others, the
  old ticket is refused and a new one is admitted; a stranger's close is forbidden and the owner's
  closes the room; the `Host` roster/grant/revoke contract is a conformance case.

## The shared `craft-crdt` behind `Texts` (2026-12-12)

The adapter's replicated sequence is now the shared `craft-crdt` backend instead of a second,
local character list. The wire is unchanged: an offset is still a whole-body character count.

- **Pin.** `craft-live` stays on the content of `bd573ed6` (storytold/craft-libs#8139) and gains
  `craft-crdt` beside it from the same fork branch (`269f4327`, #8201/#345); both crates come from
  one rev, so their `craft_live` types are the same crate. No `.github` path is touched.
- **Address.** `texts.rs` names one `TextId` per addressable text — a shape body
  (`shape:<slide>.<shape>`), a table cell (`cell:<slide>.<shape>.<row>.<col>`) and a slide's
  speaker notes (`notes:<slide>`) — and `TextStore` keeps a `craft_crdt::CrdtText` per id.
- **Store.** Every insert/delete is a `craft_live::TextOp` with a causal `ElementId`; the shared
  engine merges them in any order, tombstones deletes and answers the materialised text. The
  store keeps an `(accepted version, op)` log beside it for the one question the contract does not
  ask — which ids were visible at the author's base — and `TextDraft` resolves an authored offset
  against exactly those ids.
- **Ordering.** New character counters only decrease, so a fresh id is the first child of the
  anchor immediately before the caret; a pasted run is chained and keeps its order. The render
  rule (children sorted by `ElementId`) is the shared reference engine's rule, so the store's
  projection and `CrdtText::text()` cannot disagree.
- **Notes.** A slide's notes are a `TextId` like a body. `slide.notes`, a slide restore and a
  slide/shape removal re-seed or tombstone that text at the accepting version, so notes converge
  through the same engine, and `Session::verify_texts` checks every body, cell and notes page
  against the model.
- **Tests.** The conformance suite asserts the parity (`verify_texts`) after concurrent inserts
  at one caret, a delete past an insert, a batch past a concurrent insert, a whole-body replace,
  per-actor undo/redo, a notes change and a cell undo; the adapter crate's unit tests cover the
  store, the draft and the notes id. All 111 conformance cases and the transport/identity/relay
  suites pass.

**Next:** the relay link's shared side (`craft-live-relay`) on the same pin, then a re-pin on the
merged contracts once #8139/#8201/#345 land.

## The relay's own half, on the shared `craft-live-relay` (2026-12-12)

The room's outbound half existed; this is the relay it dials. `RelayService` is the deployment's
side of the same envelope, backed by the shared backend the contracts name, so the relay a cabinet
runs is not a second implementation of a journal.

- **Pin.** `craft-live-relay` joins `craft-live` and `craft-crdt` at `copoka/craft-libs 269f4327`
  (storytold/craft-libs#8201): `crates/live` is byte-identical to the contract pin `bd573ed6` and
  the relay crate sits beside it, so its `craft_live` types are one crate with the adapter's. No
  `.github` path is touched.
- **The service (`transport/relay_service.rs`).** One application and one document: it verifies
  the room's cabinet ticket (application, document, a writing role; a viewer's host ticket, another
  document's ticket and an expired one are refused with their code), joins the room into the shared
  relay and holds one virtual socket per client id. `receive_room`/`receive_peer` take bytes and
  `take_room`/`take_peer` hand the answers back; the deployment owns the socket loop, this type owns
  none.
- **The commit.** An accepted change set is the state a replica rebuilds from, so the room marks
  its `Apply` delivery durable and sends `HostMsg::Commit` beside the routed `Out` — even when no
  peer is online. The relay appends the opaque bytes with `craft_live_relay::Relay::submit`, then
  answers `RelayMsg::Committed { sequence }`; a failed append answers `CommitFailed` with the
  position it still holds, and the sequence does not move. `RelayHost::committed()` is the durable
  point the cabinet records; `RelayMsg::Registered` carries the relay's counter, so a re-registered
  room learns where the journal stands.
- **Presence.** Not journaled, and not parsed: a presence batch is a routed answer like any other,
  so a joining peer gets the latest value from the room's welcome and later batches from the
  fan-out. The shared `Presence` store is not used at the relay because using it would mean
  decoding the payload, which the envelope forbids; presence stays the room's.
- **Opacity.** The relay decodes its own envelope and the room's ticket and nothing else. A
  client frame that is not a `ClientMsg` reaches the room and is refused there, which the suite
  asserts; the relay does not classify a frame as command or CRDT, because the adapter's own
  ordering (the room's `Session`) is the authority for this application.
- **Sockets.** A socket the room asked to close keeps its queue: the close frame the room wrote
  before the request is delivered, and nothing new is routed into it (`is_open` is false). A
  socket close from the client is a disconnect (`PeerClosed`), not a session end.
- **Tests.** Seven cases in `tests/relay_service.rs` over byte queues: a room and two clients
  converge through the real service, presence fans out and is not journaled, exactly one journaled
  set per accepted change with `Committed` reaching the room; the counter and the history survive
  a restart from the same journal and the journaled frame is the accepted `Apply`; a journal that
  cannot append refuses the commit and keeps the sequence; only a writing room with the right
  ticket registers, and a re-registration reports the counter; a non-`ClientMsg` is refused by the
  room, not the relay; an answer to an unknown socket is dropped and a closed socket stops
  receiving; the new frames round-trip.

**Next:** re-pin on merged #8139/#8201/#345 and drop the fork pin; the shared relay then needs no
adapter copy of its journal.

## The large deck (2026-12-12)

`tests/big_deck.rs` runs the room at TASK §8's scale: 126 slides that carry groups, stacking order,
pictures and link-only media, built once per test binary. A newcomer joins from the host's welcome
frame after fourteen accepted sets (424 KB over the wire, 22 ms; ten pictures share one deduplicated
payload and the links survive); fourteen undos on that long history return the original deck, and a
room restored from a mid-history snapshot undoes the same step; two clients insert, move and delete
slides while typing in a body and in a grouped shape's body, a delete/type race answers `Dead` with
the typed copy returned, and two same-caret inserts converge on both replicas. Grouping and z-order
travel as **document content**: the case asserts an untouched grouped/restacked slide is
byte-identical after join and convergence. Editing them remains in "Deliberately not here" until the
contract surface names the step.

## The committed deck opens in a reader (2026-12-12)

`tests/open_in_reader.rs` closes TASK §8's last item. Two clients author the same three-slide deck
through the session seam — Alice inserts a slide and moves one, Bob types into two bodies, the room
takes both sets and the replicas converge — and the room's document is exported with
`deckcraft_pptx::export` into a temporary `.pptx`. The file is then read twice: `deckcraft_pptx::import`
returns the same four slides and both clients' text, and, with `CRAFT_SOFFICE=1`, headless LibreOffice
converts it to a PDF (exit 0, non-empty, `%PDF`). The conversion is opt-in because only the build host
carries LibreOffice; `cargo xtask ci` without the variable still runs the import half. Measured on
`agents`: 24 326 pptx bytes → 14 291 PDF bytes in 2 425 ms (LibreOffice 24.2.7.2).

## A peer's selection and caret on the live slide (2026-12-13)

The participants pane of the hosted window listed a peer, its role and its page, but the canvas
had nothing to draw: `ui-egui`'s live `view()` set `marks: Vec::new()`, so the socket path
projected presence without the marks the in-process room already built. That left TASK's
"cursors/selections/participants visible" true only for the in-process surface.

`view()` now takes the document in front of the user and resolves one `RemoteMark` per peer on
this side's slide: the frame is the selected top-level shape's bounds (groups included, rotation
folded into the axis-aligned box), the caret is the published line in slide coordinates, and a
selection over a shape this replica does not have yet draws nothing instead of a frame at the
wrong place. The rule matches the in-process room: no marks outside the slide view and none on
another page. The test over the MockHub channel (`a_peer_selection_and_caret_reach_the_slide_as_marks`)
has Bo insert and select a shape and publish a caret; Ada's pump adopts the set, reads the room and
her `PresenceView` carries Bo's frame and caret. The projection is adapter-free; nothing on the
wire or in the adapter changed.

## Per-user undo through the host (2026-12-13)

The wire refuses a client-submitted history move by design: an undo is written from the before/after
images the room captured, never from a stack the caller proved. So a per-actor undo is the host's:
`Host::undo`/`redo` move the acting peer's stack on the authoritative session and answer with the
journaled set as an `Apply` for **every** replica, the actor's included. `RoomServer::undo`/`redo`
reach the same seam by the socket's client id and mark the apply durable, so a relay keeps it as
state.

The in-process room routes `edit.undo`/`edit.redo` there: `SlideApp::run` turns them into
`history_request` instead of moving the engine's stack (which the adopted document cleared), the
room hands the request to the host and adopts the result, and `room_undo`/`room_redo` feed the
ribbon rows. A step a peer's later edit crossed answers `UndoConflict` and moves nothing.

Tests: the host case (conformance) takes back alice's text insert while bob's notes stand, replays
it with redo and refuses a viewer; the in-process window types through the engine, has a peer write
notes, then `edit.undo` takes back only the local step and redo restores it; the MockHub case runs
two socket replicas, and the host's undo reaches both — ada's shape goes, bo's notes stay. The
hosted window's own Ctrl+Z still travels the wire, so it stays on the contract decision; nothing
here changes a frame, the adapter pin or `.github`.

## A client-requested history move (2026-12-13)

The hosted window's Ctrl+Z had no path: the room keeps the per-actor stack, the wire refused a
client-submitted restore set, and nothing let a window ask the host to move its own stack. The
contract decision is that **no `craft-live` change is needed**. The shared `craft-live::Session`
vocabulary has no history move at all — `join`, `acquire`, `refresh`, `release`, `submit`,
`leave`, and `Body::{Command, Crdt, Frame}`, where the relay carries a frame's payload unparsed —
so history is a layer above the contract, and the prohibition lives in the adapter
(`Session::submit` refuses `Origin::Undo`/`Redo` and a set carrying `history`). A history request
does not touch that rule: it names no operations, no images and no stack, only a direction.

**What the window sends.** `HostFrame::History { undo: true|false }` inside the same
`ClientMsg::Frame` envelope as every other frame, so the relay meets it as `Body::Frame` and does
not parse it. The room resolves the actor from the token, never from the payload.

**How it lands on the host seam.** `RoomServer::receive` routes the frame to
`history_move(client_id, undo, ack = true)`, the same `Host::undo`/`redo` path the cabinet's own
call uses: the acting peer's stack on the authoritative session moves, and the journaled set goes
out as a durable `Apply` to **every** replica, the author's included. The author also gets an
`Accepted` first, because its one-request counter has a request to clear and a history move is
answered without one; the client never queues or replays a history request after a reconnect —
a replay would move the same stack twice. A viewer, a spent stack or a step a later change
crossed answers `Rejected`; the client maps it to `HistoryRefused` and nothing moves.

**In the window.** While the socket owns the document, `ui-egui` keeps `room_history` on, so
`edit.undo`/`edit.redo` still become `history_request` rather than an engine move; `Live::tick`
forwards the pending request once the feed has no set of its own in flight. The ribbon rows are
enabled optimistically — the room, not the window, knows whether a step is left — and its refusal
is the status line's reason. Tests: two MockHub replicas take a client-requested undo and redo
(the peer's later notes stand), a spent stack is refused without moving the version, and a window
whose `edit.undo` travels the pump adopts the room's rollback.

## The sync server over the wire (2026-12-13)

TASK §7 asks for a separate server crate (or an app mode) and leaves the choice to the RFC. The
choice is a **separate crate, `deckcraft-collab-server`**, because the room half already exists
behind a seam: `RoomServer` takes a `ClientMsg`, dispatches a `HostFrame` into the authoritative
`Host` and names the audience of every answer. The crate is the listening half and holds no
document logic of its own — an RFC 6455 server over `std::net`, one room per listener, the JSON
`ClientMsg`/`ServerMsg` envelope a browser and a desktop already speak, and the cabinet ticket
checked by the room's own `JwtAuthenticator`. Signing and issuance stay with the cabinet.

**The listener.** One thread per connection, the room behind one mutex, each socket with its own
outbound queue so the room's lock is never held across a read or a write; a socket drains its
queue between 100 ms poll windows, which is the native link's own loop. A delivery is routed by
`Audience`; a `Close` answer is written and the socket retired; a reconnect with the same client id
registers a newer outbox and the old socket retires without touching the room (its generation no
longer matches). The first frame must be an auth: a refusal is one `ServerMsg::Error` (`expired`,
`wrong_doc`, `signature`, `revoked`, `closed`) and no join. A token outliving its `exp` is retired
by the room's own `Close { retryable: true }`, so an idle socket ages out without a timer here.

**Before the upgrade.** `GET /healthz` answers the room's version, peer count and state, and
`GET /metrics` the counters in the Prometheus text format; both are plain HTTP, behind no token,
and carry no slide, actor or token. The health answer is `503` once the owner closed the room. The
counters are atomics the socket loops bump: connections, refused, upgrades, frames and bytes in
and out, auth failures.

**Limits.** `Limits` caps concurrent connections (64 by default), an inbound frame (4 MiB) and a
request head (16 KiB). The frame cap is checked against the declared length before the payload is
allocated; a connection over the cap gets a `503` before it is spawned. Media does not travel in a
frame — it goes by id — so the frame cap is a change set's size, not a deck's.

**Tests** (`crates/collab-server/tests/room.rs`, loopback, the real client link and state machine):
two clients join through the socket and converge on the accepted set; an expired ticket, a ticket
for another document and one signed with another key are each refused with their wire code and the
room stays empty; `/healthz` and `/metrics` answer before any upgrade, a joined peer shows in both,
and an unknown path is a `404`.

## The room on disk (2026-12-13)

A restarting room must come back at the version it stopped at, so the server crate gained a
`Store`: two files in one directory, `snapshot.json` (a `Snapshot` image) and `journal.bin` (one
length-prefixed JSON record per accepted set, `{version, set}`). `Server::open` reads the store
first — a snapshot plus the records newer than its version, applied through `Session::apply_remote`,
which is the same path a joining replica follows — and only calls the opening closure when the
store is fresh, so a restart never reopens the source document. A fresh store is anchored with the
opening image before the first client joins.

**Durability.** A durable delivery (an accepted set's `Apply`) is appended and flushed with
`fsync` before it is routed to any socket; the author's `Accepted` follows it. If the journal
refuses, no peer adopts the set and the author gets `Error { code: "storage", retryable: true }`
instead of a verdict — its resend is idempotent by set id. A threshold snapshot is written every
`snapshot_after` accepted sets, taken from the room under its lock; a failed snapshot is counted
and ignored, because the journal, not the image, is the truth. The image is written to a temporary
name, flushed and renamed, so a reader never sees half an image.

**Torn tail.** A process that dies mid-write leaves a partial length header or a short payload at
the end of the journal. That record was never acknowledged, so `Store::open` truncates the file to
the last complete record and the room starts there. A zero or oversized length, a foreign header or
a complete record that does not decode is refused: skipping a hole would move the version over it.
A record at or below the snapshot's version is already inside the image and is skipped; a record
that skips or repeats a version refuses the restore.

**Compaction.** The journal only grows while the room runs, so a store can fold it into the image:
the room's current document becomes the base at the head, the image carries no journal, and the
records it covers are cut back to the header. `Store::with_compaction(n)` asks the room to fold once
`n` accepted sets follow the last image; `Server::compact` folds on demand. The image is made durable
before the records are cut, so a crash between the two leaves records at or below the image's
version, which a restore already skips. The fold holds the room lock so no set is accepted between
the image and the cut, and it only reads the session: per-actor history and the `Texts` sequence stay
live, so an undo still reaches the sets a client made before the fold.

**Idle TTL.** A room that has no socket and never accepted a set holds nothing but the opening image,
and the source document still describes it, so `Store::reap` drops such a room's files after an idle
TTL. A room that accepted a set — including one whose journal was compacted — is never dropped,
however idle. The clock is the caller's: `Server::with_idle_ttl(seconds)` sweeps when the last socket
retires, and `Server::reap(now, ttl)` lets an embedder drive it from its own tick. The live room
outlives its files: the first accepted set after a sweep writes the anchor again before it is
journaled.

**Operating surface.** `/healthz` and `/metrics` add `journalRecords`/`deckcraft_journal_records`,
`journalBytes`/`deckcraft_journal_bytes` and `imageVersion`/`deckcraft_image_version`, plus
`deckcraft_store_failures_total`, `deckcraft_snapshots_total`, `deckcraft_compactions_total` and
`deckcraft_ttl_removals_total`. Errors from the store name a path, an offset and a wire reject code —
never a record's bytes — and the crate still has no logging dependency.

**Tests** (`crates/collab-server/tests/room.rs`, loopback): a room restarted from its directory
answers `/healthz` at the recorded head, the author's next set is accepted at `head + 1`, and the
rebuilt document equals a replica that applied the same sets; with `snapshot_after = 2`, a
snapshot at version 2 plus the third record equals the full three-set replay; a torn length header
is dropped at open and the journal continues; a foreign journal and a zero-length record are
refused with an error that does not quote the file. A folded room restores to the same head as the
full replay and accepts `head + 1`; a journal folded at the second set equals the same replay; an
idle room that never accepted a set is dropped after its TTL, the live room revives its store on the
next set, and a room that holds a set keeps its files however idle.

## Media by id and its identity (2026-12-13)

TASK §7's last server item: a media asset is stored and served by its identifier, and its content is
never logged. `crates/collab-server/src/media.rs` keeps the room's directory plus `media/`, with
`<id>.bin` for the payload and `<id>.type` for the content type the uploader named. A write goes
through a temporary name, `fsync` and a rename (the type first, the payload second), so a reader sees
the old blob or the new one. A second PUT of the same id and bytes writes nothing; a restart serves
what the previous process left, because a blob's truth is its file, not a manifest.

**The route.** `PUT`/`GET /rooms/<room>/media/<id>`; the room segment must name this listener's
document. A request body is read only for a route that takes one, against `Limits::media_bytes`
(32 MiB): an announced length over the cap is refused with `413` before a byte is stored. A GET
answers the bytes with their stored type and `Content-Length`. Neither payload, type nor id reaches
a log or a counter; the counters count blobs. `Server::media_gc` drops a blob the document does not
name, and an idle sweep (`Server::reap`) removes the media with the files it drops.

**Identity.** An asset is room content, not an operating answer, so the media route is not tokenless
like `/healthz` and `/metrics`. The request must carry `Authorization: Bearer <ticket>`;
`RoomServer::identify` hands the value to the same `Authenticator::identify` the first socket frame
uses, with the same closed-room and revoked-grant refusals. A missing, expired, foreign-application,
foreign-document or foreign-key ticket is `401`; a valid viewer reads but a viewer's `PUT` is `403`;
an editor or owner uploads. The token is never echoed, logged or counted, and the route resolves
identity before it looks at the room segment, an id or a body.

**Contract seam (2026-12-13).** The ADR-0016 pin `copoka/craft-libs 269f4327` carries no shared
identity seam: `crates/live` exports `Live`/`Session`/`Presence`/`Invites`/`Conversations`/`Texts`
and has no `Authenticator` or `identify`. The identify seam is therefore adapter-local and already
public — `transport/wire.rs`'s `Authenticator`, implemented by `JwtAuthenticator` and re-exported by
the adapter. This increment reuses it through a `RoomServer::identify` accessor; no wire frame and no
contract type changed. **Contract item:** when craft-libs (#8139/#8201 or a new PR) gains a shared
identity trait, move the trait there and let the adapter re-export it; the server's call site stays
`RoomServer::identify`, and the media route needs no re-pin. Until then the pin is untouched and the
workaround is the adapter-local trait.

**Tests** (`crates/collab-server/tests/room.rs`, loopback): a PUT/GET round trip is byte for byte
with the type and length; a second PUT is the same blob; an over-cap upload is `413` and leaves no
file; a restart serves the blob; a reference sweep drops the unnamed id and keeps the named one; the
idle TTL takes the media with the room; an unauthenticated upload or fetch is `401`; a ticket for
another document and one signed by another key are `401` and write nothing; a viewer reads but its
upload is `403`; an editor's upload is stored and read back by both roles. Unknown id, another
room's path and a non-numeric id are `404`.

## The room's picture by id, not in the image (2026-12-13)

The adapter's `Snapshot` still carried every embedded payload as an `[id, bytes]` pair
(`snapshot.rs:90`), so a room image grew with its deck and a card photograph travelled inside JSON.
The bytes belong to the room's media store, which already serves them by id behind a cabinet
ticket; the image now names them and nothing else.

**The image.** `Snapshot.media` is a sorted `Vec<u32>` of the ids whose payload the base document
embeds (an id with an empty payload, a link-only asset, is not one). `Session::snapshot` takes
them; `Snapshot::encode` is the same JSON, smaller by every byte of media. An image written by an
earlier version — a list of `[id, bytes]` pairs — still decodes: the pair's payload is dropped and
its id kept, because the store is where the bytes live now. A decode never needs the store; only a
restore does.

**The restore.** `Snapshot::restore` (and `Session::restore`) rebuilds the document with
placeholders, which is what a host without a store can do. `Snapshot::restore_with` /
`Session::restore_with_media` install the payloads the caller holds for the named ids before the
journal replays. The listener's `Store::load_with_media` reads each id from the room's media
directory first, so `Server::open` on an existing room gets its pictures back without a byte in the
image; a blob that is not there yet stays a placeholder. A payload that lands afterwards — the
usual case when a client uploads an asset and then writes the change set that references it —
is installed into the live document by the media route (`RoomServer::install_media`), because a
payload is not in the document's JSON and never in a change set, so a commit or export after the
upload carries the picture.

**Tests.** `conformance.rs`: the image names the id and does not contain the payload bytes, an
image alone restores a placeholder, `restore_with` puts the payload back, an older `[id, bytes]`
image decodes to the id alone, and `install_media` fills a payload that lands after the restore.
`big_deck.rs`: the welcome frame names every embedded payload, carries no payload bytes and replays
with the store's payloads. `collab-server/tests/room.rs`: the anchor image names the picture and
holds no bytes of it, and a restart through `Store::load_with_media` puts the stored blob back into
the document.

**Boundary.** A joining replica receives ids, not bytes: the adapter's client has no media fetch,
so a hosted window shows a picture the room names only after a later increment teaches the client
`GET /rooms/<room>/media/<id>` with its own ticket. The server side is complete and the route is
already authenticated. The contract note about `Snapshot` stands: the type is the adapter's, not
`craft-live`'s, so no re-pin is involved. (The client half below closes this boundary.)

## The client fetches the room's picture by id (2026-12-13)

A replica restored from a welcome image holds a placeholder where the room named a payload, so a
hosted window drew a blank over a picture the room had. The client now fetches the id and installs
the bytes into the replica it restored.

**The route.** `MediaUrl::from_sync` derives the asset address from the session's own sync endpoint:
the scheme follows the socket (`ws` → `http`, `wss` → `https`), the socket's path and query are
dropped, and the room is one path segment (`/rooms/<room>/media/<id>`). A room id that is empty or
not one segment names no route, and the feed then simply has no pictures.

**The transport.** `MediaFetch` is the side-effect seam: `request(id)` starts one fetch, `poll()`
takes the answers that arrived since the last call, so the pump stays time-free. The desktop build
speaks plain HTTP/1.1 over `std::net` on a thread per asset, capped at the room's 32 MiB
`MAX_MEDIA_BYTES`; a `wss://` room behind TLS is fetched by the page, where `web_sys` `fetch` owns
the TLS stack, and the native fetch says so instead of pretending the address is reachable. Every
request carries `Authorization: Bearer` with the session's ticket; the ticket is never formatted into
a message, a log line or an error.

**The pump.** On `Welcome`, `ClientFeed` restores with the payloads it already holds and asks for the
ids the image names that it does not; an answer installs into the replica (`install_media`) and marks
it moved, so the caller adopts the deck with its picture. Held payloads survive a reconnect and seed
the next restore; an id in flight or already held is not asked for twice; a refused id is reported
once (the status bar says `Not shown: …`) and not retried inside the session, and the room itself
keeps working, because a missing asset is not a broken session.

**Tests.** `media.rs`: the route follows the socket scheme and drops the socket's path, and an
address with no host or a room that is not one segment is refused. `live.rs`: a welcome that names a
payload makes the replica ask for it and hold the fetched bytes; a held payload is not asked for
again; a `404` is reported once and leaves the replica on its placeholder with the session `Synced`.
`collab-server/tests/room.rs`: the adapter's fetch gets the stored blob and its type back over
loopback behind an editor's ticket, `401`s a foreign document's and an unsigned token, `404`s an
unknown id, and a replica restored from the room's image with the fetched payload holds the picture.

**Boundary.** The native build has no TLS client yet (superseded below), so a desktop whose sync
endpoint is `wss://` does not fetch media; the page does. A payload whose id the document names but
the room does not hold stays a placeholder — the route cannot invent an asset.

## The native client fetches the room's pictures through `wss` (2026-12-14)

The boundary above closed with the native TLS client. A `wss://` session's asset route is `https://`,
and the desktop now fetches it through the same trust anchors it dialed.

**The seam.** `media_fetch_over(url, token, connect)` keeps the HTTP framing, the `Authorization:
Bearer` ticket and the 32 MiB cap in the adapter and takes the caller's `MediaLink`/`MediaConnect`;
`deckcraft-collab-client`'s `Tls::media_fetch` opens the rustls stream, completes the handshake
before the first HTTP byte and hands it in, so `GET /rooms/<room>/media/<id>` travels inside the
tunnel. A plain `ws://` room keeps the default connector and the browser keeps `web_sys` `fetch`; a
`wss://` session without `DECKCRAFT_COLLAB_ROOTS` still refuses with the trust anchors named, and
none of the ticket, the certificate or the key is ever formatted into a message.

**The wiring.** `Joined` carries the fetch the dial built; `Live::open_with` hands it to
`ClientFeed::join_with`, so the identity the auth frame carries and the transport that serves the
pictures cannot drift. `a_picture_arrives_over_the_wss_tunnel` (`apps/deckcraft/tests/live_wss.rs`)
proves two windows over a real TLS listener install the exact bytes the media route serves. Code head
`f1f354b1`, gate 8/8 (2636 passed).



## The grouping and z-order contract in craft-libs (2026-12-13)

The forward item in `STATUS.md` — the shared-contract surface for grouping and z-order, which
could not be cut locally without forking the contract — is now a contract PR:
`storytold/craft-libs#8547`, branch `contract/live-structure`, one commit on `0a9d1f48` (an
ancestor of upstream `main`), `MERGEABLE`.

**What it names.** `ObjectId`/`GroupId` session keys, back-to-front `ZOrder` anchors
(`Before`/`After` a sibling, `Front`/`Back` an edge), `Place { parent, order }`,
`StructureOp::{Move, Group, Ungroup}`, an ordered `ChangeSet`, and the deterministic `Tree`
resolver with `new`/`fill_group` for projection at join.

**Conflict rules.** A placement is atomic: parent and z travel in one value, so a concurrent
reparent and reorder cannot mix and the later relay sequence wins the whole placement. An anchor
that moved to another container is `AnchorMoved` — refused and retryable, never silently appended.
A group takes the topmost member's slot and keeps the members' paint order; ungroup splices the
children back; a dissolved group id is a tombstone. A change set applies every operation or none,
and a node deleted by the app's own structural command is `UnknownNode`, never a resurrection.

**Why a new crate.** craft-libs `main` still has no `crates/live` (#8139 is open and untouched by
this pass). The vocabulary therefore lands as a dependency-free crate, independent of the session
contract; after #8139 merges an app submits these sets as `Body::Command` bytes and `craft-live`
can re-export the types. No app-local code was written in this pass.

**Gate.** `cargo metadata --locked`, `cargo fmt --check`, `cargo clippy -p craft-structure
--all-targets -- -D warnings`, `cargo test -p craft-structure` (14 passed) on `abb590bc0e`, host
`agents`, rustc 1.99.1; log
`../.craft/artifacts/20261213/deckcraft-craft-libs-structure-abb590bc0e.log`.

**Pin.** The adapter's pin stays `copoka/craft-libs 269f4327`; there is no re-pin in this pass.
#8139/#8201/#345 and `.github` are untouched.

## The app-side Arrangement (2026-12-13)

The shared vocabulary from `craft-libs#8547` now has an app-side half: `Op::Arrange` carries one
`Arrange` change per ordered set, and the session runs the engine's own `arrange.*` command on the
authority and on every replica, so the group frame, the topmost-member slot and refit stay in the
engine rather than being re-derived in the adapter.

**The vocabulary.** `ZOrder` is the contract's anchor set (`Back`, `Front`, `Before(shape)`,
`After(shape)`); `Place { parent, order }` is its atomic placement, parent and z in one value.
`Arrange` mirrors `StructureOp`: `Move { shape, to }`, `Group { members }`, `Ungroup { group }`.
Shape and slide keys are the app's own `ShapeKey`/`SlideKey`, so a reorder never retargets a step.
The types are a local mirror, not a dependency: the pin `269f4327` predates the crate, and #8547 is
open. After the re-pin the adapter can re-export or replace them without a wire change, because the
JSON names are the same.

**What each change does.** A move resolves its anchor against the document both replicas hold and
calls `arrange.reorder` with the final sibling index (`Front`/`Back` are the edges, `Before`/`After`
shift by the removal when the anchor is in front). A group takes two or more top-level siblings of
one slide, sets the selection to them and calls `arrange.group`; the engine substitutes the group at
the topmost member's slot and the members keep their paint order. An ungroup calls
`arrange.ungroup` on a group key and the engine splices the children into its slot.

**Boundaries named.** The engine has no reparent command, so `Place.parent` is checked against the
shape's current container and a different one is refused as `Invalid` (the author re-reads and
resubmits — the contract's `AnchorMoved`, retryable) instead of being guessed or appended. A move
inside a group is still supported, because the engine's `arrange.reorder` works on the list that
holds the shape. A group's id is minted by the engine (`alloc_id`) rather than carried in the
operation — the same ordered set on the same document derives the same id — so `Group` names no
`group` field; a caller addresses the new group by key after the step. A step is classified
structural (head base and a slide lock, like the other structural commands).

**Undo.** An arrangement step images the whole slide it rewrites (`Touch::Slide`), so an undo is a
slide restore and a redo puts the exact group tree back, group id included. A peer edit on the same
slide after the step makes the undo a crossing edit (`UndoConflict`) rather than overwriting it; an
edit on another slide does not stand in the way.

**Tests.** `tests/arrangement.rs`: a group is one node substitution at the topmost member's slot and
a replica sees the nesting and paint order; an ungroup splices the children back; four edge/anchor
moves converge; a child moves inside its own group while a foreign parent is refused; an undo of a
group restores it while a peer's edit on another slide survives, and a peer edit on the same slide
refuses the undo; the wire round-trips the vocabulary. The in-process room test in
`ui-egui/src/collab/live.rs` (`a_group_travels_to_the_peer_and_an_undo_keeps_the_peers_edit`) drives
the same path over `MockHub`: Ada groups, Bo sees the nesting and z-order, the room moves Ada's
history, Bo's edit on the other slide stands, and Bo follows Ada's later move to the back.

## The re-pin to the #8139/#8201 heads (2026-12-13)

The adapter now pins `copoka/craft-libs` `83724dbd` instead of `269f4327`, for `craft-live`,
`craft-crdt` and `craft-live-relay` alike.

**Ancestry check.** #8139 (`feat/live-session-contracts`) is at `a2dacd5e` and #8201
(`feat/live-relay-crdt`) at `410d71b4`. Neither head contains the other: both descend from
`bd573ed6`, #8201 adds the six commits that carry `craft-crdt`/`craft-live-relay`, and #8139's
review round adds `a5c027bc`/`a2dacd5e` on top of the same base. The two PRs are stacked by
documentation only; the branches diverged.

**Why one rev and not two.** `craft-crdt` and `craft-live-relay` name `craft-live` by
`path = "../live"`, so a pin at two revs puts two `craft_live` crates in the graph and the
relay's `Session` types stop matching the room's. Pinning all three at `410d71b4` would compile
but drop #8139's review round (`TextState::from_ops`/`ops`, the iterative renderer, the
per-round replica comparison). Instead the pin is a fork branch that merges both heads:
`copoka/craft-libs` `repin/live-8139-8201` `83724dbd`, one merge commit whose only conflicts were
`crates/live/src/texts.rs` and its conformance test, resolved by keeping the chunked state from
#8201 and adding the review round's `from_ops`/`ops` (through the same `append`) and tests. No
app-local contract change.

**Checks on the pinned rev.** On `agents` (rustc 1.99.1), in a fresh clone of the branch:
`cargo fmt --all --check`, `cargo clippy -p craft-live -p craft-crdt -p craft-live-relay
--all-targets -- -D warnings`, `cargo test` for the same three crates — **42 passed, 0 failed**.

**Checks in the adapter.** `cargo metadata --locked` (the lock removes `269f4327` and adds
`83724dbd` for all three sources), `cargo test -p deckcraft-collab-adapter` — **176 passed**, and
`cargo xtask ci` 8/8 (fmt, pdf-deps, clippy, test **2614 passed, 2 skipped**, doctest, assets,
layers, wasm) on the re-pin head, host `agents`, log
`../.craft/artifacts/20261213/deckcraft-gate-repin-83724dbd.log`.

**Boundaries and the next re-pin.** #8139/#8201/#345 stay unchanged upstream; the merge branch is
the ADR-0016 §3 pin, not a new contract. The upstream follow-up is to fold `83724dbd`'s content
into #8201's branch so the PR head itself is coherent; when #8139/#8201 (and #345, #8547) land,
the pin moves to the craft-libs merge commit in its own change. `craft-structure`
(`craft-libs#8547`) is still a separate crate and is not part of this pin.

### The #8201 head is the union merge (2026-12-13)

**The fold.** `copoka/craft-libs` `feat/live-relay-crdt` moved from `410d71b4` to `83724dbd` by
fast-forward: the merge commit's first parent is `410d71b4` and its second is `a2dacd5e`, so the
fold adds no new commit and rewrites nothing. `storytold/craft-libs#8201` now reads head
`83724dbd`, state OPEN against `main`, `MERGEABLE`. Nothing was merged into `storytold/*`.

**Checks on the PR head** (host `agents`, rustc 1.99.1, tree synced from the branch; sha1 of
`crates/live/src/texts.rs` and `crates/live/tests/conformance.rs` match the checkout):
`cargo fmt --all --check` clean, `cargo clippy -p craft-live -p craft-crdt -p craft-live-relay
--all-targets -- -D warnings` clean, `cargo test` for the same three crates — **51 passed,
0 failed** (23 `craft-live`, 9 `craft-crdt`, 19 `craft-live-relay`), log
`../.craft/artifacts/20261213/deckcraft-craft-libs-8201-83724dbd.log`.

**The 42 → 51 delta.** The 42 above was the pre-merge head's count (`410d71b4`: 14 + 9 + 19).
#8139's review round adds nine cases to `crates/live/tests/conformance.rs` (`from_ops`/`ops`
filled through the same `append`, the iterative renderer on a long parent chain, the per-round
replica comparison), so the union runs 51. The same rev is the adapter's pin, so `Cargo.lock`,
the adapter's 176 tests and the 8/8 gate are unchanged by the fold.

**Next.** The re-pin to the craft-libs merge commit once #8139/#8201/#345 land; then
`craft-structure` as a dependency instead of the local mirror.

## The craft-structure pin and where its API stops at the wire (2026-12-13)

**The pin.** `craft-structure` is a workspace dependency at `copoka/craft-libs`
`pin/structure-abb590bc` `abb590bc0e`, the unchanged head of storytold/craft-libs#8547
(ADR-0016 §3). The branch adds no commit: it carries the PR head so the fork URL can serve it.
The crate has no `craft-live` dependency, so its rev does not compete with the three live crates
on `83724dbd` and cannot put a second `craft_live` in the graph. `Cargo.lock` gains one package
and one edge; the live pin is unchanged.

**What is shared now.** A move's final index is resolved by `craft_structure::Tree`, not by local
anchor arithmetic: the slide is projected into the contract's tree (root in paint order, then each
group, outermost first, as `ObjectId`/`GroupId` nodes), the wire `Place` is mapped to the
contract's `StructureOp::Move`, and the index after the apply is what `arrange.reorder` receives.
`Group`/`Ungroup` still run the engine's own commands, so group frames, the topmost-member slot
and refit stay in one place. The new `a_move_lands_where_the_contract_tree_places_it` conformance
case builds the same tree independently and asserts that the room's ids equal the contract's
back-to-front order for edges and anchors.

**The wire did not move.** `Op::Arrange`, `Arrange`, `Place` and `ZOrder` keep their JSON —
`{"op":"arrange","change":{"change":"move","shape":{"slide":7,"shape":9},"to":{"order":
{"anchor":"after","shape":{"slide":7,"shape":11}}}}}` — and the round-trip case still checks it.

**Why the mirror is still there — two API gaps.** Adopting the contract's types as the wire would
shift bytes, so the pass stopped at the resolver instead:
1. `craft_structure::{ZOrder, Place, Node, ChangeSet}` have no serde derives and their keys
   (`ObjectId`/`GroupId`) carry no slide, while a `ShapeKey` needs one to resolve a replica's
   object. Serialising `ZOrder::Before(Node)` would produce a different shape than the current
   `{"anchor":"before","shape":{"slide":…,"shape":…}}`.
2. `StructureOp::Group { group, members }` takes an author-minted `GroupId`, but the wire names no
   id and the engine mints one on apply (`alloc_id`); adding an id to the wire is a protocol change,
   not an adapter change. `Ungroup` takes a `GroupId` too, which maps cleanly but does not remove
   the `Group` gap.
Neither is an adapter bug to route around; both need the contract or the engine to agree on the
minting rule and on a serde surface (a `serde` feature or an adapter-side conversion kept in the
contract's vocabulary). Queue item `deckcraft-craft-structure-wire-20261213` records the ask.

**Checks.** Code head `83c2a669`: `cargo test -p deckcraft-collab-adapter` — **177 passed**
(`arrangement` 7, `conformance` 114), `cargo metadata --locked` clean, and `cargo xtask ci` 8/8
on `agents` — fmt, pdf-deps, clippy, test **2615 passed, 2 skipped**, doctest, assets, layers,
wasm — log `../.craft/artifacts/20261213/deckcraft-gate-structure-83c2a669.log`.

**Next.** When #8547 lands in `main`, re-pin to the craft-libs merge commit; the wire vocabulary
is already the contract's (below).

## The contract's wire surface, and one key type for the wire (2026-12-13)

**The contract change.** `craft-structure` (`b257afb4`, storytold/craft-libs#8547, branch
`contract/live-structure` in the fork; `pin/structure-abb590bc` carries the same commit) gains an
optional `serde` feature and the group-id rule, so the two gaps that kept the app's mirror open are
closed at the contract, not routed around.

**One JSON shape.** With `serde` on: a key is its string; `Node` is
`{"kind":"object"|"group","id":"…"}`; `ZOrder` is tagged by `anchor` and names the sibling in
`shape`; `Place` is `{"parent"?,"order"}`; an op is tagged by `op` and the change set carries
`base`. The feature is off by default, so the resolver still builds with no dependency.

**A key the consumer owns.** `ZOrder<K>` and `Place<K, G>` take the consumer's key types
(`Node`/`GroupId` by default). A `.pptx` shape id repeats across slides, so the wire has always
carried the slide in the key; the adapter now writes `craft_structure::ZOrder<ShapeKey>` and
`craft_structure::Place<ShapeKey, ShapeKey>` and the contract emits the same bytes as before —
`{"anchor":"after","shape":{"slide":7,"shape":11}}`. The resolver still runs on `Node`: a move
projects the slide into `craft_structure::Tree`, and the index after the apply is what
`arrange.reorder` receives. `ops.rs` no longer defines a second vocabulary, only the two
instantiations; the round-trip case pins the JSON.

**Who mints a `GroupId`.** The authoring session mints it before it submits and the id travels in
`StructureOp::Group`; the resolver never mints, enforces single use and keeps a dissolved id
retired. `GroupId::mint(actor, ordinal)` names a fresh id for a session's own counter, so two
authors never collide. An engine that allocates ids deterministically from the applied document
(the way `alloc_id` counts) may name the id it will allocate instead — that is why the wire's
`Arrange::Group` still carries no id: the engine's id is derived from the same document state on
every replica, and a second id space on the wire would be a protocol change for no gain.

**Numbers.** `craft-structure` on the host: 17 tests with `serde`, 15 without, fmt and clippy
clean. Adapter **177 passed** (arrangement 7, conformance 114) with the re-pinned crate;
`cargo metadata --locked` clean. The gate line is in `STATUS.md`.

## Dissolved groups cross a join as tombstones (2026-12-13)

**The pin.** `craft-structure` moves `b257afb4` → `c87184c6`, the head of storytold/craft-libs#8547
(`contract/live-structure`, and `pin/structure-abb590bc` in the fork carries the same commit). The
crate is still its own dependency with no `craft-live` edge, so the four live pins are untouched
and `Cargo.lock` gains one source line, not a crate. The head adds two rules to the resolver: a
`Move` that takes a group's last child dissolves the group (as `Ungroup` would), and
`Tree::with_retired(root, retired)` projects a document together with the dissolved ids, refusing
a retired id a live replica would refuse.

**The adapter's tombstone.** A dissolved group leaves no node in the `.pptx` model, so the id has
to live beside it. `Session` keeps the set: an accepted `Arrange::Ungroup` notes its group id once
the whole set has succeeded (a refused set leaves nothing behind), and `structure_index` now
projects the slide through `Tree::with_retired`, so the resolver sees the same tombstones on every
replica.

**The image carries them.** A compacted base has no `Ungroup` left in the journal, so
`Snapshot` gains `retired` — the sorted ids, `#[serde(default)]` so an older image still decodes
(and then rebuilds what its journal names). A join is a restore, so the joining replica starts
with the room's set instead of an empty one. A `Move` whose `Place.parent` names a dissolved id,
and a `Group` naming one as a member, answer `Dead` on both sides — the room and the join refuse
with the same code and the same message, which is the conformance case in
`tests/arrangement.rs`.

**Where the app's document is richer than the tree.** An undo restores a whole slide image, group
node included, so a group id can be live again after its dissolution. The contract refuses a
retired id its root still names, and it is right to: a pure tree cannot resurrect. The adapter's
document can, so a restore drops the tombstone of every group it re-declares; the id is retired
per dissolution, not for the document's lifetime. This is the same boundary the wire has had since
`Arrange` kept the id derived (the engine mints it), recorded above.

**Checks.** Adapter **179 passed** (arrangement 9, conformance 114) on the re-pinned crate,
`cargo metadata --locked` clean. The gate and its log are in `STATUS.md`; the gate ran on the code
head, before the docs commits.

**Board.** `.github` and the live pin `83724dbd` untouched; the truth branch and #2791 carry this
record.

## TLS termination for the listener (2026-12-14)

TASK §7 names `WebSocket/TLS` as one item: healthcheck, metrics, the journal, compaction, TTL and
media by id already landed, and the missing word was TLS. The listener now terminates `wss://`
itself. Nothing in the contract moved: the room, the JSON envelope, the ticket check and the first
frame are the same bytes inside the tunnel.

**The identity.** `Tls::from_files(cert, key)` reads a PEM chain and a PEM private key
(`rustls` + `rustls-pemfile`) once at startup; `Tls::from_pem` takes the same bytes from a host's
own store. The provider is named explicitly — `rustls::crypto::ring` — instead of leaving the
choice to workspace-wide feature unification, where a second provider in the graph would make
rustls' builder a process-level decision. An error names the file and the step (`Read`,
`NoCertificate`, `NoKey`, `Parse`, `Config`) and never a byte of the key; the key is not logged,
echoed or counted.

**The tunnel.** `Server::with_tls(tls)` builds the listener; without it the listener serves plain
`ws://`. On an accepted socket the handshake completes (`complete_io` under the same 100 ms poll
window, cut at 10 s) before a single HTTP byte is parsed, and the router, the upgrade and the socket
loop run over `impl Read + Write` — `http.rs` and `frame.rs` stopped naming `TcpStream`. A failed
handshake never reaches a route: no answer, no join, one connection that never upgrades, so a
plain client is refused rather than silently downgraded. `/healthz` and `/metrics` are unchanged —
bodies, status codes and counters are the ones the plain listener serves, read inside the tunnel.
`Limits` is unchanged too: the TLS identity is a deployment input, not a per-connection limit.

**Tests** (`tests/tls.rs`, loopback): a throwaway root signs a certificate for `localhost`, the
listener reads the two PEM files and the client trusts exactly that root — the ordinary chain a
deployment has — so the tunnel is proven rather than relaxed (a single self-signed certificate used
as both leaf and trust anchor is not a path rustls' verifier accepts); `/healthz` and `/metrics`
answer inside it with the plain bodies; the upgrade answers `101` with the RFC accept key, the auth
frame is answered with the identity `ServerMsg::Welcome` and then the join `HostFrame::Welcome`,
and a second tunnel sees `peers: 1`; a plain-TCP probe on the TLS listener gets no HTTP byte and no
peer. `tls.rs` unit cases cover the missing-file error
(naming the path, not the content), a certificate where a key belongs (`NoKey`), and an empty file
(`NoCertificate`). Media over `wss://` started as the page's fetch (the native build had no TLS
client), as recorded above; increments 21 and 23 later gave the desktop its own tunnel and a fetch
for that route (below), so the boundary was the client's, not the listener's.

## The native `wss` client (2026-12-14)

The listener terminates TLS; the desktop had no client that could dial it. `crates/collab-client`
is that half, shaped after the sibling `cadcraft crates/collab-client`: a transport, an endpoint
and a cabinet test, while the state machine and the wire stay the adapter's. Nothing in the
contract or the listener moved.

**One codec.** The adapter's native `WsLink` gained `dial(url, connect)`: the caller opens the byte
stream (a plain socket or a TLS tunnel) and the same RFC 6455 worker masks, answers pings and treats
a close as a disconnect over it. `ReadWrite` (Read + Write + a read timeout) is the seam, so the
adapter still owns every frame and there is no second codec. `WsLink::connect` keeps its `ws://`
contract and now refuses `wss://` with a named error instead of dialling port 443 in the clear.

**The TLS dial.** `deckcraft_collab_client::Tls::from_pem` reads the deployment's root bundle,
names the ring provider explicitly (as the listener does) and dials `wss://` through
`WsLink::dial`. The handshake completes before the first HTTP byte; a failure is a closed link and
no auth frame is written. The stream forwards the worker's read timeout to the socket underneath,
so the poll window and a partial TLS record behave exactly as on a plain socket.

**The endpoint.** `Endpoint` is the window's place — `url`, `token`, `client_id`, `doc` — with the
token redacted from `Debug`. `connect(Some(tls))` dials `wss://`, `connect(None)` a plain `ws://`,
and `client()` builds the adapter's `Client` for the next slice; the adapter's `Client`,
`ClientEvent`, `Status`, wire types and backoff constants are re-exported so an application has one
import for the client half.

**Tests.** `crates/collab-client/tests/it/cabinet.rs` (3, loopback): a throwaway root signs the
listener's certificate for `localhost` and two clients dial `wss://` with HS256 tickets — the
second joins with the room's snapshot and adopts an accepted set, and both replicas rebuild one
deck; a dropped socket reconnects under the same window id after the adapter's backoff and authors
at version 2; an expired ticket, a foreign document and a foreign signature are each refused with
their code over the same tunnel. Five unit cases cover the endpoint's scheme/redaction and an empty
trust bundle.

**Boundary.** The browser host still owns its `WebSocket`. Media did not stay outside this tunnel
for long: the pump's own dial (next section) and `Tls::media_fetch` (increment 23, below) put
`GET /rooms/<room>/media/<id>` on the same trust bundle, so a secure desktop fetches its pictures
over `wss://` too. This slice itself only proves the transport and the cabinet's join.

## The desktop dials its own `wss` room (2026-12-14)

The pump opened every host-bridge session through the adapter's plain link, so a deployment behind
the listener's TLS could serve the browser (whose page owns `wss://`) but not the desktop. This
slice closes that: the desktop dials the listener itself.

- **The dial seam.** `SessionPump` takes an optional `Dial` — a closure from a `HostSession` to the
  `Client` and `Link` it writes to. Without one, nothing changes: `Live::open` still uses the
  adapter's `WsLink`, which is the browser `WebSocket` on wasm32 and the native plain socket
  elsewhere. `Live::open_with` and `ClientFeed::join` take the pair an embedding dialed, so the
  identity the auth frame carries and the endpoint the tunnel was opened from cannot drift.
- **The desktop's dial.** `SessionPump::deployment()` builds an endpoint for each session (url,
  ticket, actor, room) and dials it through `deckcraft-collab-client`: `ws://` plainly, `wss://`
  through the deployment's own trust bundle, whose path is `DECKCRAFT_COLLAB_ROOTS`. The bundle is
  read when a secure room opens, so a plain room and a launch without a session never touch it; a
  missing variable or unreadable bundle is a named refusal on the status bar, never a plain dial
  and never a token. `apps/deckcraft/src/main.rs` builds exactly this pump; the web shell keeps
  `SessionPump::default()`.
- **The trust file.** `Tls::from_file` reads the same PEM bundle `Tls::from_pem` takes, and its
  read error names the path and the failure, never a byte.
- **Tests.** `apps/deckcraft/tests/live_wss.rs` (2, loopback, HS256): a throwaway root signs a
  `localhost` certificate for the deployment's own listener, two windows each own a context and a
  `SlideApp`, join over `wss://` and show `Synced`; an edit inserted by one is accepted by the room
  and reaches the other as the same deck, and the pane lists the peer. A secure session built with
  no trust bundle is refused with "trust anchors" on the status bar rather than a clear-text dial.
  The test waits on `SessionPump::joined()` (the room's snapshot is in the window) as well as on
  `Synced`, because the adapter reports `Synced` at the auth welcome, one frame before the snapshot.

**Boundary.** The media fetch rides the same tunnel: `Tls::media_fetch` opens the deployment's trust
bundle for `GET /rooms/<room>/media/<id>`, and `a_picture_arrives_over_the_wss_tunnel` proves both
windows install the bytes the route serves (increment 23, above). On the web the page keeps its own
`fetch`; a plain `ws://` room keeps the default native connector.

## The format surfaces left for the shared contract (2026-12-15)

TASK §2 names slides, shapes, text, z-order and groups, tables, charts, media, animations and
transitions as sync units. The adapter now carries slides (insert/delete/move), top-level shapes
(insert/delete, box, rotation/flips, fill, outline, effects), text (shape and table-cell bodies with
run formatting), `Op::Arrange` (group/ungroup/z-order), slide size, speaker notes, media by id,
per-user undo, presence, roles and the transport. Through increments 1–8 of the §2 slice
(2026-12-15..2026-12-18) it also carries slide playback settings, table structure and properties,
chart data/options and type changes with parts by id, per-index animation and `transition.applyAll`,
SmartArt structural edits and new picture bytes uploaded to the room's media store (dated sections
below). No TASK §2 surface is outside the adapter any more; the single open item is the one re-pin
of the four `craft-*` crates after craft-libs #8139/#8201/#345/#8547 land, with no wire change.
This section keeps the per-format maps written before each slice (what the engine owns: model,
`.pptx` serialization, commands), the adapter's current surface under "Adapter today", and the
shared-contract asks still owed under "Structured commands and scope locks the contract still
owes". No new contract pin or `.github` change came with any of these increments.

### Tables

- **Model.** `ShapeKind::Table(Table)`: `Table { cols: Vec<f64> (pt), rows: Vec<Row { height, cells }>,
  style, first_row, first_col, last_row, last_col, band_row, band_col, rtl, background }`; `Cell
  { text: TextBody, fill, borders: [Option<Line>; 4], diag_down, diag_up, margins, anchor, grid_span,
  row_span, h_merge, v_merge, vertical, anchor_ctr, horz_overflow }`. Merges are a span on the
  origin cell plus covered flags on the others; `Table::normalize` keeps the grid consistent and
  `MAX_CELLS` (100 000) caps a table. Table-style definitions the file carries live on
  `Presentation.table_styles` (`TableStyleDef`), while `Table.style` names a built-in or a file GUID.
- **Serialization.** Slide `a:tbl` plus `ppt/tableStyles.xml`; round-trip cases are
  `crates/pptx/tests/it/corpus_kinds.rs` (tables), `table_styles.rs`, and `malformed.rs` (over-cap table
  warns on import and is refused on export).
- **Commands.** `insert.table`; `table.insertRowAbove`/`insertRowBelow`, `insertColumnLeft`/`Right`
  (`keepWidth`), `deleteRow`/`deleteColumn`, `merge`, `split`, `style`, `options`, `cellFill`,
  `borders`, `cellMargins`, `cellAlign`, `distributeRows`/`Columns`, `columnWidth`, `rowHeight`,
  `drawLine`, `eraseLine`; `table.selectCells` is `noundo`. Cell text is edited through the ordinary
  text commands and is already shared as `Op::CellSet`/`CellInsert`/`CellDelete`/`CellFormat`.
- **Adapter today.** Cell text and its run formatting (`CellKey`, lock-free `cell:` body keys inside
  the shape's scope) plus the table's own structure and properties since 2026-12-15:
  `Op::TableStructure` under the table lock and `Op::TableProperty` with exact values (see "Table
  structure and properties are shared" below).

### Charts

- **Model.** `ShapeKind::Chart(Box<Chart>)`: `Chart { kind: ChartType, title, categories, series:
  Vec<Series>, legend, legend_entries, data_labels, gridlines, axis_titles, style, palette, fills,
  hole_size, gap_width, overlap, vary_colors, axis bounds/unit/log/format, combo secondary axis,
  subtotals, category_levels, quartiles, up_down_bars, bin_count, bin_size, … }`. Unmodelled options
  are kept in `raw: Option<String>`, and an oversized chart may be `verbatim` with `raw` plus
  `kept: ChartKept { rels, parts }`; `ChartPart { name, content_type, bytes }` holds the embedded
  workbook, styles and drawings. `Series` carries per-series formatting and data labels.
- **Serialization.** Chart XML part and its package parts (embedded workbook, style/drawing parts);
  round-trip cases are `crates/pptx/tests/it/corpus_charts.rs`, `chart_embed.rs`, and `kept_parts.rs`.
  The embedded workbook is part bytes, already outside the slide XML.
- **Commands.** `insert.chart`; `chart.type`, `chart.data` (`categories`, `levels`, `series` keeping
  series formatting by position), `chart.options` (title, legend, data labels, gridlines, palette,
  histogram bins, waterfall subtotals, quartiles, up/down bars, text colour). All three chart edit
  commands act on the selected shape (or `id?`).
- **Adapter today.** Chart *data* and *options* joined the shared vocabulary on 2026-12-17 (see
  "Chart data and options are shared" below), and a type change is `Op::ChartType` — structural on
  the chart's own shape scope, explicitly resetting the options the new type cannot carry (see
  "Chart type changes are shared" below). Per-series styling and other chart fields still fail
  the capture proof. Kept package parts are addressed by media id next to the document's media
  and their bytes are excluded from snapshots.

### SmartArt

- **Model.** A SmartArt graphic is a group `Shape` with `diagram: Option<Diagram>`:
  `Diagram { kind, nodes: Vec<DiagramNode { text, level, picture: Option<MediaId>, assistant,
  title }>, style, colors, imported, layout_id, layout_xml, style_xml, colors_xml }`; the group's
  children are regenerated from the outline. Unmodelled SmartArt without a fallback is
  `ShapeKind::Opaque { xml, preview: Option<MediaId>, label, parts: [(rel id, rel type, MediaId)] }`,
  and `PhType::Diagram` is the placeholder type.
- **Serialization.** Diagram data/layout/style/colour parts and the materialised slide shapes;
  `crates/pptx/tests/it/smartart.rs` covers the round trip. Picture nodes reference media by id
  (already the room's media store); `Opaque.parts` also references media by id.
- **Commands.** `insert.smartArt`; `smartArt.nodes` (query), `setNodes`, `addNode`, `removeNode`,
  `promote`, `demote`, `layout`, `style`, `colors`, `picture`, `fromText`, `toText`, `toShapes`.
  Layout/style/colour edits and `fromText` regenerate the group's children and return their new
  `ids`; `toText`/`toShapes` replace the graphic with another shape kind in place.
- **Adapter today.** The diagram edits are shared through `Op::SmartArt { shape, change }`
  (`shape:<slide>.<shape>` of the diagram group, `Class::Structural`, since 2026-12-17): the
  outline (`setNodes`/`addNode`/`removeNode`/`promote`/`demote`), `layout`/`style`/`colors`,
  picture nodes by `MediaId` and the conversions `fromText`/`toText`/`toShapes`. Every replica runs
  the engine's exact `smartArt.exact` command, which regenerates children with deterministic
  minted ids (`ShapeId` derived from the group and the layout ordinal, the `GroupId::mint`
  pattern) and derives a conversion's new shape id from the converted shape. Picture bytes stay
  in the document's media store; a new picture whose bytes are not in the document is refused by
  the proof.

### Animations

- **Model.** `Slide.animations: Vec<Animation>` is the flat, ordered list the Animation Pane shows.
  `Animation { shape: ShapeId, class: Entrance|Emphasis|Exit|Path|Media, effect, option, start:
  OnClick|WithPrevious|AfterPrevious, duration_ms, delay_ms, repeat, rewind, text_build, paragraph,
  path, trigger: Option<ShapeId>, amount, color, preset_id, preset_subtype, after, sound:
  Option<MediaId>, smooth_start, smooth_end, bounce_end, auto_reverse }`, with the `ANIMATIONS`
  preset table in `crates/model/src/anim.rs`.
- **Serialization.** The `.pptx` writer builds the nested timing tree from the flat list and the
  reader flattens it back (`crates/pptx/tests/it/corpus_kinds.rs`, `anim_auto_reverse.rs`,
  `parent_delays.rs`, `trigger_steps.rs`, `media_timing.rs`). Sounds are media by id.
- **Commands.** `animation.set` (replaces the selected shapes' animations), `add`, `remove` (by
  index or by shapes), `move` (index → index), `timing`, `options`, `clear`, `painterApply`; queries
  `animation.list`/`animation.get`. Engine side effects: deleting a shape strips its animations and
  clears triggers that point at it (`cmd/edit.rs`), duplicating a slide remaps shape ids
  (`cmd/slide.rs`); `capture_step` already turns a shape delete that touches animations into a
  history barrier so undo is refused rather than lying.
- **Adapter today.** The whole list is shared through `Op::Animations` (`slide:<key>`, `Class::Command`,
  since 2026-12-15), written exactly by `slide.playback` — `preset_id`/`preset_subtype`, `trigger`,
  `text_build` and `sound` included. Per-index commands (`set`/`add`/`remove`/`move`/`timing`/
  `options`/`clear`) are structural `Op::AnimationEdit` steps on `slide:<key>` (since 2026-12-17):
  the slide lock serializes index shifts and the engine's `animation.exact` writes final values,
  refusing an index out of range, an unknown shape/trigger/sound or a list over the cap. Shape
  deletes can still change the list as an engine side effect, which is why that step is a barrier.

### Transitions

- **Model.** `Slide.transition: Option<Transition>`; `Transition { kind, option, duration_ms,
  advance_on_click, advance_after_ms, sound: Option<MediaId>, sound_loop, stop_sound, raw:
  Option<String> }`, with the `TRANSITIONS` effect table in `crates/model/src/anim.rs`. Unmodelled
  transition XML is kept in `raw`.
- **Serialization.** Slide `p:transition` (`crates/pptx/tests/it/transition_xml.rs`,
  `media_export_audio.rs`; embedded FLAC sounds export as PCM WAV with the 64 MiB cap).
  `slide.inspect` already answers `transition` and `animations`.
- **Commands.** `transition.set`, `options`, `timing` (duration, onClick, after), `sound`
  (builtin/path/data/none/stopPrevious/loop), `applyAll`, query `transition.list`. They act on the
  selected slides or `index?`; `applyAll` touches every slide.
- **Adapter today.** The whole `Option<Transition>` is shared through `Op::Transition`
  (`slide:<key>`, `Class::Command`, since 2026-12-15), written exactly by `slide.playback`; `raw`
  XML, sound id, loop/stop and advance flags round-trip, and a transition step leaves the animation
  list untouched. `transition.applyAll` is one presentation-scoped command-class
  `Op::TransitionApply` carrying the final transition of every slide it names (since 2026-12-17);
  a named slide that is gone is `Dead`. `Slide` images already carry transition and animations
  through insert/delete/move/restore.

### Structured commands and scope locks the contract still owes

The adapter's contract has `Class::Structural` (requires a live lock on the operation's `Scope`),
`Class::Command` (lock-free), and opaque string scopes `presentation`, `slide:<key>`,
`shape:<slide>.<shape>` (`contract.rs`, `locks.rs`, `Session::submit_locked`). `craft-live` at the
current pin carries `Body::Command` (a named scope + opaque application JSON), `Body::Crdt`, and
the acquire/refresh/release lock calls; it does not yet define a structured-command vocabulary,
the scope kinds, or the shared restore commands (still adapter-local `SlideRestore`/`ShapeRestore`/
`BodyRestore`).

**Status on 2026-12-18 (truth `f1dc3e5f`).** Every surface row below is implemented in the
adapter on these existing classes and opaque scopes (increments 1–8 of the §2 slice; dated
sections below): table structure and properties, chart data/options and type with parts by media
id, per-index animation and `transition.applyAll`, transition/animations, SmartArt structural
edits, and new picture bytes through the room's media store. The contract asks (1)–(5) below
remain open in `storytold/craft-libs`; the pins stay `83724dbd`/`c87184c6` and `.github` is
untouched. The single open item is one re-pin of all four crates (`craft-live` #8139,
`craft-crdt`/`craft-live-relay` #8201, `craft-crdt` Texts #345, `craft-structure` #8547) to the
craft-libs merge commit once those PRs land; it is a lockfile move, no wire change.

| Surface | Scope key | Class and structured commands | Conflict rule / image |
|---|---|---|---|
| Table structure | `shape:<slide>.<shape>` (the table) | Structural: insert/delete row/column, merge/split, draw/erase line; Command on the same scope: style, options, cellFill, borders, cellMargins, cellAlign, row/column size, distribute | Grid indices shift, so structural edits serialize under the table lock; property edits carry exact cell/table values. Cell text stays the lock-free `cell:` body path. Undo image is the table shape image (already exists). Needs a cell-range address in the contract and deterministic merge normalization. |
| Chart | `shape:<slide>.<shape>` | Command: `chart.data`, `chart.options` (whole-value replacement); Structural: `chart.type` (`Op::ChartType`, explicitly resets incompatible options) | Last accepted wins on chart data/options; type change under the shape lock. `raw`/`kept` bytes are addressed by id outside the op and excluded from snapshots, like media. |
| SmartArt | `shape:<slide>.<shape>` (the diagram group) | Structural: `smartArt.setNodes/addNode/removeNode/promote/demote`, `layout/style/colors/picture`, and conversions `fromText/toText/toShapes` (`Op::SmartArt`) | The adapter's exact `smartArt.exact` mints regenerated children deterministically from the group id and ordinal (conversions from the converted shape's id) and picture nodes reference media by id; `fromText`/`toText` replace the shape in its slot and image both shape keys for undo. A deterministic id-minting rule and media-by-id store still belong in the shared contract. |
| Animation | `slide:<key>` (one list per slide) | Command: whole-list `Animations`; Structural: per-index `AnimationEdit` (set/add/remove/move/timing/options/clear) | Whole-list replace is the minimal convergent wire; the adapter chose the slide lock for per-index index shifts (2026-12-17). Shape/trigger ids validate against the slide; the shape-delete side effect must belong to the same structural step for exact undo. |
| Transition | `slide:<key>`; `applyAll` → `presentation` | Command: set/options/timing/sound carrying the whole `Option<Transition>` (sound as `MediaId`) | Whole-value replace is convergent (last accepted wins); `applyAll` is a presentation-scoped set of per-slide values. `raw` round-trips. |

Contract asks, in order: (1) a shared structured-command envelope beside the opaque body — command
name, typed params with serde, declared scope kind (`presentation`/`slide`/`shape`, with cell bodies
as a sub-key), class, and the exact inverse/restore command; (2) shared scope kinds and the rule
"structural commands lock their scope, command-class stays lock-free, `applyAll`/slide
insert-delete-move are presentation-scoped"; (3) one id-minting rule for objects created by an
apply (SmartArt regenerated shapes, table cells/rows on insert, chart parts); (4) bytes out of
operations and snapshots (chart parts, SmartArt layout/style XML parts, transition sounds) via the
media-by-id store; (5) caps/validation on list payloads (animation count, chart data size, diagram
nodes) so a structured command cannot carry an unbounded document.

### Minimal next slice (≤1500 lines): slide playback settings

**Status (2026-12-18): delivered.** The slice shipped 2026-12-15 ("Slide playback settings are
shared" below); the follow-on slices named in "Then" shipped 2026-12-15..2026-12-18 (tables,
chart data/options, per-index animation and `applyAll`, chart type, SmartArt, new picture bytes
through the room's media store). This remains the historical plan for that first slice.

The smallest coherent surface is the two slide-level fields: **transition and animations**. It is
one slide field pair, one existing scope (`slide:<key>`), no new model type, no new media path
(sound is already a `MediaId`), and the `.pptx` round trip is already tested. It also gives the
contract its first slide-scoped structured command without needing a new lock kind.

- **Wire.** `Op::Transition { slide, transition: Option<Transition> }` and `Op::Animations { slide,
  animations: Vec<Animation> }` (model types already derive serde), both `Class::Command` on the
  slide scope, like `Op::Notes`: whole-value/list replacement, deterministic last-accepted-wins,
  no lock-table change. Validation refuses a sound id absent from the document, animation shape or
  trigger ids not on the slide (or an animation list over the cap) as `Invalid` without moving the
  version.
- **Apply.** The replica applies the exact value. Replaying through `transition.*`/`animation.set/
  add` is lossy: `raw` transition XML, `preset_id`/`preset_subtype`, `trigger`, `text_build` and
  `sound` on an animation are not rebuilt by those commands. Either a thin engine command
  (`animation.replace`/`transition.replace`, or one `slide.playback` setter) writes the exact
  fields through `Session::edit`, or the adapter uses the restore path's exact write; the slice
  keeps engine validation and adds the command if `Session::edit` is not exposed for this shape of
  edit.
- **Capture and undo.** `capture.rs` diffs `slide.transition` and `slide.animations` between the
  before and after documents and emits the two ops; the proof replays them onto a replica and
  requires byte equality. The step touches the slide (the `Notes` pattern), so undo restores the
  slide image and a concurrent peer edit on the same slide is `UndoConflict`; a shape delete that
  strips animations stays a barrier.
- **Budget.** ~700–950 changed lines including tests: adapter ops/session/validation ~200,
  optional engine exact-write command ~80 + tests ~80, capture/+proof ~160, conformance cases
  (round-trip JSON, converge, invalid refused, undo exactness, snapshot/compaction replay, sound
  media by id) ~300–400, docs ~60 — well under 1500, no new pin, no `.github` change.
- **Then.** Tables structure (the largest, ~900–1300 lines, shape-scoped structural commands);
  charts (~500–800, command-class data/options plus parts-by-id); SmartArt (~600–1000, structural
  diagram command with id minting). Each waits for the corresponding contract item above; none
  needs an app-local protocol.

### Slide playback settings are shared (2026-12-15)

- **Wire.** `Op::Transition { slide, transition: Option<Transition> }` and `Op::Animations { slide,
  animations: Vec<Animation> }`, both `Class::Command` on `slide:<key>` like `Op::Notes`:
  whole-value/list replacement, deterministic last-accepted-wins, no lock-table change. A sound id
  absent from `document.media`, an animation `shape` or `trigger` id not on the slide, or an
  animation list over `MAX_ANIMATIONS` (1000) is refused as `Invalid` without moving the version.
- **Exact write.** The new engine command `slide.playback` (`index?`, `transition?` as a value or
  `null` to clear, `animations?` as a list or `[]`) writes the exact fields through one
  `Session::edit`. `raw` transition XML, `preset_id`/`preset_subtype`, `trigger`, `text_build` and
  `sound` survive, and a transition-only step leaves the animation list untouched (and vice versa);
  `transition.*`/`animation.set`/`add` stay lossy and are not on the shared path.
- **Capture, proof, undo.** `crates/ui-egui/src/collab/capture.rs` diffs both slide fields and
  emits the two ops; the proof requires byte equality of the replica document. The step touches
  the slide image, so undo restores it exactly and a peer edit on the same slide is `UndoConflict`;
  a shape delete that strips animations stays a barrier.
- **Tests.** `crates/engine/src/cmd/slide.rs` (2 unit cases: exact values/clear and refusals
  including the cap), `crates/collab-adapter/tests/conformance.rs` (5: wire round trip, converge
  with rich values and independent fields, undo/redo + crossing conflict, invalid refusals + dead
  slide, snapshot/compaction replay with sound by id), `crates/ui-egui/src/collab/live.rs` (2:
  `transition.set`/`animation.add` capture as the two ops; a rich transition/animation list
  survives the other field's edit through the proof).
- **Boundary.** No new contract pin and no `.github` change. Per-index animation commands and
  `transition.applyAll` remain outside; they need the list-index/scope rules named in the contract
  asks above.



### Table structure and properties are shared (2026-12-15)

- **Wire — structural.** `Op::TableStructure { shape, change }` carries `InsertRow { at }`,
  `DeleteRow { at }`, `InsertColumn { at, from_right, keep_width }`, `DeleteColumn { at }`,
  `Merge { from, to }`, `Split { cell }`, `DrawLine { from, to }` and `EraseLine { at, tol }`. It is
  `Class::Structural` on the table's own `shape:<slide>.<shape>` scope, so a structural set is
  accepted only under that lock and at the head version; `DrawLine`/`EraseLine` points are
  table-local. The replica runs the engine's own `table.*` commands, so merge normalisation (the
  engine grows an overlapping merge over the existing spans), column templates (`from_right` /
  `keep_width`), draw/erase geometry and grid shifts are derived identically on every replica.
  Validation refuses an out-of-range index, an impossible neighbour, a bad merge/split or a
  non-finite point as `Invalid` without moving the version.
- **Wire — properties.** `Op::TableProperty { shape, change }` carries exact final model values:
  `Style`, `Options` (all six booleans), `CellFill` (per-cell `Option<Fill>`, gradient/pattern
  included), `Borders` (four sides plus diagonals), `CellMargins` (`Option<[f64; 4]>`),
  `CellAlign` (`EffectChange<Anchor>` and `EffectChange<Align>` for the paragraph alignment),
  `ColumnWidth`, `RowHeight`, `DistributeRows` and `DistributeColumns`. It is `Class::Command` on
  the same table scope (lock-free); applying a step twice or after a concurrent property step
  reaches the same cells and sizes.
- **Exact write.** The new engine command `table.cellFormat` (`{id, cells: [{cell, fill?,
  borders?, diagDown?, diagUp?, margins?, anchor?, paragraphAlign?}]}`) writes those cell fields
  exactly, with an explicit `null` clearing an optional field and an unknown key, an empty list or
  a cell outside the table refused before anything moves. Style, options, column/row sizes and
  distribute run the existing `table.style`, `table.options`, `table.columnWidth`,
  `table.rowHeight` and `table.distribute*` commands.
- **Cell text stays lock-free.** `CellSet`/`CellInsert`/`CellDelete`/`CellFormat` keep their
  `cell:<slide>.<shape>.<row>.<col>` body ids on the lock-free path. A structural table step
  re-seeds every cell body at the accepting version, so a same-set cell step addresses the new
  grid, an offset authored before the step is `Stale` instead of landing on shifted cells, and a
  cell removed by the step is `Dead`.
- **Capture, proof, undo.** `crates/ui-egui/src/collab/capture.rs` derives the structural
  row/column/merge/split edit and every property op from the before/after table diff; the pencil
  and eraser points come from the command's own parameters converted to table-local coordinates.
  A table-derived shape box change travels with the table op (no separate `ShapeGeometry`), and a
  structural step owns all cell bodies of its table so the text/format diff skips them; the proof
  still requires byte equality. The step touches the table shape image, so undo/redo restores it
  exactly (`ShapeRestore`) and a later peer edit on the same table is `UndoConflict`.
- **Tests.** Engine 1 unit case (`crates/engine/src/tests.rs`: exact values, clearing with `null`,
  bad patches refused without changing the document); adapter conformance 4 cases
  (`crates/collab-adapter/tests/conformance.rs`: wire/class/scope, lock gating + row/column shift
  + deterministic merge grow + undo conflict, exact property values + lock-free cell text +
  snapshot replay, invalid steps and stale pre-shift offsets); `ui-egui` 2 cases
  (`crates/ui-egui/src/collab/live.rs`: every structural and property table command captured
  through the proof, pencil/eraser table-local capture and convergence).
- **Contract boundary.** The pin (`craft-live`/`craft-crdt`/`craft-live-relay` at `83724dbd`,
  `craft-structure` at `c87184c6`) has no structured-command envelope, scope kinds, cell-range
  address or shared inverse/restore command. Tables are therefore implemented inside the existing
  `Class::Structural` and opaque `Body::Command` shapes — no app-local protocol layer, no new pin
  and no `.github` change. The exact contract gap stays the ask listed above: one structured
  command envelope with typed params, declared scope kind (a cell-range sub-key for these ops),
  shared restore commands, and one id-minting rule.
- **Boundary.** No application UI change and no dependency pin move. Chart data/options
  (`table`-style exact command class) is the next format slice; the one four-crate re-pin waits
  for craft-libs #8139/#8201/#345/#8547 to land.

### Chart data and options are shared (2026-12-17)

- **Wire.** `Op::ChartData { shape, data }` carries the whole data grid — categories, outer
  category levels and each series' name/values — and `Op::ChartOptions { shape, options }` the
  whole exposed option set (title, legend, data labels, gridlines, palette, histogram bin count
  and size, waterfall subtotals, quartiles, up/down bars, text colour), plus the final per-series
  data labels and legend entries when the step's side effects cleared them. Both are
  `Class::Command` on the chart's `shape:<slide>.<shape>` scope (lock-free, deterministic last
  accepted wins). Series formatting stays out of the payload and is preserved by position, and
  `chart.type` (which can drop incompatible options) remains a structural slice of its own.
- **Exact write.** The new engine command `chart.exact` (`{id, data?, options?}`) writes both
  values in one `Session::edit` — it keeps each existing series' formatting by position and
  clears `raw` like the ordinary `chart.data`/`chart.options` commands, so the document round-trips
  exactly instead of rebuilding through the lossy per-option commands. Validation refuses unknown
  keys, more than `MAX_LEVELS` (16) category levels, more than `MAX_CHART_POINTS` (1,000,000)
  data points, a zero/oversized `binCount` (over `MAX_BINS`), a non-positive or non-finite
  `binSize`, an out-of-range subtotal point or a `seriesDataLabels` list that does not name one
  value per series — all as `Invalid` without moving the version.
- **Parts by media id.** `ChartPart` gains an optional `MediaId` (`media`) and keeps its runtime
  `bytes` out of JSON whenever the part is addressed by one (an older manifest's inline array
  still decodes and is preserved). Importing a `.pptx`, loading the native format and opening a
  session assign every part a document id (in walk order, from the same counter as media), so a
  `Snapshot` names the part's payload in `snapshot.media` next to media items instead of carrying
  its bytes. The room's media store serves it by the same route (`PUT`/`GET
  /rooms/<room>/media/<id>`), `install_media` fills either a media item or a chart part, the
  listener's seed writes `embedded_payloads()` into the store, and `media_gc` retains chart part
  ids as referenced.
- **Capture, proof, undo.** `crates/ui-egui/src/collab/capture.rs` diffs the chart's data fields
  and exposed option fields (including the `dataLabels`/`textColor` side effects on series labels
  and legend entries) and emits the two exact ops; the proof requires byte equality on a replica.
  A chart step touches the chart shape image, so undo/redo restores it exactly (`ShapeRestore`)
  and a crossing peer edit on the same chart is `UndoConflict`. A chart change outside these
  fields (e.g. `chart.type`) emits nothing and the proof refuses it.
- **Tests.** Engine 1 unit case (`crates/engine/src/tests.rs`: exact data/options, formatting and
  clearing, every refusal leaves the document unchanged); adapter conformance 4
  (`crates/collab-adapter/tests/conformance.rs`: wire/class/scope, converge with formatting
  preserved + undo/redo + crossing conflict, chart parts by media id through snapshot/restore and
  a late upload, invalid steps and dead slide); `ui-egui` 2
  (`crates/ui-egui/src/collab/live.rs`: every data/option command captured as its exact op with
  parts kept out of the payload, and chart parts staying by id while an unshared `chart.type`
  change is refused). Also the format/native tests were updated for assigned part media ids
  (package bytes unchanged; loaded JSON names ids instead of carrying bytes).
- **Boundary.** No new contract pin (pins stay `83724dbd`/`c87184c6`) and no `.github` change.
  SmartArt remains outside (`chart.type` joins in the next section); the one four-crate re-pin
  waits for craft-libs #8139/#8201/#345/#8547 to land.

### Per-index animation edits and transition Apply To All are shared (2026-12-17)

- **Wire.** `Op::AnimationEdit { slide, edit }` carries `AnimationEdit`: `Set { index, animation }`,
  `Add { animation }`, `Remove { index }`, `Move { index, to }`, `Timing { index, timing }`,
  `Options { index, options }`, `Clear`. It is `Class::Structural` on the slide's `slide:<key>`
  scope — index edits shift the list, so the slide lock serializes them and the set is accepted at
  the head. `Timing` carries every timing field as a final value (`start`, `durationMs`,
  `delayMs`, `repeat`, `rewind`, `trigger`, `smoothStart`, `smoothEnd`, `bounceEnd`); `Options`
  carries the final effect option, text build and path. `Op::Animations` stays the whole-list
  command wire for `slide.playback`. `Op::TransitionApply { slides }` is a `Class::Command` on the
  `presentation` scope: one presentation-wide set of final per-slide `Option<Transition>` values
  (`SlideTransition { slide, transition }`), last accepted wins per slide.
- **Exact write.** New engine command `animation.exact` (`{index?, edit}`) writes each per-index
  change through one `Session::edit` and refuses an out-of-range index, an animation shape or
  trigger id not on the slide, an animation sound absent from the document, an `Add` at the
  `MAX_ANIMATIONS` cap or an unknown edit as an error without touching the model. `Timing`'s final
  fields keep every untouched field of a rich animation (`presetId`/`presetSubtype`, `sound`,
  `paragraph`, path, `amount`…); `Set`/`Add` write the whole model value. `Op::TransitionApply`
  writes each named slide through the existing exact `slide.playback` setter, so `raw`, sound, loop
  and advance flags travel unchanged and a named slide that is gone is `Dead`.
- **Capture, proof, undo.** `crates/ui-egui/src/collab/capture.rs` turns an `animation.*` command
  into its per-index `AnimationEdit` steps (with a generic exact list transform as fallback for
  multi-shape commands) and a `transition.applyAll` command into one presentation-scoped
  `TransitionApply` step; `slide.playback` keeps the whole-list `Op::Animations`. The proof
  requires byte equality on a replica. Both steps image every touched slide, so undo/redo restores
  it exactly and a crossing peer edit on any touched slide is `UndoConflict`; a shape delete that
  strips animations stays a barrier.
- **Tests.** Engine 2 (`crates/engine/src/cmd/animation.rs`: exact add/set/move/timing/options/
  remove/clear with rich values, refusals for unknown shape/trigger/sound, bad index, the cap and an
  untouched document); adapter conformance 4 (wire/class/scope, slide-lock requirement + stale +
  converge + exact rich fields + snapshot/compaction, presentation-scoped apply-all with undo/redo
  and crossing conflict, invalid steps + dead slide + cap); `ui-egui` 3 (each `animation.*`
  command captured as its `AnimationEdit`, `transition.applyAll` as one `TransitionApply`, and the
  rich playback value surviving through the proof).
- **Boundary.** No new contract pin (pins stay `83724dbd`/`c87184c6`) and no `.github` change.
  SmartArt remains outside; the one four-crate re-pin waits for craft-libs
  #8139/#8201/#345/#8547 to land.

### Chart type changes are shared (2026-12-17)

- **Wire.** `Op::ChartType { shape, kind }` carries the typed model `ChartType` on the chart's own
  `shape:<slide>.<shape>` scope and is `Class::Structural`: a type change drops type-specific
  options, so the shape lock serializes it and a replica applies it at the head. An unknown kind
  does not decode.
- **Exact write.** The engine's `chart.exact` now also takes `type` beside `data`/`options`: it
  deserializes the typed kind and runs the shared deterministic `Chart::set_type` (the same
  setter the ordinary `chart.type` command uses), which explicitly resets the options the new
  type cannot carry — histogram/Pareto `binCount`/`binSize`, waterfall `subtotals`, treemap/
  sunburst `categoryLevels`, box-and-whisker `inclusiveQuartiles`, stock `upDownBars` and a combo's
  per-series kinds/secondary axis — applies the vary-colours/gridlines rule and clears `raw`. An
  unknown or absent type, or a non-chart shape, is refused as `Invalid` without moving the
  version; a gone chart is `Dead`.
- **Capture, proof, undo.** `crates/ui-egui/src/collab/capture.rs` emits one `ChartType` step for a
  kind change and diffs data/options against what that step deterministically leaves behind, so
  the reset is not echoed as a second options op; the proof requires byte equality. The step
  touches the chart shape image, so undo/redo restores it exactly (`ShapeRestore`) with the old
  incompatible options and `raw`, and a crossing peer edit on the chart is `UndoConflict`.
- **Tests.** Engine 1 (`crates/engine/src/tests.rs`: `chart.type` and exact `type` reset every
  incompatible option, keep data and series formatting, refuse an unknown/empty type and a plain
  shape without changing the document); adapter conformance 3 (wire/class/scope + unknown kind
  decode refusal, shape-lock requirement + stale + converge + exact reset + undo/redo + crossing
  conflict, dead slide/type step refusal); `ui-egui` 1 new case plus the updated data test
  (`crates/ui-egui/src/collab/live.rs`: `chart.type` captured as one structural `ChartType` step
  with the reset proved and kept parts staying by id and out of the op).
- **Boundary.** No new contract pin (pins stay `83724dbd`/`c87184c6`) and no `.github` change.
  SmartArt remains outside; the one four-crate re-pin waits for craft-libs
  #8139/#8201/#345/#8547 to land.


### SmartArt structural changes are shared (2026-12-17)

- **Wire.** `Op::SmartArt { shape, change }` carries the typed model `SmartArtChange` on the
  diagram group's own `shape:<slide>.<shape>` scope and is `Class::Structural` under the shape
  lock. The variants are the outline (`SetNodes { nodes }`, `AddNode { index?, position, text }`,
  `RemoveNode { index }`, `Promote { index }`, `Demote { index }`), the style/layout/picture
  (`Layout { kind }`, `Style { style }`, `Colors { colors }`, `Picture { index, media }` — media
  by `MediaId`, `None` resets) and the conversions (`FromText { kind }`, `ToText`, `ToShapes`).
  Converting from text names the source text shape's key; `toText`/`toShapes` name the diagram
  group. The node list is capped at `MAX_DIAGRAM_NODES` (1000).
- **Deterministic id minting.** The engine derives a regenerated child's `ShapeId` from the
  diagram group's id and the child's layout ordinal (a splitmix hash into a reserved range below
  `i32::MAX`), so the same outline edit produces the same child ids on every replica without
  touching `presentation.next_id`; conversions derive the replacement shape's id from the
  converted shape's id (`GROUP_ORDINAL`/`TEXT_ORDINAL` domains). A derived id already in use in
  the document is refused instead of guessed, so two replicas never disagree when a foreign edit
  takes the same id.
- **Exact write.** New engine command `smartArt.exact` (`{id, change}`) validates the typed
  change (a diagram group/top-level shape, a valid layout/style/colours, node indices in range,
  the node cap, a picture `MediaId` present in the document's media, and text for `fromText`) and
  writes the whole change in one `Session::edit`, regenerating the group's children
  deterministically and syncing typed child text into the outline first. An unknown layout,
  style, colour, index, missing media, non-diagram shape or bad conversion is refused as
  `Invalid` without moving the version; a deleted slide or shape is `Dead`. Ordinary
  `smartArt.*` commands share the same deterministic minting, so the local edit and the replica
  proof agree.
- **Capture, proof, undo.** `crates/ui-egui/src/collab/capture.rs` turns each `smartArt.*`
  command into its `SmartArt` step (`setNodes` carries the final normalized nodes; the others
  carry their final command values; a picture carries the resulting media id, never bytes) and
  detects `fromText`/`toText` conversions by the shape replacement in a top-level slot, covering
  both shapes so the plain shape diff neither deletes nor re-inserts them. The proof requires
  byte equality on a replica. Every outline/layout step images the diagram group shape, so undo
  and redo restore the exact group (children and diagram included) and a crossing peer edit on
  the diagram is `UndoConflict`; a conversion images both the old and the new shape. The step
  re-seeds the regenerated children's text bodies at the accepting version (a reused deterministic
  child id gets its new text sequence; a removed body is tombstoned), and an older offset on a
  regenerated child is `Stale`.
- **Tests.** Engine 1 (`crates/engine/src/tests.rs`: every exact change writes and mints the same
  ids across regenerations, conversions replace in place, every bad change refuses without
  changing the document); adapter conformance 4 (`crates/collab-adapter/tests/conformance.rs`:
  shape-lock requirement + stale + deterministic ids independent of `next_id` + undo/redo +
  crossing conflict, layout/style/colours/picture with media by id + compaction replay,
  `fromText`/`toText`/`toShapes` with undo/redo, invalid cases and dead slide); `ui-egui` 2
  (`crates/ui-egui/src/collab/live.rs`: outline/layout/style/colours/picture capture as one
  structural step each through the proof with picture bytes out of the op, and the conversions
  captured as their replacement steps).
- **Boundary.** Picture bytes are not carried in the op: a picture node names a `MediaId` the
  document's media store holds (a room seeded with the asset or an identical media item already
  in the document); adding brand-new picture bytes from one client needs the media PUT path and
  is refused by the proof. No new contract pin (pins stay `83724dbd`/`c87184c6`) and no `.github`
  change; the one four-crate re-pin waits for craft-libs #8139/#8201/#345/#8547 to land.

### New picture bytes share by media id through the room's store (2026-12-18)

- **Wire.** `Op::PictureInsert { slide, media, name, content_type, descr, rect, crop }` carries the
  `MediaId` a new picture's bytes are stored under (`PUT /rooms/<room>/media/<id>`) and the
  picture's metadata; the change set never carries the bytes. It is `Class::Structural` on the
  slide's `slide:<key>` scope: the new shape id is minted from the document counter at the head.
  `descr`/`crop` default (empty / zeros).
- **Exact write.** New engine command `insert.pictureExact` writes the media inventory entry by
  the step's id (an empty placeholder when absent, reusing an existing entry) and appends the
  picture shape. A new entry consumes the media id from the document counter exactly as the
  author's `add_media` did (`next_id = max(next_id, id)`), so the following `add_shape` mints the
  same shape id on every replica; the name follows the engine's auto-name rule. Media 0, an empty
  name, a non-image content type, a missing/non-finite rect and a bad crop are refused as `Invalid`
  without moving the version; a deleted slide is `Dead`.
- **Upload.** `MediaFetch` gained `put`/`poll_puts` (native threads over the existing connector —
  plain or the deployment's TLS tunnel — and the page's `fetch`): the authoring replica uploads
  `(id, content_type, bytes)` to `PUT /rooms/<room>/media/<id>` behind the same bearer ticket as a
  fetch, and `RoomFeed::submit_media` sends the set only after the store accepted every payload; a
  refused upload rolls the edit back. `capture::uploads_for` derives the payloads from the after
  document for `PictureInsert` steps whose id the before document did not already hold.
- **Replica, store, replay.** A peer applies the step, sees the new id in the document and asks
  its own `MediaFetch` for it; `install_media` fills the placeholder, and held payloads are
  installed into the replica after an accepted set. `Snapshot.media` now names every non-link
  media item (a placeholder included) and every chart part addressed by id; `restore_with_media`
  installs payloads the base names before the replay and any id a journal step creates after it.
  The listener's `Store::load_with_media` fills journal-created placeholders from the room's store
  after the replay, and the live listener fills them at dispatch, so the live document, the
  journal and the store agree.
- **Capture, proof, undo.** `crates/ui-egui/src/collab/capture.rs` emits `PictureInsert` for a new
  picture shape and the proof compares the replicas' JSON (media bytes are out of the model's JSON),
  so the bytes are excluded while the media id, metadata, box and crop are proved byte for byte.
  The step images the new shape, so undo removes it and redo restores it (the media entry stays for
  redo); a peer's later edit of the picture is `UndoConflict`.
- **Tests.** Engine 1 (`insert.pictureExact` consumes/reuses the media id, auto-name, bad input);
  adapter conformance 3 (wire/class/scope + decode defaults; lock requirement + stale + converge +
  install by id + snapshot/journal/compaction replay + undo/redo + crossing conflict; invalid and
  dead slide); `ui-egui` 3 (capture/proof/uploads; live upload before the step with a peer fetch;
  refused upload rollback); collab-server 1 (client PUT through the adapter to a real listener,
  viewer/foreign refusals, replay hydration, media GC, restart, GET by id).
- **Boundary.** Replacing an empty placeholder shape by `insert.picture` and picture fills stay
  refused by the proof; only a new top-level picture is shared. No new contract pin (pins stay
  `83724dbd`/`c87184c6`) and no `.github` change.
