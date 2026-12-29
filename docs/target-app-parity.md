# DeckCraft vs Microsoft PowerPoint: parity assessment

> **Last reviewed:** 2026-12-26 · **Last updated:** 2026-12-29 · **Change:** trivial (the Reuse Slides picker shows each slide's picture; parity estimates unchanged; previous: trivial (synced remaining effort to beta to 110–197 h after aligning native OS print dialog as Post-Beta with #3306; implementation status and percentages unchanged)) · **Target:** Microsoft PowerPoint for Mac 16.118 (Microsoft 365)

The authoritative answer to "how close is DeckCraft to PowerPoint, and how much work is left?".
[ROADMAP.md](../ROADMAP.md) summarizes it; [gaps.md](gaps.md) itemizes every shortfall;
[parity-checklist.md](parity-checklist.md) is the row-by-row feature checklist behind the breadth
number.

## Headline

| Number | Value | Kind |
|---|---|---|
| **Feature breadth** (weighted checklist) | **84%** over 197 features (P0 92%, P1 82%, P2 56%) | **measured**: `cargo xtask parity` formula over [parity-checklist.md](parity-checklist.md); updated for `v0.21.0` and PowerPoint `16.118` |
| Menu-bar coverage | **59%** (128 of 217 app-specific PowerPoint menu items have a DeckCraft command or UI label of the same name) | **measured** (heuristic lower bound): script matching the 2026-10-07 PowerPoint menu dump against the 226 engine command labels of the d556ff9 snapshot (not re-measured since; the registry is 331 now) and the UI's strings; excludes the app, Window and Help menus and the subtitle language lists |
| **Ready for real work** | **~55%** | **estimated**: weighted dimension table below (was ~56% until the features row was recomputed from written area weights) |
| **Mainstream practitioner** | **~53%** | **estimated**: [method below](#mainstream-practitioner-and-essentials-user) |
| **Essentials user** | **~62%** | **estimated**: [method below](#mainstream-practitioner-and-essentials-user) |
| Stage | **alpha** (beta is ~20 points and 110–197 h away) | judgement: ~55% is in the alpha band and all six core workflows pass the [alpha gate](roadmap.md#alpha-gate-powerpoints-core-workflows) |
| Remaining effort to beta | **110–197 Opus 5.5 agent hours** | estimated, itemized in [roadmap.md](roadmap.md) |
| Remaining effort to full parity | **~350–626 Opus 5.5 agent hours** | estimated, by dimension below |

The menu figure is lower than the checklist figure because PowerPoint's menu bar lists every chart
type, SmartArt category, action button and media source as its own item, and many DeckCraft
equivalents are one parameterized command (`insert.chart {type}`) that the label match cannot see.
Read it as a floor, not as a second breadth number.

## Readiness by audience

| Audience | Ready | Opus 5.5 agent hours to ~95% | Work that dominates |
|---|---:|---|---|
| Full target (ready for real work) | ~55% | 340–600 (~60% parallelizes: ~120–210 h wall clock with 3–4 agents) | Feature depth across all 20 areas, legacy `.ppt`/`.odp` and video export, localization in 11+ languages, GPU raster and hardware decode, AI features |
| Mainstream practitioner | ~53% | 150–250 (~50% parallelizes: ~70–120 h with 3 agents) | `.pptx` exchange (real-deck corpus, round-trip losses, EMF/SVG, embedded fonts) 45–75 h; depth in charts, animations, pictures, text, presenting, print/vector PDF 70–110 h; interaction (menu bar, Format Shape pane, font faces, dialogs) 25–40 h; stability 10–20 h |
| Essentials user | ~62% | 50–90 (~40% parallelizes: ~30–55 h with 2–3 agents) | Opening received decks (corpus subset, EMF, SVG icons) 25–45 h; Windows launch fallback and Close prompt 6–12 h; font faces, Tab, paste, print, show navigation 12–20 h; start screen, menu bar, palette 6–10 h |

Calibration is the same as for the full number (see [Calibration](#calibration-how-the-hours-were-derived)): a fix is 0.5–1 h, a checklist row to PowerPoint depth 2–4 h, a subsystem 6–35 h. The sets are nested, so essentials ≤ mainstream ≤ full. The full number is an additive weighted sum over the dimension table; only mainstream and essentials use multiplicative discounts.

## Target and how it was measured

- **Target:** Microsoft PowerPoint for Mac **16.118** (Microsoft 365), evaluated from publicly observable app capabilities and standard metadata. PowerPoint for Windows has a few more features (Ink Replay, OLE editing, more export types, Hindi and Vietnamese UI); where it matters this document says so.
- **Publicly observable metadata and listings** (AGENTS.md §2: clean-room, names and listings only):
  - Document types: 32 registered entries (13 active roles — 12 editor, 1 viewer — plus 19 legacy entries; table in [file-format-parity.md](file-format-parity.md)).
  - Localizations: 30 localizations plus Base (26 languages and 4 regional variants; table in [localization-parity.md](localization-parity.md)).
  - Effects and transitions: roughly 150 animation effects and 207 transition/directional-variant entries in PowerPoint's public scripting dictionary.
  - The menu-bar dump `plan/powerpoint/menu-tree.txt` (491 lines, observed 2026-10-07, local and gitignored) and the ribbon/pane observations in `plan/powerpoint/01-observed-ui.md`.
- **The code at `v0.21.0` (`main`):** 331 engine commands (`crates/engine/src/cmd/*`), 48 transitions and 64 animation effects (`crates/model/src/anim.rs`), 2,546 `#[test]` functions, 189k lines of Rust across 19 workspace packages, 41 dialog keys (40 distinct dialogs) and 10 ribbon tabs (`crates/ui-egui`). (Historical menu-bar measurement still references the `d556ff9` snapshot with 226 commands and 27 dialogs.)
- **User reports:** 24 GitHub issues opened 2026-10-08 to 10-10 (16 still open), the best evidence
  of depth we have.
- **Not measured:** rendering fidelity against PowerPoint (no reference renders or real-deck corpus
  exist yet), performance against PowerPoint, and any workflow end to end with a real user's deck.

## By dimension

"Ready" is how close each dimension is to what a professional who presents with PowerPoint needs.
The weights are what those users actually depend on, written down so the total can be recomputed.

| Dimension | Weight | Ready | Hours to full | Doc | Evidence |
|---|---:|---:|---|---|---|
| Features (breadth × depth) | 30% | ~62% | 140–240 | [parity-checklist.md](parity-checklist.md), [animation-parity.md](animation-parity.md), [slideshow-parity.md](slideshow-parity.md) | Breadth 84% measured. Depth lags: partial rows remain, and users found depth bugs in rows scored done within two days (#53, #60, #69, #70, #74, #77, #78) |
| File formats | 20% | ~58% | 60–110 | [file-format-parity.md](file-format-parity.md) | PPTX reads and writes every main part (including comments, media options, and EMF/WMF/EMF+ pictures) and keeps unknown objects; `.ppt`/`.pot`/`.pps` import and animated GIF export exist. Still untested on a corpus of real decks; SVG pictures, `.pptm`, `.odp`, and video export remain open |
| UI/UX fidelity | 15% | ~60% | 30–50 | [ui-parity.md](ui-parity.md) | All 10 ribbon tabs and contextual tabs exist on `craft-ui` (#2449), with separate macOS Preferences window (#2442); Format Shape pane, Animation Pane, dialogs and menus are thinner than PowerPoint's; no native macOS menu bar |
| Stability | 10% | ~60% | 10–20 | [gaps.md](gaps.md) | Never-crash rules, a panic guard round every command, PPTX fuzz/malformed tests, Flatpak hardening (#3164), Touch Bar crash fix (#2881). Startup crashes on some Windows GPUs (#40, #59) remain open |
| Performance | 5% | ~55% | 10–20 | [hardware-parity.md](hardware-parity.md) | Unmeasured against PowerPoint. Slides rasterize on the CPU (`vello_cpu`); Morph aligns outlines once per transition (#67) |
| Hardware | 5% | ~40% | 25–45 | [hardware-parity.md](hardware-parity.md) | GPU-composited window (wgpu), but CPU slide raster, software-only video decode, presenter view not placed on the second display, no pen tilt, no pinch zoom |
| Platforms | 5% | ~80% | 5–10 | [ROADMAP.md](../ROADMAP.md) | Ahead in reach: macOS (split Intel `x86_64` and Apple silicon `arm64` builds + strict DMG signing in `v0.21.0`), Windows x64/x86/arm64, Linux (5 formats), FreeBSD and the web. Held back by the Windows GPU crashes and Windows image paste (#763; Linux not re-checked) |
| Localization | 5% | ~21% | 40–71 + native review | [localization-parity.md](localization-parity.md) | English built-in; German, French, and Spanish catalogs exist in shared `craft-i18n` (#1488, #2106, #2759) and are embedded only when the build sets `CRAFT_I18N_DIR` (builds without it, including the optional unsigned macOS nightly job, are English-only). PowerPoint for Mac ships 26 languages. Bidi and Arabic shaping in slide text exist |
| Ecosystem (templates, add-ins) | 3% | ~25% | 10–20 | [gaps.md](gaps.md) | 8 original themes and 6 original starter decks; PowerPoint's large template gallery remains; no add-ins or VBA (out of scope by policy) |
| AI features | 2% | ~10% | 20–40 (owner decision on models) | [gaps.md](gaps.md) | No Designer, Copilot, Speaker Coach, live subtitles or Translate (all Microsoft cloud services). Agents drive every command over MCP instead |
| **Total** | 100% | **~55%** (earlier headline estimate; displayed rows sum to 55.95%) | **~350–626** | | |
| Automation (✱, not weighted) | | ahead | 0 | [mcp.md](mcp.md), [control-protocol.md](control-protocol.md) | Every command is scriptable from the CLI, a JSON control channel and MCP, headless or against the running app; PowerPoint for Mac has AppleScript and VBA only |

About 60% of the hours parallelize across crates (formats, render, text, UI, media, localization
catalogs). Needs a human: native-speaker review of every translation, the owner's decision on AI
models and on legacy `.ppt` import, running PowerPoint to make reference renders and to confirm
round-tripped files open cleanly, and hardware we don't have (Windows GPUs from #40/#59, pens,
multi-display rigs).

## Mainstream practitioner and essentials user

Two narrower readings of "ready", computed the same way in every Craft app. The stage still follows the full number above and the alpha gate.

### Mainstream practitioner: ~53%

The typical professional who builds and presents decks every week: a consultant, teacher, sales or
product person. Left out: add-ins, Copilot/Designer and other cloud AI, co-authoring and admin
features, pens and recording hardware, and languages other than the user's own. Depth here is the
depth of the parts of each area this user touches (common chart types, the effects people use,
presenting rather than recording), so it's higher than the full-area numbers; exchange with
PowerPoint is taken out of the areas and charged once, as a discount.

| Area (weekly use) | Weight | Depth | Evidence |
|---|---:|---:|---|
| Text: typing, fonts, paragraphs, bullets | 18 | 70 | Every Home-tab control; font weights (#69) |
| Slides, layouts, sections, views | 10 | 82 | Checklist 90% breadth in both areas |
| Masters, themes, backgrounds | 8 | 75 | Slide Master view, 8 themes; Notes/Handout masters rarely used |
| Shapes, format, arrange | 14 | 75 | Presets, connectors, smart guides; Format Shape pane thinner |
| Pictures: insert, crop, styles | 8 | 62 | Works from file; paste fails on Windows (#763); crop partial |
| Tables | 5 | 78 | Styles, merge/split, grow-to-fit |
| Charts: column, bar, line, pie with data | 6 | 58 | Chart Data dialog; elements partial |
| Transitions and common animations | 8 | 76 | 48/48 transitions; effects cover ~85% of use; pane has no timeline |
| Presenting: show, presenter view | 10 | 70 | Works; not auto-placed on the second display; no laser |
| Audio and video on slides | 3 | 62 | Plays; slow video in the show on Linux (#91) |
| Comments | 3 | 60 | Threads, resolve |
| Undo and clipboard | 4 | 75 | Unlimited undo; Paste Special partial |
| Open, save, PDF export | 3 | 65 | No print; raster PDF artwork |
| **Weighted depth** | 100 | **71.3** | |

| Discount | Factor | Evidence |
|---|---:|---|
| Interaction fidelity | ×0.92 | No native macOS menu bar, thinner Format Shape pane, font faces (#69) |
| Stability on real machines | ×0.92 | Startup crashes on some Windows GPUs (#40, #59); video stalls in the editor on Ubuntu (#91); arrows reported dead in the show on Linux Mint (#17) |
| File exchange with PowerPoint users | ×0.88 | Harsher than VectorCraft's ×0.92 because swapping `.pptx` is daily work for this user: never tested on real decks, icons from PowerPoint don't come through (#56) |

71.3 × 0.92 × 0.92 × 0.88 = **53.1 → ~53%**. This is about the same as the full number, unlike
apps where mainstream comes out well above it. The dimensions mainstream leaves out
(localization, ecosystem, AI) weigh only 10% of DeckCraft's full number, and the biggest penalty,
`.pptx` exchange, hits every mainstream user.

### Essentials user: ~62%

Someone who makes a few simple decks: open or start a deck, type, add pictures, present, export
a PDF. Leaves out advanced options, pro workflows and exchange edge cases, plus everything the
mainstream number leaves out.

| Core feature | Weight | Depth | Evidence |
|---|---:|---:|---|
| Start a deck from a theme (start screen) | 8 | 70 | Works; layout problems on the start screen (#17, #76) |
| Type titles and bullets, basic formatting | 20 | 78 | Works; #69 |
| New slide, layout, reorder, duplicate | 12 | 88 | Works |
| Insert a picture | 10 | 65 | From file yes; paste fails on Windows (#763) |
| Basic shapes and text boxes | 8 | 85 | Works |
| Theme colours and background | 6 | 80 | Works |
| Transitions | 6 | 85 | Works |
| Simple animations | 5 | 80 | Works |
| Present full screen and move through slides | 10 | 85 | Works; #17 on Linux Mint |
| Undo / redo | 5 | 95 | Works |
| Save and reopen | 6 | 85 | Works (UI Close prompts on unsaved changes) |
| Export PDF / print | 4 | 70 | PDF yes, print no |
| **Weighted depth** | 100 | **80.1** | |

| Discount | Factor | Evidence |
|---|---:|---|
| Launch and stability | ×0.90 | Some Windows PCs can't start the app (#40, #59), and the workaround is an environment variable |
| Discoverability and UI clarity | ×0.95 | Familiar ribbon and tabs; no native menu bar, start-screen glitches |
| Opening files people send them | ×0.90 | `.pptx` opens, but real decks are untested and EMF pictures and PowerPoint icons can come in blank (#56) |

80.1 × 0.90 × 0.95 × 0.90 = **61.6 → ~62%**.

### User evidence (GitHub, 2026-10-10, maintainers excluded)

- **38 issues** from 22 reporters and **48 PRs** by people other than the owner (bidi/Arabic,
  Morph, tables, logging, packaging, a Gentoo overlay; open fix PRs for #53, #64, #70, #72, #74,
  #77). **Praise threads or "switched from PowerPoint" reports: 0**
  so far; the only comment threads are "same here" confirmations (#17, #33).
- **Open issues (27):** 13 on the core path (#91 video playback, #60 Close, #59 and #40 startup
  crashes, #53 image paste, #78 Tab in text, #69 font faces, #70/#74/#77 `.pptx` round trip, #56
  icons from PowerPoint, #17 show navigation and file menu, #76 start screen), 14 polish or niche
  (#81 and #64 browser exports, #79 palette, #72 browser comment timestamps, #73 icon consistency,
  #71 and #26 window chrome, #41 system theme, #32 text transparency, #18 desktop shortcut, #15 and
  #30 languages, #58 README link, #50 DMG signature).
- Reading: people try DeckCraft for real decks and hit the core path. Nobody has reported
  replacing PowerPoint yet, which fits ~53–55%.

## By feature area

Breadth is measured from the checklist; "ready" adds depth and is estimated. Hours are to
PowerPoint parity for that area. **Weight** is how much a PowerPoint user relies on the area
(points out of 110); the total "ready" is the weighted mean of the rows (6,905 / 110 = 62.8%; the
Features row of the dimension table keeps ~62% until the next full re-measure). Automation and Platforms are scored elsewhere.

| Area | Weight | Breadth (measured) | Ready (est.) | Hours | Main shortfalls | Doc |
|---|---:|---:|---:|---|---|---|
| Application shell | 5 | 79% | ~55% | 8–14 | No native macOS menu bar, contextual tabs and multiple-window handling thinner than PowerPoint's | [ui-parity.md](ui-parity.md) |
| Files (commands) | 4 | 78% | ~50% | see file formats | Native OS print dialog, passwords, macro formats, video export; reuse content now fits destination size and the picker shows each slide's picture | [file-format-parity.md](file-format-parity.md) |
| Slides and sections | 6 | 92% | ~85% | 3–5 | Zoom (summary/section/slide) is partial, copying slides between decks keeps formatting only partly | [parity-checklist.md](parity-checklist.md) |
| Views | 4 | 98% | ~80% | 3–6 | Arrange All (Grid Options and New Window are in) | [ui-parity.md](ui-parity.md) |
| Masters and themes | 7 | 95% | ~70% | 8–14 | Effect-scheme depth, Designer suggestions | [parity-checklist.md](parity-checklist.md) |
| Shapes | 7 | 91% | ~75% | 8–14 | Edit points depth, Decorative Text depth (the Transform gallery and warp adjust handles are in) | [ui-parity.md](ui-parity.md) |
| Format (fill, line, effects) | 6 | 83% | ~65% | 8–14 | Format Shape pane depth, bevel and 3-D, picture/texture fill options | [ui-parity.md](ui-parity.md) |
| Arrange | 3 | 100% | ~90% | 1–2 | More Rotation Options | [ui-parity.md](ui-parity.md) |
| Text | 15 | 84% | ~62% | 18–30 | Font weights beyond Regular/Bold/Italic (#69), true vertical CJK, dictionaries, AutoFormat as you type, thesaurus depth, equations (PR #192 open) | [localization-parity.md](localization-parity.md) |
| Tables | 5 | 97% | ~75% | 3–6 | Draw table depth, borders and cell effects depth | [parity-checklist.md](parity-checklist.md) |
| Charts | 7 | 65% | ~45% | 12–20 | Data grid editing, chart elements, the `chartex` types (waterfall, funnel, treemap, sunburst, histogram, box) | [parity-checklist.md](parity-checklist.md) |
| Diagram | 4 | 50% | ~35% | 8–14 | PowerPoint diagrams editable (read their data model), the data model on save, more layouts | [parity-checklist.md](parity-checklist.md) |
| Pictures | 7 | 59% | ~45% | 12–20 | SVG, clipboard paste on Windows (#763), interactive crop handles/offsets, remove background depth, artistic-effect and correction depth | [file-format-parity.md](file-format-parity.md) |
| Media | 4 | 62% | ~60% | 8–14 | WMA/WMV decode, offline closed captions (SRT/WebVTT), record audio/screen, 3-D models and stock content | [file-format-parity.md](file-format-parity.md) |
| Transitions | 4 | 100% | ~80% | 4–8 | 3-D transitions approximated in 2-D | [animation-parity.md](animation-parity.md) |
| Animations | 6 | 85% | ~65% | 10–16 | 64 of PowerPoint's ~150 effects | [animation-parity.md](animation-parity.md) |
| Slide show and presenter view | 8 | 68% | ~60% | 10–16 | Second-display placement, laser from presenter view, recording, subtitles, ink depth | [slideshow-parity.md](slideshow-parity.md) |
| Review | 3 | 58% | ~45% | 8–14 | Compare depth, version history, Reading Order Pane, real spelling dictionaries | [file-format-parity.md](file-format-parity.md) |
| Draw (ink) | 2 | 50% | ~30% | 5–9 | Pen tilt, ink to math, lasso, ink to shape/text depth | [hardware-parity.md](hardware-parity.md) |
| Undo and clipboard | 3 | 100% | ~75% | 3–5 | Image paste on Windows (#763) | [ui-parity.md](ui-parity.md) |
| Automation ✱ | — | 100% | ahead | 0 | | [mcp.md](mcp.md) |
| Platforms ✱ | — | 67% | ~80% | see platforms | | [ROADMAP.md](../ROADMAP.md) |
| **Total (feature areas)** | 110 | **84%** | **~62%** | **~140–240** | | |

## What works today (evidence)

Carried from the 2026-10-07 ROADMAP status and updated with what has landed since.

- **Document model:** presentations, slides, masters and 11 standard layouts with placeholder
  inheritance (slide → layout → master → theme), sections, notes, comments, custom shows,
  header/footer fields, embedded media, unlimited undo on shared slide snapshots.
- **Themes:** 8 original themes with colour and font schemes, custom colours and fonts
  (Design › Colors › Customize Colors… and Design › Fonts › Customize Fonts… open Create New
  Theme Colors and Create New Theme Fonts on the open master: its twelve theme colours, its
  heading and body latin faces; one scheme on that master, not a library of saved schemes),
  effect schemes (Design ▸ Effects: DeckCraft, Soft, Crisp, Lift, Glow, Plain), backgrounds
  (solid, gradient, picture, pattern; a solid fill's transparency; picture transparency, tile,
  offset, scale, alignment and mirror; Apply to All copies a picture), slide size presets. File ›
  New also offers 6 original starter decks (Briefing, Lesson, Pitch, Field Notes, Quarterly,
  Evening Talk).
- **Shapes:** ~180 preset geometries with adjustment handles, text boxes, pictures (crop,
  corrections, animated GIFs that play and pause), tables with styles, charts (column, bar, line,
  area, pie, doughnut, scatter and more), basic Diagram, groups, connectors glued to sites,
  freeform/curve/scribble, merge shapes, ink, action buttons, Decorative Text; flipped shapes keep their
  text readable.
- **Text:** in-place editing with caret, selection, keyboard and mouse; every Home-tab font and
  paragraph control; bullets and numbering; levels; autofit; columns; vertical text; date fields in
  their own format (Insert › Date and Time picks the format and language, or inserts the sample as
  fixed text); hyperlinks drawn in the theme's hyperlink colour and followed in the show.
  UAX #9 bidi and Arabic shaping with HarfRust, script font slots with per-cluster fallback,
  `justLow` kashida, bidi caret and selection.
- **Editing:** select, marquee, move, resize, rotate, adjust; smart guides; nudge; duplicate;
  z-order; group/ungroup; align/distribute; Format Painter; Selection pane; clipboard.
- **Transitions and animations:** 48 transitions including Morph (objects, words, characters,
  geometry outlines), 64 animation effects (entrance, emphasis, exit, motion paths, media),
  triggers, by-paragraph builds, Animation Painter, on a shared timeline engine.
- **Slide show:** full screen, keyboard/mouse navigation, blank screens, go-to-slide (the typed
  number is shown), See All Slides, click-to-zoom, pen, laser pointer, presenter window (black,
  white, zoom, the slide grid, a timer that pauses and resets, a local clock, and notes size),
  rehearse timings, custom shows played on their own, Set Up Show, Reading View; links and shape
  actions followed on click.
- **Views:** Normal, Outline, Slide Sorter, Notes Page, Reading View, Slide Master (Preserve on
  the open master or layout, and Title and Footers placeholders); zoom (dialog: percent or Fit);
  Grid Options; New Window; grayscale.
- **Review:** comments with replies and resolve, previous and next across the deck, accessibility
  checker, a basic spelling list.
- **Media:** MP3, AAC/M4A, ALAC, WAV, AIFF, CAF, FLAC, Ogg Vorbis and Opus audio; H.264, HEVC,
  VP9 and AV1 video in MP4/MOV/WebM/MKV with pure-Rust decoders; poster frames, trim, fades,
  volume, loop, play across slides.
- **Files:** `.deckcraft` (zip + JSON), PPTX import/export (also opens `.potx`/`.ppsx`), legacy `.ppt`/`.pot`/`.pps` import (`crates/ppt`), PDF export (slides, notes, handouts 1–9 per page, text layer, links, bookmarks, lower-resolution option #2904), animated GIF export, PNG/JPEG (single slide or all slides), outline text, AutoRecover.
- **Automation:** 331 engine commands (`cmd!` registrations in `crates/engine/src/cmd/*`), every
  one reachable from `deckcraft-cli`, the JSON control channel and MCP. The menu-bar measurement
  and the d556ff9 snapshot still count 226.
- **Platforms:** signed releases for macOS (split native Intel `x86_64`, Apple silicon `arm64`, and universal builds with strict DMG signing), Windows x64/x86/arm64, Linux
  (AppImage/deb/rpm/tar.gz/Flatpak, x86_64 and aarch64), FreeBSD and the web (`v0.21.0`, 2026-12-26).

## Calibration: how the hours were derived

From this repo's own history (`git log`, `gh pr list`, the 2026-10-07 ROADMAP):

- **The bulk build:** engine, model, renderer, text, UI, show engine, PPTX, PDF, media and the
  release pipeline (today 117k lines of Rust, 59k of them media codecs and containers ported from FilmCraft) took about
  **30 wall-clock hours with up to three agents**, i.e. roughly 60–90 agent hours, landing publicly
  between 2026-10-05 22:13 and 10-06 02:28. That is ~100 agent hours for today's 79% breadth / ~55%
  ready, with community PRs.
- **Catalogue rows** (connectors with glue, freeform tools, merge shapes, AutoRecover, the gradient
  editor) took **1–2 agent hours each** to reach "done" (commits 10-06 00:49–01:34, parallel agents).
- **Recent PRs** (2026-10-08 to 10-10): Animation Painter +189 lines, animated GIF playback +393,
  hyperlink fixes +474, Morph geometry +781, UAX #9 bidi and Arabic shaping +1,902. At the ~150–300
  tested lines per agent hour these suggest, that is 0.5–1 h, 1–3 h and 6–12 h respectively.
  PR open-to-merge times (often 10–30 h) measure the review queue, not the work, and were not used.

Scale used: a fix 0.5–1 h; a checklist row to presence 1–2 h; a row to PowerPoint depth 2–4 h; a
subsystem (localization infrastructure, a real-deck corpus with fixes, EMF rendering) 6–35 h. The
tail costs more per point than the bulk did: the remaining work is depth, fidelity and verification,
which the first 100 hours mostly skipped.

**Why the full-parity estimate rose from ~190 h (2026-10-07) to ~365–650 h:** the old figure
covered the checklist rows, ribbon depth and performance only (~135 h of it is comparable to this
document's 140–240 h for features plus 30–50 h for UI). New in this measure: localization (55–90 h;
there is none yet), hardware (25–45 h), legacy and missing formats including `.ppt`, `.odp`, EMF/WMF
and video export, a real-deck PPTX corpus, AI features, and the depth bugs users found in features
scored done (16 open issues).

## Revision history

| Date | Change | Summary |
|---|---|---|
| 2026-12-29 | trivial | The Reuse Slides picker shows each slide's picture; parity estimates unchanged |
| 2026-12-27 | trivial | Synced remaining effort to beta (110–197 h) after aligning native OS print dialog as Post-Beta with #3306; scores and implementation status unchanged |
| 2026-12-26 | minor | DeckCraft `v0.21.0` refresh: target bumped to PowerPoint `16.118` (clean-room observable metrics), synced checklist (197 features, `84%`, `P2 56%`) and codebase counts (331 commands, 2,546 tests, 41 dialog keys), updated localization to EN built-in + DE/FR/ES `craft-i18n` catalogs when `CRAFT_I18N_DIR` is set (`~21%`), removed closed `#60`/`#70`/`#74`/`#78`/EMF+ bugs, replaced `#1414`→`#763` and `#203`→`#1993`, added `.ppt` import and animated GIF export, aligned `Diagram`/`Decorative Text` naming |
| 2026-11-15 | trivial | DeckCraft v0.19.0 version preparation; the SmartArt and WordArt display names become Diagram and Decorative Text in DeckCraft's own labels (#1981; the PowerPoint-matching empty-placeholder prompt still reads "Click icon to add SmartArt graphic"); wasm32 build fix (#1954); control-protocol method reference corrected (#2132). Parity estimates unchanged, not re-measured |
| 2026-11-02 | trivial | Reused slide content scales to the destination; picker thumbnails remain; parity estimates unchanged |
| 2026-10-22 | trivial | Animations shortfall: preview from the selected effect (Play From) is in. Percentages unchanged |
| 2026-10-17 | trivial | A word no longer breaks after `?`, `!`, `}` or `+` (a URL's query wraps at the edge as in PowerPoint 2016 for Windows), as it already didn't after `/` and `\`. Headline percentages unchanged |
| 2026-10-16 | trivial | Arrange shortfall: Align to Slide and Align Selected Objects are in the Align menu. Percentages unchanged |
| 2026-10-14 | minor | Community PR wave folded: one headline breadth row (84% over 191 features after `cargo xtask parity`; duplicate checklist rows removed), one row per feature area with the latest breadth and shortfalls, one Themes / Slide show / Views / Review / Automation bullet each (320 engine commands). SmartArt ready ~35% (Text Pane, 6e40335) moves the area mean to 62.8%; dimension and headline percentages unchanged |
| 2026-10-13 | minor | Shapes shortfall "text warp" narrowed to adjust handles: the Transform gallery applies a preset |
| 2026-10-14 | minor | Media remainder: Insert › Icons places Lucide stroke icons. 3-D models and stock content remain. Headline percentages unchanged; the checklist row stays missing |
| 2026-10-14 | trivial | Size and Position dialog. Command count 226 → 227. Breadth stays 79%, ready stays ~55%, UI stays ~60% |
| 2026-10-14 | trivial | 228 commands; Review lists previous and next comment. Breadth stays 79%; the comments checklist row stays D |
| 2026-10-14 | minor | Ecosystem evidence: six original starter decks. The dimension stays ~25% because PowerPoint's large gallery is still absent |
| 2026-10-14 | trivial | Working today: 227 commands. Breadth stays 79%, ready ~55%. The d556ff9 snapshot (226 commands, 27 dialogs) is unchanged |
| 2026-10-14 | trivial | Working today: 228 commands. Breadth stays 79%, ready ~55%. The d556ff9 snapshot (226 commands, 27 dialogs) is unchanged |
| 2026-10-14 | minor | What works today: Create New Theme Colors. The d556ff9 snapshot (226 commands, 27 dialogs) and the breadth / ready percentages are unchanged |
| 2026-10-14 | minor | What works today: Create New Theme Fonts. The d556ff9 snapshot (226 commands, 27 dialogs) and the breadth / ready percentages are unchanged |
| 2026-10-14 | trivial | Insert › Date and Time noted under what works today. The d556ff9 snapshot (226 commands, 27 dialogs) and the readiness percentages are unchanged |
| 2026-10-14 | trivial | Zoom dialog takes a percent or Fit. Breadth stays 79%; the zoom checklist row stays D |
| 2026-10-14 | trivial | Slide show evidence includes a visible go-to-slide number. Breadth stays 79% |
| 2026-10-14 | trivial | Slide show evidence includes custom show playback. Breadth stays 79% |
| 2026-10-14 | trivial | Slide show evidence includes presenter timer pause/reset, a local clock and notes size. Breadth stays 79% |
| 2026-10-14 | trivial | Slide show evidence includes See All Slides and zoom. Breadth stays 79% |
| 2026-10-13 | trivial | Essentials discoverability note: the command palette's Export failure (#79) is fixed; the ×0.95 discount stays for the menu bar and start screen |
| 2026-10-14 | minor | Design ▸ Effects noted under what works today. Percentages stay 79% / ~60% / ~55%. The d556ff9 snapshot and the menu measurement stay at 226 commands; the live registry is 227 |
| 2026-10-14 | minor | Slide Master Preserve and Title/Footers placeholders. Automation in "what works today" is 236 commands; the menu-bar measurement and the d556ff9 snapshot still count 226. Percentages unchanged |
| 2026-10-11 | minor | Animated GIF export (#171) moves the checklist's video/GIF row from missing to partial: P2 breadth 36% → 37%; overall breadth (79%), dimension scores and stage unchanged |
| 2026-10-14 | minor | Format Background picture and solid options noted under what works today. Percentages, the 226-command count and the d556ff9 dialog snapshot stay as they are |
| 2026-10-13 | trivial | Preview in editor scored done: breadth 79% → 80%, Animations area 79% → 85% |
| 2026-10-14 | trivial | Command count 227 → 229 (Paragraph dialog and Tabs). Breadth and ready percentages unchanged |
| 2026-10-14 | trivial | Command count 226 → 227 (Font dialog). Breadth and ready percentages unchanged |
| 2026-10-13 | minor | Views: Grid Options dialog landed (spacing, snap, display). Remaining in that row: New Window. Percentages unchanged |
| 2026-10-13 | minor | Shapes shortfall "text warp" narrowed: yellow adjust handles drag; the gallery and command remain |
| 2026-10-14 | trivial | Draw and hardware blurbs: pen pressure scales ink width when reported; percentages and hour ranges unchanged |
| 2026-10-10 | minor | Added the readiness-by-audience table: each number gets its own hours to ~95% (full 340–600, mainstream 150–250, essentials 50–90). The full number stays an additive weighted sum; no change to the percentages |
| 2026-10-10 | minor | Added the mainstream practitioner (~53%) and essentials user (~62%) numbers with written weights, discounts and user evidence. Features dimension recomputed from written area weights (66% judgement → 62.4% weighted mean), which moves ready for real work from ~56% to ~55%; stage unchanged |
| 2026-10-10 | minor | Stage checked against the core-workflow gate (all six pass); stays alpha |
| 2026-10-10 | major | Created from ROADMAP.md's "How far from full parity" and "Status" sections; full re-measure against PowerPoint for Mac 16.113.4 (Info.plist, lproj, menu dump), 226 commands, 191-row checklist (79%), weighted dimension table (~56% ready), hours recalibrated from git history |
