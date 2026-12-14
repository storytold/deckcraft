# DeckCraft architecture

> **Last reviewed:** 2026-10-14 · **Last updated:** 2026-12-10 · **Change:** minor (document-local embedded font scopes, content reuse and paste undo; previous: trivial, containers and the Opus decoder come from craft-libs) · **Target:** Microsoft PowerPoint for Mac 16.113 (Microsoft 365)

How DeckCraft is built today. The binding rules (layering, everything is a command, thin UI, never
break wasm, never crash) are in [AGENTS.md](../AGENTS.md) §3–§5; this document describes what
exists. 202k lines of Rust in 24 crates, 3 apps and `xtask`; 1,641 `#[test]` functions
(`cargo xtask stats` counts them per crate).

## Layers

`cargo xtask layers` enforces that a crate depends only on lower layers (the table in
`xtask/src/layers.rs`, which is authoritative; AGENTS.md §4 gives the simplified picture), and that
nothing below L6 uses egui, eframe, winit or rfd.

| Layer | Crates | What they do |
|---|---|---|
| L0 | `geom`, `color` | EMU/pt units, transforms, ~180 preset shape generators re-derived from ECMA-376, adjust handles, hit testing; RGB/HSL and DrawingML colour transforms |
| L1 | `model`, `fonts` | Presentation, masters, layouts, slides, shapes, text, themes, tables, charts, transitions, animations, placeholder inheritance (`resolve`); font database (craft-fonts + system) with metric-compatible substitutes for Office fonts (Carlito for Calibri, Caladea for Cambria, Liberation for Arial/Times) |
| L2 | `text`, `anim`, `format`, `media` | Shaping (HarfRust), UAX #9 bidi, UAX #14 line breaking, autofit, caret hit testing; per-shape animation state over time, the show state machine, transition frame layouts, Morph matching; `.deckcraft` (zip + JSON + media) and outline text; media probing, decoding, mixer and clock (MP4/MOV, MKV/WebM and Ogg demuxers from craft-media and the Opus decoder from craft-audio, the H.264, HEVC, VP9 and AV1 decoders from craft-video, all in craft-libs) |
| L3 | `render`, `pptx`, `ppt` | `vello_cpu` raster of slides, masters and layouts (fills, outlines, effects, pictures, tables, charts, Morph frames); PPTX import/export from ECMA-376; PowerPoint 97–2003 import from [MS-PPT], [MS-ODRAW] and [MS-CFB] |
| L4 | `pdf` | App-owned export layout and rendering through the shared `craft-pdf` writer |
| L5 | `engine` | Sessions, documents, selection, undo history on shared slide snapshots, the command registry (320 commands in `cmd/*`), pointer tools, keys, AutoRecover, the panic guard (`guard.rs`) |
| L6 | `ui-egui`, `mcp` | The PowerPoint-style interface (ribbon with 10 tabs + contextual tabs, canvas, thumbnails, panes, 41 dialogs, show and presenter windows, the JSON control channel); the MCP server (JSON-RPC 2.0 over stdio), headless or connected to a running app |
| apps | `deckcraft` (desktop: eframe/wgpu, cpal audio, logging), `deckcraft-cli` (run, render, convert, mcp, app), `deckcraft-web` (trunk; WebGPU with WebGL2 fallback), `xtask` | Exempt from layering |

The media codecs and containers are clean-room pure Rust, 59k lines, shared in spirit with
FilmCraft.

## Document font registration

The engine installs supported embedded fonts when a `DocState` is created, including PPTX/native
opens and recovery. `FontDb::register_document_fonts` interns a declared family and its complete
set of embedded font bytes under a private alias. Identical content reuses loaded faces across
documents and repeated opens; changed content or a different declared family gets a separate
alias. Registration is serialized and verifies bytes, rather than relying on hash equality.
The database retains loaded faces for the process lifetime; distinct embedded content is not
unloaded when a presentation closes.

The lower-level `FontDb::add_document_fonts` accepts `(bytes, source_family, private_alias)`
entries for embedders that manage aliases themselves. Face selection honors typographic and
Windows family names before single-family fallback; an unmatched multi-family collection
contributes nothing. Styles, weights and variable instances stay intact. Private faces are
excluded from global discovery and implicit fallback.

`Presentation::font_aliases` is runtime-only. Rendering resolves explicit, theme, script,
symbol, bullet and metafile families through it without rewriting editing or exported font
names. Metafile caches include font scope; ordinary raster caches remain shared. Font pickers
include the active document's original embedded family names.

Formatting-preserving paste imports only needed source-only embedded families and media,
including families used only in a pasted slide's speaker notes.
Notes font discovery resolves a notes-slide body placeholder against the destination notes
master's inherited list/body styles and theme, rather than the slide's theme. Notes-local
list styles and explicit paragraph/run formatting take precedence over the master.
Existing destination families stay authoritative; plain-text paste imports no fonts. All
content and font-import edits run inside the same outer command snapshot, so one undo/redo
restores both. Paste as Picture renders with the source aliases. Installed-font loading and
`add_font` retain their public naming and deduplication behavior.


## Data model

A `Presentation` holds a theme set, slide masters with their layouts, slides, sections, custom
shows, comments, media and document properties. Shapes are a tree (`ShapeKind`: preset or custom
geometry, picture, table, chart, group, connector, ink, media, SmartArt-as-group, and `Opaque` for
anything read from PPTX that DeckCraft doesn't model: its XML is kept and written back). Text
bodies hold paragraphs of runs with DrawingML properties; formatting resolves slide → layout →
master → theme at render time. Transitions live on slides; animations are the flat ordered list the
Animation Pane shows, rebuilt into PowerPoint's timing tree on save.

## Commands and frontends

Every user-visible action is a `CommandSpec` (id, label, ribbon/menu place, shortcut, params doc,
`enabled`, `run`) in `crates/engine/src/cmd/*`. The UI, `deckcraft-cli run`, the JSON control
channel (`deckcraft --control PORT`, [control-protocol.md](control-protocol.md)) and MCP
([mcp.md](mcp.md)) all dispatch through `Session::execute`, so they behave identically.
Programmatic calls never open dialogs. Pointer gestures go through `Session::pointer`, keys through
`Session::key`.

## Rendering and the show

The renderer draws a slide to an RGBA pixmap on the CPU; the UI uploads it as an egui texture.
Transitions are layers of textured quads over the old and new slide images, or over their
backgrounds and contents rendered apart (Dynamic Content), from `anim::transition_frame`: 3-D
effects project cards through a perspective camera and `anim::layer_mesh` subdivides them so
textures stay straight; soft edges are per-corner opacities. The show renders the slides once per
transition and only composites cached textures each frame; `render::composite_transition` is the
CPU twin used by `deckcraft-cli render-transition` and the tests. The show and native presenter windows
use the framework's `WindowHost`; the web presenter popup is a `WindowLink` peer. Animation state per shape
comes from `anim::timeline` each frame. Animations ▸ Preview plays that same state on the editor
canvas for the current slide, then draws the slide at rest. PDF export renders each slide at print resolution and
overlays an invisible real-text layer with embedded font subsets.

### Text tab alignment and wrapping

Tab positions, the current cursor and the right edge share the text column's start-edge
coordinate system. Breaking and placement use the same absolute right edge (`x0 + avail`),
including paragraph indents and right margins. Explicit stops are sorted once and selected
by their configured positions before any clamping.

Beyond the right edge, right-aligned segments end at the margin. Center and decimal stops
also account for the segment width after their alignment point, keeping the whole segment
inside the margin when it fits without moving backward. Stops at or inside the edge keep
their alignment points, even when their suffix extends past the margin. Left stops beyond
the edge also clamp to it; default stops retain their regular grid.

Wrapping measures the following segment up to the next tab or line break. If its visible
text does not fit here but fits together with its tab on a fresh line, the tab moves with
it; trailing whitespace alone cannot trigger that move. Oversized segments still use
ordinary wrapping. The hanging-indent implicit stop applies only to LTR first lines, and
competes with explicit stops at their effective clamped positions. Fresh-line fit checks
never reuse that first-line-only stop.

## File I/O

- **PPTX** (`crates/pptx`): lenient reader (unknown parts skipped, malformed parts logged and
  ignored, sizes and depths bounded, zip bombs capped), writer that PowerPoint opens without
  repair. Unknown elements round-trip through `Opaque` and `raw_ext` fields.
- **PowerPoint 97–2003** (`crates/ppt`, import only): a compound-file reader (ported from
  FilmCraft), the persist directory and edit chain, and the OfficeArt drawings. Each main master
  becomes a master with the standard layouts, a title master a layout of it; text carries its
  formatting with the master's text styles resolved into it, and group children are placed in slide
  points. Every read is checked and every walk bounded. A `.ppt` opens without a save path.
- **Native** (`crates/format`): zip with `mimetype`, `presentation.json`, `media/<id>` and
  `chart-parts/<index>`. Chart relationships and payload references stay in the manifest; binary
  chart parts use bounded ZIP reads and share the media byte/item budgets. Earlier inline chart
  bytes still load and migrate on save; `.slidecraft` files from before the rename still open.
- Formats and their gaps: [file-format-parity.md](file-format-parity.md).

## Quality gates

`cargo xtask ci`: rustfmt check, clippy `-D warnings`, tests, layering, asset attribution
(`cargo xtask assets`), wasm32 check. CI runs it on Ubuntu for every PR and push to `main`;
macOS is built and tested by the release workflow only. Releases (pushes to `release`) build signed
macOS, Windows, Linux, FreeBSD and web artifacts.

## Revision history

| Date | Change | Summary |
|---|---|---|
| 2026-12-10 | minor | Document-local font registration is integrated into engine opens and recovery, with content reuse across repeated opens and private rendering aliases. Clipboard font imports share the paste undo boundary, match trimmed family names, and resolve notes through the destination notes master. Original editing/native/PPTX names and parity scores remain unchanged |
| 2026-11-30 | minor | PR #1671 merge: center/decimal tab clamping and visible-segment wrapping retain absolute-edge coordinates, binary-search stop selection and first-line hanging-indent behavior |
| 2026-11-12 | trivial | The `metafile` crate is gone: `render` reads EMF/WMF with craft-metafile from craft-libs |
| 2026-11-12 | trivial | The `bitstream`, `h264`, `hevc`, `vp9` and `av1` crates are gone: `media` decodes video with craft-video from craft-libs |
| 2026-11-11 | trivial | The `opus`, `ogg`, `isobmff` and `matroska` crates are gone: `media` uses craft-audio and craft-media from craft-libs |
| 2026-11-09 | minor | `ppt` crate (L3): PowerPoint 97–2003 `.ppt`/`.pot`/`.pps` import |
| 2026-10-18 | minor | Native chart payloads use referenced ZIP members and share media byte/item limits; old inline sidecars remain readable. Synthetic tests cover multi-megabyte layout, all shape owners, shared budgets, missing/corrupt members and invalid references. Scores and milestone scope unchanged |
| 2026-10-14 | minor | Community PR wave folded: one L2/L5/L6 row each; command registry 320 (`cmd!` registrations in `cmd/*`), 41 dialogs (titled in `dialogs.rs`), 202k lines, 24 crates (`metafile` added at L0), 1,641 tests. The per-PR rows below give the counts each PR saw on its own branch |
| 2026-10-14 | minor | Size and Position dialog (`shape.sizePosition`): position, size, rotation, scale and lock aspect in one undo step. 227 commands, 28 dialogs |
| 2026-10-14 | trivial | Command registry: 228 (`comment.next`, `comment.prev`) |
| 2026-10-14 | trivial | Photo Album dialog and `insert.photoAlbum` (227 commands, 28 dialogs) |
| 2026-10-14 | trivial | Edit Photo Album (`insert.photoAlbumEdit`) reopens the Photo Album dialog and re-flows those slides (228 commands, 28 dialogs) |
| 2026-10-14 | minor | Create New Theme Colors (`design.colors` with no params); command count stays 226 |
| 2026-10-14 | minor | Create New Theme Fonts (`design.fonts` with no params); command count stays 226 |
| 2026-10-14 | minor | Insert › Date and Time dialog (`insert.dateTime` with no keys). 28 dialogs; command count stays 226 |
| 2026-10-14 | minor | Command registry is 227 (`design.effects`). Dialogs stay 27. The test-count line stays 504 |
| 2026-10-14 | minor | Command registry counted at 236, including `master.preserve` and `master.placeholders`. Dialogs stay 27. The test-count line stays 504. The menu measurement and the d556ff9 snapshot still count 226 |
| 2026-10-13 | trivial | Animation preview draws the current slide's timeline on the editor canvas |
| 2026-10-14 | minor | Paragraph and Tabs dialogs; command registry 229; 29 dialogs |
| 2026-10-14 | minor | Font dialog; command registry 227; 28 dialogs |
| 2026-10-13 | minor | Transitions: perspective meshes, background/content parts, CPU compositor |
| 2026-10-10 | major | Created from the code on main (d556ff9) and AGENTS.md §4 |

The PDF writer dependency enables only `write`. Krilla handles serialization and simple-text
shaping for notes and footers; slide layout, rasterization, font selection, text mapping,
links and outlines remain app-owned. PDF embedding and all Hayro production dependencies
are disabled. Native builds enable parallel compression on the same pinned Krilla backend;
WASM keeps it disabled. Generated-PDF assertions use a std-only parser as a development dependency.
