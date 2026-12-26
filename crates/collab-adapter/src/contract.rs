//! The RFC-0020 seam in the contract's own vocabulary.
//!
//! [`Class`], [`Scope`], [`Role`]/[`RoleGate`] and [`Commit`] are the application-side answer to
//! the shared session contract: today they are implemented here so the adapter has a stable
//! surface, and when the `craft-libs` trait lands it wraps this seam instead of re-cutting it.
//! Nothing here is on the wire: a wire change needs the contract, not a local type.

use serde::{Deserialize, Serialize};

use crate::keys::{ShapeKey, SlideKey};
use crate::ops::CellKey;

/// The RFC's per-operation classification. A command may apply on any base; a structural step
/// needs the head its author wrote against, because its place in the slide list is part of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Class {
    Command,
    Structural,
}

impl Class {
    pub fn is_structural(self) -> bool {
        self == Class::Structural
    }
}

/// What a lock in the session's lock table keys on. The session contract owns the table; the
/// adapter only names the object, so the string stays opaque here.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Scope(String);

impl Scope {
    /// A scope named by the shared contract. The string is opaque to the relay; the adapter maps
    /// it back to a [`Scope`] so a contract submission and an internal step gate on one key.
    pub fn named(value: impl Into<String>) -> Self {
        Scope(value.into())
    }

    /// A step on the slide list itself (insert at an index, reorder).
    pub fn presentation() -> Self {
        Scope("presentation".into())
    }

    /// A step that changes one slide's own content.
    pub fn slide(key: SlideKey) -> Self {
        Scope(format!("slide:{}", key.0))
    }

    /// A step on one object inside a slide.
    pub fn shape(key: ShapeKey) -> Self {
        Scope(format!("shape:{}.{}", key.slide, key.shape))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What a participant may do. The backend enforces it; the UI may mirror it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Role {
    Owner,
    Editor,
    Viewer,
}

impl Role {
    pub fn may_write(self) -> bool {
        matches!(self, Role::Owner | Role::Editor)
    }

    pub fn may_close(self) -> bool {
        self == Role::Owner
    }

    /// The host contract names `commenter`; DeckCraft has no comment permission, so a commenter
    /// is a viewer, never an editor (adapters.md, surface 2).
    pub fn from_host(role: &str) -> Role {
        match role {
            "owner" => Role::Owner,
            "editor" => Role::Editor,
            _ => Role::Viewer,
        }
    }
}

/// The check a hub runs before an operation reaches the engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoleGate(Role);

impl RoleGate {
    pub fn new(role: Role) -> Self {
        RoleGate(role)
    }

    pub fn role(self) -> Role {
        self.0
    }

    pub fn check_write(self) -> Result<(), Reject> {
        if self.0.may_write() { Ok(()) } else { Err(Reject::forbidden("a viewer cannot edit the deck")) }
    }
}

impl From<Role> for RoleGate {
    fn from(role: Role) -> Self {
        RoleGate::new(role)
    }
}

/// Why a change set was refused. `hint` is the head the author should retry against.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RejectCode {
    Forbidden,
    Stale,
    Invalid,
    Dead,
    /// Undo would overwrite a later edit by someone else: the object no longer holds what the
    /// actor's step left, so the step is refused instead of taking their change back.
    UndoConflict,
    /// A structural step arrived without the scope lock its author needed (RFC-0020, the
    /// structured-command path). Retry once the holder releases or its TTL expires.
    Locked,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reject {
    pub code: RejectCode,
    pub message: String,
    pub retryable: bool,
    pub hint: Option<u64>,
    /// The text an operation carried when its target was removed (RFC-0020 guarantee 1). The
    /// authoritative room refuses the step and keeps its document; the originator gets the text
    /// back to paste somewhere else, so typing that lost the race is not thrown away.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovered: Option<RecoveredText>,
}

/// A copy of text whose target disappeared. It is never applied to another object. `cell` names
/// the table cell when a cell's typed text was refused (the shape stays alive, the cell or its
/// table did not).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveredText {
    pub shape: ShapeKey,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cell: Option<CellKey>,
    pub text: String,
}

impl Reject {
    pub fn forbidden(message: impl Into<String>) -> Self {
        Reject { code: RejectCode::Forbidden, message: message.into(), retryable: false, hint: None, recovered: None }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Reject { code: RejectCode::Invalid, message: message.into(), retryable: false, hint: None, recovered: None }
    }

    /// The step was authored against another head; refetch and retry against `hint`.
    pub fn stale(message: impl Into<String>, hint: u64) -> Self {
        Reject { code: RejectCode::Stale, message: message.into(), retryable: true, hint: Some(hint), recovered: None }
    }

    /// The addressed object is gone for good; a retry cannot help.
    pub fn dead(message: impl Into<String>) -> Self {
        Reject { code: RejectCode::Dead, message: message.into(), retryable: false, hint: None, recovered: None }
    }

    /// Undo met a later change on the same object by another participant (RFC-0020, per-user
    /// undo): the undo is refused and their edit stays.
    pub fn undo_conflict(message: impl Into<String>) -> Self {
        Reject { code: RejectCode::UndoConflict, message: message.into(), retryable: false, hint: None, recovered: None }
    }

    /// A structural step needs a scope lock the author has not taken (or another session holds).
    /// Retry after the holder releases or the lock expires; the document did not move.
    pub fn locked(message: impl Into<String>) -> Self {
        Reject { code: RejectCode::Locked, message: message.into(), retryable: true, hint: None, recovered: None }
    }

    /// Carry the typed text back to its author (guarantee 1).
    pub fn with_recovered(mut self, copy: RecoveredText) -> Self {
        self.recovered = Some(copy);
        self
    }
}

/// The cabinet handshake: the etag this session last accepted from the file store.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Commit {
    etag: Option<String>,
}

/// The `.pptx` the cabinet accepts, with the version it was built from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Committed {
    pub bytes: Vec<u8>,
    pub version: u64,
    pub etag: String,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CommitError {
    /// The file changed outside the session (`409`): offer a copy, never an overwrite.
    #[error("the file changed outside the session (409): expected {expected:?}, current {current:?}")]
    Conflict { expected: Option<String>, current: Option<String> },
    #[error("could not build the .pptx: {0}")]
    Build(String),
}

impl Commit {
    pub fn new(etag: Option<String>) -> Self {
        Commit { etag }
    }

    pub fn etag(&self) -> Option<&str> {
        self.etag.as_deref()
    }

    /// A commit with an expected etag is a compare-and-set. `None` means "the caller holds no
    /// token": it matches only while the session has not stored an etag. After `accept` the
    /// session's `etag()` is the token to pass on later commits; passing `None` again is a
    /// conflict, not a claim of sole ownership.
    pub fn check(&self, expected: Option<&str>) -> Result<(), CommitError> {
        if expected == self.etag() {
            Ok(())
        } else {
            Err(CommitError::Conflict { expected: expected.map(str::to_string), current: self.etag.clone() })
        }
    }

    pub fn accept(&mut self, etag: impl Into<String>) {
        self.etag = Some(etag.into());
    }
}
