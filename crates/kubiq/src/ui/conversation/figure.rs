//! An agent's figure: its card in the transcript, the controls it puts into the zoom dialog, its
//! tab, and the Copy and Save menus.
//!
//! The card is as tall as its picture from the first frame, because the record carries the
//! picture's size. It draws a scene still: the wheel belongs to the transcript. The dialog has the
//! camera, the revisions and the steps. What the clicks do is `app/figures.rs`.

use std::cell::Cell;
use std::hash::Hash;
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, ElementId, Entity, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Pixels, SharedString,
    StatefulInteractiveElement, Styled, Window, canvas, div, img, linear_color_stop,
    linear_gradient, point, px,
};
use gpui_component::IconName;
use kubiq_archify::tokens::{Preset, Token};
use kubiq_proto::figure::{CARD_MAX_HEIGHT, Drawn, FigureId, FigureRecord, FigureState};

use super::fence;
use crate::app::AppState;
use crate::app::figures::TAB_CAMERA;
use crate::ext::panel::{ExtPanelSpec, register};
use crate::ext::{Registry, ids};
use crate::state::conversation::FigureCard;
use crate::state::figures::{
    self, Export, Fit, Home, Menu, MenuAct, Picture, Shared, fit, natural_size, node_at,
};
use crate::state::{MenuId, Region};
use crate::theme::{self, Family, Role};
use crate::ui::archify::{paint, theme as chart};
use crate::ui::kit::menu::{MODAL_MENU_LAYER, context_menu_on};
use crate::ui::kit::{ContextItem, ghost_button, icon_button, icon_button_if, loading, mono};
use crate::ui::viewer::{scene, zoom_modal};

/// The card's own padding and its accent edge, on both sides together.
const CARD_CHROME: f32 = 2.0 + 2.0 * 12.0;
/// The height of the fade over a picture the card cuts.
const FADE: f32 = 64.0;
/// How far from a node a click still hits it, in pixels.
const SLOP_PX: f32 = 4.0;
/// The lines of a source that a card shows.
const SOURCE_LINES: usize = 12;

/// Where a card is drawn.
pub(super) struct Place<'a> {
    /// What the element ids start with.
    pub id: &'a str,
    pub home: Home,
    /// The width of the column, without its gutters.
    pub width: f32,
    /// The subagent that drew it, where the card is in the main transcript.
    pub drawn_by: Option<&'a str>,
}

/// The height signature of a card and its height before it is laid out.
pub(super) fn shape(app: &AppState, block: &FigureCard, width: f32) -> (impl Hash, Pixels) {
    let record = &block.figure;
    let state = match &record.state {
        FigureState::Drawing => (0u8, record.brief.as_ref().map_or(0, String::len)),
        FigureState::Ready => (1, 0),
        FigureState::Failed { reason } => (2, reason.len()),
    };
    let Some(last) = record.revisions.len().checked_sub(1) else {
        return ((state, record.title.len(), 0, (0, 0)), px(150.));
    };
    let drawn = &record.revisions[last];
    let picture = app.figure_picture_peek(record, last);
    let (kind, shown) = match &picture {
        Picture::Refused(reason) => (3 + reason.len(), 180.0),
        Picture::Unsupported(_) => (2, 180.0),
        // The layout gives the height of blocks. A new source is a new revision.
        Picture::Blocks(_) => (4, 240.0),
        _ => (1, card_fit(drawn, &picture, width).shown),
    };
    (
        (state, record.title.len(), last + 1, (kind, shown.to_bits())),
        px(44.0 + shown),
    )
}

fn card_fit(drawn: &Drawn, picture: &Picture, width: f32) -> Fit {
    let available = (width - CARD_CHROME).max(80.0);
    fit(natural_size(drawn, picture, available), available)
}

/// The figure in the transcript.
pub(super) fn card(
    app: &AppState,
    block: &FigureCard,
    place: Place,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let record = &block.figure;
    let hover = SharedString::from(format!("{}-{}", place.id, record.id));
    let last = record.revisions.len().checked_sub(1);
    let selector = format!("figure-{}", record.id);
    let mut card = div()
        .debug_selector(move || selector)
        .group(hover.clone())
        .w_full()
        .flex()
        .flex_col()
        .flex_none()
        .gap_2()
        .px_3()
        .py_2()
        .border_l_2()
        .border_color(match record.state {
            FigureState::Failed { .. } => theme::danger(),
            _ => theme::accent(),
        })
        .bg(theme::surface());

    let Some(last) = last else {
        return card
            .child(header(record, None, &place, &hover, cx))
            .child(waiting(record, &place, cx))
            .into_any_element();
    };
    let drawn = &record.revisions[last];
    let picture = app.figure_picture(record, last);
    card = card.child(header(record, Some(&picture), &place, &hover, cx));
    card = match &picture {
        Picture::Refused(reason) => card.child(refused(record, drawn, reason, &place, cx)),
        Picture::Unsupported(format) => card.child(fence::code(
            &excerpt(&drawn.source),
            Some((format!("This build cannot draw {}", format.id()), false)),
        )),
        Picture::Blocks(blocks) => card.child(laid_out(app, record, last, blocks, &place, cx)),
        _ => card.child(framed(record, last, drawn, &picture, &place, cx)),
    };
    card.children(progress(record, &place, cx))
        .into_any_element()
}

/// The title, what the figure holds, and the buttons that show on hover. `picture` is the latest
/// revision's. The handlers hold a pointer to the record, because each frame makes them again.
fn header(
    record: &Shared,
    picture: Option<&Picture>,
    place: &Place,
    hover: &SharedString,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let meta = |text: String| {
        mono(text, theme::text_faint())
            .flex_none()
            .text_size(theme::font(Family::Conversation, Role::Meta))
    };
    let counts = record
        .latest()
        .map(|drawn| drawn.counts.clone())
        .filter(|counts| !counts.is_empty());
    let latest = record.revisions.len().saturating_sub(1);
    let revision = (record.number(latest) > 1).then(|| format!("rev {}", record.number(latest)));
    div()
        .w_full()
        .min_h(px(24.))
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .min_w(px(0.))
                .truncate()
                .text_size(theme::font(Family::Conversation, Role::Body))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text_strong())
                .child(record.title.clone()),
        )
        .children(counts.map(meta))
        .children(revision.map(meta))
        .children(place.drawn_by.map(|name| meta(format!("\u{21b3} {name}"))))
        .child(div().flex_1())
        .children(picture.map(|picture| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .invisible()
                .group_hover(hover.clone(), |this| this.visible())
                .when(picture.is_drawn(), |row| {
                    let (home, held) = (place.home, record.clone());
                    row.child(small(icon_button(
                        eid(place.id, &record.id, "zoom"),
                        IconName::Maximize,
                        "Zoom",
                        false,
                        on(&cx.entity(), move |this, _, cx| {
                            this.open_figure(home, held.clone(), latest, None, cx)
                        }),
                    )))
                })
                .children(exports(
                    place.id,
                    place.home,
                    record,
                    latest,
                    picture.size().is_some(),
                    cx,
                ))
        }))
        .into_any_element()
}

/// The Copy and the Save button. The card, the dialog and the tab have the same two.
fn exports(
    prefix: &str,
    home: Home,
    record: &Shared,
    revision: usize,
    pictured: bool,
    cx: &mut Context<AppState>,
) -> [AnyElement; 2] {
    [
        (MenuAct::Copy, IconName::Copy, "Copy", "copy"),
        (
            MenuAct::Save,
            IconName::FolderOpen,
            "Save to project",
            "save",
        ),
    ]
    .map(|(act, icon, tip, part)| {
        let (record, view) = (record.clone(), cx.entity());
        small(icon_button(
            eid(prefix, &record.id, part),
            icon,
            tip,
            false,
            move |event: &ClickEvent, _: &mut Window, cx: &mut App| {
                let at = event.position();
                let menu = Menu {
                    act,
                    at: (f32::from(at.x), f32::from(at.y)),
                    title: record.title.clone(),
                    home,
                    drawn: Arc::new(record.revisions[revision].clone()),
                    pictured,
                };
                view.update(cx, |this, cx| this.open_figure_menu(menu, cx));
            },
        ))
        .into_any_element()
    })
}

/// The picture at the width of the card, cut at the card's height, with its clicks.
fn framed(
    record: &Shared,
    revision: usize,
    drawn: &Drawn,
    picture: &Picture,
    place: &Place,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let fit = card_fit(drawn, picture, place.width);
    let ground = ground(picture);
    let bounds: Rc<Cell<Bounds<Pixels>>> = Rc::default();
    let seen = bounds.clone();
    let art = art(picture)
        .relative()
        .flex_none()
        .w(px(fit.width))
        .h(px(fit.height))
        .child(
            canvas(move |at, _, _| seen.set(at), |_, _, _, _| {})
                .absolute()
                .inset_0()
                .size_full(),
        );
    let selector = format!("figure-picture-{}", record.id);
    let mut frame = div()
        .id(eid(place.id, &record.id, "picture"))
        .debug_selector(move || selector)
        .relative()
        .w_full()
        .h(px(fit.shown))
        .flex()
        .flex_none()
        .justify_center()
        .overflow_hidden()
        .rounded_md()
        .bg(ground)
        .child(art);
    if picture.size().is_some() {
        let (home, record, picture) = (place.home, record.clone(), picture.clone());
        frame =
            frame
                .cursor_pointer()
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    let node = match &picture {
                        Picture::Scene(scene) => {
                            let at = event.position() - bounds.get().origin;
                            let vu = |px: Pixels| f64::from(f32::from(px) / fit.scale);
                            node_at(scene, [vu(at.x), vu(at.y)], f64::from(SLOP_PX / fit.scale))
                                .map(str::to_string)
                        }
                        _ => None,
                    };
                    let path = node
                        .as_ref()
                        .and_then(|node| record.revisions[revision].nodes.get(node)?.path.clone());
                    match path {
                        Some(path) => this.open_figure_path(home, &path, cx),
                        None => this.open_figure(home, record.clone(), revision, node, cx),
                    }
                }));
    }
    if fit.cut() {
        frame = frame.child(fade(ground));
    }
    frame.into_any_element()
}

/// What covers the end of a picture that the card cuts.
fn fade(ground: gpui::Rgba) -> gpui::Div {
    div()
        .absolute()
        .bottom_0()
        .left_0()
        .w_full()
        .h(px(FADE))
        .flex()
        .items_end()
        .justify_center()
        .pb_1()
        .bg(linear_gradient(
            0.,
            linear_color_stop(ground, 0.25),
            linear_color_stop(theme::fade(ground, 0.), 1.),
        ))
        .child(
            mono("Open to see all of it", theme::text_muted())
                .text_size(theme::font(Family::Conversation, Role::Meta)),
        )
}

/// Blocks at the width of the card. The layout gives the height, up to the height of a card, and a
/// taller one fades from the next frame on.
fn laid_out(
    app: &AppState,
    record: &Shared,
    revision: usize,
    blocks: &crate::state::a2ui::Parsed,
    place: &Place,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let ground = theme::app_bg();
    let key = format!("{}-{}", place.id, record.camera(revision));
    let cut = app.figures.cut.borrow().contains(&key);
    let (home, held, view) = (place.home, record.clone(), cx.entity());
    let measure = canvas(
        move |bounds, _, cx| {
            let cut = f32::from(bounds.size.height) > CARD_MAX_HEIGHT as f32 + 0.5;
            view.update(cx, |this, cx| {
                let cuts = this.figures.cut.get_mut();
                let changed = match cut {
                    true => cuts.insert(key),
                    false => cuts.remove(&key),
                };
                if changed {
                    // After this frame: a `notify` during it draws nothing.
                    let view = cx.entity();
                    cx.defer(move |cx| view.update(cx, |_, cx| cx.notify()));
                }
            });
        },
        |_, _, _, _| {},
    );
    let selector = format!("figure-picture-{}", record.id);
    div()
        .id(eid(place.id, &record.id, "picture"))
        .debug_selector(move || selector)
        .relative()
        .w_full()
        .max_h(px(CARD_MAX_HEIGHT as f32))
        .flex()
        .flex_col()
        .flex_none()
        .overflow_hidden()
        .rounded_md()
        .bg(ground)
        .cursor_pointer()
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.open_figure(home, held.clone(), revision, None, cx)
        }))
        .child(
            div()
                .relative()
                .w_full()
                .flex_none()
                .p_3()
                .child(measure.absolute().inset_0().size_full())
                .child(crate::ui::a2ui::still(blocks)),
        )
        .when(cut, |frame| frame.child(fade(ground)))
        .into_any_element()
}

/// The picture itself, which fills the box the caller sizes.
fn art(picture: &Picture) -> gpui::Div {
    match picture {
        Picture::Scene(scene) => {
            div().child(paint::still(scene.clone()).absolute().inset_0().size_full())
        }
        Picture::Drawing(drawing) => div().child(
            scene::drawing_still(drawing.clone())
                .absolute()
                .inset_0()
                .size_full(),
        ),
        Picture::Image(image) => div().child(
            img(gpui::ImageSource::Image(image.image.clone()))
                .absolute()
                .inset_0()
                .size_full(),
        ),
        _ => div().flex().items_center().justify_center().child(
            mono("Drawing\u{2026}", theme::text_faint())
                .text_size(theme::font(Family::Conversation, Role::Label)),
        ),
    }
}

/// The ground a picture lies on. A scene covers its edges with it, so it must be the scene's own.
fn ground(picture: &Picture) -> gpui::Rgba {
    let preset = match picture {
        Picture::Drawing(drawing) => return scene::ground_of(drawing),
        Picture::Scene(scene) => scene.preset,
        _ => Preset::Classic,
    };
    chart::chart_palette(preset).resolve(Token::Bg)
}

/// A figure with no revision: being drawn, or failed.
fn waiting(record: &FigureRecord, place: &Place, cx: &mut Context<AppState>) -> AnyElement {
    let size = theme::font(Family::Conversation, Role::Label);
    let brief = record.brief.clone().map(|brief| {
        div()
            .w_full()
            .line_clamp(4)
            .text_size(size)
            .text_color(theme::text_muted())
            .child(brief)
    });
    let mut body = div()
        .w_full()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .rounded_md()
        .bg(theme::app_bg());
    if let FigureState::Failed { reason } = &record.state {
        body = body.child(failure(record, reason, place, cx));
    } else {
        let who = match &record.model {
            Some(model) => format!("{model} is drawing\u{2026}"),
            None => "Drawing\u{2026}".to_string(),
        };
        body = body.child(loading(eid(place.id, &record.id, "wait"), Some(&who)));
    }
    body.children(brief).into_any_element()
}

/// What happens to a figure that already has a picture: a redraw runs, or the last one failed.
fn progress(
    record: &FigureRecord,
    place: &Place,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    match &record.state {
        FigureState::Ready => None,
        FigureState::Drawing => Some(
            loading(
                eid(place.id, &record.id, "wait"),
                Some("A new revision is being drawn\u{2026}"),
            )
            .into_any_element(),
        ),
        FigureState::Failed { reason } => Some(failure(record, reason, place, cx)),
    }
}

fn failure(
    record: &FigureRecord,
    reason: &str,
    place: &Place,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let retry = match place.home {
        Home::Agent(agent) => {
            let figure = record.id.clone();
            Some(ghost_button(
                eid(place.id, &record.id, "retry"),
                Some(IconName::RefreshCw),
                "Retry",
                on(&cx.entity(), move |this, _, _| {
                    this.retry_figure(agent, figure.clone())
                }),
            ))
        }
        Home::Project(_) => None,
    };
    div()
        .w_full()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(theme::font(Family::Conversation, Role::Label))
                .text_color(theme::danger())
                .child(format!("Not drawn: {reason}")),
        )
        .children(retry)
        .into_any_element()
}

/// A revision whose source does not draw here.
fn refused(
    record: &FigureRecord,
    drawn: &Drawn,
    reason: &str,
    place: &Place,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let correct = match place.home {
        Home::Agent(agent) => {
            let text = figures::correction(record, reason);
            Some(ghost_button(
                eid(place.id, &record.id, "correct"),
                Some(IconName::Bot),
                "Ask the agent to correct it",
                on(&cx.entity(), move |this, window, cx| {
                    this.add_to_composer(agent, &text, window, cx)
                }),
            ))
        }
        Home::Project(_) => None,
    };
    div()
        .w_full()
        .flex()
        .flex_col()
        .items_start()
        .gap_2()
        .child(fence::code(
            &excerpt(&drawn.source),
            Some((format!("Not drawn: {reason}"), true)),
        ))
        .children(correct)
        .into_any_element()
}

/// The first lines of a source, and how many follow. Copy gives all of it.
fn excerpt(source: &str) -> String {
    let total = source.lines().count();
    if total <= SOURCE_LINES {
        return source.to_string();
    }
    let head: Vec<&str> = source.lines().take(SOURCE_LINES).collect();
    format!(
        "{}\n\u{2026} {} more lines",
        head.join("\n"),
        total - SOURCE_LINES
    )
}

/// A click handler over the window's own state.
pub(super) fn on(
    view: &Entity<AppState>,
    act: impl Fn(&mut AppState, &mut Window, &mut Context<AppState>) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let act = crate::ui::handler(view, act);
    move |_, window, cx| act(window, cx)
}

fn eid(prefix: &str, id: &FigureId, part: &str) -> ElementId {
    ElementId::Name(format!("{prefix}-{id}-{part}").into())
}

pub(super) fn small(button: gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div> {
    button.size(px(22.))
}

// ── The dialog ──────────────────────────────────────────────────

/// The left of the dialog's footer: the revisions, the steps, the selected node, Copy and Save.
pub fn dialog_controls(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let Some(dialog) = app.figure_dialog() else {
        return div().into_any_element();
    };
    let Some(drawn) = dialog.drawn() else {
        return div().into_any_element();
    };
    let view = cx.entity();
    let word = |text: String| {
        div()
            .flex_none()
            .text_size(theme::font(Family::Chrome, Role::Label))
            .text_color(theme::text_muted())
            .child(text)
    };
    let group = || div().flex().flex_none().items_center().gap_1();

    let revisions = (dialog.record.revisions.len() > 1).then(|| {
        let (back, next) = (app.figure_neighbour(-1), app.figure_neighbour(1));
        let go = |to: Option<usize>| {
            on(&view, move |this, _, cx| {
                if let Some(to) = to {
                    this.show_figure_revision(to, cx)
                }
            })
        };
        group()
            .child(icon_button_if(
                "figure-revision-back",
                IconName::ChevronLeft,
                "Previous revision",
                back.is_some(),
                go(back),
            ))
            .child(word(format!(
                "Revision {} of {}",
                dialog.record.number(dialog.revision),
                dialog.record.number(dialog.record.revisions.len() - 1)
            )))
            .child(icon_button_if(
                "figure-revision-next",
                IconName::ChevronRight,
                "Next revision",
                next.is_some(),
                go(next),
            ))
    });

    let count = drawn.steps.len();
    let steps = (count > 0 && drawn.scene.is_some()).then(|| {
        let playing = dialog.playing.is_some();
        group()
            .child(icon_button(
                "figure-step-back",
                IconName::ArrowLeft,
                "Previous step",
                false,
                on(&view, |this, _, cx| this.step_figure(false, cx)),
            ))
            .child(icon_button(
                "figure-step-play",
                if playing {
                    IconName::Pause
                } else {
                    IconName::Play
                },
                if playing { "Pause" } else { "Play the steps" },
                playing,
                on(&view, |this, _, cx| this.play_figure(cx)),
            ))
            .child(icon_button(
                "figure-step-next",
                IconName::ArrowRight,
                "Next step",
                false,
                on(&view, |this, _, cx| this.step_figure(true, cx)),
            ))
            .child(word(match dialog.step {
                Some(at) => format!("Step {} of {count}", at + 1),
                None => format!("{count} steps"),
            }))
    });

    // The caption of the step, else what the selected node says about itself.
    let node = app.dialog_node(cx);
    let caption = dialog
        .step
        .and_then(|at| drawn.steps.get(at)?.caption.clone())
        .or_else(|| {
            let meta = drawn.nodes.get(node.as_ref()?)?;
            Some(match &meta.note {
                Some(note) => format!("{}: {note}", meta.label),
                None => meta.label.clone(),
            })
        });
    let caption = div()
        .flex_1()
        .min_w(px(0.))
        .truncate()
        .text_size(theme::font(Family::Chrome, Role::Body))
        .text_color(theme::text())
        .children(caption);

    let ask = matches!(dialog.home, Home::Agent(_)).then(|| {
        ghost_button(
            "figure-ask",
            None,
            "Ask about this",
            on(&view, |this, window, cx| this.ask_about_figure(window, cx)),
        )
    });
    let picture = app.figure_picture_peek(&dialog.record, dialog.revision);
    let exports = exports(
        "figure-dialog",
        dialog.home,
        &dialog.record,
        dialog.revision,
        picture.size().is_some(),
        cx,
    );
    div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .items_center()
        .gap_3()
        .children(revisions)
        .children(steps)
        .child(caption)
        .children(ask)
        .child(group().children(exports))
        .into_any_element()
}

// ── The menus ───────────────────────────────────────────────────

/// The open Copy or Save menu, painted at the window's root.
pub fn menu_overlay(app: &AppState, cx: &mut Context<AppState>) -> Option<AnyElement> {
    let menu = app.figures.menu.as_ref()?;
    if app.workbench.open_menu != Some(MenuId::Figure) {
        return None;
    }
    let pictured = menu.pictured;
    let items = Export::ALL
        .iter()
        .map(|export| {
            let mut item = ContextItem::new(match menu.act {
                MenuAct::Copy => format!("Copy as {}", export.label()),
                MenuAct::Save => format!("Save as {}\u{2026}", export.label()),
            });
            item.enabled = pictured || *export == Export::Source;
            item
        })
        .collect();
    let (view, away) = (cx.entity(), cx.entity());
    Some(
        context_menu_on(
            MODAL_MENU_LAYER,
            "figure-menu",
            point(px(menu.at.0), px(menu.at.1)),
            items,
            move |ix, window, cx| {
                view.update(cx, |this, cx| {
                    this.pick_figure_menu(Export::ALL[ix], window, cx)
                })
            },
            move |_, cx| away.update(cx, |this, cx| this.close_menu(cx)),
        )
        .into_any_element(),
    )
}

// ── The tab ─────────────────────────────────────────────────────

/// Registers the tab of a figure from an agent in a terminal pane.
pub fn panel(reg: &mut Registry<ExtPanelSpec>) {
    register(
        reg,
        ExtPanelSpec {
            id: ids::FIGURE_PANEL,
            title: |app, key, _| match shown(app, key) {
                Some((_, record)) => record.title.clone().into(),
                None => "Figure".into(),
            },
            render: tab,
            closed: Some(|app, key, _| {
                if let Some(id) = figure_of(key) {
                    app.figures.shown.remove(&id);
                }
            }),
            home: Region::Centre,
        },
    );
}

fn figure_of(key: &str) -> Option<FigureId> {
    FigureId::parse(key.split_once('/')?.1)
}

fn shown<'a>(app: &'a AppState, key: &str) -> Option<(Home, &'a Shared)> {
    let (project, record) = app.figures.shown.get(&figure_of(key)?)?;
    Some((Home::Project(*project), record))
}

/// The same figure at the size of its tab, under a camera.
fn tab(app: &AppState, key: &str, window: &mut Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some((home, record)) = shown(app, key) else {
        return crate::ui::viewer::note("This figure is closed.", theme::text_faint());
    };
    let place = Place {
        id: "figure-tab",
        home,
        width: 0.0,
        drawn_by: None,
    };
    let hover = SharedString::from(key.to_string());
    let last = record.revisions.len().checked_sub(1);
    let picture = last.map(|last| app.figure_picture(record, last));
    let head = header(record, picture.as_ref(), &place, &hover, cx);
    let body = match last.zip(picture) {
        None => div()
            .p_3()
            .child(waiting(record, &place, cx))
            .into_any_element(),
        Some((last, picture)) => {
            let drawn = &record.revisions[last];
            let camera = format!("{TAB_CAMERA}{}", record.id);
            match picture {
                Picture::Scene(scene) => zoom_modal::scene_body(app, &camera, &scene, window, cx),
                Picture::Image(image) => {
                    crate::ui::viewer::diagram::surface(app, &camera, image, cx)
                }
                Picture::Drawing(drawing) => scene::drawing_live(app, &camera, drawing, cx),
                Picture::Blocks(blocks) => zoom_modal::blocks_body(&camera, &blocks),
                Picture::Pending => crate::ui::viewer::note("Drawing\u{2026}", theme::text_faint()),
                Picture::Refused(reason) => div()
                    .p_3()
                    .child(refused(record, drawn, &reason, &place, cx))
                    .into_any_element(),
                Picture::Unsupported(format) => div()
                    .p_3()
                    .child(fence::code(
                        &excerpt(&drawn.source),
                        Some((format!("This build cannot draw {}", format.id()), false)),
                    ))
                    .into_any_element(),
            }
        }
    };
    div()
        .size_full()
        .flex()
        .flex_col()
        .min_h(px(0.))
        .group(hover.clone())
        .bg(theme::pane_bg())
        .child(
            div()
                .flex_none()
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(theme::border())
                .child(head),
        )
        .child(div().flex_1().min_h(px(0.)).flex().flex_col().child(body))
        .into_any_element()
}
