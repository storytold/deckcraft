# Where things moved in #1433

[#1433](https://github.com/storytold/deckcraft/pull/1433) (merge `ee875abf`) split the largest
source files into modules. Nothing changed in behaviour, but a branch that edits an old file now
conflicts with it. This note says which new modules received each old file's code, so you can place
your hunks by hand if a reviewer or maintainer asks you to merge `main`. Paths are relative to `crates/` unless noted; each
old file stays as the parent module and keeps its re-exports, so import paths are unchanged.

To find the exact new home of one function: `git grep -n 'fn name' origin/main -- crates` (or
`git log -S'fn name' --oneline origin/main -- crates`).

## Plain renames (content unchanged)

| Old | New |
|---|---|
| `engine/src/cmd/mod.rs` | `engine/src/cmd.rs` |
| `opus/src/celt/mod.rs`, `opus/src/silk/mod.rs` | Moved to Craft Libs at [celt](https://github.com/storytold/craft-libs/blob/c7f3ca30aba60683533097983e3a3a18eace6348/crates/audio/src/opus/decode/celt/mod.rs), [silk](https://github.com/storytold/craft-libs/blob/c7f3ca30aba60683533097983e3a3a18eace6348/crates/audio/src/opus/decode/silk/mod.rs) |
| `pptx/src/read/mod.rs`, `pptx/src/write/mod.rs` | Moved to Craft Libs at [read](https://github.com/storytold/craft-libs/blob/c7f3ca30aba60683533097983e3a3a18eace6348/crates/pptx/src/read.rs), [write](https://github.com/storytold/craft-libs/blob/c7f3ca30aba60683533097983e3a3a18eace6348/crates/pptx/src/write.rs) |
| `ui-egui/src/selpane.rs` | `ui-egui/src/panels/selpane.rs` |
| `ui-egui/src/backstage_tests.rs` | `ui-egui/src/backstage/tests.rs` |
| `ui-egui/src/selpane_tests.rs`, `ui-egui/src/sorter_tests.rs` | `ui-egui/src/panels/selpane/ui_tests.rs`, `ui-egui/src/sorter/ui_tests.rs` |

`ui-egui/src` files moved into a folder: `guides_tests`, `preview`, `ruler_tests`, `squiggles` →
`canvas/`; `columns_dialog_tests`, `credits`, `font_dialog_tests`, `paragraph_dialog_tests`,
`photo_album_tests`, `preferences_tests`, `size_position_tests`, `spelling_tests`,
`theme_colors_tests`, `theme_fonts_tests`, `updates_ui` → `dialogs/`; `animtimeline`,
`background_tests`, `fillui`, `notes`, `pattern_fill_tests`, `smartart_tests`, `thesaurus_tests`,
`thumbs` → `panels/`; `align_tests`, `drawtable_tests`, `inktoshape_tests`, `master_layout_tests`, `qat` → `ribbon/`. The old `ribbon/{effects_tests,icons_popup_tests}.rs` files were retired. For current navigation, see `ribbon/design.rs` and `engine/src/cmd/design/browse_theme_tests.rs` for effects, `ribbon/insert.rs` for the icon popup and `ribbon/popup_tests.rs` for general popup tests. The old test functions have no direct current counterparts.

## Split files (old file → current source routes)

Paths starting with `crates/` or `apps/` are relative to the repository root. Paths starting with a
crate name are relative to `crates/`. Paths starting with `src/` are
relative to that crate's root. Short paths are relative to the old file's containing
directory unless noted. Some rows identify reworked code or pinned Craft Libs destinations.
Several rows move only the tests.

| Old file | Current source routes |
|---|---|
| `apps/deckcraft/src/control_server.rs`, `apps/deckcraft/src/control_server/tests.rs` | The app wires and calls Craft Libs' `listen_with` from `apps/deckcraft/src/main.rs`. The server is in [Craft Libs](https://github.com/storytold/craft-libs/blob/c7f3ca30aba60683533097983e3a3a18eace6348/crates/automation/src/server.rs); app command dispatch is in `ui-egui/src/control.rs`. The server tests are in Craft Libs [server_tests.rs](https://github.com/storytold/craft-libs/blob/c7f3ca30aba60683533097983e3a3a18eace6348/crates/automation/src/server_tests.rs). |
| `engine/src/cmd/design.rs` | `design/{colors, master_view, slide_background, slide_setup, browse_theme_tests, tests}.rs` |
| `engine/src/cmd/format.rs` | `format/{font, paragraph, painter, ruler, text_effects}.rs` |
| `engine/src/cmd/insert.rs` | `insert/{album, chart, links, picture, text_fields, icon_and_picture_tests}.rs` |
| `engine/src/cmd/shape.rs` | `shape/{appearance, freeform, picture, size}.rs` |
| `engine/src/cmd/smartart.rs` | `smartart/{diagrams, edit, layout, nodes, paint}.rs` |
| `engine/src/cmd/text.rs` | `text/{autocorrect, caret, editing, formatting, ime, layout}.rs` |
| `engine/src/tools.rs` | `tools/{click, drag, geometry, hit, pointer}.rs` |
| `fonts/src/lib.rs`, `format/src/lib.rs` | `src/tests.rs` (their tests) |
| `geom/src/preset.rs` and `preset/{build,builder,catalog,shapes,tests}.rs` | `geom/src/lib.rs` re-exports [Craft Libs preset](https://github.com/storytold/craft-libs/blob/c7f3ca30aba60683533097983e3a3a18eace6348/crates/drawingml/src/preset.rs), with its implementation and tests in [preset/](https://github.com/storytold/craft-libs/tree/c7f3ca30aba60683533097983e3a3a18eace6348/crates/drawingml/src/preset). |
| `media/src/player.rs` | `player/tests.rs` |
| `render/src/lib.rs` | `src/{geometry, opts, raster, renderer, slide, stroke, text_draw}.rs` |
| `text/src/lib.rs`, `text/src/autonum.rs` | Local modules include `src/{breaking, layout, run, shape, style, symbol}.rs`. Numbering is re-exported from [Craft Libs lists](https://github.com/storytold/craft-libs/blob/c7f3ca30aba60683533097983e3a3a18eace6348/crates/text/src/lists.rs). |
| `ui-egui/src/lib.rs`, `ui-egui/src/clock.rs`, `ui-egui/src/ime_hooks.rs`, `ui-egui/src/app/ime.rs` | The `SlideApp` implementation is in `crates/ui-egui/src/app.rs` and `crates/ui-egui/src/app/{clipboard,commands,control,files,frame,input,keys,playback}.rs`. Local state, services and tests remain in `crates/ui-egui/src/{state,services,tests}.rs`. Clock support is in [Craft Libs platform clock](https://github.com/storytold/craft-libs/blob/c7f3ca30aba60683533097983e3a3a18eace6348/crates/platform/src/clock.rs). IME was reworked across `crates/ui-egui/src/canvas/text_host.rs`, `crates/ui-egui/src/app/keys.rs`, `crates/engine/src/cmd/text/ime.rs` and [Craft Libs UI runtime](https://github.com/storytold/craft-libs/tree/c7f3ca30aba60683533097983e3a3a18eace6348/crates/ui-contract/src/runtime). |
| `ui-egui/src/panes.rs` (deleted) | `panels.rs` and `panels/{animation, background, comments, designer, format_shape, smartart, thesaurus}.rs` (format-shape pane → `format_shape.rs`, slide background → `background.rs`, animation pane → `animation.rs`, comments and revisions → `comments.rs`) |
| `ui-egui/src/backstage.rs` | `backstage/{files, info, print}.rs` |
| `ui-egui/src/canvas.rs` and `ui-egui/src/canvas/{ime,input,overlays,scroll}.rs` | Canvas coordination is in `crates/ui-egui/src/canvas.rs`. See `crates/ui-egui/src/canvas/{context_menu,guides,media,rulers,tests}.rs` for surviving modules and `crates/ui-egui/src/canvas/{tool,handles,picture,text_host}.rs` for tool input, handles, pictures and text hosting. The old files were reworked across these app modules and the shared Canvas implementation. |
| `ui-egui/src/capture.rs`, `ui-egui/src/capture/tests.rs` | `ui-egui/src/control.rs` handles `ui.screenshot` and its app controls/tests. Screenshot support is in [Craft Libs automation screenshot](https://github.com/storytold/craft-libs/blob/c7f3ca30aba60683533097983e3a3a18eace6348/crates/automation/src/screenshot.rs). |
| `ui-egui/src/dialogs.rs`, `ui-egui/src/dialogs/body.rs` | `crates/ui-egui/src/dialogs.rs` routes dialogs. Look in `crates/ui-egui/src/dialogs/{choice_forms,insert_forms}.rs` for hosted forms and in `crates/ui-egui/src/dialogs/{about,alt_text,columns,date_time,equation,export,find,font,grid_options,hyperlink,language,paragraph,photo_album,preferences,size_position,slide_size,tabs,theme_colors,theme_fonts,trim,zoom,tests}.rs` for individual dialogs and tests. The former shared body was reworked. |
| `ui-egui/src/icons.rs` | `icons/{draw, geometry}.rs` |
| `ui-egui/src/ribbon.rs` | `ribbon/{animations, arrange, chart, design, draw, galleries, home, insert, masters, picture_format, playback, review, shape_format, slide_show, smartart, table, title_bar, transitions, view}.rs`; one file per ribbon tab, plus `galleries.rs` for the shared gallery popups |
| `ui-egui/src/show.rs`, `ui-egui/src/show/keys.rs` | `crates/ui-egui/src/show/commands.rs` handles command and key dispatch, `crates/ui-egui/src/show/ui.rs` integrates controls, and `crates/ui-egui/src/show/tests.rs` contains show tests. Other show modules include `crates/ui-egui/src/show/{media,presenter,render,zoom}.rs`. |

Also touched: `engine/src/file_access.rs` (16 lines), `docs/file-format-parity.md`, `docs/gaps.md`
and `packaging/common.sh` (one line each, path references).

## Carrying a branch forward

1. Merge `main` into your PR only when a reviewer or maintainer asks. A conflict alone is not a reason to merge. Follow the project guidance; when asked to merge, use `git merge origin/main` (never rebase) and let git list the conflicting old files.
2. For each conflicting hunk whose code moved to a listed module, apply the hunk there by hand.
   Resolve hunks for code that remains in the old file there, and preserve that code.
   `ui-egui/src/panes.rs` is deleted: do not restore it, move its hunks into `panels.rs` or the
   listed `panels/` modules (the crate exposes `panels` and aliases it as `panes`).
3. Run `cargo xtask ci`.
