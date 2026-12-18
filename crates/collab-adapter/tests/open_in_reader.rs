//! TASK §8's last case: a room's committed deck leaves the adapter as a `.pptx` a reader opens.
//!
//! Two clients author the same deck through the session seam (the path the application uses:
//! accepted change sets, then the room's document), the committed document is exported with
//! `deckcraft_pptx::export` into a temporary `.pptx`, and the file is checked twice:
//!
//! - `deckcraft_pptx::import` reads the same slide count and the clients' text back;
//! - with `CRAFT_SOFFICE=1`, headless LibreOffice converts the file to PDF (exit 0, non-empty
//!   PDF that starts with `%PDF`). The second check is opt-in because only the build host carries
//!   LibreOffice; `cargo xtask ci` without the variable still runs the first one.
//!
//! The conversion writes its user profile under the test's own temporary directory, so parallel
//! test binaries cannot contend for `~/.config/libreoffice`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use deckcraft_collab_adapter::{ChangeSet, Op, Role, Session, ShapeKey, SlideKey};
use deckcraft_engine::Session as Engine;
use deckcraft_model::{Presentation, TextBody};
use serde_json::json;

const SLIDES: usize = 3;

fn deck() -> Presentation {
    let mut engine = Engine::with_new();
    let title = engine.doc().expect("doc").doc.slides[0].id;
    for _ in 0..SLIDES {
        engine.execute("slide.new", &json!({"layout": "blank", "at": 1})).expect("a blank slide");
    }
    engine.execute("slide.delete", &json!({"ids": [title.0]})).expect("drop the title slide");
    for index in 0..SLIDES {
        engine.execute("slide.go", &json!({"index": index})).expect("select the slide");
        engine
            .execute("shape.insert", &json!({"preset": "rect", "rect": [80.0, 80.0, 520.0, 90.0], "text": format!("Slide {}", index + 1)}))
            .expect("a body shape");
    }
    engine.doc().expect("doc").doc.as_ref().clone()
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

/// The first body (non-group) shape of a slide: what a client types into.
fn body_key(document: &Presentation, index: usize) -> ShapeKey {
    let slide = &document.slides[index];
    let shape = slide.shapes.iter().find(|shape| shape.text.is_some()).expect("a body shape");
    ShapeKey::new(slide.id, shape.id)
}

/// Apply the room's accepted sets to every replica, in the room's order — the fan-out the
/// application performs when the room answers.
fn fanout(room: &Session, replicas: &mut [&mut Session]) {
    for set in room.journal() {
        for replica in replicas.iter_mut() {
            replica.apply_remote(set.clone()).expect("the replica applies the accepted set");
        }
    }
}

fn document_text(document: &Presentation) -> String {
    document.slides.iter().flat_map(|slide| &slide.shapes).filter_map(|shape| shape.text.as_ref()).map(TextBody::text).collect::<Vec<_>>().join("\n")
}

fn staging_dir() -> PathBuf {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|elapsed| elapsed.as_nanos()).unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("deckcraft-collab-reader-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a staging directory");
    dir
}

fn convert_to_pdf(pptx: &Path, dir: &Path) -> (PathBuf, u128) {
    let outdir = dir.join("pdf");
    std::fs::create_dir_all(&outdir).expect("an output directory");
    let profile = dir.join("lo-profile");
    let binary = std::env::var("CRAFT_SOFFICE_BIN").unwrap_or_else(|_| "soffice".into());
    let started = Instant::now();
    let output = Command::new(binary)
        .arg("--headless")
        .arg("--norestore")
        .arg(format!("-env:UserInstallation=file://{}", profile.display()))
        .arg("--convert-to")
        .arg("pdf")
        .arg("--outdir")
        .arg(&outdir)
        .arg(pptx)
        .output()
        .expect("soffice runs");
    let elapsed = started.elapsed().as_millis();
    assert!(
        output.status.success(),
        "soffice exits 0, got {}\nstdout: {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    let pdf = outdir.join(pptx.file_stem().expect("a file stem")).with_extension("pdf");
    (pdf, elapsed)
}

#[test]
fn a_room_of_two_clients_commits_a_pptx_a_reader_opens() {
    let document = deck();
    let ids: Vec<u32> = document.slides.iter().map(|slide| slide.id.0).collect();
    let mut room = session_from(&document);
    let mut alice = session_from(&document);
    let mut bob = session_from(&document);
    let body0 = body_key(&document, 0);
    let body2 = body_key(&document, 2);

    // Both clients author against the same base: Alice changes the slide list, Bob types in two
    // bodies. The room orders the two accepted sets; the replicas and the room agree.
    let alice_set = ChangeSet::new(
        "alice:1",
        0,
        "alice",
        vec![Op::SlideInsert { layout: "blank".into(), at: 2 }, Op::SlideMove { slide: SlideKey(ids[1]), to: 3 }],
    );
    let bob_set = ChangeSet::new(
        "bob:1",
        0,
        "bob",
        vec![Op::TextInsert { shape: body0, at: 0, text: "Hello from Bob. ".into() }, Op::TextInsert { shape: body2, at: 0, text: "Agenda".into() }],
    );
    room.submit(Role::Editor.into(), alice_set).expect("the structural set commits");
    room.submit(Role::Editor.into(), bob_set).expect("the text set commits");
    fanout(&room, &mut [&mut alice, &mut bob]);
    assert_eq!(room.version(), 2, "two accepted sets");
    assert_eq!(
        serde_json::to_value(alice.document()).expect("serialise"),
        serde_json::to_value(room.document()).expect("serialise"),
        "alice converges on the room"
    );
    assert_eq!(
        serde_json::to_value(bob.document()).expect("serialise"),
        serde_json::to_value(room.document()).expect("serialise"),
        "bob converges on the room"
    );

    let committed = room.document().expect("the room holds a document").clone();
    assert_eq!(committed.slides.len(), SLIDES + 1, "the inserted slide is in the committed deck");
    let bytes = deckcraft_pptx::export(&committed).expect("the committed deck exports");
    assert!(bytes.len() > 1024, "the package is not empty: {} bytes", bytes.len());
    assert_eq!(&bytes[..2], b"PK", "a pptx is an OPC zip");

    // The exported package reads back with the room's slide list and both clients' text: whatever
    // a reader does with the file, the deck it sees is the deck the room committed.
    let imported = deckcraft_pptx::import(&bytes).expect("the exported package imports");
    assert_eq!(imported.slides.len(), committed.slides.len(), "the reader sees the same slide count");
    for typed in ["Hello from Bob.", "Agenda"] {
        assert!(document_text(&imported).contains(typed), "the reader sees {typed:?}: {}", document_text(&imported));
    }

    let dir = staging_dir();
    let pptx = dir.join("committed-deck.pptx");
    std::fs::write(&pptx, &bytes).expect("the deck is written to disk");

    if std::env::var("CRAFT_SOFFICE").ok().as_deref() != Some("1") {
        eprintln!(
            "reader: {} slides, {} bytes written to {}; CRAFT_SOFFICE is not 1, LibreOffice conversion skipped",
            imported.slides.len(),
            bytes.len(),
            pptx.display()
        );
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }

    let (pdf, elapsed) = convert_to_pdf(&pptx, &dir);
    let metadata = std::fs::metadata(&pdf).expect("soffice writes a PDF beside the pptx");
    assert!(metadata.len() > 1024, "the PDF is not empty: {} bytes", metadata.len());
    let head = std::fs::read(&pdf).expect("the PDF is readable");
    assert!(head.starts_with(b"%PDF"), "the converted file is a PDF");
    eprintln!(
        "reader: {} slides, {} pptx bytes -> {} PDF bytes in {elapsed} ms ({})",
        imported.slides.len(),
        bytes.len(),
        metadata.len(),
        pdf.display()
    );
    let _ = std::fs::remove_dir_all(&dir);
}
