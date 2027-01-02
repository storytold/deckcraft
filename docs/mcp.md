# MCP server

`deckcraft-cli mcp` runs a Model Context Protocol server on stdio. Stdio request frames are
limited to 16 MiB, not counting the newline; oversized frames receive a JSON-RPC error and are
drained so the next request can still be handled. Invalid UTF-8 frames receive a parse error.

## Set up

Install the CLI from the repository root:

```sh
cargo install --path apps/deckcraft-cli --locked
```

This puts `deckcraft-cli` in the `bin` folder of Cargo's install root: `~/.cargo/bin` unless
`--root`, `CARGO_INSTALL_ROOT`, the `install.root` setting or `CARGO_HOME` says otherwise.

On Windows the binary is `deckcraft-cli.exe`. Without installing, `cargo build --release -p
deckcraft-cli` builds it as `target/release/deckcraft-cli`; give the client that file's full path
instead.

You don't run the server yourself: your MCP client starts it, as a stdio server, by the binary's
full path. There are two setups.

### In the open window

The agent works in the DeckCraft window you have open, and you watch it.

1. In DeckCraft, turn on **Preferences › AI Integrations › Let AI agents use this window** (off by default).
   The window then serves agents on `127.0.0.1`, with a token only your user account can read, and
   publishes where in `agent-connection.json` in its settings folder. Turning it off stops that at
   once. **Allow Agent Control** on the same page (on by default) is a veto: off, no agent gets in
   either way. **Control Port** picks the port (0 is any free port). Only you change these: requests
   and simulated clicks or keys from an agent or a `--control` client can't.
2. Register `mcp` with both automation roots, folders that hold the window's agent folders
   (`Documents/ArtCraft/Agents/DeckCraft` unless set otherwise):

```json
{"mcpServers": {"deckcraft": {"command": "/home/you/.cargo/bin/deckcraft-cli",
  "args": ["mcp", "--automation-read-root", "/home/you/Documents/ArtCraft/Agents/DeckCraft", "--automation-write-root", "/home/you/Documents/ArtCraft/Agents/DeckCraft"]}}}
```

`mcp` refuses to start without both `--automation-read-root` and `--automation-write-root`,
whatever the window's agent settings are. The server finds the window through
`agent-connection.json` on every tool call, so the configuration holds no port and no token, and a
window opened later is found too. Files the window opens, saves and exports for agents must lie in
the agent folders (the `agent_folders` tool names them); the person at the keyboard is not
confined. The window gets the calls only while its agent folders lie inside the roots: otherwise
the session says so on stderr and works without a window inside the roots.

While DeckCraft is closed, `mcp` follows the saved closed-app choice (*When DeckCraft is closed*,
which Preferences › AI Integrations shows with the suite's `AI-MCP` flag; start DeckCraft unless set
otherwise), and `--when-closed launch|headless|error` overrides it for the session:

- `launch` starts DeckCraft, which needs the desktop app installed beside `deckcraft-cli` (as an
  installed DeckCraft has it). `cargo install` of the CLI alone puts no app there: the call then
  answers with an error that asks to open DeckCraft, so open it yourself first.
- `headless` works without a window, opening and saving files only inside the roots.
- `error` answers with an error that asks to open DeckCraft.

A session that went headless stays headless, so its documents don't move under the agent. With
*Let AI agents use this window* off, `mcp` never uses the window and works headless inside the
roots.

With the suite's `AI-MCP` flag on, the ArtCraft Launcher's *Settings › AI agents* switch decides
instead of *Let AI agents use this window*, and Preferences › AI Integrations shows the agent folders and the
closed-app choice.

#### `--connect PORT`

`mcp --connect PORT` works in the window that takes agents on `PORT` (the port Preferences › AI
Integrations › Control Port picks, or the one the window took), inside the agent folders the window
keeps agents to, and needs no roots of its own:

```json
{"mcpServers": {"deckcraft": {"command": "/home/you/.cargo/bin/deckcraft-cli", "args": ["mcp", "--connect", "7990"]}}}
```

It refuses to start, and says why, when no window takes agents on that port: when *Let AI agents
use this window* is off, when the window serves agents on another port, and for a DeckCraft started
with `deckcraft --control PORT`, which keeps agents inside no folders. With roots given as well,
the window's agent folders must lie inside them. `--connect` takes neither `--headless`, `--sample`
nor `--when-closed`.

### Without a window

Give a folder the agent may read from and one it may write to:

```json
{"mcpServers": {"deckcraft": {"command": "/home/you/.cargo/bin/deckcraft-cli",
  "args": ["mcp", "--headless", "--automation-read-root", "/work/project", "--automation-write-root", "/work/project/out"]}}}
```

The server then runs headless (no window), opens files only inside the read root and saves and
exports only inside the write root ([Confining file access](#confining-file-access)); both must be
existing folders. Without both roots, `mcp --headless` refuses to start, as plain `mcp` does.

## `deckcraft-cli app` and `--control`

`deckcraft-cli app --port PORT --control-token-file PATH COMMAND` drives a DeckCraft started with
`--control PORT --control-token-file PATH` ([control protocol](control-protocol.md)); `mcp` does
not, since nothing confines a `--control` window. A window started with `--control` serves only that
channel for the whole run; *Let AI agents use this window* doesn't change it. The client
authenticates with the app's per-launch token. Alternatively, use `--control-token TOKEN`;
`DECKCRAFT_CONTROL_TOKEN` and `DECKCRAFT_CONTROL_TOKEN_FILE` supply fallbacks when their
corresponding flags are absent.

`app` uses the framework's `ControlClient` for reply reading and framing, with a
256 MiB reply cap including the newline. CRLF is accepted. Unparseable or unterminated replies,
oversized replies and transport failures close the connection and report that the command may
or may not have run; they never cause a replay. Check the document before retrying a mutation.
Before sending another request, an unusable connection (including unsolicited buffered or socket
bytes) is replaced and authenticated again. Large image replies must fit this budget; render
to a file or use a smaller scale when necessary.

Regression coverage for #718 includes the framework trials in
craft-libs' `crates/automation/src/client_tests.rs`: `replies_are_matched_by_id`,
`a_reply_cut_off_before_its_newline_is_a_lost_reply` and
`an_unasked_line_makes_the_connection_unusable_before_sending`. DeckCraft's
`crates/mcp/src/backend.rs` keeps `lost_reply_is_not_resent` and
`connection_closed_before_the_call_is_retried` to guard its replay and reconnect policy.

## Confining file access

The two flags keep the agent to the folders you give it. Repeat either flag to allow access to more
folders:

- Every file a command reads must lie inside the **read root**: `open_presentation` and
  `file.open`, and `insert_picture`, `insert.picture`, `picture.change`, `insert.audio` and
  `insert.video` with a `path`. Pictures, audio and video are copied into the deck when they are
  inserted, so playing them later reads nothing from disk.
- Every file a command writes must lie inside the **write root**: `save_presentation`, `export`
  (every format, and every slide of an image export), `file.save`, `file.saveAs`, `file.export`,
  and `render_slide` with a `path`, plus the `.saving` temporary file a save goes through.
- Read and write access are separate. Give the same folder twice for both; a root left out grants
  none of its access. `mcp` needs both flags (`--connect PORT` excepted), so it refuses to start
  with one alone.
- A path is made absolute against the server's working directory, then its links are followed: a
  file (or folder) link that leads out of a root is outside it. For a file that doesn't exist yet,
  its nearest existing folder's links are followed and the rest must be plain names, so `..` below a
  folder that doesn't exist is refused, as is a link that leads nowhere (writing through it would
  create its target). The result is compared with the root by whole folder names: `/work2/x` is not
  inside `/work`. On Windows names are compared exactly after what exists is resolved to its real case (so `OUT\x` reaches the root `out` on an ordinary volume, but not in a case-sensitive folder), and device names (`CON`, `NUL`, `COM1`, `COM¹`..., also followed by an extension or a colon) are refused.
  A network path (`\\server\share\...`, `\\?\UNC\...`, WebDAV's `\\host@SSL\share\...`), a device path (`\\.\...`) or a
  verbatim path that isn't a disk (a volume by its `\\?\Volume{…}` name is local) is refused by its name before anything looks it up, since looking it up would
  contact that host, unless a root is on the same server and share (or the same verbatim prefix). A link whose
  target is one of those is refused from the link's text, before it is followed (the same exception for a root's own share applies). A target that starts with one separator and has no drive letter, or has a drive letter without a root (`C:remote`), is refused from the link's text too. On Windows a name that ends in a period or a space, in a path or as a link's target, is refused too, since Windows trims it where it looks a name up. The check and the open are two steps on a name, so a link put in place during the check, or between it and the use, is not seen: this is a known residual risk of path-based confinement, and closing it means opening every folder by a handle and working relative to it. Until then, reduce what such a link can reach (if a root is itself on a share, keep access to that server and block the others): block every SMB transport the machine or account that runs the server can use (TCP 445 by default, SMB over QUIC on UDP 443, and any alternative port) and WebDAV; on Windows 11 24H2 or later disable the policy "Enable SMB over QUIC" under Network > Lanman Workstation, or run `Set-SmbClientConfiguration -EnableSMBQUIC $false`, with no server on its exception list; and set "Restrict NTLM: Outgoing NTLM traffic to remote servers" to deny, with no exceptions listed. That last policy is machine-wide: it affects every application on the host, so check for other NTLM-dependent applications before enabling it, and it stops NTLM only, not Kerberos and not the connection itself. A drive letter mapped to a network share counts as a local disk, so map none in the account that runs the server. That account also needs to be able to look at every folder above a root: where it can't, the path is refused.
- A refused path is an ordinary tool error the agent can read and correct, for example
  `automation path rejected: outside the write root /work/project/out: /etc/x.pptx` or
  `automation filesystem access is not granted: write authority is absent: /work/project/out/x.pptx`.
- The roots must be existing folders; a missing one stops the server with an error. Repeat either flag
  to allow access to another folder; both `--flag <dir>` and `--flag=<dir>` forms work.

The flags confine the in-process server. The open window confines its agent requests to its own
agent folders, so `mcp` uses it only while those lie inside the roots, and `mcp --connect PORT`
with roots refuses a window whose folders don't. A running app started with `deckcraft --control`
is not confined, so `mcp` never drives one. `--sample` is the operator's own choice and is opened
before the roots apply.

What the roots do not cover: commands that take no path still read and change the open deck, and
`inspect_document` and `inspect_slide` return it. The system font scan and the app's own recovery
folder are fixed paths, not agent input, and are not checked. Anything that reads or writes a path
goes through one place in the engine (`io::read_file` and `io::write_file`); a test keeps the rest of the
engine from touching the file system on its own.

The checks hold for every thread of the server process. A path is checked, then opened: another
program that swaps a link in between can still win that race, so the roots keep an agent to the
files it was given rather than guarding against other software on the computer.

## Tools

| Tool | What it does |
|---|---|
| `list_commands` | Every command (id, label, menu, shortcut, params doc), optionally filtered |
| `run_command` | Run one command: `{command, params}` — every menu item, ribbon button and gesture is a command |
| `batch` | Run several commands in order and stop at the first error |
| `new_presentation`, `open_presentation`, `save_presentation`, `export` | Files: native `.deckcraft`, PowerPoint `.pptx`, PDF (slides, notes pages, handouts), PNG/JPEG, outline, animated GIF (size, seconds per slide, loop, slides) |
| `inspect_document`, `inspect_slide` | Structure of the deck / one slide (shapes, text, placeholders, animations) |
| `list_presentations` | The open presentations: index, title, path (null when untitled), dirty, active |
| `render_slide` | A slide as an image the model can look at |
| `add_slide`, `go_to_slide` | Slides by layout |
| `add_shape`, `add_text_box`, `set_text` | Shapes and text |
| `insert_picture`, `insert_table`, `insert_chart` | Content |
| `select`, `pointer`, `select_tool`, `key`, `type_text` | The same selection, mouse and keyboard paths as the UI |
| `screenshot` | The whole window, UI included (open window) |
| `call_app` | Any [control protocol](control-protocol.md) method (open window) |
| `agent_folders` | Where the app opens and saves files for agents (`read_folder`, `write_folder`) |

A tool refuses an argument that is not in its schema (`insert_chart: unknown argument "data" (expected: categories, h, series, title, type, w, x, y)`). Keys inside `run_command`'s `params` are that command's parameters.

Useful commands for building decks: `slide.new {layout, title, body}`, `shape.insert {preset,
rect, text}`, `shape.connect {from, to, preset}`, `shape.freeform {points, closed, smooth}`,
`shape.merge {op, ids}`, `format.*`, `design.theme`, `transition.set`, `animation.set`,
`chart.*` (`chart.options {textColor}` colours a chart's title, axes, legend and labels), `table.*`, `file.export {path, layout}` (PDF) or `{path, width, secondsPerSlide, loop}`
(GIF). `deckcraft-cli describe COMMAND` prints any
command's parameters.

`add_slide` and `slide.new` reject nonempty text when the layout has no matching placeholder.
For example, Blank accepts neither title nor body text, and Title Only accepts just a title.
The error identifies the unsupported field and no slide is added. Empty strings are allowed.
