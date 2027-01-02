//! A template inventory independent of the current editing view.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::{Result, Session};

pub(super) fn inventory(s: &mut Session, _p: &Value) -> Result<Value> {
    let doc = &s.doc()?.doc;
    let mut usage = BTreeMap::<_, Vec<_>>::new();
    for (index, slide) in doc.slides.iter().enumerate() {
        usage.entry(slide.layout).or_default().push(index);
    }
    let mut masters = Vec::new();
    for (index, master) in doc.masters.iter().enumerate() {
        let mut layouts = Vec::new();
        for (i, layout) in master.layouts.iter().enumerate() {
            let placeholders: Vec<_> = layout
                .shapes
                .iter()
                .filter_map(|sh| {
                    let ph = sh.ph.as_ref()?;
                    Some(json!({"id": sh.id, "kind": ph.kind.xml(), "idx": ph.idx}))
                })
                .collect();
            // The first match owns the slides, as in Presentation::layout, even for duplicate ids.
            let slides = usage.remove(&layout.id).unwrap_or_default();
            layouts.push(json!({"index": i, "id": layout.id, "name": layout.name, "kind": layout.kind.xml(),
                "placeholders": placeholders, "slides": slides}));
        }
        masters.push(json!({"index": index, "id": master.id, "name": master.name, "theme": master.theme.name, "layouts": layouts}));
    }
    let mut unresolved: Vec<_> = usage.into_values().flatten().collect();
    unresolved.sort_unstable();
    Ok(json!({"masters": masters, "unresolvedSlides": unresolved}))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use deckcraft_model::{LayoutId, MasterId, PhType, Placeholder, Shape, ShapeId, defaults};
    use serde_json::json;

    use crate::Session;

    #[test]
    fn layout_inventory_links_slides_by_id_without_changing_view() {
        let mut p = defaults::new_presentation(None);
        let mut second = (*p.masters[0]).clone();
        second.id = MasterId(p.alloc_id().unwrap());
        second.layouts.truncate(1);
        let layout = &mut second.layouts[0];
        layout.id = LayoutId(p.alloc_id().unwrap());
        layout.shapes = vec![Shape {
            id: ShapeId(p.alloc_id().unwrap()),
            ph: Some(Placeholder { kind: PhType::Picture, idx: 7, ..Default::default() }),
            ..Default::default()
        }];
        Arc::make_mut(&mut p.slides[0]).layout = layout.id;
        let layout_id = layout.id;
        p.masters.push(Arc::new(second));
        let mut s = Session::new();
        crate::cmd::file::add_opened(&mut s, "template.pptx", None, p);
        s.execute("view.slideMaster", &json!({"master": 0})).unwrap();
        let before = s.execute("document.inspect", &json!({})).unwrap();
        let result = s.execute("document.layouts", &json!({})).unwrap();
        let first = &result["masters"][0]["layouts"][0];
        let other = &result["masters"][1]["layouts"][0];
        assert_eq!(other["name"], first["name"]);
        assert_eq!(other["id"], json!(layout_id));
        assert_eq!(first["slides"], json!([]));
        assert_eq!(other["slides"], json!([0]));
        assert_eq!(other["placeholders"][0]["idx"], 7);
        assert_eq!(other["placeholders"][0]["kind"], "pic");
        assert_eq!(s.execute("document.inspect", &json!({})).unwrap(), before);
    }

    #[test]
    fn layout_inventory_assigns_a_shared_layout_id_only_to_the_first_master() {
        let mut s = Session::with_new();
        let p = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut second = (*p.masters[0]).clone();
        second.id = MasterId(p.alloc_id().unwrap());
        second.layouts.retain(|layout| layout.id == p.slides[0].layout);
        p.masters.push(Arc::new(second));

        let inventory = s.execute("document.layouts", &json!({})).unwrap();
        let masters = &inventory["masters"];
        assert_eq!(masters[0]["layouts"][0]["slides"], json!([0]));
        assert_eq!(masters[1]["layouts"][0]["slides"], json!([]));
    }

    #[test]
    fn layout_inventory_does_not_assign_a_missing_layout_to_the_first_master() {
        let mut s = Session::with_new();
        let p = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        Arc::make_mut(&mut p.slides[0]).layout = LayoutId(u32::MAX);
        let inventory = s.execute("document.layouts", &json!({})).unwrap();
        assert_eq!(inventory["unresolvedSlides"], json!([0]));
    }
}
