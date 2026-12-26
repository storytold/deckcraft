//! App-side Arrangement: move, group and ungroup over slide keys, applied as one ordered change
//! set on the authoritative room and on a replica. The wire vocabulary keeps the contract's names
//! from `craft-structure` (storytold/craft-libs#8547, pinned at `abb590bc0e`), and a move's
//! placement is resolved by that crate's `Tree`; the assertions are about the document shape —
//! the group tree, the topmost-member slot and the z-order — not about a transport message.

use deckcraft_collab_adapter::{Arrange, ChangeSet, Op, Place, RejectCode, Role, Session, ShapeKey, SlideKey, Snapshot, ZOrder};
use deckcraft_engine::Session as Engine;
use deckcraft_model::{Presentation, Shape, ShapeKind};
use serde_json::json;

fn engine_with(document: &Presentation) -> Engine {
    let mut engine = Engine::with_new();
    {
        let state = engine.doc_mut().expect("doc");
        state.doc = std::sync::Arc::new(document.clone());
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

/// One slide with three top-level shapes and a second slide with one text body, so a peer edit can
/// happen away from the slide an arrangement step touches.
fn deck() -> (Presentation, SlideKey, [ShapeKey; 3], SlideKey, ShapeKey) {
    let mut engine = Engine::with_new();
    let title = engine.doc().expect("doc").doc.slides[0].id;
    engine.execute("slide.new", &json!({"layout": "blank", "at": 1})).expect("blank slide");
    engine.execute("slide.delete", &json!({"ids": [title.0]})).expect("drop the title slide");
    for (index, preset) in ["rect", "ellipse", "rect"].iter().enumerate() {
        let x = 100 + 60 * index;
        engine.execute("shape.insert", &json!({"preset": preset, "rect": [x, 100, 50, 50]})).expect("a shape");
    }
    engine.execute("slide.new", &json!({"layout": "blank", "at": 1})).expect("second slide");
    engine.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 50, 50], "text": "peer"})).expect("the peer body");
    let document = engine.doc().expect("doc").doc.as_ref().clone();
    let slide = SlideKey(document.slides[0].id.0);
    let keys: Vec<ShapeKey> = document.slides[0].shapes.iter().map(|shape| ShapeKey { slide: slide.0, shape: shape.id.0 }).collect();
    let second = SlideKey(document.slides[1].id.0);
    let peer = ShapeKey { slide: second.0, shape: document.slides[1].shapes[0].id.0 };
    (document, slide, [keys[0], keys[1], keys[2]], second, peer)
}

fn shapes(document: &Presentation, slide: SlideKey) -> &Vec<Shape> {
    &document.slides.iter().find(|page| page.id.0 == slide.0).expect("slide").shapes
}

fn ids(shapes: &[Shape]) -> Vec<u32> {
    shapes.iter().map(|shape| shape.id.0).collect()
}

fn group_on(document: &Presentation, slide: SlideKey) -> ShapeKey {
    let group = shapes(document, slide).iter().find(|shape| shape.is_group()).expect("a group on the slide");
    ShapeKey { slide: slide.0, shape: group.id.0 }
}

fn json_of(document: Option<&Presentation>) -> serde_json::Value {
    serde_json::to_value(document.expect("document")).expect("serialise")
}

#[test]
fn a_group_is_one_node_substitution_and_a_replica_sees_the_nesting() {
    let (document, slide, [a, b, c], _, _) = deck();
    let mut server = session_from(&document);
    let mut replica = session_from(&document);
    let group = ChangeSet::new("alice:1", 0, "alice", vec![Op::Arrange { change: Arrange::Group { members: vec![a, b] } }]);
    server.submit(Role::Editor.into(), group.clone()).expect("the room groups");
    replica.apply_remote(group).expect("the replica groups");

    let group_key = group_on(server.document().expect("document"), slide);
    assert_eq!(
        ids(shapes(server.document().expect("document"), slide)),
        vec![group_key.shape, c.shape],
        "the group takes the topmost member's slot, below c"
    );
    let group_shape = &shapes(server.document().expect("document"), slide)[0];
    let ShapeKind::Group { children, .. } = &group_shape.kind else { panic!("the first shape is the group") };
    assert_eq!(ids(children), vec![a.shape, b.shape], "the members keep their paint order inside the group");
    let frame = group_shape.xfrm.expect("the group has a frame");
    assert_eq!((frame.x, frame.w), (100.0, 110.0), "the group frame is the members' union");
    assert_eq!(json_of(server.document()), json_of(replica.document()), "both replicas hold one tree");

    // Ungroup splices the children back into the group's slot; both replicas agree again.
    let ungroup = ChangeSet::new(
        "alice:2",
        1,
        "alice",
        vec![Op::Arrange { change: Arrange::Ungroup { group: group_on(server.document().expect("document"), slide) } }],
    );
    server.submit(Role::Editor.into(), ungroup.clone()).expect("the room ungroups");
    replica.apply_remote(ungroup).expect("the replica ungroups");
    assert_eq!(ids(shapes(server.document().expect("document"), slide)), vec![a.shape, b.shape, c.shape]);
    assert_eq!(json_of(server.document()), json_of(replica.document()));
}

#[test]
fn a_move_places_a_shape_with_edges_and_anchors_and_the_replica_follows() {
    let (document, slide, [a, b, c], _, _) = deck();
    let mut server = session_from(&document);
    let mut replica = session_from(&document);

    let steps = [
        (a, ZOrder::Front, [b.shape, c.shape, a.shape]),
        (c, ZOrder::Back, [c.shape, b.shape, a.shape]),
        (b, ZOrder::Before { shape: c }, [b.shape, c.shape, a.shape]),
        (a, ZOrder::After { shape: b }, [b.shape, a.shape, c.shape]),
        (c, ZOrder::Before { shape: a }, [b.shape, c.shape, a.shape]),
    ];
    for (version, (shape, order, expected)) in steps.into_iter().enumerate() {
        let set = ChangeSet::new(
            format!("alice:move-{version}"),
            version as u64,
            "alice",
            vec![Op::Arrange { change: Arrange::Move { shape, to: Place { parent: None, order } } }],
        );
        server.submit(Role::Editor.into(), set.clone()).expect("the room moves the shape");
        replica.apply_remote(set).expect("the replica moves it");
        assert_eq!(ids(shapes(server.document().expect("document"), slide)), expected, "step {version}");
        assert_eq!(json_of(server.document()), json_of(replica.document()), "step {version} converges");
    }
}

#[test]
fn a_group_takes_a_whole_placement_and_a_foreign_parent_is_refused() {
    let (document, slide, [a, b, c], _, _) = deck();
    let mut server = session_from(&document);
    server
        .submit(Role::Editor.into(), ChangeSet::new("alice:10", 0, "alice", vec![Op::Arrange { change: Arrange::Group { members: vec![a, b] } }]))
        .expect("a and b are grouped");
    let group_key = group_on(server.document().expect("document"), slide);

    // A child moves inside its own container: parent and z travel in one `Place`.
    server
        .submit(
            Role::Editor.into(),
            ChangeSet::new(
                "alice:11",
                1,
                "alice",
                vec![Op::Arrange { change: Arrange::Move { shape: a, to: Place { parent: Some(group_key), order: ZOrder::Front } } }],
            ),
        )
        .expect("a moves in front of b inside the group");
    let ShapeKind::Group { children, .. } = &shapes(server.document().expect("document"), slide)[0].kind else {
        panic!("the first shape is the group")
    };
    assert_eq!(ids(children), vec![b.shape, a.shape], "the child moved within its group");

    // The engine has no reparent command: a `parent` naming another container is refused, never
    // appended or guessed.
    let nested = ChangeSet::new(
        "alice:12",
        2,
        "alice",
        vec![Op::Arrange { change: Arrange::Move { shape: c, to: Place { parent: Some(group_key), order: ZOrder::Front } } }],
    );
    let refused = server.submit(Role::Editor.into(), nested).expect_err("a reparent is not guessed");
    assert_eq!(refused.code, RejectCode::Invalid);
    assert_eq!(server.version(), 2, "a refused step moves nothing");

    let escaped = ChangeSet::new(
        "alice:13",
        2,
        "alice",
        vec![Op::Arrange { change: Arrange::Move { shape: a, to: Place { parent: None, order: ZOrder::Front } } }],
    );
    let refused = server.submit(Role::Editor.into(), escaped).expect_err("a child cannot leave its group through a move");
    assert_eq!(refused.code, RejectCode::Invalid);
}

#[test]
fn undo_of_a_group_restores_it_and_a_peer_edit_elsewhere_survives() {
    let (document, slide, [a, b, c], _, peer) = deck();
    let mut server = session_from(&document);
    server
        .submit(Role::Editor.into(), ChangeSet::new("alice:20", 0, "alice", vec![Op::Arrange { change: Arrange::Group { members: vec![a, b] } }]))
        .expect("alice groups");
    let group_key = group_on(server.document().expect("document"), slide);

    server
        .submit(Role::Editor.into(), ChangeSet::new("bob:20", 1, "bob", vec![Op::TextSet { shape: peer, text: "bob's".into() }]))
        .expect("bob edits another slide");

    server.undo(Role::Editor.into(), "alice").expect("alice's group is taken back");
    assert_eq!(ids(shapes(server.document().expect("document"), slide)), vec![a.shape, b.shape, c.shape], "the slide image is back");
    let document = server.document().expect("document");
    let text = document.slides[1].shapes[0].text.as_ref().map(deckcraft_model::TextBody::text).unwrap_or_default();
    assert_eq!(text, "bob's", "bob's edit away from the slide is untouched");

    server.redo(Role::Editor.into(), "alice").expect("the group is replayed");
    assert_eq!(group_on(server.document().expect("document"), slide).shape, group_key.shape, "the same group id is restored from the image");
}

#[test]
fn a_peer_edit_on_the_same_slide_makes_the_group_undo_a_crossing_edit() {
    let (document, slide, [a, b, _], _, _) = deck();
    let mut server = session_from(&document);
    server
        .submit(Role::Editor.into(), ChangeSet::new("alice:30", 0, "alice", vec![Op::Arrange { change: Arrange::Group { members: vec![a, b] } }]))
        .expect("alice groups");

    // Bob retypes the group's own child: the slide tree is not the image alice's step produced.
    let inside = {
        let ShapeKind::Group { children, .. } = &shapes(server.document().expect("document"), slide)[0].kind else {
            panic!("the first shape is the group")
        };
        ShapeKey { slide: slide.0, shape: children[0].id.0 }
    };
    server
        .submit(Role::Editor.into(), ChangeSet::new("bob:30", 1, "bob", vec![Op::TextSet { shape: inside, text: "bob's".into() }]))
        .expect("bob edits the grouped child");
    let refused = server.undo(Role::Editor.into(), "alice").expect_err("undo would overwrite bob's edit");
    assert_eq!(refused.code, RejectCode::UndoConflict);
    assert!(shapes(server.document().expect("document"), slide).iter().any(|shape| shape.is_group()), "the group stays");
}

/// The order `craft_structure::Tree` (storytold/craft-libs#8547) gives the same wire move, built
/// from the document independently of the adapter's projection. Comparing the room's ids with
/// this is the conformance assertion: the engine's `arrange.reorder` and the contract's resolver
/// agree on the placement.
fn contract_order(document: &Presentation, slide: SlideKey, moved: ShapeKey, order: &ZOrder) -> Vec<u32> {
    use craft_structure::{ChangeSet as StructureChanges, Node, ObjectId, Place as StructurePlace, StructureOp, Tree, ZOrder as StructureOrder};
    let page = document.slides.iter().find(|page| page.id.0 == slide.0).expect("slide");
    let node = |key: ShapeKey| Node::Object(ObjectId::new(key.shape.to_string()));
    let mut tree = Tree::new(page.shapes.iter().map(|shape| Node::Object(ObjectId::new(shape.id.0.to_string()))).collect()).expect("tree");
    let to = StructurePlace {
        parent: None,
        order: match order {
            ZOrder::Back => StructureOrder::Back,
            ZOrder::Front => StructureOrder::Front,
            ZOrder::Before { shape } => StructureOrder::Before { shape: node(*shape) },
            ZOrder::After { shape } => StructureOrder::After { shape: node(*shape) },
        },
    };
    let set = StructureChanges { base: 0, ops: vec![StructureOp::Move { node: node(moved), to }] };
    tree.apply(&set).expect("the contract resolves");
    tree.root().iter().map(|node| node.key().parse::<u32>().expect("a shape id")).collect()
}

#[test]
fn a_move_lands_where_the_contract_tree_places_it() {
    let (document, slide, [a, b, c], _, _) = deck();
    let cases =
        [(b, ZOrder::Front), (a, ZOrder::Back), (c, ZOrder::Before { shape: a }), (a, ZOrder::After { shape: c }), (b, ZOrder::Before { shape: c })];
    for (version, (shape, order)) in cases.into_iter().enumerate() {
        let mut session = session_from(&document);
        let set = ChangeSet::new(
            format!("alice:contract-{version}"),
            0,
            "alice",
            vec![Op::Arrange { change: Arrange::Move { shape, to: Place { parent: None, order: order.clone() } } }],
        );
        session.submit(Role::Editor.into(), set).expect("the room moves the shape");
        assert_eq!(
            ids(shapes(session.document().expect("document"), slide)),
            contract_order(&document, slide, shape, &order),
            "case {version} matches craft-structure"
        );
    }
}

/// A dissolved group stays a tombstone across a join: the image is the only carrier, because a
/// compacted base holds no `Ungroup` for the replay to rebuild the id from (`craft-structure`
/// `c87184c6`, `Tree::with_retired`). The room and the joined replica refuse the stale container
/// with the same code, and live work on the slide still goes through.
#[test]
fn a_dissolved_group_is_refused_after_a_join_from_a_compacted_image() {
    let (document, slide, [a, b, c], _, _) = deck();
    let mut room = session_from(&document);
    room.submit(Role::Editor.into(), ChangeSet::new("alice:50", 0, "alice", vec![Op::Arrange { change: Arrange::Group { members: vec![a, b] } }]))
        .expect("alice groups");
    let dissolved = group_on(room.document().expect("document"), slide);
    room.submit(Role::Editor.into(), ChangeSet::new("alice:51", 1, "alice", vec![Op::Arrange { change: Arrange::Ungroup { group: dissolved } }]))
        .expect("alice ungroups");
    room.compact().expect("the room folds its journal");
    let retired: Vec<String> = room.retired().map(|group| group.as_str().to_string()).collect();
    assert_eq!(retired, vec![dissolved.shape.to_string()], "the room keeps the tombstone");

    // A join is the image: the compacted base has no ungroup op left, so the tombstone must ride in
    // the snapshot itself.
    let bytes = room.snapshot().encode().expect("encode");
    let claimed: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
    assert_eq!(claimed["retired"], json!([dissolved.shape.to_string()]), "the image names the dissolved id");
    let mut joined = Snapshot::decode(&bytes).expect("decode").restore().expect("the image replays");
    assert_eq!(joined.retired().map(|group| group.as_str().to_string()).collect::<Vec<_>>(), retired, "the join carries the same set");
    assert_eq!(json_of(joined.document()), json_of(room.document()), "the joined document is the room's");

    let stale = ChangeSet::new(
        "alice:52",
        2,
        "alice",
        vec![Op::Arrange { change: Arrange::Move { shape: c, to: Place { parent: Some(dissolved), order: ZOrder::Front } } }],
    );
    let refused_room = room.submit(Role::Editor.into(), stale.clone()).expect_err("the room refuses a dissolved container");
    let refused_join = joined.apply_remote(stale).expect_err("the joined replica refuses it too");
    assert_eq!(refused_room.code, RejectCode::Dead, "a tombstone answers Dead, not Invalid");
    assert_eq!(refused_join.code, refused_room.code, "room and join refuse identically");
    assert_eq!(refused_join.message, refused_room.message);
    assert_eq!(room.version(), 2, "a refused step moves nothing");

    let member = ChangeSet::new("alice:53", 2, "alice", vec![Op::Arrange { change: Arrange::Group { members: vec![dissolved, c] } }]);
    assert_eq!(joined.apply_remote(member).expect_err("a dissolved member is gone").code, RejectCode::Dead);

    // The tombstone does not block the live slide: a move to the root still resolves the same way
    // on both sides.
    let live = ChangeSet::new(
        "alice:54",
        2,
        "alice",
        vec![Op::Arrange { change: Arrange::Move { shape: c, to: Place { parent: None, order: ZOrder::Front } } }],
    );
    room.submit(Role::Editor.into(), live.clone()).expect("the room still moves");
    joined.apply_remote(live).expect("the join still moves");
    assert_eq!(json_of(joined.document()), json_of(room.document()), "and both still converge");
}

/// A group an undo brings back is live again: its tombstone is dropped, so a later move inside the
/// restored group resolves rather than tripping the contract's "a declared id cannot be retired".
#[test]
fn an_undone_ungroup_drops_the_tombstone_and_the_group_is_live_again() {
    let (document, slide, [a, b, _], _, _) = deck();
    let mut room = session_from(&document);
    room.submit(Role::Editor.into(), ChangeSet::new("alice:60", 0, "alice", vec![Op::Arrange { change: Arrange::Group { members: vec![a, b] } }]))
        .expect("alice groups");
    let group_key = group_on(room.document().expect("document"), slide);
    room.submit(Role::Editor.into(), ChangeSet::new("alice:61", 1, "alice", vec![Op::Arrange { change: Arrange::Ungroup { group: group_key } }]))
        .expect("alice ungroups");
    assert_eq!(room.retired().count(), 1, "the ungroup retires the id");

    room.undo(Role::Editor.into(), "alice").expect("the ungroup is taken back");
    assert_eq!(group_on(room.document().expect("document"), slide).shape, group_key.shape, "the same group id is restored");
    assert_eq!(room.retired().count(), 0, "a live group node drops its tombstone");

    room.submit(
        Role::Editor.into(),
        ChangeSet::new(
            "alice:62",
            3,
            "alice",
            vec![Op::Arrange { change: Arrange::Move { shape: a, to: Place { parent: Some(group_key), order: ZOrder::Front } } }],
        ),
    )
    .expect("a move inside the restored group resolves");
    let ShapeKind::Group { children, .. } = &shapes(room.document().expect("document"), slide)[0].kind else {
        panic!("the first shape is the group")
    };
    assert_eq!(ids(children), vec![b.shape, a.shape], "the child moved within the restored group");
}

#[test]
fn the_arrangement_vocabulary_round_trips_the_wire() {
    let shape = ShapeKey { slide: 7, shape: 9 };
    let anchor = ShapeKey { slide: 7, shape: 11 };
    let set = ChangeSet::new(
        "alice:40",
        3,
        "alice",
        vec![Op::Arrange { change: Arrange::Move { shape, to: Place { parent: None, order: ZOrder::After { shape: anchor } } } }],
    );
    let wire = serde_json::to_string(&set).expect("serialise");
    let back: ChangeSet = serde_json::from_str(&wire).expect("deserialise");
    assert_eq!(back, set, "the step crosses the wire unchanged");
    let value: serde_json::Value = serde_json::from_str(&wire).expect("json");
    assert_eq!(value["ops"][0]["op"], "arrange");
    assert_eq!(value["ops"][0]["change"]["change"], "move");
    assert_eq!(value["ops"][0]["change"]["to"]["order"]["anchor"], "after");
    assert_eq!(value["ops"][0]["change"]["to"]["order"]["shape"], json!({"slide": 7, "shape": 11}));
}
