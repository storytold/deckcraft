# Localization parity with PowerPoint

> **Last reviewed:** 2026-10-14 · **Last updated:** 2026-12-06 · **Change:** minor (Spanish interface, #2607; previous: minor, status bar messages follow the interface language, #2110; previous: minor, labels built from a number or a name and dialog choice lists go through the catalogs, #2014; previous: minor, French interface, #1492; previous: minor, placeholder prompts on slides follow the interface language, #2107; previous: minor, accessible names, field labels and the catalog check follow up #1488, #2142; previous: major, interface catalogs from craft-i18n, language setting, German; previous: minor, Review › Language offers Serbian in Cyrillic and Latin, each with its own dictionary; previous: minor, opt-in native LXGW WenKai Lite fallback and interface CJK tests; local implementation only, managed validation pending; previous: minor, Japanese interface, second step: the dialog bodies and messages, the Format/selection panes and the File tab's page contents are drawn in Japanese too, 879 of ~1,050 strings, 84%; some tooltips and help text still English; previous: minor, Japanese interface, first step: a per-language TSV catalog, system-language following and the Interface language setting; the menus, ribbon, status bar, command labels and the Preferences dialog are drawn in Japanese, other dialog bodies still English; previous: minor, IME composition underlined in table cells; previous: minor, IME composition and CJK interface text, #101; previous: major, created) · **Target:** Microsoft PowerPoint for Mac 16.113 (Microsoft 365)

DeckCraft's interface is shown in English, German, French or Spanish. Strings stay English literals in the code and
are looked up in the shared [craft-i18n](https://github.com/storytold/craft-i18n) catalogs when the
UI is drawn (`tl!`, `crates/ui-egui/src/i18n.rs`); `build.rs` embeds them from the checkout in
`CRAFT_I18N_DIR` as it is (`craft-i18n.rev` names the commit to use; no workflow here sets
`CRAFT_I18N_DIR`, so a build has to point at a checkout at that commit itself; the optional macOS nightly job
checks out craft-i18n at its default branch but does not set it either), and a build without it is English only. The interface follows the
system language (#15), or Preferences › Interface language and `app.language` (`auto`, `en`,
`de`, `fr`, `es`). A catalog craft-i18n has for a language DeckCraft doesn't offer yet is embedded but
not shown. Command ids, engine labels returned to scripts, the control channel, the CLI and MCP stay
English. The placeholder prompts on slides (`Click to add title`) are drawn in the interface
language too where the catalog has them: the renderer takes the UI's lookup
(`RenderOpts::prompt`, #2107); the wiring covers every generated prompt, and a prompt without a row
in the catalog shows English. Labels built from a number or a name (`Slide {n} of {total}`, `{n} Columns`) are looked up with their
placeholders before the value goes in, and counts take the language's plural form. The status bar looks its message up as it draws it (#2110): the UI's own messages and the engine's fixed ones follow the interface
language, and switch with it while they show. A message built from a template (`Saved {name}`, `Inserted {n} slides`,
`Couldn't save {name}: {error}`) is kept as the template and filled in as it is drawn; the control channel and scripts read
its English text. Still English:
engine messages with variable parts (they need `@msg` template matching, which the `craft-i18n` crate doesn't have yet), the native macOS menu bar and some choice lists outside dialogs (ribbon menus, panes, the File tab's Print page). Other requests: #30 and PR #34
(Ukrainian) and the language PRs listed in storytold/craft-i18n#48, whose catalogs can now land
in craft-i18n; each language is offered only once a DeckCraft change adds its code to `LANGUAGES`
(see below). Dimension score: **~21% ready** (estimated: English complete, German, French and
Spanish mostly, slide-text script
support partly there), **40–71 h** to parity (the sum of the twelve rows below) plus native-speaker review.

## How the numbers are measured

- **UI strings:** ~1,050 user-visible string literals (measured 2026-10-10: distinct
  capitalized literals in `crates/ui-egui/src`, `crates/engine/src/cmd` and `crates/model/src`,
  including the 226 command labels). A catalog will refine the count; until then percentages are
  against this figure.
- **Script support** is about slide text (what users type and import), separately from the UI:
  bidi and shaping live in `crates/text` (UAX #9, HarfRust, UAX #14 line breaking).
- **PowerPoint's languages:** `Contents/Resources/*.lproj` in PowerPoint 16.113.4: ar, cs, da, de,
  el, en, en_GB, es, es_MX, fi, fr, fr_CA, he, hu, id, it, ja, ko, nl, no, pl, pt (Brazil), pt_PT,
  ru, sk, sv, th, tr, zh_CN, zh_TW (26 languages). PowerPoint for **Mac** has no Hindi or Vietnamese
  UI; PowerPoint for Windows has both.

## The twelve key languages

| Language | Code | UI strings translated | Dialogs / tooltips / help | Script support (slide text) | Native review | Status | PowerPoint for Mac UI | Hours to full |
|---|---|---|---|---|---|---|---|---|
| English | en | ~1,050 / ~1,050 (100%) | yes / yes / no help | full | yes | **full** | yes | 0 |
| Simplified Chinese (Mandarin) | zh-Hans | 0 (0%) | no | native candidate optionally embeds LXGW WenKai Lite via craft-fonts, with existing per-character fallback; other builds use system CJK fonts (Noto CJK remains excluded); UAX #14 breaking; IME composition (#101); no true vertical layout | no | none | yes | 6–10 (incl. IME) |
| Spanish | es | ~660 DeckCraft rows plus shared ones, AI-translated; a native speaker reviewed the DeckCraft rows, not the shared ones | partly / yes / no help | full (Latin) | DeckCraft rows yes | **partial** | yes (es, es-MX) | 1–3 |
| Hindi | hi | 0 (0%) | no | Devanagari shaping through HarfRust, untested; no bundled Devanagari font | no | none | **no** (Windows only) | 4–7 |
| Arabic | ar | 0 (0%) | no | bidi, contextual shaping, kashida justification, RTL bullets and caret (#4); **UI not mirrored**; browser export shows boxes (#81) | no | none | yes | 10–16 (incl. UI mirroring) |
| French | fr | ~650 DeckCraft rows plus shared ones, AI-assisted and not yet native-reviewed | partly / yes / no help | full (Latin) | no | **partial** | yes (fr, fr-CA) | 1–3 |
| Portuguese | pt | 0 (0%) | no | full (Latin) | no | none | yes (pt-BR, pt-PT) | 3–5 |
| Indonesian | id | 0 (0%) | no | full (Latin) | no | none | yes | 3–5 |
| Japanese | ja | 0 (0%); the #1125 catalog (879 entries, 84%: menus, ribbon, status bar, command labels, Preferences and most dialog bodies and messages) moves to craft-i18n | no | renders with system or craft-fonts Japanese faces; IME composition (#101); vertical text is rotated, not laid out vertically | no | none | yes | 4–7 |
| German | de | ~840 rows (654 DeckCraft, 185 shared): ribbon, menus, palette, status bar, File tab, dialogs, panes | partly / yes / no help | full (Latin) | no | **partial** | yes | 1–3 |
| Korean | ko | 0 (0%) | no | system Hangul fonts, in the interface too; IME composition (#101) | no | none | yes | 4–7 |
| Vietnamese | vi | 0 (0%) | no | stacked diacritics through HarfRust | no | none | **no** (Windows only) | 3–5 |

Other languages shipped: **German**, **French** (`fr`, ~650 DeckCraft rows in craft-i18n plus the shared ones) and **Spanish** (`es`, ~660 DeckCraft rows, native-reviewed; the shared rows are not); Ukrainian is in review as PR #34; the second Japanese catalog is in review as #1125). PowerPoint for Mac ships 16 more
than the twelve above: Czech, Danish, Greek, Finnish, Hebrew, Hungarian, Italian, Dutch, Norwegian,
Polish, Russian, Slovak, Swedish, Thai, Turkish and Traditional Chinese.

Per-language hours assume the infrastructure exists, which it now does: the craft-i18n runtime
(lookup, fallback, plurals, locale matching), a language setting that follows the system (#15) and a
test that the embedded catalogs parse cleanly. Adding a language is a `locales/<code>/deckcraft.tsv`
in craft-i18n plus its code in `LANGUAGES`. Still to do once: an app-side report of source texts
without a translation (craft-i18n `docs/integration.md`). IME composition landed with #101 (slide text, table cells, notes and text fields;
one undo step per composition, underlined in place); the hours that included it are kept until
the next re-measure.

## Proofing languages

PowerPoint checks spelling in dozens of languages and lets each run carry a proofing language.
DeckCraft keeps `a:rPr/@lang` on round trip and checks each run in its own language against the
Hunspell dictionaries installed on the system (`crates/engine/src/spell.rs`), falling back to a
built-in list of common English misspellings when there is none (`review.spelling`); see
[gaps.md](gaps.md#proofing-spelling-thesaurus-autocorrect).
Review › Language sets the proofing language of the selected text or, with *Whole presentation*,
of every text in the file and the default for new text (`format.languageAll`). Each run is shaped
in its language, so fonts draw their forms for it (OpenType `locl`: the Serbian б, г, д, п, т).
Serbian is offered in both scripts (`sr-Cyrl-RS`, `sr-Latn-RS`). The run's language tag picks the
dictionary, and only one in the script the tag names: LibreOffice's `sr` and `sr-Latn`, Hunspell's
`sr_RS` and `sr_Latn_RS`, Fedora's `sr_RS@latin`, and the Serbo-Croatian `sh_RS`/`sh_YU` for Latin.
A dictionary of the other script would flag every word, so it is never used.

## Revision history

| Date | Change | Summary |
|---|---|---|
| 2026-12-06 | minor | Spanish interface (`es`, #2607, #1086): ~660 DeckCraft rows in craft-i18n, native-reviewed, plus the shared ones, which no native speaker has reviewed; one catalog for Spain and Latin America |
| 2026-11-15 | minor | Follow-ups to #1488 (#2142): self-named ribbon buttons and other accessible names are translated, long field labels wrap instead of being cut off, and the catalog check covers only the offered languages |
| 2026-11-13 | minor | Status bar messages follow the interface language (#2110), also a failed save's; engine messages with variable parts stay English |
| 2026-11-13 | minor | French interface (`fr`, #1492): ~650 DeckCraft rows in craft-i18n plus the shared ones; catalogs craft-i18n has for languages not yet offered are embedded but not shown |
| 2026-11-13 | minor | Placeholder prompts on slides follow the interface language (#2107); score unchanged until the catalogs have the rows |
| 2026-11-10 | minor | Labels built with `format!` and dialog choice lists go through the catalogs (#2014); score unchanged |
| 2026-10-31 | minor | Review › Language offers Serbian (Cyrillic and Latin); each run's language tag picks a dictionary in the script it names |
| 2026-10-28 | major | Interface catalogs from craft-i18n, system language and Preferences › Interface language (#15); German partial (~840 rows) |
| 2026-10-24 | minor | Local 0.37 candidate adds an opt-in native LXGW WenKai Lite glyph fallback and CJK interface-test coverage. This records local implementation only: managed tests, formatting, clippy, wasm-size and native GUI qualification remain pending. Browser font budget and uniform Chinese typography are unchanged. |
| 2026-10-22 | minor | Japanese interface, second step: 325 more catalog entries (879 of ~1,050, 84%) for the dialog bodies, their field labels and messages, the Format/selection panes, the File tab's page contents and the About window; the strings drawn by the shared field, check and choice helpers and by the backstage text helpers are translated too, and a catalog test pins the dialog coverage. Some tooltips and help text remain English |
| 2026-10-21 | minor | Review › Language can set the proofing language of the whole presentation |
| 2026-10-21 | major | Japanese interface, first step: the TSV catalog system ported from the sibling apps, system-language following, the Interface language setting (auto \| English \| 日本語) in Preferences, and 554 Japanese strings covering the menus, ribbon, status bar, command labels, command palette and the Preferences dialog; other dialog bodies still English |
| 2026-10-14 | minor | IME composition in a table cell is underlined in place; the candidate window sits on that cell's caret |
| 2026-10-12 | minor | IME composition for Chinese, Japanese and Korean, and interface text in any installed script (#101) |
| 2026-10-10 | major | Created: twelve-language table, ~1,050 UI strings measured, PowerPoint for Mac's 26 languages from its bundle |
