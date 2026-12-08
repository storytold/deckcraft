//! DeckCraft live-collaboration adapter: the application side of the RFC-0020 contracts.
//!
//! The transport and the authoritative room live elsewhere; this crate owns the document seam.
//! A [`ChangeSet`] is the unit of collaboration: it is ordered by the version its author wrote
//! against, and both the authoritative [`Session`] and a replica run it through the same
//! `Session::apply` path, so the result does not depend on who applied it. Slides and shapes are
//! addressed by a session-stable [`SlideKey`]/[`ShapeKey`], never by a position, and every
//! operation delegates to a `deckcraft-engine` command so the model is edited exactly as the
//! single-user path edits it.
//!
//! Two text paths share the seam: a whole-body replacement (`TextSet`, `CellSet`) and
//! offset-addressed edits — `TextInsert`/`TextDelete`, run formatting (`TextFormat`) and the
//! table-cell variants (`CellInsert`/`CellDelete`/`CellFormat`) — that the session rebases
//! against its journal, so concurrent typing and formatting at one offset converge without a
//! lock. When a structural step removed the addressed object, a refused text step carries its
//! typed copy back to its author (RFC-0020 guarantee 1). Grouping, media, undo, presence
//! transport and the `Texts` engine arrive with the `craft-libs` contracts; until those land this
//! is a preliminary surface, not a pin (see `docs/collab/adapters.md`).
//!
//! A change set is applied to a copy of the presentation and kept only if every operation
//! succeeds, so a refused set leaves the document and the version untouched.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

mod contract;
mod keys;
mod ops;
mod presence;
mod session;
mod texts;

pub use contract::{Class, Commit, CommitError, Committed, RecoveredText, Reject, RejectCode, Role, RoleGate, Scope};
pub use keys::{ShapeKey, SlideKey};
pub use ops::{CellKey, ChangeSet, Op, Origin, RunFormat};
pub use presence::{Presence, PresenceEntry, PresenceKind};
pub use session::{Applied, Session};
