//! A picture of a running space, for the agent that writes it (`SpacesEvent::Picture`).
//!
//! **The picture holds the space and nothing else.** The other parts of the window can show another
//! project, a chat or a terminal. So the space says where it stands while it is drawn
//! (`ui::spaces::places`), and only those boxes leave the frame. When something of Kubiq covers the
//! window, there is no picture.
//!
//! **The frame and the places are of one draw.** [`look`] draws the window itself and reads both
//! before anything else runs. A tab that changes a moment later cannot put its content in the
//! boxes. It also works for a window that the system does not ask for frames, as a minimized one.
//!
//! The route is `Window::render_to_image` alone. The operating system's capture sees what stands
//! over the window, so it is no fallback here.

use std::time::Duration;

use gpui::{AnyWindowHandle, App, Entity, WeakEntity};
use image::RgbaImage;
use kubiq_proto::spaces::{InstanceId, Picture, SpacesRequest};
use kubiq_spaces::proto::LayoutChange;

use super::capture::{cut_out, encode_png, scene, shrink};
use super::*;
use crate::ui::kit::overlay::raised;
use crate::ui::spaces::places::{Named, Place};
use crate::ui::spaces::view::{Phase, SpaceView};

/// The time between two looks, and how many there are. A toast goes in this time, a tab comes to
/// the front, and a page gets its first picture.
const LOOK_EVERY: Duration = Duration::from_millis(100);
const LOOKS: usize = 50;

struct Shot {
    instance: InstanceId,
    space: Entity<SpaceView>,
    /// `None` is the whole space.
    view: Option<Named>,
}

/// Why a look gave no picture.
#[derive(Debug, PartialEq)]
enum No {
    /// The next look can give one.
    Yet(String),
    Never(String),
}

/// What one look saw: the space at device pixels, and what the agent has to know about it.
struct Seen {
    img: RgbaImage,
    scale: f32,
    notes: Vec<String>,
}

impl AppState {
    /// Bring a view of a space to the front, wait until the window draws it, and answer the host.
    pub(super) fn picture_space(
        &mut self,
        ticket: u64,
        instance: InstanceId,
        view: Option<String>,
        most: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let out = self.bus.local_sender();
        let answer = move |result| {
            let result = Box::new(result);
            out.send(Message::Spaces(SpacesRequest::Picture { ticket, result }));
        };
        let shot = match self.bring_space(instance, view.as_deref(), window, cx) {
            Ok(shot) => shot,
            Err(why) => return answer(Err(why)),
        };
        let window = window.window_handle();
        cx.spawn(async move |app, cx| {
            let mut before = Vec::new();
            let mut turn = 0;
            let seen = loop {
                cx.background_executor().timer(LOOK_EVERY).await;
                turn += 1;
                let last = turn == LOOKS;
                let seen = cx.update(|cx| look(window, &app, &shot, &mut before, last, cx));
                match seen {
                    Ok(seen) => break Ok(seen),
                    Err(No::Yet(_)) if !last => {}
                    Err(No::Yet(why) | No::Never(why)) => break Err(why),
                }
            };
            // A large picture takes a while to make smaller and to pack.
            let made = cx
                .background_executor()
                .spawn(async move { pack(seen?, most) });
            answer(made.await);
        })
        .detach();
    }

    /// Show the space, and the panel of the view, as a click on their tabs does. The user stays in
    /// the project on the screen.
    fn bring_space(
        &mut self,
        instance: InstanceId,
        view: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Shot, String> {
        if !super::CAPTURE_AVAILABLE {
            return Err("This build of Kubiq runs on GPUI Fast, which has no window capture. No picture is possible.".into());
        }
        if !self.capture_offered(cx) {
            return Err("The window capture is off in the settings of Kubiq. No picture is possible until the user turns it on.".into());
        }
        let hub = self.spaces_hub(window, cx);
        self.spaces_shell(window, cx);
        let open = hub.read(cx).open.iter().find(|(id, _)| *id == instance);
        let Some(space) = open.map(|(_, space)| space.clone()) else {
            return Err("The space has no tab in the window. Start it with space_run.".into());
        };
        let project = space.read(cx).project;
        let owner = project.map(|id| WindowRegistry::read(cx).project_of(id));
        // A space of the application is in view under each project.
        let here = owner.is_some() && owner == hub.read(cx).project();
        if !here && !space.read(cx).is_app() {
            return Err("Another project is on the screen, so the space is not in view. Ask the user to go to the project of the space, then call again.".into());
        }
        if let Err(No::Never(why)) = free(space.read(cx)) {
            return Err(why);
        }
        let view = view.map(|id| space.read(cx).named(id)).transpose()?;
        // These modes have a tab for the space.
        let mode = self.workbench.rail_mode;
        if !matches!(mode, RailMode::SPACES | RailMode::IDE | RailMode::EXPLORER) {
            if !self.mode_enabled(RailMode::SPACES, cx) {
                return Err("The mode on the screen has no place for a space, and the mode Spaces is hidden. Ask the user to show the space in the IDE, then call again.".into());
            }
            self.set_rail_mode(RailMode::SPACES, cx);
        }
        hub.update(cx, |hub, cx| hub.show(instance, cx));
        if let Some(panel) = view.as_ref().and_then(|named| named.panel.clone()) {
            space.update(cx, |space, cx| {
                space.narrow_tab = Some(panel.clone());
                if !space.in_front(&panel) {
                    space.change_layout(LayoutChange::Activate { panel }, cx);
                }
                cx.notify();
            });
        }
        Ok(Shot {
            instance,
            space,
            view,
        })
    }

    /// Bring the panel of the view forward in its dock, where another tab can stand before it.
    fn raise_view(&mut self, shot: &Shot, cx: &mut Context<Self>) {
        let panel = shot.view.as_ref().and_then(|named| named.panel.as_ref());
        let Some(panel) = panel else { return };
        let mut docked = self.spaces.docked.iter();
        let key = docked.find(|(_, d)| d.shows(&shot.space, panel, cx));
        if let Some(key) = key.map(|(key, _)| key.clone()) {
            self.open_ext_panel(key, cx);
        }
    }
}

/// Is the space there to be seen, with nothing of its own over it?
fn free(space: &SpaceView) -> Result<(), No> {
    match &space.phase {
        Phase::Consent => {
            return Err(No::Never(
                "The permission card is open. Only the user can answer it, and no tool can.".into(),
            ));
        }
        Phase::Crashed(reason) => {
            return Err(No::Never(format!("Stopped: {reason}")));
        }
        Phase::Closed => return Err(No::Never("Closed.".into())),
        Phase::Loading => return Err(No::Yet("Still loading.".into())),
        Phase::Ready => {}
    }
    if !space.dialogs.is_empty() || space.pick.is_some() {
        let why = "A dialog of the space is open. Only the user can answer it.";
        return Err(No::Never(why.into()));
    }
    match (space.menu, space.reloading) {
        (true, _) => Err(No::Yet("The menu of the space is open.".into())),
        (_, true) => Err(No::Yet("Still loading.".into())),
        _ => Ok(()),
    }
}

/// Draw the window, and cut the space out of that frame. `before` is where the view stood in the
/// look before this one, because a view that moves has no picture.
fn look(
    window: AnyWindowHandle,
    app: &WeakEntity<AppState>,
    shot: &Shot,
    before: &mut Vec<Place>,
    last: bool,
    cx: &mut App,
) -> Result<Seen, No> {
    let Some(app) = app.upgrade() else {
        return Err(No::Never("The window of the space is gone.".into()));
    };
    let hub = app.read(cx).spaces.hub();
    let runs = hub.is_some_and(|hub| {
        let mut open = hub.read(cx).open.iter();
        open.any(|(id, _)| *id == shot.instance)
    });
    if !runs {
        return Err(No::Never("Closed.".into()));
    }
    free(shot.space.read(cx))?;
    let done = window.update(cx, |_, window, cx| {
        let places = shot.space.read(cx).meter.places.clone();
        places.clear();
        let overlays = raised();
        // Everything is drawn again, so each part says its place and each overlay says that it is
        // there.
        window.refresh();
        window.draw(cx).clear(cx);
        let state = app.read(cx);
        let covered = raised() != overlays
            || state.top_layer().is_some()
            || crate::ui::shell::overlaid(state, cx)
            || !state.workbench.toasts.queue.is_empty();
        if covered {
            return Err(No::Yet("A dialog, a menu or a message of Kubiq stands over the window. Ask the user to close it, then call again.".into()));
        }
        let space = shot.space.read(cx);
        let found = parts(space, shot.view.as_ref());
        if found.is_empty() {
            app.update(cx, |app, cx| app.raise_view(shot, cx));
            return Err(No::Yet(not_drawn(shot.view.as_ref())));
        }
        if *before != found {
            *before = found;
            return Err(No::Yet("The view was still moving at the end of the time.".into()));
        }
        let notes = notes(space, shot.view.as_ref(), &found, last)?;
        let frame = scene(window)
            .map_err(|why| No::Never(format!("The window could not be drawn: {why}")))?;
        let scale = window.scale_factor();
        let boxes: Vec<_> = found.iter().map(|place| place.bounds).collect();
        let img = cut_out(&frame, &boxes, scale, theme::app_bg())
            .ok_or_else(|| No::Yet(not_drawn(shot.view.as_ref())))?;
        Ok(Seen { img, scale, notes })
    });
    done.unwrap_or_else(|_| Err(No::Never("The window of the space is gone.".into())))
}

/// The boxes of the picture. The panels of a space can stand in the docks round its tab.
fn parts(space: &SpaceView, view: Option<&Named>) -> Vec<Place> {
    let places = &space.meter.places;
    if let Some(named) = view {
        return places.surface(&named.surface).into_iter().collect();
    }
    let Some(whole) = places.space() else {
        return Vec::new();
    };
    let mut docked: Vec<_> = space.docked.iter().collect();
    docked.sort();
    let docked = docked.into_iter().filter_map(|id| {
        let surface = space.named(id).ok()?.surface;
        places.surface(&surface)
    });
    [whole].into_iter().chain(docked).collect()
}

fn not_drawn(view: Option<&Named>) -> String {
    match view {
        None => {
            "The tab of the space is not in front. Ask the user to show it, then call again.".into()
        }
        Some(Named { surface, panel }) => {
            let at = match panel {
                Some(panel) => format!("Ask for its panel `{panel}`, or for the whole space."),
                None => "Ask for the whole space.".into(),
            };
            format!(
                "The surface `{surface}` is not in view. It can stand outside the visible part of a canvas or of a form. {at}"
            )
        }
    }
}

/// What the picture does not show, in sentences.
fn notes(
    space: &SpaceView,
    view: Option<&Named>,
    found: &[Place],
    last: bool,
) -> Result<Vec<String>, No> {
    let mut out = Vec::new();
    let mut pages: Vec<_> = space.pages.iter().collect();
    pages.sort_by_key(|(id, _)| *id);
    for (id, page) in pages {
        let place = space.meter.places.surface(id);
        let shown = place.is_some_and(|p| found.iter().any(|f| f.bounds.intersects(&p.bounds)));
        if shown && page.is_live() {
            out.push(format!(
                "The page `{id}` runs in a live browser, so its part is blank."
            ));
        } else if shown && page.waits() {
            let why = format!("The page `{id}` is not drawn, so its part is empty.");
            match last {
                true => out.push(why),
                false => return Err(No::Yet(why)),
            }
        }
    }
    if view.is_some() && found.iter().any(|place| place.cut) {
        out.push("A part of the view is out of sight, and the picture holds the rest.".into());
    }
    let behind = space.behind();
    if view.is_none() && !behind.is_empty() {
        out.push(format!(
            "These panels are behind another tab and not in the picture: {}. Name one as `view` to see it.",
            behind.join(", ")
        ));
    }
    Ok(out)
}

fn pack(seen: Seen, most: u32) -> Result<Picture, String> {
    let whole = seen.img.width() as f32;
    let img = shrink(seen.img, most);
    let png = encode_png(&img).ok_or("The picture could not be packed.")?;
    Ok(Picture {
        width: img.width(),
        height: img.height(),
        scale: seen.scale * img.width() as f32 / whole,
        notes: seen.notes,
        png,
    })
}
