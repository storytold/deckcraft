//! Laser traces are a private `p:extLst` extension and must be written inside the slide's
//! content, after `p:spTree`, without a second extension list.

use std::io::{Cursor, Read};

use deckcraft_model::{LaserSample, LaserTrace, Rgba, defaults};

fn part(bytes: &[u8], name: &str) -> String {
    let mut z = zip::ZipArchive::new(Cursor::new(bytes)).expect("zip");
    let mut f = z.by_name(name).expect("part");
    let mut s = String::new();
    f.read_to_string(&mut s).expect("read");
    s
}

#[test]
fn a_laser_trace_lands_after_the_shape_tree_in_one_ext_list() {
    let mut p = defaults::new_presentation(None);
    std::sync::Arc::make_mut(&mut p.slides[0]).laser =
        Some(LaserTrace { color: Rgba::rgb(10, 20, 30), points: vec![LaserSample { x: 1.5, y: -2.5, t_ms: 30 }] });
    let bytes = deckcraft_pptx::export(&p).expect("export");
    let xml = part(&bytes, "ppt/slides/slide1.xml");
    let tree = xml.find("</p:spTree>").expect("shape tree");
    let ext = xml.find("<p:extLst>").expect("extension list");
    assert!(ext > tree, "extLst follows spTree: {xml}");
    assert_eq!(xml.matches("<p:extLst>").count(), 1, "one extension list: {xml}");
    let csld = xml.find("</p:cSld>").expect("cSld close");
    assert!(ext < csld, "extLst stays inside cSld: {xml}");
    let reopened = deckcraft_pptx::import(&bytes).expect("reopen");
    let trace = reopened.slides[0].laser.clone().expect("laser read back");
    assert_eq!(trace.points[0].x, 1.5);
    assert_eq!(trace.color, Rgba::rgb(10, 20, 30));
}
