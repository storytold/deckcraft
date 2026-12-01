# Traditional Chinese (Taiwan) interface

> **Last updated:** 2026-12-01 · **Change:** minor (rebuilt on the framework catalogs: 773 labels in `crates/ui-egui/i18n/zh-hant/deckcraft.tsv`, `app.language` and Preferences › General › Interface language; replaces the 87-key shell table of 2026-11-04)

DeckCraft's interface can be shown in Traditional Chinese as used in Taiwan. This page records how
the language reaches the screen, what is translated, the vocabulary and the fonts.

## How it works

- **Catalogs.** `crates/ui-egui/build.rs` runs `craft-i18n-build` (`Catalogs::new("deckcraft")
  .app_dir("i18n")`), which embeds `crates/ui-egui/i18n/<locale>/deckcraft.tsv` and, with
  `CRAFT_I18N_DIR` set to a storytold/craft-i18n checkout, the suite's shared `common.tsv` and
  framework words. `crate::i18n` builds the `I18n` once and the desktop host carries it.
- **The language.** `UiState::language` keeps `auto` or a language code. `auto` follows the system
  through craft-i18n's region rules: zh-TW, zh-HK, zh-MO and any zh-Hant tag select Traditional
  Chinese; zh-CN, zh-SG and zh-Hans stay English. `app.language {lang}` (the framework's
  `LANGUAGE_COMMAND`) and Preferences › General › Interface language set it; any tag of an offered
  language is accepted and stored in its canonical form (`zh-TW` → `zh-hant`).
- **What follows the language.** Labels given as `Word` in the framework components: ribbon tabs
  (in the `tab` context, so the Home tab and the File › Home page can differ), ribbon groups,
  buttons, menus and tooltips, the Quick Access Toolbar, Backstage, dialogs, Preferences and the
  status bar's words. Command labels (menus, the command palette, the Quick Access Toolbar
  customizer) are translated when the command catalog is built, and rebuilt on a language change.
- **Still English.** Status messages and errors, panels drawn from plain strings, command ids and
  parameters, menu paths in automation, file-type filter names and presentation content. The web
  build offers English only.

## Catalog

`crates/ui-egui/i18n/zh-hant/deckcraft.tsv`, in craft-i18n's format (`context<TAB>English<TAB>
translation`, its clean-room header). 773 rows plus `language.name`:

- 595 DeckCraft strings that craft-i18n's `common.tsv` doesn't have;
- 167 rows repeated from `common.tsv`, so a build without `CRAFT_I18N_DIR` (local builds and CI
  today) still shows OK, Cancel, File, Save and the other shared words in Chinese. When the catalog
  moves to craft-i18n as `locales/zh-hant/deckcraft.tsv`, these rows go: craft-i18n rejects an app
  row identical to `common.tsv`;
- 11 deliberate differences from `common.tsv`, where a presentation app needs another word.

Not translated: rows that are only a placeholder or a symbol (`{word}`, `★ {kind}`, `A-`, `A+`).

## Vocabulary

Taiwan terms throughout, never mainland ones (信息, 默認, 鏈接, 文檔, 視頻, 菜單, 屏幕, 幻燈片,
演示文稿, 單元格 and the like). Terms follow the existing craft-i18n zh-hant catalogs (WordCraft,
PdfCraft, PhotoCraft, VectorCraft, StencilCraft) so the suite reads alike, and the plain meaning of
the English otherwise.

| English | 繁體中文 | Note |
|---|---|---|
| Slide | 投影片 | |
| Presentation | 簡報 | |
| Notes (speaker notes) | 備註 | |
| Handout | 講義 | |
| Master | 母片 | Slide Master 投影片母片 |
| Layout | 版面配置 | |
| Placeholder | 預留位置 | |
| Section | 章節 | |
| Theme | 佈景主題 | |
| Transition | 轉場 | |
| Shape | 圖案 | overrides common.tsv's 形狀 |
| Diagram | 圖解 | |
| Video / Audio | 影片 / 音訊 | Video overrides common.tsv's 視訊 |
| Font Size | 字型大小 | overrides common.tsv's 字體大小, to match 字型 |
| Normal (view) | 標準 | overrides common.tsv's 正常 |
| Outline (view, text) | 大綱 | overrides common.tsv's 外框; Shape Outline stays 圖案外框 |
| Cell Size | 儲存格大小 | overrides common.tsv's 單元大小 |
| Type | 類型 | overrides common.tsv's 型別 (a programming term) |
| Row / Column | 列 / 欄 | |
| Gridlines / Guides / Snap | 格線 / 參考線 / 貼齊 | |
| Presenter View | 簡報者檢視畫面 | |
| Ribbon | 功能區 | |
| Home tab | 常用 | `tab` context; File › Home stays 首頁 |
| Recover (files) | 回復 | Undo is 復原 |
| Trigger (animation) | 觸發條件 | |

Brand names, file formats and abbreviations stay in English (PowerPoint, PPTX, PDF).

**Clean room.** AGENTS.md rule 23 and craft-i18n's catalog header forbid consulting or copying
another product's localisation, string tables or translated UI, so no Microsoft product strings or
terminology database was used. Where a word could match one, the choice comes from the suite's
existing catalogs or the plain meaning (備註 for speaker notes, for example). A native speaker
should review the catalog before release.

## Fonts

craft-fonts carries no Traditional Chinese face (BIZ UDPGothic draws Japanese forms, LXGW WenKai
Lite Simplified). On the desktop the interface stack borrows installed fonts on demand
(`UiFonts::on_demand(SystemCandidates)`), with the UI language's regional Han faces first. Which
installed faces are candidates and in what order is decided by the framework's loader (fontconfig
on Linux, the font directories and PingFang on macOS and Windows), in craft-libs, not DeckCraft. Tests and the web
build draw with the embedded faces only; the web build therefore offers English only.

## Tests

`crates/ui-egui/src/i18n_tests.rs`: the embedded catalogs parse with no rejected row; `app.language`
switches the ribbon tabs, status bar and command labels and back, and keeps the choice; an
unavailable language is refused; Preferences shows the Interface language row in the language
shown.
