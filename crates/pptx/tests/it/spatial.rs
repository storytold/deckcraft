//! The spatial canvas (#2352) has no `.pptx` equivalent: placements and settings travel as custom-data tags.

use std::sync::Arc;

use deckcraft_model::defaults;
use deckcraft_model::spatial::{PLACEMENT_TAG, Placement, SETTINGS_TAG, SpatialSettings};

fn deck() -> deckcraft_model::Presentation {
    let mut p = defaults::new_presentation(None);
    let second = Arc::new((*p.slides[0]).clone());
    let mut second = (*second).clone();
    second.id = deckcraft_model::SlideId(p.alloc_id().expect("id"));
    p.slides.push(Arc::new(second));
    p
}

#[test]
fn placements_and_settings_survive_save_and_reopen() {
    let mut p = deck();
    let placed = Placement { x: 480.0, y: -270.0, z: 20.0, scale: 3.0, rot_x: 15.0, rot_y: -30.0, rot_z: 45.0 };
    Arc::make_mut(&mut p.slides[1]).placement = Some(placed);
    let settings = SpatialSettings { perspective: 3.5, move_seconds: 0.8, easing: "linear".into() };
    p.spatial = Some(settings.clone());

    let back = deckcraft_pptx::import(&deckcraft_pptx::export(&p).expect("export")).expect("import");
    assert_eq!(back.slides[1].placement, Some(placed));
    assert_eq!(back.spatial, Some(settings));
    assert_eq!(back.slides[0].placement, None, "a slide that was not placed stays unplaced");
    for name in [PLACEMENT_TAG, SETTINGS_TAG] {
        assert!(
            !back.slides.iter().any(|s| s.tags.iter().any(|(n, _)| n == name)) && !back.tags.iter().any(|(n, _)| n == name),
            "{name} is read into the model, not left as a tag"
        );
    }
}

#[test]
fn a_deck_without_a_spatial_show_gains_no_tags() {
    let p = deck();
    let back = deckcraft_pptx::import(&deckcraft_pptx::export(&p).expect("export")).expect("import");
    assert!(back.spatial.is_none() && back.slides.iter().all(|s| s.placement.is_none()));
    assert_eq!(back.tags, p.tags);
}

#[test]
fn other_tags_and_an_unreadable_placement_tag_are_kept() {
    let mut p = deck();
    let slide = Arc::make_mut(&mut p.slides[0]);
    slide.tags.push(("vendor.thing".into(), "keep me".into()));
    slide.tags.push((PLACEMENT_TAG.into(), "not json".into()));
    let back = deckcraft_pptx::import(&deckcraft_pptx::export(&p).expect("export")).expect("import");
    assert_eq!(back.slides[0].placement, None, "an unreadable placement is no placement");
    assert!(back.slides[0].tags.contains(&("vendor.thing".to_string(), "keep me".to_string())));
    assert!(back.slides[0].tags.iter().any(|(n, v)| n == PLACEMENT_TAG && v == "not json"), "it stays for the round trip");
}
