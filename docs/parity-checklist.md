# PowerPoint feature checklist

> **Generated:** 2026-12-26 (summary by `cargo xtask parity`; updated for DeckCraft `v0.21.0` and PowerPoint for Mac `16.118` offline rows) · **Target:** Microsoft PowerPoint for Mac 16.118 (Microsoft 365)

> **Last updated:** 2026-12-26 · DeckCraft `v0.21.0` refresh: marked EN built-in + DE/FR/ES interface localization when built with `CRAFT_I18N_DIR` (`#1488`, `#2106`, `#2759`), split Intel/Apple silicon macOS builds (`#2931`–`#2933`, `#3067`, `#175`), and standalone EMF/WMF (`P`, open-dialog filter pending); reconciled stale `M` rows already in code (`Handout and Notes masters` → `D`; `Print`, `Equations`, `Remove background` → `P`); replaced retired `SmartArt`/`WordArt` display labels with `Diagram`/`Decorative Text`; replaced `#1414` with `#763`; updated `Corrections, colour, transparency` to note implemented transparency sliders; added offline PowerPoint `16.118` rows (closed captions `SRT`/`WebVTT`, Reading Order Pane, numeric crop offsets & Reset Aspect Ratio, `MOV` export).
>
> **Previously (2026-11-09):** Legacy `.ppt` import (#239): the row moves from M to P and lists what the import leaves out, as `docs/gaps.md` does. Files 76% → 78%.
>
> **Previously (2026-11-03):** Community PR wave 10: reflection transforms survive resaves (row stays P, rendering partial); Reuse Slides fits the destination size and brings referenced custom table styles (row stays P, picker has no thumbnails); Compress Pictures measures grouped pictures at displayed size (stays D). Scores unchanged.
> **Previously (2026-12-20, Record):** Screen recording is partial (display/region capture; no window, pointer or system audio) and Record Slide Show is partial (timings, narration, pen ink, laser; the Record view can record a separate screen take of the displayed slide, while camera capture and in-show screen recording stay open).
>
> **Previously (2026-11-03, Record):** Record ▸ Audio records a default-microphone take onto the slide it started on (desktop only), so the audio/screen recording row is partial.
>
> **Previously (2026-11-02):** Tiled picture fills keep their size in scaled groups and upright tiles (#1693); Picture and texture fill row remains P. Scores unchanged.
>
> **Previously (2026-11-01):** Locked-shape and no-outline regressions added for #1621; fill row re-assessed: remains D; No Fill hit-testing now follows resolved appearance. Scores unchanged.

The summary between `<!-- SUMMARY -->
**Weighted breadth parity: 84%** over 197 features.

| Priority | Features | Done | Partial | Missing | Parity |
|---|---|---|---|---|---|
| P0 | 72 | 61 | 11 | 0 | 92% |
| P1 | 66 | 45 | 18 | 3 | 82% |
| P2 | 59 | 19 | 30 | 10 | 58% |

| Area | Parity |
|---|---|
| Application shell | 79% |
| Files | 78% |
| Slides | 92% |
| Views | 98% |
| Masters & themes | 95% |
| Shapes | 91% |
| Format | 83% |
| Arrange | 100% |
| Text | 84% |
| Tables | 97% |
| Charts | 65% |
| Diagram | 50% |
| Pictures | 59% |
| Media | 65% |
| Transitions | 100% |
| Animations | 85% |
| Slide show | 71% |
| Review | 58% |
| Draw | 50% |
| Undo & clipboard | 100% |
| Automation (✱) | 100% |
| Platforms (✱) | 67% |

Open P0 items: Contextual tabs (Shape Format, Picture Format, Table Design/Layout, Chart Design), Export to PDF (slides, notes pages, handouts; text layer, links, bookmarks; vector artwork pending), Format Shape pane, Font, size, bold, italic, underline, strikethrough (only Regular/Bold/Italic faces, #69), Edit chart data, Crop (and crop to shape, aspect ratio; preset menu visible, interactive canvas handles pending, #1232), Paste image from clipboard (Windows open, #763), Audio/video playback in the show (WMA/WMV not decodable yet), Animation pane (reorder, timing), Presenter view (notes, next slide, timer), macOS, Windows, Linux builds (split Intel/Apple silicon macOS builds & strict DMG signing in v0.21.0).

**Headless ([RFC-0052](https://github.com/storytold/craft-contrib/blob/main/rfcs/0052-headless-reach.md)): 0 yes, 0 no (window 0, os 0, engine-gap 0), 0 partial, 197 unknown.** The rows name no command ids yet, so none can be `yes`. A row may add a fifth `Headless` cell, `no (<reach>)` or `partial (<reach>)` with a reach of `window`, `os` or `engine-gap`; a row without one is `unknown`.

## Rows

| Area | Feature | Priority | Status | Headless |
|---|---|---|---|---|
| Application shell | Start screen (new, templates/themes, recent) | P0 | D |
| Application shell | Ribbon with Home/Insert/Draw/Design/Transitions/Animations/Slide Show/Review/View tabs | P0 | D |
| Application shell | Contextual tabs (Shape Format, Picture Format, Table Design/Layout, Chart Design) | P0 | P |
| Application shell | Quick Access toolbar / title bar commands | P1 | D |
| Application shell | Native menu bar (macOS) with every command | P1 | M |
| Application shell | Command palette / Tell me search | P1 | D |
| Application shell | Keyboard shortcuts for every common command | P0 | D |
| Application shell | Status bar (slide counter, notes, comments, views, zoom) | P0 | D |
| Application shell | Light and dark appearance | P1 | D |
| Application shell | Multiple open presentations | P1 | P |
| Application shell | Preferences (autosave, units, defaults) | P2 | P |
| Application shell | Interface languages (EN built-in; DE, FR, ES catalogs via `craft-i18n`, #1488/#2106/#2759 — embedded only when built with `CRAFT_I18N_DIR`, otherwise English-only; 26 in PowerPoint) | P1 | P |
| Files | New blank presentation | P0 | D |
| Files | Native file format (open/save; chart package parts retained, `crates/engine/tests/it/chart_native.rs`) | P0 | D |
| Files | Open PowerPoint .pptx | P0 | D |
| Files | Save as PowerPoint .pptx | P0 | D |
| Files | Open/save .potx/.ppsx/.pptm variants (.potx/.ppsx open and save with their own content types; no .pptm) | P2 | P |
| Files | Legacy .ppt (binary) import (`crates/ppt`, .ppt/.pot/.pps, import only; no transitions, animations, hyperlinks or actions, sounds or video; tables as grouped shapes, OLE objects and charts as preview pictures, WordArt as plain text, no PICT pictures or text emboss) | P2 | P |
| Files | Save as template | P1 | D |
| Files | Autosave and crash recovery | P0 | D |
| Files | Document properties | P2 | D |
| Files | Export to PDF (slides, notes pages, handouts; text layer, links, bookmarks; vector artwork pending) | P0 | P |
| Files | Export slides as PNG/JPEG | P0 | D |
| Files | Export outline / RTF | P2 | D |
| Files | Export video (MP4) / animated GIF (GIF: one frame per slide, no transitions; no video) | P2 | P |
| Files | Export video (MOV) | P2 | M |
| Files | Print (slides, handouts, notes, outline; PDF preview/export flow exists, native OS print dialog pending) | P1 | P |
| Files | Password protection | P2 | M |
| Files | Reuse slides from another file | P1 | P |
| Files | Drag and drop files onto the window | P1 | D |
| Files | OpenDocument .odp open/save | P2 | M |
| Slides | New slide by layout | P0 | D |
| Slides | Duplicate, delete, hide slides | P0 | D |
| Slides | Reorder slides (thumbnails, sorter) | P0 | D |
| Slides | Sections (add, rename, remove, move, collapse) | P1 | D |
| Slides | Slide layouts (11 standard) | P0 | D |
| Slides | Reset slide | P1 | D |
| Slides | Slides from outline | P2 | D |
| Slides | Copy/paste slides between decks | P1 | P |
| Slides | Zoom (summary, section and slide zoom) | P2 | P |
| Views | Normal view (thumbnails, slide, notes) | P0 | D |
| Views | Outline view | P1 | D |
| Views | Slide Sorter | P0 | D |
| Views | Notes Page | P1 | D |
| Views | Reading View | P1 | D |
| Views | Zoom, fit to window | P0 | D |
| Views | Rulers, gridlines, guides | P1 | D |
| Views | Smart guides | P1 | D |
| Views | Grayscale / black and white view | P2 | D |
| Views | New window / arrange windows | P2 | P |
| Masters & themes | Slide Master view (edit master and layouts) | P0 | D |
| Masters & themes | Insert/rename/delete layouts, insert placeholders | P1 | D |
| Masters & themes | Handout and Notes masters | P2 | D |
| Masters & themes | Built-in themes (original designs) | P0 | D |
| Masters & themes | Theme variants | P1 | D |
| Masters & themes | Colour schemes (built-in and custom) | P0 | D |
| Masters & themes | Font schemes (built-in and custom) | P0 | D |
| Masters & themes | Effect schemes / background styles | P2 | P |
| Masters & themes | Format background (solid, gradient, picture, pattern) | P0 | D |
| Masters & themes | Hide background graphics | P1 | D |
| Masters & themes | Slide size (16:9, 4:3, presets, custom) | P0 | D |
| Masters & themes | Header & footer (date, slide number, footer) | P1 | D |
| Masters & themes | Browse themes from .pptx/.thmx | P2 | D |
| Masters & themes | Designer layout suggestions (offline) | P2 | M |
| Shapes | Preset shapes (lines, rectangles, basic, arrows, equation, flowchart, stars, callouts) | P0 | D |
| Shapes | Action buttons | P2 | D |
| Shapes | Adjustment handles | P0 | D |
| Shapes | Connectors (straight, elbow, curved) | P0 | D |
| Shapes | Connector glue to connection sites | P1 | D |
| Shapes | Freeform, curve and scribble tools | P1 | D |
| Shapes | Edit points | P1 | P |
| Shapes | Merge shapes (union, combine, fragment, intersect, subtract) | P1 | D |
| Shapes | Change shape | P1 | D |
| Shapes | Text boxes | P0 | D |
| Shapes | Decorative Text | P1 | P |
| Shapes | Text warp transforms | P2 | P |
| Shapes | Shape quick styles | P1 | D |
| Shapes | Set as default shape | P2 | D |
| Format | Solid fill and transparency (No Fill interiors pass clicks through, #1621) | P0 | D |
| Format | Gradient fill (linear, radial, rectangular, path) | P0 | D |
| Format | Picture and texture fill | P1 | P |
| Format | Pattern fill | P2 | P |
| Format | Line colour, width, dash, compound, cap, join | P0 | D |
| Format | Arrowheads | P0 | D |
| Format | Shadow (outer, inner, presets) | P1 | D |
| Format | Reflection, glow, soft edges | P2 | P |
| Format | Bevel and 3-D rotation | P2 | P |
| Format | Format Painter | P1 | D |
| Format | Format Shape pane | P0 | P |
| Arrange | Size and position (exact), lock aspect ratio | P0 | D |
| Arrange | Rotate and flip | P0 | D |
| Arrange | Bring forward / send backward / to front / to back | P0 | D |
| Arrange | Align and distribute | P0 | D |
| Arrange | Group, ungroup, regroup | P0 | D |
| Arrange | Selection pane (names, visibility, order) | P1 | D |
| Arrange | Nudge, duplicate with repeat offset | P1 | D |
| Arrange | Lock shapes | P2 | D |
| Arrange | Alt text | P1 | D |
| Text | In-place text editing (caret, selection, mouse, keyboard) | P0 | D |
| Text | Font, size, bold, italic, underline, strikethrough (only Regular/Bold/Italic faces, #69) | P0 | P |
| Text | Font colour, highlight | P0 | D |
| Text | Superscript, subscript, caps, character spacing | P1 | D |
| Text | Change case, grow/shrink font, clear formatting | P1 | D |
| Text | Text outline and text effects | P2 | P |
| Text | Paragraph alignment, indents, spacing, line spacing | P0 | D |
| Text | Bullets and numbering (including gray empty-line markers while editing) | P0 | D |
| Text | Picture bullets, custom bullet symbols | P2 | P |
| Text | List levels (Tab / Shift+Tab) | P0 | D |
| Text | Tab stops | P2 | D |
| Text | Columns | P2 | D |
| Text | Vertical anchor, margins, wrap | P0 | D |
| Text | Autofit (shrink on overflow, resize shape) | P0 | D |
| Text | Text direction (rotated, stacked) | P1 | D |
| Text | Find and replace, replace fonts | P1 | P |
| Text | Spelling check | P1 | P |
| Text | AutoCorrect and smart quotes | P2 | P |
| Text | Thesaurus | P2 | P |
| Text | Symbols and emoji | P1 | D |
| Text | Equations (placeholder dialog; full OMML editor pending, #192) | P2 | P |
| Text | Hyperlinks (URL, slide, email) | P1 | D |
| Text | Date/time and slide number fields | P1 | D |
| Text | Right-to-left and complex scripts | P1 | P |
| Text | East Asian text (CJK fonts, line breaking) | P1 | P |
| Tables | Insert table (grid picker, dialog) | P0 | D |
| Tables | Draw table | P2 | P |
| Tables | Table styles and style options | P0 | D |
| Tables | Insert/delete rows and columns | P0 | D |
| Tables | Merge and split cells | P1 | D |
| Tables | Distribute rows/columns, sizes | P1 | D |
| Tables | Cell fill, borders, margins, alignment | P1 | D |
| Tables | Keyboard navigation between cells | P0 | D |
| Charts | Insert chart (column, bar, line, area, pie, doughnut, scatter) | P0 | D |
| Charts | Other chart types (radar, stock, combo, waterfall, funnel, treemap, sunburst, histogram, box) | P2 | P |
| Charts | Edit chart data | P0 | P |
| Charts | Chart elements (title, legend, labels, axes, gridlines) | P1 | P |
| Charts | Chart styles and colours | P2 | P |
| Diagram | Insert Diagram (lists, processes, cycles, hierarchy) | P1 | P |
| Diagram | Text pane and layout switching | P2 | P |
| Pictures | Insert picture (PNG, JPEG, GIF, WebP, BMP, TIFF) | P0 | D |
| Pictures | Standalone EMF/WMF pictures (engine and drag-drop work; open-dialog filter omits `.emf`/`.wmf`) | P2 | P |
| Pictures | SVG pictures | P1 | M |
| Pictures | Crop (and crop to shape, aspect ratio; preset menu visible, interactive canvas handles pending, #1232) | P0 | P |
| Pictures | Numeric crop offsets & Reset Aspect Ratio (Format Picture pane) | P2 | M |
| Pictures | Corrections, colour, transparency (recolor, Set Transparent Color, and transparency sliders done; sharpen/soften and colour temperature pending) | P1 | P |
| Pictures | Artistic effects | P2 | P |
| Pictures | Remove background (tolerance preset action; manual mark mode pending) | P2 | P |
| Pictures | Picture styles and borders | P1 | D |
| Pictures | Change / reset picture | P1 | D |
| Pictures | Compress pictures | P2 | D |
| Pictures | Paste image from clipboard (Windows open, #763) | P0 | P |
| Pictures | Insert screenshot | P2 | M |
| Media | Insert audio (any common format) | P0 | D |
| Media | Insert video | P1 | D |
| Media | Audio/video playback in the show (WMA/WMV not decodable yet) | P0 | P |
| Media | Offline closed captions (SRT / WebVTT) | P2 | M |
| Media | Trim, fade in/out, volume, loop, play across slides | P2 | D |
| Media | Record audio / screen recording (Record ▸ Audio records a default-microphone take on desktop; screen recording captures a display or region into an H.264/MP4 clip, with no window, pointer or system audio) | P2 | P |
| Media | Icons, 3-D models, stock content | P2 | M |
| Media | Embedded objects (OLE): insert; foreign objects kept on round trip | P2 | P |
| Transitions | Transition gallery (fade, push, wipe, split, cover, uncover, zoom, morph…) | P0 | D |
| Transitions | Effect options and duration | P0 | D |
| Transitions | Advance on click / after time, apply to all | P0 | D |
| Transitions | Transition sounds | P2 | D |
| Transitions | Morph | P1 | D |
| Animations | Entrance, emphasis, exit effects | P0 | D |
| Animations | Motion paths | P1 | P |
| Animations | Effect options, start (on click/with/after), duration, delay | P0 | D |
| Animations | Animation pane (reorder, timing) | P0 | P |
| Animations | By-paragraph text builds | P1 | D |
| Animations | Triggers (separate click steps and paragraph builds round-trip; `crates/pptx/tests/it/trigger_steps.rs`) | P2 | D |
| Animations | Animation Painter | P2 | D |
| Animations | Preview in editor | P1 | D |
| Slide show | Full-screen show from start / current | P0 | D |
| Slide show | Navigation (keys, click, go to slide, blank screen) | P0 | D |
| Slide show | Presenter view (notes, next slide, timer) | P0 | P |
| Slide show | Pen and highlighter ink during the show | P1 | P |
| Slide show | Laser pointer | P2 | P |
| Slide show | Rehearse timings | P2 | D |
| Slide show | Custom shows | P2 | D |
| Slide show | Set up show (loop, kiosk, without animation) | P1 | D |
| Slide show | Record slide show (timings, per-slide narration, pen ink and laser trace; the Record view records a separate screen take of the displayed slide, while camera capture and in-show screen recording stay open) | P2 | P |
| Slide show | Multi-monitor presenting | P1 | M |
| Review | Comments (add, reply, resolve, delete) | P1 | D |
| Review | Accessibility checker | P2 | D |
| Review | Reading Order Pane (accessible authoring) | P2 | M |
| Review | Compare presentations | P2 | P |
| Review | Track changes / version history | P2 | M |
| Draw | Ink pens, highlighter, eraser | P1 | P |
| Draw | Ink to shape / text | P2 | P |
| Undo & clipboard | Unlimited undo/redo | P0 | D |
| Undo & clipboard | Cut, copy, paste shapes and slides | P0 | D |
| Undo & clipboard | Paste special (keep formatting, picture, text only) | P1 | D |
| Automation (✱) | Every command scriptable (CLI, control channel, MCP; remote reply IDs, envelopes and framing validated, #718) | P0 | D |
| Automation (✱) | Headless rendering and conversion | P0 | D |
| Platforms (✱) | macOS, Windows, Linux builds (split Intel/Apple silicon macOS builds & strict DMG signing in v0.21.0) | P0 | P |
| Platforms (✱) | Web (WASM) build | P1 | D |
| Platforms (✱) | BSD build | P2 | P |

## Revision history

| Date | Change | Summary |
|---|---|---|
| 2026-12-26 | minor | DeckCraft `v0.21.0` & PowerPoint `16.118` refresh: added EN/DE/FR/ES UI row, standalone EMF/WMF (`P`), MOV export (`M`), offline closed captions (`M`), Reading Order Pane (`M`), numeric crop offsets (`M`); reconciled `Handout and Notes masters` (`D`), `Print`/`Equations`/`Remove background` (`P`); renamed `SmartArt`/`WordArt` display labels to `Diagram`/`Decorative Text`; replaced `#1414` with `#763`; updated transparency note |
| 2026-11-02 | trivial | Slide-size scaling regression coverage includes table grids and cell content; slide-size row remains D and summary scores are unchanged |
| 2026-11-02 | trivial | Find/replace re-assessed: combining marks stay inside whole words; P remains P, summary scores unchanged |
| 2026-11-02 | trivial | Reflection transform/fade serialization retained; its P score stays because rendering remains partial |
| 2026-11-03 | trivial | Reuse Slides transfers referenced custom table styles; row remains P because other reuse behavior is still partial, summary scores unchanged |
| 2026-11-02 | trivial | Tiled picture fills keep their size in scaled groups and upright tiles (#1693); Picture and texture fill row remains P and summary scores are unchanged |
| 2026-11-02 | trivial | Picture compression uses displayed dimensions through nested group transforms; Compress pictures remains D and summary scores are unchanged |
| 2026-10-31 | trivial | No Fill interior hit-testing follows resolved fill (#1621); fill row remains D and summary scores are unchanged |
