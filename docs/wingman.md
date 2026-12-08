# Wingman in DeckCraft

Initially added in [PR#226](https://github.com/storytold/craft-ai-integrations/pull/226), so long as `../craft-ai-integrations/integrations/wingman/.cargo/editor.toml` exists, the build includes the wingman bridge, similar to how `craft-fonts` works when the adjacent folder is present for craft-related fonts' inclusion in the build, the ai-integrations layer must be cloned adjacently, the build will automatically include this layer thereafter.

From the directory containing this editor, run `git clone --branch feat/wingman https://github.com/CommanderTurtle/craft-ai-integrations.git craft-ai-integrations`. Then run `cargo build --release` inside the editor checkout. Without the integration, the same command builds the regular app.

Adding or removing the sibling checkout changes Cargo's dependency graph. Run that build once without `--locked` before using locked checks or packaging; keep the resulting local lockfile with that build configuration. Stock CI and release jobs remain stock unless their builder supplies the sibling checkout.

Enable **Show Wingman pane** in Preferences. With a presentation open, select **Wingman** on the ribbon; `@slide` adds the current slide to a request.

[DeckCraft tool guide](https://github.com/CommanderTurtle/craft-ai-integrations/blob/feat/wingman/integrations/wingman/editors/deckcraft/docs/wingman.md)
