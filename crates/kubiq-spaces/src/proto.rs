//! The message family between the interface and the host half. Plain data only.
//!
//! `kubiq-proto` carries it as the space family of its messages: every message
//! carries the instance, and a surface message carries the surface.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::canvas;
use crate::html_stats::HtmlStats;
use crate::manifest::Manifest;
use crate::permissions::{Grant, PermissionRow};
use crate::work::{Progress, WorkOp, WorkReply};

pub type InstanceId = u64;

/// Interface to host.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "t", rename_all = "camelCase")]
pub enum Request {
    /// Open a space from a folder or from a `.kubiqspace` package.
    Open {
        instance: InstanceId,
        path: String,
        /// The id of the project that the space opens in. `$project` and the rules of the
        /// settings come from it, and it stays the same while the space is open. A space with
        /// `scope = "app"` uses none of it.
        #[serde(default)]
        project: Option<String>,
    },
    /// The settings changed. Each instance compares them with what it runs under. One that lost or
    /// gained a scope starts again, and one that is off stops.
    Rules,
    /// The answer to `Event::Consent`. The space starts after it.
    Consent {
        instance: InstanceId,
        grants: Vec<Grant>,
        remember: bool,
    },
    /// Show every ask again with its answer, so that a person can change it. `Event::Consent`
    /// follows, and the answer to it reloads the space. `open: false` closes the card with no change.
    /// The runtime in use goes on until then.
    Permissions {
        instance: InstanceId,
        open: bool,
    },
    Close {
        instance: InstanceId,
    },
    /// Build a new runtime from the source. The old one runs until the new one has loaded.
    Reload {
        instance: InstanceId,
    },
    /// An A2UI action or component event.
    Action {
        instance: InstanceId,
        surface: String,
        component: String,
        name: String,
        context: Value,
    },
    /// Two-way input: a control wrote `value` at `pointer` of the surface's data model.
    Input {
        instance: InstanceId,
        surface: String,
        pointer: String,
        value: Value,
    },
    Canvas {
        instance: InstanceId,
        surface: String,
        event: canvas::CanvasEvent,
    },
    /// The user closed, chose or resized a panel.
    Layout {
        instance: InstanceId,
        change: LayoutChange,
    },
    Command {
        instance: InstanceId,
        id: String,
    },
    /// The answer to `Event::Dialog`. `None` is a cancel.
    Answer {
        instance: InstanceId,
        dialog: u64,
        value: Option<Value>,
    },
    /// The answer to `Event::Pick`. An empty list is a cancel. Only the window of the user sends it.
    Picked {
        instance: InstanceId,
        pick: u64,
        chosen: Chosen,
        /// Keep it for this space. It counts where [`PickWhat::keeps`] says so. Without it, the
        /// selection holds until the space closes.
        #[serde(default)]
        remember: bool,
        /// The answer to [`PickWhat::Setup`], in place of `chosen`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        setup: Option<Box<Setup>>,
    },
    /// Take back one of the instances that the user selected for the space, or a secret. `key` is
    /// [`Held::key`]. The next call that uses it is refused.
    Unpick {
        instance: InstanceId,
        key: String,
    },
    /// The console's prompt: evaluate inside the running instance.
    Eval {
        instance: InstanceId,
        source: String,
        /// Whoever waits for the answer. `Event::Evaluated` gives it back, beside the console line.
        #[serde(default)]
        ask: Option<u64>,
    },
    /// An agent calls a function of [`Channel::functions`]. `Event::Called` has the answer.
    Call {
        instance: InstanceId,
        ask: u64,
        function: String,
        args: Value,
        /// The name of the agent, for the script and the console.
        agent: String,
    },
    /// The palette, for pages and for `ui.theme`. Token name to `#rrggbb`.
    Theme {
        dark: bool,
        tokens: BTreeMap<String, String>,
    },
    /// Frame mode only: the size an HTML surface is drawn at, in logical pixels, and the scale.
    HtmlSize {
        instance: InstanceId,
        surface: String,
        w: u32,
        h: u32,
        scale: f32,
    },
    /// Frame mode only: a pointer or key event for the page.
    HtmlInput {
        instance: InstanceId,
        surface: String,
        input: HtmlInput,
    },
    /// What the view of an NSH surface says to the program.
    Nsh {
        instance: InstanceId,
        surface: String,
        said: crate::nsh::Said,
    },
    /// Everything about the instance, for the inspector: answered with `Event::Inspect`.
    Inspect {
        instance: InstanceId,
    },
    /// The same for an agent, answered with an `Event::Inspect` that has this `ask`. It changes
    /// nothing that a window watches. The numbers of the pages come with a second look, because
    /// nobody counts them before the first one.
    Look {
        instance: InstanceId,
        ask: u64,
    },
    /// Report `Event::Stats` each second from now on, also when nothing happened, and with the
    /// counts of the heap when `heap` is set. A panel that shows the numbers sends it while it is
    /// open, and sends it with both off when it closes.
    Watch {
        instance: InstanceId,
        #[serde(default)]
        on: bool,
        #[serde(default)]
        heap: bool,
    },
    /// Something about the files of spaces, open or not. `Event::Work` answers with the same ticket.
    Work {
        ticket: u64,
        /// The id of the project whose own spaces are on the list too.
        #[serde(default)]
        project: Option<String>,
        op: WorkOp,
    },
    /// Stop the publish of this ticket. Its `Event::Work` answers `WorkReply::Cancelled`, unless
    /// the package is on its way into the registry. A ticket that does not run does nothing.
    CancelWork {
        ticket: u64,
    },
}

/// Host to interface.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "t", rename_all = "camelCase")]
pub enum Event {
    /// The manifest was read. Sent before the script runs, and again after a reload.
    Opened {
        instance: InstanceId,
        manifest: Box<Manifest>,
        source: Source,
        /// The fingerprint of the key that signed the package. `None` for a folder and for a package
        /// with no signature. It says that two versions have one author, not who that is.
        #[serde(default)]
        signer: Option<String>,
        /// Kubiq keeps a secret for this code, so there is something to remove also when the
        /// manifest asks for nothing.
        #[serde(default)]
        keeps: bool,
    },
    /// The space asks for permissions that nobody has answered yet.
    Consent {
        instance: InstanceId,
        rows: Vec<PermissionRow>,
        /// Requests go through a proxy, which finds the address behind a name by itself. The check
        /// that a name does not lead to this machine cannot run then, and the card says so.
        #[serde(default)]
        proxy: bool,
        /// The instances that the user selected for this space before, and the secrets that it has.
        #[serde(default)]
        held: Vec<Held>,
    },
    /// The runtime has evaluated the entry module. `ms` is the load time.
    Ready {
        instance: InstanceId,
        ms: u64,
        reload: bool,
    },
    Layout {
        instance: InstanceId,
        layout: Layout,
    },
    /// An A2UI envelope: `createSurface`, `updateComponents`, `updateDataModel` or `deleteSurface`.
    A2ui {
        instance: InstanceId,
        surface: String,
        envelope: Value,
    },
    Canvas {
        instance: InstanceId,
        surface: String,
        ops: Vec<canvas::Op>,
    },
    /// An NSH surface exists, or its view is another one. The first module is the view. An interface
    /// without NSH says so in the place of the surface.
    Nsh {
        instance: InstanceId,
        surface: String,
        modules: Vec<crate::nsh::Module>,
        data: Value,
        #[serde(default)]
        look: crate::nsh::Look,
    },
    /// What the program says to the view of an NSH surface.
    NshTold {
        instance: InstanceId,
        surface: String,
        told: crate::nsh::Told,
    },
    /// An HTML surface exists. `url` is on the loopback origin.
    Html {
        instance: InstanceId,
        surface: String,
        url: String,
        /// The script asked for a browser in the window, and the user allowed it. An interface that
        /// has none sends `Request::HtmlSize`, and gets pictures.
        #[serde(default)]
        live: bool,
    },
    /// Frame mode only: a picture of an HTML surface, as PNG, with its size in logical pixels.
    HtmlFrame {
        instance: InstanceId,
        surface: String,
        w: u32,
        h: u32,
        #[serde(with = "picture")]
        png: std::sync::Arc<Vec<u8>>,
    },
    SurfaceClosed {
        instance: InstanceId,
        surface: String,
    },
    Commands {
        instance: InstanceId,
        commands: Vec<Command>,
    },
    /// Items for the space's status line.
    Status {
        instance: InstanceId,
        items: Vec<StatusItem>,
    },
    Toast {
        instance: InstanceId,
        tone: canvas::Tone,
        text: String,
        /// A toast with the id of one on the screen replaces it.
        #[serde(default)]
        id: Option<String>,
    },
    /// Put a text on the clipboard. The host sent it in a step that a person started.
    Clipboard {
        instance: InstanceId,
        text: String,
    },
    /// Open a file of the project in the editor of Kubiq. `path` is relative to the project and
    /// plain ([`crate::paths::normalize`]). The host sent it in a step that a person started.
    OpenFile {
        instance: InstanceId,
        path: String,
        #[serde(default)]
        line: Option<u32>,
    },
    /// Open a web page in the browser that the user selects. `url` is plain ([`crate::links::clean`]).
    /// The host sent it in a step that a person started, or for a click in a page.
    OpenLink {
        instance: InstanceId,
        url: String,
    },
    Dialog {
        instance: InstanceId,
        dialog: u64,
        spec: Dialog,
    },
    /// The space asks the user to select something in a dialog of Kubiq. `Request::Picked` answers.
    Pick {
        instance: InstanceId,
        pick: u64,
        ask: Box<PickAsk>,
    },
    /// The runtime that asked is gone, so nobody waits for the answer. The dialog closes.
    PickOver {
        instance: InstanceId,
        pick: u64,
    },
    Console {
        instance: InstanceId,
        line: ConsoleLine,
    },
    Stats {
        instance: InstanceId,
        stats: Stats,
    },
    Inspect {
        instance: InstanceId,
        value: Value,
        /// The `ask` of a `Request::Look`. A window has no such answer.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ask: Option<u64>,
    },
    /// The answer to a `Request::Eval` with an `ask`: the value as the console writes it, or the
    /// error. A promise answers when it settles.
    Evaluated {
        instance: InstanceId,
        ask: u64,
        ok: bool,
        text: String,
    },
    /// What the space has for agents now. It comes whole at each change.
    Channel {
        instance: InstanceId,
        channel: Channel,
    },
    /// The answer to a `Request::Call`: the value, or a text with the error when `ok` is false.
    Called {
        instance: InstanceId,
        ask: u64,
        ok: bool,
        value: Value,
    },
    /// An event of [`Channel::events`], for the agents that subscribed.
    Emitted {
        instance: InstanceId,
        event: String,
        data: Value,
    },
    /// The instance stopped. The interface keeps the surfaces and offers Reload.
    Crashed {
        instance: InstanceId,
        reason: String,
    },
    Closed {
        instance: InstanceId,
    },
    /// The answer to `Request::Work`. The error is a sentence for the user.
    Work {
        ticket: u64,
        result: Result<WorkReply, String>,
    },
    /// How far the publish of this ticket is. Each one comes before its `Event::Work`.
    WorkProgress {
        ticket: u64,
        progress: Progress,
    },
}

impl Request {
    /// Send it to another space.
    pub fn set_instance(&mut self, id: InstanceId) {
        match self {
            Request::Open { instance, .. }
            | Request::Consent { instance, .. }
            | Request::Permissions { instance, .. }
            | Request::Close { instance, .. }
            | Request::Reload { instance, .. }
            | Request::Action { instance, .. }
            | Request::Input { instance, .. }
            | Request::Canvas { instance, .. }
            | Request::Layout { instance, .. }
            | Request::Command { instance, .. }
            | Request::Answer { instance, .. }
            | Request::Picked { instance, .. }
            | Request::Unpick { instance, .. }
            | Request::Eval { instance, .. }
            | Request::Call { instance, .. }
            | Request::HtmlSize { instance, .. }
            | Request::HtmlInput { instance, .. }
            | Request::Nsh { instance, .. }
            | Request::Inspect { instance, .. }
            | Request::Look { instance, .. }
            | Request::Watch { instance, .. } => *instance = id,
            Request::Rules
            | Request::Theme { .. }
            | Request::Work { .. }
            | Request::CancelWork { .. } => {}
        }
    }

    /// The space that it is about.
    pub fn instance(&self) -> Option<InstanceId> {
        Some(match self {
            Request::Open { instance, .. }
            | Request::Consent { instance, .. }
            | Request::Permissions { instance, .. }
            | Request::Close { instance }
            | Request::Reload { instance }
            | Request::Action { instance, .. }
            | Request::Input { instance, .. }
            | Request::Canvas { instance, .. }
            | Request::Layout { instance, .. }
            | Request::Command { instance, .. }
            | Request::Answer { instance, .. }
            | Request::Picked { instance, .. }
            | Request::Unpick { instance, .. }
            | Request::Eval { instance, .. }
            | Request::Call { instance, .. }
            | Request::HtmlSize { instance, .. }
            | Request::HtmlInput { instance, .. }
            | Request::Nsh { instance, .. }
            | Request::Inspect { instance }
            | Request::Look { instance, .. }
            | Request::Watch { instance, .. } => *instance,
            Request::Theme { .. }
            | Request::Rules
            | Request::Work { .. }
            | Request::CancelWork { .. } => return None,
        })
    }

    /// The name of the variant, for a log that must not have what is in it.
    pub fn name(&self) -> &'static str {
        match self {
            Request::Open { .. } => "Open",
            Request::Rules => "Rules",
            Request::Consent { .. } => "Consent",
            Request::Permissions { .. } => "Permissions",
            Request::Close { .. } => "Close",
            Request::Reload { .. } => "Reload",
            Request::Action { .. } => "Action",
            Request::Input { .. } => "Input",
            Request::Canvas { .. } => "Canvas",
            Request::Layout { .. } => "Layout",
            Request::Command { .. } => "Command",
            Request::Answer { .. } => "Answer",
            Request::Picked { .. } => "Picked",
            Request::Unpick { .. } => "Unpick",
            Request::Eval { .. } => "Eval",
            Request::Call { .. } => "Call",
            Request::Theme { .. } => "Theme",
            Request::HtmlSize { .. } => "HtmlSize",
            Request::HtmlInput { .. } => "HtmlInput",
            Request::Nsh { .. } => "Nsh",
            Request::Inspect { .. } => "Inspect",
            Request::Look { .. } => "Look",
            Request::Watch { .. } => "Watch",
            Request::Work { .. } => "Work",
            Request::CancelWork { .. } => "CancelWork",
        }
    }
}

impl Event {
    /// The space that it is about.
    pub fn instance(&self) -> Option<InstanceId> {
        match self {
            Event::Opened { instance, .. }
            | Event::Consent { instance, .. }
            | Event::Ready { instance, .. }
            | Event::Layout { instance, .. }
            | Event::A2ui { instance, .. }
            | Event::Canvas { instance, .. }
            | Event::Html { instance, .. }
            | Event::HtmlFrame { instance, .. }
            | Event::Nsh { instance, .. }
            | Event::NshTold { instance, .. }
            | Event::SurfaceClosed { instance, .. }
            | Event::Commands { instance, .. }
            | Event::Status { instance, .. }
            | Event::Toast { instance, .. }
            | Event::Clipboard { instance, .. }
            | Event::OpenFile { instance, .. }
            | Event::OpenLink { instance, .. }
            | Event::Dialog { instance, .. }
            | Event::Pick { instance, .. }
            | Event::PickOver { instance, .. }
            | Event::Console { instance, .. }
            | Event::Stats { instance, .. }
            | Event::Inspect { instance, .. }
            | Event::Evaluated { instance, .. }
            | Event::Channel { instance, .. }
            | Event::Called { instance, .. }
            | Event::Emitted { instance, .. }
            | Event::Crashed { instance, .. }
            | Event::Closed { instance, .. } => Some(*instance),
            Event::Work { .. } | Event::WorkProgress { .. } => None,
        }
    }

    /// The name of the variant, for a log that must not have what is in it.
    pub fn name(&self) -> &'static str {
        match self {
            Event::Opened { .. } => "Opened",
            Event::Consent { .. } => "Consent",
            Event::Ready { .. } => "Ready",
            Event::Layout { .. } => "Layout",
            Event::A2ui { .. } => "A2ui",
            Event::Canvas { .. } => "Canvas",
            Event::Html { .. } => "Html",
            Event::HtmlFrame { .. } => "HtmlFrame",
            Event::Nsh { .. } => "Nsh",
            Event::NshTold { .. } => "NshTold",
            Event::SurfaceClosed { .. } => "SurfaceClosed",
            Event::Commands { .. } => "Commands",
            Event::Status { .. } => "Status",
            Event::Toast { .. } => "Toast",
            Event::Clipboard { .. } => "Clipboard",
            Event::OpenFile { .. } => "OpenFile",
            Event::OpenLink { .. } => "OpenLink",
            Event::Dialog { .. } => "Dialog",
            Event::Pick { .. } => "Pick",
            Event::PickOver { .. } => "PickOver",
            Event::Console { .. } => "Console",
            Event::Stats { .. } => "Stats",
            Event::Inspect { .. } => "Inspect",
            Event::Evaluated { .. } => "Evaluated",
            Event::Channel { .. } => "Channel",
            Event::Called { .. } => "Called",
            Event::Emitted { .. } => "Emitted",
            Event::Crashed { .. } => "Crashed",
            Event::Closed { .. } => "Closed",
            Event::Work { .. } => "Work",
            Event::WorkProgress { .. } => "WorkProgress",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Source {
    /// A folder under development: watched, reloaded on save.
    Folder,
    /// A verified `.kubiqspace` package: read-only.
    Package,
}

/// The logical layout. The interface maps it onto its own panels.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Layout {
    pub left: Option<Region>,
    pub centre: Option<Region>,
    pub right: Option<Region>,
    pub bottom: Option<Region>,
    /// Panels that the script opened in the docks of the window (`layout.dock`). They stand there in
    /// each mode of the window.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub docks: Vec<DockedPanel>,
}

/// A panel in the docks of the Kubiq window, on one side of it.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct DockedPanel {
    pub side: crate::manifest::Pane,
    pub panel: Panel,
    /// It grows each time that the script opens the panel or brings it to the front.
    pub raise: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Region {
    /// Width of a side region or height of the bottom one, in logical pixels.
    pub size: Option<f32>,
    /// More than one panel draws a tab strip.
    pub panels: Vec<Panel>,
    /// The id of the panel in front.
    pub active: Option<String>,
    /// Stacks of panels that share the region. When there are any, `panels` is empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<Region>,
    /// How the groups stand.
    pub direction: Direction,
    /// For a group: its part of the region, against the shares of the others. 1 is the usual one.
    pub share: Option<f32>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Direction {
    /// Side by side.
    #[default]
    Row,
    /// One below the other.
    Column,
}

impl Region {
    /// Every stack of panels in the region, with its path: `centre`, or `centre/0/1` in a split.
    pub fn stacks<'a>(&'a self, path: &str) -> Vec<(String, &'a Region)> {
        if self.groups.is_empty() {
            return vec![(path.to_string(), self)];
        }
        let inner = self.groups.iter().enumerate();
        inner
            .flat_map(|(i, g)| g.stacks(&format!("{path}/{i}")))
            .collect()
    }

    pub fn all_panels(&self) -> Vec<&Panel> {
        let stacks = self.stacks("");
        stacks.iter().flat_map(|(_, r)| &r.panels).collect()
    }

    /// Do `f` to every stack, and drop the groups that have no panel left.
    pub fn each_stack(&mut self, f: &mut dyn FnMut(&mut Region)) {
        if self.groups.is_empty() {
            return f(self);
        }
        for group in &mut self.groups {
            group.each_stack(f);
        }
        self.groups.retain(|g| !g.is_empty());
    }

    pub fn is_empty(&self) -> bool {
        self.panels.is_empty() && self.groups.is_empty()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Panel {
    pub id: String,
    pub title: String,
    pub icon: Option<String>,
    pub badge: Option<String>,
    /// The surface it draws.
    pub surface: String,
    pub closable: bool,
    /// Padding round an A2UI surface. A canvas and a page never have any.
    pub flush: bool,
    /// It stands in the docks of the Kubiq window, on the side of its region, and not in the space.
    /// `None` is for a script that does not say: a panel of a side region does, when the space has a
    /// centre, and one of the centre does not.
    pub dock: Option<bool>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum LayoutChange {
    Activate {
        panel: String,
    },
    Close {
        panel: String,
    },
    Resize {
        region: String,
        size: f32,
    },
    /// The groups of a split have new parts. `group` is the path of the split: `centre`, `centre/1`.
    Share {
        group: String,
        shares: Vec<f32>,
    },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Command {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub key: Option<String>,
    /// Puts the command before the others in the menu of the space.
    #[serde(default)]
    pub pinned: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct StatusItem {
    pub id: String,
    pub text: String,
    pub tone: canvas::Tone,
    pub icon: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Dialog {
    Confirm {
        title: String,
        #[serde(default)]
        text: String,
        #[serde(default)]
        ok: Option<String>,
        #[serde(default)]
        danger: bool,
    },
    Prompt {
        title: String,
        #[serde(default)]
        text: String,
        #[serde(default)]
        value: String,
        #[serde(default)]
        placeholder: String,
    },
}

/// What the user has to select. Kubiq writes the words of the dialog, and only `reason` is the
/// script's.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PickAsk {
    pub what: PickWhat,
    /// What a yes gives, in a sentence of the host.
    pub gives: String,
    /// Words of the script. The dialog shows them as such.
    #[serde(default)]
    pub reason: Option<String>,
    /// What there is to select. An answer names one of these. A file and a secret have none.
    #[serde(default)]
    pub candidates: Vec<Candidate>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PickWhat {
    Connection {
        provider: String,
    },
    Project,
    Agent,
    /// The answer is one path, or more for [`FileSelect::Files`].
    File {
        select: FileSelect,
        #[serde(default)]
        extensions: Vec<String>,
        /// The name that the save dialog starts with.
        #[serde(default)]
        name: Option<String>,
    },
    /// The user types a value that the space never sees. The answer is that value.
    Secret {
        name: String,
        #[serde(default)]
        label: Option<String>,
        hosts: Vec<String>,
    },
    Database,
    Store,
    /// A tab of the browser of Kubiq.
    Tab,
    /// Yes or no for one origin in the browser of Kubiq. Any text in the answer is the yes.
    Site {
        origin: String,
    },
    /// How to start an agent. The answer is a [`Setup`].
    Setup {
        start: Box<SetupAsk>,
    },
    /// Yes or no for a sign-in page in the browser of the user. After a yes the window opens `url`
    /// there, and then answers. Any text in the answer is the yes.
    SignIn {
        origin: String,
        /// It holds the state of the sign-in, so only the window of the user gets it.
        url: Quoted,
    },
    /// Yes or no for one step that a tool does next. Any text in the answer is the yes.
    Confirm {
        /// Words of Kubiq about the step.
        title: String,
        /// What runs or changes, whole. It is not from Kubiq.
        body: Quoted,
        verb: Verb,
    },
}

impl PickWhat {
    /// Can the user tick "Remember for this space"?
    pub fn keeps(&self) -> bool {
        match self {
            PickWhat::Connection { .. }
            | PickWhat::Project
            | PickWhat::Database
            | PickWhat::Store
            | PickWhat::Site { .. }
            | PickWhat::Setup { .. } => true,
            PickWhat::Agent
            | PickWhat::File { .. }
            | PickWhat::Secret { .. }
            | PickWhat::Tab
            | PickWhat::SignIn { .. }
            | PickWhat::Confirm { .. } => false,
        }
    }
}

/// The word of the button of a confirm.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Verb {
    Run,
    Apply,
}

/// A text of a script for the user. It can hold data of the user, so its `Debug` says only its size.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq)]
#[serde(transparent)]
pub struct Quoted(pub String);

impl std::fmt::Debug for Quoted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Quoted({})", self.0.len())
    }
}

/// An agent that a script wants to start.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct SetupAsk {
    pub prompt: Quoted,
    pub headless: bool,
    /// The name of the project that it works in.
    pub project: String,
    /// The name that the script gives the agent.
    pub name: Option<String>,
    /// Where the dialog starts: what the script wants, with the defaults of the user. `mcps` holds all
    /// that the script asked for, and the user can only take some away.
    pub first: Setup,
    pub definitions: Vec<SetupDefinition>,
    pub harnesses: Vec<SetupHarness>,
    /// The MCP servers that each agent in Kubiq has. Nobody can take them away.
    pub always: Vec<String>,
}

/// A saved agent of the user.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct SetupDefinition {
    pub id: String,
    /// It is one of the project.
    pub of_project: bool,
    /// What it runs with. Its `mcps` are always there.
    pub own: Setup,
    /// No account is an answer too: the sign-in of the harness itself.
    pub bare: bool,
    /// What it allows with no question beyond its mode, each in a few words. They can hold a path.
    pub allows: Vec<Quoted>,
    /// Why it cannot start for a space.
    pub refused: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct SetupHarness {
    pub id: String,
    pub label: String,
    /// The accounts that are signed in.
    pub accounts: Vec<String>,
    /// No account is an answer too: the sign-in of the harness itself.
    pub bare: bool,
    /// The permission modes that ask, and never one that skips the questions.
    pub modes: Vec<Candidate>,
    /// As [`SetupDefinition::own`], for a start with no saved agent.
    pub own: Setup,
    pub refused: Option<String>,
}

/// It names the accounts of the user, so its `Debug` says only which harness it is.
impl std::fmt::Debug for SetupHarness {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SetupHarness({})", self.id)
    }
}

/// How an agent starts. It names an account of the user, so its `Debug` says nothing.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Setup {
    pub definition: Option<String>,
    pub harness: Option<String>,
    pub account: Option<String>,
    pub model: Option<String>,
    pub thinking: Option<String>,
    /// The permission mode.
    pub mode: Option<String>,
    pub mcps: Vec<String>,
}

impl std::fmt::Debug for Setup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Setup")
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum FileSelect {
    #[default]
    File,
    Files,
    Folder,
    Save,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub detail: String,
}

/// An instance that the user selected before, or a secret that has a value, for the dialog of the
/// permissions.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Held {
    pub key: String,
    /// `Project`, `Connection`, `Secret` and so on.
    pub kind: String,
    pub label: String,
    #[serde(default)]
    pub detail: String,
    /// The user did not say to remember it, so it goes when the space closes.
    #[serde(default)]
    pub until_close: bool,
}

/// What the user selected: the id of a candidate, real paths, or a secret. A log must not have it,
/// so its `Debug` says only how many there are.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq)]
#[serde(transparent)]
pub struct Chosen(pub Vec<String>);

impl std::fmt::Debug for Chosen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Chosen({})", self.0.len())
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
    /// The host about the instance: load, reload, a permission check, a limit.
    System,
    /// The prompt's echo and its answer.
    Eval,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ConsoleLine {
    pub level: Level,
    pub text: String,
    /// Milliseconds since the instance opened.
    pub at: u64,
    /// `src/main.ts:12:4` in the author's own source, through the source map.
    #[serde(default)]
    pub origin: Option<String>,
    /// A stack, already mapped, one frame per line.
    #[serde(default)]
    pub stack: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Stats {
    pub memory: u64,
    pub memory_limit: u64,
    pub timers: u32,
    pub pending: u32,
    pub surfaces: u32,
    pub events: u64,
    pub messages: u64,
    /// The longest single step since the last report, in microseconds.
    pub longest_us: u64,
    /// What the host measured from outside. A limit uses only these numbers.
    pub host: HostStats,
    /// What the process of the space says about itself. It can be false, so no limit uses it.
    /// `memory`, `timers` and `longest_us` above are of this kind too.
    pub worker: WorkerStats,
    /// The pages of the instance, and the browser that all instances share. The browser and the
    /// host count them. Absent while no `Request::Watch` is on, and where pages have no numbers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub html: Option<HtmlStats>,
}

/// Measured by the host. A number that the system does not give is absent.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct HostStats {
    /// The process of the space. Absent when the runtime is a thread of the host.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    /// Processor time of that process since it started, in milliseconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_ms: Option<u64>,
    /// The share of one processor that it used since the last report. 100 is one whole processor.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_percent: Option<f32>,
    /// The share that it may use over time, in the same unit. Over it the host slows it down.
    /// Absent where the host cannot measure the process.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_limit: Option<f32>,
    /// How long the step that runs now has run, in milliseconds. Absent when no step runs. The
    /// host counts it, so it grows also while the space hangs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_ms: Option<u64>,
    /// Its resident memory, in bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rss: Option<u64>,
    /// How long the host held the process back since the last report, for its share of processor
    /// time, in milliseconds.
    pub paused_ms: u64,
    /// By namespace: `fs`, `http`, `proc`. Counted since the runtime loaded.
    pub powers: BTreeMap<String, PowerStats>,
    /// The programs of `proc.spawn` that run now.
    pub programs: Vec<ProgramStats>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct PowerStats {
    pub calls: u64,
    pub errors: u64,
    /// Bytes of the arguments, as JSON.
    pub bytes_in: u64,
    /// Bytes of the answers, as JSON.
    pub bytes_out: u64,
    pub total_us: u64,
    pub longest_us: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct ProgramStats {
    /// The `name` of its row in the manifest.
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rss: Option<u64>,
}

/// Said by the worker about its own loop.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct WorkerStats {
    /// Requests of the host that wait for a step.
    pub queue: u32,
    /// The longest time a timer fired after it was due, since the last report.
    pub timer_delay_us: u64,
    /// Of the last 512 steps.
    pub step_median_us: u64,
    pub step_p95_us: u64,
    /// The share of the time since the last report that a step ran. 1 is all of it.
    pub busy: f32,
    /// The handlers and timers that used most time since the last report, 10 at most.
    pub top: Vec<Hot>,
    /// Only when the request asked for it, because the count walks the heap.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heap: Option<HeapStats>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Hot {
    /// `command <id>`, `action <surface> <name>`, `timer <delay> ms`, and so on.
    pub name: String,
    pub count: u64,
    pub total_us: u64,
    pub longest_us: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct HeapStats {
    pub objects: u64,
    pub strings: u64,
    pub functions: u64,
    pub arrays: u64,
    pub shapes: u64,
    pub atoms: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum HtmlInput {
    Move {
        x: f32,
        y: f32,
        #[serde(default)]
        pressed: bool,
    },
    Down {
        x: f32,
        y: f32,
        #[serde(default)]
        count: u32,
    },
    Up {
        x: f32,
        y: f32,
    },
    /// `dy` over 0 shows what is above and `dx` over 0 what is at the left, as in GPUI.
    Wheel {
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
    },
    Key {
        key: String,
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        ctrl: bool,
        #[serde(default)]
        shift: bool,
        #[serde(default)]
        alt: bool,
        #[serde(default)]
        meta: bool,
    },
}

/// The bytes of a picture, as bytes and not as a list of numbers.
mod picture {
    use std::sync::Arc;

    use serde::de::{SeqAccess, Visitor};
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(png: &Arc<Vec<u8>>, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_bytes(png)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Arc<Vec<u8>>, D::Error> {
        struct Bytes;
        impl<'de> Visitor<'de> for Bytes {
            type Value = Vec<u8>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("the bytes of a picture")
            }
            fn visit_bytes<E>(self, bytes: &[u8]) -> Result<Vec<u8>, E> {
                Ok(bytes.to_vec())
            }
            fn visit_byte_buf<E>(self, bytes: Vec<u8>) -> Result<Vec<u8>, E> {
                Ok(bytes)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<u8>, A::Error> {
                let mut out = Vec::new();
                while let Some(byte) = seq.next_element()? {
                    out.push(byte);
                }
                Ok(out)
            }
        }
        from.deserialize_byte_buf(Bytes).map(Arc::new)
    }
}

/// What a space has for the agents of Kubiq (`channel` in the API, `kubiq-spaces` in MCP).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Channel {
    pub functions: Vec<ChannelFunction>,
    pub events: Vec<ChannelEvent>,
}

impl Channel {
    pub fn is_empty(&self) -> bool {
        self.functions.is_empty() && self.events.is_empty()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChannelFunction {
    pub name: String,
    #[serde(default)]
    pub about: String,
    /// What the arguments are, as the author writes it: a sentence, an example or a schema.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub input: Value,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub output: Value,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChannelEvent {
    pub name: String,
    #[serde(default)]
    pub about: String,
    /// What the data of the event is.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub data: Value,
}
