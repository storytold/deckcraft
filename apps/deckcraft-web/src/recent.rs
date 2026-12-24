//! Standalone Web's Recent list. One IndexedDB record holds the ordered metadata and bytes together.
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use deckcraft_ui_egui::{BrowserRecent, BrowserRecentOpen, BrowserRecentSaveWarning, BrowserRecents, MAX_BROWSER_RECENT_BYTES, RECENT_MAX};
use js_sys::{Array, Promise, Uint8Array};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{IdbDatabase, IdbFactory, IdbTransactionMode};

const DATABASE: &str = "deckcraft-web-recent";
const STORE: &str = "presentations";
const LIST: &str = "recent";
const MAX_NAME_BYTES: usize = 1024;
const MAX_PENDING_ACTIONS: usize = 32;
// At most RECENT_MAX committed rows, the bounded queue, and its single active action can be returned.
const MAX_HIDDEN_REVISIONS: usize = RECENT_MAX + MAX_PENDING_ACTIONS + 1;

struct Snapshot {
    entry: BrowserRecent,
    bytes: Uint8Array,
}

impl Snapshot {
    fn read(row: JsValue) -> Option<Self> {
        let row = row.dyn_into::<Array>().ok()?;
        let id = row.get(0).as_string()?;
        let name = row.get(1).as_string()?;
        let bytes = row.get(2).dyn_into::<Uint8Array>().ok()?;
        let revision = row.get(3).as_string();
        valid_snapshot(&id, &name, bytes.length() as usize).then_some(Self { entry: BrowserRecent { id, name, revision }, bytes })
    }

    fn encode(&self) -> Array {
        let row = Array::new();
        row.push(&self.entry.id[..].into());
        row.push(&self.entry.name[..].into());
        row.push(&self.bytes);
        if let Some(revision) = &self.entry.revision {
            row.push(&revision[..].into());
        }
        row
    }
}

fn valid_snapshot(id: &str, name: &str, size: usize) -> bool {
    id.len() == 32
        && id.bytes().all(|b| b.is_ascii_hexdigit())
        && !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && (1..=MAX_BROWSER_RECENT_BYTES).contains(&size)
}

fn random_id() -> Option<String> {
    let mut bytes = [0; 16];
    web_sys::window()?.crypto().ok()?.get_random_values_with_u8_array(&mut bytes).ok()?;
    Some(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

enum Action {
    List,
    Remember(Snapshot),
    Save(Snapshot, Option<BrowserRecent>),
    Open { id: String, promote: bool },
    Touch(String),
    Discard { entry: BrowserRecent, report_save: bool },
    Remove(String),
    Clear,
}

impl Action {
    fn bytes(&self) -> usize {
        match self {
            Self::Remember(snapshot) | Self::Save(snapshot, _) => snapshot.bytes.length() as usize,
            _ => 0,
        }
    }

    fn writes(&self) -> bool {
        !matches!(self, Self::List | Self::Open { promote: false, .. })
    }

    fn removes_requested_copies(&self) -> bool {
        matches!(self, Self::Remove(_) | Self::Clear)
    }

    fn pending_snapshot(&self) -> Option<&BrowserRecent> {
        match self {
            Self::Remember(snapshot) | Self::Save(snapshot, _) => Some(&snapshot.entry),
            _ => None,
        }
    }

    fn apply(self, rows: &mut Vec<Snapshot>) -> Option<BrowserRecentOpen> {
        match self {
            Self::List => {}
            Self::Remember(snapshot) | Self::Save(snapshot, _) => {
                rows.retain(|row| row.entry.id != snapshot.entry.id);
                rows.insert(0, snapshot);
                trim(rows);
            }
            Self::Open { id, promote } => {
                let Some(index) = rows.iter().position(|row| row.entry.id == id) else { return Some(BrowserRecentOpen::Unavailable) };
                let row = if promote {
                    rows[..=index].rotate_right(1);
                    let row = &mut rows[0];
                    if row.entry.revision.is_none() {
                        row.entry.revision = random_id();
                    }
                    row
                } else {
                    &rows[index]
                };
                return Some(BrowserRecentOpen::Found { entry: row.entry.clone(), bytes: row.bytes.to_vec() });
            }
            Self::Touch(id) => {
                if let Some(index) = rows.iter().position(|row| row.entry.id == id) {
                    rows[..=index].rotate_right(1);
                }
            }
            Self::Discard { entry, .. } => {
                if entry.revision.is_some() {
                    rows.retain(|row| row.entry != entry);
                }
            }
            Self::Remove(id) => rows.retain(|row| row.entry.id != id),
            Self::Clear => rows.clear(),
        }
        None
    }
}

fn trim(rows: &mut Vec<Snapshot>) {
    let mut bytes = 0;
    let keep = rows
        .iter()
        .take(RECENT_MAX)
        .take_while(|row| {
            bytes += row.bytes.length() as usize;
            bytes <= MAX_BROWSER_RECENT_BYTES
        })
        .count();
    rows.truncate(keep);
}

fn read_rows(list: &Array) -> Vec<Snapshot> {
    list.iter().filter_map(Snapshot::read).take(RECENT_MAX).collect()
}

fn is_canonical_list(list: &Array, rows: &[Snapshot]) -> bool {
    if list.length() as usize != rows.len() {
        return false;
    }
    list.iter().zip(rows).all(|(value, snapshot)| {
        let Ok(row) = value.dyn_into::<Array>() else { return false };
        let expected_len = if snapshot.entry.revision.is_some() { 4 } else { 3 };
        row.length() == expected_len
    })
}

fn is_unchanged(action: &Action, rows: &[Snapshot]) -> bool {
    match action {
        Action::Touch(id) => rows.first().is_some_and(|row| row.entry.id.as_str() == id) || !rows.iter().any(|row| row.entry.id.as_str() == id),
        Action::Open { id, promote: true } => match rows.iter().position(|row| row.entry.id.as_str() == id) {
            None => true,
            Some(0) => rows[0].entry.revision.is_some(),
            Some(_) => false,
        },
        Action::Remove(id) => !rows.iter().any(|row| row.entry.id.as_str() == id),
        Action::Discard { entry, .. } => entry.revision.is_none() || !rows.iter().any(|row| &row.entry == entry),
        _ => false,
    }
}

fn should_write(action: &Action, list: &Array, rows: &[Snapshot], source_is_array: bool) -> bool {
    !(is_unchanged(action, rows) && source_is_array && is_canonical_list(list, rows))
}

fn promoted_legacy_source(rows: &[Snapshot], id: &str) -> Option<BrowserRecent> {
    rows.iter().find(|row| row.entry.id.as_str() == id).filter(|row| row.entry.revision.is_none()).map(|row| row.entry.clone())
}

struct Outcome {
    entries: Vec<BrowserRecent>,
    open: Option<BrowserRecentOpen>,
    promoted_legacy_source: Option<BrowserRecent>,
}

async fn database(factory: &IdbFactory, name: &str) -> Result<IdbDatabase, JsValue> {
    let request = factory.open_with_u32(name, 1)?;
    let upgrade_request = request.clone();
    let upgrade = Closure::<dyn FnMut()>::new(move || {
        if let Ok(db) = upgrade_request.result().and_then(JsCast::dyn_into::<IdbDatabase>)
            && let Err(error) = db.create_object_store(STORE)
        {
            log::warn!("Couldn't create browser Recent storage: {error:?}");
        }
    });
    request.set_onupgradeneeded(Some(upgrade.as_ref().unchecked_ref()));
    let resolved = JsFuture::from(Promise::new(&mut |resolve, reject| {
        request.set_onsuccess(Some(&resolve));
        request.set_onerror(Some(&reject));
        request.set_onblocked(Some(&reject));
    }))
    .await;
    request.set_onupgradeneeded(None);
    request.set_onsuccess(None);
    request.set_onerror(None);
    request.set_onblocked(None);
    resolved?;
    request.result()?.dyn_into()
}

async fn transact(db: &IdbDatabase, action: Action) -> Result<Outcome, JsValue> {
    let writes = action.writes();
    let mode = if writes { IdbTransactionMode::Readwrite } else { IdbTransactionMode::Readonly };
    let tx = db.transaction_with_str_and_mode(STORE, mode)?;
    let store = tx.object_store(STORE)?;
    let key = JsValue::from_str(LIST);
    let request = store.get(&key)?;
    let complete = Promise::new(&mut |resolve, reject| {
        tx.set_oncomplete(Some(&resolve));
        tx.set_onabort(Some(&reject));
    });
    let result = Rc::new(RefCell::new(None));
    let read_output = result.clone();
    let read_request = request.clone();
    let read_tx = tx.clone();
    let mut action = Some(action);
    // IndexedDB accepts writes only while the transaction's request callback is active.
    let read = Closure::<dyn FnMut()>::new(move || {
        if let Some(action) = action.take() {
            let outcome = read_list(&read_request, &store, &key, action, writes);
            if outcome.is_err() {
                let _ = read_tx.abort();
            }
            *read_output.borrow_mut() = Some(outcome);
        }
    });
    request.set_onsuccess(Some(read.as_ref().unchecked_ref()));
    let committed = JsFuture::from(complete).await;
    request.set_onsuccess(None);
    tx.set_oncomplete(None);
    tx.set_onabort(None);
    committed?;
    result.borrow_mut().take().ok_or_else(|| JsValue::from_str("Browser Recent transaction returned no result"))?
}

fn read_list(
    request: &web_sys::IdbRequest,
    store: &web_sys::IdbObjectStore,
    key: &JsValue,
    action: Action,
    writes: bool,
) -> Result<Outcome, JsValue> {
    let (list, source_is_array) = match request.result()?.dyn_into::<Array>() {
        Ok(list) => (list, true),
        Err(_) => (Array::new(), false),
    };
    let mut rows = read_rows(&list);
    trim(&mut rows);
    let legacy_source = match &action {
        Action::Open { id, promote: true } => promoted_legacy_source(&rows, id),
        _ => None,
    };
    let write_required = writes && should_write(&action, &list, &rows, source_is_array);
    let open = action.apply(&mut rows);
    if write_required {
        let stored: Array = rows.iter().map(Snapshot::encode).collect();
        store.put_with_key(&stored, key)?;
    }
    Ok(Outcome { entries: rows.into_iter().map(|row| row.entry).collect(), open, promoted_legacy_source: legacy_source })
}

#[derive(Default)]
struct State {
    queue: VecDeque<Action>,
    deferred_save_discards: VecDeque<BrowserRecent>,
    entries: Vec<BrowserRecent>,
    hidden: VecDeque<BrowserRecent>,
    in_flight_write: Option<BrowserRecent>,
    remember_warning: bool,
    save_warning: Option<BrowserRecentSaveWarning>,
    delete_warning: bool,
    open: Option<BrowserRecentOpen>,
    active: bool,
    open_pending: bool,
    pending_bytes: usize,
}

impl State {
    fn remaining_byte_budget(&self) -> usize {
        MAX_BROWSER_RECENT_BYTES.saturating_sub(self.pending_bytes)
    }
}

#[derive(Clone)]
pub(crate) struct Recents {
    state: Rc<RefCell<State>>,
    egui: egui::Context,
    database: String,
}

impl Recents {
    pub(crate) fn new(egui: egui::Context) -> Self {
        let recents = Self { state: Rc::default(), egui, database: DATABASE.to_owned() };
        recents.enqueue(Action::List);
        recents
    }

    fn can_enqueue(state: &State, bytes: usize) -> bool {
        state.queue.len() < MAX_PENDING_ACTIONS && bytes <= state.remaining_byte_budget()
    }

    fn enqueue(&self, action: Action) -> bool {
        let mut state = self.state.borrow_mut();
        let bytes = action.bytes();
        if !Self::can_enqueue(&state, bytes) {
            if let Action::Discard { entry, report_save: true } = &action
                && entry.revision.is_some()
            {
                // Keep only the metadata needed to invalidate a prior saved revision.
                if state.deferred_save_discards.contains(entry) {
                    return true;
                }
                if state.deferred_save_discards.len() < RECENT_MAX {
                    state.deferred_save_discards.push_back(entry.clone());
                    return true;
                }
            }
            if action.removes_requested_copies() {
                state.delete_warning = true;
                self.egui.request_repaint();
            }
            return false;
        }
        state.pending_bytes += bytes;
        state.queue.push_back(action);
        if !state.active {
            state.active = true;
            let worker = self.clone();
            spawn_local(async move { worker.drain().await });
        }
        true
    }

    async fn drain(self) {
        while let Some(action) = self.pop() {
            let is_open = matches!(action, Action::Open { .. });
            let is_delete = action.removes_requested_copies();
            let is_remember = matches!(action, Action::Remember(_));
            let bytes = action.bytes();
            {
                let mut state = self.state.borrow_mut();
                state.in_flight_write = action.pending_snapshot().cloned();
            }
            let outcome = self.run_action(action).await;
            let mut state = self.state.borrow_mut();
            state.pending_bytes -= bytes;
            match outcome {
                Ok(outcome) => {
                    state.entries = outcome.entries;
                    if is_open {
                        let hidden_legacy = outcome.promoted_legacy_source.as_ref().is_some_and(|source| state.hidden.contains(source));
                        if hidden_legacy && let Some(BrowserRecentOpen::Found { entry, .. }) = outcome.open.as_ref() {
                            if !state.hidden.contains(entry) {
                                state.hidden.push_front(entry.clone());
                            }
                        }
                        state.open = outcome.open.map(|open| match open {
                            BrowserRecentOpen::Found { ref entry, .. } if state.hidden.contains(entry) => BrowserRecentOpen::Unavailable,
                            other => other,
                        });
                    }
                }
                Err(error) => {
                    log::warn!("Browser Recent storage is unavailable: {error:?}");
                    state.delete_warning |= is_delete;
                    state.remember_warning |= is_remember;
                    if is_open {
                        state.open = Some(BrowserRecentOpen::Unavailable);
                    }
                }
            }
            state.in_flight_write = None;
            Self::prune_hidden(&mut state);
            self.egui.request_repaint();
        }
    }

    fn prune_hidden(state: &mut State) {
        let State { entries, queue, in_flight_write, hidden, .. } = state;
        hidden.retain(|entry| {
            entries.contains(entry) || queue.iter().any(|action| action.pending_snapshot() == Some(entry)) || in_flight_write.as_ref() == Some(entry)
        });
        debug_assert!(hidden.len() <= MAX_HIDDEN_REVISIONS);
    }

    async fn run_action(&self, action: Action) -> Result<Outcome, JsValue> {
        match action {
            Action::Open { id, promote: true } => match perform(&self.database, Action::Open { id: id.clone(), promote: true }).await {
                Ok(outcome) => Ok(outcome),
                Err(error) => {
                    log::warn!("Browser Recent could not promote the copy: {error:?}");
                    perform(&self.database, Action::Open { id, promote: false }).await
                }
            },
            Action::Save(snapshot, previous) => match perform(&self.database, Action::Remember(snapshot)).await {
                Ok(outcome) => Ok(outcome),
                Err(error) => {
                    log::warn!("Browser Recent could not retain the saved copy: {error:?}");
                    if let Some(entry) = previous {
                        self.hide(&entry);
                        self.discard_in_storage(entry, true).await
                    } else {
                        self.warn_save(BrowserRecentSaveWarning::CopyUnavailable);
                        Err(error)
                    }
                }
            },
            Action::Discard { entry, report_save } => self.discard_in_storage(entry, report_save).await,
            action => perform(&self.database, action).await,
        }
    }

    async fn discard_in_storage(&self, entry: BrowserRecent, report_save: bool) -> Result<Outcome, JsValue> {
        // An unversioned snapshot that could only be read cannot be identified for deletion.
        let result = if entry.revision.is_some() {
            perform(&self.database, Action::Discard { entry, report_save }).await
        } else {
            Err(JsValue::from_str("The browser copy has no stored revision"))
        };
        if report_save {
            let warning = if result.is_ok() { BrowserRecentSaveWarning::CopyUnavailable } else { BrowserRecentSaveWarning::OlderCopyMayRemain };
            self.warn_save(warning);
        }
        result
    }

    fn schedule_discard(&self, entry: BrowserRecent, report_save: bool) {
        self.hide(&entry);
        if !self.enqueue(Action::Discard { entry, report_save }) && report_save {
            self.warn_save(BrowserRecentSaveWarning::OlderCopyMayRemain);
        }
    }

    fn hide(&self, entry: &BrowserRecent) {
        let mut state = self.state.borrow_mut();
        state.hidden.retain(|hidden| hidden != entry);
        state.hidden.push_front(entry.clone());
        // The app may finish a save before consuming an already completed open.
        if matches!(&state.open, Some(BrowserRecentOpen::Found { entry: opened, .. }) if opened == entry) {
            state.open = Some(BrowserRecentOpen::Unavailable);
        }
        Self::prune_hidden(&mut state);
        self.egui.request_repaint();
    }

    fn warn_save(&self, warning: BrowserRecentSaveWarning) {
        let mut state = self.state.borrow_mut();
        if !matches!(state.save_warning, Some(BrowserRecentSaveWarning::OlderCopyMayRemain)) {
            state.save_warning = Some(warning);
        }
        self.egui.request_repaint();
    }

    fn pop(&self) -> Option<Action> {
        let mut state = self.state.borrow_mut();
        let next = state.queue.pop_front();
        if next.is_some()
            && let Some(entry) = state.deferred_save_discards.pop_front()
        {
            // Claim the freed slot before accepting any later operation.
            state.queue.push_back(Action::Discard { entry, report_save: true });
        }
        state.active = next.is_some();
        next
    }
}

async fn perform(database_name: &str, action: Action) -> Result<Outcome, JsValue> {
    let factory = web_sys::window().and_then(|win| win.indexed_db().ok().flatten()).ok_or_else(|| JsValue::from_str("IndexedDB unavailable"))?;
    let db = database(&factory, database_name).await?;
    let result = transact(&db, action).await;
    db.close();
    result
}

impl BrowserRecents for Recents {
    fn entries(&self) -> Vec<BrowserRecent> {
        let state = self.state.borrow();
        state.entries.iter().filter(|entry| !state.hidden.contains(entry)).cloned().collect()
    }

    fn save_budget(&self) -> usize {
        self.state.borrow().remaining_byte_budget()
    }

    fn remember(&self, name: &str, bytes: &[u8]) -> Option<BrowserRecent> {
        if !Self::can_enqueue(&self.state.borrow(), bytes.len()) {
            self.state.borrow_mut().remember_warning = true;
            return None;
        }
        let Some(snapshot) = snapshot(None, name, bytes) else {
            self.state.borrow_mut().remember_warning = true;
            return None;
        };
        let entry = snapshot.entry.clone();
        if self.enqueue(Action::Remember(snapshot)) {
            Some(entry)
        } else {
            self.state.borrow_mut().remember_warning = true;
            None
        }
    }

    fn record_save(&self, previous: Option<&BrowserRecent>, name: &str, bytes: Option<&[u8]>) -> Option<BrowserRecent> {
        if let Some(bytes) = bytes.filter(|bytes| Self::can_enqueue(&self.state.borrow(), bytes.len()))
            && let Some(snapshot) = snapshot(previous, name, bytes)
        {
            let entry = snapshot.entry.clone();
            if self.enqueue(Action::Save(snapshot, previous.cloned())) {
                return Some(entry);
            }
        }
        if let Some(entry) = previous {
            self.schedule_discard(entry.clone(), true);
        } else {
            self.warn_save(BrowserRecentSaveWarning::CopyUnavailable);
        }
        None
    }

    fn take_save_warning(&self) -> Option<BrowserRecentSaveWarning> {
        self.state.borrow_mut().save_warning.take()
    }

    fn take_remember_warning(&self) -> bool {
        std::mem::take(&mut self.state.borrow_mut().remember_warning)
    }

    fn take_delete_warning(&self) -> bool {
        std::mem::take(&mut self.state.borrow_mut().delete_warning)
    }

    fn open(&self, id: &str) {
        if self.state.borrow().open_pending {
            return;
        }
        if self.enqueue(Action::Open { id: id.into(), promote: true }) {
            self.state.borrow_mut().open_pending = true;
        } else {
            let mut state = self.state.borrow_mut();
            if state.open.is_none() {
                state.open = Some(BrowserRecentOpen::Unavailable);
                state.open_pending = true;
            }
            self.egui.request_repaint();
        }
    }

    fn touch(&self, id: &str) {
        self.enqueue(Action::Touch(id.into()));
    }

    fn take_open(&self) -> Option<BrowserRecentOpen> {
        let mut state = self.state.borrow_mut();
        let result = state.open.take()?;
        state.open_pending = false;
        Some(result)
    }

    fn discard(&self, entry: BrowserRecent) {
        self.schedule_discard(entry, false);
    }

    fn remove(&self, id: &str) {
        self.enqueue(Action::Remove(id.into()));
    }

    fn clear(&self) {
        self.enqueue(Action::Clear);
    }
}

fn snapshot(previous: Option<&BrowserRecent>, name: &str, bytes: &[u8]) -> Option<Snapshot> {
    let id = previous.map(|entry| entry.id.clone()).or_else(random_id)?;
    if !valid_snapshot(&id, name, bytes.len()) {
        return None;
    }
    let entry = BrowserRecent { id, name: name.to_owned(), revision: Some(random_id()?) };
    Some(Snapshot { entry, bytes: Uint8Array::from(bytes) })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use wasm_bindgen::JsCast;

    use super::{
        Action, Array, BrowserRecent, BrowserRecentOpen, BrowserRecentSaveWarning, BrowserRecents, DATABASE, JsFuture, MAX_BROWSER_RECENT_BYTES,
        MAX_HIDDEN_REVISIONS, MAX_PENDING_ACTIONS, Promise, RECENT_MAX, Recents, Snapshot, State, Uint8Array, is_canonical_list, perform,
        promoted_legacy_source, random_id, read_rows, should_write, transact,
    };

    #[wasm_bindgen_test::wasm_bindgen_test]
    fn browser_recent_ignores_invalid_legacy_rows_before_limiting_valid_rows() {
        let list = Array::new();
        for _ in 0..RECENT_MAX {
            list.push(&Array::new());
        }
        for index in 0..RECENT_MAX {
            let row = Array::new();
            row.push(&format!("{index:032x}").into());
            row.push(&"Talk.deckcraft".into());
            row.push(&Uint8Array::from(&b"x"[..]));
            row.push(&format!("revision-{index}").into());
            list.push(&row);
        }

        let rows = read_rows(&list);
        assert_eq!(rows.len(), RECENT_MAX);
        assert_eq!(rows.first().unwrap().entry.id, format!("{:032x}", 0));
        assert_eq!(rows.last().unwrap().entry.id, format!("{:032x}", RECENT_MAX - 1));
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    fn legacy_promotion_identity_uses_the_first_matching_id() {
        let id = format!("{:032x}", 7);
        let current = BrowserRecent { id: id.clone(), name: "Current.deckcraft".into(), revision: Some("current".into()) };
        let legacy = BrowserRecent { id: id.clone(), name: "Legacy.deckcraft".into(), revision: None };
        let snapshots = [
            Snapshot { entry: current, bytes: Uint8Array::from(&b"current"[..]) },
            Snapshot { entry: legacy.clone(), bytes: Uint8Array::from(&b"legacy"[..]) },
        ];

        assert!(promoted_legacy_source(&snapshots, &id).is_none());
        let promoted = promoted_legacy_source(&snapshots[1..], &id);
        assert!(promoted == Some(legacy), "the first matching legacy entry is eligible for promotion");
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    fn canonical_no_ops_skip_put_but_reorders_and_repairs_still_write() {
        let first = Snapshot {
            entry: BrowserRecent { id: format!("{:032x}", 1), name: "First.deckcraft".into(), revision: Some("one".into()) },
            bytes: Uint8Array::from(&b"first"[..]),
        };
        let second = Snapshot {
            entry: BrowserRecent { id: format!("{:032x}", 2), name: "Second.deckcraft".into(), revision: Some("two".into()) },
            bytes: Uint8Array::from(&b"second"[..]),
        };
        let canonical = Array::new();
        canonical.push(&first.encode());
        canonical.push(&second.encode());
        let rows = read_rows(&canonical);
        assert!(is_canonical_list(&canonical, &rows));
        assert!(!should_write(&Action::Touch(first.entry.id.clone()), &canonical, &rows, true));
        assert!(!should_write(&Action::Touch("missing".into()), &canonical, &rows, true));
        assert!(!should_write(&Action::Open { id: first.entry.id.clone(), promote: true }, &canonical, &rows, true));
        assert!(!should_write(&Action::Open { id: "missing".into(), promote: true }, &canonical, &rows, true));
        assert!(!should_write(&Action::Remove("missing".into()), &canonical, &rows, true));
        let stale = BrowserRecent { revision: Some("stale".into()), ..first.entry.clone() };
        assert!(should_write(&Action::Discard { entry: first.entry.clone(), report_save: false }, &canonical, &rows, true));
        assert!(!should_write(&Action::Discard { entry: stale, report_save: false }, &canonical, &rows, true));
        assert!(should_write(&Action::Touch(second.entry.id.clone()), &canonical, &rows, true));
        let absent = Array::new();
        assert!(should_write(&Action::Touch("missing".into()), &absent, &[], false), "absent values retain their prior canonicalization");

        let malformed = Array::new();
        let malformed_row = first.encode();
        malformed_row.push(&"ignored extra field".into());
        malformed.push(&malformed_row);
        let malformed_rows = read_rows(&malformed);
        assert!(!is_canonical_list(&malformed, &malformed_rows));
        assert!(should_write(&Action::Touch(first.entry.id.clone()), &malformed, &malformed_rows, true));

        let oversized = Array::new();
        for index in 0..=RECENT_MAX {
            let row = Snapshot {
                entry: BrowserRecent { id: format!("{index:032x}"), name: "Talk.deckcraft".into(), revision: Some(format!("revision-{index}")) },
                bytes: Uint8Array::from(&b"x"[..]),
            };
            oversized.push(&row.encode());
        }
        let bounded = read_rows(&oversized);
        assert_eq!(bounded.len(), RECENT_MAX);
        assert!(!is_canonical_list(&oversized, &bounded));
        assert!(should_write(&Action::Touch(bounded[0].entry.id.clone()), &oversized, &bounded, true));

        let legacy = Snapshot {
            entry: BrowserRecent { id: format!("{:032x}", 3), name: "Legacy.deckcraft".into(), revision: None },
            bytes: Uint8Array::from(&b"legacy"[..]),
        };
        let legacy_list = Array::new();
        legacy_list.push(&legacy.encode());
        let legacy_rows = read_rows(&legacy_list);
        assert_eq!(legacy_rows.len(), 1);
        assert_eq!(legacy_rows[0].entry.revision, None);
        assert!(is_canonical_list(&legacy_list, &legacy_rows));
        assert!(should_write(&Action::Open { id: legacy.entry.id.clone(), promote: true }, &legacy_list, &legacy_rows, true));
    }

    fn remember(id: &str, bytes: &[u8]) -> Action {
        let entry = BrowserRecent { id: id.into(), name: "Talk.deckcraft".into(), revision: Some(random_id().unwrap()) };
        Action::Remember(Snapshot { entry, bytes: Uint8Array::from(bytes) })
    }

    fn remember_legacy(id: &str, name: &str, bytes: &[u8]) -> Action {
        let entry = BrowserRecent { id: id.into(), name: name.into(), revision: None };
        Action::Remember(Snapshot { entry, bytes: Uint8Array::from(bytes) })
    }

    fn test_worker() -> Recents {
        // The tests start the real queue explicitly, without a concurrent scheduled drain.
        Recents {
            state: std::rc::Rc::new(std::cell::RefCell::new(State { active: true, ..State::default() })),
            egui: egui::Context::default(),
            database: format!("{DATABASE}-test-{}", random_id().unwrap()),
        }
    }

    fn delete_test_database(name: &str) {
        web_sys::window().unwrap().indexed_db().unwrap().unwrap().delete_database(name).unwrap();
    }

    fn fill_action_queue(worker: &Recents) {
        worker.state.borrow_mut().active = true;
        let queued = worker.state.borrow().queue.len();
        for _ in queued..MAX_PENDING_ACTIONS {
            assert!(worker.enqueue(Action::List));
        }
    }

    async fn open_at_newer_version(name: &str) -> web_sys::IdbDatabase {
        // The worker's normal version-1 open now fails with VersionError.
        let factory = web_sys::window().unwrap().indexed_db().unwrap().unwrap();
        let request = factory.open_with_u32(name, 2).unwrap();
        JsFuture::from(Promise::new(&mut |resolve, reject| {
            request.set_onsuccess(Some(&resolve));
            request.set_onerror(Some(&reject));
            request.set_onblocked(Some(&reject));
        }))
        .await
        .unwrap();
        request.result().unwrap().dyn_into().unwrap()
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    fn browser_recent_reports_deletions_rejected_by_a_full_queue() {
        let worker = test_worker();
        fill_action_queue(&worker);

        worker.remove(&format!("{:032x}", 0));
        assert!(worker.take_delete_warning());
        worker.clear();
        assert!(worker.take_delete_warning());
        assert!(!worker.take_delete_warning());
        assert_eq!(worker.state.borrow().queue.len(), MAX_PENDING_ACTIONS);
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    async fn browser_recent_reports_deletions_when_it_cannot_open_storage() {
        let worker = test_worker();
        let id = random_id().unwrap();
        perform(&worker.database, remember(&id, b"retained")).await.unwrap();
        let db = open_at_newer_version(&worker.database).await;

        worker.remove(&id);
        worker.clone().drain().await;
        assert!(worker.take_delete_warning());

        worker.state.borrow_mut().active = true;
        worker.clear();
        worker.clone().drain().await;
        assert!(worker.take_delete_warning());
        assert!(worker.take_save_warning().is_none());

        let result = transact(&db, Action::Open { id, promote: false }).await.unwrap();
        assert!(matches!(result.open, Some(BrowserRecentOpen::Found { bytes, .. }) if bytes == b"retained"));
        db.close();
        delete_test_database(&worker.database);
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    async fn queued_browser_recent_open_promotes_before_a_competing_remember() {
        let worker = test_worker();
        let first = format!("{:032x}", 0);
        let second = format!("{:032x}", 1);
        for index in 0..RECENT_MAX {
            assert!(worker.enqueue(remember(&format!("{index:032x}"), b"original")));
        }
        worker.open(&first);
        let new = worker.remember("New.deckcraft", b"new").unwrap();
        worker.clone().drain().await;

        let opened = worker.take_open().unwrap();
        assert!(matches!(opened, BrowserRecentOpen::Found { entry, bytes } if entry.id == first && bytes == b"original"));
        let entries = worker.entries();
        assert_eq!(entries.len(), RECENT_MAX);
        assert_eq!(entries[0].id, new.id);
        assert_eq!(entries[1].id, first);
        assert!(!entries.iter().any(|entry| entry.id == second));
        delete_test_database(&worker.database);
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    async fn browser_recent_reload_reads_distinct_updated_bytes_and_deletes_them() {
        let worker = test_worker();
        let db_name = &worker.database;
        let first = random_id().expect("first entry id");
        let second = random_id().expect("second entry id");
        perform(db_name, remember(&first, b"original")).await.unwrap();
        perform(db_name, remember(&second, b"same name")).await.unwrap();
        perform(db_name, remember(&first, b"edited")).await.unwrap();

        let opened = perform(db_name, Action::Open { id: first.clone(), promote: true }).await.unwrap();
        assert_eq!(opened.entries.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(), [first.as_str(), second.as_str()]);
        assert!(matches!(opened.open, Some(BrowserRecentOpen::Found { bytes, .. }) if bytes == b"edited"));

        worker.remove(&first);
        worker.clone().drain().await;
        assert!(!worker.take_delete_warning());
        let removed = perform(db_name, Action::Open { id: first, promote: false }).await.unwrap();
        assert!(matches!(removed.open, Some(BrowserRecentOpen::Unavailable)));
        assert_eq!(removed.entries.len(), 1);
        assert_eq!(removed.entries[0].id, second);

        worker.state.borrow_mut().active = true;
        worker.clear();
        worker.clone().drain().await;
        assert!(!worker.take_delete_warning());
        let empty = perform(db_name, Action::Open { id: second, promote: false }).await.unwrap();
        assert!(empty.entries.is_empty());
        assert!(matches!(empty.open, Some(BrowserRecentOpen::Unavailable)));
        delete_test_database(db_name);
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    fn browser_recent_remember_refusal_warns_once_without_queueing() {
        let worker = test_worker();
        fill_action_queue(&worker);
        let queued = worker.state.borrow().queue.len();
        let pending_bytes = worker.state.borrow().pending_bytes;
        let budget = worker.save_budget();

        assert!(worker.remember("Over-budget.deckcraft", b"bytes").is_none());

        assert_eq!(worker.state.borrow().queue.len(), queued);
        assert_eq!(worker.state.borrow().pending_bytes, pending_bytes);
        assert_eq!(worker.save_budget(), budget);
        assert!(worker.take_remember_warning());
        assert!(!worker.take_remember_warning());
        assert!(worker.take_save_warning().is_none());
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    async fn browser_recent_remember_write_failure_warns_once() {
        let worker = test_worker();
        let db = open_at_newer_version(&worker.database).await;
        assert!(worker.remember("Unavailable.deckcraft", b"bytes").is_some());
        assert_eq!(worker.save_budget(), MAX_BROWSER_RECENT_BYTES - b"bytes".len());

        worker.clone().drain().await;

        assert_eq!(worker.save_budget(), MAX_BROWSER_RECENT_BYTES);
        assert!(worker.take_remember_warning());
        assert!(!worker.take_remember_warning());
        assert!(worker.take_save_warning().is_none(), "Remember failures do not use save feedback");
        db.close();
        delete_test_database(&worker.database);
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    async fn browser_recent_successful_remember_does_not_warn() {
        let worker = test_worker();
        let entry = worker.remember("Saved.deckcraft", b"bytes").unwrap();
        assert_eq!(worker.save_budget(), MAX_BROWSER_RECENT_BYTES - b"bytes".len());

        // Model drain after pop and before its transaction settles. The charge stays live in flight.
        let in_flight = worker.pop().unwrap();
        worker.state.borrow_mut().in_flight_write = in_flight.pending_snapshot().cloned();
        assert!(worker.state.borrow().queue.is_empty());
        assert_eq!(worker.save_budget(), MAX_BROWSER_RECENT_BYTES - b"bytes".len());
        {
            let mut state = worker.state.borrow_mut();
            state.in_flight_write = None;
            state.queue.push_back(in_flight);
        }

        worker.clone().drain().await;

        assert!(worker.entries().contains(&entry));
        assert_eq!(worker.save_budget(), MAX_BROWSER_RECENT_BYTES);
        assert!(!worker.take_remember_warning());
        delete_test_database(&worker.database);
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    async fn browser_recent_touch_skips_top_and_persists_a_real_reorder() {
        let worker = test_worker();
        let first = worker.remember("First.deckcraft", b"first").unwrap();
        let second = worker.remember("Second.deckcraft", b"second").unwrap();
        worker.clone().drain().await;
        assert_eq!(worker.entries()[0].id, second.id);

        worker.state.borrow_mut().active = true;
        worker.touch(&second.id);
        worker.clone().drain().await;
        assert_eq!(worker.entries()[0].id, second.id);

        worker.state.borrow_mut().active = true;
        worker.touch(&first.id);
        worker.clone().drain().await;
        let persisted = perform(&worker.database, Action::List).await.unwrap();
        assert_eq!(persisted.entries.iter().map(|entry| entry.id.as_str()).collect::<Vec<_>>(), [first.id.as_str(), second.id.as_str()]);
        delete_test_database(&worker.database);
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    async fn omitted_save_discards_its_revision_without_deleting_a_newer_copy() {
        let worker = test_worker();
        let original = worker.remember("Talk.deckcraft", b"original").unwrap();
        assert!(worker.enqueue(remember(&original.id, b"newer")));
        assert!(worker.record_save(Some(&original), "Talk.deckcraft", None).is_none());
        worker.clone().drain().await;
        assert!(matches!(worker.take_save_warning(), Some(BrowserRecentSaveWarning::CopyUnavailable)));

        let read = perform(&worker.database, Action::Open { id: original.id, promote: false }).await.unwrap();
        assert!(matches!(read.open, Some(BrowserRecentOpen::Found { bytes, .. }) if bytes == b"newer"));
        let newer = read.entries.first().unwrap();

        worker.state.borrow_mut().active = true;
        assert!(worker.record_save(Some(newer), "Talk.deckcraft", None).is_none());
        worker.clone().drain().await;
        assert!(matches!(worker.take_save_warning(), Some(BrowserRecentSaveWarning::CopyUnavailable)));
        let listed = perform(&worker.database, Action::List).await.unwrap();
        assert!(listed.entries.is_empty());
        delete_test_database(&worker.database);
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    async fn saturated_save_invalidation_survives_a_fresh_storage_open() {
        let worker = test_worker();
        let stale = worker.remember("Stale.deckcraft", b"stale").unwrap();
        let replaced = worker.remember("Replaced.deckcraft", b"previous").unwrap();
        let other = worker.remember("Unrelated.deckcraft", b"unrelated").unwrap();
        worker.open(&stale.id);
        worker.clone().drain().await;
        assert!(
            matches!(&worker.state.borrow().open, Some(BrowserRecentOpen::Found { entry, bytes }) if entry == &stale && bytes.as_slice() == b"stale")
        );

        worker.state.borrow_mut().active = true;
        assert!(worker.enqueue(remember(&replaced.id, b"newer")));
        fill_action_queue(&worker);
        assert!(worker.record_save(Some(&stale), &stale.name, Some(b"just saved")).is_none());
        assert!(worker.record_save(Some(&replaced), &replaced.name, None).is_none());
        assert!(!worker.entries().contains(&stale));
        assert!(matches!(worker.take_open(), Some(BrowserRecentOpen::Unavailable)));
        assert!(worker.take_save_warning().is_none());
        worker.clone().drain().await;

        assert!(matches!(worker.take_save_warning(), Some(BrowserRecentSaveWarning::CopyUnavailable)));
        assert!(!worker.take_delete_warning());
        assert!(!worker.state.borrow().hidden.contains(&stale), "a committed discard releases its obsolete suppression entry");
        let gone = perform(&worker.database, Action::Open { id: stale.id, promote: false }).await.unwrap();
        assert!(matches!(gone.open, Some(BrowserRecentOpen::Unavailable)));
        assert_eq!(gone.entries.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(), [replaced.id.as_str(), other.id.as_str()]);
        for (id, expected) in [(replaced.id, b"newer".as_slice()), (other.id, b"unrelated".as_slice())] {
            let read = perform(&worker.database, Action::Open { id, promote: false }).await.unwrap();
            assert!(matches!(read.open, Some(BrowserRecentOpen::Found { bytes, .. }) if bytes == expected));
        }
        delete_test_database(&worker.database);
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    async fn saturated_save_invalidation_reports_when_storage_refuses_the_discard() {
        let worker = test_worker();
        let stale = worker.remember("Stale.deckcraft", b"stale").unwrap();
        worker.clone().drain().await;
        let db = open_at_newer_version(&worker.database).await;

        for index in 0..3 {
            worker.state.borrow_mut().active = true;
            let optimistic = worker.remember(&format!("Failed-{index}.deckcraft"), b"optimistic").unwrap();
            fill_action_queue(&worker);
            assert!(worker.record_save(Some(&stale), &stale.name, None).is_none());
            assert!(worker.record_save(Some(&optimistic), &optimistic.name, None).is_none());
            assert!(!worker.entries().contains(&stale));
            worker.clone().drain().await;

            let state = worker.state.borrow();
            assert!(state.entries.contains(&stale), "a failed discard keeps the last committed row authoritative");
            assert!(state.hidden.contains(&stale), "the known stored revision stays suppressed");
            assert!(!state.hidden.contains(&optimistic), "a failed optimistic write is reclaimed after its final failure");
            drop(state);
            assert!(matches!(worker.take_save_warning(), Some(BrowserRecentSaveWarning::OlderCopyMayRemain)));
            assert!(!worker.take_delete_warning());
        }

        let read = transact(&db, Action::Open { id: stale.id, promote: false }).await.unwrap();
        assert!(matches!(read.open, Some(BrowserRecentOpen::Found { bytes, .. }) if bytes == b"stale"));
        db.close();
        delete_test_database(&worker.database);
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    async fn hidden_revisions_cover_rows_queued_writes_and_one_in_flight_write() {
        let worker = test_worker();
        let mut stored = Vec::new();
        for index in 0..RECENT_MAX {
            let id = format!("{index:032x}");
            stored = perform(&worker.database, remember(&id, b"stored")).await.unwrap().entries;
        }
        worker.state.borrow_mut().entries = stored.clone();

        let mut optimistic = Vec::new();
        for index in 0..MAX_PENDING_ACTIONS {
            optimistic.push(worker.remember(&format!("queued-{index}"), b"queued").unwrap());
        }
        let in_flight = worker.pop().unwrap().pending_snapshot().unwrap().clone();
        assert!(optimistic.contains(&in_flight), "the popped revision is already tracked");
        worker.state.borrow_mut().in_flight_write = Some(in_flight);
        optimistic.push(worker.remember("queued-after-pop", b"queued").unwrap());
        assert_eq!(worker.state.borrow().queue.len(), MAX_PENDING_ACTIONS);

        for entry in stored.iter().chain(&optimistic) {
            assert!(worker.record_save(Some(entry), &entry.name, None).is_none());
        }

        assert_eq!(stored.len() + optimistic.len(), MAX_HIDDEN_REVISIONS);
        {
            let state = worker.state.borrow();
            assert_eq!(state.hidden.len(), MAX_HIDDEN_REVISIONS);
            assert!(stored.iter().chain(&optimistic).all(|entry| state.hidden.contains(entry)), "every retained revision is hidden");
            assert_eq!(state.deferred_save_discards.len(), RECENT_MAX);
        }
        assert!(worker.entries().is_empty(), "a stored row remains hidden while its discard is deferred or refused");
        assert!(matches!(worker.take_save_warning(), Some(BrowserRecentSaveWarning::OlderCopyMayRemain)));
        delete_test_database(&worker.database);
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    async fn refused_legacy_discard_suppresses_only_its_promoted_revision() {
        let worker = test_worker();
        let id = random_id().unwrap();
        perform(&worker.database, remember_legacy(&id, "Legacy.deckcraft", b"legacy bytes")).await.unwrap();
        let listed = perform(&worker.database, Action::List).await.unwrap();
        let legacy = listed.entries[0].clone();
        worker.state.borrow_mut().entries = listed.entries;

        for _ in 0..MAX_PENDING_ACTIONS - 1 {
            assert!(worker.enqueue(Action::List));
        }
        worker.open(&id);
        assert_eq!(worker.state.borrow().queue.len(), MAX_PENDING_ACTIONS);
        worker.discard(legacy.clone());
        assert!(worker.state.borrow().hidden.contains(&legacy));
        worker.clone().drain().await;

        assert!(matches!(worker.take_open(), Some(BrowserRecentOpen::Unavailable)));
        let promoted = worker.state.borrow().entries[0].clone();
        assert_eq!(promoted.id, id);
        assert!(promoted.revision.is_some());
        assert!(worker.state.borrow().hidden.contains(&promoted));
        assert!(!worker.entries().contains(&promoted));

        worker.state.borrow_mut().active = true;
        let newer = worker.record_save(Some(&promoted), &promoted.name, Some(b"newer bytes")).unwrap();
        worker.clone().drain().await;
        assert!(worker.entries().contains(&newer), "a real newer revision with the same id remains visible");
        assert!(!worker.state.borrow().hidden.contains(&promoted));
        delete_test_database(&worker.database);
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    async fn legacy_open_promotes_normally_when_no_matching_invalidation_exists() {
        let worker = test_worker();
        let id = random_id().unwrap();
        perform(&worker.database, remember_legacy(&id, "Legacy.deckcraft", b"legacy bytes")).await.unwrap();

        worker.open(&id);
        worker.clone().drain().await;

        assert!(
            matches!(worker.take_open(), Some(BrowserRecentOpen::Found { entry, bytes }) if entry.id == id && entry.revision.is_some() && bytes == b"legacy bytes")
        );
        assert!(worker.entries().iter().any(|entry| entry.id == id && entry.revision.is_some()));
        delete_test_database(&worker.database);
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    async fn full_queue_open_refusal_is_consumable_and_accepted_open_is_not_clobbered() {
        let worker = test_worker();
        let saved = worker.remember("Saved.deckcraft", b"saved bytes").unwrap();
        worker.clone().drain().await;
        let entries_before = worker.entries();
        fill_action_queue(&worker);
        let queued_before = worker.state.borrow().queue.len();
        let pending_bytes_before = worker.state.borrow().pending_bytes;

        worker.open(&saved.id);

        assert_eq!(worker.state.borrow().queue.len(), queued_before);
        assert_eq!(worker.state.borrow().pending_bytes, pending_bytes_before);
        assert!(worker.state.borrow().open_pending, "the refusal occupies the one-shot result slot");
        assert!(worker.entries() == entries_before);
        let unchanged = perform(&worker.database, Action::Open { id: saved.id.clone(), promote: false }).await.unwrap();
        assert!(matches!(unchanged.open, Some(BrowserRecentOpen::Found { entry, bytes }) if entry == saved && bytes == b"saved bytes"));

        worker.clone().drain().await;
        worker.open(&saved.id);
        assert_eq!(worker.state.borrow().queue.len(), 0, "an unconsumed refusal holds the result slot after the queue drains");
        assert!(matches!(worker.take_open(), Some(BrowserRecentOpen::Unavailable)));
        assert!(!worker.state.borrow().open_pending);
        assert!(worker.take_open().is_none(), "a refused click yields one consumable result");

        worker.state.borrow_mut().active = true;
        worker.open(&saved.id);
        let accepted_queue_len = worker.state.borrow().queue.len();
        worker.open(&saved.id);
        assert_eq!(worker.state.borrow().queue.len(), accepted_queue_len, "a second click does not enqueue another Open");
        worker.clone().drain().await;
        worker.open(&saved.id);
        assert_eq!(worker.state.borrow().queue.len(), 0, "a completed but unconsumed Open remains the current result");
        assert!(matches!(worker.take_open(), Some(BrowserRecentOpen::Found { entry, bytes }) if entry.id == saved.id && bytes == b"saved bytes"));
        assert!(worker.take_open().is_none());
        delete_test_database(&worker.database);
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    fn saturated_save_invalidations_keep_fifo_and_report_overflow() {
        let worker = test_worker();
        fill_action_queue(&worker);
        let entries: Vec<_> = (0..RECENT_MAX)
            .map(|at| BrowserRecent { id: format!("{at:032x}"), name: "Talk.deckcraft".into(), revision: Some("prior".into()) })
            .collect();
        for entry in &entries {
            assert!(worker.record_save(Some(entry), &entry.name, None).is_none());
        }
        let first = &entries[0];
        assert!(worker.record_save(Some(first), &first.name, None).is_none());
        assert!(worker.take_save_warning().is_none(), "a duplicate fits without another slot");
        let overflow = BrowserRecent { revision: Some("another revision".into()), ..first.clone() };
        assert!(worker.record_save(Some(&overflow), &overflow.name, None).is_none());
        assert!(matches!(worker.take_save_warning(), Some(BrowserRecentSaveWarning::OlderCopyMayRemain)));

        assert!(matches!(worker.pop(), Some(Action::List)));
        assert!(!worker.enqueue(Action::Touch(first.id.clone())), "the deferred discard occupies the freed slot");
        for _ in 1..MAX_PENDING_ACTIONS {
            assert!(matches!(worker.pop(), Some(Action::List)));
        }
        for expected in entries {
            assert!(matches!(worker.pop(), Some(Action::Discard { entry, report_save: true }) if entry == expected));
        }
        assert!(worker.pop().is_none());
    }
}
