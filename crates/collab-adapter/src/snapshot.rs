//! Durable snapshots: a serialisable image of the base document and the journal behind a sink.
//!
//! The authoritative room cannot grow its journal forever, and a restarting room should not have
//! to replay every set from the opened file. A [`Snapshot`] captures the document the journal
//! starts from (the opened file, or a later compaction point), that base's version, the accepted
//! change sets after it and the version they reach, plus the cabinet etag. [`Session::restore`]
//! rebuilds the room by replaying the journal onto the stored base, so the derived state — the
//! replicated [`Texts`](crate::texts) sequence and the per-actor undo stacks — is rebuilt exactly
//! as a live room rebuilds it, not trusted from bytes.
//!
//! The adapter never touches the file system. A [`CommitSink`] is the host's durable store (the
//! cabinet, or the desktop "save" path); the room hands it encoded bytes and reads them back. That
//! keeps the seam transport-neutral: the same bytes travel to the cabinet, sit on disk, or are
//! handed to a joining peer by the web host bridge.

use std::fmt;

use deckcraft_model::Presentation;
use serde::{Deserialize, Serialize};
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
    /// Embedded media payloads, keyed by `MediaId`, carried beside the model because
    /// `MediaItem.data` is `#[serde(skip)]`; without them a restored image would export as a
    /// placeholder.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub media: Vec<(u32, Vec<u8>)>,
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

    /// Rebuild the room this image was taken from. See [`Session::restore`].
    pub fn restore(self) -> Result<Session, Reject> {
        Session::restore(self)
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
