//! The window's side of the publish family: the host's live HTTP publishes, as it last said them.
//!
//! State only. The dialog, the explorer mark and the settings section read it.

use gpui::{AppContext as _, Context, Entity, Focusable as _, Window};
use gpui_component::input::InputState;
use kubiq_proto::ids::{ProjectId, PublishId};
use kubiq_proto::messages::Message;
use kubiq_proto::publish::{DEFAULT_BIND, DEFAULT_SPA_FALLBACK, PublishInfo};

use super::AppState;
use crate::state::FileDialog;
use kubiq_proto::notifications::{Family, Level, NotificationRequest};

/// The publish dialog's fields, while it is up.
pub struct PublishForm {
    pub project: ProjectId,
    pub rel_path: String,
    pub port: Entity<InputState>,
    pub bind: Entity<InputState>,
    pub fallback: Entity<InputState>,
    /// SPA mode: the fallback field is live only when this is on.
    pub spa: bool,
    /// The Publish and open button was used: open the URL when the publish starts.
    pub open_after: bool,
    /// The suggested port, waiting for a frame that has a window to write it into the field.
    pub pending_port: Option<u16>,
    /// A submit is sent and not answered yet: until then the buttons do nothing.
    pub in_flight: bool,
    /// The bind is not loopback and the user has not confirmed yet: the dialog asks first. Holds
    /// whether the answer opens the URL.
    pub confirm: Option<bool>,
    /// A problem with the fields themselves, before anything is sent.
    pub error: Option<String>,
}

/// What this window knows about the host's publishes.
#[derive(Default)]
pub struct PublishState {
    /// Every live publish, in start order.
    pub live: Vec<PublishInfo>,
    /// The last [`Message::PublishFailed`]: the project, the folder and the reason.
    pub failed: Option<(ProjectId, String, String)>,
    /// The dialog's fields, while the publish dialog is up.
    pub form: Option<PublishForm>,
}

impl PublishState {
    /// The live publish of this folder, if there is one.
    pub fn of_folder(&self, project_id: ProjectId, rel_path: &str) -> Option<&PublishInfo> {
        self.live
            .iter()
            .find(|publish| publish.project_id == project_id && publish.rel_path == rel_path)
    }

    fn stopped(&mut self, publish_id: PublishId) {
        self.live.retain(|publish| publish.id != publish_id);
    }

    /// Put `publish` in its place by id, or at the end when it is new.
    fn upsert(&mut self, publish: PublishInfo) {
        match self.live.iter_mut().find(|live| live.id == publish.id) {
            Some(live) => *live = publish,
            None => self.live.push(publish),
        }
    }
}

impl AppState {
    /// The publish family. `None` means the message was ours.
    pub(super) fn receive_publish(
        &mut self,
        message: Message,
        cx: &mut Context<Self>,
    ) -> Option<Message> {
        match message {
            Message::PublishPortSuggested { project_id, port } => {
                if let Some(form) = &mut self.publishes.form
                    && form.project == project_id
                {
                    match port {
                        Some(port) => form.pending_port = Some(port),
                        None => form.error = Some("No free port in the publish range".into()),
                    }
                }
            }
            Message::PublishStarted { publish } => {
                self.publishes.upsert(publish.clone());
                self.publish_started(&publish, cx);
            }
            // The folder was renamed or moved: same id, port and URL, a new `rel_path`.
            Message::PublishMoved { publish } => self.publishes.upsert(publish),
            Message::PublishFailed {
                project_id,
                rel_path,
                reason,
            } => {
                tracing::warn!("publish of {rel_path:?} failed: {reason}");
                let dialog_open =
                    matches!(self.workbench.file_dialog, Some(FileDialog::Publish { .. }));
                match &mut self.publishes.form {
                    Some(form)
                        if dialog_open
                            && form.project == project_id
                            && form.rel_path == rel_path =>
                    {
                        form.in_flight = false;
                    }
                    // The dialog is gone: the reason would be lost, so it is raised.
                    _ => {
                        let folder = match rel_path.is_empty() {
                            true => "project root",
                            false => rel_path.as_str(),
                        };
                        self.raise_notification(NotificationRequest::new(
                            Level::Error,
                            Family::Files,
                            format!("Publish failed: {folder}: {reason}"),
                        ));
                    }
                }
                self.publishes.failed = Some((project_id, rel_path, reason));
            }
            Message::PublishStopped { publish_id, .. } => self.publishes.stopped(publish_id),
            Message::Publishes { publishes } => self.publishes.live = publishes,
            other => return Some(other),
        }
        cx.notify();
        None
    }
}

impl AppState {
    /// Raise the publish dialog for a folder, and ask the host for a free port.
    pub(super) fn open_publish_dialog(
        &mut self,
        rel_path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let port = cx.new(|cx| InputState::new(window, cx).placeholder("Port"));
        let bind = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("Bind address");
            state.set_value(DEFAULT_BIND, window, cx);
            state
        });
        let fallback = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("Fallback file");
            state.set_value(DEFAULT_SPA_FALLBACK, window, cx);
            state
        });
        let handle = port.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        self.publishes.failed = None;
        self.publishes.form = Some(PublishForm {
            project,
            rel_path: rel_path.clone(),
            port,
            bind,
            fallback,
            spa: false,
            open_after: false,
            pending_port: None,
            in_flight: false,
            confirm: None,
            error: None,
        });
        self.workbench.file_dialog = Some(FileDialog::Publish { rel_path });
        self.bus.send(Message::SuggestPublishPort {
            project_id: project,
        });
        cx.notify();
    }

    /// Write a suggested port into the dialog's field. Runs where a window is on hand.
    pub(super) fn settle_publish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.publishes.form else {
            return;
        };
        if let Some(port) = form.pending_port.take() {
            let field = form.port.clone();
            // A port the user already typed stays.
            if field.read(cx).value().trim().is_empty() {
                field.update(cx, |state, cx| {
                    state.set_value(port.to_string(), window, cx)
                });
            }
        }
    }

    pub fn toggle_publish_spa(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.publishes.form {
            form.spa = !form.spa;
            cx.notify();
        }
    }

    /// Send the publish the dialog describes. The dialog stays up until the host answers.
    pub fn submit_publish(&mut self, open: bool, cx: &mut Context<Self>) {
        self.send_publish(open, false, cx);
    }

    /// The confirm's yes: send the publish on a bind that is not loopback.
    pub fn confirm_publish(&mut self, cx: &mut Context<Self>) {
        let Some(open) = self.publishes.form.as_ref().and_then(|form| form.confirm) else {
            return;
        };
        self.send_publish(open, true, cx);
    }

    /// The confirm's no: back to the fields.
    pub fn cancel_publish_confirm(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.publishes.form {
            form.confirm = None;
            cx.notify();
        }
    }

    fn send_publish(&mut self, open: bool, confirmed: bool, cx: &mut Context<Self>) {
        let Some(form) = &mut self.publishes.form else {
            return;
        };
        if form.in_flight {
            return;
        }
        let port = form.port.read(cx).value().trim().to_string();
        let bind = form.bind.read(cx).value().trim().to_string();
        let fallback = form.fallback.read(cx).value().trim().to_string();
        let Some(port) = port.parse::<u16>().ok().filter(|port| *port >= 1) else {
            form.error = Some("Port invalid: use a number from 1 to 65535".into());
            cx.notify();
            return;
        };
        if bind.is_empty() {
            form.error = Some("Bind address invalid: it is empty".into());
            cx.notify();
            return;
        }
        let spa_fallback = match (form.spa, fallback.is_empty()) {
            (false, _) => None,
            (true, true) => {
                form.error = Some("Fallback file invalid: it is empty".into());
                cx.notify();
                return;
            }
            (true, false) => Some(fallback),
        };
        form.error = None;
        if !confirmed && !is_loopback(&bind) {
            form.confirm = Some(open);
            cx.notify();
            return;
        }
        form.confirm = None;
        form.in_flight = true;
        form.open_after = open;
        let (project_id, rel_path) = (form.project, form.rel_path.clone());
        self.publishes.failed = None;
        self.bus.send(Message::StartPublish {
            project_id,
            rel_path,
            port,
            bind,
            spa_fallback,
        });
        cx.notify();
    }

    /// Escape in the dialog: back from the confirm, else close.
    pub fn escape_publish(&mut self, cx: &mut Context<Self>) {
        match self.publishes.form.as_ref() {
            Some(form) if form.confirm.is_some() => self.cancel_publish_confirm(cx),
            _ => self.close_publish_dialog(cx),
        }
    }

    /// The dialog is done: drop it and its fields.
    pub fn close_publish_dialog(&mut self, cx: &mut Context<Self>) {
        self.publishes.form = None;
        self.publishes.failed = None;
        if matches!(self.workbench.file_dialog, Some(FileDialog::Publish { .. })) {
            self.workbench.file_dialog = None;
        }
        cx.notify();
    }

    /// A publish started: finish the dialog that asked for it, and open it if that was asked.
    fn publish_started(&mut self, publish: &PublishInfo, cx: &mut Context<Self>) {
        let Some(form) = &self.publishes.form else {
            return;
        };
        // An Escape closed the dialog without the form: nothing asked for this one any more.
        if !matches!(self.workbench.file_dialog, Some(FileDialog::Publish { .. })) {
            return;
        }
        if form.project != publish.project_id || form.rel_path != publish.rel_path {
            return;
        }
        let open = form.open_after;
        self.close_publish_dialog(cx);
        if open {
            self.open_web_link(publish.url.clone(), cx);
        }
    }

    /// Open a published folder's URL through the browser question.
    pub(super) fn open_published(&mut self, rel_path: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        if let Some(url) = self
            .publishes
            .of_folder(project, rel_path)
            .map(|publish| publish.url.clone())
        {
            self.open_web_link(url, cx);
        }
    }

    pub(super) fn stop_published(&mut self, rel_path: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        if let Some(id) = self.publishes.of_folder(project, rel_path).map(|p| p.id) {
            self.stop_publish(project, id);
        }
    }

    /// Stop one publish by its id.
    pub fn stop_publish(&mut self, project_id: ProjectId, publish_id: PublishId) {
        self.bus.send(Message::StopPublish {
            project_id,
            publish_id: Some(publish_id),
        });
    }

    /// The settings section opened: refresh the list.
    pub fn on_show_publishes(&mut self, _: &mut Context<Self>) {
        forget_lan_ipv4();
        self.bus.send(Message::ListPublishes);
    }

    /// Open a listed publish's URL through the browser question.
    pub fn open_publish_url(&mut self, url: String, cx: &mut Context<Self>) {
        self.open_web_link(url, cx);
    }
}

/// Whether a bind address reaches this machine only: `127.x`, `::1` or `localhost`.
pub fn is_loopback(bind: &str) -> bool {
    let bind = bind.trim().trim_start_matches('[').trim_end_matches(']');
    bind.eq_ignore_ascii_case("localhost") || bind == "::1" || bind.starts_with("127.")
}

/// Whether a bind address listens on every interface.
pub fn is_unspecified(bind: &str) -> bool {
    let bind = bind.trim().trim_start_matches('[').trim_end_matches(']');
    bind == "0.0.0.0" || bind == "::"
}

/// Whether a folder is a dot folder or inside one (`.git`, `a/.cache/b`). Nothing there is
/// offered for publishing.
pub fn in_dot_folder(rel_path: &str) -> bool {
    rel_path.split('/').any(|part| part.starts_with('.'))
}

/// This machine's LAN IPv4 address, if it has one. A UDP socket is connected to a public address
/// and asked where it would send from: connecting a UDP socket sends no packet.
///
/// The answer is cached for 30 seconds, and dropped when the settings section opens, so a render
/// or a hover never opens a socket.
pub fn lan_ipv4() -> Option<std::net::Ipv4Addr> {
    let mut cache = LAN_CACHE.lock().ok()?;
    if let Some((at, ip)) = *cache
        && at.elapsed() < std::time::Duration::from_secs(30)
    {
        return ip;
    }
    let ip = probe_lan_ipv4();
    *cache = Some((std::time::Instant::now(), ip));
    ip
}

type LanCache = Option<(std::time::Instant, Option<std::net::Ipv4Addr>)>;
static LAN_CACHE: std::sync::Mutex<LanCache> = std::sync::Mutex::new(None);

/// Forget the cached address, so the next [`lan_ipv4`] looks again.
fn forget_lan_ipv4() {
    if let Ok(mut cache) = LAN_CACHE.lock() {
        *cache = None;
    }
}

fn probe_lan_ipv4() -> Option<std::net::Ipv4Addr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("8.8.8.8:80").ok()?;
    match socket.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

/// What a published row says on hover: the URL, and the LAN address when the bind is open to it.
pub fn publish_tip(publish: &PublishInfo) -> String {
    let mut tip = format!("Published over HTTP: {}", publish.url);
    if is_unspecified(&publish.bind)
        && let Some(ip) = lan_ipv4()
    {
        tip.push_str(&format!("\nOn the network: http://{ip}:{}/", publish.port));
    }
    tip
}
