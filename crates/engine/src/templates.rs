//! Original starter presentations for File › New.
//!
//! Each deck is a few slides of our own text on one of our themes. Nothing here is copied from
//! another product's templates.

use std::sync::Arc;

use deckcraft_geom::Size;
use deckcraft_model::style::{ColorRef, Fill, PictureFill};
use deckcraft_model::text::TextBody;
use deckcraft_model::{Geom, LayoutId, Presentation, SchemeSlot, Shape, ShapeId, ShapeKind, Xfrm, defaults};
use serde_json::Value;

use crate::Result;
use crate::cmd::{bad, slide::find_layout};

/// One slide of a starter: a layout, a title, text for each non-title placeholder in order, and
/// optional speaker notes.
pub struct SlideSeed {
    pub layout: &'static str,
    pub title: &'static str,
    pub bodies: &'static [&'static str],
    pub notes: &'static str,
}

/// A starter deck shown in the template gallery.
pub struct Starter {
    pub name: &'static str,
    pub summary: &'static str,
    pub theme: &'static str,
    pub slides: &'static [SlideSeed],
}

const fn seed(layout: &'static str, title: &'static str, bodies: &'static [&'static str], notes: &'static str) -> SlideSeed {
    SlideSeed { layout, title, bodies, notes }
}

const STARTERS: &[Starter] = &[
    Starter {
        name: "Briefing",
        summary: "A weekly check-in: what changed, what's stuck, and who does the next thing",
        theme: "Harbor",
        slides: &[
            seed("title", "Weekly briefing", &["What changed, what's stuck, and what we do next"], "Open with what changed since last week."),
            seed(
                "titleAndContent",
                "This week's agenda",
                &["Shipped since last time\n\tOne concrete change\nStill open\n\tThe decision we need\nNext\n\tWho does it, and by when"],
                "",
            ),
            seed("sectionHeader", "Where we are", &["A short picture before the details"], ""),
            seed(
                "twoContent",
                "Done and next",
                &[
                    "Done\n\tThe change is in people's hands\n\tWe wrote down what we learned",
                    "Next\n\tPick the one risk to retire\n\tSay who owns it",
                ],
                "",
            ),
            seed("title", "See you next week", &["Bring one number and one question"], ""),
        ],
    },
    Starter {
        name: "Lesson",
        summary: "A short class that ends with the learner explaining the idea",
        theme: "Meadow",
        slides: &[
            seed("title", "How a lock works", &["A short lesson for people new to the idea"], ""),
            seed(
                "titleAndContent",
                "By the end",
                &["You can say what a lock protects\n\tAnd what it does not\nYou can sketch one in three steps"],
                "",
            ),
            seed("sectionHeader", "The idea", &["One metaphor, then the real thing"], ""),
            seed(
                "titleAndContent",
                "Three steps",
                &["Name the thing being shared\nDecide who may change it\nLeave it so the next person can tell"],
                "",
            ),
            seed("title", "Try it", &["Explain a lock to someone who has never seen one"], ""),
        ],
    },
    Starter {
        name: "Pitch",
        summary: "A ten-minute conversation about one promise, not a tour of features",
        theme: "Ember",
        slides: &[
            seed("title", "A quieter inbox", &["Ten minutes. One promise."], ""),
            seed(
                "titleAndContent",
                "The mess",
                &[
                    "People miss the one message that mattered\n\tIt arrived between newsletters\nThey spend the morning sorting\n\tAnd still feel behind",
                ],
                "",
            ),
            seed("sectionHeader", "A smaller promise", &["Show the one message. Hide the rest until asked."], ""),
            seed(
                "comparison",
                "Today and after",
                &[
                    "Today",
                    "The important note is buried\nFinding it takes a search",
                    "After",
                    "It sits at the top until you deal with it\nEverything else waits",
                ],
                "",
            ),
            seed("title", "The ask", &["Twenty people, two weeks, one question: did the right note surface?"], ""),
        ],
    },
    Starter {
        name: "Field Notes",
        summary: "What an outing set out to see, and what it actually found",
        theme: "Coral Reef",
        slides: &[
            seed("title", "Saturday on the ridge", &["What we went to see, and what we found"], ""),
            seed("titleAndContent", "Plan", &["Leave at dawn\n\tCold, clear, little wind\nWalk the west path\nBe back before dusk"], ""),
            seed("sectionHeader", "What we saw", &["Notes taken on the spot"], ""),
            seed(
                "twoContent",
                "Expected and found",
                &[
                    "Expected\n\tA clear view from the ridge\n\tThe creek on the map",
                    "Found\n\tLow cloud on the ridge\n\tThe creek, and a better pencil",
                ],
                "",
            ),
            seed("title", "Pack list for next time", &["Warmer gloves. A second pencil. The map that shows the creek."], ""),
        ],
    },
    Starter {
        name: "Quarterly",
        summary: "A report meant to be read aloud in half an hour",
        theme: "Paper",
        slides: &[
            seed("title", "Spring report", &["Read aloud in thirty minutes"], ""),
            seed(
                "titleAndContent",
                "Headlines",
                &["The waiting list got shorter\n\tBy the amount we promised\nTwo things slipped\n\tBoth have a new date"],
                "",
            ),
            seed("sectionHeader", "The numbers", &["Only the ones that change a decision"], ""),
            seed("titleAndContent", "What we will stop", &["The report nobody reads\nThe meeting that repeats the report"], ""),
            seed("title", "Questions we want", &["Where should the next quarter refuse work?"], ""),
        ],
    },
    Starter {
        name: "Evening Talk",
        summary: "A public talk the audience can check on the way home",
        theme: "Nocturne",
        slides: &[
            seed("title", "Lights out", &["A talk about how cities sleep"], ""),
            seed("titleAndContent", "Road map", &["Why the sky looks orange\nWhat a dark street is for\nOne change a block can make"], ""),
            seed("sectionHeader", "Look up", &["The part you can check on the way home"], ""),
            seed(
                "titleAndContent",
                "One change",
                &["Shield the lamp so light goes down\n\tNot into bedroom windows\nLeave a path you can still walk"],
                "",
            ),
            seed("title", "Walk home", &["Count the lamps you can see from your pillow"], ""),
        ],
    },
];

/// The starter gallery, in the order File › New shows it.
pub fn starters() -> &'static [Starter] {
    STARTERS
}

/// Starters whose name, summary, theme or a slide title contains `query` (empty matches all).
pub fn matching(query: &str) -> Vec<&'static Starter> {
    let q = query.trim().to_lowercase();
    let hit = |text: &str| text.to_lowercase().contains(&q);
    starters()
        .iter()
        .filter(|t| q.is_empty() || hit(t.name) || hit(t.summary) || hit(t.theme) || t.slides.iter().any(|slide| hit(slide.title)))
        .collect()
}

pub fn find(name: &str) -> Option<&'static Starter> {
    let name = name.trim();
    starters().iter().find(|t| t.name.eq_ignore_ascii_case(name))
}

fn text_with_levels(text: &str) -> TextBody {
    let mut body = TextBody::from_text(text);
    for para in &mut body.paragraphs {
        let tabs = para.runs.first().map(|r| r.text.chars().take_while(|c| *c == '\t').count()).unwrap_or(0);
        if tabs > 0
            && let Some(run) = para.runs.first_mut()
        {
            run.text = run.text.trim_start_matches('\t').to_string();
            para.level = tabs.min(8) as u8;
        }
    }
    body
}

const TREATMENT: &str = "deckcraft.starter.treatment";

// Original, deterministic abstract landscape. Rasterized locally so the cover is also
// visible in PPTX readers without SVG support. The surrounding rules remain theme-bound.
fn cover_art(doc: &Presentation, starter: &Starter) -> Result<Vec<u8>> {
    let colors = &doc.masters[0].theme.colors;
    let a = colors.get(SchemeSlot::Accent1);
    let b = colors.get(SchemeSlot::Accent2);
    let c = colors.get(SchemeSlot::Accent3);
    let variant = starters().iter().position(|s| s.name == starter.name).unwrap_or(0) as f64;
    let image = image::RgbaImage::from_fn(160, 120, |x, y| {
        let ridge = 65.0 + 13.0 * (x as f64 / 29.0 + variant).sin();
        let ridge2 = 88.0 + 10.0 * (x as f64 / 19.0 + variant).cos();
        let color = if y as f64 > ridge2 {
            c
        } else if y as f64 > ridge {
            b
        } else {
            a
        };
        image::Rgba([color.r, color.g, color.b, 255])
    });
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .map_err(|e| bad("file.new", format!("cannot encode starter cover: {e}")))?;
    Ok(bytes.into_inner())
}

/// Decoration lives on the built-in layouts of this new starter only. Slides retain their
/// ordinary editable placeholders, and Select All continues to operate on slide shapes.
fn decorate(doc: &mut Presentation, starter: &Starter) -> Result<()> {
    let mut layouts: Vec<(LayoutId, &str)> = Vec::new();
    for seed in starter.slides {
        let id = find_layout(doc, &Value::String(seed.layout.into()), 0).ok_or_else(|| bad("file.new", "missing starter layout"))?;
        if !layouts.iter().any(|(existing, _)| *existing == id) {
            layouts.push((id, seed.layout));
        }
    }
    let size = doc.slide_size;
    let art = cover_art(doc, starter)?;
    let media = doc.add_media("starter-cover.png", "image/png", art).ok_or_else(|| bad("file.new", crate::cmd::NO_ID_SPACE))?;
    for (id, kind) in layouts {
        let mut shapes = Vec::new();
        let mut add = |rect: [f64; 4], slot: SchemeSlot, label: &str| -> Result<()> {
            let sid = ShapeId(doc.alloc_id().ok_or_else(|| bad("file.new", crate::cmd::NO_ID_SPACE))?);
            shapes.push(Shape {
                id: sid,
                name: format!("{} {label}", starter.name),
                xfrm: Some(Xfrm {
                    x: rect[0] * size.width,
                    y: rect[1] * size.height,
                    w: rect[2] * size.width,
                    h: rect[3] * size.height,
                    ..Default::default()
                }),
                geom: Geom::preset("rect"),
                fill: Some(Fill::solid(ColorRef::scheme(slot))),
                decorative: true,
                tags: vec![(TREATMENT.into(), format!("{}:{label}", starter.name))],
                ..Default::default()
            });
            Ok(())
        };
        match kind {
            "title" => {
                add([0.12, 0.81, 0.52, 0.012], SchemeSlot::Accent1, "title ribbon")?;
                add([0.65, 0.81, 0.23, 0.012], SchemeSlot::Accent2, "title ribbon end")?;
            }
            "sectionHeader" => {
                add([0.07, 0.16, 0.17, 0.012], SchemeSlot::Accent1, "section bar")?;
                add([0.07, 0.185, 0.10, 0.008], SchemeSlot::Accent2, "section bar end")?;
            }
            _ => {
                add([0.065, 0.015, 0.13, 0.006], SchemeSlot::Accent1, "content rule")?;
                add([0.20, 0.015, 0.035, 0.006], SchemeSlot::Accent2, "content rule end")?;
            }
        }
        if kind == "title" {
            let aspect = (size.width * 0.22 / (size.height * 0.10)).max(0.01);
            let source_aspect = 160.0 / 120.0;
            let crop = if aspect > source_aspect {
                let inset = (1.0 - source_aspect / aspect) / 2.0;
                [0.0, inset, 0.0, inset]
            } else {
                let inset = (1.0 - aspect / source_aspect) / 2.0;
                [inset, 0.0, inset, 0.0]
            };
            shapes.push(Shape {
                id: ShapeId(doc.alloc_id().ok_or_else(|| bad("file.new", crate::cmd::NO_ID_SPACE))?),
                name: format!("{} cover", starter.name),
                xfrm: Some(Xfrm { x: size.width * 0.66, y: size.height * 0.03, w: size.width * 0.22, h: size.height * 0.10, ..Default::default() }),
                kind: ShapeKind::Picture { fill: PictureFill { media, crop, ..Default::default() } },
                fill: Some(Fill::solid(ColorRef::scheme(SchemeSlot::Accent1))),
                decorative: true,
                tags: vec![(TREATMENT.into(), format!("{}:cover", starter.name))],
                ..Default::default()
            });
        }
        let master = Arc::make_mut(&mut doc.masters[0]);
        let layout = master.layouts.iter_mut().find(|l| l.id == id).ok_or_else(|| bad("file.new", "missing starter layout"))?;
        layout.shapes.extend(shapes);
    }
    Ok(())
}

/// A new presentation filled with `name`'s slides. `size` is the slide size in points.
pub fn build(name: &str, size: Size) -> Result<Presentation> {
    let starter = find(name).ok_or_else(|| {
        let names = starters().iter().map(|t| t.name).collect::<Vec<_>>().join(", ");
        bad("file.new", format!("no template `{name}`; use {names}"))
    })?;
    let theme = deckcraft_model::theme::builtin_themes()
        .into_iter()
        .find(|t| t.name.eq_ignore_ascii_case(starter.theme))
        .ok_or_else(|| bad("file.new", format!("template `{}` names a missing theme `{}`", starter.name, starter.theme)))?;
    let mut doc = defaults::blank_presentation(size, theme, false);
    decorate(&mut doc, starter)?;
    for seed in starter.slides {
        let key = Value::String(seed.layout.to_string());
        let layout = find_layout(&doc, &key, 0)
            .ok_or_else(|| bad("file.new", format!("template `{}` uses an unknown layout `{}`", starter.name, seed.layout)))?;
        let mut slide = defaults::new_slide(&mut doc, layout).ok_or_else(|| bad("file.new", crate::cmd::NO_ID_SPACE))?;
        if !seed.title.is_empty()
            && let Some(sh) = slide.shapes.iter_mut().find(|sh| sh.ph_type().is_some_and(|k| k.is_title()))
        {
            sh.text = Some(text_with_levels(seed.title));
        }
        let mut bodies = seed.bodies.iter();
        for sh in slide.shapes.iter_mut().filter(|sh| sh.ph_type().is_some_and(|k| !k.is_title())) {
            let Some(text) = bodies.next() else { break };
            if !text.is_empty() {
                sh.text = Some(text_with_levels(text));
            }
        }
        if bodies.next().is_some() {
            return Err(bad("file.new", format!("template `{}` has more text than the `{}` layout holds", starter.name, seed.layout)));
        }
        if !seed.notes.is_empty() {
            slide.notes = text_with_levels(seed.notes);
        }
        doc.slides.push(Arc::new(slide));
    }
    Ok(doc)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::Session;

    fn overlaps(a: Xfrm, b: Xfrm) -> bool {
        a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
    }

    fn cover_changes_render(doc: &Presentation) {
        let slide = &doc.slides[0];
        let layout = doc.layout(slide.layout).unwrap().1;
        let cover = layout.shapes.iter().find(|s| s.tags.iter().any(|(key, value)| key == TREATMENT && value.ends_with(":cover"))).unwrap();
        let ShapeKind::Picture { fill } = &cover.kind else { panic!("cover is not a picture") };
        let media = doc.media(fill.media).unwrap();
        assert_eq!(media.content_type, "image/png");
        assert!(deckcraft_render::decode_image(&media.data).is_some());
        assert!(fill.crop.iter().any(|v| *v > 0.0));
        let mut without = doc.clone();
        let (master, _) = without.layout(slide.layout).unwrap();
        let master_id = master.id;
        let master = without.masters.iter_mut().find(|m| m.id == master_id).unwrap();
        let layout = Arc::make_mut(master).layouts.iter_mut().find(|l| l.id == slide.layout).unwrap();
        layout.shapes.retain(|s| s.id != cover.id);
        let opts = deckcraft_render::RenderOpts { scale: 0.5, ..Default::default() };
        let with = deckcraft_render::render_slide(doc, 0, &opts);
        let without = deckcraft_render::render_slide(&without, 0, &opts);
        let frame = cover.xfrm.unwrap();
        let x0 = (frame.x * opts.scale).ceil() as usize;
        let y0 = (frame.y * opts.scale).ceil() as usize;
        let x1 = ((frame.x + frame.w) * opts.scale).floor() as usize;
        let y1 = ((frame.y + frame.h) * opts.scale).floor() as usize;
        assert!(
            (y0..y1).any(|y| (x0..x1).any(|x| {
                let offset = (y * with.width as usize + x) * 4;
                with.pixels[offset..offset + 4] != without.pixels[offset..offset + 4]
            })),
            "cover picture did not paint its frame"
        );
    }

    #[test]
    fn starter_layout_art_is_visible_edit_safe_and_survives_pptx() {
        let mut session = Session::new();
        for starter in starters() {
            session.execute("file.new", &json!({"template": starter.name})).unwrap();
            let doc = &session.active().unwrap().doc;
            let mut plain = (**doc).clone();
            for master in &mut plain.masters {
                for layout in &mut Arc::make_mut(master).layouts {
                    layout.shapes.retain(|s| !s.tags.iter().any(|(key, _)| key == TREATMENT));
                }
            }
            let saved = deckcraft_pptx::export(doc).unwrap();
            let reopened = deckcraft_pptx::import(&saved).unwrap();
            cover_changes_render(doc);
            cover_changes_render(&reopened);
            for (i, slide) in doc.slides.iter().enumerate() {
                let layout = doc.layout(slide.layout).unwrap().1;
                let art: Vec<_> = layout.shapes.iter().filter(|s| s.tags.iter().any(|(key, _)| key == TREATMENT)).collect();
                assert!(!art.is_empty(), "{} slide {i}", starter.name);
                assert!(art.iter().all(|s| s.decorative
                    && matches!(&s.fill, Some(Fill::Solid { color: ColorRef { base: deckcraft_model::style::ColorBase::Scheme { .. }, .. } }))));
                let ctx = deckcraft_model::resolve::Ctx::for_slide(doc, slide).unwrap();
                for decoration in &art {
                    for text in slide.shapes.iter().filter(|s| s.text.as_ref().is_some_and(|t| !t.text().is_empty())) {
                        assert!(
                            !overlaps(decoration.xfrm.unwrap(), deckcraft_model::resolve::xfrm(&ctx, text)),
                            "{} slide {i}: {} overlaps {}",
                            starter.name,
                            decoration.name,
                            text.name
                        );
                    }
                }
                let after = reopened.layout(reopened.slides[i].layout).unwrap().1;
                for shape in &art {
                    assert!(
                        after.shapes.iter().any(|s| s.name == shape.name && s.decorative && s.tags == shape.tags && s.fill == shape.fill),
                        "{} {}",
                        starter.name,
                        shape.name
                    );
                }
                let opts = deckcraft_render::RenderOpts { scale: 0.3, ..Default::default() };
                let rendered = deckcraft_render::render_slide(doc, i, &opts);
                let undecorated = deckcraft_render::render_slide(&plain, i, &opts);
                assert_ne!(rendered.pixels, undecorated.pixels, "{} slide {i}", starter.name);
            }
            let slide_ids: Vec<_> = doc.slides[0].shapes.iter().filter(|s| !s.hidden && !s.locked).map(|s| s.id).collect();
            let original = Arc::clone(doc);
            let issues = session.execute("review.accessibility", &json!({})).unwrap();
            session.active_mut().unwrap().doc = Arc::new(plain);
            let baseline = session.execute("review.accessibility", &json!({})).unwrap();
            let contrast = |v: &Value| {
                v.as_array()
                    .unwrap()
                    .iter()
                    .filter(|v| v["issue"].as_str().is_some_and(|s| s.starts_with("Hard-to-read text contrast")))
                    .cloned()
                    .collect::<Vec<_>>()
            };
            assert_eq!(contrast(&issues), contrast(&baseline), "{}", starter.name);
            session.active_mut().unwrap().doc = original;
            let selected = session.execute("edit.selectAll", &json!({})).unwrap();
            assert_eq!(selected["ids"], json!(slide_ids));
        }
        let blank = defaults::blank_presentation(defaults::WIDE, Default::default(), true);
        assert!(blank.masters.iter().flat_map(|m| &m.layouts).flat_map(|l| &l.shapes).all(|s| s.tags.iter().all(|(key, _)| key != TREATMENT)));
    }

    fn body(doc: &Presentation, slide: usize, n: usize) -> (String, u8) {
        let para_slide = &doc.slides[slide];
        let text = para_slide
            .shapes
            .iter()
            .filter(|sh| sh.ph_type().is_some_and(|k| !k.is_title()))
            .nth(n)
            .and_then(|sh| sh.text.as_ref())
            .cloned()
            .unwrap_or_default();
        let level = text.paragraphs.get(1).map(|p| p.level).unwrap_or(0);
        (text.text(), level)
    }

    #[test]
    fn every_starter_opens_on_its_theme_and_is_a_clean_document() {
        let mut s = Session::new();
        for starter in starters() {
            s.execute("file.new", &json!({"template": starter.name.to_lowercase()})).unwrap();
            let st = s.active().unwrap();
            assert_eq!(st.doc.masters[0].theme.name, starter.theme, "{}", starter.name);
            assert_eq!(st.doc.slides.len(), starter.slides.len(), "{}", starter.name);
            assert_eq!(st.doc.slides[0].title(), starter.slides[0].title, "{}", starter.name);
            assert!(!st.is_dirty(), "{}", starter.name);
            assert!(st.history.undo.is_empty(), "{}", starter.name);
            assert_eq!(st.selection.slide, 0);
        }
        let listed = s.execute("file.templates", &json!({})).unwrap();
        assert_eq!(listed["templates"].as_array().map(Vec::len), Some(starters().len()));
    }

    #[test]
    fn briefing_keeps_notes_columns_and_outline_levels() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"template": "Briefing", "size": [800.0, 450.0]})).unwrap();
        let doc = &s.active().unwrap().doc;
        assert_eq!(doc.slide_size.width, 800.0);
        assert_eq!(doc.slides[0].notes_text(), "Open with what changed since last week.");
        let (agenda, level) = body(doc, 1, 0);
        assert!(agenda.contains("One concrete change"), "{agenda}");
        assert_eq!(level, 1);
        let (done, _) = body(doc, 3, 0);
        let (next, _) = body(doc, 3, 1);
        assert!(done.starts_with("Done"), "{done}");
        assert!(next.starts_with("Next"), "{next}");
    }

    #[test]
    fn pitch_comparison_fills_both_columns() {
        let doc = build("Pitch", defaults::WIDE).unwrap();
        assert_eq!(body(&doc, 3, 0).0, "Today");
        assert!(body(&doc, 3, 1).0.contains("buried"));
        assert_eq!(body(&doc, 3, 2).0, "After");
        assert!(body(&doc, 3, 3).0.contains("top"));
    }

    #[test]
    fn search_matches_name_summary_and_theme() {
        assert_eq!(matching("ridge").iter().map(|t| t.name).collect::<Vec<_>>(), vec!["Field Notes"]);
        assert_eq!(matching("nocturne").iter().map(|t| t.name).collect::<Vec<_>>(), vec!["Evening Talk"]);
        assert_eq!(matching("").len(), starters().len());
        assert!(matching("facet").is_empty());
    }

    #[test]
    fn unknown_blank_and_theme_are_refused() {
        let mut s = Session::new();
        let unknown = s.execute("file.new", &json!({"template": "Ion"})).unwrap_err();
        assert!(unknown.to_string().contains("Briefing"), "{unknown}");
        let both = s.execute("file.new", &json!({"template": "Lesson", "theme": "Harbor"})).unwrap_err();
        assert!(both.to_string().contains("not both"), "{both}");
        let blank = s.execute("file.new", &json!({"template": "Lesson", "blank": true})).unwrap_err();
        assert!(blank.to_string().contains("blank"), "{blank}");
        assert!(s.active().is_none());
    }

    #[test]
    fn a_starter_round_trips_through_pptx() {
        let doc = build("Evening Talk", defaults::WIDE).unwrap();
        let bytes = deckcraft_pptx::export(&doc).unwrap();
        let back = deckcraft_pptx::import(&bytes).unwrap();
        assert_eq!(back.slides.len(), doc.slides.len());
        for (before, after) in doc.slides.iter().zip(back.slides.iter()) {
            assert_eq!(after.title(), before.title());
        }
        assert!(back.slides[3].shapes.iter().any(|sh| sh.text.as_ref().is_some_and(|t| t.text().contains("bedroom"))));
    }
}
