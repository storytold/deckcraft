# Wingman

[Command index](wingman-commands.md) · [Capability map](wingman-parity.md)

Enable **Show Wingman pane** in Preferences, then select the labeled Wingman tile at the right of the ribbon with a presentation open. The tile stays available on the collapsed ribbon.

In Preferences → General, **Interface size** adjusts the whole editor, including Wingman, from 75% to 175% (100% is the default). Release the slider to preview the size. OK keeps it for the next launch; Cancel restores the opening size. This is separate from slide zoom.

Use `@presentation`, `@slide`, or `@selection` to include the live deck, slide, or selection in a request. Wingman can find text across slides, build slides, edit speaker notes, insert and style shapes, create charts with real data, add comments, and set transitions. Slide indices are zero-based. Edits use the same history as the ribbon.

For example: “On @slide, turn the quarterly figures into a column chart and put the source in the speaker notes.”

Configure an endpoint using the pane’s configuration button. The app stores `wingman.json` in its own settings directory; a Nightly profile uses its own copy. Use read-only access for inspection, and switch to edit access to change the document. A visual request captures the document page or slide, never the desktop.

Use the Arrange tools to duplicate an object, align its center or middle to the slide, distribute several shapes, or set their bounds in slide points. Inspect a shape or its formatting before editing. Tables, charts, diagrams, typography, design, master layouts and animation each have their own tools. **Attach picture…** holds one local image for this presentation; Wingman can insert it, replace a picture, or use it as a shape or slide background. The attachment stays local when used for placement. Use `@attachment` to include its name and size.

## Connection and access

**Open JSON** opens this profile’s `wingman.json`. Configure a chat-completions endpoint, then reload the models or choose **Find models**. Chat only sends no tools. Read only allows inspections; Read / write adds document edits. Read / write / MCP also makes explicitly connected external tools available. **Ask every time** is the initial approval policy. External actions do not become document Undo steps.

Type `@` for this editor’s context choices or `/help` for references. Use the arrow keys to select a suggestion, Tab to accept it, or Escape to dismiss it. In the composer, Ctrl+O toggles tool detail and Ctrl+T toggles reasoning. Use `/compact` to summarize earlier exchanges. **New** archives the current conversation for this session.
