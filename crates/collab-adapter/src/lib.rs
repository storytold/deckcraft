//! DeckCraft live-collaboration adapter: the application side of the RFC-0020 contracts.
//!
//! The crate owns the document seam and the data half of the wire; the sockets are a [`Link`].
//! A [`ChangeSet`] is the unit of collaboration: it is ordered by the version its author wrote
//! against, and both the authoritative [`Session`] and a replica run it through the same
//! `Session::apply` path, so the result does not depend on who applied it. Slides and shapes are
//! addressed by a session-stable [`SlideKey`]/[`ShapeKey`], never by a position, and every
//! operation delegates to a `deckcraft-engine` command so the model is edited exactly as the
//! single-user path edits it.
//!
//! Two text paths share the seam: a whole-body replacement (`TextSet`, `CellSet`) and
//! offset-addressed edits — `TextInsert`/`TextDelete`, run formatting (`TextFormat`) and the
//! table-cell variants (`CellInsert`/`CellDelete`/`CellFormat`). Behind the offset address the
//! session keeps a replicated character sequence in the shared `craft_crdt::CrdtText` engine
//! ([`texts::TextStore`]): an offset is resolved against the characters visible at the author's
//! base, a deletion tombstones the ids it named, and an insertion is placed before its base
//! successor. A concurrent insertion inside a deleted or formatted span therefore survives as its
//! own run instead of being swallowed. A slide's speaker notes are addressed by their own
//! `TextId` too. When a structural step removed the addressed object, a refused text step carries
//! its typed copy back to its author (RFC-0020 guarantee 1). Per-actor undo and redo are journal
//! moves that restore the exact before/after image of the objects a step touched. The
//! structured-command half of the two-model session is the room's [`LockTable`]: a TTL'd,
//! refreshable scope lock keyed on the session, which a structural step must hold and which text
//! never takes. Presence is ephemeral latest-wins state with a [`PresenceFrame`] the relay passes
//! through opaque; the socket and the host projection live outside this crate.
//!
//! A change set is applied to a copy of the presentation and kept only if every operation
//! succeeds, so a refused set leaves the document and the version untouched. A [`Snapshot`] is the
//! serialisable image of a room — base document, journal and the cabinet etag — and [`Host`] is the
//! transport seam that turns frames into session calls. [`transport`] adds the shared envelope, the
//! [`Client`] state machine with its reconnect and pending queue, the [`RoomServer`] dispatch and
//! the native and browser [`WsLink`]s; the token's signing keys stay with the host.
//!
//! The shared `craft-live` contract now exists, so [`ContractSession`] presents the room through
//! `craft_live::Session` and `craft_live::Presence`: a change set crosses the contract as the
//! opaque body and reaches the same room, while the internal seam stays the compatibility layer
//! for the calls the contract does not express yet. Grouping and z-order resolve through the
//! shared `craft_structure::Tree`, and the wire's [`Place`]/[`ZOrder`] are the contract's own
//! types instantiated with the slide-scoped `ShapeKey` (`b257afb4`, storytold/craft-libs#8547):
//! the contract's `serde` feature carries the wire vocabulary and its generic key parameter keeps
//! the JSON (see `docs/collab/adapters.md`). The pin is the ADR-0016 §3 fork rule
//! (`copoka/craft-libs`): `craft-live`, `craft-crdt` and `craft-live-relay` at `83724dbd`, the
//! union of #8139/#8201, and `craft-structure` at `b257afb4` until #8547 lands.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

mod contract;
mod history;
mod host;
mod keys;
mod live;
mod locks;
mod media;
mod ops;
mod presence;
mod session;
mod snapshot;
mod texts;
mod transport;

pub use contract::{Class, Commit, CommitError, Committed, RecoveredText, Reject, RejectCode, Role, RoleGate, Scope};
pub use host::{Host, HostFrame, Peer};
pub use keys::{ShapeKey, SlideKey};
pub use live::{ContractSession, adapter_role, live_role, presence_kind};
pub use locks::{HeldLock, LockError, LockTable};
pub use media::{MAX_MEDIA_BYTES, MediaBlob, MediaError, MediaFetch, MediaUrl, media_fetch};
#[cfg(not(target_arch = "wasm32"))]
pub use media::{MediaConnect, MediaLink, media_fetch_over};
pub use ops::{
    AnimationEdit, AnimationOptionsValue, AnimationTimingValue, Arrange, CellAlignValue, CellBordersValue, CellFillValue, CellKey, CellMarginsValue,
    ChangeSet, ChartDataValue, ChartOptionsValue, ChartSeriesData, ChartType, EffectChange, EffectsValue, FillValue, HistoryMove, Op, Origin, Place,
    RunFormat, SlideTransition, SmartArtChange, TableOptionsValue, TableProperty, TableStructure, ZOrder,
};
pub use presence::{Presence, PresenceEntry, PresenceFrame, PresenceKind, PresenceRemoval};
pub use session::{Applied, AppliedRecord, Session};
pub use snapshot::{CommitSink, Snapshot, SnapshotError, load_session, save_session};
#[cfg(all(feature = "ws", not(target_arch = "wasm32")))]
pub use transport::NativeDial;
#[cfg(all(feature = "ws", not(target_arch = "wasm32")))]
pub use transport::ReadWrite;
#[cfg(feature = "ws")]
pub use transport::WsLink;
#[cfg(not(target_arch = "wasm32"))]
pub use transport::accept_key;
pub use transport::{
    APP, Audience, AuthError, Authenticator, Claims, Client, ClientEvent, ClientMsg, Delivery, Dial, Endpoint, HostMsg, JwtAuthenticator, JwtClaims,
    Link, LinkError, LinkEvent, MAX_TOKEN_LEN, RETRY_BASE_MS, RETRY_CAP_MS, RelayEndpoint, RelayEvent, RelayHost, RelayMsg, RelayService,
    RelayStatus, RelayUrl, RoomServer, Route, ServerMsg, Status, Token, WireError, retry_delay,
};
