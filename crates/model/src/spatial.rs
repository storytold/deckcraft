//! The spatial canvas: where each slide sits on one shared canvas, and how the show moves between them (#2352).
//!
//! In a spatial show every slide has a [`Placement`] (position, depth, scale and a 3-D turn), and the
//! show moves a camera from one placement to the next. This module is only the data: the camera maths is
//! in `deckcraft_anim` and the commands are in the engine.
//!
//! PowerPoint has no equivalent. In `.pptx` the data travels as a custom tag (`p:custDataLst`), which
//! PowerPoint keeps and ignores; [`Placement::to_tag`] and [`SpatialSettings::to_tag`] make and read it.

use serde::{Deserialize, Serialize};

/// Tag name of a slide's [`Placement`] in `.pptx` custom data.
pub const PLACEMENT_TAG: &str = "deckcraft.spatial.placement";
/// Tag name of the deck's [`SpatialSettings`] in `.pptx` custom data.
pub const SETTINGS_TAG: &str = "deckcraft.spatial.settings";

/// The largest distance from the canvas origin a placement may have, in points.
pub const MAX_DISTANCE: f64 = 1.0e6;
/// The smallest and largest scale of a placement.
pub const SCALE_RANGE: (f64, f64) = (1.0e-3, 1.0e3);

/// Where a slide sits on the canvas. Lengths are in points, angles in degrees.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Placement {
    /// Position of the slide's centre on the canvas.
    pub x: f64,
    pub y: f64,
    /// Depth: positive is nearer to the viewer when the camera looks at the canvas head on.
    pub z: f64,
    /// Size of the slide on the canvas relative to its own size (2 is twice as large).
    pub scale: f64,
    /// Turn about the horizontal axis (pitch), the vertical axis (yaw) and the viewing axis (roll).
    pub rot_x: f64,
    pub rot_y: f64,
    pub rot_z: f64,
}

impl Default for Placement {
    fn default() -> Self {
        Placement { x: 0.0, y: 0.0, z: 0.0, scale: 1.0, rot_x: 0.0, rot_y: 0.0, rot_z: 0.0 }
    }
}

impl Placement {
    /// The placement with every number made usable: NaN and infinities become the default, distances and
    /// scale are limited to their ranges, and angles are brought into -360..=360.
    pub fn sanitized(self) -> Placement {
        let d = Placement::default();
        let len = |v: f64, default: f64| if v.is_finite() { v.clamp(-MAX_DISTANCE, MAX_DISTANCE) } else { default };
        let angle = |v: f64| if v.is_finite() { v % 360.0 } else { 0.0 };
        Placement {
            x: len(self.x, d.x),
            y: len(self.y, d.y),
            z: len(self.z, d.z),
            scale: if self.scale.is_finite() { self.scale.clamp(SCALE_RANGE.0, SCALE_RANGE.1) } else { d.scale },
            rot_x: angle(self.rot_x),
            rot_y: angle(self.rot_y),
            rot_z: angle(self.rot_z),
        }
    }

    /// The `(name, value)` custom-data tag that carries this placement in a `.pptx`.
    pub fn to_tag(&self) -> (String, String) {
        (PLACEMENT_TAG.to_string(), serde_json::to_string(&self.sanitized()).unwrap_or_default())
    }

    /// The placement a tag carries, or `None` for another tag or one that does not parse.
    pub fn from_tag(name: &str, value: &str) -> Option<Placement> {
        (name == PLACEMENT_TAG).then(|| serde_json::from_str::<Placement>(value).ok()).flatten().map(Placement::sanitized)
    }
}

/// How the spatial show moves, set once for the deck. Its presence turns the spatial show on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SpatialSettings {
    /// Distance of the camera from the canvas, in slide widths, for the perspective projection; 0 is flat
    /// (no foreshortening).
    pub perspective: f64,
    /// How long a move from one slide to the next takes, in seconds; 0 jumps.
    pub move_seconds: f64,
    /// Easing of the move: a name from the animation easings (`linear`, `easeInOut`, …).
    pub easing: String,
}

impl Default for SpatialSettings {
    fn default() -> Self {
        SpatialSettings { perspective: 2.0, move_seconds: 1.2, easing: "easeInOut".into() }
    }
}

impl SpatialSettings {
    /// The settings with every number made usable (finite, non-negative, at most a minute).
    pub fn sanitized(self) -> SpatialSettings {
        let d = SpatialSettings::default();
        SpatialSettings {
            perspective: if self.perspective.is_finite() { self.perspective.clamp(0.0, 100.0) } else { d.perspective },
            move_seconds: if self.move_seconds.is_finite() { self.move_seconds.clamp(0.0, 60.0) } else { d.move_seconds },
            easing: if self.easing.is_empty() { d.easing } else { self.easing },
        }
    }

    /// The `(name, value)` custom-data tag that carries these settings in a `.pptx`.
    pub fn to_tag(&self) -> (String, String) {
        (SETTINGS_TAG.to_string(), serde_json::to_string(&self.clone().sanitized()).unwrap_or_default())
    }

    /// The settings a tag carries, or `None` for another tag or one that does not parse.
    pub fn from_tag(name: &str, value: &str) -> Option<SpatialSettings> {
        (name == SETTINGS_TAG).then(|| serde_json::from_str::<SpatialSettings>(value).ok()).flatten().map(SpatialSettings::sanitized)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostile_numbers_become_usable_placements() {
        let p = Placement { x: f64::NAN, y: f64::INFINITY, z: 1.0e12, scale: 0.0, rot_x: 725.0, rot_y: f64::NEG_INFINITY, rot_z: -400.0 }.sanitized();
        assert!(p.x.is_finite() && p.y.is_finite() && p.z.is_finite() && p.scale > 0.0);
        assert!(p.z <= MAX_DISTANCE && p.scale >= SCALE_RANGE.0);
        assert!(p.rot_x.abs() <= 360.0 && p.rot_y == 0.0 && p.rot_z.abs() <= 360.0);
        assert_eq!(Placement::default().sanitized(), Placement::default(), "a usable placement is unchanged");
    }

    #[test]
    fn a_placement_survives_its_tag_and_other_tags_are_ignored() {
        let p = Placement { x: 120.5, y: -40.0, z: 15.0, scale: 2.5, rot_x: 10.0, rot_y: -20.0, rot_z: 30.0 };
        let (name, value) = p.to_tag();
        assert_eq!(Placement::from_tag(&name, &value), Some(p));
        assert_eq!(Placement::from_tag("other", &value), None);
        assert_eq!(Placement::from_tag(&name, "not json"), None);
        let (name, value) = SpatialSettings::default().to_tag();
        assert_eq!(Placement::from_tag(&name, &value), None, "the settings tag is not a placement");
    }

    #[test]
    fn settings_survive_their_tag_and_hostile_ones_are_repaired() {
        let s = SpatialSettings { perspective: 3.0, move_seconds: 0.5, easing: "linear".into() };
        let (name, value) = s.to_tag();
        assert_eq!(SpatialSettings::from_tag(&name, &value), Some(s));
        let bad = SpatialSettings { perspective: f64::NAN, move_seconds: -5.0, easing: String::new() }.sanitized();
        assert!(bad.perspective.is_finite() && bad.move_seconds >= 0.0 && !bad.easing.is_empty());
    }

    #[test]
    fn an_older_file_without_the_fields_reads_as_defaults() {
        let p: Placement = serde_json::from_str("{\"x\": 5}").unwrap_or_default();
        assert_eq!((p.x, p.scale), (5.0, 1.0));
    }
}
