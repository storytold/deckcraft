# Wingman capability map — DeckCraft

[Guide](wingman.md) · [Command index](wingman-commands.md) · [Capability map](wingman-parity.md)

**Live references:** `@presentation`, `@slide`, `@selection`, `@attachment`. Type a reference in the composer to include it in the request.

| Editor workflow | What Wingman can do | Relevant tools |
| --- | --- | --- |
| Slides and notes | Inspect the active slide; add, reorder or duplicate slides and edit speaker notes. | `slide_inspect`, `slide_new`, `slide_notes` |
| Shapes and layout | Inspect bounds, position shapes, align to the slide and distribute objects. | `shape_inspect`, `shape_setBounds`, `arrange_align`, `arrange_distribute` |
| Tables and charts | Insert a table or chart, set its data and change the presentation. | `insert_chart`, `chart_data`, `chart_type`, `insert_table` |
| Review and timing | List comments and adjust an animation or transition. | `comment_list`, `animation_timing`, `transition_timing` |
| Pictures | Insert, replace or use the locally attached image as a background. | `picture_useAttachment` |

**Try it:** “Find the title on the active slide, duplicate the text box, align its center to the slide, then put a source in the speaker notes.”

## Maintaining the contract

From this checkout, run `cargo test --locked -p deckcraft-ui-egui --lib wingman`. The parity fixture compares this editor’s advertised tools with the command index and checks representative read/edit classifications. Update both when deliberately changing the contract. No provider, credentials, or sibling checkout is needed for the fixture.
