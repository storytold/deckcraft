//! Conformance cases for the first adapter increment, ported from the branch's own suite
//! (`collab/pr16` `two_clients.rs`/`restarted_room.rs`): two clients converge, a restarted room
//! replays its journal, a stale structural step is refused, a viewer is refused and still
//! receives, and a commit `409` keeps the original.
//!
//! The cases run headless, without a socket, against `deckcraft-engine`; the assertions are about
//! the document and the version, not about a transport message.

use std::sync::Arc;

use deckcraft_collab_adapter::{
    CellKey, ChangeSet, Class, CommitError, CommitSink, EffectChange, EffectsValue, FillValue, Host, HostFrame, LockTable, Op, Origin, Peer,
    Presence, PresenceEntry, PresenceFrame, PresenceKind, RejectCode, Role, RunFormat, Scope, Session, ShapeKey, SlideKey, Snapshot, load_session,
    save_session,
};
use deckcraft_engine::Session as Engine;
use deckcraft_model::style::{Dash, Glow, Gradient, GradientShape, GradientStop, Line, LineCap, Shadow};
use deckcraft_model::{ColorRef, Fill, Presentation, Rgba, ShapeKind, TextBody};
use serde_json::json;

/// A two-slide deck would hide the title-slide placeholder; seed one blank slide with a text box,
/// the shape the branch's `deck()` fixture uses.
fn seed() -> Presentation {
    let mut engine = Engine::with_new();
    let title = engine.doc().expect("doc").doc.slides[0].id;
    engine.execute("slide.new", &json!({"layout": "blank", "at": 1})).expect("blank slide");
    engine.execute("slide.delete", &json!({"ids": [title.0]})).expect("drop the title slide");
    engine.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 200, 100], "text": "Hello"})).expect("text box");
    engine.doc().expect("doc").doc.as_ref().clone()
}

/// A fresh engine holding exactly `document`: the restarted-room fixture.
fn engine_with(document: &Presentation) -> Engine {
    let mut engine = Engine::with_new();
    {
        let state = engine.doc_mut().expect("doc");
        state.doc = Arc::new(document.clone());
        state.history = Default::default();
        state.selection.slide = 0;
        state.selection.shapes.clear();
        state.selection.text = None;
    }
    engine
}

fn session_from(document: &Presentation) -> Session {
    Session::new(engine_with(document)).expect("session")
}

fn first_slide(document: &Presentation) -> (SlideKey, ShapeKey) {
    let slide = &document.slides[0];
    (SlideKey(slide.id.0), ShapeKey::new(slide.id, slide.shapes[0].id))
}

fn json_of(document: Option<&Presentation>) -> serde_json::Value {
    serde_json::to_value(document.expect("document")).expect("serialise")
}

fn text_of(document: &Presentation, key: ShapeKey) -> String {
    let slide = document.slides.iter().find(|slide| slide.id.0 == key.slide).expect("slide");
    let shape = deckcraft_model::find_shape(&slide.shapes, deckcraft_model::ShapeId(key.shape)).expect("shape");
    shape.text.as_ref().map(deckcraft_model::TextBody::text).unwrap_or_default()
}

fn bounds_of(document: &Presentation, key: ShapeKey) -> [f64; 4] {
    let slide = document.slides.iter().find(|slide| slide.id.0 == key.slide).expect("slide");
    let shape = deckcraft_model::find_shape(&slide.shapes, deckcraft_model::ShapeId(key.shape)).expect("shape");
    let boxed = shape.xfrm.expect("a box").bounds();
    [boxed.x0, boxed.y0, boxed.x1 - boxed.x0, boxed.y1 - boxed.y0]
}

fn notes_of(document: &Presentation, slide: SlideKey) -> String {
    document.slides.iter().find(|s| s.id.0 == slide.0).expect("slide").notes.text()
}

/// The same one-slide deck, with a 2×2 table instead of a text box: the table-cell path.
fn seed_table() -> Presentation {
    let mut engine = Engine::with_new();
    let title = engine.doc().expect("doc").doc.slides[0].id;
    engine.execute("slide.new", &json!({"layout": "blank", "at": 1})).expect("blank slide");
    engine.execute("slide.delete", &json!({"ids": [title.0]})).expect("drop the title slide");
    engine.execute("insert.table", &json!({"rows": 2, "cols": 2, "rect": [100, 100, 400, 100]})).expect("table");
    engine.doc().expect("doc").doc.as_ref().clone()
}

fn table_key(document: &Presentation) -> ShapeKey {
    let slide = &document.slides[0];
    ShapeKey::new(slide.id, slide.shapes[0].id)
}

/// One body's text, by shape or by table cell.
fn body_of(document: &Presentation, key: ShapeKey, cell: Option<CellKey>) -> TextBody {
    let slide = document.slides.iter().find(|slide| slide.id.0 == key.slide).expect("slide");
    let shape = deckcraft_model::find_shape(&slide.shapes, deckcraft_model::ShapeId(key.shape)).expect("shape");
    match (cell, &shape.kind) {
        (Some(cell), ShapeKind::Table(table)) => table.cell(cell.row as usize, cell.col as usize).expect("cell").text.clone(),
        (None, _) => shape.text.clone().unwrap_or_default(),
        _ => panic!("the fixture is not a table cell"),
    }
}

fn cell_text_of(document: &Presentation, key: ShapeKey, cell: CellKey) -> String {
    body_of(document, key, Some(cell)).text()
}

/// The characters whose runs carry `bold`, in body order: what a formatting step actually covered.
fn bold_text(body: &TextBody) -> String {
    body.paragraphs.iter().flat_map(|p| p.runs.iter()).filter(|r| r.props.bold == Some(true)).map(|r| r.text.as_str()).collect()
}

#[test]
fn two_clients_converge_on_slide_and_text() {
    let document = seed();
    let (slide, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let mut replica = session_from(&document);
    let set = ChangeSet::new(
        "alice:1",
        0,
        "alice",
        vec![
            Op::SlideInsert { layout: "blank".into(), at: 1 },
            Op::ShapeInsert { slide, preset: "ellipse".into(), rect: [400.0, 100.0, 120.0, 100.0], text: Some("Hi".into()) },
            Op::TextSet { shape, text: "Edited by Alice".into() },
        ],
    );

    let accepted = server.submit(Role::Editor.into(), set.clone()).expect("the authoritative room applies");
    assert_eq!(accepted, deckcraft_collab_adapter::Applied { version: 1, replayed: false });
    let remote = replica.apply_remote(set).expect("the replica applies the same set");
    assert_eq!(remote.version, accepted.version);
    assert_eq!(json_of(server.document()), json_of(replica.document()), "two replicas hold one document");
}

#[test]
fn a_restarted_room_replays_the_journal() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    server.submit(Role::Editor.into(), ChangeSet::new("alice:1", 0, "alice", vec![Op::TextSet { shape, text: "first".into() }])).expect("text step");
    server
        .submit(
            Role::Editor.into(),
            ChangeSet::new(
                "alice:2",
                1,
                "alice",
                vec![Op::ShapeInsert {
                    slide: SlideKey(document.slides[0].id.0),
                    preset: "ellipse".into(),
                    rect: [400.0, 100.0, 120.0, 100.0],
                    text: None,
                }],
            ),
        )
        .expect("structural step");

    let journal = server.journal().to_vec();
    let mut restarted = session_from(&document);
    for set in journal {
        restarted.apply_remote(set).expect("the journal replays");
    }
    assert_eq!(restarted.version(), server.version());
    assert_eq!(json_of(restarted.document()), json_of(server.document()));
}

#[test]
fn a_structural_step_authored_against_an_old_head_is_refused() {
    let document = seed();
    let slide = SlideKey(document.slides[0].id.0);
    let mut server = session_from(&document);
    server
        .submit(Role::Editor.into(), ChangeSet::new("alice:1", 0, "alice", vec![Op::SlideInsert { layout: "blank".into(), at: 1 }]))
        .expect("first insert");

    let stale = ChangeSet::new("alice:2", 0, "alice", vec![Op::SlideInsert { layout: "blank".into(), at: 1 }]);
    let refused = server.submit(Role::Editor.into(), stale).expect_err("the slide list moved");
    assert_eq!(refused.code, RejectCode::Stale);
    assert!(refused.retryable);
    assert_eq!(refused.hint, Some(1));
    assert_eq!(server.version(), 1, "a refused step moves nothing");

    server
        .submit(Role::Editor.into(), ChangeSet::new("alice:3", 1, "alice", vec![Op::SlideMove { slide, to: 1 }]))
        .expect("the same author retries against the head");
    assert_eq!(server.version(), 2);
}

#[test]
fn a_viewer_is_refused_at_the_session_and_still_receives() {
    assert_eq!(Role::from_host("commenter"), Role::Viewer, "the host's commenter maps to a viewer");
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let mut viewer = session_from(&document);
    let edit = ChangeSet::new("victor:1", 0, "victor", vec![Op::TextSet { shape, text: "should not land".into() }]);
    let refused = server.submit(Role::Viewer.into(), edit).expect_err("a viewer cannot write");
    assert_eq!(refused.code, RejectCode::Forbidden);
    assert_eq!(server.version(), 0);

    let accepted = ChangeSet::new("alice:1", 0, "alice", vec![Op::TextSet { shape, text: "from the editor".into() }]);
    server.submit(Role::Editor.into(), accepted.clone()).expect("editor writes");
    viewer.apply_remote(accepted).expect("a viewer receives the accepted set");
    assert_eq!(viewer.version(), 1);
    assert_eq!(json_of(viewer.document()), json_of(server.document()));
}

#[test]
fn a_commit_conflict_keeps_the_original() {
    let document = seed();
    let mut session = Session::with_etag(engine_with(&document), None).expect("session");
    let first = session.commit(None, "etag-1").expect("the first commit");
    assert!(first.bytes.starts_with(b"PK"), "the cabinet gets a .pptx package");
    assert_eq!((first.version, first.etag.as_str()), (0, "etag-1"));

    let conflict = session.commit(Some("etag-0"), "etag-2").expect_err("the file moved outside the session");
    assert_eq!(conflict, CommitError::Conflict { expected: Some("etag-0".into()), current: Some("etag-1".into()) });
    assert_eq!(session.commit_etag(), Some("etag-1"), "a 409 does not accept the new etag");

    let second = session.commit(Some("etag-1"), "etag-2").expect("a matching etag commits");
    assert_eq!(second.etag, "etag-2");
    assert_eq!(session.commit_etag(), Some("etag-2"));
}

#[test]
fn presence_is_latest_wins_and_moves_no_version() {
    let document = seed();
    let mut session = session_from(&document);
    session.presence_mut().publish("alice", PresenceKind::Cursor, json!({"at": [0, 1]}));
    session.presence_mut().publish("alice", PresenceKind::Cursor, json!({"at": [0, 2]}));
    assert_eq!(session.presence().len(), 1, "one value per person and kind");
    assert_eq!(session.presence().get("alice", PresenceKind::Cursor).expect("entry").value, json!({"at": [0, 2]}));
    assert_eq!(session.version(), 0, "presence is not part of the document version");
}

#[test]
fn a_late_text_step_on_a_deleted_slide_is_dead_not_a_panic() {
    let document = seed();
    let (slide, shape) = first_slide(&document);
    let mut server = session_from(&document);
    server
        .submit(Role::Editor.into(), ChangeSet::new("alice:1", 0, "alice", vec![Op::SlideInsert { layout: "blank".into(), at: 1 }]))
        .expect("second slide");
    server.submit(Role::Editor.into(), ChangeSet::new("alice:2", 1, "alice", vec![Op::SlideDelete { slide }])).expect("delete the first slide");
    let late = ChangeSet::new("bob:1", 2, "bob", vec![Op::TextSet { shape, text: "typed into the gone slide".into() }]);
    let refused = server.submit(Role::Editor.into(), late).expect_err("the shape went with the slide");
    assert_eq!(refused.code, RejectCode::Dead);
    assert!(!refused.retryable, "a tombstone cannot be retried");
}

#[test]
fn concurrent_text_inserts_at_one_caret_both_survive() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let mut replica = session_from(&document);
    let alice = ChangeSet::new("alice:10", 0, "alice", vec![Op::TextInsert { shape, at: 0, text: "A".into() }]);
    let bob = ChangeSet::new("bob:10", 0, "bob", vec![Op::TextInsert { shape, at: 0, text: "B".into() }]);

    server.submit(Role::Editor.into(), alice.clone()).expect("alice types first");
    replica.apply_remote(alice).expect("the replica applies alice's set");
    server.submit(Role::Editor.into(), bob.clone()).expect("bob's offset is rebased past alice");
    replica.apply_remote(bob).expect("the replica rebases bob identically");

    assert_eq!(json_of(server.document()), json_of(replica.document()), "both replicas converge");
    let text = text_of(server.document().expect("document"), shape);
    assert!(text.contains('A') && text.contains('B'), "both people keep their text: {text:?}");
    assert_eq!(text.chars().count(), 7, "five seeded characters plus two inserts");
}

#[test]
fn a_text_delete_rebases_past_an_earlier_insert() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let mut replica = session_from(&document);
    let insert = ChangeSet::new("alice:11", 0, "alice", vec![Op::TextInsert { shape, at: 0, text: "A".into() }]);
    let delete = ChangeSet::new("bob:11", 0, "bob", vec![Op::TextDelete { shape, from: 0, to: 5 }]);

    server.submit(Role::Editor.into(), insert.clone()).expect("an insert lands");
    replica.apply_remote(insert).expect("the replica applies it");
    server.submit(Role::Editor.into(), delete.clone()).expect("the delete is rebased past the insert");
    replica.apply_remote(delete).expect("the replica rebases it identically");

    assert_eq!(json_of(server.document()), json_of(replica.document()));
    assert_eq!(text_of(server.document().expect("document"), shape), "A", "the old five characters are gone, the new one stays");
}

#[test]
fn a_late_text_insert_on_a_deleted_shape_returns_a_recoverable_copy() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let mut replica = session_from(&document);
    let delete = ChangeSet::new("alice:12", 0, "alice", vec![Op::ShapeDelete { shape }]);
    server.submit(Role::Editor.into(), delete.clone()).expect("the shape is deleted");
    replica.apply_remote(delete).expect("the replica applies the delete");

    let late = ChangeSet::new("bob:12", 1, "bob", vec![Op::TextInsert { shape, at: 0, text: "typed into the gone box".into() }]);
    let refused = server.submit(Role::Editor.into(), late).expect_err("the object is gone");
    assert_eq!(refused.code, RejectCode::Dead);
    assert!(!refused.retryable, "a tombstone is final");
    let copy = refused.recovered.expect("guarantee 1 keeps the typed text");
    assert_eq!((copy.shape, copy.text.as_str()), (shape, "typed into the gone box"));
    assert_eq!(server.version(), 1, "the refused step moves nothing");
    assert_eq!(json_of(server.document()), json_of(replica.document()), "every replica keeps the same document");
}

#[test]
fn an_offset_edit_based_before_a_whole_body_replace_is_stale() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let replace = ChangeSet::new("alice:13", 0, "alice", vec![Op::TextSet { shape, text: "replaced".into() }]);
    server.submit(Role::Editor.into(), replace).expect("the whole body is replaced");

    let late = ChangeSet::new("bob:13", 0, "bob", vec![Op::TextInsert { shape, at: 0, text: "x".into() }]);
    let refused = server.submit(Role::Editor.into(), late).expect_err("an offset cannot be placed after a replace");
    assert_eq!(refused.code, RejectCode::Stale);
    assert!(refused.retryable);
    assert_eq!(refused.hint, Some(1), "the client resyncs and retries against the head");
    assert_eq!(server.version(), 1);
}

#[test]
fn a_batch_of_two_inserts_keeps_its_order_past_a_concurrent_insert() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let mut replica = session_from(&document);

    let alice = ChangeSet::new("alice:20", 0, "alice", vec![Op::TextInsert { shape, at: 1, text: "X".into() }]);
    server.submit(Role::Editor.into(), alice.clone()).expect("alice types after the first character");
    replica.apply_remote(alice).expect("the replica applies alice's set");

    // Bob authored both inserts against version 0; the second offset is in bob's post-first-insert
    // coordinates, so it must not be compared with alice's unshifted X@1.
    let bob = ChangeSet::new(
        "bob:20",
        0,
        "bob",
        vec![Op::TextInsert { shape, at: 0, text: "A".into() }, Op::TextInsert { shape, at: 1, text: "B".into() }],
    );
    server.submit(Role::Editor.into(), bob.clone()).expect("bob's batch is rebased as one");
    replica.apply_remote(bob).expect("the replica rebases the batch identically");

    assert_eq!(json_of(server.document()), json_of(replica.document()));
    assert_eq!(text_of(server.document().expect("document"), shape), "ABHXello", "bob's two inserts keep their order before alice's");
}

#[test]
fn an_insert_past_the_end_is_journaled_at_its_effective_offset() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let mut replica = session_from(&document);

    let alice = ChangeSet::new("alice:21", 0, "alice", vec![Op::TextInsert { shape, at: 99, text: "A".into() }]);
    server.submit(Role::Editor.into(), alice.clone()).expect("an insert past the end lands at the end");
    replica.apply_remote(alice).expect("the replica applies it");

    let bob = ChangeSet::new("bob:21", 0, "bob", vec![Op::TextInsert { shape, at: 5, text: "B".into() }]);
    server.submit(Role::Editor.into(), bob.clone()).expect("bob's caret 5 ties with alice's effective caret");
    replica.apply_remote(bob).expect("the replica rebases it identically");

    assert_eq!(json_of(server.document()), json_of(replica.document()));
    assert_eq!(text_of(server.document().expect("document"), shape), "HelloAB", "the earlier caret-5 insert wins the tie");
}

#[test]
fn a_crlf_insert_advances_by_one_paragraph_break() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let mut replica = session_from(&document);

    let typed = ChangeSet::new("alice:22", 0, "alice", vec![Op::TextInsert { shape, at: 0, text: "\r\n".into() }]);
    server.submit(Role::Editor.into(), typed.clone()).expect("a CRLF paragraph break is inserted");
    replica.apply_remote(typed).expect("the replica applies it");

    // A version-0 deletion of [0, 1) is rebased past the one-character break, so it removes the
    // seeded "H", not the "e" it would hit if CRLF counted as two characters.
    let delete = ChangeSet::new("bob:22", 0, "bob", vec![Op::TextDelete { shape, from: 0, to: 1 }]);
    server.submit(Role::Editor.into(), delete.clone()).expect("the delete is rebased by one, not two");
    replica.apply_remote(delete).expect("the replica rebases it identically");

    assert_eq!(json_of(server.document()), json_of(replica.document()));
    let text = text_of(server.document().expect("document"), shape);
    assert!(!text.contains('H'), "H is removed, not e: {text:?}");
    assert!(text.ends_with("ello"), "the rest of the seeded word stays: {text:?}");
}

#[test]
fn a_late_insert_after_a_replace_and_a_delete_is_dead_with_a_copy() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);

    let replace = ChangeSet::new("alice:23", 0, "alice", vec![Op::TextSet { shape, text: "replaced".into() }]);
    server.submit(Role::Editor.into(), replace).expect("the whole body is replaced");
    let delete = ChangeSet::new("alice:24", 1, "alice", vec![Op::ShapeDelete { shape }]);
    server.submit(Role::Editor.into(), delete).expect("the shape is removed");

    // The body was replaced and then removed: a tombstone is `Dead` with the typed copy, not a
    // retryable `Stale` that would leave the author without the text.
    let late = ChangeSet::new("bob:23", 0, "bob", vec![Op::TextInsert { shape, at: 0, text: "typed".into() }]);
    let refused = server.submit(Role::Editor.into(), late).expect_err("the target is gone");
    assert_eq!(refused.code, RejectCode::Dead);
    assert!(!refused.retryable);
    let copy = refused.recovered.expect("guarantee 1 keeps the typed text");
    assert_eq!((copy.shape, copy.text.as_str()), (shape, "typed"));
    assert_eq!(server.version(), 2, "the refused step moves nothing");
}

#[test]
fn a_concurrent_insert_inside_a_deleted_range_converges() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let mut replica = session_from(&document);

    let insert = ChangeSet::new("alice:25", 0, "alice", vec![Op::TextInsert { shape, at: 2, text: "X".into() }]);
    server.submit(Role::Editor.into(), insert.clone()).expect("an insert lands");
    replica.apply_remote(insert).expect("the replica applies it");

    // A version-0 deletion of the seeded span [0, 5) names the five original characters. Alice's
    // concurrent X is not one of them, so the `Texts` sequence tombstones the named ones and lets
    // X stand as its own visible run between them.
    let delete = ChangeSet::new("bob:25", 0, "bob", vec![Op::TextDelete { shape, from: 0, to: 5 }]);
    server.submit(Role::Editor.into(), delete.clone()).expect("the delete is resolved through the sequence");
    replica.apply_remote(delete).expect("the replica resolves it identically");

    assert_eq!(json_of(server.document()), json_of(replica.document()), "both replicas converge");
    assert_eq!(text_of(server.document().expect("document"), shape), "X", "the concurrent insert survives the deleted range");
}

#[test]
fn a_refused_set_reports_the_copy_of_the_step_that_hit_the_tombstone() {
    let document = seed();
    let (slide, shape) = first_slide(&document);
    let mut server = session_from(&document);

    // Add a second, live text shape so the set can type into it before the tombstoned one.
    let add = ChangeSet::new(
        "alice:26",
        0,
        "alice",
        vec![Op::ShapeInsert { slide, preset: "rect".into(), rect: [10.0, 10.0, 50.0, 50.0], text: Some("live".into()) }],
    );
    server.submit(Role::Editor.into(), add).expect("a second shape is added");
    let live = {
        let doc = server.document().expect("document");
        let slide = &doc.slides[0];
        ShapeKey::new(slide.id, slide.shapes[1].id)
    };
    let remove = ChangeSet::new("alice:27", 1, "alice", vec![Op::ShapeDelete { shape }]);
    server.submit(Role::Editor.into(), remove).expect("the first shape is removed");

    let set = ChangeSet::new(
        "bob:26",
        2,
        "bob",
        vec![Op::TextInsert { shape: live, at: 0, text: "one".into() }, Op::TextInsert { shape, at: 0, text: "two".into() }],
    );
    let refused = server.submit(Role::Editor.into(), set).expect_err("the second step hits a tombstone");
    assert_eq!(refused.code, RejectCode::Dead);
    assert_eq!(refused.recovered.map(|copy| copy.text), Some("two".to_string()), "the copy is the refused step's text");
    assert_eq!(server.version(), 2, "the whole set is rolled back");
    assert_eq!(text_of(server.document().expect("document"), live), "live", "the earlier step into the live shape is undone with the set");
}

#[test]
fn a_batch_insert_past_the_end_keeps_sequential_offsets() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let mut replica = session_from(&document);

    // Both offsets start past the end of "Hello"; each is clamped against the body it is applied
    // to, so the later caret keeps its place after the earlier insert ("HelloAB", not "HelloBA").
    let batch = ChangeSet::new(
        "alice:28",
        0,
        "alice",
        vec![Op::TextInsert { shape, at: 5, text: "A".into() }, Op::TextInsert { shape, at: 6, text: "B".into() }],
    );
    server.submit(Role::Editor.into(), batch.clone()).expect("the batch is inserted");
    replica.apply_remote(batch).expect("the replica applies it identically");

    assert_eq!(json_of(server.document()), json_of(replica.document()));
    assert_eq!(text_of(server.document().expect("document"), shape), "HelloAB", "the later caret keeps its place after the earlier insert");
}

#[test]
fn a_collapsed_delete_on_a_deleted_shape_is_dead_not_invalid() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);

    let clear = ChangeSet::new("alice:29", 0, "alice", vec![Op::TextDelete { shape, from: 0, to: 5 }]);
    server.submit(Role::Editor.into(), clear).expect("the body is emptied");
    let remove = ChangeSet::new("alice:30", 1, "alice", vec![Op::ShapeDelete { shape }]);
    server.submit(Role::Editor.into(), remove).expect("the shape is removed");

    // Authored against version 0, the rebase collapses the range; the target is gone, so the
    // refusal is the Dead tombstone, not Invalid.
    let late = ChangeSet::new("bob:29", 0, "bob", vec![Op::TextDelete { shape, from: 0, to: 1 }]);
    let refused = server.submit(Role::Editor.into(), late).expect_err("the shape is gone");
    assert_eq!(refused.code, RejectCode::Dead);
    assert!(!refused.retryable);
    assert_eq!(server.version(), 2, "the refused step moves nothing");
}

#[test]
fn the_seam_names_class_scope_and_origin() {
    let document = seed();
    let (slide, shape) = first_slide(&document);
    assert_eq!(Op::TextSet { shape, text: "x".into() }.class(), Class::Command);
    assert_eq!(Op::TextInsert { shape, at: 0, text: "x".into() }.class(), Class::Command, "typing needs no lock");
    assert_eq!(Op::TextDelete { shape, from: 0, to: 1 }.class(), Class::Command);
    assert_eq!(
        Op::TextFormat { shape, from: 0, to: 1, format: RunFormat { bold: Some(true), ..Default::default() } }.class(),
        Class::Command,
        "formatting a range needs no lock"
    );
    let cell = CellKey::new(0, 0);
    assert_eq!(Op::CellInsert { shape, cell, at: 0, text: "x".into() }.class(), Class::Command);
    assert_eq!(
        Op::CellFormat { shape, cell, from: 0, to: 1, format: RunFormat::default() }.scope().as_str(),
        format!("shape:{}.{}", shape.slide, shape.shape)
    );
    assert_eq!(Op::SlideMove { slide, to: 1 }.class(), Class::Structural);
    assert_eq!(Op::SlideDelete { slide }.scope().as_str(), format!("slide:{}", slide.0));
    assert_eq!(Op::TextSet { shape, text: "x".into() }.scope().as_str(), format!("shape:{}.{}", shape.slide, shape.shape));
    let mut set = ChangeSet::new("a:1", 0, "alice", vec![Op::TextSet { shape, text: "x".into() }]);
    assert_eq!(set.origin, Origin::Edit);
    set.origin = Origin::Undo;
    assert!(!set.is_structural());
}

#[test]
fn run_formatting_at_an_offset_converges() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let mut replica = session_from(&document);

    // One step names final values for two properties, so the same runs come out on every replica.
    let format = ChangeSet::new(
        "alice:30",
        0,
        "alice",
        vec![Op::TextFormat { shape, from: 0, to: 5, format: RunFormat { bold: Some(true), size: Some(28.0), ..Default::default() } }],
    );
    server.submit(Role::Editor.into(), format.clone()).expect("the authoritative room formats");
    replica.apply_remote(format).expect("the replica applies the same step");

    assert_eq!(json_of(server.document()), json_of(replica.document()), "the runs converge");
    let body = body_of(server.document().expect("document"), shape, None);
    assert_eq!(bold_text(&body), "Hello", "the whole seeded word is bold");
    let bold_size: Vec<Option<f64>> =
        body.paragraphs.iter().flat_map(|p| p.runs.iter()).filter(|r| r.props.bold == Some(true)).map(|r| r.props.size).collect();
    assert!(!bold_size.is_empty(), "the step formatted some runs");
    assert!(bold_size.iter().all(|size| *size == Some(28.0)), "the step's final size reached every formatted run");
}

#[test]
fn a_format_span_rebases_past_a_concurrent_insert() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let mut replica = session_from(&document);

    let insert = ChangeSet::new("alice:31", 0, "alice", vec![Op::TextInsert { shape, at: 0, text: "X".into() }]);
    server.submit(Role::Editor.into(), insert.clone()).expect("alice types first");
    replica.apply_remote(insert).expect("the replica applies it");

    // Bob authored [0, 5) against version 0, before Alice's X. The span must cover the seeded
    // word after the insert, not the new character.
    let format = ChangeSet::new(
        "bob:31",
        0,
        "bob",
        vec![Op::TextFormat { shape, from: 0, to: 5, format: RunFormat { italic: Some(true), ..Default::default() } }],
    );
    server.submit(Role::Editor.into(), format.clone()).expect("the span is rebased past the insert");
    replica.apply_remote(format).expect("the replica rebases it identically");

    assert_eq!(json_of(server.document()), json_of(replica.document()));
    let document = server.document().expect("document");
    assert_eq!(text_of(document, shape), "XHello");
    let body = body_of(document, shape, None);
    let italic: String =
        body.paragraphs.iter().flat_map(|p| p.runs.iter()).filter(|r| r.props.italic == Some(true)).map(|r| r.text.as_str()).collect();
    assert_eq!(italic, "Hello", "the old five characters are formatted, the new one is not");
}

#[test]
fn a_concurrent_insert_inside_a_format_span_is_not_formatted() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let mut replica = session_from(&document);

    // Alice types X in the middle of the seeded "Hello" (between e and l).
    let insert = ChangeSet::new("alice:34", 0, "alice", vec![Op::TextInsert { shape, at: 2, text: "X".into() }]);
    server.submit(Role::Editor.into(), insert.clone()).expect("alice types");
    replica.apply_remote(insert).expect("the replica applies it");

    // Bob authored [0, 5) before X, so the span names the five seeded characters, not the new one.
    let format = ChangeSet::new(
        "bob:34",
        0,
        "bob",
        vec![Op::TextFormat { shape, from: 0, to: 5, format: RunFormat { italic: Some(true), ..Default::default() } }],
    );
    server.submit(Role::Editor.into(), format.clone()).expect("the span formats its own characters");
    replica.apply_remote(format).expect("the replica resolves it identically");

    assert_eq!(json_of(server.document()), json_of(replica.document()));
    let document = server.document().expect("document");
    assert_eq!(text_of(document, shape), "HeXllo");
    let italic: String = body_of(document, shape, None)
        .paragraphs
        .iter()
        .flat_map(|p| p.runs.iter())
        .filter(|r| r.props.italic == Some(true))
        .map(|r| r.text.as_str())
        .collect();
    assert_eq!(italic, "Hello", "the seeded characters are formatted, the concurrent X is not");
}

#[test]
fn a_format_span_collapsed_by_a_concurrent_delete_is_invalid() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);

    let clear = ChangeSet::new("alice:32", 0, "alice", vec![Op::TextDelete { shape, from: 0, to: 5 }]);
    server.submit(Role::Editor.into(), clear).expect("the body is emptied");

    // Authored against version 0, the span collapses against the deletion: there is nothing left
    // to format, and formatting the word at a caret instead would be a silent guess.
    let late = ChangeSet::new(
        "bob:32",
        0,
        "bob",
        vec![Op::TextFormat { shape, from: 0, to: 5, format: RunFormat { bold: Some(true), ..Default::default() } }],
    );
    let refused = server.submit(Role::Editor.into(), late).expect_err("the formatted text is gone");
    assert_eq!(refused.code, RejectCode::Invalid, "a live body with an empty span is invalid, not a tombstone");
    assert_eq!(server.version(), 1, "the refused step moves nothing");
}

#[test]
fn a_format_step_based_before_a_whole_body_replace_is_stale() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    server
        .submit(Role::Editor.into(), ChangeSet::new("alice:33", 0, "alice", vec![Op::TextSet { shape, text: "replaced".into() }]))
        .expect("the whole body is replaced");

    let late = ChangeSet::new(
        "bob:33",
        0,
        "bob",
        vec![Op::TextFormat { shape, from: 0, to: 2, format: RunFormat { bold: Some(true), ..Default::default() } }],
    );
    let refused = server.submit(Role::Editor.into(), late).expect_err("an offset cannot be placed after a replace");
    assert_eq!(refused.code, RejectCode::Stale);
    assert_eq!(refused.hint, Some(1), "the author resyncs against the head");
    assert_eq!(server.version(), 1);
}

#[test]
fn two_clients_type_in_one_table_cell() {
    let document = seed_table();
    let shape = table_key(&document);
    let cell = CellKey::new(0, 0);
    let mut server = session_from(&document);
    let mut replica = session_from(&document);

    let alice = ChangeSet::new("alice:40", 0, "alice", vec![Op::CellInsert { shape, cell, at: 0, text: "A".into() }]);
    let bob = ChangeSet::new("bob:40", 0, "bob", vec![Op::CellInsert { shape, cell, at: 0, text: "B".into() }]);
    server.submit(Role::Editor.into(), alice.clone()).expect("alice types in the cell");
    replica.apply_remote(alice).expect("the replica applies it");
    server.submit(Role::Editor.into(), bob.clone()).expect("bob's cell offset is rebased past alice");
    replica.apply_remote(bob).expect("the replica rebases it identically");

    assert_eq!(json_of(server.document()), json_of(replica.document()), "both replicas converge");
    let text = cell_text_of(server.document().expect("document"), shape, cell);
    assert!(text.contains('A') && text.contains('B'), "both people keep their text in the cell: {text:?}");
    assert_eq!(text.chars().count(), 2);
    assert_eq!(cell_text_of(server.document().expect("document"), shape, CellKey::new(0, 1)), "", "the other cell is untouched");
}

#[test]
fn a_cell_format_step_touches_only_its_cell() {
    let document = seed_table();
    let shape = table_key(&document);
    let (left, right) = (CellKey::new(0, 0), CellKey::new(0, 1));
    let mut server = session_from(&document);
    let mut replica = session_from(&document);

    let fill = ChangeSet::new(
        "alice:41",
        0,
        "alice",
        vec![Op::CellInsert { shape, cell: left, at: 0, text: "left".into() }, Op::CellInsert { shape, cell: right, at: 0, text: "right".into() }],
    );
    server.submit(Role::Editor.into(), fill.clone()).expect("both cells are filled");
    replica.apply_remote(fill).expect("the replica applies it");

    let format = ChangeSet::new(
        "alice:42",
        1,
        "alice",
        vec![Op::CellFormat { shape, cell: left, from: 0, to: 4, format: RunFormat { bold: Some(true), ..Default::default() } }],
    );
    server.submit(Role::Editor.into(), format.clone()).expect("one cell is formatted");
    replica.apply_remote(format).expect("the replica applies it");

    assert_eq!(json_of(server.document()), json_of(replica.document()));
    let document = server.document().expect("document");
    assert_eq!(bold_text(&body_of(document, shape, Some(left))), "left");
    assert_eq!(bold_text(&body_of(document, shape, Some(right))), "", "the neighbouring cell keeps its runs");
}

#[test]
fn a_late_cell_edit_on_a_deleted_table_is_dead_with_a_copy() {
    let document = seed_table();
    let shape = table_key(&document);
    let cell = CellKey::new(0, 0);
    let mut server = session_from(&document);

    let remove = ChangeSet::new("alice:43", 0, "alice", vec![Op::ShapeDelete { shape }]);
    server.submit(Role::Editor.into(), remove).expect("the table is removed");

    let late = ChangeSet::new("bob:43", 1, "bob", vec![Op::CellInsert { shape, cell, at: 0, text: "typed".into() }]);
    let refused = server.submit(Role::Editor.into(), late).expect_err("the table is gone");
    assert_eq!(refused.code, RejectCode::Dead);
    assert!(!refused.retryable);
    let copy = refused.recovered.expect("guarantee 1 keeps the typed cell text");
    assert_eq!((copy.shape, copy.cell, copy.text.as_str()), (shape, Some(cell), "typed"));
    assert_eq!(server.version(), 1, "the refused step moves nothing");
}

#[test]
fn undo_reverses_an_actors_text_insert_and_redo_replays_it() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let mut replica = session_from(&document);
    let insert = ChangeSet::new("alice:50", 0, "alice", vec![Op::TextInsert { shape, at: 0, text: "A".into() }]);
    server.submit(Role::Editor.into(), insert.clone()).expect("the insert lands");
    replica.apply_remote(insert).expect("the replica applies it");

    let undone = server.undo(Role::Editor.into(), "alice").expect("alice takes her insert back");
    assert_eq!(undone.version, 2);
    assert_eq!(text_of(server.document().expect("document"), shape), "Hello", "the before image is back");
    let undo_set = server.journal().last().cloned().expect("the undo is journaled");
    assert_eq!(undo_set.origin, Origin::Undo);
    replica.apply_remote(undo_set).expect("the replica applies the undo");
    assert_eq!(json_of(server.document()), json_of(replica.document()), "both replicas converge on the undo");

    let redone = server.redo(Role::Editor.into(), "alice").expect("alice re-applies her insert");
    assert_eq!(redone.version, 3);
    assert_eq!(text_of(server.document().expect("document"), shape), "AHello");
    let redo_set = server.journal().last().cloned().expect("the redo is journaled");
    assert_eq!(redo_set.origin, Origin::Redo);
    replica.apply_remote(redo_set).expect("the replica applies the redo");
    assert_eq!(json_of(server.document()), json_of(replica.document()));
}

#[test]
fn a_peer_edit_in_the_same_body_refuses_the_undo() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let alice = ChangeSet::new("alice:51", 0, "alice", vec![Op::TextInsert { shape, at: 0, text: "A".into() }]);
    server.submit(Role::Editor.into(), alice).expect("alice types");
    let bob = ChangeSet::new("bob:51", 1, "bob", vec![Op::TextInsert { shape, at: 0, text: "B".into() }]);
    server.submit(Role::Editor.into(), bob).expect("bob types into the same body");

    let before = json_of(server.document());
    let refused = server.undo(Role::Editor.into(), "alice").expect_err("bob's edit is in the way");
    assert_eq!(refused.code, RejectCode::UndoConflict);
    assert!(!refused.retryable, "a crossing edit is not retried automatically");
    assert_eq!(server.version(), 2, "the refused undo moves nothing");
    assert_eq!(json_of(server.document()), before, "bob's text is never overwritten");
}

#[test]
fn undo_is_per_body_so_a_peer_in_another_cell_is_not_in_the_way() {
    let document = seed_table();
    let shape = table_key(&document);
    let left = CellKey::new(0, 0);
    let right = CellKey::new(0, 1);
    let mut server = session_from(&document);
    let alice = ChangeSet::new("alice:52", 0, "alice", vec![Op::CellInsert { shape, cell: left, at: 0, text: "L".into() }]);
    server.submit(Role::Editor.into(), alice).expect("alice writes her cell");
    let bob = ChangeSet::new("bob:52", 1, "bob", vec![Op::CellInsert { shape, cell: right, at: 0, text: "R".into() }]);
    server.submit(Role::Editor.into(), bob).expect("bob writes another cell");

    server.undo(Role::Editor.into(), "alice").expect("only alice's own cell is taken back");
    let document = server.document().expect("document");
    assert_eq!(cell_text_of(document, shape, left), "", "alice's cell is back to empty");
    assert_eq!(cell_text_of(document, shape, right), "R", "bob's cell is untouched");
}

#[test]
fn undo_of_a_whole_body_set_restores_the_old_text() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let replace = ChangeSet::new("alice:53", 0, "alice", vec![Op::TextSet { shape, text: "replaced".into() }]);
    server.submit(Role::Editor.into(), replace).expect("the body is replaced");

    server.undo(Role::Editor.into(), "alice").expect("the old body is back");
    assert_eq!(text_of(server.document().expect("document"), shape), "Hello");
    server.redo(Role::Editor.into(), "alice").expect("the replacement comes back");
    assert_eq!(text_of(server.document().expect("document"), shape), "replaced");
}

#[test]
fn undo_of_formatting_restores_the_exact_runs() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let format = ChangeSet::new(
        "alice:54",
        0,
        "alice",
        vec![Op::TextFormat { shape, from: 0, to: 5, format: RunFormat { bold: Some(true), ..Default::default() } }],
    );
    server.submit(Role::Editor.into(), format).expect("the text is bold");
    assert_eq!(bold_text(&body_of(server.document().expect("document"), shape, None)), "Hello");

    server.undo(Role::Editor.into(), "alice").expect("the formatting is taken back");
    assert_eq!(bold_text(&body_of(server.document().expect("document"), shape, None)), "", "the whole body image is back");
    server.redo(Role::Editor.into(), "alice").expect("the formatting is replayed");
    assert_eq!(bold_text(&body_of(server.document().expect("document"), shape, None)), "Hello");
}

#[test]
fn a_deleted_shape_comes_back_from_its_exact_image() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let remove = ChangeSet::new("alice:55", 0, "alice", vec![Op::ShapeDelete { shape }]);
    server.submit(Role::Editor.into(), remove).expect("the shape is removed");
    assert!(server.document().expect("document").slides[0].shapes.is_empty());

    server.undo(Role::Editor.into(), "alice").expect("the shape is put back");
    let document = server.document().expect("document");
    assert_eq!(text_of(document, shape), "Hello", "its text comes back with it");
    server.redo(Role::Editor.into(), "alice").expect("the delete is replayed");
    assert!(server.document().expect("document").slides[0].shapes.is_empty());
}

#[test]
fn a_slide_insert_is_undone_and_redone() {
    let document = seed();
    let mut server = session_from(&document);
    let insert = ChangeSet::new("alice:56", 0, "alice", vec![Op::SlideInsert { layout: "blank".into(), at: 1 }]);
    server.submit(Role::Editor.into(), insert).expect("a slide is inserted");
    assert_eq!(server.document().expect("document").slides.len(), 2);

    server.undo(Role::Editor.into(), "alice").expect("the inserted slide is removed");
    assert_eq!(server.document().expect("document").slides.len(), 1);
    server.redo(Role::Editor.into(), "alice").expect("the slide comes back");
    assert_eq!(server.document().expect("document").slides.len(), 2);
}

#[test]
fn a_peer_edit_of_an_inserted_shape_refuses_the_undo() {
    let document = seed();
    let (slide, _) = first_slide(&document);
    let mut server = session_from(&document);
    let insert =
        ChangeSet::new("alice:57", 0, "alice", vec![Op::ShapeInsert { slide, preset: "rect".into(), rect: [10.0, 10.0, 50.0, 50.0], text: None }]);
    server.submit(Role::Editor.into(), insert).expect("a shape is inserted");
    let inserted = {
        let document = server.document().expect("document");
        ShapeKey::new(document.slides[0].id, document.slides[0].shapes.last().expect("the new shape").id)
    };
    let bob = ChangeSet::new("bob:57", 1, "bob", vec![Op::TextSet { shape: inserted, text: "bob's".into() }]);
    server.submit(Role::Editor.into(), bob).expect("bob types into the new shape");

    let refused = server.undo(Role::Editor.into(), "alice").expect_err("bob changed the shape");
    assert_eq!(refused.code, RejectCode::UndoConflict);
    assert_eq!(server.version(), 2, "nothing moves");
}

#[test]
fn a_remote_edit_clears_the_redo_branch() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let alice = ChangeSet::new("alice:58", 0, "alice", vec![Op::TextInsert { shape, at: 0, text: "A".into() }]);
    server.submit(Role::Editor.into(), alice).expect("alice types");
    server.undo(Role::Editor.into(), "alice").expect("alice takes it back");
    let bob = ChangeSet::new("bob:58", 2, "bob", vec![Op::TextInsert { shape, at: 0, text: "B".into() }]);
    server.submit(Role::Editor.into(), bob).expect("bob edits the same body");

    let refused = server.redo(Role::Editor.into(), "alice").expect_err("the branch is gone");
    assert_eq!(refused.code, RejectCode::Invalid);
}

#[test]
fn a_restore_cannot_arrive_as_an_edit() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let insert = ChangeSet::new("alice:59", 0, "alice", vec![Op::TextInsert { shape, at: 0, text: "A".into() }]);
    server.submit(Role::Editor.into(), insert).expect("the insert lands");
    server.undo(Role::Editor.into(), "alice").expect("the insert is taken back");

    let mut forged = server.journal().last().cloned().expect("the undo set");
    forged.id = "forged:59".into();
    forged.origin = Origin::Edit;
    let refused = server.submit(Role::Editor.into(), forged).expect_err("a restore is not a user edit");
    assert_eq!(refused.code, RejectCode::Invalid);
    assert_eq!(server.version(), 2, "the refused set moves nothing");
}

#[test]
fn a_restarted_room_replays_undo_and_redo_sets() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let insert = ChangeSet::new("alice:60", 0, "alice", vec![Op::TextInsert { shape, at: 0, text: "A".into() }]);
    server.submit(Role::Editor.into(), insert).expect("the insert lands");
    server.undo(Role::Editor.into(), "alice").expect("the insert is taken back");
    server.redo(Role::Editor.into(), "alice").expect("the insert is replayed");
    let journal = server.journal().to_vec();

    let mut restarted = session_from(&document);
    for set in journal {
        restarted.apply_remote(set).expect("the journal replays");
    }
    assert_eq!(json_of(server.document()), json_of(restarted.document()), "the replayed room reaches the same document");
    assert_eq!(server.version(), restarted.version());
    restarted.undo(Role::Editor.into(), "alice").expect("the journal rebuilds the actor's history");
    assert_eq!(text_of(restarted.document().expect("document"), shape), "Hello");
}

#[test]
fn a_structural_step_without_its_scope_lock_is_refused() {
    let document = seed();
    let mut server = session_from(&document);
    let slides = LockTable::new(30);
    let insert = ChangeSet::new("alice:61", 0, "alice", vec![Op::SlideInsert { layout: "blank".into(), at: 1 }]);
    let refused = server.submit_locked(Role::Editor.into(), &slides, insert.clone(), 10).expect_err("no lock, no structural step");
    assert_eq!(refused.code, RejectCode::Locked);
    assert!(refused.retryable, "the author retries once the lock is free");
    assert_eq!(server.version(), 0, "the refused set moves nothing");

    let mut slides = slides;
    server.acquire_lock(Role::Editor.into(), &mut slides, Scope::presentation(), "alice", 10).expect("alice takes the presentation lock");
    server.submit_locked(Role::Editor.into(), &slides, insert, 10).expect("with the lock the structural step applies");
    assert_eq!(server.version(), 1);
}

#[test]
fn a_scope_lock_is_keyed_on_the_session_and_freed_by_expiry() {
    let mut locks = LockTable::new(10);
    let scope = Scope::presentation();
    locks.acquire(scope.clone(), "alice", 0).expect("alice takes the lock");
    let busy = locks.acquire(scope.clone(), "bob", 2).expect_err("alice holds it");
    assert_eq!(busy.holder, "alice");
    assert_eq!(busy.expires_at, 10);

    // alice reconnects under the same session identity: a reacquire refreshes, it is not a conflict
    let refreshed = locks.acquire(scope.clone(), "alice", 5).expect("a reconnect keeps the lock");
    assert_eq!(refreshed.expires_at, 15, "the TTL restarts from the refresh tick");
    assert_eq!(locks.holder(&scope, 14), Some("alice"));

    // bob waits out the TTL; an expired lock frees the scope even before a sweep
    locks.acquire(scope.clone(), "bob", 15).expect("an expired lock frees the scope");
    assert_eq!(locks.holder(&scope, 15), Some("bob"));
    assert_eq!(locks.release_actor("bob"), 1, "a session end drops its locks");
    assert!(locks.holder(&scope, 15).is_none(), "the scope is free again");
}

#[test]
fn a_refresh_does_not_take_a_foreign_lock() {
    let mut locks = LockTable::new(10);
    let scope = Scope::presentation();
    locks.acquire(scope.clone(), "alice", 0).expect("alice takes the lock");
    let refused = locks.refresh(&scope, "bob", 1).expect_err("a refresh is not an acquire");
    assert_eq!(refused.holder, "alice");
    assert_eq!(locks.holder(&scope, 1), Some("alice"), "a refused refresh moves nothing");
}

#[test]
fn a_viewer_cannot_take_a_write_lock() {
    let document = seed();
    let server = session_from(&document);
    let mut locks = LockTable::new(10);
    let refused = server.acquire_lock(Role::Viewer.into(), &mut locks, Scope::presentation(), "bob", 0).expect_err("a viewer cannot write");
    assert_eq!(refused.code, RejectCode::Forbidden);
    assert!(locks.is_empty(), "no lock was taken");
}

#[test]
fn text_steps_take_the_lock_free_path() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let mut locks = LockTable::new(10);
    server.acquire_lock(Role::Editor.into(), &mut locks, Scope::shape(shape), "alice", 0).expect("alice holds the shape lock");

    // Bob's offset edit in the same shape is a command: alice's structural lock does not gate it.
    let typed = ChangeSet::new("bob:65", 0, "bob", vec![Op::TextInsert { shape, at: 0, text: "B".into() }]);
    server.submit_locked(Role::Editor.into(), &locks, typed, 1).expect("text is lock-free");
    assert_eq!(text_of(server.document().expect("document"), shape), "BHello");
}

#[test]
fn a_presence_frame_merges_latest_wins_and_is_idempotent() {
    let mut presence = Presence::default();
    presence.publish("alice", PresenceKind::Cursor, json!({"at": [0, 1]}));
    let frame = presence.publish_frame("alice");
    let bytes = frame.encode().expect("encode");
    assert_eq!(PresenceFrame::decode(&bytes).expect("decode"), frame, "the relay passes the frame through unchanged");

    let mut joining = Presence::default();
    assert_eq!(joining.merge(frame.clone()), 1, "the current value lands on join");
    assert_eq!(joining.merge(frame), 0, "a duplicated frame is ignored");
    assert_eq!(joining.get("alice", PresenceKind::Cursor).expect("entry").value, json!({"at": [0, 1]}));

    let stale =
        PresenceFrame { entries: vec![PresenceEntry { actor: "alice".into(), kind: PresenceKind::Cursor, value: json!({"at": [0, 0]}), at: 0 }] };
    assert_eq!(joining.merge(stale), 0, "an older tick never moves a value backwards");
    assert_eq!(joining.get("alice", PresenceKind::Cursor).expect("entry").value, json!({"at": [0, 1]}));
}

#[test]
fn presence_is_ephemeral_across_join_and_disconnect() {
    let document = seed();
    let mut server = session_from(&document);
    server.presence_mut().publish("alice", PresenceKind::Slide, json!(0));
    assert_eq!(server.version(), 0, "presence never moves the document version");

    let mut joining = Presence::default();
    assert_eq!(joining.merge(server.presence().handoff()), 1, "a joining peer is handed the current state");
    assert_eq!(joining.len(), 1);

    assert!(!Role::Viewer.may_write(), "a viewer cannot edit");
    server.presence_mut().publish("viewer", PresenceKind::Cursor, json!({"at": [0, 0]}));
    assert_eq!(server.presence().len(), 2, "presence needs no edit permission");
    assert_eq!(server.version(), 0);

    server.presence_mut().remove_actor("viewer");
    assert_eq!(server.presence().len(), 1, "a disconnected peer never lingers");
    assert!(server.presence().get("viewer", PresenceKind::Cursor).is_none());
    assert!(session_from(&document).presence().is_empty(), "presence is not replayed from the journal");
}

/// An in-memory [`CommitSink`] the host would stand in for: one current image, replaced on save.
#[derive(Default)]
struct MemorySink {
    bytes: Option<Vec<u8>>,
    saves: usize,
}

impl CommitSink for MemorySink {
    type Error = std::convert::Infallible;

    fn load(&self) -> Result<Option<Vec<u8>>, Self::Error> {
        Ok(self.bytes.clone())
    }

    fn save(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        self.bytes = Some(bytes.to_vec());
        self.saves += 1;
        Ok(())
    }
}

#[test]
fn a_snapshot_round_trips_and_rebuilds_the_actor_history() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = Session::with_etag(engine_with(&document), Some("etag-1".into())).expect("session");
    server.submit(Role::Editor.into(), ChangeSet::new("alice:70", 0, "alice", vec![Op::TextSet { shape, text: "first".into() }])).expect("text set");
    server
        .submit(Role::Editor.into(), ChangeSet::new("alice:71", 1, "alice", vec![Op::TextInsert { shape, at: 0, text: "A".into() }]))
        .expect("insert");

    let snapshot = server.snapshot();
    let bytes = snapshot.encode().expect("encode");
    let decoded = Snapshot::decode(&bytes).expect("decode");
    assert_eq!((decoded.base_version, decoded.version), (snapshot.base_version, snapshot.version), "the versions round-trip");
    assert_eq!(decoded.journal, snapshot.journal, "the journal round-trips");
    assert_eq!(json_of(Some(decoded.base.as_ref())), json_of(Some(snapshot.base.as_ref())), "the base document round-trips");
    assert_eq!(decoded.etag.as_deref(), Some("etag-1"), "the cabinet etag travels with the image");

    let mut restored = decoded.restore().expect("the journal replays onto the stored base");
    assert_eq!(restored.version(), server.version());
    assert_eq!(json_of(restored.document()), json_of(server.document()), "the restored room reaches the same document");
    assert_eq!(restored.commit_etag(), Some("etag-1"), "a restored room keeps its compare-and-set");

    // The replay rebuilds the per-actor history by the same path a live room uses.
    restored.undo(Role::Editor.into(), "alice").expect("the actor's history is rebuilt");
    server.undo(Role::Editor.into(), "alice").expect("the live room undoes the same step");
    assert_eq!(json_of(restored.document()), json_of(server.document()), "the undo restores the same image");
}

#[test]
fn a_snapshot_travels_through_the_commit_sink() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    server.submit(Role::Editor.into(), ChangeSet::new("alice:72", 0, "alice", vec![Op::TextSet { shape, text: "saved".into() }])).expect("text");

    let mut sink = MemorySink::default();
    assert!(load_session(&sink).expect("empty sink").is_none(), "a fresh sink has no image");
    save_session(&server, &mut sink).expect("the snapshot is stored");
    assert_eq!(sink.saves, 1);

    let restored = load_session(&sink).expect("the image loads and replays").expect("an image is present");
    assert_eq!(restored.version(), server.version());
    assert_eq!(json_of(restored.document()), json_of(server.document()));
}

#[test]
fn compaction_folds_the_journal_and_still_restores() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    server.submit(Role::Editor.into(), ChangeSet::new("alice:73", 0, "alice", vec![Op::TextSet { shape, text: "one".into() }])).expect("text set");
    server
        .submit(Role::Editor.into(), ChangeSet::new("alice:74", 1, "alice", vec![Op::TextInsert { shape, at: 0, text: "A".into() }]))
        .expect("insert");

    server.compact().expect("the journal folds into the base");
    assert!(server.journal().is_empty(), "the journal is dropped");
    assert_eq!(server.version(), 2, "compaction does not move the version");
    let snapshot = server.snapshot();
    assert_eq!(snapshot.base_version, 2);
    assert_eq!(snapshot.journal_len(), 0);

    let mut restored = snapshot.restore().expect("a compacted image restores without a journal");
    assert_eq!(restored.version(), 2);
    assert_eq!(json_of(restored.document()), json_of(server.document()));

    // A step authored against the compacted head still addresses the same characters.
    let after = ChangeSet::new("alice:75", 2, "alice", vec![Op::TextInsert { shape, at: 0, text: "Z".into() }]);
    server.submit(Role::Editor.into(), after.clone()).expect("the live room applies");
    restored.apply_remote(after).expect("the compacted replica applies the same set");
    assert_eq!(json_of(restored.document()), json_of(server.document()), "both rooms stay converged");
    assert_eq!(text_of(server.document().expect("document"), shape), "ZAone");
}

#[test]
fn a_snapshot_that_reaches_another_version_is_refused() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    server.submit(Role::Editor.into(), ChangeSet::new("alice:76", 0, "alice", vec![Op::TextSet { shape, text: "x".into() }])).expect("text");

    let mut image = server.snapshot();
    image.version = 99;
    let refused = image.restore().err().expect("the image claims a version the journal does not reach");
    assert_eq!(refused.code, RejectCode::Invalid);
}

#[test]
fn the_host_bridge_dispatches_frames_and_hands_a_join_the_snapshot() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let server = session_from(&document);
    let mut host = Host::new(server, LockTable::new(30));
    let alice = Peer::new("alice", Role::Editor);
    let bob = Peer::new("bob", Role::Editor);
    let viewer = Peer::new("eve", Role::Viewer);

    // The frame shape is the transport's: both halves encode to the same bytes.
    let join = HostFrame::Join;
    assert_eq!(HostFrame::decode(&join.encode().expect("encode")).expect("decode"), join);

    // A join is answered with the version, the presence handoff and a replayable snapshot.
    host.session_mut().presence_mut().publish("alice", PresenceKind::Slide, json!(0));
    let welcome = host.receive(&alice, HostFrame::Join, 0).remove(0);
    let HostFrame::Welcome { version, presence, snapshot } = welcome else { panic!("a join is answered with a welcome") };
    assert_eq!(version, 0);
    assert_eq!(presence.len(), 1, "the presence handoff carries the current state");
    assert_eq!(snapshot.restore().expect("the welcome snapshot replays").version(), 0);

    // A structural step needs its scope lock; without it the host answers a retryable refusal.
    let insert = ChangeSet::new("alice:80", 0, "alice", vec![Op::SlideInsert { layout: "blank".into(), at: 1 }]);
    let refused = host.receive(&alice, HostFrame::Submit { set: insert.clone() }, 1).remove(0);
    let HostFrame::Rejected { reject } = refused else { panic!("an unlocked structural step is refused") };
    assert_eq!(reject.code, RejectCode::Locked);
    assert_eq!(host.session().version(), 0, "a refused set moves nothing");

    host.acquire(&alice, Scope::presentation(), 1).expect("alice takes the presentation lock");
    let accepted = host.receive(&alice, HostFrame::Submit { set: insert }, 1).remove(0);
    let HostFrame::Accepted { version, replayed } = accepted else { panic!("with the lock the step applies") };
    assert_eq!((version, replayed), (1, false));

    // A text step is the lock-free path: bob's insert applies under alice's presentation lock.
    let typed = ChangeSet::new("bob:81", 1, "bob", vec![Op::TextInsert { shape, at: 0, text: "B".into() }]);
    let accepted = host.receive(&bob, HostFrame::Submit { set: typed }, 2).remove(0);
    assert!(matches!(accepted, HostFrame::Accepted { version: 2, .. }));

    // A viewer is refused at the seam and still publishes presence.
    let edit = ChangeSet::new("eve:82", 2, "eve", vec![Op::TextSet { shape, text: "nope".into() }]);
    let refused = host.receive(&viewer, HostFrame::Submit { set: edit }, 3).remove(0);
    let HostFrame::Rejected { reject } = refused else { panic!("a viewer cannot edit") };
    assert_eq!(reject.code, RejectCode::Forbidden);
    let presence_in =
        PresenceFrame { entries: vec![PresenceEntry { actor: "eve".into(), kind: PresenceKind::Cursor, value: json!({"at": [1, 1]}), at: 1 }] };
    let fanout = host.receive(&viewer, HostFrame::Presence { frame: presence_in }, 3).remove(0);
    assert!(matches!(fanout, HostFrame::Presence { .. }), "a viewer publishes too");

    // Leaving is a session end: the actor's locks and presence go, the document stays.
    let before = host.session().version();
    assert!(host.receive(&alice, HostFrame::Leave, 4).is_empty());
    assert_eq!(host.session().version(), before);
    assert!(host.locks().is_empty(), "a session end drops its locks");
    assert_eq!(host.session().presence().get("alice", PresenceKind::Slide), None, "presence is removed on leave");
    assert_eq!(host.session().presence().get("eve", PresenceKind::Cursor).expect("eve remains").at, 1);
    assert_eq!(text_of(host.session().document().expect("document"), shape), "BHello");
}

#[test]
fn a_shape_box_step_converges_and_is_undone() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let mut replica = session_from(&document);
    let step = ChangeSet::new("alice:90", 0, "alice", vec![Op::ShapeGeometry { shape, rect: [140.0, 120.0, 240.0, 90.0] }]);
    server.submit(Role::Editor.into(), step.clone()).expect("the room applies the box");
    replica.apply_remote(step).expect("the replica applies the same box");
    assert_eq!(json_of(server.document()), json_of(replica.document()), "both replicas reach the same document");
    assert_eq!(bounds_of(server.document().expect("document"), shape), [140.0, 120.0, 240.0, 90.0]);

    server.undo(Role::Editor.into(), "alice").expect("the box comes back from its image");
    assert_eq!(bounds_of(server.document().expect("document"), shape), [100.0, 100.0, 200.0, 100.0]);
    server.redo(Role::Editor.into(), "alice").expect("the move is replayed");
    assert_eq!(bounds_of(server.document().expect("document"), shape), [140.0, 120.0, 240.0, 90.0]);
}

#[test]
fn a_solid_fill_step_converges_and_clears() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let mut replica = session_from(&document);
    let solid = ChangeSet::new("alice:91", 0, "alice", vec![Op::ShapeFill { shape, fill: FillValue::Solid { color: "#00A000".into() } }]);
    server.submit(Role::Editor.into(), solid.clone()).expect("the room applies the fill");
    replica.apply_remote(solid).expect("the replica applies the fill");
    assert_eq!(json_of(server.document()), json_of(replica.document()));
    assert_eq!(json_of(server.document())["slides"][0]["shapes"][0]["fill"]["kind"], "solid", "the fill is solid");

    let clear = ChangeSet::new("alice:92", 1, "alice", vec![Op::ShapeFill { shape, fill: FillValue::Clear }]);
    server.submit(Role::Editor.into(), clear.clone()).expect("the room clears the fill");
    replica.apply_remote(clear).expect("the replica clears it too");
    assert_eq!(json_of(server.document()), json_of(replica.document()));
    assert!(json_of(server.document())["slides"][0]["shapes"][0]["fill"].is_null(), "a cleared fill leaves no explicit value");
}

#[test]
fn a_slide_canvas_size_step_converges() {
    let document = seed();
    let mut server = session_from(&document);
    let mut replica = session_from(&document);
    let step = ChangeSet::new("alice:93", 0, "alice", vec![Op::SlideSize { width: 1280.0, height: 720.0 }]);
    server.submit(Role::Editor.into(), step.clone()).expect("the room resizes the canvas");
    replica.apply_remote(step).expect("the replica resizes it too");
    assert_eq!(json_of(server.document()), json_of(replica.document()), "the masters stretch by the same command");
    assert_eq!(server.document().expect("document").slide_size.width, 1280.0);

    // The canvas has no exact image, so the step is a barrier rather than a wrong undo.
    let refused = server.undo(Role::Editor.into(), "alice").expect_err("a canvas resize is not undoable");
    assert_eq!(refused.code, RejectCode::Invalid);
}

#[test]
fn a_notes_step_converges_and_a_late_step_is_dead() {
    let document = seed();
    let (slide, _) = first_slide(&document);
    let mut server = session_from(&document);
    let mut replica = session_from(&document);
    let step = ChangeSet::new("alice:94", 0, "alice", vec![Op::Notes { slide, text: "Welcome\nSay it clearly".into() }]);
    server.submit(Role::Editor.into(), step.clone()).expect("the room writes the notes");
    replica.apply_remote(step).expect("the replica writes them too");
    assert_eq!(json_of(server.document()), json_of(replica.document()));
    assert_eq!(notes_of(server.document().expect("document"), slide), "Welcome\nSay it clearly");

    // A notes step on a slide a peer deleted is dead and moves nothing.
    let remove = ChangeSet::new("bob:95", 1, "bob", vec![Op::SlideDelete { slide }]);
    server.submit(Role::Editor.into(), remove).expect("the slide is removed");
    let late = ChangeSet::new("alice:95", 2, "alice", vec![Op::Notes { slide, text: "too late".into() }]);
    let refused = server.submit(Role::Editor.into(), late).expect_err("the slide is gone");
    assert_eq!(refused.code, RejectCode::Dead);
    assert_eq!(server.version(), 2, "a refused step moves no version");
}

/// The placed box of one shape, for the rotation assertions.
fn xfrm_of(document: &Presentation, key: ShapeKey) -> deckcraft_model::Xfrm {
    let slide = document.slides.iter().find(|slide| slide.id.0 == key.slide).expect("slide");
    deckcraft_model::find_shape(&slide.shapes, deckcraft_model::ShapeId(key.shape)).expect("shape").xfrm.expect("a box")
}

/// The outline of one shape, present or not.
fn line_of(document: &Presentation, key: ShapeKey) -> Option<Line> {
    let slide = document.slides.iter().find(|slide| slide.id.0 == key.slide).expect("slide");
    deckcraft_model::find_shape(&slide.shapes, deckcraft_model::ShapeId(key.shape)).expect("shape").line.clone()
}

/// The effects of one shape, present or not.
fn effects_of(document: &Presentation, key: ShapeKey) -> Option<deckcraft_model::Effects> {
    let slide = document.slides.iter().find(|slide| slide.id.0 == key.slide).expect("slide");
    deckcraft_model::find_shape(&slide.shapes, deckcraft_model::ShapeId(key.shape)).expect("shape").effects.clone()
}

fn red() -> ColorRef {
    ColorRef::rgb(Rgba::rgb(0xFF, 0x00, 0x00))
}

fn blue() -> ColorRef {
    ColorRef::rgb(Rgba::rgb(0x00, 0x00, 0xFF))
}

#[test]
fn a_rotation_and_flip_step_converges_and_is_undone() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let mut replica = session_from(&document);
    let step = ChangeSet::new("alice:96", 0, "alice", vec![Op::ShapeRotation { shape, rot: 30.0, flip_h: true, flip_v: false }]);
    server.submit(Role::Editor.into(), step.clone()).expect("the room rotates and flips");
    replica.apply_remote(step).expect("the replica reaches the same transform");
    assert_eq!(json_of(server.document()), json_of(replica.document()), "both replicas reach the same document");
    let xfrm = xfrm_of(server.document().expect("document"), shape);
    assert_eq!(xfrm.rot, 30.0);
    assert!(xfrm.flip_h);
    assert!(!xfrm.flip_v);

    // A flip mirrors the rotation, so the exact image is the only safe undo.
    server.undo(Role::Editor.into(), "alice").expect("the transform comes back from its image");
    let original = xfrm_of(server.document().expect("document"), shape);
    assert_eq!(original.rot, 0.0);
    assert!(!original.flip_h);
    server.redo(Role::Editor.into(), "alice").expect("the transform is replayed");
    assert_eq!(xfrm_of(server.document().expect("document"), shape).rot, 30.0);
}

#[test]
fn a_gradient_fill_step_converges_and_is_undone() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let mut replica = session_from(&document);
    let gradient = Gradient {
        stops: vec![GradientStop { pos: 0.0, color: red() }, GradientStop { pos: 1.0, color: blue() }],
        shape: GradientShape::Linear { angle: 45.0, scaled: false },
        flip: None,
        rotate_with_shape: true,
        tile: [0.0; 4],
    };
    let step = ChangeSet::new("alice:97", 0, "alice", vec![Op::ShapeFill { shape, fill: FillValue::Gradient(gradient) }]);
    server.submit(Role::Editor.into(), step.clone()).expect("the room applies the gradient");
    replica.apply_remote(step).expect("the replica applies the same gradient");
    assert_eq!(json_of(server.document()), json_of(replica.document()), "the gradient round-trips");
    assert_eq!(json_of(server.document())["slides"][0]["shapes"][0]["fill"]["kind"], "gradient");

    server.undo(Role::Editor.into(), "alice").expect("the fill comes back from its image");
    assert!(json_of(server.document())["slides"][0]["shapes"][0]["fill"].is_null(), "the undo restores the inherited fill");
}

#[test]
fn a_pattern_fill_step_converges() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let mut replica = session_from(&document);
    let pattern = deckcraft_model::style::PatternFill { preset: "pct50".into(), fg: red(), bg: blue() };
    let step = ChangeSet::new("alice:98", 0, "alice", vec![Op::ShapeFill { shape, fill: FillValue::Pattern(pattern) }]);
    server.submit(Role::Editor.into(), step.clone()).expect("the room applies the pattern");
    replica.apply_remote(step).expect("the replica applies it too");
    assert_eq!(json_of(server.document()), json_of(replica.document()));
    assert_eq!(json_of(server.document())["slides"][0]["shapes"][0]["fill"]["kind"], "pattern");
}

#[test]
fn a_gradient_with_a_tile_rectangle_is_refused() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let gradient = Gradient {
        stops: vec![GradientStop { pos: 0.0, color: red() }, GradientStop { pos: 1.0, color: blue() }],
        shape: GradientShape::Linear { angle: 0.0, scaled: false },
        flip: None,
        rotate_with_shape: true,
        tile: [0.1, 0.0, 0.0, 0.0],
    };
    let step = ChangeSet::new("alice:99", 0, "alice", vec![Op::ShapeFill { shape, fill: FillValue::Gradient(gradient) }]);
    let refused = server.submit(Role::Editor.into(), step).expect_err("the command cannot rebuild the tile");
    assert_eq!(refused.code, RejectCode::Invalid);
    assert_eq!(server.version(), 0, "a refused step moves no version");
}

#[test]
fn an_outline_step_converges_and_is_undone() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let before = line_of(&document, shape);
    let mut server = session_from(&document);
    let mut replica = session_from(&document);
    let line = Line {
        fill: Some(Fill::solid(red())),
        width: Some(2.5),
        dash: Some(Dash::Preset { name: "dash".into() }),
        cap: Some(LineCap::Round),
        ..Default::default()
    };
    let step = ChangeSet::new("alice:100", 0, "alice", vec![Op::ShapeOutline { shape, outline: Some(Box::new(line.clone())) }]);
    server.submit(Role::Editor.into(), step.clone()).expect("the room draws the outline");
    replica.apply_remote(step).expect("the replica draws it too");
    assert_eq!(json_of(server.document()), json_of(replica.document()));
    assert_eq!(line_of(server.document().expect("document"), shape), Some(line));

    server.undo(Role::Editor.into(), "alice").expect("the outline comes back from its image");
    assert_eq!(line_of(server.document().expect("document"), shape), before);
    server.redo(Role::Editor.into(), "alice").expect("the outline is replayed");
    assert_eq!(line_of(server.document().expect("document"), shape).and_then(|line| line.width), Some(2.5));
}

#[test]
fn an_effects_step_converges_and_is_undone() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    assert_eq!(effects_of(&document, shape), None, "the seed has no effects");
    let mut server = session_from(&document);
    let mut replica = session_from(&document);
    let shadow = Shadow {
        color: ColorRef::rgb(Rgba::BLACK).with(deckcraft_model::ColorTransform::Alpha(40_000)),
        blur: 4.0,
        dist: 3.0,
        dir: 45.0,
        inner: false,
        sx: 1.0,
        sy: 1.0,
        kx: 0.0,
        ky: 0.0,
        align: "tl".into(),
        rotate_with_shape: false,
    };
    let glow = Glow { color: ColorRef::rgb(Rgba::rgb(0x00, 0xA0, 0x00)), radius: 12.0 };
    let effects = EffectsValue { shadow: Some(EffectChange::Set(shadow)), glow: Some(EffectChange::Set(glow)), ..Default::default() };
    let step = ChangeSet::new("alice:101", 0, "alice", vec![Op::ShapeEffects { shape, effects }]);
    server.submit(Role::Editor.into(), step.clone()).expect("the room applies the effects");
    replica.apply_remote(step).expect("the replica applies them too");
    assert_eq!(json_of(server.document()), json_of(replica.document()));
    let applied = effects_of(server.document().expect("document"), shape).expect("effects are there");
    assert!(applied.outer_shadow.is_some());
    assert_eq!(applied.glow.expect("a glow").radius, 12.0);

    server.undo(Role::Editor.into(), "alice").expect("the effects come back from their image");
    assert_eq!(effects_of(server.document().expect("document"), shape), None);
}

#[test]
fn a_shadow_the_command_cannot_name_is_refused() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let shadow = Shadow {
        color: ColorRef::rgb(Rgba::BLACK),
        blur: 4.0,
        dist: 3.0,
        dir: 45.0,
        inner: false,
        sx: 1.2,
        sy: 1.0,
        kx: 0.0,
        ky: 0.0,
        align: "tl".into(),
        rotate_with_shape: false,
    };
    let effects = EffectsValue { shadow: Some(EffectChange::Set(shadow)), ..Default::default() };
    let step = ChangeSet::new("alice:102", 0, "alice", vec![Op::ShapeEffects { shape, effects }]);
    let refused = server.submit(Role::Editor.into(), step).expect_err("a scaled shadow is not expressible");
    assert_eq!(refused.code, RejectCode::Invalid);
    assert_eq!(server.version(), 0);
}
