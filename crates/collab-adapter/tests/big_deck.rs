//! TASK §8's large deck: a room over 126 slides that carry groups, stacking order and media.
//!
//! The cases run headless against `deckcraft-engine`, like `conformance.rs`, and are about the
//! document, the version and the cost of the room's three expensive paths:
//!
//! - a newcomer joins from a snapshot (the host's welcome frame), carrying the journal and the
//!   accepted set ids while the media payloads travel by id from the room's store;
//! - ten-plus accepted edits then a long per-actor undo — the undo is a new ordered set, so the
//!   history is as long as the journal;
//! - two clients author structure (slide insert, move, delete) and text against the same base at
//!   the same time, and both replicas converge on the room's order.
//!
//! Grouping and stacking order are **document content** here, not operations: the adapter's
//! vocabulary deliberately does not model a group or a z-order step yet (`docs/collab/adapters.md`,
//! "Deliberately not here"), so the deck carries both through join, apply and undo unchanged and
//! the cases assert that. Render order and group membership are compared as the model holds them.
//!
//! Every measured number is printed with `eprintln!`; the bounds only catch a pathological
//! regression (a replay or an undo that stops being linear in the deck).

use std::sync::{Arc, OnceLock};
use std::time::Instant;

use deckcraft_collab_adapter::{ChangeSet, Host, HostFrame, LockTable, Op, RejectCode, Role, Session, ShapeKey, SlideKey, Snapshot};
use deckcraft_engine::Session as Engine;
use deckcraft_model::{MediaId, MediaItem, Presentation, ShapeKind, find_shape};
use serde_json::{Value, json};

/// One deck for the whole test binary: building 126 slides through the engine is the most
/// expensive fixture in the suite, and every case only reads it.
const SLIDES: usize = 126;
/// The generation is the fixture's own: one picture per ten slides and a dozen external media
/// references, so the image carries payloads and links of both kinds.
const LINKED_MEDIA: usize = 12;

/// A valid 1×1 PNG (the classic transparent pixel); the engine decodes it to place the picture.
const PNG_BASE64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

const JOIN_BUDGET_MS: u128 = 30_000;
const STEP_BUDGET_MS: u128 = 5_000;

fn big_deck() -> Presentation {
    static DECK: OnceLock<Presentation> = OnceLock::new();
    DECK.get_or_init(build_deck).clone()
}

/// 126 blank slides; every slide a body shape, every tenth a group of two shapes plus a third
/// shape moved to the back of the stack, every tenth-offset slide a picture. A dozen link-only
/// media items join the package, so the deck has media references without walking bytes in a
/// change set.
fn build_deck() -> Presentation {
    let mut engine = Engine::with_new();
    let title = engine.doc().expect("doc").doc.slides[0].id;
    for _ in 0..SLIDES {
        engine.execute("slide.new", &json!({"layout": "blank", "at": 1})).expect("a blank slide");
    }
    engine.execute("slide.delete", &json!({"ids": [title.0]})).expect("drop the title slide");
    for index in 0..SLIDES {
        engine.execute("slide.go", &json!({"index": index})).expect("select the slide");
        engine
            .execute(
                "shape.insert",
                &json!({
                    "preset": "rect",
                    "rect": [60.0, 60.0, 420.0, 80.0],
                    "text": format!("Slide {}", index + 1),
                }),
            )
            .expect("a body shape");
        if index % 10 == 1 {
            add_group_and_back_shape(&mut engine);
        }
        if index % 10 == 2 {
            engine
                .execute(
                    "insert.picture",
                    &json!({
                        "data": PNG_BASE64,
                        "name": format!("picture-{index}.png"),
                        "rect": [520.0, 60.0, 120.0, 120.0],
                    }),
                )
                .expect("a picture");
        }
    }
    let mut document = engine.doc().expect("doc").doc.as_ref().clone();
    add_linked_media(&mut document);
    document
}

/// Two shapes grouped, then a third sent to the back: the group and the stacking order the room
/// must carry through a join and an undo untouched.
fn add_group_and_back_shape(engine: &mut Engine) {
    let first = engine
        .execute(
            "shape.insert",
            &json!({
                "preset": "rect", "rect": [520.0, 60.0, 100.0, 100.0], "text": "Group A",
            }),
        )
        .expect("group member")["id"]
        .as_u64()
        .expect("id");
    let second = engine
        .execute(
            "shape.insert",
            &json!({
                "preset": "ellipse", "rect": [640.0, 60.0, 100.0, 100.0], "text": "Group B",
            }),
        )
        .expect("group member")["id"]
        .as_u64()
        .expect("id");
    engine.execute("arrange.group", &json!({"ids": [first, second]})).expect("the group");
    let back = engine
        .execute(
            "shape.insert",
            &json!({
                "preset": "rect", "rect": [760.0, 60.0, 100.0, 100.0],
            }),
        )
        .expect("back shape")["id"]
        .as_u64()
        .expect("id");
    engine.execute("arrange.reorder", &json!({"id": back, "index": 0})).expect("send to back");
}

/// Link-only media: the bytes stay with the media host, the package keeps the reference. The room
/// must carry both the link and the (empty) payload slot through a snapshot.
fn add_linked_media(document: &mut Presentation) {
    for index in 0..LINKED_MEDIA {
        let id = MediaId(document.alloc_id().expect("an id for linked media"));
        document.media.push(MediaItem {
            id,
            name: format!("clip-{index}.mp4"),
            content_type: "video/mp4".into(),
            data: Arc::new(Vec::new()),
            link: Some(format!("https://media.example.invalid/clip-{index}.mp4")),
        });
    }
}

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

/// The host's answer to a join: a welcome carrying the head, the presence handoff and a snapshot
/// the newcomer replays. The host is opened from the room's own image, so the frame is the real
/// join payload — journal and ids; media payloads travel by id from the room's store.
fn welcome_of(session: &Session) -> HostFrame {
    let host = Host::from_snapshot(session.snapshot(), LockTable::new(30)).expect("the room image opens");
    host.welcome()
}

fn body_key(document: &Presentation, index: usize) -> ShapeKey {
    let slide = &document.slides[index];
    let shape = slide.shapes.iter().find(|shape| !matches!(shape.kind, ShapeKind::Group { .. })).expect("a body shape");
    ShapeKey::new(slide.id, shape.id)
}

fn group_child_key(document: &Presentation, index: usize) -> ShapeKey {
    let slide = &document.slides[index];
    for shape in &slide.shapes {
        if let ShapeKind::Group { children, .. } = &shape.kind
            && let Some(child) = children.first()
        {
            return ShapeKey::new(slide.id, child.id);
        }
    }
    panic!("slide {index} has no group");
}

fn text_of(document: &Presentation, key: ShapeKey) -> String {
    let slide = document.slides.iter().find(|slide| slide.id.0 == key.slide).expect("slide");
    let shape = find_shape(&slide.shapes, deckcraft_model::ShapeId(key.shape)).expect("shape");
    shape.text.as_ref().map(deckcraft_model::TextBody::text).unwrap_or_default()
}

fn json_of(document: Option<&Presentation>) -> Value {
    serde_json::to_value(document.expect("document")).expect("serialise")
}

fn slide_json(document: &Presentation, id: u32) -> Value {
    let slide = document.slides.iter().find(|slide| slide.id.0 == id).expect("slide");
    serde_json::to_value(slide).expect("serialise")
}

fn media_links(document: &Presentation) -> Vec<(u32, Option<String>)> {
    let mut links: Vec<(u32, Option<String>)> = document.media.iter().map(|item| (item.id.0, item.link.clone())).collect();
    links.sort();
    links
}

fn rss_kb() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
        let pages: u64 = statm.split_whitespace().next()?.parse().ok()?;
        Some(pages * 4)
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// Apply the room's journal to every replica, in the room's order. A set the replica authored
/// optimistically comes back as a replay; the peer's set is applied from its authoring base.
fn fanout(room: &Session, replicas: &mut [&mut Session]) {
    for set in room.journal() {
        for replica in replicas.iter_mut() {
            let session: &mut Session = replica;
            session.apply_remote(set.clone()).expect("the replica applies the accepted set");
        }
    }
}

#[test]
fn a_big_deck_joins_from_a_snapshot_with_its_media_and_history() {
    let document = big_deck();
    let mut room = session_from(&document);
    let keys: Vec<ShapeKey> = (0..14).map(|index| body_key(&document, index % 12)).collect();
    for (index, key) in keys.iter().enumerate() {
        let set =
            ChangeSet::new(format!("alice:{index}"), room.version(), "alice", vec![Op::TextInsert { shape: *key, at: 0, text: format!("{index}") }]);
        room.submit(Role::Editor.into(), set).expect("a typed character");
    }
    assert_eq!(room.version(), 14, "fourteen accepted sets");

    let room_bytes = room.snapshot().encode().expect("the room image encodes").len();
    let rss_before = rss_kb();
    let started = Instant::now();
    let welcome = welcome_of(&room);
    let bytes = welcome.encode().expect("the welcome frame encodes");
    let frame = HostFrame::decode(&bytes).expect("the welcome frame decodes");
    let HostFrame::Welcome { version: joined_version, snapshot, .. } = frame else { panic!("a join is answered with a welcome") };
    // The image names the payloads; the bytes are the room's store, not the welcome.
    let stored: Vec<(u32, Vec<u8>)> =
        document.media.iter().filter(|item| !item.data.is_empty()).map(|item| (item.id.0, (*item.data).clone())).collect();
    assert!(!stored.is_empty(), "the fixture embeds a picture");
    assert_eq!(snapshot.media.len(), stored.len(), "the image names every embedded payload");
    assert!(stored.iter().all(|(id, _)| snapshot.media.contains(id)), "the image names the ids, not the bytes: {:?}", snapshot.media);
    let photo = &stored[0].1;
    assert!(!bytes.windows(photo.len()).any(|window| window == photo.as_slice()), "the payload bytes are not in the join frame");
    let joined = snapshot.restore_with(stored.clone()).expect("the image replays with the store's payloads");
    let join_ms = started.elapsed().as_millis();
    let rss_after = rss_kb();

    assert_eq!(joined_version, room.version(), "the welcome names the room's head");
    assert_eq!(json_of(joined.document()), json_of(room.document()), "the newcomer holds the room's document");
    assert_eq!(media_links(joined.document().expect("document")), media_links(&document), "every media link survives the join");
    assert_eq!(joined.journal().len(), 14, "the snapshot carries the journal");
    assert_eq!(joined.version(), 14);
    assert!(bytes.len() < 16 * 1024 * 1024, "the join frame stays small: {} bytes", bytes.len());
    assert!(join_ms < JOIN_BUDGET_MS, "the join takes {join_ms} ms");
    eprintln!(
        "big deck join: {} bytes over the wire, {join_ms} ms, room image {room_bytes} bytes, rss {} -> {} kB",
        bytes.len(),
        rss_before.map_or_else(|| "?".into(), |kb| kb.to_string()),
        rss_after.map_or_else(|| "?".into(), |kb| kb.to_string()),
    );

    // A media payload is restored from the store once — no change set carries it, and the image
    // only names it; the replay puts it back into the model whose JSON skips `MediaItem.data`.
    let embedded = joined.document().expect("document").media.iter().filter(|item| !item.data.is_empty()).count();
    assert_eq!(embedded, 1, "the ten pictures share one deduplicated payload");
}

#[test]
fn a_long_history_undoes_to_the_original_deck_after_a_join() {
    let document = big_deck();
    let mut room = session_from(&document);
    let first = body_key(&document, 0);
    let notes = SlideKey(document.slides[0].id.0);
    for index in 0..12 {
        let typed = char::from(b'a' + u8::try_from(index).expect("a small index")).to_string();
        let set = ChangeSet::new(format!("alice:{index}"), room.version(), "alice", vec![Op::TextInsert { shape: first, at: 0, text: typed }]);
        room.submit(Role::Editor.into(), set).expect("a typed character");
    }
    room.submit(
        Role::Editor.into(),
        ChangeSet::new("alice:notes", room.version(), "alice", vec![Op::Notes { slide: notes, text: "long history".into() }]),
    )
    .expect("notes");
    room.submit(
        Role::Editor.into(),
        ChangeSet::new("alice:geometry", room.version(), "alice", vec![Op::ShapeGeometry { shape: first, rect: [90.0, 90.0, 360.0, 80.0] }]),
    )
    .expect("a resize");
    assert_eq!(room.version(), 14);
    let typed = text_of(room.document().expect("document"), first);
    assert_eq!(typed.chars().count(), "Slide 1".chars().count() + 12, "twelve characters typed into a long history");

    // The snapshot is taken while the history is long; a newcomer must undo the same step.
    let snapshot: Snapshot = room.snapshot();
    let mut restored = snapshot.restore().expect("the journal replays");
    let started = Instant::now();
    restored.undo(Role::Editor.into(), "alice").expect("the restored history undoes the resize");
    let restored_ms = started.elapsed().as_millis();
    room.undo(Role::Editor.into(), "alice").expect("the live room undoes the resize");
    assert_eq!(json_of(restored.document()), json_of(room.document()), "the rebuilt history undoes the same step");

    let started = Instant::now();
    for _ in 0..13 {
        room.undo(Role::Editor.into(), "alice").expect("an older step comes back");
    }
    let undo_ms = started.elapsed().as_millis();
    assert_eq!(json_of(room.document()), json_of(Some(&document)), "fourteen undos return the original deck");
    assert_eq!(room.version(), 28, "an undo is a set of its own");

    room.redo(Role::Editor.into(), "alice").expect("redo one step");
    room.redo(Role::Editor.into(), "alice").expect("redo another");
    let redone = text_of(room.document().expect("document"), first);
    assert!(redone.ends_with('1'), "the typed characters come back in order: {redone}");
    assert!(undo_ms < 2 * STEP_BUDGET_MS && restored_ms < STEP_BUDGET_MS, "undo stays linear: {undo_ms} ms, restored {restored_ms} ms");
    eprintln!("big deck undo: 14 undos {undo_ms} ms, rebuilt-history undo {restored_ms} ms, rss {:?} kB", rss_kb());
}

#[test]
fn two_clients_edit_structure_and_text_and_converge() {
    let document = big_deck();
    let ids: Vec<u32> = document.slides.iter().map(|slide| slide.id.0).collect();
    let mut room = session_from(&document);
    let mut alice = session_from(&document);
    let mut bob = session_from(&document);
    let body3 = body_key(&document, 3);
    let body0 = body_key(&document, 0);
    let grouped = group_child_key(&document, 11);
    let started = Instant::now();

    // Round one: both author against version 0 before either set is accepted. Alice reshapes the
    // slide list; Bob types in a body and in a grouped shape's body.
    let alice_round = ChangeSet::new(
        "alice:1",
        0,
        "alice",
        vec![Op::SlideInsert { layout: "blank".into(), at: 5 }, Op::SlideMove { slide: SlideKey(ids[10]), to: 40 }],
    );
    let bob_round = ChangeSet::new(
        "bob:1",
        0,
        "bob",
        vec![Op::TextInsert { shape: body3, at: 0, text: "Bob ".into() }, Op::TextInsert { shape: grouped, at: 0, text: "Bob ".into() }],
    );
    // Both are authored against the same base; the room orders them, and a structural set must be
    // applied on the base it names, so the replicas take the accepted sets in the room's order.
    room.submit(Role::Editor.into(), alice_round).expect("the room takes the structural set");
    room.submit(Role::Editor.into(), bob_round).expect("the room takes the text set");
    fanout(&room, &mut [&mut alice, &mut bob]);
    assert_eq!(json_of(alice.document()), json_of(room.document()));
    assert_eq!(json_of(bob.document()), json_of(room.document()));

    // Round two: Alice deletes a slide while Bob types in its body. Both are authored at the same
    // head; the room applies the delete first, so Bob's text meets a tombstone and is refused —
    // and his typed copy comes back (RFC-0020 guarantee 1) instead of silently vanishing.
    let head = room.version();
    let alice_delete = ChangeSet::new("alice:2", head, "alice", vec![Op::SlideDelete { slide: SlideKey(ids[50]) }]);
    let bob_late = ChangeSet::new("bob:2", head, "bob", vec![Op::TextInsert { shape: body_key(&document, 50), at: 0, text: "late".into() }]);
    room.submit(Role::Editor.into(), alice_delete).expect("the delete lands");
    fanout(&room, &mut [&mut alice, &mut bob]);
    let refused = room.submit(Role::Editor.into(), bob_late).expect_err("the slide is gone");
    assert_eq!(refused.code, RejectCode::Dead, "a tombstone answers Dead");
    assert!(refused.recovered.is_some(), "the refused text comes back to its author");
    assert_eq!(room.version(), head + 1, "a refused set moves no version");

    // Round three: both type at offset zero of the same body against the same head. The shared
    // sequence orders the two inserts; both replicas reach the same string. A replica applies the
    // journal in the room's order (the app keeps the locally typed copy in front of the user and
    // adopts the room's document when the answer arrives), so the fan-out is the whole path.
    let head = room.version();
    let alice_text = ChangeSet::new("alice:3", head, "alice", vec![Op::TextInsert { shape: body0, at: 0, text: "A".into() }]);
    let bob_text = ChangeSet::new("bob:3", head, "bob", vec![Op::TextInsert { shape: body0, at: 0, text: "B".into() }]);
    room.submit(Role::Editor.into(), alice_text).expect("alice's character lands");
    room.submit(Role::Editor.into(), bob_text).expect("bob's character lands");
    fanout(&room, &mut [&mut alice, &mut bob]);
    let total_ms = started.elapsed().as_millis();

    let converged = room.document().expect("document");
    assert_eq!(json_of(alice.document()), json_of(Some(converged)), "alice converges on the room");
    assert_eq!(json_of(bob.document()), json_of(Some(converged)), "bob converges on the room");
    let same_body = text_of(converged, body0);
    assert!(same_body.contains('A') && same_body.contains('B'), "both same-caret inserts survive: {same_body}");
    assert_eq!(same_body.chars().count(), text_of(&document, body0).chars().count() + 2);
    assert!(text_of(converged, body3).starts_with("Bob "), "bob's text is in place");
    assert!(text_of(converged, grouped).starts_with("Bob "), "text inside a group is in place");
    assert!(!converged.slides.iter().any(|slide| slide.id.0 == ids[50]), "the deleted slide is gone");
    assert_ne!(converged.slides.iter().position(|slide| slide.id.0 == ids[10]), Some(10), "the moved slide left its old index");

    // The grouped slide and the stacking order that no operation touched are byte-identical to
    // the deck the room opened: the vocabulary carries groups and z-order as content.
    assert_eq!(slide_json(converged, ids[1]), slide_json(&document, ids[1]), "group and stack survive");
    assert_eq!(slide_json(converged, ids[31]), slide_json(&document, ids[31]), "an untouched grouped slide is intact");
    assert_eq!(media_links(converged), media_links(&document), "the media package is unchanged by structure and text");
    assert!(total_ms < 6 * STEP_BUDGET_MS, "the six accepted rounds take {total_ms} ms");
    eprintln!("big deck two clients: six sets in {total_ms} ms, rss {:?} kB", rss_kb());
}
