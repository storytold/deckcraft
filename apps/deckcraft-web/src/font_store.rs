//! Runtime fonts kept in IndexedDB (`deckcraft` / `fonts`) so user uploads and host-preloaded
//! font packs load cleanly on startup across reloads without hitting `localStorage`'s ~5 MB cap.
//! Storage failures are logged and skipped: a font that cannot be saved still works for the
//! current session.

use deckcraft_fonts::{FontDb, MAX_RUNTIME_FONT_BYTES};
use wasm_bindgen::JsCast as _;
use wasm_bindgen::JsValue;
use wasm_bindgen::closure::Closure;
use web_sys::{IdbDatabase, IdbRequest, IdbTransactionMode};

const DB_NAME: &str = "deckcraft";
const STORE: &str = "fonts";
const DB_VERSION: u32 = 1;

fn js(e: JsValue) -> String {
    format!("{e:?}")
}

/// Wait for an IndexedDB request and return its result.
async fn done(req: &IdbRequest) -> Result<JsValue, String> {
    let promise = js_sys::Promise::new(&mut |resolve: js_sys::Function, reject: js_sys::Function| {
        let ok_req = req.clone();
        let ok = Closure::once_into_js(move || {
            let _ = resolve.call1(&JsValue::NULL, &ok_req.result().unwrap_or(JsValue::UNDEFINED));
        });
        let err = Closure::once_into_js(move || {
            let _ = reject.call1(&JsValue::NULL, &JsValue::from_str("IndexedDB request failed"));
        });
        req.set_onsuccess(Some(ok.unchecked_ref()));
        req.set_onerror(Some(err.unchecked_ref()));
    });
    wasm_bindgen_futures::JsFuture::from(promise).await.map_err(js)
}

/// Open the IndexedDB font database, creating its object store on first use.
async fn open() -> Result<IdbDatabase, String> {
    let factory = web_sys::window().ok_or("no window")?.indexed_db().map_err(js)?.ok_or("IndexedDB is unavailable")?;
    let req = factory.open_with_u32(DB_NAME, DB_VERSION).map_err(js)?;
    let upgrade_req = req.clone();
    let upgrade = Closure::<dyn FnMut()>::new(move || {
        if let Ok(db) = upgrade_req.result().and_then(|r| r.dyn_into::<IdbDatabase>())
            && !db.object_store_names().contains(STORE)
            && let Err(e) = db.create_object_store(STORE)
        {
            log::error!("couldn't make the font store: {e:?}");
        }
    });
    req.set_onupgradeneeded(Some(upgrade.as_ref().unchecked_ref()));
    let db = done(&req).await;
    req.set_onupgradeneeded(None);
    drop(upgrade);
    db?.dyn_into::<IdbDatabase>().map_err(js)
}

async fn store_async(name: String, bytes: Vec<u8>) -> Result<(), String> {
    let db = open().await?;
    let store = db
        .transaction_with_str_and_mode(STORE, IdbTransactionMode::Readwrite)
        .map_err(js)?
        .object_store(STORE)
        .map_err(js)?;
    let req = store.put_with_key(&js_sys::Uint8Array::from(bytes.as_slice()), &JsValue::from_str(&name)).map_err(js)?;
    done(&req).await.map(|_| ())
}

/// Persist font file `bytes` under `name` for subsequent visits.
pub fn store(name: &str, bytes: &[u8]) {
    if bytes.len() > MAX_RUNTIME_FONT_BYTES {
        return;
    }
    let (name, bytes) = (name.to_string(), bytes.to_vec());
    wasm_bindgen_futures::spawn_local(async move {
        if let Err(e) = store_async(name.clone(), bytes).await {
            log::error!("couldn't keep the font {name} for the next visit: {e}");
        }
    });
}

/// Read every font entry stored in IndexedDB and install them into [`FontDb::global()`].
pub async fn load_all(ctx: &egui::Context) -> usize {
    let Ok(db) = open().await.map_err(|e| log::warn!("stored fonts unavailable: {e}")) else {
        return 0;
    };
    let Ok(tx) = db.transaction_with_str(STORE).map_err(|e| log::warn!("stored fonts tx failed: {e:?}")) else {
        return 0;
    };
    let Ok(store) = tx.object_store(STORE).map_err(|e| log::warn!("stored fonts store failed: {e:?}")) else {
        return 0;
    };
    let Ok(keys_req) = store.get_all_keys().map_err(|e| log::warn!("stored fonts keys failed: {e:?}")) else {
        return 0;
    };
    let Ok(vals_req) = store.get_all().map_err(|e| log::warn!("stored fonts values failed: {e:?}")) else {
        return 0;
    };
    let (Ok(keys), Ok(values)) = (done(&keys_req).await, done(&vals_req).await) else {
        return 0;
    };
    let (keys, values) = (js_sys::Array::from(&keys), js_sys::Array::from(&values));
    let mut added_faces = 0usize;
    for i in 0..keys.length().min(values.length()) {
        let Some(name) = keys.get(i).as_string() else { continue };
        let Ok(bytes) = values.get(i).dyn_into::<js_sys::Uint8Array>() else { continue };
        if bytes.length() as usize > MAX_RUNTIME_FONT_BYTES {
            log::warn!("stored font {name} is too large; skipped");
            continue;
        }
        match FontDb::global().add_font_checked(bytes.to_vec()) {
            Ok(faces) if faces > 0 => added_faces = added_faces.saturating_add(faces),
            Ok(_) => {}
            Err(e) => log::warn!("stored font {name} skipped: {e}"),
        }
    }
    if added_faces > 0 {
        log::info!("stored fonts: loaded {added_faces} faces");
        ctx.request_repaint();
    }
    added_faces
}
