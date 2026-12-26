//! The live room driver both applications share: a joined session over a socket, ticked by the
//! application. It sits above the adapter and below the two shells (`apps/deckcraft` and
//! `apps/deckcraft-web`), so the desktop and the browser run one pump and its tests never sleep.
//!
//! A launch without a session is the single-user editor: [`SessionPump::tick`] returns `None` and
//! changes nothing, so the desktop's in-process room keeps its own cycle. When the cabinet embeds
//! DeckCraft (`?host=parent`), the host bridge hands the app a [`HostSession`] instead: this module
//! turns it into a transport [`Client`] over the platform's WebSocket link (the adapter supplies
//! the native socket or the browser `WebSocket` under one name), announces the reader's state only
//! when it changes, and reads the room on a fixed cadence. The pump is time-free — the caller
//! passes the elapsed time.
//!
//! Nothing here changes the wire or the adapter's envelope: the feed is the adapter's existing
//! `Client`, and the presence kinds are the ones the in-process room already projects. A
//! single-user app has no session, no pump, and its participants pane stays exactly as it was.
//!
//! The document travels the same socket as the presence. The feed keeps a replica of the room —
//! the [`CollabSession`] the welcome snapshot builds — and every accepted set reaches it. A local
//! command is captured exactly as the in-process room captures it (`super::capture`), proved
//! against a replica of its own document, and submitted: a command-class set goes at once, a
//! structural one after the room grants the scopes it touches. A refusal — a stale base, a held
//! lock, an operation the adapter cannot carry — puts the replica's document back into the
//! engine, so nothing is shared half-way and nothing local survives silently.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use super::HostSession;
use crate::SlideApp;
use crate::presence::{LinkState, Participant, ParticipantRole, PresenceView, RemoteMark};
use deckcraft_collab_adapter::{
    ChangeSet, Client, ClientEvent, Endpoint, Link, LinkEvent, MediaError, MediaFetch, MediaUrl, Op, PresenceFrame, PresenceKind, Role, Scope,
    Session as CollabSession, Status, Token, media_fetch,
};
use deckcraft_engine::{DocState, Target};
use deckcraft_geom::Point;
use deckcraft_model::Presentation;
use egui::Color32;
use serde_json::{Value, json};

#[cfg(not(target_arch = "wasm32"))]
use deckcraft_collab_client::{Endpoint as ClientEndpoint, Tls};

/// The deployment's trust bundle: a PEM file of the roots a `wss://` dial verifies the listener's
/// chain against. The desktop reads it once per room; a plain `ws://` session never needs it.
pub const ROOTS_ENV: &str = "DECKCRAFT_COLLAB_ROOTS";

/// How often the room is read while the reader's state has not moved. Presence is ephemeral and
/// never journaled, so a quarter of a second is fresh enough and cheap without a push transport.
pub const ROOM_INTERVAL: Duration = Duration::from_millis(250);

/// One participant the room knows, in the app's own vocabulary.
#[derive(Clone, Debug, PartialEq)]
pub struct RoomRow {
    pub actor: String,
    pub name: String,
    pub role: ParticipantRole,
    /// The 0-based slide the participant is on, when it has published one.
    pub slide: Option<u64>,
    pub shapes: Vec<u32>,
    pub cursor: Option<Cursor>,
}

/// The text caret one participant published, in slide coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cursor {
    pub slide: u64,
    pub x: f64,
    pub y0: f64,
    pub y1: f64,
}

/// The local state a tick announces. Publishing is change-gated on it, so a still reader costs
/// nothing; a slide turn, a selection change or a caret move is one presence frame.
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub slide: u64,
    pub shapes: Vec<u32>,
    pub cursor: Option<Cursor>,
}

/// The room as the transport sees it, for the participants pane.
#[derive(Clone, Debug, PartialEq)]
pub struct RoomSnapshot {
    pub me: RoomRow,
    pub peers: Vec<RoomRow>,
    pub version: u64,
}

/// What a joined session owes the driver.
pub trait RoomFeed {
    /// The local participant the row shows before the first room read.
    fn local(&self) -> RoomRow;

    /// The transport's connection state, which the pane's status line shows.
    fn status(&self) -> Status;

    /// Advance the socket: dial, retry, and drain the frames that arrived since the last tick.
    fn drive(&mut self, elapsed_ms: u64) -> Result<(), String>;

    /// Publish the local state. `Ok(false)` means the transport is not live yet and sent nothing:
    /// presence is ephemeral, so the caller must publish again once the room is up rather than
    /// record the state as already announced.
    fn publish(&mut self, state: &State) -> Result<bool, String>;

    /// Everybody's latest presence, the local participant excluded.
    fn read_room(&self) -> Result<RoomSnapshot, String>;

    /// The room's document as the replica holds it, when this feed carries one.
    fn document(&self) -> Option<Arc<Presentation>> {
        None
    }

    /// The replica's document when it moved since the last call, so the caller adopts it. A
    /// refusal moves it too: the caller puts the room's document back over the refused edit.
    fn take_changed(&mut self) -> Option<Arc<Presentation>> {
        None
    }

    /// Whether nothing of this side's own is waiting for the room. A caller submits an edit only
    /// while this is true, so two sets are not in flight over one document.
    fn idle(&self) -> bool {
        true
    }

    /// Submit one local edit's operations: a command-class set at once, a structural one after
    /// the room grants the scopes it touches.
    fn submit(&mut self, _ops: Vec<Op>) -> Result<(), String> {
        Err("this feed carries no document".into())
    }

    /// Submit one local edit whose step names payloads that must reach the room's media store
    /// first (`(id, content_type, bytes)`). The feed uploads them and sends the set only once the
    /// store accepted every one; a refusal rolls this side back like any refused set. A feed
    /// without a media route refuses a non-empty upload.
    fn submit_media(&mut self, ops: Vec<Op>, uploads: Vec<(u32, String, Vec<u8>)>) -> Result<(), String> {
        if uploads.is_empty() { self.submit(ops) } else { Err("this feed has no media store".into()) }
    }

    /// The room's refusal of the last set, once, so the caller can say why it rolled back.
    fn take_refusal(&mut self) -> Option<String> {
        None
    }

    /// Ask the room to move this side's history. The host moves the stack it keeps for the
    /// authenticated actor and answers with the journaled rollback every replica adopts; the
    /// caller hands in no operations, so a feed without a room refuses.
    fn history(&mut self, _undo: bool) -> Result<(), String> {
        Err("this feed carries no room history".into())
    }

    /// The room's refusal of the last history move, once, so the caller says why nothing moved.
    fn take_history_error(&mut self) -> Option<String> {
        None
    }

    /// The room's picture that did not arrive, once, so the caller says the slide is missing it
    /// rather than silently drawing a blank where the asset should be.
    fn take_media_error(&mut self) -> Option<String> {
        None
    }
}

/// What one tick did.
#[derive(Debug, Default)]
pub struct Step {
    /// The local state was published: the reader turned a page, moved the selection or the caret.
    pub published: bool,
    /// The room when the read interval elapsed, or why the read (or a publish) failed. A failed
    /// publish is reported here so the pane says why instead of claiming `Synced`.
    pub room: Option<Result<RoomSnapshot, String>>,
    /// The transport's state after the tick; the app maps it to `LinkState`.
    pub status: Option<Status>,
    /// The replica moved and the application adopted its document.
    pub adopted: bool,
    /// A local edit was not shared and the room's document was put back over it.
    pub restored: bool,
}

/// The live room of one open document: a joined session, its read cadence and the last state it
/// announced.
pub struct RoomPump {
    feed: Box<dyn RoomFeed>,
    since_room: Duration,
    state: Option<State>,
}

impl RoomPump {
    /// Drive `feed`. The first tick reads the room at once, because the interval starts due.
    pub fn new(feed: Box<dyn RoomFeed>) -> Self {
        Self { feed, since_room: ROOM_INTERVAL, state: None }
    }

    /// Advance by `elapsed`: drive the socket, publish `state` if it changed, and read the room
    /// when the interval is due. A publish failure stops the read and comes back in `Step::room`,
    /// so the caller can show it rather than let the pane stay `Synced`.
    pub fn tick(&mut self, elapsed: Duration, state: State) -> Step {
        let mut step = Step::default();
        let elapsed_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
        if let Err(reason) = self.feed.drive(elapsed_ms) {
            step.status = Some(Status::Error { message: reason.clone(), retryable: true });
            step.room = Some(Err(reason));
            return step;
        }
        self.since_room = self.since_room.saturating_add(elapsed);
        let due = self.since_room >= ROOM_INTERVAL;
        if due {
            self.since_room = Duration::ZERO;
        }
        // Presence is ephemeral: the room forgets a peer when its socket retires, so a socket that
        // is not live drops what this side believed it announced and the state is said again once
        // the room answers `Welcome`.
        if !self.feed.status().is_live() {
            self.state = None;
        }
        if self.state.as_ref() != Some(&state) {
            match self.feed.publish(&state) {
                Ok(true) => {
                    self.state = Some(state.clone());
                    step.published = true;
                }
                // Not live yet: nothing left this side, so the next tick tries again.
                Ok(false) => {}
                Err(reason) => {
                    step.status = Some(Status::Error { message: reason.clone(), retryable: true });
                    step.room = Some(Err(reason));
                    return step;
                }
            }
        }
        if due {
            step.room = Some(self.feed.read_room().map(|room| with_local_state(room, &state)));
        }
        step.status = Some(self.feed.status());
        step
    }

    /// The feed, for the document half: the replica, the refusal and the submit path.
    pub fn feed(&self) -> &dyn RoomFeed {
        &*self.feed
    }

    /// The feed, mutable, for the document half.
    pub fn feed_mut(&mut self) -> &mut dyn RoomFeed {
        &mut *self.feed
    }
}

/// A structural set waiting for the room's scope locks. The operations, not the set, are kept: the
/// set is built when the last lock is granted, so its base is the head at the moment it travels.
struct Outgoing {
    ops: Vec<Op>,
    need: BTreeSet<Scope>,
}

/// One local edit waiting for the payloads its step names to reach the room's media store before
/// the set travels. `pending` holds each payload's bytes by id until the store accepts them, so
/// the replica can install them when the accepted set creates its media entry.
struct PendingUpload {
    ops: Vec<Op>,
    pending: BTreeMap<u32, Vec<u8>>,
}

/// The room's pictures by id: the route, the transport that fetches one and the payloads this feed
/// already holds. A welcome snapshot names an asset and never carries its bytes, so a joining
/// replica asks for each id once and installs the answer into the document it restored. The held
/// payloads survive a reconnect and seed the next restore, and a failed id is not retried inside
/// the same session, so a room whose store is down cannot turn the pump into a request loop.
struct MediaSide {
    fetch: Option<Box<dyn MediaFetch>>,
    /// Payloads by id, kept for the replica's next restore and for the media-store upload.
    held: BTreeMap<u32, Vec<u8>>,
    /// Held ids already handed to the current replica.
    installed: BTreeSet<u32>,
    /// Ids requested and not answered yet.
    asking: BTreeSet<u32>,
    /// Ids the room refused or the transport failed, until the next reconnect.
    failed: BTreeSet<u32>,
    /// The last failed id and why, until the caller shows it.
    error: Option<String>,
}

impl MediaSide {
    fn new(session: &HostSession) -> Self {
        let fetch = MediaUrl::from_sync(&session.ws_url, &session.session_id).ok().map(|url| media_fetch(url, Token::new(&session.token)));
        Self { fetch, held: BTreeMap::new(), installed: BTreeSet::new(), asking: BTreeSet::new(), failed: BTreeSet::new(), error: None }
    }

    /// Hand every held payload the replica now names to the document. Returns whether a payload
    /// reached it (the caller adopts the moved document).
    fn install_held(&mut self, replica: &mut Option<CollabSession>) -> bool {
        let Some(replica) = replica.as_mut() else { return false };
        let pending: Vec<u32> = self.held.keys().copied().filter(|id| !self.installed.contains(id)).collect();
        let mut reached = false;
        for id in pending {
            if let Some(bytes) = self.held.get(&id).cloned()
                && replica.install_media(id, bytes)
            {
                self.installed.insert(id);
                reached = true;
            }
        }
        reached
    }

    /// Start one upload to the room's media store; the answer arrives through [`poll_puts`](Self::poll_puts).
    fn put(&mut self, id: u32, content_type: String, bytes: Vec<u8>) -> bool {
        let Some(fetch) = self.fetch.as_mut() else { return false };
        fetch.put(id, content_type, bytes);
        true
    }

    fn poll_puts(&mut self) -> Vec<(u32, Result<(), MediaError>)> {
        self.fetch.as_mut().map(|fetch| fetch.poll_puts()).unwrap_or_default()
    }

    /// Ask for every id the snapshot names that this side does not hold and is not already asking
    /// for. A feed without a route (an address that names no asset) simply has no pictures.
    fn want(&mut self, ids: impl IntoIterator<Item = u32>) {
        let Some(fetch) = self.fetch.as_mut() else { return };
        for id in ids {
            if self.held.contains_key(&id) || self.failed.contains(&id) || !self.asking.insert(id) {
                continue;
            }
            fetch.request(id);
        }
    }

    /// A new room session may serve what the last one did not: the refusals are forgotten, the
    /// payloads this side holds are kept.
    fn reconnect(&mut self) {
        self.failed.clear();
    }

    /// Take the answers that arrived since the last tick and install them into `replica`. Returns
    /// whether a payload reached the document, so the caller adopts it.
    fn drain(&mut self, replica: &mut Option<CollabSession>) -> bool {
        let Some(fetch) = self.fetch.as_mut() else { return false };
        let mut reached = false;
        for (id, answer) in fetch.poll() {
            self.asking.remove(&id);
            match answer {
                Ok(blob) => {
                    self.held.insert(id, blob.bytes.clone());
                    if let Some(replica) = replica.as_mut()
                        && replica.install_media(id, blob.bytes)
                    {
                        self.installed.insert(id);
                        reached = true;
                    }
                }
                Err(error) => {
                    self.failed.insert(id);
                    self.error = Some(format!("the room's picture {id} did not arrive: {error}"));
                }
            }
        }
        reached
    }

    fn take_error(&mut self) -> Option<String> {
        self.error.take()
    }
}

/// A session's socket, dialed by the caller: the client state machine and the link it writes to.
///
/// The pair travels together because the identity the auth frame carries comes from the same
/// endpoint that dialed: the deployment's native `wss` client builds both from one `Endpoint`.
pub struct Joined {
    pub client: Client,
    pub link: Box<dyn Link>,
    /// The room's pictures, when the dial opened a transport the default fetch cannot speak (a
    /// `wss://` session behind the deployment's chain). `None` lets the feed derive its own: a
    /// plain `ws://` room fetches and uploads over plain HTTP, and the browser keeps its own
    /// `fetch`.
    pub media: Option<Box<dyn MediaFetch>>,
    /// The same dial again, for the reconnect: the client keeps its pending sets, only the socket
    /// is replaced. `None` leaves the feed on its own link (the adapter's), which the default
    /// connect redials itself.
    pub redial: Option<Redial>,
}

/// Opens one fresh socket for a session, without a client: what a reconnect replaces while the
/// client state machine (identity, pending sets, held scopes) stays.
pub type Redial = Box<dyn FnMut() -> Result<Box<dyn Link>, String>>;

/// How the pump opens a session's socket. `None` on [`SessionPump`] is the adapter's own
/// `WsLink` (the browser's `WebSocket` or the native plain socket); an embedding that terminates
/// `wss://` itself hands in its own dial.
pub type Dial = Box<dyn FnMut(&HostSession) -> Result<Joined, String>>;

/// The socket half of the feed: the adapter's client and the link it writes to.
pub struct ClientFeed {
    client: Client,
    link: Box<dyn Link>,
    actor: String,
    name: String,
    role: ParticipantRole,
    now: u64,
    at: u64,
    started: bool,
    version: u64,
    /// The room's document: rebuilt from the welcome snapshot and advanced by every accepted set.
    /// The application adopts it, so the two sides share one document and one version.
    replica: Option<CollabSession>,
    /// The version the replica holds.
    applied: u64,
    /// Structural sets waiting for their scope locks, oldest first.
    outbox: VecDeque<Outgoing>,
    /// Sets the room has not answered yet, oldest first, with the scopes each of them acquired.
    inflight: VecDeque<(ChangeSet, Vec<Scope>)>,
    /// Opens the next socket when the retry clock elapses. `None` keeps the one link the feed
    /// was built with (a test's channel, or an embedding that owns its own dial).
    redial: Option<Redial>,
    /// A frame the state machine handed this side while the socket was still connecting: a
    /// browser's `WebSocket` refuses a write until its `open` event, so the auth waits for it.
    held_auth: Option<Vec<u8>>,
    /// The suffix that makes each set this feed builds unique in the room.
    seq: u64,
    /// The replica moved since the caller last adopted it.
    changed: bool,
    /// Why the room refused the last set, until the caller shows it.
    refused: Option<String>,
    /// Why the room refused the last history move, until the caller shows it.
    history_error: Option<String>,
    /// The room's pictures, fetched by id behind the session's own ticket.
    media: MediaSide,
    /// One local edit waiting for its payloads to reach the media store before its set travels.
    uploading: Option<PendingUpload>,
}

impl ClientFeed {
    /// Dial the session's url through `link` and claim the session's identity.
    pub fn connect(session: &HostSession, link: Box<dyn Link>) -> Self {
        let endpoint = Endpoint::new(session.ws_url.clone(), Token::new(&session.token), session.local_actor(), session.session_id.clone());
        // The same address opens the next socket after a backoff: on the browser that is a fresh
        // `WebSocket` (a `wss://` room included); on the desktop it is the plain socket, which is
        // the only address this constructor is used with (a deployment's `wss` dial hands its own
        // redial through [`with_redial`](Self::with_redial)).
        let url = session.ws_url.clone();
        let redial: Redial = Box::new(move || {
            deckcraft_collab_adapter::WsLink::connect(&url).map(|link| Box::new(link) as Box<dyn Link>).map_err(|error| error.to_string())
        });
        Self::join(session, Client::new(endpoint), link).with_redial(redial)
    }

    /// Replace the reconnect's dial. A dial that terminates `wss://` itself hands in the dial it
    /// opened the first socket with, so a reconnect runs the same handshake and trust anchors.
    pub fn with_redial(mut self, redial: Redial) -> Self {
        self.redial = Some(redial);
        self
    }

    /// The same feed over a client the caller already built and the link it writes to. The
    /// deployment's own `wss` dial builds both together ([`ClientEndpoint`]), so the identity the
    /// auth frame carries and the id the endpoint was configured with cannot drift apart.
    pub fn join(session: &HostSession, client: Client, link: Box<dyn Link>) -> Self {
        Self::join_with(session, client, link, None)
    }

    /// The same feed with the pictures' fetch decided by whoever opened the transport. A `wss://`
    /// dial hands in a fetch over its TLS tunnel; `None` derives the default from the session's
    /// address, so a plain room and the browser are unchanged.
    pub fn join_with(session: &HostSession, client: Client, link: Box<dyn Link>, media: Option<Box<dyn MediaFetch>>) -> Self {
        let actor = session.local_actor();
        let mut media_side = MediaSide::new(session);
        if let Some(fetch) = media {
            media_side.fetch = Some(fetch);
        }
        Self {
            client,
            link,
            actor,
            name: session.display_name(),
            role: session.role,
            now: 0,
            at: 0,
            started: false,
            version: 0,
            replica: None,
            applied: 0,
            outbox: VecDeque::new(),
            inflight: VecDeque::new(),
            redial: None,
            held_auth: None,
            seq: 0,
            changed: false,
            refused: None,
            history_error: None,
            media: media_side,
            uploading: None,
        }
    }

    /// The same feed over a fetch the caller supplies, for the tests that need no listener.
    #[cfg(test)]
    fn connect_with(session: &HostSession, link: Box<dyn Link>, fetch: Box<dyn MediaFetch>) -> Self {
        let mut feed = Self::connect(session, link);
        feed.media.fetch = Some(fetch);
        feed
    }

    fn send(&mut self, bytes: Vec<u8>) -> Result<(), String> {
        self.link.send(bytes).map_err(|error| error.to_string())
    }

    /// Send a frame the state machine handed this side. A browser's socket refuses a write until
    /// it opens, so a refused write holds the frame for the `open` event instead of turning a
    /// socket that is about to open into an error; a second refusal is a real one.
    fn send_or_hold(&mut self, bytes: Vec<u8>) -> Result<(), String> {
        match self.link.send(bytes.clone()) {
            Ok(()) => Ok(()),
            Err(error) => {
                if self.held_auth.is_some() {
                    return Err(error.to_string());
                }
                self.held_auth = Some(bytes);
                Ok(())
            }
        }
    }

    /// The version the replica holds, for the tests that check an accepted set.
    #[cfg(test)]
    fn applied(&self) -> u64 {
        self.applied
    }

    /// The base a set this side builds is authored against: the replica's head plus the sets this
    /// side already queued behind it. A peer's set landing in between makes the base stale and the
    /// room refuses it, which rolls the document back rather than sharing a step over moved bytes.
    fn base(&self) -> u64 {
        self.applied.saturating_add(self.inflight.len() as u64)
    }

    /// Build one set from `ops` and hand it to the client. A socket that is not live queues it and
    /// the reconnect resends it; a closed session is a refusal the caller shows.
    fn submit_set(&mut self, ops: Vec<Op>) -> Result<(), String> {
        let scopes: Vec<Scope> = ops.iter().filter(|op| op.class().is_structural()).map(Op::scope).collect();
        self.seq = self.seq.saturating_add(1);
        // The id carries the base as well as the counter: a client that restarts in the same room
        // starts its counter again, but it starts at a head the earlier session never authored
        // against, so the room never meets an old id used for a different write.
        let base = self.base();
        let set = ChangeSet::new(format!("{}:{base}:{}", self.actor, self.seq), base, self.actor.clone(), ops);
        match self.client.submit(set.clone()) {
            Ok(sent) => {
                self.inflight.push_back((set, scopes));
                match sent {
                    Some(bytes) => self.send(bytes),
                    None => Ok(()),
                }
            }
            Err(error) => Err(error.to_string()),
        }
    }

    /// Queue a structural set until the room grants every scope it touches. A command-class set has
    /// no scope and goes at once.
    fn queue(&mut self, ops: Vec<Op>) -> Result<(), String> {
        let need: BTreeSet<Scope> = ops.iter().filter(|op| op.class().is_structural()).map(Op::scope).collect();
        if need.is_empty() {
            return self.submit_set(ops);
        }
        self.outbox.push_back(Outgoing { ops, need: need.clone() });
        for scope in need {
            match self.client.lock(scope) {
                Ok(Some(bytes)) => self.send(bytes)?,
                Ok(None) => {}
                Err(error) => {
                    self.outbox.pop_back();
                    return Err(error.to_string());
                }
            }
        }
        Ok(())
    }

    /// The room's answer to a lock request. A grant completes the oldest set waiting on that scope
    /// and sends it; a holder refuses the edit, and everything queued behind it was proved against
    /// the same document, so it goes too.
    fn locked(&mut self, scope: Scope, holder: Option<String>) {
        let Some(index) = self.outbox.iter().position(|outgoing| outgoing.need.contains(&scope)) else { return };
        match holder {
            None => {
                let outgoing = &mut self.outbox[index];
                outgoing.need.remove(&scope);
                if outgoing.need.is_empty() {
                    let Some(outgoing) = self.outbox.remove(index) else { return };
                    if let Err(reason) = self.submit_set(outgoing.ops) {
                        self.refused = Some(reason);
                        self.changed = true;
                    }
                }
            }
            Some(holder) => {
                self.outbox.clear();
                self.refused = Some(format!("{holder} holds the lock on this part of the document"));
                self.changed = true;
            }
        }
    }

    /// Release the scopes one answered set acquired. An unlock for a scope the room no longer holds
    /// releases nothing, so a failed send is not reported.
    fn release(&mut self, scopes: &[Scope]) {
        for scope in scopes {
            if let Ok(bytes) = self.client.unlock(scope.clone()) {
                let _ = self.send(bytes);
            }
        }
    }

    /// Apply the room's answer to this side's own set. The application already holds the edited
    /// document, so a success only advances the replica; a failure rolls back.
    fn accept_own(&mut self, set: ChangeSet, scopes: &[Scope]) {
        self.release(scopes);
        let outcome = match self.replica.as_mut() {
            Some(replica) => replica.apply_remote(set),
            None => return,
        };
        match outcome {
            Ok(applied) => {
                self.applied = applied.version;
                self.want_replica_media();
            }
            Err(reject) => {
                self.refused = Some(reject.message);
                self.changed = true;
            }
        }
    }

    /// Apply a peer's accepted set to the replica: its document is the room's, so the caller
    /// adopts it.
    fn accept_remote(&mut self, set: ChangeSet) {
        let Some(replica) = self.replica.as_mut() else { return };
        match replica.apply_remote(set) {
            Ok(applied) => {
                self.applied = applied.version;
                self.changed = true;
            }
            Err(reject) => self.refused = Some(reject.message),
        }
        self.want_replica_media();
    }

    /// Ask the room's store for every payload id the replica's document names and this side does
    /// not hold (a picture step a peer wrote names its media id without bytes).
    fn want_replica_media(&mut self) {
        let ids = self.replica.as_ref().and_then(|replica| replica.document().map(|document| document.embedded_payload_ids())).unwrap_or_default();
        self.media.want(ids);
    }

    /// Fold the upload answers into the pending edit. Every payload must be accepted by the room's
    /// media store before the set that names its id travels; a refusal drops the set and marks
    /// the replica changed so the caller puts the room's document back.
    fn drain_puts(&mut self) {
        let answers = self.media.poll_puts();
        if answers.is_empty() {
            return;
        }
        let Some(upload) = self.uploading.as_mut() else { return };
        for (id, result) in answers {
            match result {
                Ok(()) => {
                    if let Some(bytes) = upload.pending.remove(&id) {
                        self.media.held.insert(id, bytes);
                    }
                }
                Err(error) => {
                    self.uploading = None;
                    self.refused = Some(format!("the picture {id} did not reach the room: {error}"));
                    self.changed = true;
                    return;
                }
            }
        }
        if self.uploading.as_ref().is_some_and(|upload| upload.pending.is_empty())
            && let Some(upload) = self.uploading.take()
            && let Err(reason) = self.queue(upload.ops)
        {
            self.refused = Some(reason);
            self.changed = true;
        }
    }

    /// Fold the client's events into the driver's own identity, version and document.
    fn drain_events(&mut self) {
        for event in self.client.take_events() {
            match event {
                ClientEvent::Ready { actor, role, version, .. } => {
                    self.actor = actor;
                    self.role = panel_role(role);
                    self.version = version.max(self.version);
                }
                ClientEvent::Welcome { version, snapshot } => {
                    // The image names the embedded payloads and carries no bytes, so the restore
                    // seeds what this side already holds and the rest is fetched by id behind this
                    // session's own ticket.
                    let wanted = snapshot.media.clone();
                    let held: Vec<(u32, Vec<u8>)> = self.media.held.iter().map(|(id, bytes)| (*id, bytes.clone())).collect();
                    match CollabSession::restore_with_media(snapshot, held) {
                        Ok(replica) => {
                            self.applied = replica.version();
                            self.replica = Some(replica);
                            self.changed = true;
                        }
                        Err(reject) => self.refused = Some(reject.message),
                    }
                    self.media.reconnect();
                    self.media.installed.clear();
                    self.media.want(wanted.clone());
                    self.want_replica_media();
                    self.version = version.max(self.version);
                }
                ClientEvent::Apply { version, set } => {
                    self.version = version.max(self.version);
                    self.accept_remote(set);
                }
                ClientEvent::Applied { version, .. } => {
                    self.version = version.max(self.version);
                    if let Some((set, scopes)) = self.inflight.pop_front() {
                        self.accept_own(set, &scopes);
                    }
                }
                ClientEvent::Rejected { reject } => {
                    if let Some((_, scopes)) = self.inflight.pop_front() {
                        self.release(&scopes);
                    }
                    self.refused = Some(reject.message);
                    self.changed = true;
                }
                ClientEvent::HistoryRefused { reject } => self.history_error = Some(reject.message),
                ClientEvent::Locked { scope, holder, .. } => self.locked(scope, holder),
                _ => {}
            }
        }
    }
}

impl RoomFeed for ClientFeed {
    fn local(&self) -> RoomRow {
        RoomRow { actor: self.actor.clone(), name: self.name.clone(), role: self.role, slide: None, shapes: Vec::new(), cursor: None }
    }

    fn status(&self) -> Status {
        self.client.status().clone()
    }

    fn drive(&mut self, elapsed_ms: u64) -> Result<(), String> {
        self.now = self.now.saturating_add(elapsed_ms);
        if !self.started {
            self.started = true;
            if let Some(auth) = self.client.begin().map_err(|error| error.to_string())? {
                self.send_or_hold(auth)?;
            }
        }
        // The retry clock elapsed: open the next socket under the same client, then say who this
        // side is; the room's `Welcome` makes the client resend what it never got confirmed.
        if let Some(auth) = self.client.tick(self.now).map_err(|error| error.to_string())? {
            if let Some(redial) = self.redial.as_mut() {
                match redial() {
                    Ok(link) => self.link = link,
                    Err(reason) => {
                        // The next backoff tries again; the pane shows the named reason meanwhile.
                        self.client.disconnect(reason, self.now);
                        return Ok(());
                    }
                }
            }
            self.send_or_hold(auth)?;
        }
        while let Some(event) = self.link.poll() {
            match event {
                LinkEvent::Open => {
                    if let Some(auth) = self.held_auth.take() {
                        self.send(auth)?;
                    }
                }
                LinkEvent::Bytes(bytes) => {
                    let replies = self.client.receive(&bytes, self.now).map_err(|error| error.to_string())?;
                    for reply in replies {
                        self.send(reply)?;
                    }
                }
                LinkEvent::Closed { reason } => {
                    self.held_auth = None;
                    self.client.disconnect(reason, self.now);
                }
            }
        }
        self.drain_events();
        self.drain_puts();
        if self.media.drain(&mut self.replica) {
            self.changed = true;
        }
        if self.media.install_held(&mut self.replica) {
            self.changed = true;
        }
        Ok(())
    }

    fn publish(&mut self, state: &State) -> Result<bool, String> {
        self.at = self.at.saturating_add(1);
        let frame = state_frame(&self.actor, state, self.at);
        let Some(bytes) = self.client.publish(frame).map_err(|error| error.to_string())? else {
            // Before the first `Welcome` the client is not live: nothing left this side, so the
            // pump keeps the state as unpublished and says so again on a later tick.
            return Ok(false);
        };
        self.send(bytes)?;
        self.drain_events();
        Ok(true)
    }

    fn read_room(&self) -> Result<RoomSnapshot, String> {
        let mut peers: BTreeMap<String, RoomRow> = BTreeMap::new();
        for entry in self.client.presence().latest() {
            if entry.actor == self.actor {
                continue;
            }
            let row = peers.entry(entry.actor.clone()).or_insert_with(|| RoomRow {
                actor: entry.actor.clone(),
                name: entry.actor.clone(),
                role: ParticipantRole::Participant,
                slide: None,
                shapes: Vec::new(),
                cursor: None,
            });
            match entry.kind {
                PresenceKind::Slide => row.slide = entry.value.as_u64(),
                PresenceKind::Shapes => row.shapes = shapes_of(&entry.value),
                PresenceKind::Cursor => row.cursor = cursor_of(&entry.value),
                PresenceKind::Viewport => {}
            }
        }
        Ok(RoomSnapshot { me: self.local(), peers: peers.into_values().collect(), version: self.version })
    }

    fn document(&self) -> Option<Arc<Presentation>> {
        self.replica.as_ref().and_then(CollabSession::document_arc)
    }

    fn take_changed(&mut self) -> Option<Arc<Presentation>> {
        if !std::mem::take(&mut self.changed) {
            return None;
        }
        self.document()
    }

    fn idle(&self) -> bool {
        self.outbox.is_empty() && self.inflight.is_empty() && self.uploading.is_none() && !self.client.awaiting_history()
    }

    fn submit(&mut self, ops: Vec<Op>) -> Result<(), String> {
        if ops.is_empty() {
            return Ok(());
        }
        self.queue(ops)
    }

    fn submit_media(&mut self, ops: Vec<Op>, uploads: Vec<(u32, String, Vec<u8>)>) -> Result<(), String> {
        if uploads.is_empty() {
            return self.submit(ops);
        }
        if self.uploading.is_some() {
            return Err("another upload is still in flight".into());
        }
        let mut pending = BTreeMap::new();
        for (id, content_type, bytes) in uploads {
            pending.insert(id, bytes.clone());
            if !self.media.put(id, content_type, bytes) {
                return Err("the room has no media route for an upload".into());
            }
        }
        self.uploading = Some(PendingUpload { ops, pending });
        Ok(())
    }

    fn take_refusal(&mut self) -> Option<String> {
        self.refused.take()
    }

    fn history(&mut self, undo: bool) -> Result<(), String> {
        match self.client.history(undo) {
            Ok(Some(bytes)) => self.send(bytes),
            Ok(None) => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    }

    fn take_history_error(&mut self) -> Option<String> {
        self.history_error.take()
    }

    fn take_media_error(&mut self) -> Option<String> {
        self.media.take_error()
    }
}

/// A live room opened from the host bridge's session: the session, its pump and the document it
/// belongs to. A replaced document closes it; a new session reconnects.
pub struct Live {
    uid: u64,
    pump: RoomPump,
}

impl Live {
    /// Dial the session's sync server through the adapter's own link. A refused url or a session
    /// that cannot open is reported to the caller, which puts it in the status bar instead of
    /// claiming the room is live.
    pub fn open(session: &HostSession, uid: u64) -> Result<Self, String> {
        Self::open_with(session, uid, None)
    }

    /// The same room, dialed by `dial` when the caller has one. Without a dial the adapter's
    /// `WsLink` opens the socket exactly as [`Live::open`] does, so the browser shell and the
    /// desktop's plain `ws://` path are unchanged.
    pub fn open_with(session: &HostSession, uid: u64, dial: Option<&mut Dial>) -> Result<Self, String> {
        let feed = match dial {
            Some(dial) => {
                let Joined { client, link, media, redial } = dial(session)?;
                let feed = ClientFeed::join_with(session, client, link, media);
                match redial {
                    Some(redial) => feed.with_redial(redial),
                    None => feed,
                }
            }
            None => {
                let link = deckcraft_collab_adapter::WsLink::connect(&session.ws_url).map_err(|error| error.to_string())?;
                ClientFeed::connect(session, Box::new(link))
            }
        };
        Ok(Self { uid, pump: RoomPump::new(Box::new(feed)) })
    }

    /// The document the room belongs to.
    pub fn uid(&self) -> u64 {
        self.uid
    }

    /// A room over a feed the caller already holds, for the tests that need no socket.
    #[cfg(test)]
    fn with(uid: u64, feed: Box<dyn RoomFeed>) -> Self {
        Self { uid, pump: RoomPump::new(feed) }
    }

    /// Advance the room by `elapsed`: submit the document commands the application captured,
    /// announce `state` when it changed, and put the room's document back when the replica moved.
    pub fn tick(&mut self, app: &mut SlideApp, elapsed: Duration) -> Step {
        let mut step = Step::default();
        // The room keeps the per-actor history, so Undo/Redo ask it through the host seam instead
        // of moving the engine's stacks, which every adopted document clears. The rows are enabled
        // optimistically: the room, not the window, knows whether a step is left, and its refusal
        // is the status line's reason. Set here rather than at open so a reopened room after a
        // reconnect keeps the same answer.
        app.room_history = true;
        app.room_undo = true;
        app.room_redo = true;
        // Only a replica means the welcome snapshot arrived; before it there is nothing to prove a
        // local edit against. And only an idle feed means no set of this side is unanswered: one
        // set travels at a time, so the room's answers stay in the order the edits were made.
        if self.pump.feed().document().is_some()
            && self.pump.feed().idle()
            && let Err(reason) = share_local(app, self.pump.feed_mut())
        {
            // The edit cannot be shared: put the room's document back now rather than at the
            // next frame, so the user sees the refusal with the document it applies to.
            app.local_edits.clear();
            if let Some(document) = self.pump.feed().document() {
                super::adopt_document(app, &document);
            }
            app.set_status(format!("Not shared: {reason}. The document was restored."));
            step.status = Some(self.pump.feed().status());
            step.restored = true;
            return step;
        }
        let Some(state) = state_of(app) else { return step };
        step = self.pump.tick(elapsed, state);
        // The window's undo/redo is a request to the authoritative room, not a set: the host moves
        // the stack it keeps for this actor and answers with the journaled rollback every replica
        // adopts. It travels once no set of this side is in flight, because the room answers in
        // order and a history request is never replayed on a reconnect.
        if let Some(undo) = app.history_request
            && self.pump.feed().document().is_some()
            && self.pump.feed().idle()
        {
            app.history_request = None;
            if let Err(reason) = self.pump.feed_mut().history(undo) {
                app.set_status(format!("Not undone: {reason}"));
            }
        }
        let document = self.pump.feed_mut().take_changed();
        if let Some(document) = document {
            // The room's document is the document: a peer's accepted set, a welcome snapshot or a
            // refused set replaces whatever this side had typed on the older one.
            super::adopt_document(app, &document);
            if !app.local_edits.is_empty() {
                app.local_edits.clear();
                app.set_status("Not shared: the document changed under this edit; it was restored.");
            }
            step.adopted = true;
        }
        if let Some(reason) = self.pump.feed_mut().take_refusal() {
            app.set_status(format!("Not shared: {reason}. The document was restored."));
            step.restored = true;
        }
        if let Some(reason) = self.pump.feed_mut().take_history_error() {
            app.set_status(format!("Not undone: {reason}"));
        }
        if let Some(reason) = self.pump.feed_mut().take_media_error() {
            app.set_status(format!("Not shown: {reason}"));
        }
        step
    }
}

/// Turn the commands the application captured into change sets and submit them, in order. Every set
/// is proved against a replica of the document it was authored on, exactly as the in-process room
/// proves it; a command the vocabulary cannot carry is an error and the caller restores.
///
/// One set is in flight at a time. Once `feed` stops being idle, the edits after it are put back in
/// the application's queue, so the next round trip authors the next set against the document this
/// one produces.
fn share_local(app: &mut SlideApp, feed: &mut dyn RoomFeed) -> Result<(), String> {
    let mut edits = app.take_local_edits();
    let mut index = 0;
    while index < edits.len() {
        let edit = &edits[index];
        // The document right after this command is the one the next command started from; the
        // engine's current document only answers for the last command in the queue.
        let after = edits.get(index + 1).map(|next| next.before.clone()).or_else(|| app.session.active().map(|d| d.doc.clone()));
        let Some(after) = after else { return Ok(()) };
        let ops = super::capture::ops_for(edit, &edit.before, &after)?;
        if ops.is_empty() {
            // No operation describes the change. If the document actually moved, the edit is
            // refused; a command that only settled a selection leaves it equal and needs no set.
            if !super::capture::reproduces(&edit.before, &[], &after) {
                return Err(format!("`{}` changes content the adapter cannot send yet", edit.command));
            }
            index += 1;
            continue;
        }
        if !super::capture::reproduces(&edit.before, &ops, &after) {
            return Err(format!("`{}` changes content the adapter cannot send yet", edit.command));
        }
        let uploads = super::capture::uploads_for(&ops, &edit.before, &after);
        feed.submit_media(ops, uploads)?;
        index += 1;
        if !feed.idle() {
            // The set is queued or travelling: the rest waits, in this order, for its answer.
            app.local_edits.extend(edits.drain(index..));
            return Ok(());
        }
    }
    Ok(())
}

/// Drives the host-bridge session on every logic pass of the application that embeds DeckCraft.
///
/// The pump owns the live room's lifetime: it opens it when the app has a session and an open
/// document, closes it when the document is replaced or the transport gives a fatal answer, and
/// keeps the participants pane, its status line and the engine's document in step. A launch
/// without a session is the single-user editor: [`SessionPump::tick`] returns `None` and touches
/// nothing, so the in-process room (desktop only) keeps its own cycle.
#[derive(Default)]
pub struct SessionPump {
    live: Option<Live>,
    /// Where the session's socket comes from. `None` is the adapter's own link: the browser's
    /// `WebSocket` on wasm32 and the native plain socket elsewhere.
    dial: Option<Dial>,
}

impl SessionPump {
    pub fn new() -> Self {
        Self::default()
    }

    /// A pump that dials through the deployment's own native client: `ws://` plainly, `wss://`
    /// through the trust bundle `DECKCRAFT_COLLAB_ROOTS` names. The bundle is read when a secure
    /// session opens, so a plain `ws://` room and a launch without a session never touch the file.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn deployment() -> Self {
        Self::with_dial(Box::new(|session| {
            let endpoint = session_endpoint(session);
            let tls = if endpoint.is_secure() { Some(deployment_trust()?) } else { None };
            dial_endpoint(endpoint, tls.as_ref())
        }))
    }

    /// A pump over the caller's own dial, for an embedding that owns its trust anchors or a test
    /// that stands up its own listener.
    pub fn with_dial(dial: Dial) -> Self {
        Self { live: None, dial: Some(dial) }
    }

    /// A pump over the native client with a trust bundle the caller already loaded. `None` dials
    /// `ws://` and names the missing anchors when a secure session asks for them.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_trust(tls: Option<Tls>) -> Self {
        Self::with_dial(Box::new(move |session| dial_endpoint(session_endpoint(session), tls.as_ref())))
    }

    /// Whether a live room is open.
    pub fn active(&self) -> bool {
        self.live.is_some()
    }

    /// Whether the room's snapshot is in this window: the feed holds the room's document, so a
    /// captured edit has a document to be proved against and the application has adopted it.
    pub fn joined(&self) -> bool {
        self.live.as_ref().is_some_and(|live| live.pump.feed().document().is_some())
    }

    /// The pump over a room the caller already holds, for the tests that need no socket.
    #[cfg(test)]
    fn with_live(live: Live) -> Self {
        Self { live: Some(live), dial: None }
    }

    /// Advance one logic pass by `elapsed`. `None` when the app has no session at all: the
    /// single-user editor is unchanged.
    ///
    /// The cadence is kept alive by a repaint request, because the pump polls the room rather
    /// than waiting for a push. A failed publish or a refused set comes back in [`Step::status`],
    /// which the pane shows as `Sync error` instead of leaving `Synced` standing.
    pub fn tick(&mut self, app: &mut SlideApp, ctx: &egui::Context, elapsed: Duration) -> Option<Step> {
        let session = app.collab_session.clone()?;
        let uid = app.session.active().map(|document| document.uid);
        if self.live.as_ref().is_some_and(|live| Some(live.uid()) != uid) {
            // A closed or replaced document ends the room: its locks, presence and captures go
            // with it, so nothing local is queued for a document the socket does not have.
            self.close(app);
            app.presence = Default::default();
        }
        if self.live.is_none()
            && let Some(uid) = uid
        {
            match Live::open_with(&session, uid, self.dial.as_mut()) {
                Ok(live) => {
                    self.live = Some(live);
                    // The live room is the document's editor from here: every command the UI
                    // runs is captured and travels the socket.
                    app.capture_local_edits = true;
                    app.local_edits.clear();
                    app.history_request = None;
                }
                Err(error) => {
                    log::warn!("collab: could not open the live room: {error}");
                    app.set_status(format!("Collaboration: {error}"));
                    // A launch can beat the socket; the room's own cadence is the retry.
                    ctx.request_repaint_after(ROOM_INTERVAL);
                }
            }
        }
        let Some(live) = self.live.as_mut() else {
            return Some(Step::default());
        };
        let step = live.tick(app, elapsed);
        if let Some(status) = step.status.as_ref() {
            let link = link_state(status);
            app.set_collab_link(link);
            match &step.room {
                Some(Ok(room)) => {
                    let document = app.session.active();
                    app.presence = view(&session, room, link, document);
                }
                Some(Err(reason)) => app.set_status(format!("Collaboration: {reason}")),
                None => {}
            }
            // A fatal answer closes the room: the document goes back to single-user and stops
            // capturing, rather than queueing edits nobody will send.
            if matches!(status, Status::Closed) || matches!(status, Status::Error { retryable: false, .. }) {
                self.close(app);
            }
        }
        // The pump polls rather than waits for a push: keep the cadence alive while a shared
        // document is open, so the next read and the next frame's captured edits travel.
        ctx.request_repaint_after(ROOM_INTERVAL);
        Some(step)
    }

    /// Give up the room and stop capturing: the document is local again.
    fn close(&mut self, app: &mut SlideApp) {
        self.live = None;
        app.capture_local_edits = false;
        app.local_edits.clear();
        // The engine's own stacks are the document's history again.
        app.room_history = false;
        app.room_undo = false;
        app.room_redo = false;
        app.history_request = None;
    }
}

/// The native client's view of a session: the same url, ticket, actor and room the feed's client
/// uses, so the endpoint that dials and the identity the auth frame carries cannot diverge.
#[cfg(not(target_arch = "wasm32"))]
fn session_endpoint(session: &HostSession) -> ClientEndpoint {
    ClientEndpoint::new(session.ws_url.clone(), Token::new(&session.token), session.local_actor(), session.session_id.clone())
}

/// Dial one endpoint through the native client: `ws://` needs no anchors, `wss://` runs the
/// handshake against them. The link and the client state machine come from the same endpoint, and
/// a secure room also hands in a media fetch over the same anchors: its asset route is `https://`,
/// so the desktop reads the pictures inside the very tunnel the socket dialed rather than refusing
/// a route it cannot speak. A plain room hands in none and the feed derives its own.
#[cfg(not(target_arch = "wasm32"))]
fn dial_endpoint(endpoint: ClientEndpoint, tls: Option<&Tls>) -> Result<Joined, String> {
    let link = endpoint.connect(tls).map_err(|error| error.to_string())?;
    let client = endpoint.client();
    let media = if endpoint.is_secure() {
        match (tls, MediaUrl::from_sync(endpoint.url(), endpoint.doc())) {
            (Some(tls), Ok(url)) => Some(tls.media_fetch(url, endpoint.token().clone())),
            _ => None,
        }
    } else {
        None
    };
    // The same endpoint and trust anchors open the next socket when the retry clock elapses.
    let redial_endpoint = endpoint.clone();
    let redial_tls = tls.cloned();
    let redial: Redial =
        Box::new(move || redial_endpoint.connect(redial_tls.as_ref()).map(|link| Box::new(link) as Box<dyn Link>).map_err(|error| error.to_string()));
    Ok(Joined { client, link: Box::new(link), media, redial: Some(redial) })
}

/// The deployment's roots as the desktop is configured with them. A missing variable or an
/// unreadable bundle is a named refusal, never a silent plain-text dial and never a token.
#[cfg(not(target_arch = "wasm32"))]
fn deployment_trust() -> Result<Tls, String> {
    let path = std::env::var_os(ROOTS_ENV).ok_or_else(|| format!("a wss:// session needs its deployment root ({ROOTS_ENV})"))?;
    Tls::from_file(std::path::Path::new(&path)).map_err(|error| format!("the deployment root cannot be loaded: {error}"))
}

/// The local state of the document in front of the user, as the pump announces it.
pub fn state_of(app: &SlideApp) -> Option<State> {
    let document = app.session.active()?;
    Some(state_from(document))
}

fn state_from(document: &DocState) -> State {
    let slide = document.selection.slide as u64;
    let shapes =
        if document.selection.target == Target::Slides { document.selection.shapes.iter().map(|shape| shape.0).collect() } else { Vec::new() };
    let cursor = document
        .selection
        .text
        .as_ref()
        .and_then(|text| deckcraft_engine::cmd::text::caret_line(document, text))
        .map(|(top, bottom)| Cursor { slide, x: top.x, y0: top.y, y1: bottom.y });
    State { slide, shapes, cursor }
}

fn state_frame(actor: &str, state: &State, at: u64) -> PresenceFrame {
    let mut entries = vec![entry(actor, PresenceKind::Slide, json!(state.slide), at), entry(actor, PresenceKind::Shapes, json!(state.shapes), at)];
    let cursor = state.cursor.map(|cursor| json!({"slide": cursor.slide, "x": cursor.x, "y0": cursor.y0, "y1": cursor.y1})).unwrap_or(Value::Null);
    entries.push(entry(actor, PresenceKind::Cursor, cursor, at));
    PresenceFrame { entries, removed: Vec::new() }
}

fn entry(actor: &str, kind: PresenceKind, value: Value, at: u64) -> deckcraft_collab_adapter::PresenceEntry {
    deckcraft_collab_adapter::PresenceEntry { actor: actor.to_owned(), kind, value, at }
}

fn shapes_of(value: &Value) -> Vec<u32> {
    value.as_array().map(|ids| ids.iter().filter_map(|id| id.as_u64().and_then(|id| u32::try_from(id).ok())).collect()).unwrap_or_default()
}

fn cursor_of(value: &Value) -> Option<Cursor> {
    let object = value.as_object()?;
    Some(Cursor {
        slide: object.get("slide")?.as_u64()?,
        x: object.get("x")?.as_f64()?,
        y0: object.get("y0")?.as_f64()?,
        y1: object.get("y1")?.as_f64()?,
    })
}

/// The room a tick read, with the local row filled from the state just announced.
fn with_local_state(mut room: RoomSnapshot, state: &State) -> RoomSnapshot {
    room.me.slide = Some(state.slide);
    room.me.shapes = state.shapes.clone();
    room.me.cursor = state.cursor;
    room
}

/// The participants pane's projection of a transport room. Adapter-free, like the pane itself.
///
/// `document` is the document in front of the user: the marks are resolved against it, so a peer's
/// selection and caret only appear over the slide this side is actually looking at, exactly like
/// the in-process room's projection. A document that is not in the slide view (a text or a table
/// edit elsewhere) or no document at all draws no marks.
pub fn view(session: &HostSession, room: &RoomSnapshot, status: LinkState, document: Option<&DocState>) -> PresenceView {
    let mut participants = Vec::with_capacity(1 + room.peers.len());
    participants.push(participant_of(&room.me, true));
    for peer in &room.peers {
        participants.push(participant_of(peer, false));
    }
    PresenceView {
        enabled: true,
        status,
        version: room.version,
        may_write: session.role != ParticipantRole::Viewer,
        // The room's identity for this side, not the page's display name: the row the room hands
        // back as `me` carries the account id, while the page's name is only the local label.
        me: Some(room.me.actor.clone()),
        participants,
        marks: marks_on(document, room),
    }
}

/// The remote selections and carets over the slide the local user is looking at. A mark is only
/// meaningful on that slide: a peer's page turn moves its mark with it, and a selection over a
/// shape the local replica does not have (a set still in flight) draws nothing rather than a frame
/// at the wrong place.
fn marks_on(document: Option<&DocState>, room: &RoomSnapshot) -> Vec<RemoteMark> {
    let Some(d) = document else { return Vec::new() };
    if d.selection.target != Target::Slides {
        return Vec::new();
    }
    let slide = d.selection.slide;
    let slide_number = slide as u64;
    room.peers
        .iter()
        .filter(|peer| peer.slide == Some(slide_number))
        .filter_map(|peer| {
            let bounds = peer.shapes.iter().find_map(|id| shape_bounds(d, slide, *id));
            let caret = peer
                .cursor
                .filter(|cursor| cursor.slide == slide_number)
                .map(|cursor| (Point::new(cursor.x, cursor.y0), Point::new(cursor.x, cursor.y1)));
            let corners =
                bounds.map(|b| [Point::new(b.x0, b.y0), Point::new(b.x1, b.y0), Point::new(b.x1, b.y1), Point::new(b.x0, b.y1)]).or_else(|| {
                    caret.map(|(top, bottom)| {
                        let x = top.x;
                        [Point::new(x - 1.0, top.y), Point::new(x + 1.0, top.y), Point::new(x + 1.0, bottom.y), Point::new(x - 1.0, bottom.y)]
                    })
                });
            corners.map(|corners| RemoteMark { actor: peer.actor.clone(), name: peer.name.clone(), color: color_for(&peer.actor), corners, caret })
        })
        .collect()
}

/// The box of one top-level shape on a slide, groups included. The rotation is folded into the
/// axis-aligned bounds, which is what the frame draws.
fn shape_bounds(d: &DocState, slide: usize, id: u32) -> Option<deckcraft_geom::Rect> {
    let shapes = &d.doc.slides.get(slide)?.shapes;
    deckcraft_model::find_shape(shapes, deckcraft_model::ShapeId(id))?.xfrm.map(|xfrm| xfrm.bounds())
}

fn participant_of(row: &RoomRow, me: bool) -> Participant {
    Participant {
        actor: row.actor.clone(),
        name: row.name.clone(),
        role: row.role,
        color: color_for(&row.actor),
        slide: row.slide.map(|slide| slide as usize + 1),
        focus: focus_of(row, me),
    }
}

fn focus_of(row: &RoomRow, _me: bool) -> Option<String> {
    if row.cursor.is_some() {
        return Some("Editing text".into());
    }
    match row.shapes.len() {
        0 => None,
        1 => Some("1 shape selected".into()),
        n => Some(format!("{n} shapes selected")),
    }
}

/// The adapter's role in the pane's vocabulary.
pub fn panel_role(role: Role) -> ParticipantRole {
    match role {
        Role::Owner => ParticipantRole::Owner,
        Role::Editor => ParticipantRole::Editor,
        Role::Viewer => ParticipantRole::Viewer,
    }
}

/// The transport's link status in the pane's own vocabulary. A reconnect and a fatal error both
/// leave the room readable; only `Closed` means collaboration is off for this document.
pub fn link_state(status: &Status) -> LinkState {
    match status {
        Status::Connecting => LinkState::Connecting,
        Status::Synced => LinkState::Synced,
        Status::Syncing => LinkState::Syncing,
        Status::Offline { .. } => LinkState::Offline,
        Status::Error { .. } => LinkState::Error,
        Status::Closed => LinkState::Off,
    }
}

/// FNV-1a over the actor id, so a peer's colour is a property of who they are.
fn color_for(actor: &str) -> Color32 {
    const COLORS: [Color32; 6] = [
        Color32::from_rgb(0x3b, 0x82, 0xf6),
        Color32::from_rgb(0xe1, 0x4a, 0x9c),
        Color32::from_rgb(0x0f, 0x9f, 0x8f),
        Color32::from_rgb(0xd9, 0x77, 0x06),
        Color32::from_rgb(0x8b, 0x5c, 0xf6),
        Color32::from_rgb(0x16, 0xa3, 0x4a),
    ];
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in actor.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    COLORS[(hash % COLORS.len() as u64) as usize]
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::{BTreeMap, VecDeque};
    use std::rc::Rc;
    use std::sync::Arc;

    use deckcraft_collab_adapter::{
        APP, AnimationEdit, Arrange, Audience, AuthError, Authenticator, Claims, ClientMsg, Delivery, Host, LinkError, LockTable, MediaBlob,
        MediaError, MediaFetch, RoomServer, Session as CollabSession, ShapeKey, SmartArtChange, TableProperty, TableStructure, Token, WireError,
        ZOrder,
    };
    use deckcraft_engine::Session as Engine;

    use super::*;

    const DOC: &str = "deck-live";

    struct Tokens;

    impl Authenticator for Tokens {
        fn identify(&self, token: &Token, _now: u64) -> Result<Claims, AuthError> {
            let (sub, role) = match token.expose() {
                "ada-token" => ("ada@example.com", Role::Editor),
                "bo-token" => ("bo@example.com", Role::Editor),
                _ => return Err(AuthError::invalid("unknown token")),
            };
            Ok(Claims { sub: sub.into(), app: APP.into(), doc: DOC.into(), role, sid: "sid".into(), exp: u64::MAX })
        }
    }

    type Hub = Rc<RefCell<MockHub>>;

    /// The in-process channel two clients share: a real `RoomServer` over a real `Host`, routing
    /// the same bytes a socket would carry. This is the app test's MockHub.
    struct MockHub {
        server: RoomServer<Tokens>,
        queues: BTreeMap<String, VecDeque<Vec<u8>>>,
        now: u64,
    }

    impl MockHub {
        fn new() -> Hub {
            let mut engine = Engine::with_new();
            engine.execute("file.new", &json!({})).expect("a presentation");
            Self::with_engine(engine)
        }

        /// A room over a document the test prepared, so a welcome can name an asset it holds.
        fn with_engine(engine: Engine) -> Hub {
            let session = CollabSession::new(engine).expect("the room session");
            let hub = MockHub { server: RoomServer::new(Host::new(session, LockTable::new(30)), Tokens, APP, DOC), queues: BTreeMap::new(), now: 0 };
            Rc::new(RefCell::new(hub))
        }

        fn deliver(&mut self, from: &str, bytes: &[u8]) -> Result<(), WireError> {
            let deliveries =
                if self.server.has_peer(from) { self.server.receive(from, bytes, self.now)? } else { self.server.accept(bytes, self.now)? };
            self.route(deliveries);
            Ok(())
        }

        /// Hand one batch of answers to the clients the room addressed them to.
        fn route(&mut self, deliveries: Vec<Delivery>) {
            for delivery in deliveries {
                match delivery.to {
                    Audience::One(client) => self.push(&client, delivery.bytes),
                    Audience::AllExcept(author) => {
                        let ids: Vec<String> = self.queues.keys().filter(|id| *id != &author).cloned().collect();
                        for id in ids {
                            self.push(&id, delivery.bytes.clone());
                        }
                    }
                    Audience::All => {
                        let ids: Vec<String> = self.queues.keys().cloned().collect();
                        for id in ids {
                            self.push(&id, delivery.bytes.clone());
                        }
                    }
                }
            }
        }

        fn push(&mut self, id: &str, bytes: Vec<u8>) {
            self.queues.entry(id.to_owned()).or_default().push_back(bytes);
        }
    }

    struct ChannelLink {
        id: String,
        hub: Hub,
    }

    impl Link for ChannelLink {
        fn send(&mut self, bytes: Vec<u8>) -> Result<(), LinkError> {
            self.hub.borrow_mut().deliver(&self.id, &bytes).map_err(|error| LinkError::Io(error.to_string()))
        }

        fn poll(&mut self) -> Option<LinkEvent> {
            self.hub.borrow_mut().queues.get_mut(&self.id).and_then(VecDeque::pop_front).map(LinkEvent::Bytes)
        }

        fn close(&mut self) {}
    }

    fn session(token: &str, actor: &str, name: &str) -> HostSession {
        HostSession::from_parts(DOC, "ws://mock/ws", token, "editor", Some(actor.into()), Some(name.into())).expect("a session")
    }

    fn feed(hub: &Hub, token: &str, actor: &str, name: &str) -> ClientFeed {
        let session = session(token, actor, name);
        ClientFeed::connect(&session, Box::new(ChannelLink { id: actor.into(), hub: Rc::clone(hub) }))
    }

    fn still(slide: u64) -> State {
        State { slide, shapes: Vec::new(), cursor: None }
    }

    /// The room's asset route as a fetch the test answers directly: it records the ids asked for
    /// and hands back the answers it was given, so no socket or thread is involved.
    struct FakeFetch {
        answers: Rc<RefCell<Vec<(u32, Result<MediaBlob, MediaError>)>>>,
        asked: Rc<RefCell<Vec<u32>>>,
        puts: Rc<RefCell<Vec<(u32, String, Vec<u8>)>>>,
        put_answers: Rc<RefCell<VecDeque<(u32, Result<(), MediaError>)>>>,
        put_status: Rc<RefCell<Option<u16>>>,
    }

    impl FakeFetch {
        fn new(answers: Vec<(u32, Result<MediaBlob, MediaError>)>) -> Self {
            Self {
                answers: Rc::new(RefCell::new(answers)),
                asked: Rc::new(RefCell::new(Vec::new())),
                puts: Rc::new(RefCell::new(Vec::new())),
                put_answers: Rc::new(RefCell::new(VecDeque::new())),
                put_status: Rc::new(RefCell::new(None)),
            }
        }

        /// Refuse every upload with a status (a viewer's `403`, a stranger's `401`).
        fn refusing_puts(&self, status: u16) {
            *self.put_status.borrow_mut() = Some(status);
        }
    }

    impl MediaFetch for FakeFetch {
        fn request(&mut self, id: u32) {
            self.asked.borrow_mut().push(id);
        }

        fn poll(&mut self) -> Vec<(u32, Result<MediaBlob, MediaError>)> {
            std::mem::take(&mut *self.answers.borrow_mut())
        }

        fn put(&mut self, id: u32, content_type: String, bytes: Vec<u8>) {
            self.puts.borrow_mut().push((id, content_type, bytes));
            let answer = match *self.put_status.borrow() {
                None => Ok(()),
                Some(status) => Err(MediaError::Status(status)),
            };
            self.put_answers.borrow_mut().push_back((id, answer));
        }

        fn poll_puts(&mut self) -> Vec<(u32, Result<(), MediaError>)> {
            self.put_answers.borrow_mut().drain(..).collect()
        }
    }

    /// A room whose document embeds one picture. The bytes stay in the room: the welcome snapshot
    /// names the id and carries none of them, exactly as a room over a media store does.
    fn room_with_picture() -> (Hub, u32) {
        let mut engine = Engine::with_new();
        engine.execute("file.new", &json!({})).expect("a presentation");
        let id = {
            let state = engine.doc_mut().expect("doc");
            let document = Arc::make_mut(&mut state.doc);
            document.add_media("logo.png", "image/png", b"room-held".to_vec()).expect("the room holds the picture").0
        };
        (MockHub::with_engine(engine), id)
    }

    #[test]
    fn a_welcome_snapshot_fetches_the_room_picture_by_id_and_the_replica_holds_it() {
        let (hub, id) = room_with_picture();
        let served = b"fetched-over-the-route".to_vec();
        let answer = MediaBlob { bytes: served.clone(), content_type: "image/png".into() };
        let fetch = FakeFetch::new(vec![(id, Ok(answer))]);
        let asked = Rc::clone(&fetch.asked);
        let session = session("ada-token", "ada@example.com", "Ada");
        let link = ChannelLink { id: "ada@example.com".into(), hub: Rc::clone(&hub) };
        let mut feed = ClientFeed::connect_with(&session, Box::new(link), Box::new(fetch));

        feed.drive(0).expect("the feed joins");
        assert_eq!(*asked.borrow(), vec![id], "the image names the payload and the replica asks for it by id");
        let document = feed.take_changed().expect("the replica moved");
        let item = document.media.iter().find(|item| item.id.0 == id).expect("the deck names the picture");
        assert_eq!(&*item.data, &served, "the bytes came from the room's route, not from the snapshot");
        assert!(feed.take_media_error().is_none());
    }

    #[test]
    fn a_held_picture_is_not_asked_for_twice() {
        let mut side = MediaSide::new(&session("ada-token", "ada@example.com", "Ada"));
        let fetch = FakeFetch::new(vec![(7, Ok(MediaBlob { bytes: b"once".to_vec(), content_type: "image/png".into() }))]);
        let asked = Rc::clone(&fetch.asked);
        side.fetch = Some(Box::new(fetch));

        side.want([7]);
        side.want([7]);
        assert_eq!(*asked.borrow(), vec![7], "an id in flight is not requested again");
        let mut replica = None;
        side.drain(&mut replica);
        assert!(side.held.contains_key(&7), "the answer is kept by id");
        side.want([7]);
        assert_eq!(*asked.borrow(), vec![7], "a payload this side holds is not fetched again");
    }

    #[test]
    fn a_picture_the_room_does_not_serve_is_reported_once_and_the_room_still_works() {
        let (hub, id) = room_with_picture();
        let fetch = FakeFetch::new(vec![(id, Err(MediaError::Status(404)))]);
        let session = session("ada-token", "ada@example.com", "Ada");
        let link = ChannelLink { id: "ada@example.com".into(), hub: Rc::clone(&hub) };
        let mut feed = ClientFeed::connect_with(&session, Box::new(link), Box::new(fetch));

        feed.drive(0).expect("the feed joins");
        let reason = feed.take_media_error().expect("the failure is reported");
        assert!(reason.contains("404"), "{reason}");
        assert!(feed.take_media_error().is_none(), "a failure is reported once");
        let document = feed.document().expect("the room still has its replica");
        let item = document.media.iter().find(|item| item.id.0 == id).expect("the deck names the picture");
        assert!(item.data.is_empty(), "a refused payload stays a placeholder");
        assert!(matches!(feed.status(), Status::Synced), "the room itself still works");
    }

    #[test]
    fn two_clients_fill_the_room_and_a_state_change_reaches_the_peer() {
        let hub = MockHub::new();
        let mut bo = feed(&hub, "bo-token", "bo@example.com", "Bo");
        bo.drive(0).expect("bo connects");
        let mut ada = RoomPump::new(Box::new(feed(&hub, "ada-token", "ada@example.com", "Ada")));

        // Bo publishes his page; Ada's first tick announces her own and reads the room at once.
        bo.publish(&still(2)).expect("bo's page publishes");
        bo.drive(0).expect("bo drains the fan-out");
        let step = ada.tick(Duration::ZERO, still(0));
        assert!(step.published, "the first tick announces Ada's page");
        let room = step.room.expect("the first tick reads").expect("the room reads");
        assert_eq!(room.me.name, "Ada");
        assert_eq!(room.peers.iter().map(|peer| peer.name.as_str()).collect::<Vec<_>>(), vec!["bo@example.com"]);
        assert_eq!(room.peers[0].slide, Some(2), "Bo's page is in Ada's room");
        assert!(matches!(step.status, Some(Status::Synced)));

        // Bo reads Ada's first page after draining her frame.
        bo.drive(0).expect("bo drains");
        let room = bo.read_room().expect("bo's room reads");
        assert_eq!(room.peers[0].slide, Some(0), "Ada's page reached Bo");

        // Inside the interval nothing is re-published and nothing is read.
        let step = ada.tick(Duration::from_millis(10), still(0));
        assert!(!step.published && step.room.is_none(), "a still reader costs nothing");

        // A page turn publishes once and the peer's room follows.
        let step = ada.tick(Duration::from_millis(10), still(1));
        assert!(step.published, "the page turn is announced");
        bo.drive(0).expect("bo drains");
        assert_eq!(bo.read_room().expect("bo's room reads").peers[0].slide, Some(1), "the page turn reached Bo");

        // The same page again is not announced; the interval elapsing reads the room.
        let step = ada.tick(Duration::from_millis(10), still(1));
        assert!(!step.published);
        let step = ada.tick(ROOM_INTERVAL, still(1));
        assert!(step.room.is_some(), "the cadence reads the room again");
    }

    #[test]
    fn a_selection_travels_as_presence_without_moving_the_version() {
        let hub = MockHub::new();
        let mut bo = feed(&hub, "bo-token", "bo@example.com", "Bo");
        bo.drive(0).expect("bo connects");
        let mut ada = RoomPump::new(Box::new(feed(&hub, "ada-token", "ada@example.com", "Ada")));
        ada.tick(Duration::ZERO, still(0));

        let selected = State { slide: 0, shapes: vec![7, 9], cursor: None };
        let step = ada.tick(Duration::ZERO, selected);
        assert!(step.published, "a selection is a state change");
        bo.drive(0).expect("bo drains");
        let room = bo.read_room().expect("bo's room reads");
        assert_eq!(room.peers[0].shapes, vec![7, 9]);
        assert_eq!(room.version, 0, "presence never moves the room version");
    }

    /// A feed whose socket is live but whose write fails: the pump must surface that instead of
    /// leaving the pane claim `Synced`.
    struct FailingFeed;

    impl RoomFeed for FailingFeed {
        fn local(&self) -> RoomRow {
            RoomRow {
                actor: "ada@example.com".into(),
                name: "Ada".into(),
                role: ParticipantRole::Editor,
                slide: None,
                shapes: Vec::new(),
                cursor: None,
            }
        }
        fn status(&self) -> Status {
            Status::Synced
        }
        fn drive(&mut self, _elapsed_ms: u64) -> Result<(), String> {
            Ok(())
        }
        fn publish(&mut self, _state: &State) -> Result<bool, String> {
            Err("the socket dropped".into())
        }
        fn read_room(&self) -> Result<RoomSnapshot, String> {
            Ok(RoomSnapshot { me: self.local(), peers: Vec::new(), version: 0 })
        }
    }

    #[test]
    fn a_failed_publish_is_reported_in_the_link_state() {
        let mut pump = RoomPump::new(Box::new(FailingFeed));
        let step = pump.tick(Duration::ZERO, still(0));
        assert!(matches!(step.status, Some(Status::Error { retryable: true, .. })), "the publish failure is the link state");
        assert!(matches!(step.room, Some(Err(_))), "the reason reaches the pane");
        assert!(!step.published, "a refused publish is not remembered as announced");
    }

    /// Speaker notes in a serialised document, for comparing two replicas of the same room.
    fn notes_text(document: &Value) -> String {
        let body = &document["slides"][0]["notes"];
        body["paragraphs"]
            .as_array()
            .map(|paragraphs| {
                paragraphs
                    .iter()
                    .map(|p| p["runs"].as_array().map(|runs| runs.iter().filter_map(|r| r["text"].as_str()).collect::<String>()).unwrap_or_default())
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default()
    }

    #[test]
    fn a_local_notes_edit_reaches_the_other_replica() {
        let hub = MockHub::new();
        let mut bo = feed(&hub, "bo-token", "bo@example.com", "Bo");
        bo.drive(0).expect("bo connects");
        let mut ada = feed(&hub, "ada-token", "ada@example.com", "Ada");
        ada.drive(0).expect("ada connects");
        assert!(ada.document().is_some(), "the welcome snapshot builds the replica");
        assert!(bo.document().is_some());

        let slide = ada.document().expect("the replica's document").slides[0].id.0;
        ada.submit(vec![Op::Notes { slide: deckcraft_collab_adapter::SlideKey(slide), text: "Agenda".into() }]).expect("the edit is queued");
        ada.drive(0).expect("ada drains her answer");
        assert_eq!(ada.applied(), 1, "one command-class set, one accepted version");
        assert!(ada.idle(), "the answer settled the queue");

        bo.drive(0).expect("bo drains the fan-out");
        let document = bo.take_changed().expect("the room's set reached bo's replica");
        assert_eq!(notes_text(&json!(&*document)), "Agenda");
        assert_eq!(bo.applied(), 1);
        assert!(bo.take_changed().is_none(), "an unchanged replica is not re-adopted");
    }

    #[test]
    fn a_structural_edit_lands_after_the_room_grants_its_scope() {
        let hub = MockHub::new();
        let mut bo = feed(&hub, "bo-token", "bo@example.com", "Bo");
        bo.drive(0).expect("bo connects");
        let mut ada = feed(&hub, "ada-token", "ada@example.com", "Ada");
        ada.drive(0).expect("ada connects");

        ada.submit(vec![Op::SlideInsert { layout: "blank".into(), at: 1 }]).expect("the edit is queued");
        assert!(!ada.idle(), "a structural set waits for its lock, not the answer alone");
        ada.drive(0).expect("the lock is granted and the set travels");
        ada.drive(0).expect("ada drains the answer");
        assert_eq!(ada.applied(), 1, "the structural set landed");

        bo.drive(0).expect("bo drains the fan-out");
        let document = bo.take_changed().expect("the slide reached bo's replica");
        assert_eq!(document.slides.len(), 2);
        assert_eq!(bo.applied(), 1);
    }

    #[test]
    fn a_held_scope_refuses_the_structural_edit_and_keeps_the_document() {
        let hub = MockHub::new();
        let mut bo = feed(&hub, "bo-token", "bo@example.com", "Bo");
        bo.drive(0).expect("bo connects");
        let mut ada = feed(&hub, "ada-token", "ada@example.com", "Ada");
        ada.drive(0).expect("ada connects");

        // Bo keeps the presentation scope: his next structural step is the only one that lands.
        let bytes = bo.client.lock(Scope::presentation()).expect("the lock is queued").expect("the socket is live");
        bo.send(bytes).expect("the lock travels");
        bo.drive(0).expect("bo drains the grant");
        assert_eq!(bo.client.held().len(), 1, "bo holds the scope");

        ada.submit(vec![Op::SlideInsert { layout: "blank".into(), at: 1 }]).expect("the edit is queued");
        ada.drive(0).expect("ada drains the lock answer");
        let reason = ada.take_refusal().expect("the held scope refuses the edit");
        assert!(reason.contains("holds the lock"), "the reason names the lock: {reason}");
        assert_eq!(ada.applied(), 0, "nothing landed");
        assert!(ada.idle(), "the refused set left no queue behind");
        // The rollback marker is set: the caller puts the replacement document back.
        assert!(ada.take_changed().is_some(), "the refusal asks for an adoption");
    }

    #[test]
    fn a_restarted_client_does_not_reuse_a_set_id() {
        let hub = MockHub::new();
        let mut ada = feed(&hub, "ada-token", "ada@example.com", "Ada");
        ada.drive(0).expect("ada connects");
        let slide = ada.document().expect("the replica's document").slides[0].id.0;
        ada.submit(vec![Op::Notes { slide: deckcraft_collab_adapter::SlideKey(slide), text: "Agenda".into() }]).expect("the edit is queued");
        ada.drive(0).expect("ada drains her answer");
        assert_eq!(ada.applied(), 1);
        let bytes = ada.client.leave().expect("a leave frame");
        ada.send(bytes).expect("the leave travels");

        // The same person comes back to the same room: the counter starts again, the base does
        // not, so the room sees a new id and not an old one under a different write.
        let mut again = feed(&hub, "ada-token", "ada@example.com", "Ada");
        again.drive(0).expect("the restart joins the room");
        again.submit(vec![Op::Notes { slide: deckcraft_collab_adapter::SlideKey(slide), text: "Again".into() }]).expect("the edit is queued");
        again.drive(0).expect("the restart drains its answer");
        assert_eq!(again.applied(), 2, "the restarted client's first set is accepted");
    }

    /// A link that is still connecting: it refuses writes until the page's socket opens, exactly
    /// as a browser's `WebSocket` does, and reports `Open` on the tick after it did.
    struct ConnectingLink {
        open: Rc<Cell<bool>>,
        reported: Rc<Cell<bool>>,
        sent: Rc<RefCell<Vec<Vec<u8>>>>,
    }

    impl Link for ConnectingLink {
        fn send(&mut self, bytes: Vec<u8>) -> Result<(), LinkError> {
            if !self.open.get() {
                return Err(LinkError::Io("the socket is still connecting".into()));
            }
            self.sent.borrow_mut().push(bytes);
            Ok(())
        }

        fn poll(&mut self) -> Option<LinkEvent> {
            if self.open.get() && !self.reported.replace(true) {
                return Some(LinkEvent::Open);
            }
            None
        }

        fn close(&mut self) {}
    }

    /// A write a connecting socket refuses waits for its `open` event instead of failing the room.
    #[test]
    fn an_auth_a_connecting_socket_refused_is_sent_when_it_opens() {
        let session = session("ada-token", "ada@example.com", "Ada");
        let open = Rc::new(Cell::new(false));
        let sent = Rc::new(RefCell::new(Vec::new()));
        let link = ConnectingLink { open: Rc::clone(&open), reported: Rc::new(Cell::new(false)), sent: Rc::clone(&sent) };
        let mut feed = ClientFeed::connect(&session, Box::new(link));
        feed.drive(0).expect("a refused write while the socket connects is not a room error");
        assert!(sent.borrow().is_empty(), "nothing was written to a socket that is not open");
        open.set(true);
        feed.drive(0).expect("the open event sends the held frame");
        assert_eq!(sent.borrow().len(), 1, "the auth is written once the socket opens");
        assert!(matches!(ClientMsg::decode(&sent.borrow()[0]), Ok(ClientMsg::Auth { .. })), "the held frame is the auth");
    }

    /// A feed whose room becomes live partway through, as a browser's socket does.
    struct PresenceFeed {
        live: Rc<Cell<bool>>,
        announcements: Rc<Cell<usize>>,
    }

    impl RoomFeed for PresenceFeed {
        fn local(&self) -> RoomRow {
            RoomRow {
                actor: "ada@example.com".into(),
                name: "Ada".into(),
                role: ParticipantRole::Editor,
                slide: None,
                shapes: Vec::new(),
                cursor: None,
            }
        }
        fn status(&self) -> Status {
            if self.live.get() { Status::Synced } else { Status::Connecting }
        }
        fn drive(&mut self, _elapsed_ms: u64) -> Result<(), String> {
            Ok(())
        }
        fn publish(&mut self, _state: &State) -> Result<bool, String> {
            if !self.live.get() {
                return Ok(false);
            }
            self.announcements.set(self.announcements.get() + 1);
            Ok(true)
        }
        fn read_room(&self) -> Result<RoomSnapshot, String> {
            Ok(RoomSnapshot { me: self.local(), peers: Vec::new(), version: 0 })
        }
    }

    /// Presence is ephemeral: a socket that is not live announces nothing, and a reconnect says
    /// the state again because the room forgot the peer when its socket retired.
    #[test]
    fn presence_waits_for_the_room_and_a_reconnect_announces_it_again() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        let live = Rc::new(Cell::new(false));
        let announcements = Rc::new(Cell::new(0));
        let mut room = Live::with(1, Box::new(PresenceFeed { live: Rc::clone(&live), announcements: Rc::clone(&announcements) }));
        room.tick(&mut app, Duration::from_millis(16));
        assert_eq!(announcements.get(), 0, "nothing is announced before the room is live");
        live.set(true);
        room.tick(&mut app, Duration::from_millis(16));
        assert_eq!(announcements.get(), 1, "the state is announced once the room answers");
        room.tick(&mut app, Duration::from_millis(16));
        assert_eq!(announcements.get(), 1, "an unchanged state is not repeated");
        live.set(false);
        room.tick(&mut app, Duration::from_millis(16));
        live.set(true);
        room.tick(&mut app, Duration::from_millis(16));
        assert_eq!(announcements.get(), 2, "a reconnect says the state again: the room forgot the peer");
    }

    /// The pane's `(you)` marker comes from the room's identity for this side; a page's display
    /// name (`Ana`) is not the account id the room hands back (`ana`).
    #[test]
    fn the_local_row_is_keyed_by_the_room_identity_not_the_page_name() {
        let session = session("ada-token", "Ada", "Ada");
        let room = RoomSnapshot {
            me: RoomRow {
                actor: "ada@example.com".into(),
                name: "Ada".into(),
                role: ParticipantRole::Editor,
                slide: Some(2),
                shapes: Vec::new(),
                cursor: None,
            },
            peers: Vec::new(),
            version: 3,
        };
        let view = view(&session, &room, LinkState::Synced, None);
        assert_eq!(view.me.as_deref(), Some("ada@example.com"), "the room's identity marks the local row");
        assert_eq!(view.participants[0].name, "Ada", "the local label stays the page's name");
    }

    /// A feed the capture path can submit to without a socket.
    struct Recorder {
        submitted: Vec<Vec<Op>>,
        uploads: Vec<Vec<(u32, String, Vec<u8>)>>,
        document: Option<Arc<Presentation>>,
        busy: bool,
    }

    impl Recorder {
        fn new(document: Arc<Presentation>) -> Self {
            Self { submitted: Vec::new(), uploads: Vec::new(), document: Some(document), busy: false }
        }
    }

    impl RoomFeed for Recorder {
        fn local(&self) -> RoomRow {
            RoomRow {
                actor: "ada@example.com".into(),
                name: "Ada".into(),
                role: ParticipantRole::Editor,
                slide: None,
                shapes: Vec::new(),
                cursor: None,
            }
        }
        fn status(&self) -> Status {
            Status::Synced
        }
        fn drive(&mut self, _elapsed_ms: u64) -> Result<(), String> {
            Ok(())
        }
        fn publish(&mut self, _state: &State) -> Result<bool, String> {
            Ok(true)
        }
        fn read_room(&self) -> Result<RoomSnapshot, String> {
            Ok(RoomSnapshot { me: self.local(), peers: Vec::new(), version: 0 })
        }
        fn document(&self) -> Option<Arc<Presentation>> {
            self.document.clone()
        }
        fn idle(&self) -> bool {
            !self.busy
        }
        fn submit(&mut self, ops: Vec<Op>) -> Result<(), String> {
            self.submitted.push(ops);
            self.busy = true;
            Ok(())
        }
        fn submit_media(&mut self, ops: Vec<Op>, uploads: Vec<(u32, String, Vec<u8>)>) -> Result<(), String> {
            if uploads.is_empty() {
                return self.submit(ops);
            }
            self.submitted.push(ops);
            self.uploads.push(uploads);
            self.busy = true;
            Ok(())
        }
    }

    /// The production window on a bare context, as the in-process room's tests build it.
    fn test_app(ctx: &egui::Context) -> SlideApp {
        use crate::Platform;
        let host = craft::host::Host::builder(craft::host::AppInfo { id: "deckcraft", name: "DeckCraft", version: "test" })
            .files(Arc::new(craft::host::ScriptedFiles::new()))
            .build();
        let platform = Platform {
            install: craft::ui::runtime::InstallSpec::new(Default::default(), Arc::new(craft::window::system::SystemWindows))
                .app_id("deckcraft")
                .clipboard(craft::platform::clipboard::Clipboard::new(craft::platform::clipboard::MemoryClipboard::default())),
            host,
            settings: craft::settings::Location::Memory,
            intake: None,
            audio_out: None,
            control: None,
            frame: craft::window::policy::Frame::Native,
            at_exit: None,
        };
        let mut app = SlideApp::new(ctx, platform).expect("test window");
        app.session = deckcraft_engine::Session::with_new();
        app.capture_local_edits = true;
        app
    }

    #[test]
    fn a_captured_command_is_one_set_and_the_rest_waits_for_its_answer() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        app.run("slide.notes", json!({"index": 0, "text": "Agenda"})).expect("the notes command runs");
        app.run("slide.notes", json!({"index": 0, "text": "Agenda\nTwo"})).expect("the second command runs");
        let document = app.session.active().expect("a document").doc.clone();
        let mut feed = Recorder::new(document);
        share_local(&mut app, &mut feed).expect("the captured edit is shared");

        assert_eq!(feed.submitted.len(), 1, "one set travels at a time");
        assert!(matches!(feed.submitted[0].as_slice(), [Op::Notes { text, .. }] if text == "Agenda"));
        assert_eq!(app.local_edits.len(), 1, "the second command waits for the answer");
    }

    #[test]
    fn a_group_and_an_ungroup_are_captured_as_arrangement_steps() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        // The two shapes are seeded outside the capture: the steps under test are the group and
        // the ungroup that follows.
        app.capture_local_edits = false;
        let first = app.run("shape.insert", json!({"preset": "rect", "rect": [80.0, 80.0, 100.0, 60.0]})).expect("first shape");
        let second = app.run("shape.insert", json!({"preset": "ellipse", "rect": [200.0, 80.0, 100.0, 60.0]})).expect("second shape");
        let ids = [first["id"].as_u64().expect("id"), second["id"].as_u64().expect("id")];
        app.session.execute("edit.select", &json!({"ids": ids})).expect("both shapes are selected");
        app.capture_local_edits = true;
        app.run("arrange.group", json!({})).expect("the group command runs");

        let document = app.session.active().expect("a document").doc.clone();
        let mut feed = Recorder::new(document);
        share_local(&mut app, &mut feed).expect("the group is shared");
        assert_eq!(feed.submitted.len(), 1, "one set travels");
        let [Op::Arrange { change: Arrange::Group { members } }] = feed.submitted[0].as_slice() else {
            panic!("a group is one arrangement step");
        };
        assert_eq!(members.len(), 2, "both shapes are members");
        assert!(ids.contains(&(members[0].shape as u64)) && ids.contains(&(members[1].shape as u64)), "the members are the selected shapes");

        let group = {
            let document = app.session.active().expect("a document").doc.clone();
            document.slides[0].shapes.iter().find(|shape| shape.is_group()).expect("the group").id.0
        };
        app.session.execute("edit.select", &json!({"ids": [group]})).expect("the group is selected");
        app.run("arrange.ungroup", json!({})).expect("the ungroup command runs");
        let document = app.session.active().expect("a document").doc.clone();
        let mut feed = Recorder::new(document);
        share_local(&mut app, &mut feed).expect("the ungroup is shared");
        let [Op::Arrange { change: Arrange::Ungroup { group: removed } }] = feed.submitted[0].as_slice() else {
            panic!("an ungroup is one arrangement step over the group key");
        };
        assert_eq!(removed.shape, group, "the step names the group that was ungrouped");
    }

    #[test]
    fn an_edit_the_adapter_cannot_carry_is_refused_and_the_room_document_comes_back() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        // The shape is already shared: the refusal this test checks belongs to the effects edit.
        app.capture_local_edits = false;
        let inserted = app.run("shape.insert", json!({"preset": "rect", "rect": [80.0, 80.0, 200.0, 120.0], "text": "Hello"})).expect("a shape");
        app.capture_local_edits = true;
        let shared = app.session.active().expect("a document").doc.clone();
        let shape = inserted.get("id").and_then(Value::as_u64).expect("the new shape's id");
        app.session.execute("edit.select", &json!({"ids": [shape]})).expect("the shape is selected");
        app.run("shape.effects", json!({"reflection": "full"})).expect("the reflection runs");

        let mut live = Live::with(1, Box::new(Recorder::new(shared.clone())));
        let step = live.tick(&mut app, Duration::ZERO);
        assert!(step.restored, "the edit is refused");
        assert!(matches!(step.status, Some(Status::Synced)), "the transport state is unchanged");
        assert_eq!(json!(&*app.session.active().expect("a document").doc), json!(&*shared), "the room's document is back");
        let status = app.status.as_ref().expect("a status note").0.clone();
        assert!(status.starts_with("Not shared:"), "the refusal is explained: {status}");
    }

    #[test]
    fn a_session_pump_step_brings_the_room_document_and_presence_into_the_app() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        app.apply_collab_session(session("ada-token", "ada@example.com", "Ada"));
        let uid = app.session.active().expect("a document").uid;
        let hub = MockHub::new();
        let mut bo = feed(&hub, "bo-token", "bo@example.com", "Bo");
        bo.drive(0).expect("bo connects");
        let slide = bo.document().expect("bo's replica").slides[0].id.0;
        bo.submit(vec![Op::Notes { slide: deckcraft_collab_adapter::SlideKey(slide), text: "Agenda".into() }]).expect("the edit is queued");
        bo.drive(0).expect("bo's set is accepted");
        bo.publish(&still(2)).expect("bo's page publishes");
        bo.drive(0).expect("bo's presence travels");

        let mut pump = SessionPump::with_live(Live::with(uid, Box::new(feed(&hub, "ada-token", "ada@example.com", "Ada"))));
        let step = pump.tick(&mut app, &ctx, Duration::ZERO).expect("the app has a session");
        assert!(pump.active(), "the live room is the document's editor");
        assert!(app.capture_local_edits, "commands are captured for the socket");
        // The welcome snapshot carries Bo's accepted set: the replica is the document the app holds.
        let document = app.session.active().expect("a document").doc.clone();
        assert_eq!(notes_text(&json!(&*document)), "Agenda", "the room's document reached the engine");
        let room = step.room.expect("the first tick reads").expect("the room reads");
        assert_eq!(room.peers.iter().map(|peer| peer.name.as_str()).collect::<Vec<_>>(), vec!["bo@example.com"]);
        assert_eq!(room.peers[0].slide, Some(2), "Bo's page is in the read");
        assert!(matches!(app.presence.status, LinkState::Synced), "the pane shows the transport's state");
        assert_eq!(app.presence.me.as_deref(), Some("ada@example.com"));
        assert!(
            app.presence.participants.iter().any(|peer| peer.name == "bo@example.com" && peer.slide == Some(3)),
            "Bo's row and page reached the pane"
        );
    }

    #[test]
    fn a_peer_selection_and_caret_reach_the_slide_as_marks() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        app.apply_collab_session(session("ada-token", "ada@example.com", "Ada"));
        let uid = app.session.active().expect("a document").uid;
        let hub = MockHub::new();
        let mut bo = feed(&hub, "bo-token", "bo@example.com", "Bo");
        bo.drive(0).expect("bo connects");
        let slide = bo.document().expect("bo's replica").slides[0].id.0;
        bo.submit(vec![Op::ShapeInsert {
            slide: deckcraft_collab_adapter::SlideKey(slide),
            preset: "rect".into(),
            rect: [80.0, 80.0, 520.0, 90.0],
            text: Some("Shared".into()),
        }])
        .expect("the shape is queued");
        bo.drive(0).expect("the lock is granted and the set travels");
        bo.drive(0).expect("bo drains the answer");
        assert_eq!(bo.applied(), 1, "the shape landed in the room");
        let document = bo.document().expect("bo's replica");
        let shape = document.slides[0]
            .shapes
            .iter()
            .rev()
            .find(|shape| shape.text.as_ref().is_some_and(|text| text.text().contains("Shared")))
            .expect("the inserted shape");
        let id = shape.id.0;
        let bounds = shape.xfrm.expect("the inserted shape has a box").bounds();

        bo.publish(&State { slide: 0, shapes: vec![id], cursor: Some(Cursor { slide: 0, x: 90.0, y0: 100.0, y1: 120.0 }) })
            .expect("bo's selection and caret publish");
        bo.drive(0).expect("bo's presence travels");

        let mut pump = SessionPump::with_live(Live::with(uid, Box::new(feed(&hub, "ada-token", "ada@example.com", "Ada"))));
        let step = pump.tick(&mut app, &ctx, Duration::ZERO).expect("the app has a session");
        assert!(step.adopted, "the welcome snapshot brings the shared shape");
        assert!(step.room.is_some(), "the first tick reads the room");
        let mark = app.presence.marks.iter().find(|mark| mark.actor == "bo@example.com").expect("bo's selection is a mark on the slide");
        assert_eq!(mark.caret, Some((Point::new(90.0, 100.0), Point::new(90.0, 120.0))), "the caret is in slide coordinates");
        assert_eq!(
            mark.corners,
            [Point::new(bounds.x0, bounds.y0), Point::new(bounds.x1, bounds.y0), Point::new(bounds.x1, bounds.y1), Point::new(bounds.x0, bounds.y1)],
            "the frame follows the selected shape"
        );
    }

    #[test]
    fn a_host_history_move_takes_back_only_its_actor_and_reaches_every_replica() {
        let hub = MockHub::new();
        let mut ada = feed(&hub, "ada-token", "ada@example.com", "Ada");
        ada.drive(0).expect("ada connects");
        let mut bo = feed(&hub, "bo-token", "bo@example.com", "Bo");
        bo.drive(0).expect("bo connects");
        let slide = ada.document().expect("the replica's document").slides[0].id.0;

        ada.submit(vec![Op::ShapeInsert {
            slide: deckcraft_collab_adapter::SlideKey(slide),
            preset: "rect".into(),
            rect: [80.0, 80.0, 200.0, 120.0],
            text: Some("Ada".into()),
        }])
        .expect("ada's shape is queued");
        ada.drive(0).expect("the lock is granted and the set travels");
        ada.drive(0).expect("ada drains her answer");
        assert_eq!(ada.applied(), 1);
        bo.drive(0).expect("bo adopts ada's shape");
        assert_eq!(bo.applied(), 1);

        bo.submit(vec![Op::Notes { slide: deckcraft_collab_adapter::SlideKey(slide), text: "Bo's notes".into() }]).expect("bo's notes are queued");
        bo.drive(0).expect("bo drains his answer");
        assert_eq!(bo.applied(), 2);
        ada.drive(0).expect("ada adopts bo's notes");

        // The room moves Ada's history, not a client's: the journaled set is an apply for every
        // replica, so both windows show Ada's step taken back and Bo's later edit standing.
        let deliveries = hub.borrow_mut().server.undo("ada@example.com").expect("the host moves ada's history");
        hub.borrow_mut().route(deliveries);
        ada.drive(0).expect("ada applies her own rollback");
        bo.drive(0).expect("bo applies ada's rollback");
        assert_eq!(ada.applied(), 3, "the undo is a set of its own");
        assert_eq!(bo.applied(), 3);
        for (name, replica) in [("ada", &ada), ("bo", &bo)] {
            let document = replica.document().expect("a replica");
            let has_ada = document.slides[0].shapes.iter().any(|shape| shape.text.as_ref().is_some_and(|text| text.text().contains("Ada")));
            assert!(!has_ada, "{name} sees ada's shape gone");
            assert_eq!(notes_text(&json!(&*document)), "Bo's notes", "{name} keeps the peer's later edit");
        }
    }

    #[test]
    fn a_windows_history_request_moves_the_room_stack_and_reaches_every_replica() {
        let hub = MockHub::new();
        let mut ada = feed(&hub, "ada-token", "ada@example.com", "Ada");
        ada.drive(0).expect("ada connects");
        let mut bo = feed(&hub, "bo-token", "bo@example.com", "Bo");
        bo.drive(0).expect("bo connects");
        let slide = ada.document().expect("the replica's document").slides[0].id.0;

        ada.submit(vec![Op::ShapeInsert {
            slide: deckcraft_collab_adapter::SlideKey(slide),
            preset: "rect".into(),
            rect: [80.0, 80.0, 200.0, 120.0],
            text: Some("Ada".into()),
        }])
        .expect("ada's shape is queued");
        ada.drive(0).expect("the lock is granted and the set travels");
        ada.drive(0).expect("ada drains her answer");
        bo.drive(0).expect("bo adopts ada's shape");

        bo.submit(vec![Op::Notes { slide: deckcraft_collab_adapter::SlideKey(slide), text: "Bo's notes".into() }]).expect("bo's notes are queued");
        bo.drive(0).expect("bo drains his answer");
        ada.drive(0).expect("ada adopts bo's notes");
        assert_eq!(ada.applied(), 2);

        // The window asks the room instead of moving a stack of its own: the frame names no set,
        // the room moves the stack it keeps for Ada, and both replicas adopt the journaled
        // rollback. Bo's later edit stands.
        ada.history(true).expect("ada's undo request travels");
        ada.drive(0).expect("the room answers the request with the rollback");
        bo.drive(0).expect("bo adopts ada's rollback");
        assert_eq!(ada.applied(), 3, "the undo is a set of its own");
        assert_eq!(bo.applied(), 3);
        for (name, replica) in [("ada", &ada), ("bo", &bo)] {
            let document = replica.document().expect("a replica");
            let has_ada = document.slides[0].shapes.iter().any(|shape| shape.text.as_ref().is_some_and(|text| text.text().contains("Ada")));
            assert!(!has_ada, "{name} sees ada's shape gone");
            assert_eq!(notes_text(&json!(&*document)), "Bo's notes", "{name} keeps the peer's later edit");
        }

        // The same request replays the step: a redo travels like an undo and names no set either.
        ada.history(false).expect("ada's redo request travels");
        ada.drive(0).expect("the room answers the redo");
        bo.drive(0).expect("bo adopts ada's redo");
        assert_eq!(ada.applied(), 4);
        let document = ada.document().expect("a replica");
        assert!(
            document.slides[0].shapes.iter().any(|shape| shape.text.as_ref().is_some_and(|text| text.text().contains("Ada"))),
            "the redo replays ada's step"
        );
    }

    #[test]
    fn a_group_travels_to_the_peer_and_an_undo_keeps_the_peers_edit() {
        // Three shapes on the first slide and a text body on the second, so the peer's later edit
        // is away from the slide an arrangement step touches.
        let mut engine = Engine::with_new();
        engine.execute("file.new", &json!({})).expect("a presentation");
        let title = engine.doc().expect("doc").doc.slides[0].id;
        engine.execute("slide.new", &json!({"layout": "blank", "at": 1})).expect("a blank slide");
        engine.execute("slide.delete", &json!({"ids": [title.0]})).expect("drop the title slide");
        for (index, preset) in ["rect", "ellipse", "rect"].iter().enumerate() {
            let x = 100 + 60 * index;
            engine.execute("shape.insert", &json!({"preset": preset, "rect": [x, 100, 50, 50]})).expect("a shape");
        }
        engine.execute("slide.new", &json!({"layout": "blank", "at": 1})).expect("a second slide");
        engine.execute("shape.insert", &json!({"preset": "rect", "rect": [10, 10, 50, 50], "text": "peer"})).expect("the peer body");
        let hub = MockHub::with_engine(engine);

        let mut ada = feed(&hub, "ada-token", "ada@example.com", "Ada");
        ada.drive(0).expect("ada connects");
        let mut bo = feed(&hub, "bo-token", "bo@example.com", "Bo");
        bo.drive(0).expect("bo connects");
        let [a, b, c] = {
            let document = ada.document().expect("ada's replica");
            let slide = document.slides[0].id.0;
            let keys: Vec<ShapeKey> = document.slides[0].shapes.iter().map(|shape| ShapeKey { slide, shape: shape.id.0 }).collect();
            [keys[0], keys[1], keys[2]]
        };

        // Ada groups the two lower shapes; the peer adopts the same tree.
        ada.submit(vec![Op::Arrange { change: Arrange::Group { members: vec![a, b] } }]).expect("ada's group is queued");
        ada.drive(0).expect("the lock is granted and the set travels");
        ada.drive(0).expect("ada drains her answer");
        assert_eq!(ada.applied(), 1, "the group landed in the room");
        bo.drive(0).expect("bo adopts ada's group");

        for (name, replica) in [("ada", &ada), ("bo", &bo)] {
            let document = replica.document().expect("a replica");
            assert_eq!(document.slides[0].shapes.len(), 2, "{name} sees one node where two shapes were");
            let group = &document.slides[0].shapes[0];
            assert!(group.is_group(), "{name} sees the group");
            let deckcraft_model::ShapeKind::Group { children, .. } = &group.kind else { panic!("the first shape is the group") };
            assert_eq!(
                children.iter().map(|shape| shape.id.0).collect::<Vec<_>>(),
                vec![a.shape, b.shape],
                "{name} sees the nesting and paint order"
            );
            assert_eq!(document.slides[0].shapes[1].id.0, c.shape, "{name} keeps c above the group at the topmost member's slot");
        }

        // Bo edits the second slide; Ada's undo of her group must leave it standing.
        let peer = {
            let document = bo.document().expect("bo's replica");
            ShapeKey { slide: document.slides[1].id.0, shape: document.slides[1].shapes[0].id.0 }
        };
        bo.submit(vec![Op::TextSet { shape: peer, text: "bo's".into() }]).expect("bo's edit is queued");
        bo.drive(0).expect("bo drains his answer");
        assert_eq!(bo.applied(), 2);
        ada.drive(0).expect("ada adopts bo's edit");

        // The room moves Ada's history, not a client's: both replicas see the group taken back
        // while Bo's edit on the other slide stays.
        let deliveries = hub.borrow_mut().server.undo("ada@example.com").expect("the host moves ada's history");
        hub.borrow_mut().route(deliveries);
        ada.drive(0).expect("ada applies her own rollback");
        bo.drive(0).expect("bo applies ada's rollback");
        assert_eq!(ada.applied(), 3, "the undo is a set of its own");
        assert_eq!(bo.applied(), 3);
        for (name, replica) in [("ada", &ada), ("bo", &bo)] {
            let document = replica.document().expect("a replica");
            assert_eq!(document.slides[0].shapes.len(), 3, "{name} has the pre-group tree back");
            assert!(document.slides[0].shapes.iter().all(|shape| !shape.is_group()), "{name} sees no group");
            let text = document.slides[1].shapes[0].text.as_ref().map(deckcraft_model::TextBody::text).unwrap_or_default();
            assert_eq!(text, "bo's", "{name} keeps the peer's edit away from the slide");
        }

        // A move is an ordered set too: the peer follows the z-order it names.
        ada.submit(vec![Op::Arrange {
            change: Arrange::Move { shape: c, to: deckcraft_collab_adapter::Place { parent: None, order: ZOrder::Back } },
        }])
        .expect("ada moves c to the back");
        ada.drive(0).expect("the lock is granted");
        ada.drive(0).expect("ada drains her answer");
        bo.drive(0).expect("bo adopts the move");
        let document = bo.document().expect("bo's replica");
        assert_eq!(document.slides[0].shapes[0].id.0, c.shape, "bo sees c at the back");
    }

    #[test]
    fn a_spent_stack_is_refused_as_a_history_move_not_a_set() {
        let hub = MockHub::new();
        let mut ada = feed(&hub, "ada-token", "ada@example.com", "Ada");
        ada.drive(0).expect("ada connects");

        // Nothing was authored, so the room has no step to take back. The refusal answers the
        // request; the client's pending set queue and the replica's version stay where they are.
        ada.history(true).expect("the request travels");
        ada.drive(0).expect("the answer arrives");
        assert_eq!(ada.applied(), 0, "a refused history move changes no version");
        assert!(ada.take_history_error().is_some_and(|error| !error.is_empty()), "the refusal is shown");
        assert!(ada.idle(), "a refused request leaves nothing in flight");
    }

    #[test]
    fn a_windows_undo_asks_the_room_through_the_host_seam() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        app.apply_collab_session(session("ada-token", "ada@example.com", "Ada"));
        let uid = app.session.active().expect("a document").uid;
        let hub = MockHub::new();
        let mut pump = SessionPump::with_live(Live::with(uid, Box::new(feed(&hub, "ada-token", "ada@example.com", "Ada"))));
        pump.tick(&mut app, &ctx, Duration::ZERO).expect("the app has a session");
        assert!(app.room_history && app.room_undo && app.room_redo, "the live room owns the history rows");

        app.run("slide.notes", json!({"index": 0, "text": "Agenda"})).expect("the notes command runs");
        for _ in 0..4 {
            pump.tick(&mut app, &ctx, Duration::ZERO).expect("the app has a session");
        }
        assert_eq!(notes_text(&json!(&*app.session.active().expect("a document").doc)), "Agenda", "the room took the step");

        app.run("edit.undo", json!({})).expect("the window asks the room");
        for _ in 0..4 {
            pump.tick(&mut app, &ctx, Duration::ZERO).expect("the app has a session");
        }
        assert_eq!(notes_text(&json!(&*app.session.active().expect("a document").doc)), "", "the room's rollback is the document");
    }

    #[test]
    fn a_refused_publish_is_the_panes_error_state() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        app.apply_collab_session(session("ada-token", "ada@example.com", "Ada"));
        let uid = app.session.active().expect("a document").uid;
        let mut pump = SessionPump::with_live(Live::with(uid, Box::new(FailingFeed)));
        let step = pump.tick(&mut app, &ctx, Duration::ZERO).expect("the app has a session");
        assert!(matches!(step.status, Some(Status::Error { retryable: true, .. })), "the publish failure is the step's status");
        assert_eq!(app.presence.status, LinkState::Error, "the pane says the sync failed instead of claiming `Synced`");
        assert!(app.status.as_ref().is_some_and(|(note, _)| note.starts_with("Collaboration:")), "the reason reaches the status bar");
    }

    #[test]
    fn a_launch_without_a_session_leaves_the_single_user_editor_alone() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        app.capture_local_edits = false;
        let before = app.session.active().expect("a document").doc.clone();
        let mut pump = SessionPump::new();
        assert!(pump.tick(&mut app, &ctx, Duration::ZERO).is_none(), "no session, no live room");
        assert!(!pump.active());
        assert!(!app.capture_local_edits, "nothing is captured for a socket that is not there");
        assert!(!app.presence.enabled, "the in-process pane is untouched");
        assert!(Arc::ptr_eq(&before, &app.session.active().expect("a document").doc), "the document did not move");
    }

    #[test]
    fn transition_and_animation_commands_are_captured_as_playback_steps() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        app.capture_local_edits = false;
        let inserted = app.run("shape.insert", json!({"preset": "rect", "rect": [80.0, 80.0, 160.0, 100.0]})).expect("shape");
        let shape = inserted["id"].as_u64().expect("shape id");
        app.capture_local_edits = true;

        app.run("transition.set", json!({"kind": "fade", "option": "smoothly", "duration": 1200, "index": 0})).expect("transition command");
        let document = app.session.active().expect("a document").doc.clone();
        let mut feed = Recorder::new(document);
        share_local(&mut app, &mut feed).expect("the transition is captured and proved");
        let [Op::Transition { transition: Some(transition), .. }] = feed.submitted[0].as_slice() else {
            panic!("a transition edit is one Op::Transition step");
        };
        assert_eq!((transition.kind.as_str(), transition.duration_ms), ("fade", 1200));

        app.run("animation.add", json!({"ids": [shape], "effect": "fly", "option": "l", "start": "afterPrevious", "duration": 800}))
            .expect("animation command");
        let document = app.session.active().expect("a document").doc.clone();
        let mut feed = Recorder::new(document);
        share_local(&mut app, &mut feed).expect("the animation is captured and proved");
        let [Op::AnimationEdit { edit: AnimationEdit::Add { animation }, .. }] = feed.submitted[0].as_slice() else {
            panic!("an animation add is one Op::AnimationEdit::Add step");
        };
        assert_eq!((animation.effect.as_str(), animation.duration_ms), ("fly", 800));
        assert_eq!(animation.start, deckcraft_model::AnimStart::AfterPrevious);
    }

    #[test]
    fn a_rich_playback_value_survives_a_later_animation_and_transition_edit() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        app.capture_local_edits = false;
        let inserted = app.run("shape.insert", json!({"preset": "rect", "rect": [80.0, 80.0, 160.0, 100.0]})).expect("shape");
        let shape = inserted["id"].as_u64().expect("shape id") as u32;
        app.session
            .edit(|doc, _| {
                let slide = Arc::make_mut(&mut doc.slides[0]);
                slide.transition = Some(deckcraft_model::Transition {
                    kind: "fade".into(),
                    option: "smoothly".into(),
                    duration_ms: 1200,
                    raw: Some("<p:transition>kept</p:transition>".into()),
                    ..Default::default()
                });
                slide.animations = vec![deckcraft_model::Animation {
                    shape: deckcraft_model::ShapeId(shape),
                    trigger: Some(deckcraft_model::ShapeId(shape)),
                    text_build: deckcraft_model::anim::TextBuild::ByWord,
                    preset_id: Some(2),
                    preset_subtype: Some(4),
                    effect: "fly".into(),
                    ..Default::default()
                }];
                Ok(())
            })
            .expect("seed the playback values");
        app.capture_local_edits = true;

        // An animation command sends only the list; the proof keeps the rich transition (raw XML).
        app.run("animation.add", json!({"ids": [shape], "effect": "pulse"})).expect("animation command");
        let document = app.session.active().expect("a document").doc.clone();
        let mut feed = Recorder::new(document);
        share_local(&mut app, &mut feed).expect("the animation is shared with the transition intact");
        assert!(matches!(feed.submitted[0].as_slice(), [Op::AnimationEdit { .. }]), "only the animation list edit is sent");
        let held = app.session.active().expect("a document").doc.slides[0].clone();
        assert_eq!(held.transition.as_ref().and_then(|t| t.raw.as_deref()), Some("<p:transition>kept</p:transition>"));
        assert_eq!(held.animations[0].preset_id, Some(2));

        // A transition command sends only the transition; the rich animation list stays exact.
        app.run("transition.set", json!({"kind": "wipe", "option": "r", "index": 0})).expect("transition command");
        let document = app.session.active().expect("a document").doc.clone();
        let mut feed = Recorder::new(document);
        share_local(&mut app, &mut feed).expect("the transition is shared with the animation list intact");
        assert!(matches!(feed.submitted[0].as_slice(), [Op::Transition { .. }]), "only the transition is sent");
        let held = app.session.active().expect("a document").doc.slides[0].clone();
        assert_eq!(held.animations[0].preset_id, Some(2));
        assert_eq!(held.animations[0].text_build, deckcraft_model::anim::TextBuild::ByWord);
    }
    #[test]
    fn per_index_animation_commands_and_apply_all_are_structured_steps() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        app.capture_local_edits = false;
        let first =
            app.run("shape.insert", json!({"preset": "rect", "rect": [80.0, 80.0, 160.0, 100.0]})).expect("shape")["id"].as_u64().expect("shape id");
        let second = app.run("shape.insert", json!({"preset": "ellipse", "rect": [260.0, 80.0, 160.0, 100.0]})).expect("shape")["id"]
            .as_u64()
            .expect("shape id");
        app.capture_local_edits = true;

        let ops = captured_command(
            &mut app,
            "animation.add",
            json!({"ids": [first], "effect": "fly", "option": "l", "start": "afterPrevious", "duration": 800}),
        );
        assert!(matches!(ops.as_slice(), [Op::AnimationEdit { edit: AnimationEdit::Add { animation }, .. }]
            if animation.shape.0 == first as u32 && animation.effect == "fly" && animation.duration_ms == 800));
        let ops = captured_command(&mut app, "animation.add", json!({"ids": [second], "effect": "pulse"}));
        assert!(matches!(ops.as_slice(), [Op::AnimationEdit { edit: AnimationEdit::Add { animation }, .. }] if animation.shape.0 == second as u32));
        let ops = captured_command(&mut app, "animation.move", json!({"index": 1, "to": 0}));
        assert!(matches!(ops.as_slice(), [Op::AnimationEdit { edit: AnimationEdit::Move { index: 1, to: 0 }, .. }]), "{ops:?}");
        let ops = captured_command(
            &mut app,
            "animation.timing",
            json!({"index": 0, "trigger": first, "duration": 900, "delay": 20, "repeat": 2, "rewind": true}),
        );
        assert!(matches!(ops.as_slice(), [Op::AnimationEdit { edit: AnimationEdit::Timing { index: 0, timing }, .. }]
            if timing.duration_ms == 900 && timing.delay_ms == 20 && timing.repeat == 2 && timing.rewind
                && timing.trigger == Some(deckcraft_model::ShapeId(first as u32))));
        let ops = captured_command(&mut app, "animation.options", json!({"index": 0, "textBuild": "byWord"}));
        assert!(matches!(ops.as_slice(), [Op::AnimationEdit { edit: AnimationEdit::Options { index: 0, options }, .. }]
            if options.text_build == deckcraft_model::anim::TextBuild::ByWord));
        let ops = captured_command(&mut app, "animation.set", json!({"ids": [second], "effect": "zoom"}));
        assert!(
            matches!(ops.as_slice(), [Op::AnimationEdit { edit: AnimationEdit::Set { index: 0, animation }, .. }]
            if animation.shape.0 == second as u32 && animation.effect == "zoom"),
            "{ops:?}"
        );
        let ops = captured_command(&mut app, "animation.remove", json!({"index": 1}));
        assert!(matches!(ops.as_slice(), [Op::AnimationEdit { edit: AnimationEdit::Remove { index: 1 }, .. }]), "{ops:?}");
        let ops = captured_command(&mut app, "animation.clear", json!({}));
        assert!(matches!(ops.as_slice(), [Op::AnimationEdit { edit: AnimationEdit::Clear, .. }]), "{ops:?}");

        // Apply To All is one presentation-scoped step carrying every slide's final transition.
        app.capture_local_edits = false;
        app.run("slide.new", json!({"layout": "blank", "at": 1})).expect("a second slide");
        app.session.execute("slide.go", &json!({"index": 0})).expect("select slide 0");
        app.session
            .edit(|doc, _| {
                Arc::make_mut(&mut doc.slides[0]).transition = Some(deckcraft_model::Transition {
                    kind: "fade".into(),
                    option: "smoothly".into(),
                    duration_ms: 1200,
                    raw: Some("<p:transition>kept</p:transition>".into()),
                    ..Default::default()
                });
                Ok(())
            })
            .expect("seed a rich transition");
        app.capture_local_edits = true;
        let ops = captured_command(&mut app, "transition.applyAll", json!({}));
        let [Op::TransitionApply { slides }] = ops.as_slice() else { panic!("applyAll is one TransitionApply step: {ops:?}") };
        assert_eq!(slides.len(), 2, "every slide takes its final value");
        assert!(
            slides
                .iter()
                .all(|slot| slot.transition.as_ref().and_then(|transition| transition.raw.as_deref()) == Some("<p:transition>kept</p:transition>")),
            "the rich transition, raw XML included, reaches every slide"
        );
    }

    fn seed_table_text(app: &mut SlideApp, id: u64) {
        app.session
            .edit(|doc, _| {
                let slide = std::sync::Arc::make_mut(&mut doc.slides[0]);
                if let Some(shape) = deckcraft_model::find_shape_mut(&mut slide.shapes, deckcraft_model::ShapeId(id as u32))
                    && let deckcraft_model::ShapeKind::Table(table) = &mut shape.kind
                {
                    for (r, c, text) in [(0, 0, "A"), (0, 1, "B"), (1, 0, "C"), (1, 1, "D")] {
                        table.cell_mut(r, c).expect("cell").text = deckcraft_model::TextBody::from_text(text);
                    }
                }
                Ok(())
            })
            .expect("seed table text");
    }

    fn table_shape(app: &SlideApp, id: u64) -> deckcraft_model::Table {
        let doc = app.session.active().expect("doc").doc.clone();
        let shape = deckcraft_model::find_shape(&doc.slides[0].shapes, deckcraft_model::ShapeId(id as u32)).expect("table shape");
        match &shape.kind {
            deckcraft_model::ShapeKind::Table(table) => table.clone(),
            _ => panic!("the shape is not a table"),
        }
    }

    fn select_cells(app: &mut SlideApp, id: u64, from: [u64; 2], to: [u64; 2]) {
        app.session.execute("table.selectCells", &json!({"id": id, "from": from, "to": to})).expect("select cells");
    }

    /// Run one command with capture on and return the submitted set; `share_local` proves it.
    fn captured_command(app: &mut SlideApp, command: &str, params: Value) -> Vec<Op> {
        app.run(command, params).expect("the command runs");
        let document = app.session.active().expect("a document").doc.clone();
        let mut feed = Recorder::new(document);
        share_local(app, &mut feed).expect("the edit is captured and proved");
        feed.submitted.pop().expect("one change set travels")
    }

    fn captured_cell_command(app: &mut SlideApp, id: u64, command: &str, params: Value) -> Vec<Op> {
        select_cells(app, id, [0, 0], [0, 0]);
        captured_command(app, command, params)
    }

    fn structure(ops: &[Op], check: impl FnOnce(&TableStructure) -> bool) -> bool {
        matches!(ops, [Op::TableStructure { change, .. }] if check(change))
    }

    fn property(ops: &[Op], check: impl FnOnce(&TableProperty) -> bool) -> bool {
        matches!(ops, [Op::TableProperty { change, .. }] if check(change))
    }

    #[test]
    fn table_commands_are_captured_as_structure_and_exact_property_steps() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        app.capture_local_edits = false;
        let inserted = app.run("insert.table", json!({"rows": 2, "cols": 2, "rect": [100.0, 100.0, 400.0, 100.0]})).expect("table");
        let id = inserted["id"].as_u64().expect("table id");
        let shape = ShapeKey { slide: app.session.active().expect("doc").doc.slides[0].id.0, shape: id as u32 };
        seed_table_text(&mut app, id);
        app.capture_local_edits = true;

        // Ribbon row/column inserts rely on the selected cell, not on command params.
        let ops = captured_cell_command(&mut app, id, "table.insertRowBelow", json!({}));
        assert!(structure(&ops, |change| *change == TableStructure::InsertRow { at: 1 }), "{ops:?}");

        let ops = captured_cell_command(&mut app, id, "table.insertColumnRight", json!({"keepWidth": true}));
        assert!(structure(&ops, |change| matches!(change, TableStructure::InsertColumn { at: 1, keep_width: true, .. })), "{ops:?}");
        let table = table_shape(&app, id);
        assert_eq!(table.n_cols(), 3);
        assert!((table.width() - 400.0).abs() < 1e-6, "keepWidth keeps the table width");

        select_cells(&mut app, id, [0, 0], [0, 1]);
        let ops = captured_command(&mut app, "table.merge", json!({}));
        assert!(structure(&ops, |change| matches!(change, TableStructure::Merge { .. })), "{ops:?}");
        let ops = captured_cell_command(&mut app, id, "table.split", json!({}));
        assert!(structure(&ops, |change| *change == TableStructure::Split { cell: deckcraft_collab_adapter::CellKey::new(0, 0) }), "{ops:?}");

        let ops = captured_cell_command(&mut app, id, "table.style", json!({"style": "light1-accent2"}));
        assert!(property(&ops, |change| matches!(change, TableProperty::Style { style } if style == "light1-accent2")), "{ops:?}");
        let ops = captured_cell_command(&mut app, id, "table.options", json!({"headerRow": false}));
        assert!(property(&ops, |change| matches!(change, TableProperty::Options { options } if !options.first_row && options.band_row)), "{ops:?}");
        let ops = captured_cell_command(&mut app, id, "table.cellFill", json!({"color": "accent1"}));
        assert!(
            property(&ops, |change| matches!(change, TableProperty::CellFill { cells } if cells.len() == 1 && cells[0].fill.is_some())),
            "{ops:?}"
        );
        let ops = captured_cell_command(&mut app, id, "table.borders", json!({"which": "outside", "color": "#FF0000", "width": 2.0}));
        assert!(
            property(
                &ops,
                |change| matches!(change, TableProperty::Borders { cells } if cells.iter().any(|cell| cell.cell == deckcraft_collab_adapter::CellKey::new(0, 0) && cell.borders.iter().all(Option::is_some)))
            ),
            "{ops:?}"
        );
        let ops = captured_cell_command(&mut app, id, "table.cellMargins", json!({"preset": "narrow"}));
        assert!(
            property(&ops, |change| matches!(change, TableProperty::CellMargins { cells } if cells.len() == 1 && cells[0].margins.is_some())),
            "{ops:?}"
        );
        let ops = captured_cell_command(&mut app, id, "table.cellAlign", json!({"anchor": "middle"}));
        assert!(
            property(&ops, |change| matches!(change, TableProperty::CellAlign { cells } if cells.len() == 1 && cells[0].anchor.is_some())),
            "{ops:?}"
        );
        let ops = captured_cell_command(&mut app, id, "table.cellAlign", json!({"align": "center"}));
        assert!(
            property(
                &ops,
                |change| matches!(change, TableProperty::CellAlign { cells } if cells.len() == 1 && cells[0].align.is_some() && cells[0].anchor.is_none())
            ),
            "{ops:?}"
        );
        let ops = captured_cell_command(&mut app, id, "table.rowHeight", json!({"row": 0, "height": 42.0}));
        assert!(property(&ops, |change| matches!(change, TableProperty::RowHeight { row: 0, height } if (*height - 42.0).abs() < 1e-9)), "{ops:?}");
        let ops = captured_cell_command(&mut app, id, "table.columnWidth", json!({"col": 1, "width": 150.0}));
        assert!(property(&ops, |change| matches!(change, TableProperty::ColumnWidth { col: 1, width } if (*width - 150.0).abs() < 1e-9)), "{ops:?}");
        let ops = captured_cell_command(&mut app, id, "table.distributeColumns", json!({}));
        assert_eq!(ops, vec![Op::TableProperty { shape, change: TableProperty::DistributeColumns }]);

        let ops = captured_cell_command(&mut app, id, "table.deleteRow", json!({}));
        assert!(structure(&ops, |change| *change == TableStructure::DeleteRow { at: 0 }), "{ops:?}");
        select_cells(&mut app, id, [0, 1], [0, 1]);
        let ops = captured_command(&mut app, "table.deleteColumn", json!({}));
        assert!(structure(&ops, |change| *change == TableStructure::DeleteColumn { at: 1 }), "{ops:?}");
    }

    #[test]
    fn table_draw_and_erase_lines_are_captured_with_table_local_points() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        app.capture_local_edits = false;
        let inserted = app.run("insert.table", json!({"rows": 2, "cols": 2, "rect": [100.0, 100.0, 400.0, 100.0]})).expect("table");
        let id = inserted["id"].as_u64().expect("table id");
        let shape = ShapeKey { slide: app.session.active().expect("doc").doc.slides[0].id.0, shape: id as u32 };
        seed_table_text(&mut app, id);
        app.capture_local_edits = true;

        let ops = captured_command(&mut app, "table.drawLine", json!({"from": [110.0, 125.0], "to": [490.0, 125.0]}));
        let [Op::TableStructure { shape: captured, change: TableStructure::DrawLine { from, to } }] = ops.as_slice() else {
            panic!("a pencil gesture is one TableStructure::DrawLine step: {ops:?}");
        };
        assert_eq!(*captured, shape);
        assert!((from[0] - 10.0).abs() < 1e-9 && (from[1] - 25.0).abs() < 1e-9, "{from:?}");
        assert!((to[0] - 390.0).abs() < 1e-9 && (to[1] - 25.0).abs() < 1e-9, "{to:?}");

        let ops = captured_command(&mut app, "table.eraseLine", json!({"at": [300.0, 112.0], "tol": 6.0}));
        let [Op::TableStructure { change: TableStructure::EraseLine { at, .. }, .. }] = ops.as_slice() else {
            panic!("an eraser click is one TableStructure::EraseLine step: {ops:?}");
        };
        assert!((at[0] - 200.0).abs() < 1e-9 && (at[1] - 12.0).abs() < 1e-9, "{at:?}");
        let table = table_shape(&app, id);
        assert_eq!(table.n_rows(), 3, "the pencil split the crossed row");
        assert_eq!(table.cell(0, 0).unwrap().grid_span, 2, "the eraser merged the top cells");
    }

    fn chart_shape(app: &SlideApp, id: u64) -> deckcraft_model::Chart {
        let doc = app.session.active().expect("doc").doc.clone();
        let shape = deckcraft_model::find_shape(&doc.slides[0].shapes, deckcraft_model::ShapeId(id as u32)).expect("chart shape");
        match &shape.kind {
            deckcraft_model::ShapeKind::Chart(chart) => (**chart).clone(),
            _ => panic!("the shape is not a chart"),
        }
    }

    #[test]
    fn chart_data_and_options_commands_are_captured_as_exact_steps() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        app.capture_local_edits = false;
        let inserted = app.run("insert.chart", json!({"type": "column", "title": "Old"})).expect("chart");
        let id = inserted["id"].as_u64().expect("chart id");
        let shape = ShapeKey { slide: app.session.active().expect("doc").doc.slides[0].id.0, shape: id as u32 };
        let fill = deckcraft_model::Fill::solid(deckcraft_model::ColorRef::rgb(deckcraft_model::Rgba::rgb(1, 2, 3)));
        let line = deckcraft_model::Line::solid(deckcraft_model::ColorRef::rgb(deckcraft_model::Rgba::rgb(4, 5, 6)), 2.0);
        app.session
            .edit(|doc, _| {
                let slide = Arc::make_mut(&mut doc.slides[0]);
                let shape = deckcraft_model::find_shape_mut(&mut slide.shapes, deckcraft_model::ShapeId(id as u32)).expect("chart shape");
                let deckcraft_model::ShapeKind::Chart(chart) = &mut shape.kind else { panic!("chart") };
                chart.series[0].fill = Some(fill.clone());
                chart.series[0].line = Some(line.clone());
                chart.series[0].data_labels = Some(false);
                chart.raw = Some("<c:chartSpace>kept</c:chartSpace>".into());
                chart.legend_entries = vec![deckcraft_model::chart::LegendEntry {
                    idx: 0,
                    size: Some(12.0),
                    bold: Some(true),
                    color: Some(deckcraft_model::ColorRef::rgb(deckcraft_model::Rgba::rgb(9, 9, 9))),
                }];
                Ok(())
            })
            .expect("seed chart state");
        app.capture_local_edits = true;

        let ops = captured_command(
            &mut app,
            "chart.data",
            json!({
                "id": id,
                "categories": ["A", "B", "C"],
                "levels": [["Q1", "Q1", "Q2"]],
                "series": [{"name": "One", "values": [1.0, 2.0, 3.0]}, {"name": "Two", "values": [4.0, 5.0, 6.0]}]
            }),
        );
        assert!(
            matches!(
                ops.as_slice(),
                [Op::ChartData { shape: captured, data }]
                    if *captured == shape
                        && data.categories == ["A", "B", "C"]
                        && data.levels == vec![vec!["Q1".to_string(), "Q1".to_string(), "Q2".to_string()]]
                        && data.series.len() == 2
                        && data.series[0].name == "One"
                        && data.series[0].values == vec![Some(1.0), Some(2.0), Some(3.0)]
                        && data.series[1].name == "Two"
            ),
            "{ops:?}"
        );
        let json = serde_json::to_string(&ops).expect("json");
        assert!(!json.contains("bytes") && !json.contains("kept"), "chart parts never travel in a data step: {json}");
        let chart = chart_shape(&app, id);
        assert_eq!(chart.series[0].fill, Some(fill.clone()), "the data command keeps series formatting by position");
        assert_eq!(chart.series[0].line, Some(line), "the data command keeps the series outline");
        assert!(chart.raw.is_none(), "a data step clears raw XML");

        let ops = captured_command(
            &mut app,
            "chart.options",
            json!({
                "id": id,
                "title": "Sales",
                "legend": "r",
                "dataLabels": true,
                "gridlines": false,
                "palette": "monochrome3",
                "binCount": 5,
                "subtotals": [1, 5],
                "quartiles": "inclusive",
                "upDownBars": true,
                "textColor": "#FF0000"
            }),
        );
        let red = deckcraft_model::ColorRef::rgb(deckcraft_model::Rgba::rgb(255, 0, 0));
        assert!(
            matches!(
                ops.as_slice(),
                [Op::ChartOptions { shape: captured, options }]
                    if *captured == shape
                        && options.title.as_deref() == Some("Sales")
                        && options.legend.as_deref() == Some("r")
                        && options.data_labels
                        && !options.gridlines
                        && options.palette == "monochrome3"
                        && options.bin_count == Some(5)
                        && options.subtotals == vec![1]
                        && options.inclusive_quartiles
                        && options.up_down_bars
                        && options.text_color == Some(red.clone())
                        && options.series_data_labels == Some(vec![None, None])
                        && options.legend_entries.as_ref().is_some_and(|entries| entries.iter().all(|entry| entry.color.is_none()))
            ),
            "{ops:?}"
        );
        assert!(chart_shape(&app, id).raw.is_none());
    }

    #[test]
    fn chart_edits_keep_kept_parts_by_id_and_type_changes_are_structural_steps() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        app.capture_local_edits = false;
        let inserted = app.run("insert.chart", json!({"type": "column", "title": "Old"})).expect("chart");
        let id = inserted["id"].as_u64().expect("chart id");
        let shape = ShapeKey { slide: app.session.active().expect("doc").doc.slides[0].id.0, shape: id as u32 };
        let payload = vec![0x89, b'P', b'K', 0x03, 0x04, 7, 8, 9, 10, 0xff];
        app.session
            .edit(|doc, _| {
                let slide = Arc::make_mut(&mut doc.slides[0]);
                let shape = deckcraft_model::find_shape_mut(&mut slide.shapes, deckcraft_model::ShapeId(id as u32)).expect("chart shape");
                let deckcraft_model::ShapeKind::Chart(chart) = &mut shape.kind else { panic!("chart") };
                chart.bin_count = Some(4);
                chart.subtotals = vec![1];
                chart.category_levels = vec![vec!["Q1".into(), "Q1".into(), "Q2".into(), "Q2".into()]];
                chart.inclusive_quartiles = true;
                chart.up_down_bars = true;
                chart.raw = Some("<c:chartSpace>kept</c:chartSpace>".into());
                chart.series[0].kind = Some(deckcraft_model::chart::ChartType::Line);
                chart.series[0].secondary_axis = true;
                chart.kept.parts.push(deckcraft_model::chart::ChartPart {
                    name: "ppt/embeddings/data.xlsx".into(),
                    content_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet".into(),
                    bytes: payload.clone(),
                    native_entry: None,
                    media: None,
                });
                doc.ensure_chart_part_media_ids();
                Ok(())
            })
            .expect("seed chart state");
        let media = chart_shape(&app, id).kept.parts[0].media.expect("media id").0;
        app.capture_local_edits = true;

        let ops = captured_command(
            &mut app,
            "chart.data",
            json!({"id": id, "categories": ["A", "B"], "levels": [], "series": [{"name": "One", "values": [1.0, 2.0]}]}),
        );
        assert!(matches!(ops.as_slice(), [Op::ChartData { .. }]), "{ops:?}");
        let json = serde_json::to_string(&ops).expect("json");
        assert!(!json.contains("bytes"), "the part bytes stay out of the op: {json}");
        let chart = chart_shape(&app, id);
        assert_eq!(chart.kept.parts[0].media.map(|id| id.0), Some(media), "the part remains addressed by its media id");
        assert_eq!(chart.kept.parts[0].bytes, payload, "the data step leaves the stored part payload alone");

        // A chart type change is one structural step under the chart's shape lock; the proof keeps
        // the derived reset of incompatible options and the kept parts by id.
        app.capture_local_edits = false;
        app.session
            .edit(|doc, _| {
                let slide = Arc::make_mut(&mut doc.slides[0]);
                let shape = deckcraft_model::find_shape_mut(&mut slide.shapes, deckcraft_model::ShapeId(id as u32)).expect("chart shape");
                let deckcraft_model::ShapeKind::Chart(chart) = &mut shape.kind else { panic!("chart") };
                chart.bin_count = Some(4);
                chart.subtotals = vec![1];
                chart.category_levels = vec![vec!["Q1".into(), "Q1".into()]];
                chart.inclusive_quartiles = true;
                chart.up_down_bars = true;
                chart.raw = Some("<c:chartSpace>kept</c:chartSpace>".into());
                chart.series[0].kind = Some(deckcraft_model::chart::ChartType::Line);
                chart.series[0].secondary_axis = true;
                Ok(())
            })
            .expect("seed incompatible options");
        app.capture_local_edits = true;
        let ops = captured_command(&mut app, "chart.type", json!({"id": id, "type": "line"}));
        assert!(
            matches!(ops.as_slice(), [Op::ChartType { shape: captured, kind }]
                if *captured == shape && *kind == deckcraft_model::chart::ChartType::Line),
            "a type change is one structural ChartType step: {ops:?}"
        );
        let chart = chart_shape(&app, id);
        assert_eq!(chart.kind, deckcraft_model::chart::ChartType::Line);
        assert!(chart.bin_count.is_none() && chart.bin_size.is_none(), "histogram bins are reset");
        assert!(chart.subtotals.is_empty() && chart.category_levels.is_empty(), "waterfall subtotals and treemap levels are reset");
        assert!(!chart.inclusive_quartiles && !chart.up_down_bars, "quartiles and stock bars are reset");
        assert!(chart.raw.is_none(), "a type change rebuilds the chart");
        assert_eq!(chart.series[0].kind, None, "the combo series kind is reset");
        assert!(!chart.series[0].secondary_axis);
        assert_eq!(chart.kept.parts[0].media.map(|id| id.0), Some(media), "the part stays addressed by its media id");
        assert_eq!(chart.kept.parts[0].bytes, payload, "a type step leaves the stored part payload alone");
        let json = serde_json::to_string(&ops).expect("json");
        assert!(!json.contains("bytes") && !json.contains("kept"), "chart parts never travel in a type step: {json}");
    }

    #[test]
    fn smartart_commands_are_captured_as_structural_steps_and_keep_media_by_id() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        app.capture_local_edits = false;
        let inserted = app.run("insert.smartArt", json!({"kind": "process", "items": ["Plan", "Build"]})).expect("diagram");
        let id = inserted["id"].as_u64().expect("diagram id");
        let shape = ShapeKey { slide: app.session.active().expect("doc").doc.slides[0].id.0, shape: id as u32 };
        let bytes = vec![0x89, b'P', b'N', b'G', 1, 2, 3];
        let media = app.session.edit(|doc, _| Ok(doc.add_media("picture.png", "image/png", bytes.clone()).expect("media id"))).expect("seed media").0;
        app.capture_local_edits = true;

        let ops =
            captured_command(&mut app, "smartArt.setNodes", json!({"id": id, "nodes": [{"text": "One", "level": 0}, {"text": "Two", "level": 1}]}));
        assert!(
            matches!(ops.as_slice(), [Op::SmartArt { shape: captured, change: SmartArtChange::SetNodes { nodes } }]
                if *captured == shape && nodes.iter().map(|n| n.text.as_str()).collect::<Vec<_>>() == ["One", "Two"]),
            "an outline rewrite is one structural SetNodes step: {ops:?}"
        );

        let ops = captured_command(&mut app, "smartArt.addNode", json!({"id": id, "index": 1, "position": "after", "text": "Three"}));
        assert!(
            matches!(ops.as_slice(), [Op::SmartArt { change: SmartArtChange::AddNode { index: Some(1), position, text }, .. }]
                if position == "after" && text == "Three"),
            "an added node is one AddNode step: {ops:?}"
        );
        let ops = captured_command(&mut app, "smartArt.promote", json!({"id": id, "index": 2}));
        assert!(matches!(ops.as_slice(), [Op::SmartArt { change: SmartArtChange::Promote { index: 2 }, .. }]), "{ops:?}");
        let ops = captured_command(&mut app, "smartArt.demote", json!({"id": id, "index": 2}));
        assert!(matches!(ops.as_slice(), [Op::SmartArt { change: SmartArtChange::Demote { index: 2 }, .. }]), "{ops:?}");
        let ops = captured_command(&mut app, "smartArt.removeNode", json!({"id": id, "index": 2}));
        assert!(matches!(ops.as_slice(), [Op::SmartArt { change: SmartArtChange::RemoveNode { index: 2 }, .. }]), "{ops:?}");

        let ops = captured_command(&mut app, "smartArt.layout", json!({"id": id, "kind": "cycle"}));
        assert!(matches!(ops.as_slice(), [Op::SmartArt { change: SmartArtChange::Layout { kind }, .. }] if kind == "cycle"), "{ops:?}");
        let ops = captured_command(&mut app, "smartArt.style", json!({"id": id, "style": "intense"}));
        assert!(matches!(ops.as_slice(), [Op::SmartArt { change: SmartArtChange::Style { style }, .. }] if style == "intense"), "{ops:?}");
        let ops = captured_command(&mut app, "smartArt.colors", json!({"id": id, "colors": "accent3"}));
        assert!(matches!(ops.as_slice(), [Op::SmartArt { change: SmartArtChange::Colors { colors }, .. }] if colors == "accent3"), "{ops:?}");

        // The picture ride by media id: the bytes stay in the document's store and never in the op.
        let ops = captured_command(
            &mut app,
            "smartArt.picture",
            json!({"id": id, "index": 0, "name": "picture.png", "data": deckcraft_engine::cmd::base64_encode(&bytes)}),
        );
        assert!(
            matches!(ops.as_slice(), [Op::SmartArt { change: SmartArtChange::Picture { index: 0, media: Some(shown) }, .. }] if shown.0 == media),
            "a picture node is a media id: {ops:?}"
        );
        let json = serde_json::to_string(&ops).expect("json");
        assert!(!json.contains("bytes") && !json.contains("picture.png"), "picture bytes stay out of the op: {json}");
        let ops = captured_command(&mut app, "smartArt.picture", json!({"id": id, "index": 0, "reset": true}));
        assert!(
            matches!(ops.as_slice(), [Op::SmartArt { change: SmartArtChange::Picture { index: 0, media: None }, .. }]),
            "a reset clears the node's media id: {ops:?}"
        );

        let ops = captured_command(&mut app, "smartArt.toShapes", json!({"id": id}));
        assert!(matches!(ops.as_slice(), [Op::SmartArt { change: SmartArtChange::ToShapes, .. }]), "{ops:?}");
    }

    #[test]
    fn smartart_conversions_are_captured_as_structural_steps() {
        // Conversions replace the shape in its slot; the capture describes each as one step.
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        app.capture_local_edits = false;
        let inserted = app.run("insert.textBox", json!({"text": "Goals\nRevenue\nGrowth"})).expect("text box");
        let text_id = inserted["id"].as_u64().expect("text id");
        let old_key = ShapeKey { slide: app.session.active().expect("doc").doc.slides[0].id.0, shape: text_id as u32 };
        app.capture_local_edits = true;
        let ops = captured_command(&mut app, "smartArt.fromText", json!({"id": text_id, "kind": "blockList"}));
        assert!(
            matches!(ops.as_slice(), [Op::SmartArt { shape: captured, change: SmartArtChange::FromText { kind } }]
                if *captured == old_key && kind == "blockList"),
            "fromText is one structural conversion step: {ops:?}"
        );
        let group_id = app.session.active().expect("doc").doc.slides[0]
            .shapes
            .iter()
            .find(|shape| shape.diagram.is_some())
            .map(|shape| shape.id.0)
            .expect("the converted diagram");
        let group_key = ShapeKey { slide: old_key.slide, shape: group_id };
        assert_ne!(u64::from(group_id), text_id, "the diagram is a new deterministic shape id");
        let ops = captured_command(&mut app, "smartArt.toText", json!({"id": group_id}));
        assert!(
            matches!(ops.as_slice(), [Op::SmartArt { shape: captured, change: SmartArtChange::ToText }] if *captured == group_key),
            "toText is one structural conversion step: {ops:?}"
        );
    }

    /// A 1×1 PNG: enough for `insert.picture` to accept the bytes.
    const PNG_BASE64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

    #[test]
    fn a_picture_insert_is_captured_as_a_media_id_step_and_its_bytes_wait_for_the_upload() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        app.capture_local_edits = false;
        let png = deckcraft_engine::cmd::base64_decode(PNG_BASE64).expect("png");
        app.capture_local_edits = true;
        app.run(
            "insert.picture",
            json!({"name": "photo.png", "data": deckcraft_engine::cmd::base64_encode(&png), "rect": [100.0, 80.0, 200.0, 150.0]}),
        )
        .expect("picture");
        let after = app.session.active().expect("doc").doc.clone();
        let media = after.media.iter().find(|item| !item.data.is_empty()).expect("the new media item").id.0;
        let mut feed = Recorder::new(after.clone());
        share_local(&mut app, &mut feed).expect("the picture is captured and proved");

        assert_eq!(feed.submitted.len(), 1, "one set travels");
        assert!(
            matches!(
                feed.submitted[0].as_slice(),
                [Op::PictureInsert { media: op_media, name, content_type, descr, rect, crop, .. }]
                    if op_media.0 == media
                        && name.as_str() == "photo.png"
                        && content_type.as_str() == "image/png"
                        && descr.as_str() == "photo.png"
                        && *rect == [100.0, 80.0, 200.0, 150.0]
                        && *crop == [0.0; 4]
            ),
            "a new picture is one PictureInsert with its media id: {:?}",
            feed.submitted[0]
        );
        let json = serde_json::to_string(&feed.submitted[0]).expect("json");
        assert!(!json.contains("iVBOR") && !json.contains("\"data\""), "the picture bytes stay out of the step: {json}");
        assert_eq!(feed.uploads.len(), 1, "the bytes travel to the store, not the wire");
        assert_eq!(feed.uploads[0], vec![(media, "image/png".to_string(), png)], "the upload names the same media id");
    }

    #[test]
    fn a_new_picture_uploads_before_its_step_and_a_peer_fetches_it_by_id() {
        let hub = MockHub::new();
        let bytes = vec![0x89, b'P', b'N', b'G', 1, 2, 3, 4, 5];
        let media = 500u32;
        let ada_session = session("ada-token", "ada@example.com", "Ada");
        let ada_fetch = FakeFetch::new(Vec::new());
        let puts = Rc::clone(&ada_fetch.puts);
        let mut ada =
            ClientFeed::connect_with(&ada_session, Box::new(ChannelLink { id: "ada@example.com".into(), hub: Rc::clone(&hub) }), Box::new(ada_fetch));
        ada.drive(0).expect("ada connects");
        let bo_session = session("bo-token", "bo@example.com", "Bo");
        let bo_fetch = FakeFetch::new(Vec::new());
        let asked = Rc::clone(&bo_fetch.asked);
        let bo_answers = Rc::clone(&bo_fetch.answers);
        let mut bo =
            ClientFeed::connect_with(&bo_session, Box::new(ChannelLink { id: "bo@example.com".into(), hub: Rc::clone(&hub) }), Box::new(bo_fetch));
        bo.drive(0).expect("bo connects");
        let slide = ada.document().expect("ada's replica").slides[0].id.0;
        let op = Op::PictureInsert {
            slide: deckcraft_collab_adapter::SlideKey(slide),
            media: deckcraft_model::MediaId(media),
            name: "new.png".into(),
            content_type: "image/png".into(),
            descr: "New picture".into(),
            rect: [100.0, 80.0, 200.0, 150.0],
            crop: [0.0; 4],
        };
        ada.submit_media(vec![op], vec![(media, "image/png".into(), bytes.clone())]).expect("the picture edit is queued");
        assert!(!ada.idle(), "the upload is in flight");
        for _ in 0..6 {
            ada.drive(0).expect("ada drives");
        }
        assert_eq!(ada.applied(), 1, "the step lands after the upload");
        // The store serves the uploaded bytes when the peer asks for the new id.
        bo_answers.borrow_mut().push((media, Ok(MediaBlob { bytes: bytes.clone(), content_type: "image/png".into() })));
        for _ in 0..4 {
            bo.drive(0).expect("bo drives");
        }
        assert_eq!(bo.applied(), 1, "the peer adopts the picture step");
        assert_eq!(*puts.borrow(), vec![(media, "image/png".to_string(), bytes.clone())], "the bytes reached the store under the media id");
        assert_eq!(*asked.borrow(), vec![media], "the peer asks the room for the new id by id");
        for (name, replica) in [("ada", &ada), ("bo", &bo)] {
            let document = replica.document().expect("a replica");
            let item = document.media.iter().find(|item| item.id.0 == media).expect("the media entry");
            assert_eq!((item.name.as_str(), item.content_type.as_str()), ("new.png", "image/png"));
            assert_eq!(item.data.as_slice(), bytes.as_slice(), "{name} holds the payload");
            let picture = document.slides[0].shapes.iter().find(|shape| shape.id.0 == media + 1).expect("the picture shape");
            assert!(matches!(picture.kind, deckcraft_model::ShapeKind::Picture { .. }));
            assert_eq!(picture.descr, "New picture");
        }
        assert_eq!(json!(&*ada.document().expect("ada")), json!(&*bo.document().expect("bo")), "both replicas converge");
    }

    #[test]
    fn a_refused_upload_rolls_the_picture_back_before_its_step_travels() {
        let hub = MockHub::new();
        let media = 600u32;
        let session = session("ada-token", "ada@example.com", "Ada");
        let fetch = FakeFetch::new(Vec::new());
        fetch.refusing_puts(403);
        let mut ada =
            ClientFeed::connect_with(&session, Box::new(ChannelLink { id: "ada@example.com".into(), hub: Rc::clone(&hub) }), Box::new(fetch));
        ada.drive(0).expect("ada connects");
        let slide = ada.document().expect("ada's replica").slides[0].id.0;
        let op = Op::PictureInsert {
            slide: deckcraft_collab_adapter::SlideKey(slide),
            media: deckcraft_model::MediaId(media),
            name: "denied.png".into(),
            content_type: "image/png".into(),
            descr: String::new(),
            rect: [10.0, 10.0, 50.0, 50.0],
            crop: [0.0; 4],
        };
        ada.submit_media(vec![op], vec![(media, "image/png".into(), vec![0x89, b'P', b'N', b'G'])]).expect("the edit queues the upload");
        ada.drive(0).expect("the upload answer arrives");
        let reason = ada.take_refusal().expect("the refusal is reported");
        assert!(reason.contains("403"), "{reason}");
        assert_eq!(ada.applied(), 0, "no set travelled after a refused upload");
        assert!(ada.take_changed().is_some(), "the caller adopts the room's document back");
        assert!(ada.idle(), "nothing stays queued");
        assert_eq!(hub.borrow().server.session().version(), 0, "the room never saw the step");
    }
}
