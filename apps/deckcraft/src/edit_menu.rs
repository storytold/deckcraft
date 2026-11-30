//! The macOS menu bar, with an Edit menu while a system file panel is open.
//!
//! AppKit sends ⌘A, ⌘X, ⌘C and ⌘V to the key window through the menu bar's key equivalents. The
//! default menu winit installs has no Edit menu, so in the system's open and save panels those
//! keys did nothing: ⌘A could not select every file in a folder.
//!
//! The Edit menu can't stay in the bar: its key equivalents run before DeckCraft's window sees the
//! key, so ⌘A, ⌘C and ⌘V would stop reaching egui (select all shapes, copy and paste on the slide,
//! text editing). The panels are modal, so the Edit menu is added only for as long as one is open
//! ([`during`]) and removed as soon as it closes.

use std::cell::RefCell;

use muda::{Menu, PredefinedMenuItem, Submenu};

struct Bar {
    menu: Menu,
    edit: Submenu,
}

thread_local! {
    /// The installed menu bar, kept alive for the life of the app, and its Edit menu.
    static BAR: RefCell<Option<Bar>> = const { RefCell::new(None) };
}

/// Replace winit's default menu bar with the same application menu, and build the Edit menu
/// [`during`] adds. Call once, on the main thread, after the application has finished launching
/// (from the app creator).
pub fn install(app_name: &str) {
    match build(app_name) {
        Ok(bar) => BAR.with_borrow_mut(|b| *b = Some(bar)),
        Err(e) => log::warn!("menu bar: {e}"),
    }
}

fn build(app_name: &str) -> Result<Bar, muda::Error> {
    let app_menu = Submenu::with_items(
        app_name,
        true,
        &[
            &PredefinedMenuItem::about(Some(&format!("About {app_name}")), None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::services(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::hide(Some(&format!("Hide {app_name}"))),
            &PredefinedMenuItem::hide_others(None),
            &PredefinedMenuItem::show_all(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::quit(Some(&format!("Quit {app_name}"))),
        ],
    )?;
    let edit = Submenu::with_items(
        "Edit",
        true,
        &[&PredefinedMenuItem::cut(None), &PredefinedMenuItem::copy(None), &PredefinedMenuItem::paste(None), &PredefinedMenuItem::select_all(None)],
    )?;
    let menu = Menu::with_items(&[&app_menu])?;
    menu.init_for_nsapp();
    Ok(Bar { menu, edit })
}

/// Removes the Edit menu again when the panel closes, even if showing it panicked.
struct Shown;

impl Drop for Shown {
    fn drop(&mut self) {
        BAR.with_borrow(|b| {
            if let Some(b) = b
                && let Err(e) = b.menu.remove(&b.edit)
            {
                log::warn!("menu bar: {e}");
            }
        });
    }
}

/// Run `show_panel` (a blocking open or save panel) with the Edit menu in the menu bar.
pub fn during<T>(show_panel: impl FnOnce() -> T) -> T {
    let shown = BAR.with_borrow(|b| match b {
        Some(b) => match b.menu.append(&b.edit) {
            Ok(()) => Some(Shown),
            Err(e) => {
                log::warn!("menu bar: {e}");
                None
            }
        },
        None => None,
    });
    let out = show_panel();
    drop(shown);
    out
}
