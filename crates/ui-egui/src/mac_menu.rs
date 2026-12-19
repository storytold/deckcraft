//! The macOS menu bar (#2171), rebuilt on craft-menu: DeckCraft's menus as a [`MenuBar`] that craft lays out the
//! Mac way (app menu with About, Settings, Services, Hide and Quit; Window menu with AppKit's window list) and drives
//! natively. Each item runs a DeckCraft command; its shortcut is the one the app's keymap binds, its enabled and
//! checked state are the app's. A key equivalent goes back to egui as the key press, so the app's own key handling
//! runs as without the menu. Off macOS nothing is installed.

use craft::menu::{CommandRef, Gate, ItemRole, ItemState, LayoutOptions, Menu, MenuBar, MenuRole, NativeMenu, Node};
use craft::ui::contract::Tracked;
use craft::ui::runtime::commands::{self, FireSource};
use serde_json::{Value, json};

use crate::SlideApp;

/// The native menu bar and the model it shows.
pub struct MacMenu {
    menu: NativeMenu,
    bar: Tracked<MenuBar>,
}

/// An item running `action`: a command id, optionally followed by a space and its JSON params.
fn it(label: &str, action: &str) -> Node {
    let command = match action.split_once(' ') {
        Some((id, params)) => CommandRef::with_params(id, serde_json::from_str(params).unwrap_or_default()),
        None => CommandRef::new(action),
    };
    craft::menu::Item::new(command, label).into()
}

fn sub(label: &str, children: Vec<Node>) -> Node {
    Node::submenu(label, children)
}

fn sep() -> Node {
    Node::Separator
}

/// DeckCraft's menus, PowerPoint for Mac's order.
pub fn menu_bar() -> MenuBar {
    let role = |title: &str| match title {
        "File" => MenuRole::File,
        "Edit" => MenuRole::Edit,
        "View" => MenuRole::View,
        "Window" => MenuRole::Window,
        "Help" => MenuRole::Help,
        _ => MenuRole::Other,
    };
    let mut bar = MenuBar::new(tree().into_iter().map(|(title, children)| Menu::new(title, children).role(role(title))).collect());
    bar.tag_item(&CommandRef::new("app.about"), ItemRole::About);
    bar.tag_item(&CommandRef::new("app.preferences"), ItemRole::Settings);
    bar
}

fn tree() -> Vec<(&'static str, Vec<Node>)> {
    vec![
        (
            "File",
            vec![
                it("New Presentation", "file.new"),
                it("New from Template…", r#"app.backstage {"page":"new"}"#),
                it("Open…", "app.openDialog"),
                it("Open Recent", "app.backstage"),
                sep(),
                it("Close", "app.closePresentation"),
                it("Save", "file.save"),
                it("Save As…", "app.saveAsDialog"),
                it("Export…", "app.exportDialog"),
                sep(),
                it("Compress Pictures…", "picture.compress"),
                sep(),
                it("Page Setup…", r#"app.dialog {"id":"slideSize"}"#),
                it("Print…", "app.print"),
                sep(),
                it("Properties", r#"app.backstage {"page":"info"}"#),
            ],
        ),
        (
            "Edit",
            vec![
                it("Undo", "edit.undo"),
                // macOS redoes with ⇧⌘Z; Windows and Linux with Ctrl+Y.
                it("Redo", "edit.redo"),
                sep(),
                it("Cut", "edit.cut"),
                it("Copy", "edit.copy"),
                sep(),
                it("Paste", "edit.paste"),
                it("Paste Special…", "app.pasteSpecial"),
                it("Paste and Match Formatting", "edit.pasteText"),
                sep(),
                it("Clear", "edit.delete"),
                it("Select All", "edit.selectAll"),
                it("Duplicate", "edit.duplicate"),
                it("Delete Slide", "slide.delete"),
                sep(),
                sub(
                    "Find",
                    vec![
                        it("Find…", "app.find"),
                        it("Find and Replace…", "app.replace"),
                        it("Replace Fonts…", r#"app.dialog {"id":"replaceFonts"}"#),
                    ],
                ),
            ],
        ),
        (
            "View",
            vec![
                it("Normal", "view.normal"),
                it("Slide Sorter", "view.sorter"),
                it("Notes Page", "view.notesPage"),
                it("Outline View", "view.outline"),
                it("Reading View", "view.reading"),
                it("Presenter View", "show.presenter"),
                it("Slide Show", "show.fromStart"),
                sep(),
                sub(
                    "Master",
                    vec![it("Slide Master", "view.slideMaster"), it("Handout Master", "view.handoutMaster"), it("Notes Master", "view.notesMaster")],
                ),
                sep(),
                it("Ribbon", "view.collapseRibbon"),
                sep(),
                it("Header and Footer…", r#"app.dialog {"id":"headerFooter"}"#),
                sep(),
                it("Ruler", "view.ruler"),
                sub(
                    "Grid and Guides",
                    vec![it("Gridlines", "view.gridlines"), it("Guides", "view.guides"), sep(), it("Grid Options…", "view.gridOptions")],
                ),
                sub(
                    "Zoom",
                    vec![
                        it("Zoom…", "view.zoomDialog"),
                        it("Zoom In", "view.zoomIn"),
                        it("Zoom Out", "view.zoomOut"),
                        it("Fit to Window", "view.fit"),
                    ],
                ),
            ],
        ),
        (
            "Insert",
            vec![
                it("New Slide", "slide.new"),
                it("Duplicate Slide", "slide.duplicate"),
                sub("Slides from", vec![it("Reuse Slides…", "app.reuseSlidesDialog"), it("Outline…", r#"app.dialog {"id":"outline"}"#)]),
                sep(),
                it("Section", "section.add"),
                it("Comment", r#"app.dialog {"id":"comment"}"#),
                sep(),
                it("Text Box", "insert.textBox"),
                it("Decorative Text", "insert.wordArt"),
                it("Header and Footer…", r#"app.dialog {"id":"headerFooter"}"#),
                it("Date and Time", "insert.dateTime"),
                it("Slide Number", "insert.slideNumber"),
                sep(),
                it("Table…", r#"app.dialog {"id":"table"}"#),
                sub(
                    "Chart",
                    vec![
                        it("Column", r#"insert.chart {"type":"Column"}"#),
                        it("Bar", r#"insert.chart {"type":"Bar"}"#),
                        it("Line", r#"insert.chart {"type":"Line"}"#),
                        it("Area", r#"insert.chart {"type":"Area"}"#),
                        it("Pie", r#"insert.chart {"type":"Pie"}"#),
                        it("Treemap", r#"insert.chart {"type":"Treemap"}"#),
                        it("Sunburst", r#"insert.chart {"type":"Sunburst"}"#),
                        it("Histogram", r#"insert.chart {"type":"Histogram"}"#),
                        it("Pareto", r#"insert.chart {"type":"Pareto"}"#),
                        it("Box and Whisker", r#"insert.chart {"type":"BoxWhisker"}"#),
                        it("X Y (Scatter)", r#"insert.chart {"type":"Scatter"}"#),
                        it("Waterfall", r#"insert.chart {"type":"Waterfall"}"#),
                        it("Funnel", r#"insert.chart {"type":"Funnel"}"#),
                        it("Stock", r#"insert.chart {"type":"Stock"}"#),
                        it("Surface", r#"insert.chart {"type":"Surface"}"#),
                        it("Radar", r#"insert.chart {"type":"Radar"}"#),
                        it("Filled Map", r#"insert.chart {"type":"RegionMap"}"#),
                    ],
                ),
                sub(
                    "Diagram",
                    vec![
                        it("List", r#"insert.smartArt {"kind":"list"}"#),
                        it("Process", r#"insert.smartArt {"kind":"process"}"#),
                        it("Cycle", r#"insert.smartArt {"kind":"cycle"}"#),
                        it("Hierarchy", r#"insert.smartArt {"kind":"hierarchy"}"#),
                        it("Matrix", r#"insert.smartArt {"kind":"matrix"}"#),
                        it("Pyramid", r#"insert.smartArt {"kind":"pyramid"}"#),
                        sep(),
                        it("More Diagrams…", r#"app.dialog {"id":"smartart"}"#),
                    ],
                ),
                sep(),
                sub(
                    "Picture",
                    vec![
                        it("Picture from File…", "app.insertPictureDialog"),
                        it("Photo Album…", "insert.photoAlbum"),
                        it("Edit Photo Album…", "insert.photoAlbumEdit"),
                    ],
                ),
                sub("Audio", vec![it("Audio from File…", "app.insertAudioDialog")]),
                sub("Video", vec![it("Video from File…", "app.insertVideoDialog")]),
                it("Equation", r#"app.dialog {"id":"equation"}"#),
                it("Symbol…", r#"app.dialog {"id":"symbol"}"#),
                sub(
                    "Shape",
                    vec![
                        it("Rectangle", r#"tool.set {"kind":"shape","preset":"rect"}"#),
                        it("Rounded Rectangle", r#"tool.set {"kind":"shape","preset":"roundRect"}"#),
                        it("Triangle", r#"tool.set {"kind":"shape","preset":"triangle"}"#),
                        it("Oval", r#"tool.set {"kind":"shape","preset":"ellipse"}"#),
                        it("Line", r#"tool.set {"kind":"shape","preset":"line"}"#),
                    ],
                ),
                sep(),
                it("Icons…", "insert.icons"),
                sep(),
                sub(
                    "Zoom",
                    vec![
                        it("Summary Zoom", r#"insert.zoom {"kind":"summary"}"#),
                        it("Section Zoom", r#"insert.zoom {"kind":"section"}"#),
                        it("Slide Zoom", r#"insert.zoom {"kind":"slide"}"#),
                    ],
                ),
                sep(),
                sub(
                    "Action Buttons",
                    vec![
                        it("Back or Previous", r#"insert.actionButton {"kind":"back"}"#),
                        it("Forward or Next", r#"insert.actionButton {"kind":"forward"}"#),
                        it("Beginning", r#"insert.actionButton {"kind":"beginning"}"#),
                        it("End", r#"insert.actionButton {"kind":"end"}"#),
                        it("Home", r#"insert.actionButton {"kind":"home"}"#),
                        it("Information", r#"insert.actionButton {"kind":"information"}"#),
                        it("Return", r#"insert.actionButton {"kind":"return"}"#),
                        it("Video", r#"insert.actionButton {"kind":"movie"}"#),
                        it("Document", r#"insert.actionButton {"kind":"document"}"#),
                        it("Sound", r#"insert.actionButton {"kind":"sound"}"#),
                        it("Help", r#"insert.actionButton {"kind":"help"}"#),
                        it("Custom", r#"insert.actionButton {"kind":"custom"}"#),
                    ],
                ),
                it("Action Settings…", r#"app.dialog {"id":"action"}"#),
                sep(),
                it("Link…", r#"app.dialog {"id":"hyperlink"}"#),
            ],
        ),
        (
            "Format",
            vec![
                it("Font…", "format.fontDialog"),
                it("Paragraph…", "format.paragraphDialog"),
                sep(),
                it("Bullets and Numbering…", r#"app.dialog {"id":"bullets"}"#),
                sep(),
                it("Columns…", "format.columns"),
                sub(
                    "Alignment",
                    vec![
                        it("Align Left", "format.alignLeft"),
                        it("Center", "format.alignCenter"),
                        it("Align Right", "format.alignRight"),
                        it("Justify", "format.justify"),
                    ],
                ),
                it("Size and Position…", "shape.sizePosition"),
                it("Right-to-Left Text Direction", "format.rtl"),
                sep(),
                it("Pick Up Object Style", "format.painter"),
                it("Animation Painter", "animation.painter"),
                sep(),
                it("Replace Fonts…", r#"app.dialog {"id":"replaceFonts"}"#),
                sep(),
                it("Theme Colors…", "design.colors"),
                it("Slide Background…", r#"view.pane {"pane":"background"}"#),
                sep(),
                it("Crop", "picture.crop"),
                sep(),
                it("Format Object…", r#"view.pane {"pane":"format"}"#),
            ],
        ),
        (
            "Arrange",
            vec![
                it("Bring to Front", "arrange.bringToFront"),
                it("Send to Back", "arrange.sendToBack"),
                it("Bring Forward", "arrange.bringForward"),
                it("Send Backward", "arrange.sendBackward"),
                sep(),
                it("Group", "arrange.group"),
                it("Ungroup", "arrange.ungroup"),
                it("Regroup", "arrange.regroup"),
                sep(),
                sub(
                    "Rotate or Flip",
                    vec![
                        it("Rotate Left 90°", "arrange.rotateLeft"),
                        it("Rotate Right 90°", "arrange.rotateRight"),
                        it("Flip Horizontal", "arrange.flipHorizontal"),
                        it("Flip Vertical", "arrange.flipVertical"),
                    ],
                ),
                sub(
                    "Align or Distribute",
                    vec![
                        it("Align Left", r#"arrange.align {"edge":"left"}"#),
                        it("Align Center", r#"arrange.align {"edge":"center"}"#),
                        it("Align Right", r#"arrange.align {"edge":"right"}"#),
                        it("Align Top", r#"arrange.align {"edge":"top"}"#),
                        it("Align Middle", r#"arrange.align {"edge":"middle"}"#),
                        it("Align Bottom", r#"arrange.align {"edge":"bottom"}"#),
                        sep(),
                        it("Distribute Horizontally", r#"arrange.distribute {"dir":"horizontal"}"#),
                        it("Distribute Vertically", r#"arrange.distribute {"dir":"vertical"}"#),
                    ],
                ),
                sep(),
                it("Selection Pane…", r#"view.pane {"pane":"selection"}"#),
            ],
        ),
        (
            "Tools",
            vec![
                it("Spelling…", "review.spelling"),
                it("Thesaurus…", "review.thesaurusPane"),
                it("Set Proofing Language…", r#"app.dialog {"id":"language"}"#),
                it("AutoCorrect Options…", r#"app.dialog {"id":"autocorrect"}"#),
                sep(),
                it("Check Accessibility", r#"app.dialog {"id":"accessibility"}"#),
                sep(),
                // The Mac layout moves it to the app menu as Settings… (⌘,).
                it("Settings…", "app.preferences"),
                sep(),
            ],
        ),
        (
            "Slide Show",
            vec![
                it("Play from Start", "show.fromStart"),
                it("Play from Current Slide", "show.fromCurrent"),
                sep(),
                it("Custom Slide Show…", r#"app.dialog {"id":"customShow"}"#),
                sep(),
                it("Presenter View", "show.presenter"),
                sep(),
                it("Hide Slide", "slide.hide"),
                it("Set Up Show…", r#"app.dialog {"id":"setupShow"}"#),
            ],
        ),
        ("Window", vec![it("New Window", "view.newWindow"), it("Next Window", "window.next")]),
        ("Help", vec![it("About DeckCraft", "app.about"), it("Check for Updates…", "app.checkUpdates"), it("Command Palette", "app.palette")]),
    ]
}

/// Which command's own check dims a dialog or pane entry.
const GATES: &[(&str, &str)] = &[
    ("comment", "comment.add"),
    ("hyperlink", "insert.hyperlink"),
    ("action", "shape.action"),
    ("symbol", "insert.symbol"),
    ("equation", "insert.textBox"),
    ("table", "insert.table"),
    ("headerFooter", "design.headerFooter"),
    ("replaceFonts", "font.replace"),
    ("customShow", "show.customShow"),
    ("setupShow", "show.setup"),
    ("language", "format.language"),
    ("accessibility", "review.accessibility"),
    ("bullets", "format.bullets"),
    ("autocorrect", "text.autocorrect"),
    ("outline", "slide.fromOutline"),
    ("smartart", "insert.smartArt"),
    ("format", "shape.sizePosition"),
];

/// UI commands that work with no presentation open.
const DOCLESS: &[&str] = &["app.openDialog", "app.about", "app.checkUpdates", "app.palette", "app.preferences", "app.home", "file.new"];

/// Whether a menu item can run now; the menu dims it otherwise.
pub(crate) fn enabled(app: &SlideApp, command: &CommandRef) -> bool {
    let (id, p) = (command.id.as_str(), &command.params);
    if app.palette_open || app.show.is_some() {
        return false;
    }
    let gate = p.get("id").or_else(|| p.get("pane")).and_then(Value::as_str).and_then(|g| GATES.iter().find(|x| x.0 == g)).map(|x| x.1);
    let id = gate.unwrap_or(id);
    if id == "app.backstage" {
        let page = p.get("page").and_then(Value::as_str).unwrap_or("home");
        return crate::backstage::Page::parse(page).is_some_and(|pg| !pg.needs_doc() || app.session.active().is_some());
    }
    match deckcraft_engine::find_command(id) {
        // The File view hides the presentation: nothing edits it from there, as with the keys.
        Some(c) => !(c.undoable && app.backstage_open()) && (c.enabled)(&app.session).is_ok(),
        None => crate::app::catalog::is_ui_command(id) && (DOCLESS.contains(&id) || app.session.active().is_some()),
    }
}

/// The check mark of a view item: `None` for items without one.
pub(crate) fn checked(app: &SlideApp, command: &CommandRef) -> Option<bool> {
    use crate::state::ViewMode;
    let doc = app.session.active().is_some();
    Some(match command.id.as_str() {
        "view.normal" => doc && app.ui.view == ViewMode::Normal,
        "view.sorter" => doc && app.ui.view == ViewMode::Sorter,
        "view.notesPage" => doc && app.ui.view == ViewMode::NotesPage,
        "view.outline" => doc && app.ui.view == ViewMode::Outline,
        "view.reading" => doc && app.ui.view == ViewMode::Reading,
        "view.ruler" => app.ui.ruler,
        "view.gridlines" => app.ui.gridlines,
        "view.guides" => app.ui.guides,
        "view.collapseRibbon" => !app.ui.ribbon_collapsed,
        "show.presenter" => app.ui.presenter_view,
        _ => return None,
    })
}

impl MacMenu {
    /// Installs the menu bar, once, on the main thread, in eframe's creator closure. `None` off macOS, and where
    /// AppKit refused it (the app goes on without a menu bar, as before).
    pub fn install(ctx: &egui::Context) -> Option<MacMenu> {
        let bar = menu_bar();
        let menu = craft::menu::mac::install(ctx, &craft::menu::mac_layout(&bar, &LayoutOptions::new("DeckCraft")).bar)?;
        Some(MacMenu { menu, bar: Tracked::new(bar) })
    }

    /// Each frame: bring the menu's clicks and key equivalents in, run the clicks, and show the app's state.
    pub fn pass(&mut self, app: &mut SlideApp, ctx: &egui::Context) {
        self.menu.poll(ctx);
        self.menu.set_gate(Gate::default().modal(crate::dialogs::modal_open(ctx)).text_editing(ctx.egui_wants_keyboard_input()));
        for command in self.menu.take_clicks(ctx) {
            run(app, ctx, command);
        }
        if let Some(keymap) = commands::keymap(ctx) {
            craft::menu::apply_keymap(&mut self.bar, &keymap);
        }
        craft::menu::apply_state(&mut self.bar, |command| ItemState::default().enabled(enabled(app, command)).checked(checked(app, command)));
        let bar = &self.bar;
        for clash in self.menu.sync_with(bar, || craft::menu::mac_layout(bar, &LayoutOptions::new("DeckCraft"))) {
            log::info!("menu: {} is {} on macOS and {} in DeckCraft; {}", clash.shortcut, clash.system, clash.command, clash.resolution);
        }
    }
}

/// A chosen item runs as a command fired from the menu, as the palette's are, so it takes the same path as a key;
/// one the command board doesn't know runs directly.
fn run(app: &mut SlideApp, ctx: &egui::Context, command: CommandRef) {
    if commands::fire(ctx, command.clone(), FireSource::Menu) {
        ctx.request_repaint();
        return;
    }
    let params = if command.params.is_null() { json!({}) } else { command.params.clone() };
    if let Err(error) = app.run(&command.id, params) {
        app.set_status(error);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every item runs a command DeckCraft knows: an engine command or a UI command.
    #[test]
    fn every_item_runs_a_known_command() {
        for item in menu_bar().items() {
            let id = item.command.id.as_str();
            assert!(deckcraft_engine::find_command(id).is_some() || crate::app::catalog::is_ui_command(id), "{id}");
        }
    }

    #[test]
    fn about_and_settings_go_to_the_app_menu() {
        let laid = craft::menu::mac_layout(&menu_bar(), &LayoutOptions::new("DeckCraft")).bar;
        let app = laid.menu(MenuRole::App).expect("an app menu");
        let ids: Vec<String> =
            app.children.iter().filter_map(|n| if let Node::Item(i) = n { Some(i.command.id.to_string()) } else { None }).collect();
        assert!(ids.iter().any(|id| id == "app.about"), "{ids:?}");
        assert!(ids.iter().any(|id| id == "app.preferences"), "{ids:?}");
    }
}
