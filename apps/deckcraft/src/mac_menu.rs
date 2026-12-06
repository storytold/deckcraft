//! The macOS app menu: craft-menu's minimal one (About, Services, Hide, Hide Others, Show All,
//! Quit) in DeckCraft's interface language, in place of winit's default, whose items are
//! English and whose Quit ends the process without asking about unsaved work.
//!
//! The menu takes the language the `language` setting has at startup: craft-menu installs it once
//! and has no way to relabel it, so a switch in Preferences reaches the app menu at the next start.

use craft::menu::LayoutOptions;
use craft::menu::mac::install_app_menu_with;
use deckcraft_ui_egui::i18n::{self, Lang};

/// Replace winit's app menu with craft-menu's, labelled in `lang`. Call it once, from the eframe
/// creator. On error winit's menu stays: the app still runs, in English, and ⌘Q quits without asking.
pub fn install(ctx: &egui::Context, lang: Lang) {
    let label = |english: &'static str| i18n::mac_app_menu_label(lang, english);
    if let Err(error) = install_app_menu_with(ctx, &options(&label)) {
        log::warn!("could not install the app menu: {error}");
    }
}

fn options<'a>(label: &'a dyn Fn(&'static str) -> String) -> LayoutOptions<'a> {
    LayoutOptions::new(deckcraft_ui_egui::os_window::name_for(deckcraft_ui_egui::os_window::identity())).label(label)
}

#[cfg(test)]
mod tests {
    use craft::menu::mac::app_menu;

    use super::*;

    /// English titles name the app, and German ones come from the catalogs where craft-i18n has
    /// them (About through the `About DeckCraft` row). Skipped without embedded catalogs.
    #[test]
    fn app_menu_titles_follow_the_language() {
        let titles = |lang: Lang| {
            let label = |english: &'static str| i18n::mac_app_menu_label(lang, english);
            app_menu(&options(&label))
        };
        let en = titles(Lang::EN);
        let name = en.title.clone();
        assert!(name.starts_with("DeckCraft"), "{name}");
        assert_eq!(en.about, format!("About {name}"));
        assert_eq!(en.hide, format!("Hide {name}"));
        assert_eq!(en.quit, format!("Quit {name}"));
        let Some(de) = Lang::from_code("de") else {
            eprintln!("skipped: built without craft-i18n (CRAFT_I18N_DIR); the interface is English only");
            return;
        };
        let german = titles(de);
        assert_eq!(german.title, name);
        assert_eq!(german.about, i18n::tr(de, "About DeckCraft"));
        assert_ne!(german.about, en.about);
        assert_eq!(german.services, i18n::tr(de, "Services"));
        assert_eq!(german.hide_others, i18n::tr(de, "Hide Others"));
        assert_eq!(german.show_all, i18n::tr(de, "Show All"));
    }
}
