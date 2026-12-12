//! Standalone Web's Recent list. One IndexedDB record holds the ordered metadata and bytes together.
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use deckcraft_ui_egui::{BrowserRecent, BrowserRecentOpen, BrowserRecents, MAX_BROWSER_RECENT_BYTES, RECENT_MAX};
use js_sys::{Array, Promise, Uint8Array};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{IdbDatabase, IdbFactory, IdbTransactionMode};

const DATABASE: &str = "deckcraft-web-recent";
const STORE: &str = "presentations";
const LIST: &str = "recent";
const MAX_NAME_BYTES: usize = 1024;
const MAX_PENDING_ACTIONS: usize = 32;

struct Snapshot {
    id: String,
    name: String,
    bytes: Uint8Array,
}

impl Snapshot {
    fn read(row: JsValue) -> Option<Self> {
        let row = row.dyn_into::<Array>().ok()?;
        let id = row.get(0).as_string()?;
        let name = row.get(1).as_string()?;
        let bytes = row.get(2).dyn_into::<Uint8Array>().ok()?;
        valid_snapshot(&id, &name, bytes.length() as usize).then_some(Self { id, name, bytes })
    }

    fn encode(&self) -> Array {
        let row = Array::new();
        row.push(&self.id[..].into());
        row.push(&self.name[..].into());
        row.push(&self.bytes);
        row
    }

    fn summary(&self) -> BrowserRecent {
        BrowserRecent { id: self.id.clone(), name: self.name.clone() }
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
    Open(String),
    Touch(String),
    Remove(String),
    Clear,
}

impl Action {
    fn bytes(&self) -> usize {
        match self {
            Self::Remember(snapshot) => snapshot.bytes.length() as usize,
            _ => 0,
        }
    }

    fn writes(&self) -> bool {
        matches!(self, Self::Remember(_) | Self::Touch(_) | Self::Remove(_) | Self::Clear)
    }

    fn apply(self, rows: &mut Vec<Snapshot>) -> Option<BrowserRecentOpen> {
        match self {
            Self::List => {}
            Self::Remember(snapshot) => {
                rows.retain(|row| row.id != snapshot.id);
                rows.insert(0, snapshot);
                trim(rows);
            }
            Self::Open(id) => {
                return Some(rows.iter().find(|row| row.id == id).map_or(BrowserRecentOpen::Unavailable, |row| BrowserRecentOpen::Found {
                    id,
                    name: row.name.clone(),
                    bytes: row.bytes.to_vec(),
                }));
            }
            Self::Touch(id) => {
                if let Some(index) = rows.iter().position(|row| row.id == id) {
                    rows[..=index].rotate_right(1);
                }
            }
            Self::Remove(id) => rows.retain(|row| row.id != id),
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

struct Outcome {
    entries: Vec<BrowserRecent>,
    open: Option<BrowserRecentOpen>,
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
    let list = request.result()?.dyn_into::<Array>().unwrap_or_default();
    let mut rows: Vec<_> = list.iter().take(RECENT_MAX).filter_map(Snapshot::read).collect();
    trim(&mut rows);
    let open = action.apply(&mut rows);
    if writes {
        let stored: Array = rows.iter().map(Snapshot::encode).collect();
        store.put_with_key(&stored, key)?;
    }
    Ok(Outcome { entries: rows.iter().map(Snapshot::summary).collect(), open })
}

#[derive(Default)]
struct State {
    queue: VecDeque<Action>,
    entries: Vec<BrowserRecent>,
    open: Option<BrowserRecentOpen>,
    active: bool,
    open_pending: bool,
    pending_bytes: usize,
}

#[derive(Clone)]
pub(crate) struct Recents {
    state: Rc<RefCell<State>>,
    egui: egui::Context,
}

impl Recents {
    pub(crate) fn new(egui: egui::Context) -> Self {
        let recents = Self { state: Rc::default(), egui };
        recents.enqueue(Action::List);
        recents
    }

    fn enqueue(&self, action: Action) -> bool {
        let mut state = self.state.borrow_mut();
        let bytes = action.bytes();
        if state.queue.len() >= MAX_PENDING_ACTIONS || state.pending_bytes + bytes > MAX_BROWSER_RECENT_BYTES {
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
            let is_open = matches!(action, Action::Open(_));
            let bytes = action.bytes();
            let outcome = perform(DATABASE, action).await;
            let mut state = self.state.borrow_mut();
            state.pending_bytes -= bytes;
            match outcome {
                Ok(outcome) => {
                    state.entries = outcome.entries;
                    if is_open {
                        state.open = outcome.open;
                    }
                }
                Err(error) => {
                    log::warn!("Browser Recent storage is unavailable: {error:?}");
                    if is_open {
                        state.open = Some(BrowserRecentOpen::Unavailable);
                    }
                }
            }
            self.egui.request_repaint();
        }
    }

    fn pop(&self) -> Option<Action> {
        let mut state = self.state.borrow_mut();
        let next = state.queue.pop_front();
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
        self.state.borrow().entries.clone()
    }

    fn remember(&self, id: Option<&str>, name: &str, bytes: &[u8]) -> Option<String> {
        let id = id.map(str::to_owned).or_else(random_id)?;
        if !valid_snapshot(&id, name, bytes.len()) {
            return None;
        }
        self.enqueue(Action::Remember(Snapshot { id: id.clone(), name: name.to_owned(), bytes: Uint8Array::from(bytes) })).then_some(id)
    }

    fn open(&self, id: &str) {
        if self.state.borrow().open_pending {
            return;
        }
        if self.enqueue(Action::Open(id.into())) {
            self.state.borrow_mut().open_pending = true;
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

    fn remove(&self, id: &str) {
        self.enqueue(Action::Remove(id.into()));
    }

    fn clear(&self) {
        self.enqueue(Action::Clear);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::{Action, BrowserRecentOpen, DATABASE, RECENT_MAX, Snapshot, Uint8Array, perform, random_id};

    fn remember(id: &str, bytes: &[u8]) -> Action {
        Action::Remember(Snapshot { id: id.into(), name: "Talk.deckcraft".into(), bytes: Uint8Array::from(bytes) })
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    async fn browser_recent_access_order_keeps_the_reopened_copy_without_changing_its_bytes() {
        let db_name = format!("{DATABASE}-test-{}", random_id().expect("browser randomness"));
        let first = format!("{:032x}", 0);
        let second = format!("{:032x}", 1);
        for index in 0..RECENT_MAX {
            let id = format!("{index:032x}");
            perform(&db_name, remember(&id, b"original")).await.unwrap();
        }
        perform(&db_name, Action::Touch(first.clone())).await.unwrap();
        perform(&db_name, remember(&format!("{RECENT_MAX:032x}"), b"new")).await.unwrap();

        let read = perform(&db_name, Action::Open(first)).await.unwrap();
        assert_eq!(read.entries.len(), RECENT_MAX);
        assert!(matches!(read.open, Some(BrowserRecentOpen::Found { bytes, .. }) if bytes == b"original"));
        let touched_after_eviction = perform(&db_name, Action::Touch(second.clone())).await.unwrap();
        assert!(!touched_after_eviction.entries.iter().any(|entry| entry.id == second));
        web_sys::window().unwrap().indexed_db().unwrap().unwrap().delete_database(&db_name).unwrap();
    }

    #[wasm_bindgen_test::wasm_bindgen_test]
    async fn browser_recent_reload_reads_distinct_updated_bytes_and_deletes_them() {
        let db_name = format!("{DATABASE}-test-{}", random_id().expect("browser randomness"));
        let first = random_id().expect("first entry id");
        let second = random_id().expect("second entry id");
        perform(&db_name, remember(&first, b"original")).await.unwrap();
        perform(&db_name, remember(&second, b"same name")).await.unwrap();
        perform(&db_name, remember(&first, b"edited")).await.unwrap();

        // Each operation opens a new database connection and reads the committed list.
        let opened = perform(&db_name, Action::Open(first.clone())).await.unwrap();
        assert_eq!(opened.entries.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(), [first.as_str(), second.as_str()]);
        assert!(matches!(opened.open, Some(BrowserRecentOpen::Found { bytes, .. }) if bytes == b"edited"));

        perform(&db_name, Action::Remove(first.clone())).await.unwrap();
        let removed = perform(&db_name, Action::Open(first)).await.unwrap();
        assert!(matches!(removed.open, Some(BrowserRecentOpen::Unavailable)));
        assert_eq!(removed.entries.len(), 1);
        assert_eq!(removed.entries[0].id, second);

        perform(&db_name, Action::Clear).await.unwrap();
        let empty = perform(&db_name, Action::Open(second)).await.unwrap();
        assert!(empty.entries.is_empty());
        assert!(matches!(empty.open, Some(BrowserRecentOpen::Unavailable)));
        web_sys::window().unwrap().indexed_db().unwrap().unwrap().delete_database(&db_name).unwrap();
    }
}
