//! Conformance cases for the first adapter increment, ported from the branch's own suite
//! (`collab/pr16` `two_clients.rs`/`restarted_room.rs`): two clients converge, a restarted room
//! replays its journal, a stale structural step is refused, a viewer is refused and still
//! receives, and a commit `409` keeps the original.
//!
//! The cases run headless, without a socket, against `deckcraft-engine`; the assertions are about
//! the document and the version, not about a transport message.

use std::sync::Arc;

use craft_live::{
    Body as LiveBody, DocumentId, Join, JoinRequest, Presence as _, Role as ContractRole, Scope as ContractScope, Sequence, Session as _,
    SessionError,
};
use deckcraft_collab_adapter::{
    AnimationEdit, AnimationOptionsValue, AnimationTimingValue, CellAlignValue, CellBordersValue, CellFillValue, CellKey, CellMarginsValue,
    ChangeSet, ChartDataValue, ChartOptionsValue, ChartSeriesData, ChartType, Class, CommitError, CommitSink, ContractSession, EffectChange,
    EffectsValue, FillValue, Host, HostFrame, LockTable, Op, Origin, Peer, Presence, PresenceEntry, PresenceFrame, PresenceKind, PresenceRemoval,
    RejectCode, Role, RunFormat, Scope, Session, ShapeKey, SlideKey, SlideTransition, SmartArtChange, Snapshot, TableOptionsValue, TableProperty,
    TableStructure, adapter_role, live_role, load_session, save_session,
};
use deckcraft_engine::Session as Engine;
use deckcraft_model::anim::{MAX_ANIMATIONS, TextBuild};
use deckcraft_model::style::{Dash, Glow, Gradient, GradientShape, GradientStop, Line, LineCap, Shadow};
use deckcraft_model::{
    AnimClass, AnimStart, Animation, ColorRef, CustomShow, Fill, MediaId, Presentation, Rgba, Section, Shape, ShapeId, ShapeKind, SlideId, TextBody,
    Transition, Xfrm,
};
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
    server.verify_texts().expect("the shared store matches the authoritative engine");
    replica.verify_texts().expect("the replica's shared store matches its engine");
}

#[test]
fn notes_text_is_addressed_through_the_shared_store() {
    let document = seed();
    let (slide, _) = first_slide(&document);
    let mut server = session_from(&document);
    let mut replica = session_from(&document);
    let notes = ChangeSet::new("alice:61", 0, "alice", vec![Op::Notes { slide, text: "speaker notes".into() }]);
    server.submit(Role::Editor.into(), notes.clone()).expect("the notes land");
    replica.apply_remote(notes).expect("the replica applies them");
    assert_eq!(notes_of(server.document().expect("document"), slide), "speaker notes");
    server.verify_texts().expect("the notes text is in the shared store");
    replica.verify_texts().expect("the replica's notes text matches its engine");

    server.undo(Role::Editor.into(), "alice").expect("the notes are taken back");
    let undo = server.journal().last().cloned().expect("the undo is journaled");
    assert_eq!(undo.origin, Origin::Undo);
    replica.apply_remote(undo).expect("the replica applies the undo");
    assert_eq!(notes_of(server.document().expect("document"), slide), "", "the slide restore reseeds the notes");
    server.verify_texts().expect("the restored notes body matches the engine");
    replica.verify_texts().expect("the replica's restored notes match its engine");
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
    server.verify_texts().expect("the tombstoned range and the surviving insert match the engine");
    replica.verify_texts().expect("the replica's store matches its engine");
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
    server.verify_texts().expect("the batch and the concurrent insert match the engine");
    replica.verify_texts().expect("the replica's store matches its engine");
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
    server.verify_texts().expect("the tie matches the engine");
    replica.verify_texts().expect("the replica's store matches its engine");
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
    server.verify_texts().expect("the batch matches the engine");
    replica.verify_texts().expect("the replica's store matches its engine");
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
    server.verify_texts().expect("the undo and redo restore the exact replicated text");
    replica.verify_texts().expect("the replica's store matches its engine");
}

#[test]
fn concurrent_cell_inserts_and_a_per_actor_undo_keep_the_replica_parity() {
    let document = seed_table();
    let shape = table_key(&document);
    let left = CellKey::new(0, 0);
    let right = CellKey::new(0, 1);
    let mut server = session_from(&document);
    let mut replica = session_from(&document);
    let alice = ChangeSet::new("alice:62", 0, "alice", vec![Op::CellInsert { shape, cell: left, at: 0, text: "L".into() }]);
    let bob = ChangeSet::new("bob:62", 0, "bob", vec![Op::CellInsert { shape, cell: right, at: 0, text: "R".into() }]);
    for set in [alice, bob] {
        server.submit(Role::Editor.into(), set.clone()).expect("the cell edit lands");
        replica.apply_remote(set).expect("the replica applies it");
    }
    server.verify_texts().expect("both cells are in the shared store");
    replica.verify_texts().expect("the replica's store matches its engine");

    server.undo(Role::Editor.into(), "alice").expect("alice takes only her cell back");
    let undo = server.journal().last().cloned().expect("the undo is journaled");
    replica.apply_remote(undo).expect("the replica applies the undo");
    assert_eq!(json_of(server.document()), json_of(replica.document()), "the replicas converge after the undo");
    assert_eq!(cell_text_of(server.document().expect("document"), shape, left), "", "alice's cell is back to empty");
    assert_eq!(cell_text_of(server.document().expect("document"), shape, right), "R", "bob's cell is untouched");
    server.verify_texts().expect("the undo restored the exact cell text");
    replica.verify_texts().expect("the replica's store matches its undo");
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
    // A set that carries a `history` field is refused at the submission entry, before its restore
    // images could be written; a plain edit that carries one is refused lower down as `Invalid`.
    assert_eq!(refused.code, RejectCode::Forbidden);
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

    let stale = PresenceFrame {
        entries: vec![PresenceEntry { actor: "alice".into(), kind: PresenceKind::Cursor, value: json!({"at": [0, 0]}), at: 0 }],
        ..PresenceFrame::default()
    };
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
    let presence_in = PresenceFrame {
        entries: vec![PresenceEntry { actor: "eve".into(), kind: PresenceKind::Cursor, value: json!({"at": [1, 1]}), at: 1 }],
        ..PresenceFrame::default()
    };
    let fanout = host.receive(&viewer, HostFrame::Presence { frame: presence_in }, 3).remove(0);
    assert!(matches!(fanout, HostFrame::Presence { .. }), "a viewer publishes too");

    // Leaving is a session end: the actor's locks and presence go, the document stays, and the
    // removal is announced so existing replicas drop the participant.
    let before = host.session().version();
    let departure = host.receive(&alice, HostFrame::Leave, 4).remove(0);
    let HostFrame::Presence { frame } = departure else { panic!("a session end is announced") };
    assert_eq!(frame.removed.len(), 1, "the removed actor is named");
    assert_eq!(frame.removed[0].actor, "alice");
    assert_eq!(host.session().version(), before);
    assert!(host.locks().is_empty(), "a session end drops its locks");
    assert_eq!(host.session().presence().get("alice", PresenceKind::Slide), None, "presence is removed on leave");
    assert_eq!(host.session().presence().get("eve", PresenceKind::Cursor).expect("eve remains").at, 1);
    assert_eq!(text_of(host.session().document().expect("document"), shape), "BHello");
}

#[test]
fn a_host_history_move_takes_back_one_actors_step_for_every_replica() {
    let document = seed();
    let (slide, shape) = first_slide(&document);
    let mut host = Host::new(session_from(&document), LockTable::new(30));
    let alice = Peer::new("alice", Role::Editor);
    let bob = Peer::new("bob", Role::Editor);
    let viewer = Peer::new("eve", Role::Viewer);
    host.receive(&alice, HostFrame::Join, 0);
    host.receive(&bob, HostFrame::Join, 1);
    assert!(!host.can_undo("alice"), "a fresh actor has no step to take back");

    let typed = ChangeSet::new("alice:100", 0, "alice", vec![Op::TextInsert { shape, at: 0, text: "A".into() }]);
    host.receive(&alice, HostFrame::Submit { set: typed }, 2);
    let notes = ChangeSet::new("bob:101", 1, "bob", vec![Op::Notes { slide, text: "Bob's notes".into() }]);
    host.receive(&bob, HostFrame::Submit { set: notes }, 3);
    assert!(host.can_undo("alice"), "the room holds alice's step");

    // The host moves alice's history, not a client's set: the answer is the journaled rollback as
    // an apply for every replica, so the author's window adopts it without having sent it.
    let answers = host.undo(&alice);
    let [HostFrame::Apply { version, set }] = answers.as_slice() else { panic!("an undo is an apply") };
    assert_eq!(*version, 3, "the undo is a set of its own");
    assert_eq!(set.origin, Origin::Undo);
    assert_eq!(set.actor, "alice");
    assert_eq!(text_of(host.session().document().expect("document"), shape), "Hello", "alice's step is taken back");
    assert!(json_of(host.session().document())["slides"][0]["notes"].to_string().contains("Bob's notes"), "bob's later edit stands");
    assert!(!host.can_undo("alice"), "the only step was taken back");
    assert!(host.can_redo("alice"));

    let redone = host.redo(&alice);
    let [HostFrame::Apply { version, set }] = redone.as_slice() else { panic!("a redo is an apply") };
    assert_eq!(*version, 4);
    assert_eq!(set.origin, Origin::Redo);
    assert_eq!(text_of(host.session().document().expect("document"), shape), "AHello", "redo replays the step");

    let refused = host.undo(&viewer);
    let [HostFrame::Rejected { reject }] = refused.as_slice() else { panic!("a viewer is refused") };
    assert_eq!(reject.code, RejectCode::Forbidden, "the room gates the host history move too");

    // A peer's request frame reaches the same seam with the same answer: the room moves its own
    // stack and journals the rollback; nothing the caller sent is taken as a set.
    let base = host.session().version();
    let typed_again = ChangeSet::new("alice:102", base, "alice", vec![Op::TextInsert { shape, at: 0, text: "B".into() }]);
    host.receive(&alice, HostFrame::Submit { set: typed_again }, 5);
    let answered = host.receive(&alice, HostFrame::History { undo: true }, 6);
    let [HostFrame::Apply { version, set }] = answered.as_slice() else { panic!("a history request is an apply") };
    assert_eq!(*version, base + 2, "the requested undo is a set of its own");
    assert_eq!(set.origin, Origin::Undo);
    assert_eq!(text_of(host.session().document().expect("document"), shape), "AHello", "the request takes back the latest step");
}

#[test]
fn a_role_change_on_the_host_gates_the_next_frame_and_a_revocation_ends_the_grant() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut host = Host::new(session_from(&document), LockTable::new(30));
    let alice = Peer::new("alice", Role::Editor);
    let bob = Peer::new("bob", Role::Editor);
    host.receive(&alice, HostFrame::Join, 0);
    host.receive(&bob, HostFrame::Join, 1);
    host.acquire(&alice, Scope::presentation(), 1).expect("alice takes the slide list");

    // The room demotes the live peer: its next frame is gated with the new role, and the lock a
    // viewer may not hold is released for somebody who writes.
    assert_eq!(host.grant("alice", Role::Viewer), Some(Role::Editor));
    let edit = ChangeSet::new("alice:90", 0, "alice", vec![Op::TextSet { shape, text: "late".into() }]);
    let answer = host.receive(&alice, HostFrame::Submit { set: edit }, 2).remove(0);
    let HostFrame::Rejected { reject } = answer else { panic!("a demoted viewer cannot edit") };
    assert_eq!(reject.code, RejectCode::Forbidden);
    host.acquire(&bob, Scope::presentation(), 2).expect("the demoted scope is free");

    // A promotion applies just as immediately, and the owner is the role that may end the room.
    host.grant("bob", Role::Owner);
    assert_eq!(host.role_of("bob"), Some(Role::Owner));
    assert!(Role::Owner.may_close());
    assert!(!Role::Editor.may_close());

    // Revocation drops the role, the locks and the presence, and names the removal for the others.
    host.session_mut().presence_mut().publish("alice", PresenceKind::Slide, json!(2));
    let HostFrame::Presence { frame } = host.revoke("alice") else { panic!("a revocation is announced") };
    assert_eq!(frame.removed[0].actor, "alice");
    assert_eq!(host.role_of("alice"), None);
    assert_eq!(host.session().presence().get("alice", PresenceKind::Slide), None);

    // A rejoin records the ticket's role again; refusing the old ticket is the transport's job.
    host.receive(&alice, HostFrame::Join, 3);
    assert_eq!(host.role_of("alice"), Some(Role::Editor));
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

// --- Review fixes (15 CodeRabbit Major threads on #2791) -------------------------------------

/// A deck of `count` blank slides, each with a distinct id.
fn seed_slides(count: usize) -> Presentation {
    let mut engine = Engine::with_new();
    let title = engine.doc().expect("doc").doc.slides[0].id;
    for _ in 0..count {
        engine.execute("slide.new", &json!({"layout": "blank", "at": 1})).expect("blank slide");
    }
    engine.execute("slide.delete", &json!({"ids": [title.0]})).expect("drop the title slide");
    engine.doc().expect("doc").doc.as_ref().clone()
}

/// A two-slide deck that belongs to one section and one custom show.
fn seed_with_refs() -> (Presentation, Vec<u32>) {
    let document = seed();
    let mut engine = engine_with(&document);
    engine.execute("slide.new", &json!({"layout": "blank", "at": 1})).expect("second slide");
    let mut document = engine.doc().expect("doc").doc.as_ref().clone();
    let ids: Vec<u32> = document.slides.iter().map(|slide| slide.id.0).collect();
    let slides = || ids.iter().copied().map(SlideId).collect::<Vec<_>>();
    document.sections = vec![Section { name: "One".into(), slides: slides() }];
    document.custom_shows = vec![CustomShow { name: "Show".into(), slides: slides() }];
    (document, ids)
}

#[test]
fn a_redo_is_invalidated_when_a_peer_deletes_the_enclosing_shape() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    server
        .submit(Role::Editor.into(), ChangeSet::new("alice:90", 0, "alice", vec![Op::TextInsert { shape, at: 0, text: "A".into() }]))
        .expect("alice types");
    server.undo(Role::Editor.into(), "alice").expect("alice takes it back");

    // Bob removes the shape the redo body lived in. The redo entry is keyed by the body, so an
    // exact-key comparison would keep a branch whose object is gone.
    server.submit(Role::Editor.into(), ChangeSet::new("bob:90", 2, "bob", vec![Op::ShapeDelete { shape }])).expect("bob deletes the shape");

    let refused = server.redo(Role::Editor.into(), "alice").expect_err("the branch is gone with its shape");
    assert_eq!(refused.code, RejectCode::Invalid, "no redo entry remains to refuse as an undo conflict");
    assert_eq!(server.version(), 3, "the refused redo moves nothing");
}

#[test]
fn a_step_whose_image_exceeds_the_restore_limits_is_a_barrier() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    // 4097 newlines make a 4098-paragraph body: the engine accepts it, but a redo restore would
    // be refused by the same limit that guards a hostile snapshot.
    let huge = "\n".repeat(4097);
    server
        .submit(Role::Editor.into(), ChangeSet::new("alice:91", 0, "alice", vec![Op::TextInsert { shape, at: 0, text: huge }]))
        .expect("the room accepts the edit");

    let refused = server.undo(Role::Editor.into(), "alice").expect_err("the step is a barrier, not a lying redo");
    assert_eq!(refused.code, RejectCode::Invalid);
    assert_eq!(server.version(), 1, "a barrier still keeps its place in the history");
}

#[test]
fn the_host_binds_a_set_to_the_authenticated_peer() {
    let document = seed();
    let mut host = Host::new(session_from(&document), LockTable::new(30));
    let alice = Peer::new("alice", Role::Editor);
    let bob = Peer::new("bob", Role::Editor);
    host.acquire(&alice, Scope::presentation(), 0).expect("alice holds the presentation lock");

    let forged = ChangeSet::new("bob:92", 0, "alice", vec![Op::SlideInsert { layout: "blank".into(), at: 1 }]);
    let answer = host.receive(&bob, HostFrame::Submit { set: forged }, 1).remove(0);
    let HostFrame::Rejected { reject } = answer else { panic!("an actor mismatch is refused") };
    assert_eq!(reject.code, RejectCode::Forbidden);
    assert_eq!(host.session().version(), 0, "the refusal moves nothing");

    // The same set under bob's own name still needs bob's lock, which he does not hold.
    let honest = ChangeSet::new("bob:93", 0, "bob", vec![Op::SlideInsert { layout: "blank".into(), at: 1 }]);
    let answer = host.receive(&bob, HostFrame::Submit { set: honest }, 1).remove(0);
    let HostFrame::Rejected { reject } = answer else { panic!("a structural step without a lock is refused") };
    assert_eq!(reject.code, RejectCode::Locked);
}

#[test]
fn a_client_cannot_submit_a_history_move() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    server
        .submit(Role::Editor.into(), ChangeSet::new("alice:94", 0, "alice", vec![Op::TextInsert { shape, at: 0, text: "A".into() }]))
        .expect("alice types");
    server.undo(Role::Editor.into(), "alice").expect("alice takes it back");

    let mut forged = server.journal().last().cloned().expect("the undo set").clone();
    forged.id = "forged:94".into();
    let refused = server.submit(Role::Editor.into(), forged).expect_err("a history set is not a client submission");
    assert_eq!(refused.code, RejectCode::Forbidden);
    assert_eq!(server.version(), 2, "the refused set moves nothing");
}

#[test]
fn an_offset_step_authored_before_compaction_is_stale() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    server
        .submit(Role::Editor.into(), ChangeSet::new("alice:95", 0, "alice", vec![Op::TextSet { shape, text: "XHello".into() }]))
        .expect("the body is replaced");
    server.compact().expect("the journal folds into the base");

    // An in-flight version-0 delete still names the old body; compaction removed the journal that
    // would resolve it, so it is refused with the head instead of deleting the wrong character.
    let stale = ChangeSet::new("alice:96", 0, "alice", vec![Op::TextDelete { shape, from: 0, to: 1 }]);
    let refused = server.submit(Role::Editor.into(), stale).expect_err("the base predates compaction");
    assert_eq!(refused.code, RejectCode::Stale);
    assert_eq!(refused.hint, Some(1));

    // An offset authored at the compacted head still applies.
    server
        .submit(Role::Editor.into(), ChangeSet::new("alice:97", 1, "alice", vec![Op::TextInsert { shape, at: 0, text: "Y".into() }]))
        .expect("the compacted head is a valid base");
    assert_eq!(text_of(server.document().expect("document"), shape), "YXHello");
}

#[test]
fn a_same_set_replacement_resolves_its_own_offsets() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    server
        .submit(Role::Editor.into(), ChangeSet::new("bob:98", 0, "bob", vec![Op::TextSet { shape, text: "peer".into() }]))
        .expect("a peer replaces the body");

    // A version-0 set replaces the body again and then deletes from *its own* new text. The
    // guard must not judge that delete against the peer's body.
    let set = ChangeSet::new("alice:98", 0, "alice", vec![Op::TextSet { shape, text: "abc".into() }, Op::TextDelete { shape, from: 0, to: 1 }]);
    server.submit(Role::Editor.into(), set).expect("the set's own replacement is the delete's base");
    assert_eq!(text_of(server.document().expect("document"), shape), "bc");
}

#[test]
fn a_compacted_resend_stays_idempotent_after_restore() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let first = ChangeSet::new("alice:99", 0, "alice", vec![Op::TextSet { shape, text: "one".into() }]);
    server.submit(Role::Editor.into(), first.clone()).expect("the first set");
    server.compact().expect("the journal folds into the base");
    server
        .submit(Role::Editor.into(), ChangeSet::new("alice:100", 1, "alice", vec![Op::TextSet { shape, text: "two".into() }]))
        .expect("the second set");

    let mut restored = server.snapshot().restore().expect("the image replays");
    assert_eq!(restored.version(), 2);
    let replay = restored.apply_remote(first).expect("a resent compacted set is recognised");
    assert!(replay.replayed, "the retained id makes the resend idempotent");
    assert_eq!(text_of(restored.document().expect("document"), shape), "two", "the resend does not overwrite the later set");
}

#[test]
fn a_peer_cannot_saturate_the_presence_clock() {
    let mut room = Presence::default();
    let poisoned = PresenceFrame {
        entries: vec![PresenceEntry { actor: "mallory".into(), kind: PresenceKind::Cursor, value: json!(null), at: u64::MAX }],
        ..PresenceFrame::default()
    };
    assert_eq!(room.merge(poisoned), 1, "the malicious entry lands under its own key");
    assert!(room.clock() < u64::MAX, "a remote tick never moves the local clock");

    let tick = room.publish("alice", PresenceKind::Cursor, json!({"at": [1, 1]}));
    assert!(tick < u64::MAX, "alice still gets a usable tick");
    let newer = PresenceFrame {
        entries: vec![PresenceEntry { actor: "alice".into(), kind: PresenceKind::Cursor, value: json!({"at": [2, 2]}), at: tick + 1 }],
        ..PresenceFrame::default()
    };
    assert_eq!(room.merge(newer.clone()), 1, "a later alice value is accepted");
    assert_eq!(room.merge(newer), 0, "a duplicated frame stays idempotent");
    assert_eq!(room.get("alice", PresenceKind::Cursor).expect("entry").value, json!({"at": [2, 2]}));
}

#[test]
fn same_caret_inserts_keep_their_order_after_a_replay() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    server
        .submit(Role::Editor.into(), ChangeSet::new("seed:101", 0, "seed", vec![Op::TextSet { shape, text: "ab".into() }]))
        .expect("a two-character body");
    server
        .submit(Role::Editor.into(), ChangeSet::new("seed:102", 1, "seed", vec![Op::TextDelete { shape, from: 0, to: 1 }]))
        .expect("delete the first character");
    // Both inserts are authored against version 1, where 'a' was still visible: the caret sits
    // before a tombstone. The second must land after the first, in the live room and on replay.
    server
        .submit(Role::Editor.into(), ChangeSet::new("alice:103", 1, "alice", vec![Op::TextInsert { shape, at: 0, text: "X".into() }]))
        .expect("the first insert");
    server
        .submit(Role::Editor.into(), ChangeSet::new("alice:104", 1, "alice", vec![Op::TextInsert { shape, at: 0, text: "Y".into() }]))
        .expect("the second insert");
    assert_eq!(text_of(server.document().expect("document"), shape), "XYb");

    let restored = server.snapshot().restore().expect("the journal replays");
    assert_eq!(text_of(restored.document().expect("document"), shape), "XYb", "the replay resolves the same anchors");
    assert_eq!(json_of(restored.document()), json_of(server.document()));
}

#[test]
fn a_multi_slide_undo_restores_the_original_order() {
    let document = seed_slides(4);
    let ids: Vec<u32> = document.slides.iter().map(|slide| slide.id.0).collect();
    let mut server = session_from(&document);
    // Delete C then B in one set: the before images are C@2 and B@1.
    let remove =
        ChangeSet::new("alice:105", 0, "alice", vec![Op::SlideDelete { slide: SlideKey(ids[2]) }, Op::SlideDelete { slide: SlideKey(ids[1]) }]);
    server.submit(Role::Editor.into(), remove).expect("both slides are removed");
    assert_eq!(server.document().expect("document").slides.iter().map(|s| s.id.0).collect::<Vec<_>>(), vec![ids[0], ids[3]]);

    server.undo(Role::Editor.into(), "alice").expect("the group comes back");
    assert_eq!(
        server.document().expect("document").slides.iter().map(|s| s.id.0).collect::<Vec<_>>(),
        ids,
        "B and C return to their original positions"
    );
}

#[test]
fn a_deleted_slide_returns_to_its_section_and_custom_show() {
    let (document, ids) = seed_with_refs();
    let mut server = Session::new(engine_with(&document)).expect("session");
    server
        .submit(Role::Editor.into(), ChangeSet::new("alice:106", 0, "alice", vec![Op::SlideDelete { slide: SlideKey(ids[1]) }]))
        .expect("the slide is removed");

    server.undo(Role::Editor.into(), "alice").expect("the slide comes back");
    let document = server.document().expect("document");
    assert_eq!(document.sections[0].slides.iter().map(|id| id.0).collect::<Vec<_>>(), ids, "the section membership is restored");
    assert_eq!(document.custom_shows[0].slides.iter().map(|id| id.0).collect::<Vec<_>>(), ids, "the custom show membership is restored");
}

#[test]
fn a_shape_delete_with_an_animation_is_a_barrier() {
    let document = seed();
    let shape_id = document.slides[0].shapes[0].id;
    let mut animated = document.clone();
    let mut slide = (*animated.slides[0]).clone();
    slide.animations.push(Animation { shape: shape_id, ..Default::default() });
    animated.slides[0] = Arc::new(slide);
    let (_, shape) = first_slide(&animated);
    let mut server = Session::new(engine_with(&animated)).expect("session");

    server.submit(Role::Editor.into(), ChangeSet::new("alice:107", 0, "alice", vec![Op::ShapeDelete { shape }])).expect("the shape is removed");
    let refused = server.undo(Role::Editor.into(), "alice").expect_err("the lost animation cannot be put back");
    assert_eq!(refused.code, RejectCode::Invalid);
    assert_eq!(server.version(), 1, "the barrier keeps its place");
}

#[test]
fn a_snapshot_names_embedded_media_by_id() {
    let mut document = seed();
    let bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3, 4];
    let id = document.add_media("pic.png", "image/png", bytes.clone()).expect("media id");
    let server = Session::new(engine_with(&document)).expect("session");

    let image = server.snapshot().encode().expect("encode");
    let decoded = Snapshot::decode(&image).expect("decode");
    assert_eq!(decoded.media, vec![id.0], "the image names the payload instead of carrying it");
    assert!(!image.windows(bytes.len()).any(|window| window == bytes.as_slice()), "the bytes are not in the image");

    let alone = decoded.clone().restore().expect("the image replays without a store");
    let placeholder = alone.document().expect("document").media.iter().find(|item| item.id == id).expect("the media item");
    assert!(placeholder.data.is_empty(), "an image alone restores the id, not the payload");

    let restored = decoded.restore_with([(id.0, bytes.clone())]).expect("the image replays with the store's payload");
    let media = restored.document().expect("document").media.iter().find(|item| item.id == id).expect("the media item");
    assert_eq!(media.data.as_slice(), bytes.as_slice(), "the room's store gave the payload back by id");
}

#[test]
fn an_image_written_with_media_bytes_decodes_to_its_ids() {
    let mut document = seed();
    let bytes = vec![9u8, 8, 7, 6];
    let id = document.add_media("old.png", "image/png", bytes.clone()).expect("media id");
    let server = Session::new(engine_with(&document)).expect("session");

    let mut image: serde_json::Value = serde_json::from_slice(&server.snapshot().encode().expect("encode")).expect("json");
    image["media"] = json!([[id.0, bytes]]);
    let legacy = Snapshot::decode(&serde_json::to_vec(&image).expect("json")).expect("an older image decodes");
    assert_eq!(legacy.media, vec![id.0], "the pair an older image wrote decodes to the id alone");
}

#[test]
fn a_payload_that_lands_after_the_image_fills_the_document() {
    let mut document = seed();
    let bytes = vec![5u8, 4, 3, 2, 1];
    let id = document.add_media("late.png", "image/png", bytes.clone()).expect("media id");
    let server = Session::new(engine_with(&document)).expect("session");

    let mut room = server.snapshot().restore().expect("the image replays without a store");
    assert!(!room.install_media(id.0 + 1000, bytes.clone()), "an id the document does not name is ignored");
    assert!(room.install_media(id.0, bytes.clone()), "the document names the id");
    let media = room.document().expect("document").media.iter().find(|item| item.id == id).expect("the media item");
    assert_eq!(media.data.as_slice(), bytes.as_slice(), "an upload after the restore fills the payload");
}

// --- Second review round (13 CodeRabbit threads on #2791) -------------------------------------

/// A one-slide deck with two text shapes.
fn seed_two_shapes() -> (Presentation, ShapeKey, ShapeKey) {
    let mut engine = Engine::with_new();
    let title = engine.doc().expect("doc").doc.slides[0].id;
    engine.execute("slide.new", &json!({"layout": "blank", "at": 1})).expect("blank slide");
    engine.execute("slide.delete", &json!({"ids": [title.0]})).expect("drop the title slide");
    engine.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 200, 100], "text": "x"})).expect("x");
    engine.execute("shape.insert", &json!({"preset": "rect", "rect": [400, 100, 200, 100], "text": "y"})).expect("y");
    let document = engine.doc().expect("doc").doc.as_ref().clone();
    let slide = &document.slides[0];
    let keys: Vec<ShapeKey> = slide.shapes.iter().map(|shape| ShapeKey::new(slide.id, shape.id)).collect();
    (document, keys[0], keys[1])
}

/// A one-slide deck with four top-level shapes, in stacking order.
fn seed_four_shapes() -> (Presentation, Vec<ShapeKey>) {
    let mut engine = Engine::with_new();
    let title = engine.doc().expect("doc").doc.slides[0].id;
    engine.execute("slide.new", &json!({"layout": "blank", "at": 1})).expect("blank slide");
    engine.execute("slide.delete", &json!({"ids": [title.0]})).expect("drop the title slide");
    for i in 0..4 {
        engine.execute("shape.insert", &json!({"preset": "rect", "rect": [100 + i * 60, 100, 50, 50]})).expect("shape");
    }
    let document = engine.doc().expect("doc").doc.as_ref().clone();
    let slide = &document.slides[0];
    let keys = slide.shapes.iter().map(|shape| ShapeKey::new(slide.id, shape.id)).collect();
    (document, keys)
}

fn shape_ids(document: &Presentation) -> Vec<u32> {
    document.slides[0].shapes.iter().map(|shape| shape.id.0).collect()
}

#[test]
fn a_dependent_redo_branch_is_pruned_with_its_parent() {
    let (document, x, y) = seed_two_shapes();
    let mut server = session_from(&document);
    // One step edits both bodies, then a second edits X alone.
    server
        .submit(
            Role::Editor.into(),
            ChangeSet::new(
                "alice:110",
                0,
                "alice",
                vec![Op::TextInsert { shape: x, at: 0, text: "A".into() }, Op::TextInsert { shape: y, at: 0, text: "B".into() }],
            ),
        )
        .expect("both bodies");
    server
        .submit(Role::Editor.into(), ChangeSet::new("alice:111", 1, "alice", vec![Op::TextInsert { shape: x, at: 0, text: "C".into() }]))
        .expect("X alone");
    server.undo(Role::Editor.into(), "alice").expect("undo the second step");
    server.undo(Role::Editor.into(), "alice").expect("undo the first step");

    // Bob deletes Y's shape: the first redo branch goes. The second expects the first branch's X,
    // so it must go too instead of answering UndoConflict forever.
    server.submit(Role::Editor.into(), ChangeSet::new("bob:112", 4, "bob", vec![Op::ShapeDelete { shape: y }])).expect("bob deletes Y");

    let refused = server.redo(Role::Editor.into(), "alice").expect_err("the whole dependent branch is gone");
    assert_eq!(refused.code, RejectCode::Invalid, "no redo entry remains");
    assert_eq!(server.version(), 5, "the refused redo moves nothing");
}

#[test]
fn a_presence_frame_must_carry_only_the_authenticated_peer() {
    let document = seed();
    let mut host = Host::new(session_from(&document), LockTable::new(30));
    let bob = Peer::new("bob", Role::Editor);

    let forged = PresenceFrame {
        entries: vec![PresenceEntry { actor: "alice".into(), kind: PresenceKind::Cursor, value: json!({"at": [9, 9]}), at: 9 }],
        ..PresenceFrame::default()
    };
    let answer = host.receive(&bob, HostFrame::Presence { frame: forged }, 0).remove(0);
    let HostFrame::Rejected { reject } = answer else { panic!("a foreign actor is refused") };
    assert_eq!(reject.code, RejectCode::Forbidden);
    assert!(host.session().presence().is_empty(), "nothing was merged");

    let own = PresenceFrame {
        entries: vec![PresenceEntry { actor: "bob".into(), kind: PresenceKind::Cursor, value: json!({"at": [1, 1]}), at: 1 }],
        ..PresenceFrame::default()
    };
    let answer = host.receive(&bob, HostFrame::Presence { frame: own }, 0).remove(0);
    assert!(matches!(answer, HostFrame::Presence { .. }), "the peer's own presence is accepted");

    // Only the host may remove a participant.
    let removal = PresenceFrame { entries: Vec::new(), removed: vec![PresenceRemoval { actor: "alice".into(), at: 2 }] };
    let answer = host.receive(&bob, HostFrame::Presence { frame: removal }, 0).remove(0);
    let HostFrame::Rejected { reject } = answer else { panic!("a peer cannot remove another actor") };
    assert_eq!(reject.code, RejectCode::Forbidden);
}

#[test]
fn a_leave_reaches_replicas_as_a_removal() {
    let document = seed();
    let mut host = Host::new(session_from(&document), LockTable::new(30));
    let alice = Peer::new("alice", Role::Editor);
    host.session_mut().presence_mut().publish("alice", PresenceKind::Slide, json!(0));

    let mut replica = Presence::default();
    replica.merge(host.session().presence().handoff());
    assert!(replica.get("alice", PresenceKind::Slide).is_some());

    let departure = host.receive(&alice, HostFrame::Leave, 1).remove(0);
    let HostFrame::Presence { frame } = departure else { panic!("a leave is announced") };
    let tick = frame.removed[0].at;
    assert_eq!(replica.merge(frame), 1, "the removal drops the actor on the replica");
    assert!(replica.get("alice", PresenceKind::Slide).is_none());

    // A frame that was in flight before the departure must not bring the actor back.
    let delayed = PresenceFrame {
        entries: vec![PresenceEntry { actor: "alice".into(), kind: PresenceKind::Slide, value: json!(0), at: tick }],
        ..PresenceFrame::default()
    };
    assert_eq!(replica.merge(delayed), 0, "a delayed frame is below the tombstone");
    assert!(replica.get("alice", PresenceKind::Slide).is_none());
}

#[test]
fn an_accepted_structural_resend_is_acknowledged_without_a_new_lock() {
    let document = seed();
    let mut server = session_from(&document);
    let mut locks = LockTable::new(5);
    server.acquire_lock(Role::Editor.into(), &mut locks, Scope::presentation(), "alice", 0).expect("alice takes the lock");
    let insert = ChangeSet::new("alice:113", 0, "alice", vec![Op::SlideInsert { layout: "blank".into(), at: 1 }]);
    let accepted = server.submit_locked(Role::Editor.into(), &locks, insert.clone(), 1).expect("the lock covers the step");
    assert!(!accepted.replayed);
    assert_eq!(server.version(), 1);

    // The lock is long expired when the answer is lost and the step is resent.
    let resend = server.submit_locked(Role::Editor.into(), &locks, insert, 10).expect("an accepted id is acknowledged before the lock");
    assert!(resend.replayed, "the resend is a replay, not a second write");
    assert_eq!(server.version(), 1, "the document did not move again");
}

#[test]
fn a_deleted_target_returns_its_recovery_after_compaction() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    server.submit(Role::Editor.into(), ChangeSet::new("bob:114", 0, "bob", vec![Op::ShapeDelete { shape }])).expect("bob deletes the shape");
    server.compact().expect("the journal folds into the base");

    // The target is gone, so the missing body is `Dead` and carries the typed copy — the
    // compaction guard must not answer `Stale` first and lose it.
    let late = ChangeSet::new("alice:114", 0, "alice", vec![Op::TextInsert { shape, at: 0, text: "X".into() }]);
    let refused = server.submit(Role::Editor.into(), late).expect_err("the target is gone");
    assert_eq!(refused.code, RejectCode::Dead);
    assert_eq!(refused.recovered.as_ref().expect("the typed copy").text, "X");
}

#[test]
fn an_offset_base_above_the_head_is_stale() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    server.submit(Role::Editor.into(), ChangeSet::new("bob:115", 0, "bob", vec![Op::TextSet { shape, text: "ab".into() }])).expect("the head is 1");

    let ahead = ChangeSet::new("alice:115", 2, "alice", vec![Op::TextDelete { shape, from: 0, to: 1 }]);
    let refused = server.submit(Role::Editor.into(), ahead).expect_err("version 2 does not exist yet");
    assert_eq!(refused.code, RejectCode::Stale);
    assert_eq!(refused.hint, Some(1));
    assert_eq!(text_of(server.document().expect("document"), shape), "ab");
}

#[test]
fn an_offset_authored_before_a_restore_is_stale() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    server
        .submit(Role::Editor.into(), ChangeSet::new("alice:116", 0, "alice", vec![Op::TextSet { shape, text: "ab".into() }]))
        .expect("a two-character body");
    server.submit(Role::Editor.into(), ChangeSet::new("alice:117", 1, "alice", vec![Op::ShapeDelete { shape }])).expect("the shape is deleted");
    server.undo(Role::Editor.into(), "alice").expect("the shape comes back with a reseeded body");

    // The insert was authored at version 1, before the delete and the restore re-seeded the body.
    let late = ChangeSet::new("alice:118", 1, "alice", vec![Op::TextInsert { shape, at: 1, text: "X".into() }]);
    let refused = server.submit(Role::Editor.into(), late).expect_err("the offsets predate the restore");
    assert_eq!(refused.code, RejectCode::Stale);
}

#[test]
fn a_slide_returns_to_the_section_with_its_name_not_only_the_first_match() {
    let document = seed_slides(4);
    let ids: Vec<u32> = document.slides.iter().map(|slide| slide.id.0).collect();
    let mut document = document;
    document.sections = vec![
        Section { name: "Same".into(), slides: vec![SlideId(ids[0]), SlideId(ids[1])] },
        Section { name: "Same".into(), slides: vec![SlideId(ids[2]), SlideId(ids[3])] },
    ];
    let mut server = Session::new(engine_with(&document)).expect("session");
    server
        .submit(Role::Editor.into(), ChangeSet::new("alice:119", 0, "alice", vec![Op::SlideDelete { slide: SlideKey(ids[2]) }]))
        .expect("the slide leaves the second section");
    server.undo(Role::Editor.into(), "alice").expect("the slide comes back");

    let document = server.document().expect("document");
    assert_eq!(
        document.sections[0].slides.iter().map(|id| id.0).collect::<Vec<_>>(),
        vec![ids[0], ids[1]],
        "the first same-named section is untouched"
    );
    assert_eq!(document.sections[1].slides.iter().map(|id| id.0).collect::<Vec<_>>(), vec![ids[2], ids[3]], "the slide returns to the second");
}

#[test]
fn restored_custom_show_positions_are_independent_of_the_deck_order() {
    let document = seed_slides(4);
    let ids: Vec<u32> = document.slides.iter().map(|slide| slide.id.0).collect();
    let mut document = document;
    document.custom_shows =
        vec![CustomShow { name: "Show".into(), slides: vec![SlideId(ids[3]), SlideId(ids[2]), SlideId(ids[1]), SlideId(ids[0])] }];
    let mut server = Session::new(engine_with(&document)).expect("session");
    // The deck order (B before C) and the show order (C before B) disagree.
    server
        .submit(
            Role::Editor.into(),
            ChangeSet::new("alice:120", 0, "alice", vec![Op::SlideDelete { slide: SlideKey(ids[1]) }, Op::SlideDelete { slide: SlideKey(ids[2]) }]),
        )
        .expect("two slides leave the show");
    server.undo(Role::Editor.into(), "alice").expect("both slides come back");

    let document = server.document().expect("document");
    assert_eq!(document.slides.iter().map(|slide| slide.id.0).collect::<Vec<_>>(), ids, "the deck order is restored");
    assert_eq!(
        document.custom_shows[0].slides.iter().map(|id| id.0).collect::<Vec<_>>(),
        vec![ids[3], ids[2], ids[1], ids[0]],
        "the show order is restored, not rebuilt from the deck order"
    );
}

#[test]
fn multiple_shape_restores_keep_their_stacking_order() {
    let (document, keys) = seed_four_shapes();
    let ids: Vec<u32> = document.slides[0].shapes.iter().map(|shape| shape.id.0).collect();
    let mut server = session_from(&document);
    // Delete C then B in one set: the restore images are in deletion order.
    server
        .submit(
            Role::Editor.into(),
            ChangeSet::new("alice:121", 0, "alice", vec![Op::ShapeDelete { shape: keys[2] }, Op::ShapeDelete { shape: keys[1] }]),
        )
        .expect("both shapes are deleted");
    assert_eq!(shape_ids(server.document().expect("document")), vec![ids[0], ids[3]]);
    server.undo(Role::Editor.into(), "alice").expect("both shapes come back");
    assert_eq!(shape_ids(server.document().expect("document")), ids, "the stacking order is unchanged");
}

#[test]
fn a_multi_slide_move_undo_detaches_before_inserting() {
    let document = seed_slides(4);
    let ids: Vec<u32> = document.slides.iter().map(|slide| slide.id.0).collect();
    let mut server = session_from(&document);
    // Move D to the front, then B to the end, in one set: the undo must reverse both without
    // shifting the index the other entry still names.
    server
        .submit(
            Role::Editor.into(),
            ChangeSet::new(
                "alice:122",
                0,
                "alice",
                vec![Op::SlideMove { slide: SlideKey(ids[3]), to: 0 }, Op::SlideMove { slide: SlideKey(ids[1]), to: 3 }],
            ),
        )
        .expect("both slides move");
    assert_eq!(server.document().expect("document").slides.iter().map(|slide| slide.id.0).collect::<Vec<_>>(), vec![ids[3], ids[0], ids[2], ids[1]]);
    server.undo(Role::Editor.into(), "alice").expect("the moves come back");
    assert_eq!(server.document().expect("document").slides.iter().map(|slide| slide.id.0).collect::<Vec<_>>(), ids, "the original order returns");
}

#[test]
fn repeated_custom_show_references_are_restored() {
    let document = seed_slides(3);
    let ids: Vec<u32> = document.slides.iter().map(|slide| slide.id.0).collect();
    let mut document = document;
    // The show names B twice; deleting B removes both occurrences.
    document.custom_shows = vec![CustomShow { name: "Repeated".into(), slides: vec![SlideId(ids[1]), SlideId(ids[0]), SlideId(ids[1])] }];
    let mut server = Session::new(engine_with(&document)).expect("session");
    server
        .submit(Role::Editor.into(), ChangeSet::new("alice:123", 0, "alice", vec![Op::SlideDelete { slide: SlideKey(ids[1]) }]))
        .expect("the slide is deleted");
    server.undo(Role::Editor.into(), "alice").expect("the slide comes back");
    assert_eq!(
        server.document().expect("document").custom_shows[0].slides.iter().map(|id| id.0).collect::<Vec<_>>(),
        vec![ids[1], ids[0], ids[1]],
        "both positions of the repeated reference are restored"
    );
}

#[test]
fn a_group_delete_with_a_child_animation_is_a_barrier() {
    let document = seed();
    let child = document.slides[0].shapes[0].clone();
    let child_id = child.id;
    let group_id = ShapeId(4_000);
    let group = Shape {
        id: group_id,
        name: "group".into(),
        xfrm: Some(Xfrm::new(50.0, 50.0, 300.0, 200.0)),
        kind: ShapeKind::Group { children: vec![child], child: Xfrm::new(0.0, 0.0, 300.0, 200.0) },
        ..Default::default()
    };
    let mut animated = document.clone();
    let mut slide = (*animated.slides[0]).clone();
    slide.shapes = vec![group];
    slide.animations.push(Animation { shape: child_id, ..Default::default() });
    let slide_id = slide.id;
    animated.slides[0] = Arc::new(slide);
    let mut server = Session::new(engine_with(&animated)).expect("session");

    server
        .submit(Role::Editor.into(), ChangeSet::new("alice:124", 0, "alice", vec![Op::ShapeDelete { shape: ShapeKey::new(slide_id, group_id) }]))
        .expect("the group is deleted");
    let refused = server.undo(Role::Editor.into(), "alice").expect_err("the child animation cannot be put back");
    assert_eq!(refused.code, RejectCode::Invalid, "the step is a barrier");
    assert_eq!(server.version(), 1, "the barrier keeps its place");
}

/// One blank slide with three top-level shapes, in order, on it.
fn seed_row() -> (Presentation, SlideKey, [ShapeKey; 3]) {
    let mut engine = Engine::with_new();
    let title = engine.doc().expect("doc").doc.slides[0].id;
    engine.execute("slide.new", &json!({"layout": "blank", "at": 1})).expect("blank slide");
    engine.execute("slide.delete", &json!({"ids": [title.0]})).expect("drop the title slide");
    for (index, text) in ["A", "B", "C"].iter().enumerate() {
        let left = 100.0 + 250.0 * index as f64;
        engine.execute("shape.insert", &json!({"preset": "rect", "rect": [left, 100.0, 200.0, 100.0], "text": text})).expect("shape");
    }
    let document = engine.doc().expect("doc").doc.as_ref().clone();
    let slide = &document.slides[0];
    let keys: [ShapeKey; 3] = std::array::from_fn(|index| ShapeKey::new(slide.id, slide.shapes[index].id));
    let slide_key = SlideKey(slide.id.0);
    (document, slide_key, keys)
}

#[test]
fn a_removal_only_presence_frame_is_not_empty() {
    let frame = PresenceFrame { entries: Vec::new(), removed: vec![PresenceRemoval { actor: "alice".into(), at: 1 }] };
    assert_eq!(frame.len(), 0, "a removal carries no live entries");
    assert!(!frame.is_empty(), "merging it still removes a participant");
    assert!(PresenceFrame::default().is_empty());
}

#[test]
fn a_republished_value_keeps_the_actors_removal_cutoff() {
    let mut presence = Presence::default();
    let removal = presence.remove_actor_versioned("alice");
    let tick = presence.publish("alice", PresenceKind::Cursor, json!({"at": [0, 0]}));
    assert!(tick > removal.at, "a new session publishes above the cutoff");

    // A frame from the ended session, carrying another kind at the removal tick, must still be
    // suppressed: dropping the cutoff on publish would let it restore an old slide value.
    let delayed = PresenceFrame {
        entries: vec![PresenceEntry { actor: "alice".into(), kind: PresenceKind::Slide, value: json!(2), at: removal.at }],
        ..PresenceFrame::default()
    };
    assert_eq!(presence.merge(delayed), 0, "the tombstone still covers the earlier session");
    assert!(presence.get("alice", PresenceKind::Slide).is_none());
    assert!(presence.get("alice", PresenceKind::Cursor).is_some(), "the live value is kept");
}

#[test]
fn a_routine_presence_update_fans_out_only_its_delta() {
    let document = seed();
    let mut host = Host::new(session_from(&document), LockTable::new(30));
    let alice = Peer::new("alice", Role::Editor);
    let bob = Peer::new("bob", Role::Editor);
    host.receive(&alice, HostFrame::Leave, 1);

    let own = PresenceFrame {
        entries: vec![PresenceEntry { actor: "bob".into(), kind: PresenceKind::Cursor, value: json!({"at": [1, 1]}), at: 2 }],
        ..PresenceFrame::default()
    };
    let answer = host.receive(&bob, HostFrame::Presence { frame: own }, 2).remove(0);
    let HostFrame::Presence { frame } = answer else { panic!("a peer's own presence is accepted") };
    assert_eq!(frame.entries.len(), 1, "the delta carries the publish");
    assert!(frame.removed.is_empty(), "a routine update does not clone historical tombstones");
    assert_eq!(host.session().presence().handoff().removed.len(), 1, "the room still holds the tombstone for a handoff");
}

#[test]
fn a_reused_change_set_id_with_a_different_write_is_refused() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let first = ChangeSet::new("shared:1", 0, "alice", vec![Op::TextSet { shape, text: "one".into() }]);
    server.submit(Role::Editor.into(), first.clone()).expect("the first write lands");
    assert_eq!(server.version(), 1);

    let same_actor = ChangeSet::new("shared:1", 0, "alice", vec![Op::TextSet { shape, text: "two".into() }]);
    let refused = server.submit(Role::Editor.into(), same_actor).expect_err("a different request may not reuse the id");
    assert_eq!(refused.code, RejectCode::Invalid);

    let other_actor = ChangeSet::new("shared:1", 0, "bob", vec![Op::TextSet { shape, text: "two".into() }]);
    let refused = server.submit(Role::Editor.into(), other_actor).expect_err("another actor may not borrow an accepted id");
    assert_eq!(refused.code, RejectCode::Invalid);

    assert_eq!(server.version(), 1, "the refused writes move nothing");
    assert_eq!(text_of(server.document().expect("document"), shape), "one");
    let replay = server.submit(Role::Editor.into(), first).expect("the exact resend is still a replay");
    assert!(replay.replayed);
}

#[test]
fn a_grouped_restore_over_the_limit_is_refused_before_it_writes() {
    let document = seed();
    let slide = SlideKey(document.slides[0].id.0);
    let children: Vec<Shape> = (0..4097).map(|index| Shape { id: ShapeId(10_000 + index), ..Default::default() }).collect();
    let group = Shape {
        id: ShapeId(9_000),
        name: "too big".into(),
        xfrm: Some(Xfrm::new(0.0, 0.0, 100.0, 100.0)),
        kind: ShapeKind::Group { children, child: Xfrm::new(0.0, 0.0, 100.0, 100.0) },
        ..Default::default()
    };
    let mut server = session_from(&document);
    let set = ChangeSet {
        id: "hostile:1".into(),
        version: 0,
        actor: "alice".into(),
        origin: Origin::Undo,
        history: None,
        ops: vec![Op::ShapeRestore { slide, shape: 9_000, index: 1, value: Some(Box::new(group)), before: None, after: None }],
        authored: None,
    };
    let refused = server.apply_remote(set).expect_err("a grouped restore is bounded like a single one");
    assert_eq!(refused.code, RejectCode::Invalid);
    assert_eq!(server.version(), 0, "the refused image writes nothing");
}

#[test]
fn a_restored_shape_finds_its_slot_between_surviving_neighbours() {
    let (document, _, [a, b, c]) = seed_row();
    let mut server = session_from(&document);
    server
        .submit(Role::Editor.into(), ChangeSet::new("alice:140", 0, "alice", vec![Op::ShapeDelete { shape: b }]))
        .expect("alice deletes the middle shape");
    server.submit(Role::Editor.into(), ChangeSet::new("bob:140", 1, "bob", vec![Op::ShapeDelete { shape: a }])).expect("bob deletes the left shape");

    server.undo(Role::Editor.into(), "alice").expect("the middle shape comes back");
    let ids: Vec<u32> = server.document().expect("document").slides[0].shapes.iter().map(|shape| shape.id.0).collect();
    assert_eq!(ids, vec![b.shape, c.shape], "the restored shape stays before its surviving successor");
}

#[test]
fn a_restored_shape_whose_whole_slot_is_gone_is_refused() {
    let (document, _, [a, b, c]) = seed_row();
    let mut server = session_from(&document);
    server
        .submit(Role::Editor.into(), ChangeSet::new("alice:141", 0, "alice", vec![Op::ShapeDelete { shape: b }]))
        .expect("alice deletes the middle shape");
    server
        .submit(Role::Editor.into(), ChangeSet::new("bob:141", 1, "bob", vec![Op::ShapeDelete { shape: a }, Op::ShapeDelete { shape: c }]))
        .expect("bob deletes both neighbours");

    let refused = server.undo(Role::Editor.into(), "alice").expect_err("the saved slot is no longer identifiable");
    assert_eq!(refused.code, RejectCode::UndoConflict);
    assert_eq!(server.version(), 2, "the refused undo moves nothing");
    assert!(server.document().expect("document").slides[0].shapes.is_empty());
}

#[test]
fn a_redo_whose_enclosing_object_was_supplied_by_a_discarded_step_is_pruned() {
    let document = seed();
    let (slide, y) = first_slide(&document);
    let mut server = session_from(&document);
    let first = ChangeSet::new(
        "alice:142",
        0,
        "alice",
        vec![
            Op::ShapeInsert { slide, preset: "rect".into(), rect: [10.0, 10.0, 50.0, 50.0], text: Some("x".into()) },
            Op::TextInsert { shape: y, at: 0, text: "A".into() },
        ],
    );
    server.submit(Role::Editor.into(), first).expect("the shape and the body change together");
    let x = {
        let document = server.document().expect("document");
        ShapeKey::new(document.slides[0].id, document.slides[0].shapes.last().expect("the inserted shape").id)
    };
    server
        .submit(Role::Editor.into(), ChangeSet::new("alice:143", 1, "alice", vec![Op::TextInsert { shape: x, at: 0, text: "B".into() }]))
        .expect("the second step edits the new shape");
    server.undo(Role::Editor.into(), "alice").expect("the second step is taken back");
    server.undo(Role::Editor.into(), "alice").expect("the first step is taken back");

    // Bob deletes the shape from the first step: its whole redo branch is gone, and the second
    // step only expected the new shape because the first step supplied it.
    let version = server.version();
    server
        .submit(Role::Editor.into(), ChangeSet::new("bob:142", version, "bob", vec![Op::ShapeDelete { shape: y }]))
        .expect("bob deletes the enclosing shape");
    let refused = server.redo(Role::Editor.into(), "alice").expect_err("no entry of the branch can be replayed");
    assert_eq!(refused.code, RejectCode::Invalid, "the dependent entry is pruned with its supplier");
    assert_eq!(server.version(), version + 1, "the refused redo moves nothing");
}

/// A two-slide deck with one text body each, so one set can move a slide and edit the other.
fn seed_two_slide_bodies() -> (Presentation, [SlideKey; 2], [ShapeKey; 2]) {
    let mut engine = Engine::with_new();
    let title = engine.doc().expect("doc").doc.slides[0].id;
    engine.execute("slide.new", &json!({"layout": "blank", "at": 1})).expect("blank slide");
    engine.execute("slide.delete", &json!({"ids": [title.0]})).expect("drop the title slide");
    engine.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 200, 100], "text": "X"})).expect("first body");
    engine.execute("slide.new", &json!({"layout": "blank", "at": 1})).expect("second slide");
    engine.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 200, 100], "text": "Y"})).expect("second body");
    let document = engine.doc().expect("doc").doc.as_ref().clone();
    let slides = [SlideKey(document.slides[0].id.0), SlideKey(document.slides[1].id.0)];
    let shapes = [
        ShapeKey::new(document.slides[0].id, document.slides[0].shapes[0].id),
        ShapeKey::new(document.slides[1].id, document.slides[1].shapes[0].id),
    ];
    (document, slides, shapes)
}

#[test]
fn a_redo_keeps_its_entry_when_the_discarded_step_only_moved_the_enclosing_slide() {
    let (document, [first, second], [x, y]) = seed_two_slide_bodies();
    let mut server = session_from(&document);
    // One set moves the first slide and edits the body on the second; a second set edits the
    // moved slide's body.
    server
        .submit(
            Role::Editor.into(),
            ChangeSet::new(
                "alice:150",
                0,
                "alice",
                vec![Op::SlideMove { slide: first, to: 1 }, Op::TextInsert { shape: y, at: 0, text: "A".into() }],
            ),
        )
        .expect("the move and the body change together");
    server
        .submit(Role::Editor.into(), ChangeSet::new("alice:151", 1, "alice", vec![Op::TextInsert { shape: x, at: 0, text: "B".into() }]))
        .expect("the moved slide's body changes");
    server.undo(Role::Editor.into(), "alice").expect("undo the second set");
    server.undo(Role::Editor.into(), "alice").expect("undo the first set");

    // Bob deletes Y's shape: the first branch goes, but X's body is unchanged and the slide still
    // exists, so the second redo does not depend on the discarded move.
    let version = server.version();
    server.submit(Role::Editor.into(), ChangeSet::new("bob:150", version, "bob", vec![Op::ShapeDelete { shape: y }])).expect("bob deletes Y's shape");
    server.redo(Role::Editor.into(), "alice").expect("the independent redo still applies");
    let document = server.document().expect("document");
    assert_eq!(text_of(document, x), "BX", "the second set is replayed");
    assert_eq!(document.slides.iter().map(|slide| slide.id.0).collect::<Vec<_>>(), vec![first.0, second.0], "the pruned move stays undone");
}

/// A one-slide deck with three independent one-line bodies: `X`, `Y` and `Z`.
fn seed_three_bodies() -> (Presentation, [ShapeKey; 3]) {
    let mut engine = Engine::with_new();
    let title = engine.doc().expect("doc").doc.slides[0].id;
    engine.execute("slide.new", &json!({"layout": "blank", "at": 1})).expect("blank slide");
    engine.execute("slide.delete", &json!({"ids": [title.0]})).expect("drop the title slide");
    for text in ["x", "y", "z"] {
        engine.execute("shape.insert", &json!({"preset": "rect", "rect": [100, 100, 200, 100], "text": text})).expect("body");
    }
    let document = engine.doc().expect("doc").doc.as_ref().clone();
    let slide = &document.slides[0];
    let keys: Vec<ShapeKey> = slide.shapes.iter().map(|shape| ShapeKey::new(slide.id, shape.id)).collect();
    (document, [keys[0], keys[1], keys[2]])
}

#[test]
fn a_redo_is_judged_against_the_output_of_the_retained_redos_above_it() {
    let (document, [x, y, z]) = seed_three_bodies();
    let mut server = session_from(&document);
    let set =
        |id: &str, version: u64, shape: ShapeKey, text: &str| ChangeSet::new(id, version, "alice", vec![Op::TextSet { shape, text: text.into() }]);
    // S1: X = "B". S2: X = "A" and a Y change. S3: X = "C". S4: the independent Z change.
    server.submit(Role::Editor.into(), set("alice:160", 0, x, "B")).expect("S1");
    server
        .submit(
            Role::Editor.into(),
            ChangeSet::new(
                "alice:161",
                1,
                "alice",
                vec![Op::TextSet { shape: x, text: "A".into() }, Op::TextSet { shape: y, text: "changed".into() }],
            ),
        )
        .expect("S2 edits X and Y together");
    server.submit(Role::Editor.into(), set("alice:162", 2, x, "C")).expect("S3");
    server.submit(Role::Editor.into(), set("alice:163", 3, z, "independent")).expect("S4");
    for _ in 0..4 {
        server.undo(Role::Editor.into(), "alice").expect("undo one step");
    }

    // Bob edits Y: S2 goes. S1 and S3 both still expect the current X = "x", so a document-only
    // check keeps both; the first replay writes X = "B", and S3 can never meet its "A" again.
    let version = server.version();
    server
        .submit(Role::Editor.into(), ChangeSet::new("bob:160", version, "bob", vec![Op::TextSet { shape: y, text: "bob's".into() }]))
        .expect("bob edits Y");

    server.redo(Role::Editor.into(), "alice").expect("S1 replays");
    assert_eq!(text_of(server.document().expect("document"), x), "B", "the first redo is preserved");
    let after_first = server.version();
    server.redo(Role::Editor.into(), "alice").expect("the independent redo stays reachable past the dropped S3");
    let document = server.document().expect("document");
    assert_eq!(text_of(document, z), "independent", "S4 replays");
    assert_eq!(text_of(document, x), "B", "the dropped S3 never ran");
    let refused = server.redo(Role::Editor.into(), "alice").expect_err("the unsatisfied S3 is gone");
    assert_eq!(refused.code, RejectCode::Invalid);
    assert_eq!(server.version(), after_first + 1, "only S4 moved the room");
}

#[test]
fn a_redo_does_not_treat_a_shifted_neighbour_as_a_change_to_the_restored_shape() {
    let (document, keys) = seed_four_shapes();
    let ids: Vec<u32> = document.slides[0].shapes.iter().map(|shape| shape.id.0).collect();
    let mut server = session_from(&document);
    // Alice deletes B; Bob deletes C, B's captured successor.
    server.submit(Role::Editor.into(), ChangeSet::new("alice:152", 0, "alice", vec![Op::ShapeDelete { shape: keys[1] }])).expect("B is deleted");
    server.submit(Role::Editor.into(), ChangeSet::new("bob:152", 1, "bob", vec![Op::ShapeDelete { shape: keys[2] }])).expect("C is deleted");
    server.undo(Role::Editor.into(), "alice").expect("B comes back between A and D");
    assert_eq!(shape_ids(server.document().expect("document")), vec![ids[0], ids[1], ids[3]]);
    server.redo(Role::Editor.into(), "alice").expect("the redo does not compare B with its shifted neighbour");
    assert_eq!(shape_ids(server.document().expect("document")), vec![ids[0], ids[3]], "the redo removes B again");
}

#[test]
fn a_shape_restore_that_omits_its_hints_keeps_the_original_order() {
    let (document, keys) = seed_four_shapes();
    let ids: Vec<u32> = document.slides[0].shapes.iter().map(|shape| shape.id.0).collect();
    let slide = SlideKey(document.slides[0].id.0);
    let originals: Vec<Shape> = document.slides[0].shapes.to_vec();
    let place = |b_hints: (Option<u32>, Option<u32>), c_hints: (Option<u32>, Option<u32>)| {
        let mut server = session_from(&document);
        server
            .submit(
                Role::Editor.into(),
                ChangeSet::new("alice:153", 0, "alice", vec![Op::ShapeDelete { shape: keys[1] }, Op::ShapeDelete { shape: keys[2] }]),
            )
            .expect("B and C are deleted");
        let set = ChangeSet {
            id: "undo:153".into(),
            version: server.version(),
            actor: "alice".into(),
            origin: Origin::Undo,
            history: None,
            ops: vec![
                Op::ShapeRestore { slide, shape: ids[1], index: 1, value: Some(Box::new(originals[1].clone())), before: b_hints.0, after: b_hints.1 },
                Op::ShapeRestore { slide, shape: ids[2], index: 2, value: Some(Box::new(originals[2].clone())), before: c_hints.0, after: c_hints.1 },
            ],
            authored: None,
        };
        server.apply_remote(set).expect("the raw undo restores both shapes");
        shape_ids(server.document().expect("document"))
    };
    assert_eq!(place((Some(ids[0]), None), (None, None)), ids, "a hinted B and an unhinted C return in original order");
    assert_eq!(place((None, None), (Some(ids[1]), Some(ids[3]))), ids, "a hinted C does not move an unhinted B");
    assert_eq!(place((None, None), (None, None)), ids, "two unhinted restores still use their saved indices");
}

#[test]
fn a_group_restore_resolves_returning_neighbours_before_it_inserts() {
    let (document, keys) = seed_four_shapes();
    let ids: Vec<u32> = document.slides[0].shapes.iter().map(|shape| shape.id.0).collect();
    let mut server = session_from(&document);
    // Alice deletes A and B in one set; Bob then deletes C. The undo returns A and B into [D].
    server
        .submit(
            Role::Editor.into(),
            ChangeSet::new("alice:154", 0, "alice", vec![Op::ShapeDelete { shape: keys[0] }, Op::ShapeDelete { shape: keys[1] }]),
        )
        .expect("A and B are deleted");
    server.submit(Role::Editor.into(), ChangeSet::new("bob:154", 1, "bob", vec![Op::ShapeDelete { shape: keys[2] }])).expect("C is deleted");
    server.undo(Role::Editor.into(), "alice").expect("A and B come back");
    assert_eq!(shape_ids(server.document().expect("document")), vec![ids[0], ids[1], ids[3]], "A and B land before D, not after it");
}

#[test]
fn the_authoring_base_is_part_of_the_replay_identity() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let mut server = session_from(&document);
    let first = ChangeSet::new("base:1", 0, "alice", vec![Op::TextInsert { shape, at: 0, text: "x".into() }]);
    server.submit(Role::Editor.into(), first).expect("the first write lands");
    assert_eq!(server.version(), 1);
    // The same id, actor and operation at another base can name another caret: it is a new write,
    // not a resend of the first.
    let second = ChangeSet::new("base:1", 1, "alice", vec![Op::TextInsert { shape, at: 0, text: "x".into() }]);
    let refused = server.submit(Role::Editor.into(), second).expect_err("another base is a different write");
    assert_eq!(refused.code, RejectCode::Invalid);
    assert_eq!(text_of(server.document().expect("document"), shape), "xHello", "the refused write does not land");
}

#[test]
fn a_restore_resend_stays_a_resend_after_the_room_reorders_the_ops() {
    let (document, x, _) = seed_two_shapes();
    let slide = SlideKey(document.slides[0].id.0);
    let body = document.slides[0].shapes[0].text.clone().expect("the first shape has a body");
    let restored = Shape { id: ShapeId(9_500), name: "restored".into(), xfrm: Some(Xfrm::new(100.0, 300.0, 50.0, 50.0)), ..Default::default() };
    let set = ChangeSet {
        id: "reorder:1".into(),
        version: 0,
        actor: "alice".into(),
        origin: Origin::Undo,
        history: None,
        // The body restore comes first, but `run` journals the shape group before the tail.
        ops: vec![
            Op::BodyRestore { shape: x, cell: None, body: Some(Box::new(body)) },
            Op::ShapeRestore { slide, shape: 9_500, index: 0, value: Some(Box::new(restored)), before: None, after: None },
        ],
        authored: None,
    };
    let mut server = session_from(&document);
    let first = server.apply_remote(set.clone()).expect("the raw undo applies");
    assert!(!first.replayed);
    let resend = server.apply_remote(set).expect("the exact resend is a replay");
    assert!(resend.replayed, "the digest ignores the room's journal order");
    assert_eq!(server.version(), 1, "the resend does not write a second time");
}

// --- The shared `craft-live` session contract (ADR-0016 §3 fork pin) --------------------------

#[test]
fn the_contract_roles_map_in_both_directions() {
    assert_eq!(adapter_role(ContractRole::View), Role::Viewer);
    assert_eq!(adapter_role(ContractRole::Comment), Role::Viewer, "DeckCraft has no comment permission");
    assert_eq!(adapter_role(ContractRole::Edit), Role::Editor);
    assert_eq!(live_role(Role::Viewer), ContractRole::View);
    assert_eq!(live_role(Role::Editor), ContractRole::Edit);
    assert_eq!(live_role(Role::Owner), ContractRole::Edit, "owner policy stays in the adapter");
}

#[test]
fn a_structural_change_set_crosses_the_contract_and_a_replica_converges() {
    let document = seed();
    let room = ContractSession::new(session_from(&document), LockTable::new(30_000), Peer::new("alice", Role::Editor), "deck");
    let id = DocumentId::new("deck");
    let joined = room
        .join(&id, &JoinRequest { display: "alice".into(), role: ContractRole::Edit, resume: Join::New })
        .expect("the room reports the replica it wraps");
    assert_eq!(joined.session, room.session_id());
    assert_eq!(joined.sequence, Sequence(0));
    assert_eq!(joined.peer.role, ContractRole::Edit);
    assert!(!joined.resumed, "a new join asks for no tail");
    assert!(joined.tail.is_empty(), "the room already applied the document");

    let scope = ContractScope::new(Scope::presentation().as_str());
    let set = ChangeSet::new("alice:contract-1", 0, "alice", vec![Op::SlideInsert { layout: "blank".into(), at: 1 }]);

    // The contract's rule first: an ordered command needs its scope locked.
    let body = LiveBody::Command { scope: scope.clone(), payload: serde_json::to_vec(&set).expect("encode") };
    assert_eq!(room.submit(&id, &joined.session, body.clone()), Err(SessionError::LockRequired(scope.clone())));
    room.acquire(&id, &joined.session, &scope, 30_000).expect("alice takes the presentation lock");
    assert_eq!(room.submit(&id, &joined.session, body).expect("the room sequences the set"), Sequence(1));

    let mut replica = session_from(&document);
    replica.apply_remote(set).expect("the replica applies the accepted set");
    assert_eq!(room.with_session(|session| json_of(session.document())), json_of(replica.document()), "both replicas hold one deck");
}

#[test]
fn a_lock_free_text_set_crosses_the_contract_as_a_crdt_body() {
    let document = seed();
    let (_, shape) = first_slide(&document);
    let room = ContractSession::new(session_from(&document), LockTable::new(30_000), Peer::new("alice", Role::Editor), "deck");
    let id = DocumentId::new("deck");
    let session = room.join(&id, &JoinRequest { display: "alice".into(), role: ContractRole::Edit, resume: Join::New }).expect("join").session;

    let set = ChangeSet::new("alice:contract-2", 0, "alice", vec![Op::TextInsert { shape, at: 0, text: "A".into() }]);
    // The offset path is lock-free: a `Body::Crdt` reaches the same document without a scope lock.
    let body = LiveBody::Crdt { kind: "deckcraft:text".into(), payload: serde_json::to_vec(&set).expect("encode") };
    assert_eq!(room.submit(&id, &session, body).expect("the room sequences the text"), Sequence(1));
    assert_eq!(room.with_session(|inner| text_of(inner.document().expect("document"), shape)), "AHello");
}

#[test]
fn a_viewer_is_read_only_through_the_contract() {
    let document = seed();
    let room = ContractSession::new(session_from(&document), LockTable::new(30_000), Peer::new("vic", Role::Viewer), "deck");
    let id = DocumentId::new("deck");
    let session = room.join(&id, &JoinRequest { display: "vic".into(), role: ContractRole::View, resume: Join::New }).expect("join").session;
    let scope = ContractScope::new(Scope::presentation().as_str());
    room.acquire(&id, &session, &scope, 1_000).expect("a viewer may hold a scope");
    let set = ChangeSet::new("vic:contract-3", 0, "vic", vec![Op::SlideInsert { layout: "blank".into(), at: 1 }]);
    let body = LiveBody::Command { scope, payload: serde_json::to_vec(&set).expect("encode") };
    assert_eq!(room.submit(&id, &session, body), Err(SessionError::ReadOnly));
    assert_eq!(room.with_session(|inner| inner.version()), 0, "a refused viewer moves nothing");
}

#[test]
fn presence_round_trips_through_the_contract_and_a_viewer_may_publish() {
    let document = seed();
    let room = ContractSession::new(session_from(&document), LockTable::new(30_000), Peer::new("vic", Role::Viewer), "deck");
    let id = DocumentId::new("deck");
    let session = room.join(&id, &JoinRequest { display: "vic".into(), role: ContractRole::View, resume: Join::New }).expect("join").session;
    let payload = serde_json::to_vec(&json!({"at": [0, 1]})).expect("encode");
    room.publish(&id, &session, "cursor", payload.clone()).expect("a viewer publishes presence");
    room.publish(&id, &session, "deckcraft:focus", b"slide-2".to_vec()).expect("an app kind keeps its name");
    let snapshot = room.snapshot(&id).expect("the room keeps the latest value");
    assert_eq!(snapshot.len(), 2);
    let cursor = snapshot.iter().find(|entry| entry.kind == "cursor").expect("the cursor survives");
    assert_eq!(cursor.payload, payload, "the opaque bytes round-trip unchanged");
    assert_eq!(cursor.peer.role, ContractRole::View, "presence carries the role that published it");
    let focus = snapshot.iter().find(|entry| entry.kind == "deckcraft:focus").expect("the app kind survives");
    assert_eq!(focus.payload, b"slide-2".to_vec());
    assert_eq!(room.with_session(|inner| inner.version()), 0, "presence never moves the document version");
}

/// An animation carrying every field the lossy `animation.set`/`add` commands do not rebuild.
fn rich_animation(shape: ShapeId, trigger: Option<ShapeId>, sound: Option<MediaId>) -> Animation {
    Animation {
        shape,
        class: AnimClass::Emphasis,
        effect: "spin".into(),
        option: "cw".into(),
        start: AnimStart::AfterPrevious,
        duration_ms: 750,
        delay_ms: 25,
        repeat: 2,
        rewind: true,
        text_build: TextBuild::ByWord,
        paragraph: Some(1),
        path: Some("M 0 0 L 0.25 0 E".into()),
        trigger,
        amount: Some(90.0),
        preset_id: Some(8),
        preset_subtype: Some(3),
        after: Some("dim".into()),
        sound,
        smooth_start: 0.1,
        smooth_end: 0.2,
        bounce_end: 0.3,
        auto_reverse: true,
        ..Default::default()
    }
}

fn rich_transition(sound: Option<MediaId>) -> Transition {
    Transition {
        kind: "fade".into(),
        option: "smoothly".into(),
        duration_ms: 1200,
        advance_on_click: false,
        advance_after_ms: Some(2500),
        sound,
        sound_loop: true,
        stop_sound: true,
        raw: Some("<p:transition><p:fade/></p:transition>".into()),
    }
}

#[test]
fn the_playback_vocabulary_round_trips_the_wire() {
    let transition = rich_transition(Some(MediaId(3)));
    let animation = rich_animation(ShapeId(4), Some(ShapeId(5)), Some(MediaId(3)));
    let ops = vec![
        Op::Transition { slide: SlideKey(7), transition: Some(transition.clone()) },
        Op::Animations { slide: SlideKey(7), animations: vec![animation.clone()] },
    ];
    let value = serde_json::to_value(&ops).expect("serialise");
    assert_eq!(value[0]["op"], "transition", "the op tag stays camelCase");
    assert_eq!(value[0]["transition"]["raw"], "<p:transition><p:fade/></p:transition>");
    assert_eq!(value[0]["transition"]["soundLoop"], true);
    assert_eq!(value[0]["transition"]["stopSound"], true);
    assert_eq!(value[0]["transition"]["advanceAfterMs"], 2500);
    assert_eq!(value[1]["op"], "animations");
    assert_eq!(value[1]["animations"][0]["presetId"], 8);
    assert_eq!(value[1]["animations"][0]["presetSubtype"], 3);
    assert_eq!(value[1]["animations"][0]["textBuild"], "byWord");
    assert_eq!(value[1]["animations"][0]["trigger"], 5);
    assert_eq!(value[1]["animations"][0]["sound"], 3);
    assert_eq!(serde_json::from_value::<Vec<Op>>(value).expect("decode"), ops);

    let cleared = Op::Transition { slide: SlideKey(7), transition: None };
    let value = serde_json::to_value(&cleared).expect("serialise");
    assert!(value["transition"].is_null(), "clearing travels as an explicit null");
    assert_eq!(serde_json::from_value::<Op>(value).expect("decode"), cleared);
    for op in [&cleared, &Op::Animations { slide: SlideKey(7), animations: vec![animation] }] {
        assert_eq!(op.class(), Class::Command, "playback settings are lock-free commands");
        assert_eq!(op.scope(), Scope::slide(SlideKey(7)), "both address the slide scope");
    }
}

#[test]
fn a_playback_step_converges_with_exact_fields() {
    let mut document = seed();
    let media = document.add_media("click.wav", "audio/wav", vec![1, 2, 3, 4]).expect("media");
    let (slide, shape) = first_slide(&document);
    let transition = rich_transition(Some(media));
    let animation = rich_animation(shape.shape_id(), Some(shape.shape_id()), Some(media));
    let mut server = session_from(&document);
    let mut replica = session_from(&document);

    let step = ChangeSet::new(
        "alice:130",
        0,
        "alice",
        vec![Op::Transition { slide, transition: Some(transition.clone()) }, Op::Animations { slide, animations: vec![animation.clone()] }],
    );
    server.submit(Role::Editor.into(), step.clone()).expect("the playback lands");
    replica.apply_remote(step).expect("the replica applies it");
    assert_eq!(json_of(server.document()), json_of(replica.document()));
    let held = server.document().expect("document").slides[0].clone();
    assert_eq!(held.transition.as_ref(), Some(&transition), "raw XML, sound and advance flags are exact");
    assert_eq!(held.animations, vec![animation.clone()], "preset ids, trigger, text build and sound are exact");

    // An animations step leaves the transition (and its raw XML) alone; a transition step leaves
    // the animation list alone. `null` and `[]` are explicit clears.
    let cleared_anims = ChangeSet::new("alice:131", 1, "alice", vec![Op::Animations { slide, animations: Vec::new() }]);
    server.submit(Role::Editor.into(), cleared_anims.clone()).expect("animations cleared");
    replica.apply_remote(cleared_anims).expect("replica clears them");
    assert_eq!(server.document().expect("document").slides[0].transition.as_ref(), Some(&transition), "transition untouched");
    let restored = ChangeSet::new("bob:131", 2, "bob", vec![Op::Animations { slide, animations: vec![animation.clone()] }]);
    server.submit(Role::Editor.into(), restored.clone()).expect("animations restored");
    replica.apply_remote(restored).expect("replica restores them");
    let replaced = ChangeSet::new("alice:132", 3, "alice", vec![Op::Transition { slide, transition: None }]);
    server.submit(Role::Editor.into(), replaced.clone()).expect("transition cleared");
    replica.apply_remote(replaced).expect("replica clears it");
    let cleared = server.document().expect("document").slides[0].clone();
    assert!(cleared.transition.is_none());
    assert_eq!(cleared.animations, vec![animation], "animations survive a transition step");
    assert_eq!(json_of(server.document()), json_of(replica.document()));
}

#[test]
fn a_playback_step_is_undoable_and_a_peer_slide_edit_conflicts() {
    let mut document = seed();
    let media = document.add_media("click.wav", "audio/wav", vec![1, 2, 3]).expect("media");
    let (slide, shape) = first_slide(&document);
    let before = json_of(Some(&document));
    let transition = rich_transition(Some(media));
    let animation = rich_animation(shape.shape_id(), Some(shape.shape_id()), Some(media));
    let mut server = session_from(&document);
    let mut replica = session_from(&document);
    let step = ChangeSet::new(
        "alice:133",
        0,
        "alice",
        vec![Op::Transition { slide, transition: Some(transition) }, Op::Animations { slide, animations: vec![animation] }],
    );
    server.submit(Role::Editor.into(), step.clone()).expect("the playback lands");
    replica.apply_remote(step).expect("replica applies it");
    let after = json_of(server.document());

    server.undo(Role::Editor.into(), "alice").expect("the playback is taken back");
    assert_eq!(json_of(server.document()), before, "undo restores the exact slide image");
    let undo = server.journal().last().cloned().expect("the undo is journaled");
    assert_eq!(undo.origin, Origin::Undo);
    replica.apply_remote(undo).expect("the replica undoes it too");
    assert_eq!(json_of(replica.document()), before);
    server.redo(Role::Editor.into(), "alice").expect("the playback returns");
    let redo = server.journal().last().cloned().expect("the redo is journaled");
    assert_eq!(redo.origin, Origin::Redo);
    replica.apply_remote(redo).expect("the replica redoes it too");
    assert_eq!(json_of(server.document()), after);

    // A peer edit on the same slide after alice's step is a crossing edit for her undo.
    let peer = ChangeSet::new("bob:134", server.version(), "bob", vec![Op::Notes { slide, text: "peer notes".into() }]);
    server.submit(Role::Editor.into(), peer.clone()).expect("the peer writes the slide");
    replica.apply_remote(peer).expect("replica applies the peer edit");
    let version = server.version();
    let refused = server.undo(Role::Editor.into(), "alice").expect_err("the peer's slide edit conflicts with the step image");
    assert_eq!(refused.code, RejectCode::UndoConflict);
    assert_eq!(server.version(), version, "a crossing undo moves nothing");
}

#[test]
fn an_invalid_playback_step_is_refused_without_moving_the_version() {
    let document = seed();
    let (slide, shape) = first_slide(&document);
    let shape_id = shape.shape_id();
    let mut server = session_from(&document);
    let baseline = json_of(server.document());
    let cases: Vec<Vec<Op>> = vec![
        vec![Op::Transition { slide, transition: Some(Transition { sound: Some(MediaId(999)), ..Default::default() }) }],
        vec![Op::Animations { slide, animations: vec![Animation { shape: ShapeId(999), ..Default::default() }] }],
        vec![Op::Animations { slide, animations: vec![Animation { shape: shape_id, trigger: Some(ShapeId(998)), ..Default::default() }] }],
        vec![Op::Animations { slide, animations: vec![Animation { shape: shape_id, sound: Some(MediaId(997)), ..Default::default() }] }],
        vec![Op::Animations { slide, animations: vec![Animation { shape: shape_id, ..Default::default() }; MAX_ANIMATIONS + 1] }],
    ];
    for (index, ops) in cases.into_iter().enumerate() {
        let set = ChangeSet::new(format!("alice:{}", 140 + index), 0, "alice", ops);
        let refused = server.submit(Role::Editor.into(), set).expect_err("the invalid playback is refused");
        assert_eq!(refused.code, RejectCode::Invalid, "case {index}");
        assert_eq!(server.version(), 0, "case {index} moves no version");
        assert_eq!(json_of(server.document()), baseline, "case {index} changes nothing");
    }

    // A sound id the document holds is accepted; a playback step on a deleted slide is dead.
    let mut with_media = document.clone();
    let media = with_media.add_media("click.wav", "audio/wav", vec![1, 2, 3]).expect("media");
    let mut server = session_from(&with_media);
    let known = ChangeSet::new(
        "alice:150",
        0,
        "alice",
        vec![Op::Transition { slide, transition: Some(Transition { sound: Some(media), ..Default::default() }) }],
    );
    server.submit(Role::Editor.into(), known).expect("a known sound id is accepted");
    let remove = ChangeSet::new("bob:151", 1, "bob", vec![Op::SlideDelete { slide }]);
    server.submit(Role::Editor.into(), remove).expect("the slide is deleted");
    let late = ChangeSet::new("alice:152", 2, "alice", vec![Op::Transition { slide, transition: None }]);
    let refused = server.submit(Role::Editor.into(), late).expect_err("the slide is gone");
    assert_eq!(refused.code, RejectCode::Dead);
    assert_eq!(server.version(), 2, "a refused step moves no version");
}

#[test]
fn playback_replays_from_a_snapshot_and_a_compacted_room() {
    let mut document = seed();
    let media = document.add_media("click.wav", "audio/wav", vec![1, 2, 3, 4]).expect("media");
    let (slide, shape) = first_slide(&document);
    let transition = rich_transition(Some(media));
    let animation = rich_animation(shape.shape_id(), Some(shape.shape_id()), Some(media));
    let mut server = session_from(&document);
    server
        .submit(
            Role::Editor.into(),
            ChangeSet::new(
                "alice:160",
                0,
                "alice",
                vec![Op::Transition { slide, transition: Some(transition.clone()) }, Op::Animations { slide, animations: vec![animation.clone()] }],
            ),
        )
        .expect("the playback lands");

    let snapshot = server.snapshot();
    assert_eq!(snapshot.media, vec![media.0], "the sound travels as a media id, not bytes");
    let bytes = snapshot.encode().expect("encode");
    let decoded = Snapshot::decode(&bytes).expect("decode");
    let restored = decoded.restore().expect("the journal replays onto the base");
    assert_eq!(json_of(restored.document()), json_of(server.document()), "the journal replays the exact playback");
    assert_eq!(restored.document().expect("document").slides[0].transition.as_ref(), Some(&transition));

    server.compact().expect("the journal folds into the base");
    let image = server.snapshot();
    assert_eq!(image.journal_len(), 0);
    let mut compacted = image.restore().expect("the compacted image restores");
    assert_eq!(json_of(compacted.document()), json_of(server.document()), "the base carries raw XML and the exact animation list");
    let later = ChangeSet::new("bob:161", 1, "bob", vec![Op::Transition { slide, transition: None }]);
    server.submit(Role::Editor.into(), later.clone()).expect("the later clear lands");
    compacted.apply_remote(later).expect("the compacted replica applies it");
    assert_eq!(json_of(server.document()), json_of(compacted.document()));
    assert_eq!(compacted.document().expect("document").slides[0].animations, vec![animation], "the list survives the compacted replay");
}

#[test]
fn the_per_index_animation_vocabulary_and_apply_all_round_trip_the_wire() {
    let animation = rich_animation(ShapeId(4), Some(ShapeId(5)), Some(MediaId(3)));
    let timing = AnimationTimingValue {
        start: AnimStart::WithPrevious,
        duration_ms: 900,
        delay_ms: 10,
        repeat: 2,
        rewind: true,
        trigger: Some(ShapeId(5)),
        smooth_start: 0.1,
        smooth_end: 0.2,
        bounce_end: 0.3,
    };
    let options = AnimationOptionsValue { option: "cw".into(), text_build: TextBuild::ByLetter, path: Some("M 0 0 L 0.25 0 E".into()) };
    let edits = vec![
        AnimationEdit::Set { index: 0, animation: animation.clone() },
        AnimationEdit::Add { animation: animation.clone() },
        AnimationEdit::Remove { index: 1 },
        AnimationEdit::Move { index: 0, to: 2 },
        AnimationEdit::Timing { index: 0, timing },
        AnimationEdit::Options { index: 0, options },
        AnimationEdit::Clear,
    ];
    for edit in &edits {
        let op = Op::AnimationEdit { slide: SlideKey(7), edit: edit.clone() };
        let value = serde_json::to_value(&op).expect("serialise");
        assert_eq!(value["op"], "animationEdit");
        assert_eq!(op.class(), Class::Structural, "index edits need the slide lock");
        assert_eq!(op.scope(), Scope::slide(SlideKey(7)), "the slide scope carries the index shift");
        assert_eq!(serde_json::from_value::<Op>(value).expect("decode"), op);
    }
    let value = serde_json::to_value(Op::AnimationEdit { slide: SlideKey(7), edit: edits[0].clone() }).expect("serialise");
    assert_eq!(value["edit"]["change"], "set");
    assert_eq!(value["edit"]["animation"]["presetId"], 8);
    assert_eq!(value["edit"]["animation"]["sound"], 3);

    let apply = Op::TransitionApply {
        slides: vec![
            SlideTransition { slide: SlideKey(7), transition: Some(rich_transition(Some(MediaId(3)))) },
            SlideTransition { slide: SlideKey(8), transition: None },
        ],
    };
    let value = serde_json::to_value(&apply).expect("serialise");
    assert_eq!(value["op"], "transitionApply");
    assert_eq!(value["slides"][0]["transition"]["raw"], "<p:transition><p:fade/></p:transition>");
    assert_eq!(value["slides"][0]["transition"]["sound"], 3);
    assert!(value["slides"][1]["transition"].is_null());
    assert_eq!(apply.class(), Class::Command, "apply-all is lock-free");
    assert_eq!(apply.scope(), Scope::presentation(), "a presentation-scoped set of per-slide values");
    assert_eq!(serde_json::from_value::<Op>(value).expect("decode"), apply);
}

#[test]
fn per_index_animation_edits_need_the_slide_lock_and_converge_exactly() {
    let mut document = seed();
    let media = document.add_media("click.wav", "audio/wav", vec![1, 2, 3]).expect("media");
    let (slide, shape) = first_slide(&document);
    let shape_id = shape.shape_id();
    let rich = rich_animation(shape_id, Some(shape_id), Some(media));
    let mut server = session_from(&document);
    let mut replica = session_from(&document);
    let mut locks = LockTable::new(10_000);

    // The index edit is structural: without the slide lock (a presentation lock does not cover
    // it) the room refuses it before the document moves.
    let first = ChangeSet::new("alice:200", 0, "alice", vec![Op::AnimationEdit { slide, edit: AnimationEdit::Add { animation: rich.clone() } }]);
    let refused = server.submit_locked(Role::Editor.into(), &locks, first.clone(), 0).expect_err("no lock, no edit");
    assert!(refused.retryable, "the author retries once the slide lock is free");
    assert_eq!(server.version(), 0);
    server.acquire_lock(Role::Editor.into(), &mut locks, Scope::presentation(), "alice", 0).expect("presentation lock");
    assert!(server.submit_locked(Role::Editor.into(), &locks, first.clone(), 0).is_err(), "the slide scope is not the presentation scope");
    server.acquire_lock(Role::Editor.into(), &mut locks, Scope::slide(slide), "alice", 0).expect("slide lock");
    server.submit_locked(Role::Editor.into(), &locks, first.clone(), 0).expect("with the slide lock the add applies");
    replica.apply_remote(first).expect("the replica applies the add");
    assert_eq!(json_of(server.document()), json_of(replica.document()));
    assert_eq!(server.document().expect("doc").slides[0].animations, vec![rich.clone()], "preset id, trigger, text build and sound are exact");

    // A structural step authored at an old head is stale.
    let stale = ChangeSet::new("alice:201", 0, "alice", vec![Op::AnimationEdit { slide, edit: AnimationEdit::Add { animation: rich.clone() } }]);
    let refused = server.submit_locked(Role::Editor.into(), &locks, stale, 0).expect_err("the base is not the head");
    assert_eq!(refused.code, RejectCode::Stale);

    let step = |server: &mut Session, replica: &mut Session, n: u64, edit: AnimationEdit| {
        let set = ChangeSet::new(format!("alice:{n}"), server.version(), "alice", vec![Op::AnimationEdit { slide, edit }]);
        server.submit_locked(Role::Editor.into(), &locks, set.clone(), 0).expect("the index edit applies under the slide lock");
        replica.apply_remote(set).expect("the replica applies it");
        assert_eq!(json_of(server.document()), json_of(replica.document()), "step {n} converges");
    };
    let second = Animation { shape: shape_id, effect: "pulse".into(), duration_ms: 300, ..Default::default() };
    step(&mut server, &mut replica, 210, AnimationEdit::Add { animation: second });
    step(&mut server, &mut replica, 211, AnimationEdit::Move { index: 1, to: 0 });
    let timing = AnimationTimingValue {
        start: AnimStart::WithPrevious,
        duration_ms: 900,
        delay_ms: 10,
        repeat: 2,
        rewind: true,
        trigger: Some(shape_id),
        smooth_start: 0.1,
        smooth_end: 0.2,
        bounce_end: 0.3,
    };
    step(&mut server, &mut replica, 212, AnimationEdit::Timing { index: 0, timing });
    let options = AnimationOptionsValue { option: "l".into(), text_build: TextBuild::ByLetter, path: Some("M 0 0 L 0.1 0.1 E".into()) };
    step(&mut server, &mut replica, 213, AnimationEdit::Options { index: 1, options });
    {
        let held = server.document().expect("doc").slides[0].animations.clone();
        assert_eq!(held.len(), 2);
        assert_eq!(held[0].effect, "pulse");
        assert_eq!(held[0].start, AnimStart::WithPrevious);
        assert_eq!((held[0].duration_ms, held[0].delay_ms, held[0].repeat, held[0].rewind), (900, 10, 2, true));
        assert_eq!(held[0].trigger, Some(shape_id));
        assert_eq!((held[0].smooth_start, held[0].smooth_end, held[0].bounce_end), (0.1, 0.2, 0.3));
        assert_eq!((held[1].preset_id, held[1].preset_subtype), (Some(8), Some(3)), "fields the option step did not name stay exact");
        assert_eq!(held[1].option, "l");
        assert_eq!(held[1].text_build, TextBuild::ByLetter);
        assert_eq!(held[1].path.as_deref(), Some("M 0 0 L 0.1 0.1 E"));
        assert_eq!(held[1].sound, Some(media), "the rich sound survives a timing/option edit");
    }
    let replacement = Animation { shape: shape_id, effect: "zoom".into(), duration_ms: 250, ..Default::default() };
    step(&mut server, &mut replica, 214, AnimationEdit::Set { index: 0, animation: replacement });

    // Undo and redo put the exact slide image back; a crossing peer edit on the slide conflicts.
    let after_set = json_of(server.document());
    server.undo(Role::Editor.into(), "alice").expect("alice takes the last edit back");
    let undo = server.journal().last().cloned().expect("undo journaled");
    assert_eq!(undo.origin, Origin::Undo);
    replica.apply_remote(undo).expect("replica undoes it");
    assert_eq!(json_of(replica.document()), json_of(server.document()));
    server.redo(Role::Editor.into(), "alice").expect("alice redoes it");
    let redo = server.journal().last().cloned().expect("redo journaled");
    assert_eq!(redo.origin, Origin::Redo);
    replica.apply_remote(redo).expect("replica redoes it");
    assert_eq!(json_of(server.document()), after_set);
    let peer = ChangeSet::new("bob:215", server.version(), "bob", vec![Op::Notes { slide, text: "peer notes".into() }]);
    server.submit(Role::Editor.into(), peer.clone()).expect("peer writes the slide");
    replica.apply_remote(peer).expect("replica applies the peer edit");
    let version = server.version();
    let refused = server.undo(Role::Editor.into(), "alice").expect_err("a peer slide edit conflicts with the step image");
    assert_eq!(refused.code, RejectCode::UndoConflict);
    assert_eq!(server.version(), version, "a crossing undo moves nothing");

    // Snapshot replay and a compacted base carry the per-index list exactly.
    let snapshot = server.snapshot();
    let restored = snapshot.restore().expect("the journal replays");
    assert_eq!(json_of(restored.document()), json_of(server.document()), "the per-index edits replay from the journal");
    server.compact().expect("the journal folds into the base");
    let compacted = server.snapshot().restore().expect("the compacted image restores");
    assert_eq!(json_of(compacted.document()), json_of(server.document()), "the base carries the exact list");

    step(&mut server, &mut replica, 220, AnimationEdit::Remove { index: 0 });
    assert_eq!(server.document().expect("doc").slides[0].animations.len(), 1);
    step(&mut server, &mut replica, 221, AnimationEdit::Clear);
    assert!(server.document().expect("doc").slides[0].animations.is_empty());
}

#[test]
fn transition_apply_all_is_presentation_scoped_and_undoable_with_conflict() {
    let mut document = seed_slides(3);
    let media = document.add_media("click.wav", "audio/wav", vec![1, 2, 3]).expect("media");
    let slides: Vec<SlideKey> = document.slides.iter().map(|slide| SlideKey(slide.id.0)).collect();
    let rich = rich_transition(Some(media));
    let mut server = session_from(&document);
    let mut replica = session_from(&document);
    let before = json_of(Some(&document));
    let op = Op::TransitionApply { slides: slides.iter().map(|slide| SlideTransition { slide: *slide, transition: Some(rich.clone()) }).collect() };
    let set = ChangeSet::new("alice:230", 0, "alice", vec![op]);
    server.submit(Role::Editor.into(), set.clone()).expect("every slide takes the transition");
    replica.apply_remote(set).expect("the replica applies it");
    assert_eq!(json_of(server.document()), json_of(replica.document()));
    assert!(server.document().expect("doc").slides.iter().all(|slide| slide.transition.as_ref() == Some(&rich)));
    let after = json_of(server.document());

    server.undo(Role::Editor.into(), "alice").expect("the apply-all is taken back");
    let undo = server.journal().last().cloned().expect("undo journaled");
    replica.apply_remote(undo).expect("replica undoes it");
    assert_eq!(json_of(server.document()), before);
    assert_eq!(json_of(replica.document()), before);
    server.redo(Role::Editor.into(), "alice").expect("the apply-all returns");
    let redo = server.journal().last().cloned().expect("redo journaled");
    replica.apply_remote(redo).expect("replica redoes it");
    assert_eq!(json_of(server.document()), after);

    let peer = ChangeSet::new("bob:231", server.version(), "bob", vec![Op::Notes { slide: slides[1], text: "peer".into() }]);
    server.submit(Role::Editor.into(), peer.clone()).expect("peer writes one slide");
    replica.apply_remote(peer).expect("replica applies the peer edit");
    let version = server.version();
    let refused = server.undo(Role::Editor.into(), "alice").expect_err("a peer edit on any touched slide conflicts");
    assert_eq!(refused.code, RejectCode::UndoConflict);
    assert_eq!(server.version(), version, "a crossing undo moves nothing");
}

#[test]
fn invalid_animation_edits_and_apply_all_are_refused_without_moving_the_version() {
    let document = seed();
    let (slide, shape) = first_slide(&document);
    let shape_id = shape.shape_id();
    let mut server = session_from(&document);
    let mut locks = LockTable::new(10_000);
    server.acquire_lock(Role::Editor.into(), &mut locks, Scope::slide(slide), "alice", 0).expect("slide lock");
    let baseline = json_of(server.document());
    let timing = AnimationTimingValue {
        start: AnimStart::OnClick,
        duration_ms: 500,
        delay_ms: 0,
        repeat: 1,
        rewind: false,
        trigger: Some(ShapeId(987)),
        smooth_start: 0.0,
        smooth_end: 0.0,
        bounce_end: 0.0,
    };
    let cases: Vec<Vec<Op>> = vec![
        vec![Op::AnimationEdit { slide, edit: AnimationEdit::Add { animation: Animation { shape: ShapeId(999), ..Default::default() } } }],
        vec![Op::AnimationEdit {
            slide,
            edit: AnimationEdit::Add { animation: Animation { shape: shape_id, trigger: Some(ShapeId(998)), ..Default::default() } },
        }],
        vec![Op::AnimationEdit {
            slide,
            edit: AnimationEdit::Add { animation: Animation { shape: shape_id, sound: Some(MediaId(997)), ..Default::default() } },
        }],
        vec![Op::AnimationEdit { slide, edit: AnimationEdit::Set { index: 5, animation: Animation { shape: shape_id, ..Default::default() } } }],
        vec![Op::AnimationEdit { slide, edit: AnimationEdit::Remove { index: 0 } }],
        vec![Op::AnimationEdit { slide, edit: AnimationEdit::Move { index: 0, to: 0 } }],
        vec![Op::AnimationEdit { slide, edit: AnimationEdit::Timing { index: 0, timing } }],
        vec![Op::AnimationEdit {
            slide,
            edit: AnimationEdit::Options {
                index: 0,
                options: AnimationOptionsValue { option: String::new(), text_build: TextBuild::AsOne, path: None },
            },
        }],
        vec![Op::TransitionApply { slides: Vec::new() }],
        vec![Op::TransitionApply {
            slides: vec![SlideTransition { slide, transition: Some(Transition { sound: Some(MediaId(999)), ..Default::default() }) }],
        }],
    ];
    for (index, ops) in cases.into_iter().enumerate() {
        let set = ChangeSet::new(format!("alice:{}", 240 + index), 0, "alice", ops);
        let refused = server.submit_locked(Role::Editor.into(), &locks, set, 0).expect_err("the invalid step is refused");
        assert_eq!(refused.code, RejectCode::Invalid, "case {index}");
        assert_eq!(server.version(), 0, "case {index} moves no version");
        assert_eq!(json_of(server.document()), baseline, "case {index} changes nothing");
    }

    // A deleted slide is a tombstone for both new operations.
    server.submit(Role::Editor.into(), ChangeSet::new("bob:250", 0, "bob", vec![Op::SlideDelete { slide }])).expect("the slide is deleted");
    let late_edit = ChangeSet::new("alice:251", 1, "alice", vec![Op::AnimationEdit { slide, edit: AnimationEdit::Clear }]);
    let refused = server.submit_locked(Role::Editor.into(), &locks, late_edit, 0).expect_err("the slide is gone");
    assert_eq!(refused.code, RejectCode::Dead);
    let late_apply = ChangeSet::new("alice:252", 1, "alice", vec![Op::TransitionApply { slides: vec![SlideTransition { slide, transition: None }] }]);
    let refused = server.submit_locked(Role::Editor.into(), &locks, late_apply, 0).expect_err("the slide is gone");
    assert_eq!(refused.code, RejectCode::Dead);
    assert_eq!(server.version(), 1, "a refused step moves no version");

    // The list cap refuses one more add once the slide carries MAX_ANIMATIONS.
    let mut full = seed();
    let (full_slide, full_shape) = first_slide(&full);
    Arc::make_mut(&mut full.slides[0]).animations = vec![Animation { shape: full_shape.shape_id(), ..Default::default() }; MAX_ANIMATIONS];
    let mut full_server = session_from(&full);
    let mut full_locks = LockTable::new(10_000);
    full_server.acquire_lock(Role::Editor.into(), &mut full_locks, Scope::slide(full_slide), "alice", 0).expect("slide lock");
    let baseline = json_of(full_server.document());
    let add = ChangeSet::new(
        "alice:253",
        0,
        "alice",
        vec![Op::AnimationEdit {
            slide: full_slide,
            edit: AnimationEdit::Add { animation: Animation { shape: full_shape.shape_id(), ..Default::default() } },
        }],
    );
    let refused = full_server.submit_locked(Role::Editor.into(), &full_locks, add, 0).expect_err("the cap refuses one more");
    assert_eq!(refused.code, RejectCode::Invalid);
    assert_eq!(full_server.version(), 0);
    assert_eq!(json_of(full_server.document()), baseline);
}
/// A 2x2 table whose four cells carry distinct text, so a structural row/column shift is visible.
fn seed_table_with_text() -> Presentation {
    let mut document = seed_table();
    let slide = Arc::make_mut(&mut document.slides[0]);
    let ShapeKind::Table(table) = &mut slide.shapes[0].kind else { panic!("fixture is a table") };
    for (r, c, text) in [(0usize, 0usize, "A"), (0, 1, "B"), (1, 0, "C"), (1, 1, "D")] {
        table.cell_mut(r, c).expect("cell").text = TextBody::from_text(text);
    }
    document
}

fn table_of(document: &Presentation, key: ShapeKey) -> deckcraft_model::Table {
    let slide = document.slides.iter().find(|slide| slide.id.0 == key.slide).expect("slide");
    match &deckcraft_model::find_shape(&slide.shapes, ShapeId(key.shape)).expect("shape").kind {
        ShapeKind::Table(table) => table.clone(),
        _ => panic!("the fixture shape is not a table"),
    }
}

#[test]
fn the_table_vocabulary_round_trips_the_wire_with_its_classes_and_scopes() {
    let shape = ShapeKey { slide: 3, shape: 9 };
    let structural = vec![
        Op::TableStructure { shape, change: TableStructure::InsertRow { at: 1 } },
        Op::TableStructure { shape, change: TableStructure::InsertColumn { at: 0, from_right: true, keep_width: true } },
        Op::TableStructure { shape, change: TableStructure::Merge { from: CellKey::new(0, 0), to: CellKey::new(1, 1) } },
        Op::TableStructure { shape, change: TableStructure::DrawLine { from: [2.0, 3.0], to: [40.0, 3.0] } },
        Op::TableStructure { shape, change: TableStructure::EraseLine { at: [20.0, 4.0], tol: 6.0 } },
    ];
    for op in &structural {
        assert_eq!((op.class(), op.scope()), (Class::Structural, Scope::shape(shape)));
    }
    let value = serde_json::to_value(&structural).expect("serialise");
    assert_eq!(value[0]["op"], "tableStructure");
    assert_eq!(value[0]["change"]["change"], "insertRow");
    assert_eq!(value[1]["change"]["keepWidth"], true);
    assert_eq!(serde_json::from_value::<Vec<Op>>(value).expect("decode"), structural);

    let property = vec![
        Op::TableProperty { shape, change: TableProperty::Style { style: "light1-accent2".into() } },
        Op::TableProperty {
            shape,
            change: TableProperty::CellFill {
                cells: vec![CellFillValue { cell: CellKey::new(0, 0), fill: Some(Fill::solid(ColorRef::rgb(Rgba::rgb(9, 9, 9)))) }],
            },
        },
        Op::TableProperty { shape, change: TableProperty::ColumnWidth { col: 1, width: 120.0 } },
        Op::TableProperty { shape, change: TableProperty::DistributeRows },
    ];
    for op in &property {
        assert_eq!((op.class(), op.scope()), (Class::Command, Scope::shape(shape)));
    }
    let value = serde_json::to_value(&property).expect("serialise");
    assert_eq!(value[0]["op"], "tableProperty");
    assert_eq!(value[1]["change"]["cells"][0]["fill"]["kind"], "solid");
    assert_eq!(value[3]["change"]["change"], "distributeRows");
    assert_eq!(serde_json::from_value::<Vec<Op>>(value).expect("decode"), property);
}

#[test]
fn table_structure_needs_the_table_lock_and_shifted_cells_converge() {
    let document = seed_table_with_text();
    let shape = table_key(&document);
    let baseline = json_of(Some(&document));
    let mut server = session_from(&document);
    let mut replica = session_from(&document);
    let mut locks = LockTable::new(10);
    let insert = ChangeSet::new("alice:200", 0, "alice", vec![Op::TableStructure { shape, change: TableStructure::InsertRow { at: 1 } }]);
    let refused = server.submit_locked(Role::Editor.into(), &locks, insert.clone(), 0).expect_err("no table lock");
    assert_eq!((refused.code, server.version()), (RejectCode::Locked, 0));
    assert_eq!(json_of(server.document()), baseline);
    server.acquire_lock(Role::Editor.into(), &mut locks, Scope::shape(shape), "alice", 0).expect("table lock");
    server.submit_locked(Role::Editor.into(), &locks, insert.clone(), 0).expect("row insert under the lock");
    replica.apply_remote(insert).expect("replica applies the row insert");
    assert_eq!(json_of(server.document()), json_of(replica.document()));
    let table = table_of(server.document().expect("document"), shape);
    assert_eq!(table.n_rows(), 3);
    assert_eq!((table.cell(0, 0).unwrap().text.text(), table.cell(1, 1).unwrap().text.text()), ("A".into(), "".into()));
    assert_eq!(table.cell(2, 1).unwrap().text.text(), "D");
    server.verify_texts().expect("cell sequences follow the shifted grid");
    replica.verify_texts().expect("replica cell sequences follow too");

    let merge = ChangeSet::new(
        "alice:201",
        1,
        "alice",
        vec![Op::TableStructure { shape, change: TableStructure::Merge { from: CellKey::new(0, 0), to: CellKey::new(0, 1) } }],
    );
    server.submit_locked(Role::Editor.into(), &locks, merge.clone(), 0).expect("first merge");
    replica.apply_remote(merge).expect("replica merge");
    let grow = ChangeSet::new(
        "alice:202",
        2,
        "alice",
        vec![Op::TableStructure { shape, change: TableStructure::Merge { from: CellKey::new(0, 1), to: CellKey::new(1, 1) } }],
    );
    server.submit_locked(Role::Editor.into(), &locks, grow.clone(), 0).expect("overlapping merge grows");
    replica.apply_remote(grow).expect("replica grows the merge");
    assert_eq!(json_of(server.document()), json_of(replica.document()));
    let table = table_of(server.document().expect("document"), shape);
    assert_eq!((table.cell(0, 0).unwrap().grid_span, table.cell(0, 0).unwrap().row_span), (2, 2));
    assert!(table.cell(0, 1).unwrap().h_merge && table.cell(1, 1).unwrap().v_merge);
    server.verify_texts().expect("merged cell text follows");

    let before_split = json_of(server.document());
    let split =
        ChangeSet::new("alice:203", 3, "alice", vec![Op::TableStructure { shape, change: TableStructure::Split { cell: CellKey::new(0, 0) } }]);
    server.submit_locked(Role::Editor.into(), &locks, split.clone(), 0).expect("split");
    replica.apply_remote(split).expect("replica split");
    assert_eq!(json_of(server.document()), json_of(replica.document()));
    server.undo(Role::Editor.into(), "alice").expect("the split is taken back");
    replica.apply_remote(server.journal().last().cloned().expect("undo journaled")).expect("replica undoes the split");
    assert_eq!(json_of(server.document()), before_split);
    let peer =
        ChangeSet::new("bob:204", server.version(), "bob", vec![Op::TableProperty { shape, change: TableProperty::Style { style: "grid".into() } }]);
    server.submit(Role::Editor.into(), peer.clone()).expect("a lock-free property step");
    replica.apply_remote(peer).expect("replica property step");
    let version = server.version();
    let refused = server.undo(Role::Editor.into(), "alice").expect_err("the peer changed the same table image");
    assert_eq!((refused.code, server.version()), (RejectCode::UndoConflict, version));
}

#[test]
fn table_property_steps_write_exact_values_and_cell_text_stays_lock_free() {
    let document = seed_table_with_text();
    let shape = table_key(&document);
    let mut server = session_from(&document);
    let mut replica = session_from(&document);
    let gradient = Gradient {
        stops: vec![
            GradientStop { pos: 0.0, color: ColorRef::rgb(Rgba::rgb(255, 0, 0)) },
            GradientStop { pos: 1.0, color: ColorRef::rgb(Rgba::rgb(0, 0, 255)) },
        ],
        shape: GradientShape::Linear { angle: 45.0, scaled: false },
        flip: None,
        rotate_with_shape: true,
        tile: [0.0; 4],
    };
    let line = Line::solid(ColorRef::rgb(Rgba::rgb(10, 20, 30)), 2.5);
    let line_two = Line::solid(ColorRef::rgb(Rgba::rgb(40, 50, 60)), 1.0);
    let ops = vec![
        Op::TableProperty { shape, change: TableProperty::Style { style: "light1-accent2".into() } },
        Op::TableProperty {
            shape,
            change: TableProperty::Options {
                options: TableOptionsValue { first_row: false, first_col: true, last_row: true, last_col: false, band_row: true, band_col: true },
            },
        },
        Op::TableProperty {
            shape,
            change: TableProperty::CellFill {
                cells: vec![
                    CellFillValue { cell: CellKey::new(0, 0), fill: Some(Fill::Gradient(gradient.clone())) },
                    CellFillValue { cell: CellKey::new(0, 1), fill: None },
                ],
            },
        },
        Op::TableProperty {
            shape,
            change: TableProperty::Borders {
                cells: vec![CellBordersValue {
                    cell: CellKey::new(1, 1),
                    borders: [Some(line.clone()), None, Some(line_two.clone()), None],
                    diag_down: Some(line.clone()),
                    diag_up: None,
                }],
            },
        },
        Op::TableProperty {
            shape,
            change: TableProperty::CellMargins {
                cells: vec![
                    CellMarginsValue { cell: CellKey::new(1, 1), margins: Some([1.0, 2.0, 3.0, 4.0]) },
                    CellMarginsValue { cell: CellKey::new(0, 0), margins: None },
                ],
            },
        },
        Op::TableProperty {
            shape,
            change: TableProperty::CellAlign {
                cells: vec![
                    CellAlignValue {
                        cell: CellKey::new(0, 0),
                        anchor: Some(EffectChange::Set(deckcraft_model::text::Anchor::Bottom)),
                        align: Some(EffectChange::Set(deckcraft_model::text::Align::Center)),
                    },
                    CellAlignValue { cell: CellKey::new(1, 0), anchor: Some(EffectChange::Clear), align: Some(EffectChange::Clear) },
                ],
            },
        },
        Op::TableProperty { shape, change: TableProperty::ColumnWidth { col: 1, width: 150.0 } },
        Op::TableProperty { shape, change: TableProperty::RowHeight { row: 0, height: 40.0 } },
    ];
    let step = ChangeSet::new("alice:220", 0, "alice", ops);
    server.submit(Role::Editor.into(), step.clone()).expect("lock-free property step");
    replica.apply_remote(step).expect("replica applies the properties");
    assert_eq!(json_of(server.document()), json_of(replica.document()));
    let table = table_of(server.document().expect("document"), shape);
    assert_eq!(table.style, "light1-accent2");
    assert!(!table.first_row && table.first_col && table.last_row && table.band_col);
    assert_eq!(table.cell(0, 0).unwrap().fill, Some(Fill::Gradient(gradient)));
    assert!(table.cell(0, 1).unwrap().fill.is_none());
    let cell = table.cell(1, 1).unwrap();
    assert_eq!(
        (cell.borders.clone(), cell.diag_down.clone(), cell.diag_up.clone()),
        ([Some(line.clone()), None, Some(line_two), None], Some(line), None)
    );
    assert_eq!(cell.margins, Some([1.0, 2.0, 3.0, 4.0]));
    assert!(table.cell(0, 0).unwrap().margins.is_none());
    assert_eq!(table.cell(0, 0).unwrap().anchor, Some(deckcraft_model::text::Anchor::Bottom));
    assert_eq!(table.cell(0, 0).unwrap().text.paragraphs[0].props.align, Some(deckcraft_model::text::Align::Center));
    assert_eq!((table.cell(1, 0).unwrap().anchor, table.cell(1, 0).unwrap().text.paragraphs[0].props.align), (None, None));
    assert_eq!((table.cols[1], table.rows[0].height), (150.0, 40.0));

    let distribute = ChangeSet::new("alice:221", 1, "alice", vec![Op::TableProperty { shape, change: TableProperty::DistributeColumns }]);
    server.submit(Role::Editor.into(), distribute.clone()).expect("distribute columns");
    replica.apply_remote(distribute).expect("replica distributes");
    let table = table_of(server.document().expect("document"), shape);
    assert!(table.cols.iter().all(|width| (width - table.width() / 2.0).abs() < 1e-6));
    assert_eq!(json_of(server.document()), json_of(replica.document()));
    server.verify_texts().expect("property steps keep text parity");

    // Cell text is still the lock-free `cell:` path: an insert into a cell needs no table lock.
    let text = ChangeSet::new("bob:222", server.version(), "bob", vec![Op::CellInsert { shape, cell: CellKey::new(0, 0), at: 1, text: "!".into() }]);
    server.submit(Role::Editor.into(), text.clone()).expect("lock-free cell text");
    replica.apply_remote(text).expect("replica applies the cell text");
    assert_eq!(cell_text_of(server.document().expect("document"), shape, CellKey::new(0, 0)), "A!");
    assert_eq!(json_of(server.document()), json_of(replica.document()));
    server.verify_texts().expect("cell text parity");
    let bytes = server.snapshot().encode().expect("encode");
    let restored = Snapshot::decode(&bytes).expect("decode").restore().expect("the journal replays");
    assert_eq!(json_of(restored.document()), json_of(server.document()), "the table ops replay from a snapshot");
}

#[test]
fn an_invalid_table_step_is_refused_without_moving_the_version() {
    let document = seed_table_with_text();
    let shape = table_key(&document);
    let mut server = session_from(&document);
    let baseline = json_of(server.document());
    let cases: Vec<Vec<Op>> = vec![
        vec![Op::TableStructure { shape, change: TableStructure::DeleteRow { at: 9 } }],
        vec![Op::TableStructure { shape, change: TableStructure::Split { cell: CellKey::new(0, 0) } }],
        vec![Op::TableStructure { shape, change: TableStructure::InsertColumn { at: 2, from_right: true, keep_width: false } }],
        vec![Op::TableStructure { shape, change: TableStructure::DrawLine { from: [f64::NAN, 0.0], to: [1.0, 0.0] } }],
        vec![Op::TableProperty { shape, change: TableProperty::CellFill { cells: Vec::new() } }],
        vec![Op::TableProperty { shape, change: TableProperty::CellFill { cells: vec![CellFillValue { cell: CellKey::new(9, 9), fill: None }] } }],
        vec![Op::TableProperty {
            shape,
            change: TableProperty::CellAlign { cells: vec![CellAlignValue { cell: CellKey::new(0, 0), anchor: None, align: None }] },
        }],
    ];
    for (index, ops) in cases.into_iter().enumerate() {
        let set = ChangeSet::new(format!("alice:{}", 230 + index), 0, "alice", ops);
        let refused = server.submit(Role::Editor.into(), set).expect_err("the invalid table step is refused");
        assert_eq!((refused.code, server.version()), (RejectCode::Invalid, 0), "case {index}");
        assert_eq!(json_of(server.document()), baseline, "case {index} changes nothing");
    }

    // A text step authored before a structural table step is stale: the grid shifted.
    let mut locks = LockTable::new(10);
    server.acquire_lock(Role::Editor.into(), &mut locks, Scope::shape(shape), "alice", 0).expect("table lock");
    let insert = ChangeSet::new("alice:250", 0, "alice", vec![Op::TableStructure { shape, change: TableStructure::InsertRow { at: 0 } }]);
    server.submit_locked(Role::Editor.into(), &locks, insert, 0).expect("row insert");
    let late = ChangeSet::new("bob:251", 0, "bob", vec![Op::CellInsert { shape, cell: CellKey::new(0, 0), at: 0, text: "x".into() }]);
    let refused = server.submit(Role::Editor.into(), late).expect_err("an offset authored before the shift is stale");
    assert_eq!((refused.code, server.version()), (RejectCode::Stale, 1));
}

// --- Charts: whole data/options steps and package parts by media id -------------------------

fn seed_chart() -> Presentation {
    let mut engine = Engine::with_new();
    let title = engine.doc().expect("doc").doc.slides[0].id;
    engine.execute("slide.new", &json!({"layout": "blank", "at": 1})).expect("blank slide");
    engine.execute("slide.delete", &json!({"ids": [title.0]})).expect("drop the title slide");
    engine.execute("insert.chart", &json!({"type": "column", "title": "Old"})).expect("chart");
    engine.doc().expect("doc").doc.as_ref().clone()
}

fn chart_key(document: &Presentation) -> ShapeKey {
    let slide = &document.slides[0];
    ShapeKey::new(slide.id, slide.shapes[0].id)
}

fn chart_of(document: &Presentation, key: ShapeKey) -> deckcraft_model::Chart {
    let slide = document.slides.iter().find(|slide| slide.id.0 == key.slide).expect("slide");
    match &deckcraft_model::find_shape(&slide.shapes, ShapeId(key.shape)).expect("shape").kind {
        ShapeKind::Chart(chart) => (**chart).clone(),
        _ => panic!("the fixture shape is not a chart"),
    }
}

#[test]
fn the_chart_vocabulary_round_trips_the_wire_with_its_class_and_scope() {
    let shape = ShapeKey { slide: 3, shape: 11 };
    let data = ChartDataValue {
        categories: vec!["A".into(), "B".into()],
        levels: vec![vec!["Q1".into(), "Q2".into()]],
        series: vec![ChartSeriesData { name: "One".into(), values: vec![Some(1.0), Some(2.0)] }],
    };
    let options = ChartOptionsValue {
        title: Some("Sales".into()),
        legend: Some("r".into()),
        data_labels: true,
        gridlines: false,
        palette: "monochrome3".into(),
        bin_count: Some(4),
        bin_size: None,
        subtotals: vec![1],
        inclusive_quartiles: true,
        up_down_bars: true,
        text_color: Some(ColorRef::rgb(Rgba::rgb(255, 0, 0))),
        series_data_labels: Some(vec![None]),
        legend_entries: Some(vec![deckcraft_model::chart::LegendEntry { idx: 0, size: Some(11.0), bold: Some(true), color: None }]),
    };
    let ops = vec![Op::ChartData { shape, data: data.clone() }, Op::ChartOptions { shape, options: options.clone() }];
    for op in &ops {
        assert_eq!((op.class(), op.scope()), (Class::Command, Scope::shape(shape)), "chart data/options are lock-free commands on the chart");
    }
    let value = serde_json::to_value(&ops).expect("serialise");
    assert_eq!(value[0]["op"], "chartData");
    assert_eq!(value[0]["data"]["categories"][0], "A");
    assert_eq!(value[0]["data"]["series"][0]["values"][1], 2.0);
    assert_eq!(value[1]["op"], "chartOptions");
    assert_eq!(value[1]["options"]["dataLabels"], true);
    assert_eq!(value[1]["options"]["binCount"], 4);
    assert_eq!(serde_json::from_value::<Vec<Op>>(value).expect("decode"), ops);

    let kind_op = Op::ChartType { shape, kind: ChartType::BoxWhisker };
    assert_eq!(
        (kind_op.class(), kind_op.scope()),
        (Class::Structural, Scope::shape(shape)),
        "a type change is structural on the chart's shape scope"
    );
    let kind_value = serde_json::to_value(&kind_op).expect("serialise");
    assert_eq!(kind_value["op"], "chartType");
    assert_eq!(kind_value["kind"], "boxWhisker");
    assert_eq!(serde_json::from_value::<Op>(kind_value).expect("decode"), kind_op);
    assert!(
        serde_json::from_value::<Op>(json!({"op": "chartType", "shape": {"slide": 3, "shape": 11}, "kind": "notAType"})).is_err(),
        "an unknown chart kind does not decode"
    );
}

/// A chart with its own series formatting, raw XML and legend-entry colours, so a shared step has
/// something exact to preserve and undo.
fn seed_chart_with_state() -> (Presentation, ShapeKey, Fill, Line) {
    let mut document = seed_chart();
    let fill = Fill::solid(ColorRef::rgb(Rgba::rgb(1, 2, 3)));
    let line = Line::solid(ColorRef::rgb(Rgba::rgb(4, 5, 6)), 2.0);
    let slide = Arc::make_mut(&mut document.slides[0]);
    let ShapeKind::Chart(chart) = &mut slide.shapes[0].kind else { panic!("fixture is a chart") };
    chart.series[0].fill = Some(fill.clone());
    chart.series[0].line = Some(line.clone());
    chart.series[0].data_labels = Some(false);
    chart.raw = Some("<c:chartSpace>kept</c:chartSpace>".into());
    chart.legend_entries =
        vec![deckcraft_model::chart::LegendEntry { idx: 0, size: Some(12.0), bold: Some(true), color: Some(ColorRef::rgb(Rgba::rgb(9, 9, 9))) }];
    let shape = chart_key(&document);
    (document, shape, fill, line)
}

#[test]
fn chart_steps_converge_preserve_series_formatting_and_undo_exactly() {
    let (document, shape, fill, line) = seed_chart_with_state();
    let before = json_of(Some(&document));
    let mut server = session_from(&document);
    let mut replica = session_from(&document);

    let data = ChartDataValue {
        categories: vec!["A".into(), "B".into(), "C".into()],
        levels: vec![vec!["Q1".into(), "Q1".into(), "Q2".into()]],
        series: vec![
            ChartSeriesData { name: "One".into(), values: vec![Some(1.0), Some(2.0), Some(3.0)] },
            ChartSeriesData { name: "Two".into(), values: vec![Some(4.0), Some(5.0), Some(6.0)] },
        ],
    };
    let data_step = ChangeSet::new("alice:300", 0, "alice", vec![Op::ChartData { shape, data: data.clone() }]);
    server.submit(Role::Editor.into(), data_step.clone()).expect("chart data lands");
    replica.apply_remote(data_step).expect("replica applies chart data");
    assert_eq!(json_of(server.document()), json_of(replica.document()));
    let after_data = json_of(server.document());
    let chart = chart_of(server.document().expect("document"), shape);
    assert_eq!(chart.categories, ["A", "B", "C"]);
    assert_eq!(chart.category_levels, data.levels);
    assert_eq!(chart.series.len(), 2);
    assert_eq!((chart.series[0].name.as_str(), chart.series[0].values.last().copied().flatten()), ("One", Some(3.0)));
    assert_eq!(chart.series[0].fill, Some(fill.clone()), "series formatting stays by position");
    assert_eq!(chart.series[0].line, Some(line.clone()));
    assert!(chart.raw.is_none(), "a chart edit rebuilds the chart instead of keeping raw XML");
    server.verify_texts().expect("chart steps leave text parity");

    let red = ColorRef::rgb(Rgba::rgb(255, 0, 0));
    let options = ChartOptionsValue {
        title: Some("Sales".into()),
        legend: None,
        data_labels: true,
        gridlines: false,
        palette: "monochrome3".into(),
        bin_count: Some(5),
        bin_size: None,
        subtotals: vec![2],
        inclusive_quartiles: true,
        up_down_bars: true,
        text_color: Some(red.clone()),
        series_data_labels: Some(vec![None, None]),
        legend_entries: Some(vec![deckcraft_model::chart::LegendEntry { idx: 0, size: Some(12.0), bold: Some(true), color: None }]),
    };
    let option_step = ChangeSet::new("alice:301", 1, "alice", vec![Op::ChartOptions { shape, options: options.clone() }]);
    server.submit(Role::Editor.into(), option_step.clone()).expect("chart options land");
    replica.apply_remote(option_step).expect("replica applies chart options");
    assert_eq!(json_of(server.document()), json_of(replica.document()));
    let after_options = json_of(server.document());
    let chart = chart_of(server.document().expect("document"), shape);
    assert_eq!((chart.title.as_deref(), chart.legend.as_deref()), (Some("Sales"), None));
    assert!(chart.data_labels && !chart.gridlines && chart.inclusive_quartiles && chart.up_down_bars);
    assert_eq!((chart.palette.as_str(), chart.bin_count, chart.bin_size), ("monochrome3", Some(5), None));
    assert_eq!((chart.subtotals.clone(), chart.text_color.clone()), (vec![2], Some(red)));
    assert_eq!(chart.series[0].data_labels, None, "the per-series label override is cleared exactly");
    assert_eq!(chart.legend_entries[0].color, None, "the legend entry colour is cleared exactly");
    assert_eq!(chart.series[0].fill, Some(fill), "options leave the series formatting alone");

    // Undo/redo restore the exact chart image, data first and options on top.
    server.undo(Role::Editor.into(), "alice").expect("the options step is taken back");
    assert_eq!(json_of(server.document()), after_data, "undo restores only the options image");
    let undo = server.journal().last().cloned().expect("undo journaled");
    replica.apply_remote(undo).expect("replica undoes the options");
    server.redo(Role::Editor.into(), "alice").expect("the options step returns");
    assert_eq!(json_of(server.document()), after_options);
    let redo = server.journal().last().cloned().expect("redo journaled");
    replica.apply_remote(redo).expect("replica redoes the options");

    // A peer edit on the same chart conflicts with alice's earlier step image.
    let peer = ChangeSet::new(
        "bob:302",
        server.version(),
        "bob",
        vec![Op::ChartOptions { shape, options: ChartOptionsValue { title: Some("Peer".into()), ..options } }],
    );
    server.submit(Role::Editor.into(), peer.clone()).expect("the peer writes the chart");
    replica.apply_remote(peer).expect("replica applies the peer chart edit");
    let version = server.version();
    let refused = server.undo(Role::Editor.into(), "alice").expect_err("the peer's chart edit conflicts with the step image");
    assert_eq!((refused.code, server.version()), (RejectCode::UndoConflict, version));
    assert_ne!(json_of(server.document()), before, "the peer title stays");
}

#[test]
fn chart_type_change_needs_the_shape_lock_resets_incompatible_options_and_undoes_exactly() {
    let mut document = seed_chart();
    let fill = Fill::solid(ColorRef::rgb(Rgba::rgb(1, 2, 3)));
    let line = Line::solid(ColorRef::rgb(Rgba::rgb(4, 5, 6)), 2.0);
    let shape = chart_key(&document);
    {
        let slide = Arc::make_mut(&mut document.slides[0]);
        let ShapeKind::Chart(chart) = &mut slide.shapes[0].kind else { panic!("fixture is a chart") };
        chart.series[0].fill = Some(fill.clone());
        chart.series[0].line = Some(line.clone());
        chart.series[0].kind = Some(ChartType::Line);
        chart.series[0].secondary_axis = true;
        chart.bin_count = Some(4);
        chart.subtotals = vec![1];
        chart.category_levels = vec![vec!["Q1".into(), "Q1".into(), "Q2".into(), "Q2".into()]];
        chart.inclusive_quartiles = true;
        chart.up_down_bars = true;
        chart.raw = Some("<c:chartSpace>kept</c:chartSpace>".into());
    }
    let before = json_of(Some(&document));
    let mut server = session_from(&document);
    let mut replica = session_from(&document);
    let mut locks = LockTable::new(10_000);

    // The type change is structural: without the chart's own shape lock it is refused before the
    // document moves (a presentation lock does not cover the shape scope).
    let set = ChangeSet::new("alice:330", 0, "alice", vec![Op::ChartType { shape, kind: ChartType::Line }]);
    let refused = server.submit_locked(Role::Editor.into(), &locks, set.clone(), 0).expect_err("no lock, no type change");
    assert!(refused.retryable, "the author retries once the shape lock is free");
    assert_eq!(server.version(), 0);
    server.acquire_lock(Role::Editor.into(), &mut locks, Scope::presentation(), "alice", 0).expect("presentation lock");
    assert!(server.submit_locked(Role::Editor.into(), &locks, set.clone(), 0).is_err(), "the shape scope is not the presentation scope");
    server.acquire_lock(Role::Editor.into(), &mut locks, Scope::shape(shape), "alice", 0).expect("shape lock");
    server.submit_locked(Role::Editor.into(), &locks, set.clone(), 0).expect("with the chart's shape lock the type change applies");
    replica.apply_remote(set).expect("the replica applies the type change");
    assert_eq!(json_of(server.document()), json_of(replica.document()));
    let chart = chart_of(server.document().expect("document"), shape);
    assert_eq!(chart.kind, ChartType::Line);
    assert!(chart.bin_count.is_none() && chart.bin_size.is_none(), "histogram bins are dropped");
    assert!(chart.subtotals.is_empty() && chart.category_levels.is_empty(), "waterfall subtotals and treemap levels are dropped");
    assert!(!chart.inclusive_quartiles && !chart.up_down_bars, "quartiles and stock bars are dropped");
    assert!(chart.raw.is_none(), "a type change rebuilds the chart");
    assert_eq!(chart.series[0].kind, None, "the combo series kind is dropped");
    assert!(!chart.series[0].secondary_axis);
    assert_eq!(chart.series[0].fill, Some(fill.clone()), "series formatting stays");
    assert_eq!(chart.series[0].line, Some(line.clone()));
    server.verify_texts().expect("a chart type step leaves text parity");

    let stale = ChangeSet::new("alice:331", 0, "alice", vec![Op::ChartType { shape, kind: ChartType::Pie }]);
    let refused = server.submit_locked(Role::Editor.into(), &locks, stale, 0).expect_err("the base is not the head");
    assert_eq!(refused.code, RejectCode::Stale);

    // Undo and redo restore the exact chart image, incompatible options and raw included.
    let after_type = json_of(server.document());
    server.undo(Role::Editor.into(), "alice").expect("alice takes the type change back");
    let undo = server.journal().last().cloned().expect("undo journaled");
    assert_eq!(undo.origin, Origin::Undo);
    replica.apply_remote(undo).expect("the replica undoes the type change");
    assert_eq!(json_of(server.document()), before, "undo restores the exact chart image");
    assert_eq!(json_of(replica.document()), before);
    server.redo(Role::Editor.into(), "alice").expect("the type change returns");
    let redo = server.journal().last().cloned().expect("redo journaled");
    replica.apply_remote(redo).expect("the replica redoes the type change");
    assert_eq!(json_of(server.document()), after_type);
    assert_eq!(json_of(replica.document()), after_type);

    // A peer edit on the same chart conflicts with alice's type step image.
    let peer = ChangeSet::new(
        "bob:332",
        server.version(),
        "bob",
        vec![Op::ChartOptions {
            shape,
            options: ChartOptionsValue { title: Some("Peer".into()), palette: "colorful1".into(), ..Default::default() },
        }],
    );
    server.submit(Role::Editor.into(), peer.clone()).expect("the peer writes the chart");
    replica.apply_remote(peer).expect("the replica applies the peer chart edit");
    let version = server.version();
    let refused = server.undo(Role::Editor.into(), "alice").expect_err("the peer's chart edit conflicts with the step image");
    assert_eq!((refused.code, server.version()), (RejectCode::UndoConflict, version));
}

#[test]
fn chart_parts_are_addressed_by_media_id_in_snapshots_and_restored_from_the_store() {
    let mut document = seed_chart();
    let bytes = vec![0x89, b'P', b'K', 0x03, 0x04, 1, 2, 3, 4, 5, 0xff, 0x80];
    let slide = Arc::make_mut(&mut document.slides[0]);
    let ShapeKind::Chart(chart) = &mut slide.shapes[0].kind else { panic!("fixture is a chart") };
    chart.kept.rels.push(deckcraft_model::chart::ChartRel {
        id: "rWorkbook".into(),
        rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/package".into(),
        target: "../embeddings/data.xlsx".into(),
        part: "ppt/embeddings/data.xlsx".into(),
        external: false,
    });
    chart.kept.parts.push(deckcraft_model::chart::ChartPart {
        name: "ppt/embeddings/data.xlsx".into(),
        content_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet".into(),
        bytes: bytes.clone(),
        native_entry: None,
        media: None,
    });

    let server = Session::new(engine_with(&document)).expect("session");
    let id = chart_of(server.document().expect("document"), chart_key(&document)).kept.parts[0].media.expect("the room gives the part a media id").0;
    let snapshot = server.snapshot();
    assert_eq!(snapshot.media, vec![id], "the image names the chart part's payload by id");
    let json = serde_json::to_value(&snapshot).expect("json");
    let part = &json["base"]["slides"][0]["shapes"][0]["kind"]["kept"]["parts"][0];
    assert!(part.get("bytes").is_none(), "the snapshot carries no chart part bytes: {part}");
    assert_eq!(part["media"], json!(id));
    let encoded = snapshot.encode().expect("encode");
    let decoded = Snapshot::decode(&encoded).expect("decode");

    let alone = decoded.clone().restore().expect("the image replays without a store");
    let part = chart_of(alone.document().expect("document"), chart_key(&document)).kept.parts[0].clone();
    assert_eq!(part.media.map(|media| media.0), Some(id));
    assert!(part.bytes.is_empty(), "without the store the payload is a placeholder");

    let restored = decoded.clone().restore_with([(id, bytes.clone())]).expect("the store gives the payload back");
    let part = chart_of(restored.document().expect("document"), chart_key(&document)).kept.parts[0].clone();
    assert_eq!(part.bytes, bytes, "the media store fills the chart part by id");

    let mut room = decoded.restore().expect("the image replays without a store");
    assert!(room.install_media(id, bytes.clone()), "a late upload fills the chart part");
    assert_eq!(chart_of(room.document().expect("document"), chart_key(&document)).kept.parts[0].bytes, bytes);
}

#[test]
fn an_invalid_chart_step_is_refused_without_moving_the_version() {
    let (document, shape, ..) = seed_chart_with_state();
    let mut server = session_from(&document);
    let baseline = json_of(server.document());
    let valid = ChartOptionsValue {
        title: Some("Valid".into()),
        legend: None,
        data_labels: false,
        gridlines: true,
        palette: "colorful1".into(),
        bin_count: None,
        bin_size: None,
        subtotals: vec![],
        inclusive_quartiles: false,
        up_down_bars: false,
        text_color: None,
        series_data_labels: None,
        legend_entries: None,
    };
    let data = ChartDataValue { categories: vec![], levels: vec![], series: vec![] };
    let cases: Vec<Vec<Op>> = vec![
        vec![Op::ChartData {
            shape,
            data: ChartDataValue { categories: vec![], levels: vec![Vec::new(); deckcraft_model::chart::MAX_LEVELS + 1], series: vec![] },
        }],
        vec![Op::ChartOptions { shape, options: ChartOptionsValue { bin_count: Some(0), title: Some("Invalid".into()), ..valid.clone() } }],
        vec![Op::ChartOptions { shape, options: ChartOptionsValue { bin_size: Some(0.0), ..valid.clone() } }],
        vec![Op::ChartOptions { shape, options: ChartOptionsValue { subtotals: vec![99], ..valid.clone() } }],
        vec![Op::ChartOptions { shape, options: ChartOptionsValue { series_data_labels: Some(vec![Some(true); 9]), ..valid.clone() } }],
    ];
    for (index, ops) in cases.into_iter().enumerate() {
        let set = ChangeSet::new(format!("alice:{}", 310 + index), 0, "alice", ops);
        let refused = server.submit(Role::Editor.into(), set).expect_err("the invalid chart step is refused");
        assert_eq!((refused.code, server.version()), (RejectCode::Invalid, 0), "case {index}");
        assert_eq!(json_of(server.document()), baseline, "case {index} changes nothing");
    }

    // A chart step on a deleted slide is dead.
    let slide = SlideKey(document.slides[0].id.0);
    server.submit(Role::Editor.into(), ChangeSet::new("alice:320", 0, "alice", vec![Op::SlideDelete { slide }])).expect("the slide is removed");
    let late = ChangeSet::new("alice:321", 1, "alice", vec![Op::ChartData { shape, data }]);
    let refused = server.submit(Role::Editor.into(), late).expect_err("the chart is gone");
    assert_eq!((refused.code, server.version()), (RejectCode::Dead, 1));
    let late_type = ChangeSet::new("alice:322", 1, "alice", vec![Op::ChartType { shape, kind: ChartType::Pie }]);
    let refused = server.submit(Role::Editor.into(), late_type).expect_err("the chart is gone");
    assert_eq!((refused.code, server.version()), (RejectCode::Dead, 1));
}

/// One blank slide with a SmartArt diagram: the diagram group key and a copy of the document.
fn seed_smartart() -> (Presentation, ShapeKey) {
    let mut engine = Engine::with_new();
    let title = engine.doc().expect("doc").doc.slides[0].id;
    engine.execute("slide.new", &json!({"layout": "blank", "at": 1})).expect("blank slide");
    engine.execute("slide.delete", &json!({"ids": [title.0]})).expect("drop the title slide");
    engine.execute("insert.smartArt", &json!({"kind": "process", "items": ["Plan", "Build"]})).expect("diagram");
    let document = engine.doc().expect("doc").doc.as_ref().clone();
    let key = {
        let slide = &document.slides[0];
        ShapeKey::new(slide.id, slide.shapes[0].id)
    };
    (document, key)
}

fn seed_text_box() -> (Presentation, ShapeKey) {
    let mut engine = Engine::with_new();
    let title = engine.doc().expect("doc").doc.slides[0].id;
    engine.execute("slide.new", &json!({"layout": "blank", "at": 1})).expect("blank slide");
    engine.execute("slide.delete", &json!({"ids": [title.0]})).expect("drop the title slide");
    engine.execute("insert.textBox", &json!({"text": "Goals\nRevenue\nGrowth"})).expect("text box");
    let document = engine.doc().expect("doc").doc.as_ref().clone();
    let key = {
        let slide = &document.slides[0];
        ShapeKey::new(slide.id, slide.shapes[0].id)
    };
    (document, key)
}

fn diagram_of(document: &Presentation, shape: ShapeKey) -> deckcraft_model::Diagram {
    let slide = document.slides.iter().find(|slide| slide.id.0 == shape.slide).expect("slide");
    let g = deckcraft_model::find_shape(&slide.shapes, deckcraft_model::ShapeId(shape.shape)).expect("diagram shape");
    g.diagram.clone().expect("a diagram")
}

fn diagram_children_ids(document: &Presentation, shape: ShapeKey) -> Vec<u32> {
    let slide = document.slides.iter().find(|slide| slide.id.0 == shape.slide).expect("slide");
    let g = deckcraft_model::find_shape(&slide.shapes, deckcraft_model::ShapeId(shape.shape)).expect("diagram shape");
    g.children().iter().map(|child| child.id.0).collect()
}

fn top_shape_ids(document: &Presentation) -> Vec<u32> {
    document.slides[0].shapes.iter().map(|shape| shape.id.0).collect()
}

#[test]
fn smartart_outline_edit_needs_the_shape_lock_mints_deterministic_ids_and_undoes_exactly() {
    let (document, shape) = seed_smartart();
    let before = json_of(Some(&document));
    let mut server = session_from(&document);
    let mut replica = session_from(&document);
    let mut locks = LockTable::new(10_000);

    let change = SmartArtChange::AddNode { index: Some(1), position: "below".into(), text: "Ship".into() };
    let set = ChangeSet::new("alice:400", 0, "alice", vec![Op::SmartArt { shape, change: change.clone() }]);
    let refused = server.submit_locked(Role::Editor.into(), &locks, set.clone(), 0).expect_err("no lock, no diagram edit");
    assert!(refused.retryable, "the author retries once the shape lock is free");
    assert_eq!(server.version(), 0);
    server.acquire_lock(Role::Editor.into(), &mut locks, Scope::presentation(), "alice", 0).expect("presentation lock");
    assert!(server.submit_locked(Role::Editor.into(), &locks, set.clone(), 0).is_err(), "the presentation scope is not the diagram scope");
    server.acquire_lock(Role::Editor.into(), &mut locks, Scope::shape(shape), "alice", 0).expect("shape lock");
    server.submit_locked(Role::Editor.into(), &locks, set.clone(), 0).expect("with the diagram's shape lock the change applies");
    replica.apply_remote(set).expect("the replica applies the change");
    assert_eq!(json_of(server.document()), json_of(replica.document()), "the replicas converge");
    let diagram = diagram_of(server.document().expect("document"), shape);
    assert_eq!(diagram.nodes.iter().map(|n| (n.text.as_str(), n.level)).collect::<Vec<_>>(), [("Plan", 0), ("Build", 0), ("Ship", 1)]);
    server.verify_texts().expect("diagram child bodies follow the regenerated shapes");

    // The regenerated child ids do not depend on the document's id counter: a copy whose counter
    // is far ahead derives the same ids from the diagram group and the ordinal.
    let mut decoy_document = document.clone();
    decoy_document.next_id = 999_999;
    let mut decoy = session_from(&decoy_document);
    decoy.apply_remote(ChangeSet::new("alice:401", 0, "alice", vec![Op::SmartArt { shape, change: change.clone() }])).expect("decoy");
    assert_eq!(diagram_children_ids(server.document().expect("document"), shape), diagram_children_ids(decoy.document().expect("document"), shape));

    // A structural step authored against an older base is stale.
    let stale = ChangeSet::new("alice:402", 0, "alice", vec![Op::SmartArt { shape, change: change.clone() }]);
    let refused = server.submit_locked(Role::Editor.into(), &locks, stale, 0).expect_err("the base is not the head");
    assert_eq!(refused.code, RejectCode::Stale);

    // Undo and redo restore the exact group image (outline, children, ids) and re-seed the bodies.
    let after = json_of(server.document());
    server.undo(Role::Editor.into(), "alice").expect("alice takes the node back");
    let undo = server.journal().last().cloned().expect("undo journaled");
    assert_eq!(undo.origin, Origin::Undo);
    replica.apply_remote(undo).expect("the replica undoes the change");
    assert_eq!(json_of(server.document()), before, "undo restores the exact diagram image");
    assert_eq!(json_of(replica.document()), before);
    server.verify_texts().expect("undo re-seeds the child bodies");
    server.redo(Role::Editor.into(), "alice").expect("the node returns");
    let redo = server.journal().last().cloned().expect("redo journaled");
    replica.apply_remote(redo).expect("the replica redoes the change");
    assert_eq!(json_of(server.document()), after);
    assert_eq!(json_of(replica.document()), after);

    // A peer edit on the same diagram conflicts with alice's step image.
    let peer =
        ChangeSet::new("bob:403", server.version(), "bob", vec![Op::SmartArt { shape, change: SmartArtChange::Style { style: "intense".into() } }]);
    server.submit(Role::Editor.into(), peer.clone()).expect("the peer restyles the diagram");
    replica.apply_remote(peer).expect("the replica applies the peer style");
    let version = server.version();
    let refused = server.undo(Role::Editor.into(), "alice").expect_err("the peer's diagram edit conflicts with the step image");
    assert_eq!((refused.code, server.version()), (RejectCode::UndoConflict, version));
    assert_ne!(json_of(server.document()), before, "the peer style stays");
}

#[test]
fn smartart_layout_style_colors_picture_commands_converge_and_survive_compaction() {
    let (mut document, shape) = seed_smartart();
    let media = 4242u32;
    document.media.push(deckcraft_model::MediaItem {
        id: MediaId(media),
        name: "picture.png".into(),
        content_type: "image/png".into(),
        data: Arc::new(vec![0x89, b'P', b'N', b'G', 1, 2, 3]),
        link: None,
    });
    document.next_id = document.next_id.max(media);
    let mut server = session_from(&document);
    let mut replica = session_from(&document);
    let mut locks = LockTable::new(10_000);
    server.acquire_lock(Role::Editor.into(), &mut locks, Scope::shape(shape), "alice", 0).expect("shape lock");

    let changes = vec![
        SmartArtChange::Layout { kind: "cycle".into() },
        SmartArtChange::Style { style: "intense".into() },
        SmartArtChange::Colors { colors: "accent3".into() },
        SmartArtChange::Picture { index: 0, media: Some(MediaId(media)) },
        SmartArtChange::SetNodes {
            nodes: vec![
                deckcraft_model::DiagramNode { text: "One".into(), level: 0, ..Default::default() },
                deckcraft_model::DiagramNode { text: "Two".into(), level: 1, ..Default::default() },
                deckcraft_model::DiagramNode { text: "Three".into(), level: 0, ..Default::default() },
            ],
        },
        SmartArtChange::Promote { index: 1 },
        SmartArtChange::Demote { index: 1 },
        SmartArtChange::RemoveNode { index: 2 },
        SmartArtChange::Picture { index: 0, media: None },
    ];
    for (step, change) in changes.into_iter().enumerate() {
        let set = ChangeSet::new(format!("alice:{}", 450 + step), server.version(), "alice", vec![Op::SmartArt { shape, change }]);
        server.submit_locked(Role::Editor.into(), &locks, set.clone(), 0).expect("the change applies");
        replica.apply_remote(set).expect("the replica applies the change");
        assert_eq!(json_of(server.document()), json_of(replica.document()), "step {step} converges");
        server.verify_texts().expect("step bodies agree");
    }
    let diagram = diagram_of(server.document().expect("document"), shape);
    assert_eq!((diagram.kind.as_str(), diagram.style.as_str(), diagram.colors.as_str()), ("cycle", "intense", "accent3"));
    assert_eq!(diagram.nodes.iter().map(|n| (n.text.as_str(), n.level)).collect::<Vec<_>>(), [("One", 0), ("Two", 1)]);
    assert!(diagram.nodes.iter().all(|n| n.picture.is_none()));

    // A compacted image carries the outline and the media id, and replays without the journal.
    server.compact().expect("compact");
    let snapshot = server.snapshot();
    assert!(snapshot.media.contains(&media), "the snapshot names the picture media id");
    let encoded = snapshot.encode().expect("encode");
    let restored = Snapshot::decode(&encoded).expect("decode").restore().expect("restore");
    assert_eq!(json_of(restored.document()), json_of(server.document()));
}

#[test]
fn smartart_conversions_from_text_to_text_and_to_shapes_converge_and_undo() {
    let (document, text_shape) = seed_text_box();
    let before = json_of(Some(&document));
    let mut server = session_from(&document);
    let mut replica = session_from(&document);
    let mut locks = LockTable::new(10_000);
    server.acquire_lock(Role::Editor.into(), &mut locks, Scope::shape(text_shape), "alice", 0).expect("text shape lock");

    let from_text = ChangeSet::new(
        "alice:500",
        0,
        "alice",
        vec![Op::SmartArt { shape: text_shape, change: SmartArtChange::FromText { kind: "blockList".into() } }],
    );
    server.submit_locked(Role::Editor.into(), &locks, from_text.clone(), 0).expect("the text box becomes a diagram");
    replica.apply_remote(from_text).expect("the replica converts");
    assert_eq!(json_of(server.document()), json_of(replica.document()));
    assert_ne!(top_shape_ids(server.document().expect("document")), vec![text_shape.shape], "the diagram id is derived from the source");
    let group_id = top_shape_ids(server.document().expect("document"))[0];
    let group = ShapeKey::new(text_shape.slide_id(), deckcraft_model::ShapeId(group_id));
    let diagram = diagram_of(server.document().expect("document"), group);
    assert_eq!(diagram.nodes.iter().map(|n| n.text.as_str()).collect::<Vec<_>>(), ["Goals", "Revenue", "Growth"]);

    // Undo puts the text box back and removes the diagram; redo returns the diagram.
    let after_from_text = json_of(server.document());
    server.undo(Role::Editor.into(), "alice").expect("undo the conversion");
    let undo = server.journal().last().cloned().expect("undo journaled");
    replica.apply_remote(undo).expect("the replica undoes");
    assert_eq!(json_of(server.document()), before, "the text box is restored exactly");
    assert_eq!(json_of(replica.document()), before);
    server.redo(Role::Editor.into(), "alice").expect("redo the conversion");
    let redo = server.journal().last().cloned().expect("redo journaled");
    replica.apply_remote(redo).expect("the replica redoes");
    assert_eq!(json_of(server.document()), after_from_text);
    assert_eq!(json_of(replica.document()), after_from_text);
    server.verify_texts().expect("conversion texts agree");

    // Convert to Text replaces the diagram with a deterministic text box in the same slot.
    server.acquire_lock(Role::Editor.into(), &mut locks, Scope::shape(group), "alice", 0).expect("diagram lock");
    let to_text = ChangeSet::new("alice:501", server.version(), "alice", vec![Op::SmartArt { shape: group, change: SmartArtChange::ToText }]);
    server.submit_locked(Role::Editor.into(), &locks, to_text.clone(), 0).expect("the diagram becomes text");
    replica.apply_remote(to_text).expect("the replica converts to text");
    assert_eq!(json_of(server.document()), json_of(replica.document()));
    let text_id = top_shape_ids(server.document().expect("document"))[0];
    assert_ne!(text_id, group_id);
    let after_to_text = json_of(server.document());
    server.undo(Role::Editor.into(), "alice").expect("undo to text");
    let undo = server.journal().last().cloned().expect("undo journaled");
    replica.apply_remote(undo).expect("the replica undoes to text");
    assert_eq!(json_of(server.document()), after_from_text);
    assert_eq!(json_of(replica.document()), after_from_text);
    server.redo(Role::Editor.into(), "alice").expect("redo to text");
    let redo = server.journal().last().cloned().expect("redo journaled");
    replica.apply_remote(redo).expect("the replica redoes to text");
    assert_eq!(json_of(server.document()), after_to_text);

    // Convert to Shapes drops the outline and keeps the group id; undo puts the outline back.
    let text_key = ShapeKey::new(text_shape.slide_id(), deckcraft_model::ShapeId(text_id));
    server.acquire_lock(Role::Editor.into(), &mut locks, Scope::shape(text_key), "alice", 0).expect("text lock");
    // ToShapes acts on a diagram group, so put the diagram back with an undo first.
    server.undo(Role::Editor.into(), "alice").expect("back to the diagram");
    let undo = server.journal().last().cloned().expect("undo journaled");
    replica.apply_remote(undo).expect("the replica is back at the diagram");
    let to_shapes = ChangeSet::new("alice:502", server.version(), "alice", vec![Op::SmartArt { shape: group, change: SmartArtChange::ToShapes }]);
    server.submit_locked(Role::Editor.into(), &locks, to_shapes.clone(), 0).expect("the diagram becomes a plain group");
    replica.apply_remote(to_shapes).expect("the replica becomes shapes");
    assert_eq!(json_of(server.document()), json_of(replica.document()));
    let slide = &server.document().expect("document").slides[0];
    let plain = deckcraft_model::find_shape(&slide.shapes, deckcraft_model::ShapeId(group_id)).expect("group");
    assert!(plain.diagram.is_none() && !plain.children().is_empty(), "the group keeps its drawing and drops the outline");
    let after_shapes = json_of(server.document());
    server.undo(Role::Editor.into(), "alice").expect("undo to shapes");
    let undo = server.journal().last().cloned().expect("undo journaled");
    replica.apply_remote(undo).expect("the replica undoes to shapes");
    assert_eq!(json_of(server.document()), after_from_text, "the diagram outline is back");
    assert_ne!(json_of(server.document()), after_shapes);
}

#[test]
fn an_invalid_smartart_step_is_refused_without_moving_the_version() {
    let (document, shape) = seed_smartart();
    let mut server = session_from(&document);
    let baseline = json_of(server.document());
    let too_many: Vec<deckcraft_model::DiagramNode> = (0..=deckcraft_model::MAX_DIAGRAM_NODES)
        .map(|i| deckcraft_model::DiagramNode { text: format!("n{i}"), level: 0, ..Default::default() })
        .collect();
    let cases: Vec<Vec<Op>> = vec![
        vec![Op::SmartArt { shape, change: SmartArtChange::Layout { kind: "nonsense".into() } }],
        vec![Op::SmartArt { shape, change: SmartArtChange::Style { style: "nonsense".into() } }],
        vec![Op::SmartArt { shape, change: SmartArtChange::Colors { colors: "nonsense".into() } }],
        vec![Op::SmartArt { shape, change: SmartArtChange::RemoveNode { index: 99 } }],
        vec![Op::SmartArt { shape, change: SmartArtChange::Promote { index: 0 } }],
        vec![Op::SmartArt { shape, change: SmartArtChange::Picture { index: 99, media: None } }],
        vec![Op::SmartArt { shape, change: SmartArtChange::Picture { index: 0, media: Some(MediaId(987_654)) } }],
        vec![Op::SmartArt { shape, change: SmartArtChange::SetNodes { nodes: too_many } }],
        vec![Op::SmartArt { shape, change: SmartArtChange::FromText { kind: "list".into() } }],
        vec![Op::SmartArt { shape, change: SmartArtChange::FromText { kind: "nonsense".into() } }],
        vec![
            Op::SmartArt { shape, change: SmartArtChange::Layout { kind: "cycle".into() } },
            Op::SmartArt { shape: ShapeKey::new(shape.slide_id(), deckcraft_model::ShapeId(999_999)), change: SmartArtChange::ToShapes },
        ],
    ];
    for (index, ops) in cases.into_iter().enumerate() {
        let set = ChangeSet::new(format!("alice:{}", 550 + index), 0, "alice", ops);
        let refused = server.submit(Role::Editor.into(), set).expect_err("the invalid smartart step is refused");
        let expected = if index == 10 { RejectCode::Dead } else { RejectCode::Invalid };
        assert_eq!((refused.code, server.version()), (expected, 0), "case {index}: {refused:?}");
        assert_eq!(json_of(server.document()), baseline, "case {index} changes nothing");
    }

    // A SmartArt step on a deleted slide is dead.
    let slide = SlideKey(document.slides[0].id.0);
    server.submit(Role::Editor.into(), ChangeSet::new("alice:590", 0, "alice", vec![Op::SlideDelete { slide }])).expect("the slide is removed");
    let late = ChangeSet::new("alice:591", 1, "alice", vec![Op::SmartArt { shape, change: SmartArtChange::ToShapes }]);
    let refused = server.submit(Role::Editor.into(), late).expect_err("the diagram is gone");
    assert_eq!((refused.code, server.version()), (RejectCode::Dead, 1));
}

// --- A new picture's bytes in a live room: media by id and one PictureInsert step ---------------

/// The wire form names the media by id on the slide scope and carries no bytes.
#[test]
fn a_picture_insert_step_names_its_media_by_id_on_the_slide_scope() {
    let document = seed();
    let (slide, _) = first_slide(&document);
    let op = Op::PictureInsert {
        slide,
        media: MediaId(42),
        name: "photo.png".into(),
        content_type: "image/png".into(),
        descr: "A photo".into(),
        rect: [10.0, 20.0, 100.0, 80.0],
        crop: [0.1, 0.2, 0.0, 0.0],
    };
    let encoded = serde_json::to_value(&op).expect("json");
    assert_eq!(encoded["op"], "pictureInsert");
    assert_eq!(encoded["media"], 42);
    assert_eq!(encoded["content_type"], "image/png");
    let text = encoded.to_string();
    assert!(!text.contains("data") && !text.contains("bytes") && !text.contains("iVBOR"), "{text}");
    let decoded: Op = serde_json::from_value(encoded).expect("round trip");
    assert_eq!(decoded, op);
    assert_eq!(op.class(), Class::Structural, "the shape id is minted at the head");
    assert_eq!(op.scope(), Scope::slide(slide));

    // `descr` and `crop` default: a minimal step names the file and the box only.
    let minimal: Op = serde_json::from_value(json!({
        "op": "pictureInsert",
        "slide": slide,
        "media": 7,
        "name": "a.png",
        "content_type": "image/png",
        "rect": [0.0, 0.0, 10.0, 10.0],
    }))
    .expect("minimal decodes");
    assert!(matches!(minimal, Op::PictureInsert { media, descr, crop, .. } if media.0 == 7 && descr.is_empty() && crop == [0.0; 4]));
}

/// The step needs the slide lock, converges on every replica with the media entry by id, fills
/// the bytes from the store, survives journal replay and compaction, and undoes/redoes exactly.
#[test]
fn a_picture_step_requires_the_slide_lock_converges_and_fills_its_media_from_the_store() {
    let document = seed();
    let (slide, _) = first_slide(&document);
    let media = document.next_id + 10;
    let bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 9, 8, 7, 6, 5];
    let op = Op::PictureInsert {
        slide,
        media: MediaId(media),
        name: "new.png".into(),
        content_type: "image/png".into(),
        descr: "Fresh picture".into(),
        rect: [400.0, 200.0, 160.0, 120.0],
        crop: [0.25, 0.0, 0.0, 0.0],
    };
    let mut server = session_from(&document);
    let mut replica = session_from(&document);
    let mut locks = LockTable::new(10_000);
    let empty = LockTable::new(10_000);

    let set = ChangeSet::new("alice:pic-1", 0, "alice", vec![op.clone()]);
    let refused = server.submit_locked(Role::Editor.into(), &empty, set.clone(), 0).expect_err("a structural step needs the slide lock");
    assert_eq!((refused.code, server.version()), (RejectCode::Locked, 0));
    server.acquire_lock(Role::Editor.into(), &mut locks, Scope::slide(slide), "alice", 0).expect("slide lock");
    let stale = ChangeSet::new("alice:pic-stale", 5, "alice", vec![op.clone()]);
    assert_eq!(server.submit_locked(Role::Editor.into(), &locks, stale, 0).expect_err("stale").code, RejectCode::Stale);
    server.submit_locked(Role::Editor.into(), &locks, set.clone(), 0).expect("the picture step lands");
    replica.apply_remote(set).expect("the replica applies");
    assert_eq!(server.version(), 1);
    assert_eq!(json_of(server.document()), json_of(replica.document()), "both replicas hold the same document");

    let shared = server.document().expect("document");
    let item = shared.media.iter().find(|item| item.id == MediaId(media)).expect("the media entry is created by id");
    assert_eq!((item.name.as_str(), item.content_type.as_str()), ("new.png", "image/png"));
    assert!(item.data.is_empty(), "the change set carries the id, not the bytes");
    let picture = shared.slides[0].shapes.iter().find(|shape| shape.id == ShapeId(media + 1)).expect("the shape id follows the consumed media id");
    assert_eq!(picture.descr, "Fresh picture");
    match &picture.kind {
        ShapeKind::Picture { fill } => assert_eq!((fill.media, fill.crop), (MediaId(media), [0.25, 0.0, 0.0, 0.0])),
        other => panic!("not a picture: {other:?}"),
    }
    assert_eq!(picture.xfrm.expect("box").bounds().x0, 400.0);
    assert_eq!(server.document().expect("document").next_id, shared.next_id, "both counters agree");

    // The upload reaches the room's store by id: install fills the document on the room and the
    // replica, and the JSON stays identical (`data` is not in the model's JSON).
    assert!(server.install_media(media, bytes.clone()), "the room names the id");
    assert!(replica.install_media(media, bytes.clone()), "the replica names the id");
    let item = server.document().expect("document").media.iter().find(|item| item.id == MediaId(media)).expect("media");
    assert_eq!(item.data.as_slice(), bytes.as_slice());
    assert_eq!(json_of(server.document()), json_of(replica.document()));

    // A snapshot before compaction names the id while the base does not hold the entry yet: the
    // restore installs the store's payload after the journal step creates it.
    let image = server.snapshot();
    assert!(image.media.contains(&media), "the image names the new media id: {:?}", image.media);
    let restored = image.restore_with([(media, bytes.clone())]).expect("journal replay with the store's payload");
    let item = restored.document().expect("document").media.iter().find(|item| item.id == MediaId(media)).expect("media");
    assert_eq!(item.data.as_slice(), bytes.as_slice(), "the payload waits for the journal step that names it");
    assert_eq!(json_of(restored.document()), json_of(server.document()));

    // Undo removes the picture, keeping the media inventory entry by id; redo puts it back.
    server.undo(Role::Editor.into(), "alice").expect("undo the picture");
    let undo = server.journal().last().cloned().expect("undo journaled");
    replica.apply_remote(undo).expect("the replica undoes");
    assert_eq!(json_of(server.document()), json_of(replica.document()));
    assert!(!server.document().expect("document").slides[0].shapes.iter().any(|shape| shape.id == ShapeId(media + 1)));
    assert!(server.document().expect("document").media.iter().any(|item| item.id == MediaId(media)), "the media entry stays for redo");
    server.redo(Role::Editor.into(), "alice").expect("redo the picture");
    let redo = server.journal().last().cloned().expect("redo journaled");
    replica.apply_remote(redo).expect("the replica redoes");
    assert_eq!(json_of(server.document()), json_of(replica.document()));
    let item = server.document().expect("document").media.iter().find(|item| item.id == MediaId(media)).expect("media");
    assert_eq!(item.data.as_slice(), bytes.as_slice(), "redo restores the shape and the held payload stays");
    assert!(server.document().expect("document").slides[0].shapes.iter().any(|shape| shape.id == ShapeId(media + 1)));

    // A peer's later edit of the same picture shape makes the undo a crossing conflict.
    let picture_key = ShapeKey::new(slide.id(), ShapeId(media + 1));
    let peer =
        ChangeSet::new("bob:pic-geo", server.version(), "bob", vec![Op::ShapeGeometry { shape: picture_key, rect: [420.0, 210.0, 160.0, 120.0] }]);
    server.submit(Role::Editor.into(), peer.clone()).expect("the peer moves the picture");
    replica.apply_remote(peer).expect("the replica applies");
    let version = server.version();
    let refused = server.undo(Role::Editor.into(), "alice").expect_err("the peer's move crosses the undo");
    assert_eq!((refused.code, server.version()), (RejectCode::UndoConflict, version));

    // Compaction folds the step into the base; the image plus the store restores the bytes too.
    server.compact().expect("compact");
    let compacted = server.snapshot();
    assert!(compacted.media.contains(&media));
    let restored = compacted.restore_with([(media, bytes.clone())]).expect("compacted restore");
    let item = restored.document().expect("document").media.iter().find(|item| item.id == MediaId(media)).expect("media");
    assert_eq!(item.data.as_slice(), bytes.as_slice());
    assert_eq!(json_of(restored.document()), json_of(server.document()));
}

/// Bad media metadata and a deleted slide are refused without moving the version.
#[test]
fn an_invalid_picture_step_is_refused_without_moving_the_version() {
    let document = seed();
    let (slide, _) = first_slide(&document);
    let mut server = session_from(&document);
    let mut locks = LockTable::new(10_000);
    server.acquire_lock(Role::Editor.into(), &mut locks, Scope::slide(slide), "alice", 0).expect("slide lock");
    let baseline = json_of(server.document());
    let good = |media, name: &str, content_type: &str| Op::PictureInsert {
        slide,
        media: MediaId(media),
        name: name.into(),
        content_type: content_type.into(),
        descr: String::new(),
        rect: [10.0, 10.0, 100.0, 80.0],
        crop: [0.0; 4],
    };
    let cases = vec![vec![good(0, "a.png", "image/png")], vec![good(50, "", "image/png")], vec![good(50, "a.bin", "application/octet-stream")]];
    for (index, ops) in cases.into_iter().enumerate() {
        let set = ChangeSet::new(format!("alice:bad-pic-{index}"), 0, "alice", ops);
        let refused = server.submit_locked(Role::Editor.into(), &locks, set, 0).expect_err("the illegal picture step is refused");
        assert_eq!(refused.code, RejectCode::Invalid, "case {index}");
        assert_eq!(server.version(), 0, "case {index} moves no version");
        assert_eq!(json_of(server.document()), baseline, "case {index} changes nothing");
    }

    // A step on a deleted slide is dead.
    server.submit(Role::Editor.into(), ChangeSet::new("bob:drop-slide", 0, "bob", vec![Op::SlideDelete { slide }])).expect("the slide is removed");
    let late = ChangeSet::new("alice:late-pic", 1, "alice", vec![good(77, "late.png", "image/png")]);
    let refused = server.submit_locked(Role::Editor.into(), &locks, late, 0).expect_err("the slide is gone");
    assert_eq!((refused.code, server.version()), (RejectCode::Dead, 1));
}
