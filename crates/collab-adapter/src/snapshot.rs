//! Durable snapshots: a serialisable image of the base document and the journal behind a sink.
//!
//! The authoritative room cannot grow its journal forever, and a restarting room should not have
//! to replay every set from the opened file. A [`Snapshot`] captures the document the journal
//! starts from (the opened file, or a later compaction point), that base's version, the accepted
//! change sets after it and the version they reach, plus the cabinet etag. [`Session::restore`]
//! rebuilds the room by replaying the journal onto the stored base, so the derived state — the
//! replicated [`TextStore`](crate::texts::TextStore) sequence and the per-actor undo stacks — is
//! rebuilt exactly as a live room rebuilds it, not trusted from bytes.
//!
//! The adapter never touches the file system. A [`CommitSink`] is the host's durable store (the
//! cabinet, or the desktop "save" path); the room hands it encoded bytes and reads them back. That
//! keeps the seam transport-neutral: the same bytes travel to the cabinet, sit on disk, or are
//! handed to a joining peer by the web host bridge. Media payloads are the one exception to the
//! image: a [`Snapshot`] names them by id and the room's own store serves the bytes.

use std::fmt;

use deckcraft_model::Presentation;
use serde::{Deserialize, Deserializer, Serialize};
use std::sync::Arc;

use crate::contract::Reject;
use crate::ops::ChangeSet;
use crate::session::{AppliedRecord, Session};

/// A byte store the host implements: durable, one current image at a time. `load` returns the last
/// saved bytes (`None` before the first save), `save` replaces them. The error type is the host's
/// own, so the adapter does not depend on any file or network crate.
pub trait CommitSink {
    type Error;

    fn load(&self) -> Result<Option<Vec<u8>>, Self::Error>;

    fn save(&mut self, bytes: &[u8]) -> Result<(), Self::Error>;
}

/// Why a snapshot could not be written or read. The sink's error is carried unchanged so the host
/// can match on it; the adapter only adds the two failure modes it owns.
#[derive(Debug)]
pub enum SnapshotError<E> {
    /// The image did not serialise or deserialise.
    Encode(serde_json::Error),
    /// The image decoded but the journal did not replay into a valid room.
    Session(Reject),
    /// The host's store refused or failed the operation.
    Sink(E),
}

impl<E: fmt::Display> fmt::Display for SnapshotError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SnapshotError::Encode(e) => write!(f, "snapshot image: {e}"),
            SnapshotError::Session(e) => write!(f, "snapshot replay: {}", e.message),
            SnapshotError::Sink(e) => write!(f, "commit sink: {e}"),
        }
    }
}

impl<E: fmt::Debug + fmt::Display> std::error::Error for SnapshotError<E> {}

/// The serialisable image of one room: the journal's base document, the base version, the accepted
/// sets after it, the version they reach and the cabinet etag. Presence is deliberately absent — it
/// is ephemeral and never snapshotted.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    /// The document the journal starts from: the opened file, or the compaction point.
    pub base: Arc<Presentation>,
    /// The version `base` sits at. Zero for a freshly opened file.
    pub base_version: u64,
    /// The version the journal reaches (or `base_version` when the journal is empty).
    pub version: u64,
    /// The accepted change sets after `base`, in room order, carrying the head each was accepted
    /// at so the replay lands on the same bases.
    pub journal: Vec<ChangeSet>,
    /// The etag this room last accepted from the cabinet, so a restored room keeps its
    /// compare-and-set instead of starting blind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    /// Ids of every accepted set, including those whose sets were folded into `base` by a
    /// compaction, with the actor and request digest that make an exact resend a replay. Without
    /// them a resend of a pre-compaction set would apply a second time after a restart (`TextSet`
    /// bypasses both the structural and the offset staleness checks).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub applied: Vec<AppliedRecord>,
    /// Ids of the embedded media payloads the base document names, sorted. The bytes are not part
    /// of the image: `MediaItem.data` is `#[serde(skip)]`, and a room serves a payload from its
    /// media store by id (`PUT`/`GET /rooms/<room>/media/<id>`). A host without a store restores
    /// the document with placeholders; see [`restore_with`](Self::restore_with). An image written
    /// by an earlier version carried `[id, bytes]` pairs, which decode to the id alone — the bytes
    /// belong to the room's store, not to the image.
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "media_ids")]
    pub media: Vec<u32>,
    /// Group ids the room has dissolved, sorted. The document drops a dissolved group's node, and
    /// a compacted base has no `Ungroup` left in the journal, so an image that omitted them would
    /// hand a joining replica a projection without the tombstones: it would accept a stale
    /// placement naming the id that the room refuses. `craft-structure` `c87184c6` names the rule
    /// (`Tree::with_retired`); the adapter keeps the set beside the document, not inside it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retired: Vec<String>,
}

/// One entry of a stored image's media list: an id, or the `[id, bytes]` pair an earlier image
/// wrote beside it. The payload of the older form is dropped on decode: an id is what an image has
/// to carry, and the bytes are the store's.
#[derive(Deserialize)]
#[serde(untagged)]
enum MediaName {
    Id(u32),
    Legacy((u32, Vec<u8>)),
}

fn media_ids<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u32>, D::Error> {
    let names = Vec::<MediaName>::deserialize(deserializer)?;
    Ok(names
        .into_iter()
        .map(|name| match name {
            MediaName::Id(id) => id,
            MediaName::Legacy((id, payload)) => {
                // The payload stays with the room's store; the image keeps only the id.
                let _ = payload.len();
                id
            }
        })
        .collect())
}

impl Snapshot {
    /// The wire/disk form. JSON is the seam: a cabinet blob, a file or a relay frame carry the same
    /// bytes, and the layouts are the model's and the change sets' own `serde` forms.
    pub fn encode(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(self)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        serde_json::from_slice(bytes)
    }

    /// Number of change sets the image replays. A compaction resets it to zero.
    pub fn journal_len(&self) -> usize {
        self.journal.len()
    }

    /// Rebuild the room this image was taken from, with a placeholder for every payload the image
    /// names. A host that keeps media in a store restores through [`restore_with`](Self::restore_with).
    pub fn restore(self) -> Result<Session, Reject> {
        Session::restore(self)
    }

    /// Rebuild the room and install the payloads `media` holds for the ids the image names. An id
    /// the source does not hold stays a placeholder, because an upload may land after the image.
    pub fn restore_with(self, media: impl IntoIterator<Item = (u32, Vec<u8>)>) -> Result<Session, Reject> {
        Session::restore_with_media(self, media)
    }

    /// Persist the image through the host's sink.
    pub fn save_to<S: CommitSink>(&self, sink: &mut S) -> Result<(), SnapshotError<S::Error>> {
        let bytes = self.encode().map_err(SnapshotError::Encode)?;
        sink.save(&bytes).map_err(SnapshotError::Sink)
    }

    /// Read the last image the host stored, if any. It is decoded but not replayed; call
    /// [`restore`](Self::restore) for that.
    pub fn load_from<S: CommitSink>(sink: &S) -> Result<Option<Snapshot>, SnapshotError<S::Error>> {
        match sink.load().map_err(SnapshotError::Sink)? {
            Some(bytes) => Ok(Some(Snapshot::decode(&bytes).map_err(SnapshotError::Encode)?)),
            None => Ok(None),
        }
    }
}

/// Persist `session`'s current image through `sink`.
pub fn save_session<S: CommitSink>(session: &Session, sink: &mut S) -> Result<(), SnapshotError<S::Error>> {
    session.snapshot().save_to(sink)
}

/// Load and replay the last image the host stored, if any.
pub fn load_session<S: CommitSink>(sink: &S) -> Result<Option<Session>, SnapshotError<S::Error>> {
    Snapshot::load_from(sink)?.map(Session::restore).transpose().map_err(SnapshotError::Session)
}
