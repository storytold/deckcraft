//! Agents in the open window: while the person lets agents use DeckCraft, the window serves its
//! control channel to agents on loopback. With the suite's `AI-MCP` flag the ArtCraft Launcher's
//! *Settings › AI agents* switch decides; without it Preferences › AI Integrations › Allow Agent
//! Control (off by default) does.
//!
//! The switch, the control server, its token and the connection file `deckcraft-cli mcp` finds the
//! window by are the framework's (`craft::automation::agents::AgentSwitch` and `AgentLink`).
//! DeckCraft supplies its agent settings (saved by `app.agents`), answers the requests with its own
//! control methods ([`crate::control`]) and confines every file they open or save to the agent
//! folders: those set in Preferences › AI Integrations, or `Documents/ArtCraft/Agents/DeckCraft`
//! for an empty one. Without a folder of a kind, that kind of access is refused.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use craft::automation::agents::{AgentLink, AgentLinkStatus, AgentSettings, AgentSwitch, LinkProblem};
use craft::automation::control::ControlChannel;
use craft::ui::runtime::windows::WindowHost;
use deckcraft_engine::file_access::{self, AutomationRoots};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::SlideApp;

/// The id the ArtCraft Launcher's app list names DeckCraft by (its catalog id).
pub const LAUNCHER_APP_ID: &str = "deckcraft";
/// The app's name in messages and its default agent folder (`Documents/ArtCraft/Agents/DeckCraft`).
pub const APP_NAME: &str = "DeckCraft";
/// The id of the Preferences page of the agent settings, and the key they sit under in its draft.
pub const PAGE: &str = "integrations";
/// The page's title in Preferences, as PhotoCraft names it.
pub const PAGE_TITLE: &str = "AI Integrations";

/// The saved key of DeckCraft's own consent ([`AgentPrefs::connect_agents`]).
pub const CONNECT_AGENTS: &str = "connectAgents";

/// The agent settings DeckCraft saves (`agents.json`): the framework's, flat, and DeckCraft's own
/// consent.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AgentPrefs {
    #[serde(flatten)]
    pub settings: AgentSettings,
    /// Without the suite's `AI-MCP` flag, agents may use the open window: it serves its control
    /// channel on loopback for plain `deckcraft-cli mcp`, and starts or stops it at once when this
    /// changes. Off by default; Preferences shows it as *Let AI agents use this window* (Allow Agent Control is the framework's veto, a setting of its own). With the flag the
    /// ArtCraft Launcher's switch decides instead.
    pub connect_agents: bool,
}

/// Saves the agent settings where `deckcraft-cli mcp` reads them; `Err` says why it couldn't.
pub type SaveFn = Box<dyn Fn(&AgentPrefs) -> Result<(), String>>;

/// The agents link of the open window.
pub struct Agents {
    /// The link; `None` while the launch options (`--control`) manage the control channel.
    link: Option<AgentLink>,
    /// The status shown while the launch options manage the control channel.
    launch: AgentLinkStatus,
    switch: AgentSwitch,
    prefs: AgentPrefs,
    save: SaveFn,
    default_folder: Option<PathBuf>,
}

impl Agents {
    /// The link for the window, keeping its token and connection file in `settings_dir` and naming
    /// `app` (the version string) in the connection file, following `switch` with the saved
    /// `settings`; `save` stores the settings when `app.agents` changes them.
    pub fn new(settings_dir: Option<PathBuf>, app: String, switch: AgentSwitch, settings: AgentSettings, save: SaveFn) -> Self {
        Self {
            link: Some(AgentLink::new(settings_dir, app)),
            launch: AgentLinkStatus::default(),
            switch,
            prefs: AgentPrefs { settings, connect_agents: false },
            save,
            default_folder: craft::control::agents::default_folder(APP_NAME),
        }
    }

    /// The window was started with `--control`, listening on `port` (none when it couldn't): that
    /// channel serves the whole run, the link stays off and Preferences says the launch options
    /// manage it.
    pub fn launched_with_control(mut self, port: Option<u16>) -> Self {
        self.link = None;
        self.launch.port = port;
        self.launch.launch_flags = true;
        self
    }

    /// DeckCraft's own consent as saved ([`AgentPrefs::connect_agents`]).
    pub fn with_connect_agents(mut self, on: bool) -> Self {
        self.prefs.connect_agents = on;
        self
    }

    /// `default` replaces the default agent folder (tests).
    pub fn with_default_folder(mut self, default: Option<PathBuf>) -> Self {
        self.default_folder = default;
        self
    }

    /// The saved agent settings.
    pub fn settings(&self) -> &AgentSettings {
        &self.prefs.settings
    }

    /// The saved agent settings with DeckCraft's own consent.
    pub fn prefs(&self) -> &AgentPrefs {
        &self.prefs
    }

    /// Where the link stands, for Preferences and `ui.inspect`.
    pub fn status(&self) -> &AgentLinkStatus {
        self.link.as_ref().map_or(&self.launch, AgentLink::status)
    }

    /// The suite's `AI-MCP` flag: the launcher's switch decides, and Preferences shows its state.
    pub fn mcp_flag(&self) -> bool {
        self.switch.mcp_flag()
    }

    /// Whether the person lets agents use DeckCraft now: with the `AI-MCP` flag the launcher's
    /// switch, without it Let AI agents use this window ([`AgentPrefs::connect_agents`]).
    pub fn allowed(&self) -> bool {
        self.switch.allows(self.prefs.connect_agents)
    }

    /// Saves `prefs`; the link applies them on the next pass.
    fn set(&mut self, prefs: AgentPrefs) -> Result<(), String> {
        (self.save)(&prefs)?;
        self.prefs = prefs;
        Ok(())
    }
}

/// What agent requests may open and save with `settings`: the agent folders (`default` for an empty
/// setting), or nothing. `Err` says why a folder can't be used.
fn roots_for(settings: &AgentSettings, default: Option<&Path>) -> Result<Arc<AutomationRoots>, String> {
    let folders = settings.folders_with(default);
    let read: Vec<PathBuf> = folders.read.into_iter().collect();
    let write: Vec<PathBuf> = folders.write.into_iter().collect();
    Ok(AutomationRoots::new(&read, &write)?.unwrap_or_else(AutomationRoots::none))
}

/// Once a frame, before the control requests are drained: brings the link in line with the
/// launcher's switch and the saved settings. The control server starts, moves or stops; while it
/// runs, its requests are the app's control channel and run inside the agent folders
/// ([`SlideApp::drain_control`]).
pub(crate) fn sync(app: &mut SlideApp, ctx: &egui::Context) {
    let Some(agents) = app.agents.as_mut() else { return };
    let allowed = agents.allowed();
    let Some(link) = agents.link.as_mut() else { return };
    let update = link.sync(allowed.then_some(&agents.prefs.settings), &WindowHost::of(ctx));
    if update.stopped {
        app.control = None;
    }
    if let Some(requests) = update.requests {
        app.control = Some(ControlChannel::new(requests));
    }
    if !update.changed {
        return;
    }
    app.control_roots = Some(if link.status().port.is_none() {
        AutomationRoots::none()
    } else {
        // Opened only when something changed: the default folder is created on the way.
        roots_for(&agents.prefs.settings, agents.default_folder.as_deref()).unwrap_or_else(|e| {
            link.note(LinkProblem::App(format!("Agents can't open or save files: {e}")));
            AutomationRoots::none()
        })
    });
}

/// The keys `app.agents` takes.
const KEYS: [&str; 6] = ["controlPort", "readRoot", "writeRoot", "whenAppClosed", "allowAgentControl", CONNECT_AGENTS];

/// The person's change of the agent settings of Preferences › AI Integrations (the page's Apply and
/// OK), and what `app.agents` answers: the settings, the link's status and the launcher's switch.
/// `{controlPort?, readRoot?, writeRoot?, whenAppClosed?, connectAgents?}` changes and saves those
/// settings first (`connectAgents` is Let AI agents use this window, which counts without the `AI-MCP` flag).
/// Control requests reach it only through [`request`], which never changes them. Agents can't change them: their requests run confined to the agent folders, and
/// widening those is the person's choice.
pub(crate) fn command(app: &mut SlideApp, p: &Value) -> Result<Value, String> {
    let Some(agents) = app.agents.as_mut() else {
        return Err("agents can't use this window: it keeps no preferences (DECKCRAFT_NO_PREFS), or it is a nightly".into());
    };
    if let Some(given) = p.as_object().filter(|o| !o.is_empty()) {
        if let Some(unknown) = given.keys().find(|k| !KEYS.contains(&k.as_str())) {
            return Err(format!("unknown agent setting `{unknown}` ({})", KEYS.join(", ")));
        }
        if file_access::current().is_some() {
            return Err(format!("agents can't change the agent settings: the person sets them in Preferences › {PAGE_TITLE}"));
        }
        let mut next = serde_json::to_value(agents.prefs()).map_err(|e| e.to_string())?;
        if let Some(next) = next.as_object_mut() {
            next.extend(given.clone());
        }
        let next: AgentPrefs = serde_json::from_value(next).map_err(|e| format!("bad agent setting: {e}"))?;
        if next.settings.control_port > u32::from(u16::MAX) {
            return Err(format!("controlPort must be 0 to {}, not {}", u16::MAX, next.settings.control_port));
        }
        // A `--control` client may click Preferences too, and a consent it gave would outlive its run.
        let current = agents.prefs();
        if agents.link.is_none()
            && (next.connect_agents != current.connect_agents || next.settings.allow_agent_control != current.settings.allow_agent_control)
        {
            return Err("DeckCraft was started with --control: start it normally to change who may use this window".into());
        }
        agents.set(next)?;
    }
    Ok(json!({"settings": agents.prefs(), "status": agents.status(), "allowed": agents.allowed(), "mcpFlag": agents.mcp_flag()}))
}

/// `app.agents` over a control channel (the agent link or `--control`): the settings, the link's
/// status and the switch. A change is refused whatever the channel, so no client can grant itself
/// agent access or keep it: Let AI agents use this window, Allow Agent Control, the port and the folders are the person's to set,
/// in Preferences.
pub(crate) fn request(app: &mut SlideApp, p: &Value) -> Result<Value, String> {
    if p.as_object().is_some_and(|o| !o.is_empty()) {
        return Err(format!("a control request can't change the agent settings: the person sets them in Preferences › {PAGE_TITLE}"));
    }
    command(app, &json!({}))
}

/// What Preferences' Agents page needs: the saved settings, the link's status and the suite's
/// `AI-MCP` flag; `None` when the window lets no agents in.
pub(crate) fn page_state(app: &SlideApp) -> Option<(AgentPrefs, AgentLinkStatus, bool)> {
    let agents = app.agents.as_ref()?;
    Some((agents.prefs().clone(), agents.status().clone(), agents.mcp_flag()))
}

#[cfg(test)]
mod tests;
