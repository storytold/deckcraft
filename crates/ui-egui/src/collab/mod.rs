//! The collaboration session the host bridge hands the app (§6 of the cabinet integration).
//!
//! The page that embeds DeckCraft sends one `<app>:session` message with the room's `sessionId`,
//! its `wsUrl` and a `token` (and the role it granted). This module is the typed form of that
//! message, adapter-free like [`crate::presence`]: the desktop app and the web bridge both parse
//! it, and the transport that dials the url lives above this crate.
//!
//! Nothing here dials, stores or logs a token. The parse refuses a token that also appears in the
//! url (the cabinet contract keeps it out of URLs), and an unknown role is a refused message
//! rather than a silent default. A single-user app never parses a session and is unchanged.

use egui::Color32;
use serde_json::Value;

use crate::presence::{LinkState, Participant, ParticipantRole, PresenceView};

#[cfg(feature = "collab")]
pub mod capture;
#[cfg(feature = "collab")]
pub mod live;

/// The message the host bridge sends; the app id is the literal prefix (see `INTEGRATION.md` §6).
pub const SESSION_MESSAGE: &str = "deckcraft:session";

/// The longest token accepted. The cabinet's tickets are short; this only bounds a hostile page.
pub const MAX_TOKEN_LEN: usize = 8192;

/// A collaboration session the host bridge handed the app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostSession {
    /// The cabinet's room id; the transport authenticates this document.
    pub session_id: String,
    /// The sync server's WebSocket endpoint (`ws://` or `wss://`).
    pub ws_url: String,
    /// The cabinet's ticket. Never logged and never part of the url.
    pub token: String,
    /// The role the page granted the local user.
    pub role: ParticipantRole,
    /// The author the page names (`?author=`), when it names one.
    pub actor: Option<String>,
    /// The display name, when the page sends one.
    pub name: Option<String>,
}

impl HostSession {
    /// The typed form of a session message object. `None` means the object is not a session
    /// message at all (another `type`, or no `type`), so a listener can pass it on.
    pub fn parse_message(value: &Value) -> Option<Result<Self, String>> {
        let kind = value.get("type")?.as_str()?;
        if kind != SESSION_MESSAGE && kind != "session" {
            return None;
        }
        Some(Self::parse(value))
    }

    /// Read the message's fields: `sessionId`, `wsUrl`, `token`, `role`, and optionally `actor`
    /// (or `author`) and `name`. Both camelCase (the contract) and snake_case are accepted.
    pub fn parse(value: &Value) -> Result<Self, String> {
        let session_id = string(value, &["sessionId", "session_id"]).ok_or("the session message has no sessionId")?;
        let ws_url = string(value, &["wsUrl", "ws_url", "url"]).ok_or("the session message has no wsUrl")?;
        let token = string(value, &["token"]).ok_or("the session message has no token")?;
        let role = string(value, &["role"]).ok_or("the session message has no role")?;
        let actor = string(value, &["actor", "author"]).filter(|value| !value.is_empty());
        let name = string(value, &["name", "display"]).filter(|value| !value.is_empty());
        Self::from_parts(session_id, ws_url, token, &role, actor, name)
    }

    /// Build and validate one session. The desktop's `DECKCRAFT_COLLAB_SESSION` environment
    /// variable uses the same constructor, so the two entry points cannot drift.
    pub fn from_parts(
        session_id: impl Into<String>,
        ws_url: impl Into<String>,
        token: impl Into<String>,
        role: &str,
        actor: Option<String>,
        name: Option<String>,
    ) -> Result<Self, String> {
        let session_id = session_id.into();
        let ws_url = ws_url.into();
        let token = token.into();
        if session_id.is_empty() {
            return Err("the session has no id".into());
        }
        if token.is_empty() || token.len() > MAX_TOKEN_LEN {
            return Err("the ticket is empty or too long".into());
        }
        if !(ws_url.starts_with("ws://") || ws_url.starts_with("wss://")) {
            return Err("the sync url is not a WebSocket endpoint".into());
        }
        if ws_url.contains(&token) {
            return Err("the ticket must not travel in the sync url".into());
        }
        let role = parse_role(role)?;
        Ok(Self { session_id, ws_url, token, role, actor, name })
    }

    /// The name the local row shows: the page's name, else the author, else "Me".
    pub fn display_name(&self) -> String {
        self.name.clone().or_else(|| self.actor.clone()).unwrap_or_else(|| "Me".into())
    }

    /// The actor id presence is keyed by: the author, else the name, else "me".
    pub fn local_actor(&self) -> String {
        self.actor.clone().or_else(|| self.name.clone()).unwrap_or_else(|| "me".into())
    }

    /// The participants projection while the socket is still connecting: the local row and the
    /// connection state in the pane's existing status line. The role is the one the page granted.
    pub fn connecting_view(&self) -> PresenceView {
        let actor = self.local_actor();
        let color = Color32::from_rgb(0x3b, 0x82, 0xf6);
        let me = Participant { actor: actor.clone(), name: self.display_name(), role: self.role, color, slide: None, focus: None };
        PresenceView {
            enabled: true,
            status: LinkState::Connecting,
            version: 0,
            may_write: self.role != ParticipantRole::Viewer,
            me: Some(actor),
            participants: vec![me],
            marks: Vec::new(),
        }
    }
}

/// Put the room's document in front of the user: a peer's accepted set, the welcome snapshot or
/// the rollback after a refused edit replaces whatever this side had. The engine's history goes
/// with the replaced document (its undo would restore objects of the old one), and the selection
/// is clipped to what the new document has.
pub fn adopt_document(app: &mut crate::SlideApp, document: &std::sync::Arc<deckcraft_model::Presentation>) {
    let Some(d) = app.session.active_mut() else { return };
    if std::sync::Arc::ptr_eq(&d.doc, document) {
        return;
    }
    d.doc = document.clone();
    d.revision = d.revision.saturating_add(1);
    d.history = Default::default();
    d.composition = None;
    let slides = d.doc.slides.len();
    d.selection.slide = d.selection.slide.min(slides.saturating_sub(1));
    d.selection.slides.clear();
    d.selection.target = deckcraft_engine::Target::Slides;
    let Some(slide) = d.doc.slides.get(d.selection.slide) else { return };
    let shapes = &slide.shapes;
    d.selection.shapes.retain(|id| deckcraft_model::find_shape(shapes, *id).is_some());
    d.selection.text = None;
    d.selection.cells = None;
}

fn parse_role(role: &str) -> Result<ParticipantRole, String> {
    match role {
        "owner" => Ok(ParticipantRole::Owner),
        "editor" => Ok(ParticipantRole::Editor),
        "viewer" | "commenter" => Ok(ParticipantRole::Viewer),
        other => Err(format!("unknown session role `{other}`")),
    }
}

fn string(value: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| value.get(*key).and_then(Value::as_str).map(str::to_owned))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn message() -> Value {
        json!({
            "type": SESSION_MESSAGE,
            "sessionId": "deck-42",
            "wsUrl": "wss://sync.example/ws",
            "token": "ticket-abc",
            "role": "editor",
            "author": "ada@example.com",
            "name": "Ada",
        })
    }

    #[test]
    fn a_session_message_is_read_into_the_typed_form() {
        let session = HostSession::parse_message(&message()).expect("a session message").expect("it parses");
        assert_eq!(session.session_id, "deck-42");
        assert_eq!(session.ws_url, "wss://sync.example/ws");
        assert_eq!(session.role, ParticipantRole::Editor);
        assert_eq!(session.local_actor(), "ada@example.com");
        assert_eq!(session.display_name(), "Ada");
        assert!(session.connecting_view().enabled);
        assert_eq!(session.connecting_view().status, LinkState::Connecting);
    }

    #[test]
    fn a_message_of_another_kind_is_passed_on() {
        assert!(HostSession::parse_message(&json!({"type": "deckcraft:open"})).is_none());
        assert!(HostSession::parse_message(&json!({"no": "type"})).is_none());
    }

    #[test]
    fn a_ticket_in_the_url_is_refused() {
        let mut value = message();
        value["wsUrl"] = json!("wss://sync.example/ws?token=ticket-abc");
        let error = HostSession::parse(&value).expect_err("the ticket must stay out of the url");
        assert!(error.contains("url"), "{error}");
    }

    #[test]
    fn an_unknown_role_is_refused_instead_of_defaulted() {
        let mut value = message();
        value["role"] = json!("admin");
        assert!(HostSession::parse(&value).is_err(), "only the contract's roles are accepted");
    }

    #[test]
    fn a_plain_ws_url_is_accepted_too() {
        let mut value = message();
        value["wsUrl"] = json!("ws://127.0.0.1:8090/ws");
        assert!(HostSession::parse(&value).is_ok());
    }

    #[test]
    fn a_non_websocket_url_is_refused() {
        let mut value = message();
        value["wsUrl"] = json!("https://sync.example/ws");
        assert!(HostSession::parse(&value).is_err());
    }
}
