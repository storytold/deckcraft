# Wingman

Enable **Show Wingman pane** in Preferences, then open the Wingman button at the right of the title bar with a presentation open.

Use `@presentation`, `@slide`, or `@selection` to include the live deck, slide, or selection in a request. Wingman can find text across slides, build slides, edit speaker notes, insert and style shapes, create charts with real data, add comments, and set transitions. Slide indices are zero-based. Edits use the same history as the ribbon.

For example: “On @slide, turn the quarterly figures into a column chart and put the source in the speaker notes.”

Configure an endpoint using the pane’s configuration button. The app stores `wingman.json` in its own settings directory; a Nightly profile uses its own copy. Use read-only access for inspection, and switch to edit access to change the document. A visual request captures the document page or slide, never the desktop.

