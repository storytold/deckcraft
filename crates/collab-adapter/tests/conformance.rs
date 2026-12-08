//! Conformance cases for the first adapter increment, ported from the branch's own suite
//! (`collab/pr16` `two_clients.rs`/`restarted_room.rs`): two clients converge, a restarted room
//! replays its journal, a stale structural step is refused, a viewer is refused and still
//! receives, and a commit `409` keeps the original.
//!
//! The cases run headless, without a socket, against `deckcraft-engine`; the assertions are about
//! the document and the version, not about a transport message.

use std::sync::Arc;

use deckcraft_collab_adapter::{ChangeSet, Class, CommitError, Op, Origin, PresenceKind, RejectCode, Role, Session, ShapeKey, SlideKey};
use deckcraft_engine::Session as Engine;
use deckcraft_model::Presentation;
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
fn the_seam_names_class_scope_and_origin() {
    let document = seed();
    let (slide, shape) = first_slide(&document);
    assert_eq!(Op::TextSet { shape, text: "x".into() }.class(), Class::Command);
    assert_eq!(Op::TextInsert { shape, at: 0, text: "x".into() }.class(), Class::Command, "typing needs no lock");
    assert_eq!(Op::TextDelete { shape, from: 0, to: 1 }.class(), Class::Command);
    assert_eq!(Op::SlideMove { slide, to: 1 }.class(), Class::Structural);
    assert_eq!(Op::SlideDelete { slide }.scope().as_str(), format!("slide:{}", slide.0));
    assert_eq!(Op::TextSet { shape, text: "x".into() }.scope().as_str(), format!("shape:{}.{}", shape.slide, shape.shape));
    let mut set = ChangeSet::new("a:1", 0, "alice", vec![Op::TextSet { shape, text: "x".into() }]);
    assert_eq!(set.origin, Origin::Edit);
    set.origin = Origin::Undo;
    assert!(!set.is_structural());
}
