//! Standalone EMF and WMF files inserted as pictures (#2392).

use std::io::{Cursor, Read};

use craft_metafile::write::{Op, emf, wmf};
use deckcraft_engine::Session;
use deckcraft_engine::cmd::base64_encode;
use deckcraft_geom::{KurboShape as _, Rect};
use deckcraft_model::{ShapeId, ShapeKind};
use serde_json::json;

/// Two solid rectangles, red at the top left and blue at the bottom right, on a 200 x 100 pt
/// picture.
fn two_rects() -> (Vec<Op>, Rect) {
    let fill = |r: Rect, rgb: [u8; 3]| Op::Fill { path: r.to_path(0.1), even_odd: false, rgb };
    (
        vec![fill(Rect::new(0.0, 0.0, 100.0, 50.0), [0xC7, 0x30, 0x40]), fill(Rect::new(100.0, 50.0, 200.0, 100.0), [0x20, 0x70, 0xD0])],
        Rect::new(0.0, 0.0, 200.0, 100.0),
    )
}

#[test]
fn standalone_emf_and_wmf_files_insert_as_pictures_and_save_as_metafile_parts() {
    let (ops, region) = two_rects();
    let emf = emf(&ops, region, "DeckCraft", "two rects").expect("EMF");
    let wmf = wmf(&ops, region).expect("WMF").bytes;
    for (name, bytes, ext) in [("source.emf", emf, "emf"), ("source.wmf", wmf, "wmf")] {
        let mut s = Session::with_new();
        let rect = [200.0, 120.0, 480.0, 270.0];
        let r = s.execute("insert.picture", &json!({"data": base64_encode(&bytes), "name": name, "rect": rect})).expect(name);
        let id = ShapeId(r["id"].as_u64().expect("id") as u32);
        let doc = &s.doc().expect("doc").doc;
        let sh = doc.slides.iter().flat_map(|sl| &sl.shapes).find(|sh| sh.id == id).expect("inserted shape");
        let ShapeKind::Picture { fill } = &sh.kind else { panic!("{name} is a picture: {:?}", sh.kind) };
        let x = sh.xfrm.expect("xfrm");
        assert_eq!([x.x, x.y, x.w, x.h], rect, "{name} sits at the requested bounds");
        assert_eq!(doc.media(fill.media).expect("media").data.as_slice(), bytes.as_slice(), "{name} is embedded as given");

        // Saved as a metafile part, and read back as the same picture.
        let pptx = deckcraft_pptx::export(doc).expect("export");
        let mut z = zip::ZipArchive::new(Cursor::new(&pptx)).expect("zip");
        let part = z.file_names().find(|n| n.starts_with("ppt/media/") && n.ends_with(&format!(".{ext}"))).map(str::to_string);
        let part = part.unwrap_or_else(|| panic!("{name} is saved as a .{ext} part: {:?}", z.file_names().collect::<Vec<_>>()));
        let mut saved = Vec::new();
        z.by_name(&part).expect("part").read_to_end(&mut saved).expect("read");
        assert_eq!(saved, bytes, "{part} holds the file's bytes");
        let back = deckcraft_pptx::import(&pptx).expect("import");
        let reopened = back
            .slides
            .iter()
            .flat_map(|sl| &sl.shapes)
            .find(|sh| matches!(&sh.kind, ShapeKind::Picture { fill } if back.media(fill.media).is_some_and(|m| *m.data == bytes)));
        let reopened = reopened.unwrap_or_else(|| panic!("{name} reopens as a picture"));
        let x = reopened.xfrm.expect("reopened xfrm");
        let near = |a: f64, b: f64| (a - b).abs() < 0.01;
        assert!(
            near(x.x, rect[0]) && near(x.y, rect[1]) && near(x.w, rect[2]) && near(x.h, rect[3]),
            "{name} reopens at the requested bounds: {:?}",
            [x.x, x.y, x.w, x.h]
        );
    }
}

#[test]
fn a_metafile_inserted_without_a_rect_takes_its_own_frame_size() {
    let (ops, region) = two_rects();
    let emf = emf(&ops, region, "DeckCraft", "two rects").expect("EMF");
    let wmf = wmf(&ops, region).expect("WMF").bytes;
    for (name, bytes) in [("source.emf", emf), ("source.wmf", wmf)] {
        let mut s = Session::with_new();
        let r = s.execute("insert.picture", &json!({"data": base64_encode(&bytes), "name": name})).expect(name);
        let id = ShapeId(r["id"].as_u64().expect("id") as u32);
        let doc = &s.doc().expect("doc").doc;
        let sh = doc.slides.iter().flat_map(|sl| &sl.shapes).find(|sh| sh.id == id).expect("inserted shape");
        let x = sh.xfrm.expect("xfrm");
        let aspect = x.w / x.h;
        assert!((aspect - 2.0).abs() < 0.05, "{name} keeps its 2:1 frame when inserted without a rect, got {aspect} from {}x{}", x.w, x.h);
        let near = |a: f64, b: f64| (a - b).abs() < 1.0;
        assert!(near(x.w, 200.0) && near(x.h, 100.0), "{name} takes the metafile's own 200x100 pt frame, got {}x{}", x.w, x.h);
    }
}

/// A plain WMF with no placeable header: a 200 x 100 rectangle in logical units.
fn plain_wmf() -> Vec<u8> {
    let mut bytes = vec![0u8; 18];
    bytes[..6].copy_from_slice(&[1, 0, 9, 0, 0, 3]);
    // RECTANGLE: size (7 words), function, then bottom, right, top, left.
    bytes.extend_from_slice(&7u32.to_le_bytes());
    bytes.extend_from_slice(&0x041Bu16.to_le_bytes());
    for v in [100i16, 200, 0, 0] {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    bytes
}

#[test]
fn a_plain_wmf_without_a_frame_keeps_the_fallback_size() {
    let bytes = plain_wmf();
    let mut s = Session::with_new();
    let r = s.execute("insert.picture", &json!({"data": base64_encode(&bytes), "name": "plain.wmf"})).expect("plain WMF");
    let id = ShapeId(r["id"].as_u64().expect("id") as u32);
    let doc = &s.doc().expect("doc").doc;
    let sh = doc.slides.iter().flat_map(|sl| &sl.shapes).find(|sh| sh.id == id).expect("inserted shape");
    let x = sh.xfrm.expect("xfrm");
    // Its 200 x 100 drawing is in logical units, not points, so it is not a natural size.
    let aspect = x.w / x.h;
    assert!((aspect - 4.0 / 3.0).abs() < 0.01, "plain WMF keeps the 4:3 fallback, got {aspect} from {}x{}", x.w, x.h);
    let near = |a: f64, b: f64| (a - b).abs() < 1.0;
    assert!(near(x.w, 288.0) && near(x.h, 216.0), "plain WMF keeps the 288x216 fallback, got {}x{}", x.w, x.h);
}

#[test]
fn a_photo_album_lays_out_a_metafile_with_its_own_aspect() {
    let (ops, region) = two_rects();
    let emf = emf(&ops, region, "DeckCraft", "two rects").expect("EMF");
    let wmf = wmf(&ops, region).expect("WMF").bytes;
    for (name, bytes) in [("wide.emf", emf), ("wide.wmf", wmf)] {
        let mut s = Session::with_new();
        let item = json!({"data": base64_encode(&bytes), "name": name});
        s.execute("insert.photoAlbum", &json!({"pictures": [item], "layout": "1"})).expect(name);
        let doc = &s.doc().expect("doc").doc;
        let sh = doc.slides.iter().flat_map(|sl| &sl.shapes).find(|sh| matches!(sh.kind, ShapeKind::Picture { .. })).expect("album picture");
        let x = sh.xfrm.expect("xfrm");
        let aspect = x.w / x.h;
        assert!((aspect - 2.0).abs() < 0.05, "{name} keeps its 2:1 frame in the album, got {aspect}");
    }
}

#[test]
fn a_wmf_whose_bytes_look_like_a_pict_keeps_its_wmf_aspect() {
    // `craft_metafile::size` checks a PICT header first; `parse` plays the WMF. Bytes 10..12
    // are the WMF bbox's right edge and the PICT v1 version marker; the PICT header's right
    // edge is the WMF bbox top (bytes 8..10), read big-endian there and little-endian here,
    // so it takes a value that is positive both ways.
    let (ops, region) = two_rects();
    let mut bytes = wmf(&ops, region).expect("WMF").bytes;
    bytes[8..10].copy_from_slice(&[0x02, 0x02]);
    bytes[10..12].copy_from_slice(&[0x11, 0x01]);
    let (right, bottom) = (i16::from_le_bytes([bytes[10], bytes[11]]), i16::from_le_bytes([bytes[12], bytes[13]]));
    let (left, top) = (i16::from_le_bytes([bytes[6], bytes[7]]), i16::from_le_bytes([bytes[8], bytes[9]]));
    let want = f64::from(right - left) / f64::from(bottom - top);
    assert!(craft_metafile::is_pict(&bytes), "the fixture must look like a PICT too");
    let pict = craft_metafile::size(&bytes).expect("the PICT header's size");
    assert!((f64::from(pict.0) / f64::from(pict.1) - want).abs() > 0.05, "the PICT header must not agree with the WMF frame");
    let mut s = Session::with_new();
    let item = json!({"data": base64_encode(&bytes), "name": "overlap.wmf"});
    s.execute("insert.photoAlbum", &json!({"pictures": [item], "layout": "1"})).expect("album");
    let doc = &s.doc().expect("doc").doc;
    let sh = doc.slides.iter().flat_map(|sl| &sl.shapes).find(|sh| matches!(sh.kind, ShapeKind::Picture { .. })).expect("album picture");
    let x = sh.xfrm.expect("xfrm");
    assert!((x.w / x.h - want).abs() < 0.05, "the WMF frame {want} wins, got {} from {}x{}", x.w / x.h, x.w, x.h);
}

#[test]
fn an_extreme_metafile_keeps_its_frame_aspect_in_the_album() {
    // 1000 x 10 pt: the raster is drawn at DEFAULT_SIDE, 1024 x 10, so its aspect would be off by
    // more than 2%. Guards the ruled-on frame-px semantics.
    let (ops, _) = two_rects();
    let emf = emf(&ops, Rect::new(0.0, 0.0, 1000.0, 10.0), "DeckCraft", "wide").expect("EMF");
    let mut s = Session::with_new();
    let item = json!({"data": base64_encode(&emf), "name": "wide.emf"});
    s.execute("insert.photoAlbum", &json!({"pictures": [item], "layout": "1"})).expect("album");
    let doc = &s.doc().expect("doc").doc;
    let sh = doc.slides.iter().flat_map(|sl| &sl.shapes).find(|sh| matches!(sh.kind, ShapeKind::Picture { .. })).expect("album picture");
    let x = sh.xfrm.expect("xfrm");
    assert!((x.w / x.h - 100.0).abs() < 1.0, "the frame aspect, got {} from {}x{}", x.w / x.h, x.w, x.h);
}
