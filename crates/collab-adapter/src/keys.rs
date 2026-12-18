//! Session-stable keys for slides and shapes.
//!
//! A `.pptx` id is not an identity: a shape id is unique only within its slide and the writer
//! renumbers slides positionally (`p:sldId@id = 256 + i`). The keys below are derived from the
//! runtime [`SlideId`]/[`ShapeId`] the model assigns after import, so they survive a reorder and
//! are never written back into the file. A replica only resolves a key against a model it already
//! holds; a key whose object is gone is refused as [`crate::RejectCode::Dead`], which is the
//! tombstone a late operation meets.

use deckcraft_model::{ShapeId, SlideId};
use serde::{Deserialize, Serialize};

/// A slide's identity for the lifetime of a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SlideKey(pub u32);

impl SlideKey {
    pub fn id(self) -> SlideId {
        SlideId(self.0)
    }
}

impl From<SlideId> for SlideKey {
    fn from(id: SlideId) -> Self {
        SlideKey(id.0)
    }
}

/// A shape's identity for the lifetime of a session. The slide is part of the key because a shape
/// id repeats across slides.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShapeKey {
    pub slide: u32,
    pub shape: u32,
}

impl ShapeKey {
    pub fn new(slide: SlideId, shape: ShapeId) -> Self {
        ShapeKey { slide: slide.0, shape: shape.0 }
    }

    pub fn slide_id(self) -> SlideId {
        SlideId(self.slide)
    }

    pub fn shape_id(self) -> ShapeId {
        ShapeId(self.shape)
    }
}

impl From<(SlideId, ShapeId)> for ShapeKey {
    fn from((slide, shape): (SlideId, ShapeId)) -> Self {
        ShapeKey::new(slide, shape)
    }
}

#[cfg(test)]
mod tests {
    use super::{ShapeKey, SlideKey};
    use deckcraft_model::{ShapeId, SlideId};

    #[test]
    fn keys_round_trip_the_model_ids() {
        assert_eq!(SlideKey::from(SlideId(7)).id(), SlideId(7));
        let key = ShapeKey::new(SlideId(3), ShapeId(9));
        assert_eq!((key.slide_id(), key.shape_id()), (SlideId(3), ShapeId(9)));
    }
}
