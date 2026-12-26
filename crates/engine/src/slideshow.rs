//! Window-free playback over an immutable presentation. The caller supplies elapsed time.

use std::{sync::Arc, time::Duration};

use deckcraft_anim::{Click, HitShape, ShowAction, ShowState, StepStamp, Timeline, TriggerPlay};
use deckcraft_model::{Presentation, Rgba, ShapeId, anim::Transition};
use deckcraft_render::{self as render, Image, PlacedShape, RenderOpts, ShapeState, SlideParts};
use serde_json::{Value, json};

mod fade;
mod playback;

/// Output size, limited to 4K-class frame allocations. The slide is fitted inside this raster.
#[derive(Clone, Copy)]
pub struct FrameSize {
    width: u32,
    height: u32,
}

impl FrameSize {
    pub fn new(width: u32, height: u32) -> Result<Self, String> {
        if width == 0 || height == 0 || width > 4096 || height > 4096 || u64::from(width) * u64::from(height) > 4096 * 2160 {
            return Err("frame sides must be 1–4096 pixels and total area at most 4096×2160 pixels".into());
        }
        Ok(Self { width, height })
    }
}

/// A click uses slide points (origin at the top left) or a host-selected shape ID.
#[derive(Clone, Copy)]
pub enum ClickTarget {
    Background,
    Shape(ShapeId),
    Point(f64, f64),
}

struct SlidePosition {
    slide: usize,
    step: usize,
    elapsed: f64,
    plays: Vec<TriggerPlay>,
    stamps: Vec<StepStamp>,
}

impl SlidePosition {
    fn shape(&self, timeline: &Timeline, id: ShapeId) -> ShapeState {
        playback::shape_state(timeline, id, self.step, self.elapsed, &self.plays, &self.stamps)
    }
}

struct TransitionRun {
    spec: Transition,
    from: Option<SlidePosition>,
    reverse: bool,
    start: f64,
    images: Option<TransitionImages>,
}

struct TransitionImages {
    old: Option<Image>,
    new: Image,
    parts: Option<SlideParts>,
}

/// A running slideshow. Drop it to release its playback state and cached frames.
pub struct Slideshow {
    doc: Arc<Presentation>,
    size: FrameSize,
    show: ShowState,
    scale: f64,
    offset: (f64, f64),
    timeline: Timeline,
    shapes: Option<Vec<PlacedShape>>,
    previous: Option<usize>,
    transition: Option<TransitionRun>,
    now: f64,
    step_start: f64,
    idle_since: f64,
    paused: bool,
    exited: bool,
    frame: Option<Image>,
}

impl Slideshow {
    /// Start at the first visible slide in the presentation's show order.
    pub fn start(doc: Arc<Presentation>, size: FrameSize) -> Result<Self, String> {
        let size_pt = doc.slide_size;
        if !size_pt.width.is_finite() || !size_pt.height.is_finite() || size_pt.width <= 0.0 || size_pt.height <= 0.0 {
            return Err("invalid slide dimensions".into());
        }
        let scale = (f64::from(size.width) / size_pt.width).min(f64::from(size.height) / size_pt.height);
        if !scale.is_finite() || scale <= 0.0 {
            return Err("invalid slide scale".into());
        }
        let offset =
            (((f64::from(size.width) - size_pt.width * scale) / 2.0).max(0.0), ((f64::from(size.height) - size_pt.height * scale) / 2.0).max(0.0));
        let show = ShowState::new(&doc);
        if show.ended {
            return Err("the show has no visible slides".into());
        }
        let mut session = Self {
            doc,
            size,
            scale,
            offset,
            timeline: Timeline::default(),
            shapes: None,
            previous: None,
            transition: None,
            now: 0.0,
            step_start: 0.0,
            idle_since: 0.0,
            paused: false,
            exited: false,
            frame: None,
            show,
        };
        session.enter(None);
        Ok(session)
    }

    pub fn pause(&mut self) {
        self.paused = true;
    }

    pub fn resume(&mut self) {
        self.paused = false;
    }

    /// Whether a real-time client should continue delivering frames.
    pub fn streaming(&self) -> bool {
        !self.paused && !self.exited
    }

    pub fn state(&self) -> Value {
        json!({
            "slide": self.show.slide,
            "slideWidth": self.doc.slide_size.width,
            "slideHeight": self.doc.slide_size.height,
            "slideId": self.doc.slides.get(self.show.slide).map(|slide| slide.id),
            "step": self.show.step,
            "steps": self.timeline.steps(),
            "playing": self.show.playing && self.transition.is_none() && !self.exited,
            "stepSeconds": self.step_elapsed(),
            "triggerPlaying": self.show.trigger_playing() && !self.exited,
            "triggers": self.show.trigger_plays().iter().map(|p| json!({"shape": p.trigger, "step": p.step, "seconds": p.t})).collect::<Vec<_>>(),
            "transition": self.transition.as_ref().map(|run| json!({"kind": run.spec.kind, "progress": self.progress(run)})),
            "seconds": self.now,
            "paused": self.paused,
            "ended": self.show.ended,
            "exited": self.exited,
        })
    }

    /// Advance presentation time. No elapsed time is consumed while paused.
    pub fn advance(&mut self, elapsed: Duration) {
        if !self.streaming() || elapsed.is_zero() {
            return;
        }
        let end = self.now + elapsed.as_secs_f64();
        // Each automatic step or slide happens at its own time and the rest carries over, so the state
        // depends only on the total time. Zero-length loops stop at the bound; the rest waits for the next call.
        for _ in 0..1024 {
            self.now = end;
            if let Some(run) = &self.transition {
                self.frame = None;
                if self.progress(run) < 1.0 {
                    return;
                }
                self.finish_transition(run.start + transition_seconds(&run.spec));
            }
            if self.show.ended {
                return;
            }
            if self.show.trigger_playing() || self.show.playing {
                self.frame = None;
            }
            self.show.tick(&self.timeline, self.now);
            let duration = self.timeline.step_duration(self.show.step);
            if self.show.playing && self.step_elapsed() >= duration {
                self.now = self.step_start + duration;
                self.show.step_done(&self.doc);
                self.idle_since = self.now;
            } else if let Some(after) = self.show.advance_after(&self.doc)
                && self.show.auto_advance_due(&self.doc, self.now - self.idle_since)
            {
                self.now = self.idle_since + after;
                let from = self.position();
                let action = self.show.next(&self.doc);
                self.apply(action, from);
            } else {
                return;
            }
        }
        self.now = end;
    }

    /// Advance the build or slide, finishing an in-flight transition first.
    pub fn next(&mut self) {
        if self.exited || self.cut_transition() {
            return;
        }
        let from = self.position();
        let action = self.show.next(&self.doc);
        self.apply(action, from);
    }

    /// Go back through the build or show order.
    pub fn previous(&mut self) {
        if !self.exited {
            let from = self.position();
            let action = self.show.prev(&self.doc);
            self.apply(action, from);
        }
    }

    /// Click the background or a target on the current slide.
    /// A requested external URL is returned to the caller. Playback never opens it.
    pub fn click(&mut self, target: ClickTarget) -> Result<Option<String>, String> {
        if let ClickTarget::Point(x, y) = target
            && (!x.is_finite() || !y.is_finite() || x < 0.0 || y < 0.0 || x > self.doc.slide_size.width || y > self.doc.slide_size.height)
        {
            return Err("click coordinates must be inside the slide".into());
        }
        if self.exited || self.cut_transition() {
            return Ok(None);
        }
        if self.show.ended {
            self.next();
            return Ok(None);
        }
        let from = self.position();
        let animated = |id| self.timeline.state_ordered(id, None, from.step, from.elapsed, &from.plays, &from.stamps);
        let visible = |id| {
            let state = animated(id);
            state.visible && state.opacity > 0.0
        };
        let hits = if matches!(target, ClickTarget::Background) {
            Vec::new()
        } else {
            let shapes = &*self.shapes.get_or_insert_with(|| render::place_slide(&self.doc, from.slide).shapes);
            if let ClickTarget::Shape(id) = target
                && !shapes.iter().any(|s| s.id == id)
            {
                return Err(format!("shape {id} is not on the visible slide"));
            }
            let hits: Vec<_> = shapes
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    let under_pointer = match target {
                        ClickTarget::Shape(id) => s.id == id,
                        ClickTarget::Point(x, y) => playback::hit(&self.doc, from.slide, shapes, i, (x, y), animated(s.id)),
                        ClickTarget::Background => false,
                    };
                    HitShape {
                        id: s.id,
                        parent: s.parent,
                        is_group: s.is_group,
                        link: s.link.as_ref().map(|link| link.action.clone()),
                        under_pointer,
                    }
                })
                .collect();
            if matches!(target, ClickTarget::Shape(_)) && self.show.top(&self.doc, &self.timeline, &hits, &visible).is_none() {
                return Ok(None);
            }
            hits
        };
        match self.show.click(&self.doc, &self.timeline, &hits, &visible, self.now, self.previous) {
            Click::Show(action) => self.apply(action, from),
            Click::Animated => self.frame = None,
            Click::Exit => self.apply(ShowAction::Exit, from),
            Click::Open(url) => {
                self.frame = None;
                return Ok(Some(url));
            }
            Click::None => {}
        }
        Ok(None)
    }

    /// The current premultiplied RGBA8 raster. Identical static frames reuse their allocation.
    pub fn frame(&mut self) -> Option<&Image> {
        if self.exited {
            return None;
        }
        if self.frame.is_none() {
            let mut frame = self.render();
            if self.offset.0 >= 1.0 || self.offset.1 >= 1.0 {
                self.mask_padding(&mut frame);
            }
            self.frame = Some(frame);
        }
        self.frame.as_ref()
    }

    fn step_elapsed(&self) -> f64 {
        if self.show.playing && self.transition.is_none() { (self.now - self.step_start).max(0.0) } else { 0.0 }
    }

    fn progress(&self, run: &TransitionRun) -> f64 {
        ((self.now - run.start) / transition_seconds(&run.spec)).clamp(0.0, 1.0)
    }

    fn finish_transition(&mut self, end: f64) {
        self.transition = None;
        self.step_start = end;
        self.idle_since = end;
        self.show.tick(&self.timeline, end);
        self.frame = None;
    }

    fn cut_transition(&mut self) -> bool {
        if self.transition.is_none() {
            return false;
        }
        self.finish_transition(self.now);
        true
    }

    fn apply(&mut self, action: ShowAction, from: SlidePosition) {
        if action != ShowAction::None {
            self.frame = None;
        }
        match action {
            ShowAction::PlayStep(_) => self.step_start = self.now,
            ShowAction::FinishStep(_) | ShowAction::StepBack(_) => {
                self.idle_since = self.now;
                if let Some(run) = &mut self.transition {
                    run.images = None;
                }
            }
            ShowAction::Slide(i) => {
                if i != from.slide {
                    self.previous = Some(from.slide);
                }
                self.enter((i != from.slide).then_some(from));
            }
            ShowAction::End => self.transition = None,
            ShowAction::Exit => {
                self.exited = true;
                self.transition = None;
            }
            ShowAction::None => {}
        }
    }

    fn enter(&mut self, from: Option<SlidePosition>) {
        self.timeline = if self.doc.show.without_animation { Timeline::default() } else { ShowState::timeline(&self.doc, self.show.slide) };
        self.shapes = None;
        self.step_start = self.now;
        self.idle_since = self.now;
        let reverse = self.show.backward && from.is_some();
        let transition_index = from.as_ref().filter(|_| reverse).map_or(self.show.slide, |old| old.slide);
        self.transition = self
            .doc
            .slides
            .get(transition_index)
            .and_then(|slide| slide.transition.as_ref())
            .filter(|spec| !self.doc.show.without_animation && spec.kind != "none" && spec.duration_ms > 0)
            .map(|spec| TransitionRun { spec: spec.clone(), from, reverse, start: self.now, images: None });
        self.show.tick(&self.timeline, self.now);
    }

    fn position(&self) -> SlidePosition {
        SlidePosition {
            slide: self.show.slide,
            step: self.show.step,
            elapsed: self.step_elapsed(),
            plays: self.show.trigger_plays(),
            stamps: self.show.trigger_stamps(),
        }
    }

    /// Slide shapes can bleed over the edge of the document in the general-purpose renderer.
    fn mask_padding(&self, image: &mut Image) {
        let stride = image.width as usize * 4;
        if stride == 0 {
            return;
        }
        let top = self.offset.1.floor() as usize;
        let bottom = image.height as usize - top;
        let left = self.offset.0.floor() as usize * 4;
        let right = stride - left;
        let black = |bytes: &mut [u8]| bytes.as_chunks_mut::<4>().0.fill([0, 0, 0, 255]);
        for (row, pixels) in image.pixels.chunks_exact_mut(stride).enumerate() {
            if row < top || row >= bottom {
                black(pixels);
            } else {
                black(&mut pixels[..left]);
                black(&mut pixels[right..]);
            }
        }
    }

    fn render(&mut self) -> Image {
        let FrameSize { width, height } = self.size;
        if self.show.ended {
            return Image { width, height, pixels: [0, 0, 0, 255].repeat(width as usize * height as usize) };
        }
        let opts =
            || RenderOpts { scale: self.scale, size: Some((width, height)), offset: self.offset, clear: Some(Rgba::BLACK), ..Default::default() };
        let position = self.position();
        let slide = position.slide;
        let timeline = &self.timeline;
        let state = |id| position.shape(timeline, id);
        let doc = &self.doc;
        let Some(run) = &mut self.transition else {
            return render::render_slide(&self.doc, slide, &RenderOpts { state: Some(&state), ..opts() });
        };
        let progress = ((self.now - run.start) / transition_seconds(&run.spec)).clamp(0.0, 1.0);
        if run.spec.kind == "morph"
            && let Some(from) = &run.from
            && let Some(frame) = playback::render_morph(&self.doc, (from.slide, slide), &run.spec, progress, opts(), &|id| {
                let state = state(id);
                !state.visible || state.opacity <= 0.0
            })
        {
            return frame;
        }
        let images = run.images.get_or_insert_with(|| {
            let old = run.from.as_ref();
            let old_timeline = old.filter(|_| !doc.show.without_animation).map_or_else(Timeline::default, |old| ShowState::timeline(doc, old.slide));
            let old_state = |id| old.map_or_else(ShapeState::default, |old| old.shape(&old_timeline, id));
            let parts = render::uses_slide_parts(&run.spec.kind, &run.spec.option).then(|| {
                let transparent = || RenderOpts { clear: None, ..opts() };
                SlideParts {
                    old_back: old.map(|o| render::render_slide_part(doc, o.slide, render::SlidePart::Backdrop, &transparent())),
                    old_content: old.map(|o| {
                        render::render_slide_part(doc, o.slide, render::SlidePart::Content, &RenderOpts { state: Some(&old_state), ..transparent() })
                    }),
                    new_back: render::render_slide_part(doc, slide, render::SlidePart::Backdrop, &transparent()),
                    new_content: render::render_slide_part(
                        doc,
                        slide,
                        render::SlidePart::Content,
                        &RenderOpts { state: Some(&state), ..transparent() },
                    ),
                }
            });
            TransitionImages {
                old: old.map(|o| render::render_slide(doc, o.slide, &RenderOpts { state: Some(&old_state), ..opts() })),
                new: render::render_slide(doc, slide, &RenderOpts { state: Some(&state), ..opts() }),
                parts,
            }
        });
        let layers = playback::transition_layers(&run.spec.kind, &run.spec.option, run.reverse, progress, f64::from(width) / f64::from(height));
        if images.parts.is_none()
            && let Some(frame) = fade::composite(images.old.as_ref(), &images.new, &layers)
        {
            return frame;
        }
        render::composite_transition(images.old.as_ref(), &images.new, images.parts.as_ref(), &layers)
    }
}

fn transition_seconds(spec: &Transition) -> f64 {
    spec.duration_ms as f64 / 1000.0
}

#[cfg(test)]
mod tests;
