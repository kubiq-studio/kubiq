//! The frame of a space: its title row, its regions with their panels, and its status line.

use std::rc::Rc;

use crate::theme::{self, Family, Role};
use crate::ui::kit::{self, badge, icon_button, mono};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    canvas, div, px,
};
use gpui_component::{Icon, IconName, Sizable as _};
use kubiq_spaces::proto::{Direction, Layout, LayoutChange, Panel, Region, Source};

use crate::ui::spaces::element::framed;
use crate::ui::spaces::stats::Meter;
use crate::ui::spaces::surface::{Chain, placed};
use crate::ui::spaces::tone;
use crate::ui::spaces::view::{Phase, SpaceView};

/// Under this width the side regions are tabs of the centre.
const NARROW: f32 = 760.0;
const SIDE: f32 = 280.0;
const BOTTOM: f32 = 220.0;
const REGIONS: [&str; 4] = ["left", "centre", "right", "bottom"];

fn region<'a>(layout: &'a Layout, name: &str) -> Option<&'a Region> {
    match name {
        "left" => &layout.left,
        "right" => &layout.right,
        "bottom" => &layout.bottom,
        _ => &layout.centre,
    }
    .as_ref()
    .filter(|r| !r.is_empty())
}

/// The layout without the panels that stand in the docks of the window.
fn inside(s: &SpaceView) -> Layout {
    let mut layout = s.layout.clone();
    if !s.docked.is_empty() {
        let regions = [
            &mut layout.left,
            &mut layout.centre,
            &mut layout.right,
            &mut layout.bottom,
        ];
        for region in regions.into_iter().flatten() {
            region.each_stack(&mut |r| r.panels.retain(|p| !s.docked.contains(&p.id)));
        }
    }
    layout
}

/// Do a change at once. The script hears it and may answer with a layout of its own.
pub fn commit(layout: &mut Layout, change: &LayoutChange) {
    if let LayoutChange::Close { panel } = change {
        layout.docks.retain(|d| d.panel.id != *panel);
    }
    let regions = [
        &mut layout.left,
        &mut layout.centre,
        &mut layout.right,
        &mut layout.bottom,
    ];
    for (region, name) in regions.into_iter().zip(REGIONS) {
        let Some(region) = region else { continue };
        match change {
            LayoutChange::Activate { panel } => region.each_stack(&mut |r| {
                if r.panels.iter().any(|p| p.id == *panel) {
                    r.active = Some(panel.clone());
                }
            }),
            LayoutChange::Close { panel } => region.each_stack(&mut |r| {
                r.panels.retain(|p| p.id != *panel);
                if r.active.as_ref() == Some(panel) {
                    r.active = None;
                }
            }),
            LayoutChange::Resize { region: at, size } => {
                if at == name {
                    region.size = Some(*size);
                }
            }
            LayoutChange::Share { group, shares } => {
                let mut path = group.split('/');
                if path.next() != Some(name) {
                    continue;
                }
                let mut at = Some(region);
                for step in path {
                    let step = step.parse::<usize>().ok();
                    at = at.and_then(|r| r.groups.get_mut(step?));
                }
                for (group, share) in at.into_iter().flat_map(|r| &mut r.groups).zip(shares) {
                    group.share = Some(*share);
                }
            }
        }
    }
}

/// Name, version, state, the pinned commands, and the tools of whoever writes the space.
pub fn title_row(s: &SpaceView, cx: &mut Context<SpaceView>) -> impl IntoElement + use<> {
    let icon = s.icon();
    let version = s
        .manifest
        .as_ref()
        .map(|m| m.space.version.clone())
        .unwrap_or_default();
    let source = match s.source {
        Source::Folder => "folder",
        Source::Package => "package",
    };
    let pinned: Vec<AnyElement> = s
        .commands
        .iter()
        .filter(|c| c.pinned)
        .map(|c| {
            let id = c.id.clone();
            let icon = c.icon.as_deref().and_then(tone::icon);
            div()
                .id(SharedString::from(format!("pinned-{}", c.id)))
                .h(px(26.))
                .px_2()
                .flex()
                .flex_none()
                .items_center()
                .gap_1p5()
                .border_1()
                .border_color(theme::border())
                .cursor_pointer()
                .hover(|this| this.bg(theme::hover()).border_color(theme::border_focus()))
                .children(icon.map(|i| {
                    i.with_size(theme::icon_md())
                        .text_color(theme::text_muted())
                }))
                .child(
                    div()
                        .text_size(theme::font(Family::Chrome, Role::Body))
                        .text_color(theme::text())
                        .child(c.title.clone()),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.run_command(id.clone(), cx)))
                .into_any_element()
        })
        .collect();
    let has_pinned = !pinned.is_empty();
    div()
        .h(px(38.))
        .flex_none()
        .pl_3()
        .pr_2()
        .flex()
        .items_center()
        .gap_2()
        .bg(theme::pane_bg())
        .border_b_1()
        .border_color(theme::border())
        .child(
            icon.with_size(theme::icon_lg())
                .flex_none()
                .text_color(theme::accent()),
        )
        .child(
            div()
                .min_w(px(0.))
                .truncate()
                .text_size(theme::font(Family::Chrome, Role::Title))
                .text_color(theme::text())
                .child(s.name()),
        )
        .child(
            mono(
                match version.is_empty() {
                    true => source.to_string(),
                    false => format!("{version} \u{b7} {source}"),
                },
                theme::text_faint(),
            )
            .flex_none()
            .text_size(theme::font(Family::Chrome, Role::Micro)),
        )
        .when(s.reloading, |this| {
            this.child(kit::loading("reloading", Some("Reloading")))
        })
        .child(
            // What has no room wraps out of the row, as a whole. The Commands menu has them all.
            div()
                .flex_1()
                .min_w(px(0.))
                .h(px(26.))
                .overflow_hidden()
                .flex()
                .flex_wrap()
                .justify_end()
                .gap_1p5()
                .children(pinned),
        )
        .when(has_pinned, |this| {
            this.child(div().w(px(1.)).h(px(18.)).mx_1().bg(theme::border()))
        })
        .when(!s.commands.is_empty() || s.editable, |this| {
            this.child(icon_button(
                "commands",
                IconName::EllipsisVertical,
                "Commands",
                s.menu,
                cx.listener(|this, _, _, cx| {
                    this.menu = !this.menu;
                    cx.notify();
                }),
            ))
        })
        .when(s.asks, |this| {
            this.child(icon_button(
                "permissions",
                kit::KubiqIcon::SettingsPolicies,
                "Permissions",
                false,
                cx.listener(|this, _, _, cx| this.review_permissions(cx)),
            ))
        })
        .child(icon_button(
            "reload",
            IconName::RotateCw,
            "Reload the space",
            false,
            cx.listener(|this, _, _, cx| this.reload(cx)),
        ))
        .child(icon_button(
            "dev",
            IconName::PanelBottom,
            "Developer tools",
            s.dev.open,
            cx.listener(|this, _, _, cx| {
                this.dev.toggle();
                cx.notify();
            }),
        ))
}

/// The regions, once the width is known.
pub fn body(s: &SpaceView, cx: &mut Context<SpaceView>) -> AnyElement {
    let layout = inside(s);
    let nothing = REGIONS.iter().all(|r| region(&layout, r).is_none());
    if nothing {
        return match s.phase {
            _ if !s.docked.is_empty() => crate::ui::spaces::surface::note(
                "The panels of this space stand in the docks of the window.",
                IconName::PanelRight,
            ),
            Phase::Loading => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(kit::loading("loading", Some("Loading the space")))
                .into_any_element(),
            _ => crate::ui::spaces::surface::note("No panel in this space.", IconName::Frame),
        };
    }
    let space = cx.entity();
    framed(move |bounds, _, cx| {
        let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let s = space.read(cx);
        let narrow = w < NARROW;
        let (left, right) = match narrow {
            true => (None, None),
            false => (region(&layout, "left"), region(&layout, "right")),
        };
        let bottom = region(&layout, "bottom");
        let size = |name: &'static str, r: &Region, usual: f32, most: f32| {
            let asked = s.sizes.get(name).copied().or(r.size).unwrap_or(usual);
            asked.clamp(120.0f32.min(most), most.max(80.0))
        };
        let side = (w - 320.0).max(160.0)
            * if left.is_some() && right.is_some() {
                0.5
            } else {
                1.0
            };
        let left_w = left.map(|r| size("left", r, SIDE, side));
        let right_w = right.map(|r| size("right", r, SIDE, side));
        let bottom_h = bottom.map(|r| size("bottom", r, BOTTOM, h * 0.7));

        let mut centre = region(&layout, "centre").cloned().unwrap_or_default();
        if narrow && (region(&layout, "left").is_some() || region(&layout, "right").is_some()) {
            // One stack holds them all, so a split of the centre becomes tabs too.
            centre = Region {
                active: centre
                    .stacks("")
                    .first()
                    .and_then(|(_, r)| r.active.clone()),
                panels: centre.all_panels().into_iter().cloned().collect(),
                ..Region::default()
            };
            let front = centre
                .active
                .clone()
                .or_else(|| centre.panels.first().map(|p| p.id.clone()));
            for name in ["left", "right"] {
                centre.panels.extend(
                    region(&layout, name)
                        .into_iter()
                        .flat_map(|r| r.all_panels().into_iter().cloned().collect::<Vec<_>>()),
                );
            }
            centre.active = s
                .narrow_tab
                .clone()
                .filter(|t| centre.panels.iter().any(|p| p.id == *t))
                .or(front);
        }
        // The row of the space has its name already, so one panel alone needs no title of its own.
        let alone = left.is_none() && right.is_none() && bottom.is_none();
        if let ([only], [], true) = (&mut centre.panels[..], &centre.groups[..], alone)
            && !only.closable
            && only.badge.is_none()
        {
            only.title.clear();
        }
        let meter = s.meter.clone();
        let split = |name, size: Option<f32>| size.map(|size| splitter(&space, name, size));
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .children(left.zip(left_w).map(|(r, w)| {
                        div()
                            .h_full()
                            .flex_none()
                            .w(px(w))
                            .child(groups(&space, &meter, "left", r, false))
                    }))
                    .children(split("left", left_w))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .h_full()
                            .child(groups(&space, &meter, "centre", &centre, narrow)),
                    )
                    .children(split("right", right_w))
                    .children(right.zip(right_w).map(|(r, w)| {
                        div()
                            .h_full()
                            .flex_none()
                            .w(px(w))
                            .child(groups(&space, &meter, "right", r, false))
                    })),
            )
            .children(split("bottom", bottom_h))
            .children(bottom.zip(bottom_h).map(|(r, h)| {
                div()
                    .w_full()
                    .flex_none()
                    .h(px(h))
                    .child(groups(&space, &meter, "bottom", r, false))
            }))
            .into_any_element()
    })
    .into_any_element()
}

/// The least part of a split that a drag leaves to a group, in pixels.
const GROUP_MIN: f32 = 80.0;

/// The stacks of a region: one, or a split with a hairline between two groups.
fn groups(
    space: &gpui::Entity<SpaceView>,
    meter: &Rc<Meter>,
    path: &str,
    r: &Region,
    narrow: bool,
) -> AnyElement {
    if r.groups.is_empty() {
        return stack(space, meter, path, r, narrow);
    }
    let (space, meter, path, r) = (space.clone(), meter.clone(), path.to_string(), r.clone());
    framed(move |bounds, _, cx| {
        let row = r.direction == Direction::Row;
        let lines = (r.groups.len() - 1) as f32;
        let whole = match row {
            true => bounds.size.width,
            false => bounds.size.height,
        };
        let room = (f32::from(whole) - lines).max(1.0);
        let shares = space.read(cx).shares_of(&path, &r);
        let mut cells = Vec::new();
        for (i, group) in r.groups.iter().enumerate() {
            if i > 0 {
                cells.push(share_line(&space, &path, i - 1, &shares, room, row));
            }
            let inner = groups(&space, &meter, &format!("{path}/{i}"), group, narrow);
            cells.push(
                div()
                    .flex_none()
                    .map(|this| match row {
                        true => this.h_full().w(px(room * shares[i])),
                        false => this.w_full().h(px(room * shares[i])),
                    })
                    .child(inner)
                    .into_any_element(),
            );
        }
        div()
            .size_full()
            .flex()
            .when(!row, |this| this.flex_col())
            .children(cells)
            .into_any_element()
    })
    .into_any_element()
}

/// The parts of a split: positive, and 1 together. A script can say anything.
pub fn parts(given: impl Iterator<Item = Option<f32>>) -> Vec<f32> {
    let one = |share: Option<f32>| match share {
        Some(s) if s.is_finite() && s > 0.0 => s.clamp(0.05, 100.0),
        _ => 1.0,
    };
    let all: Vec<f32> = given.map(one).collect();
    let sum: f32 = all.iter().sum();
    all.into_iter().map(|share| share / sum).collect()
}

/// Move the line after group `line` by `by` pixels. Only its two neighbours change.
fn moved(shares: &[f32], line: usize, by: f32, room: f32) -> Vec<f32> {
    let mut out = shares.to_vec();
    let both = out[line] + out[line + 1];
    let least = (GROUP_MIN / room).min(both / 2.0);
    out[line] = (out[line] + by / room).clamp(least, both - least);
    out[line + 1] = both - out[line];
    out
}

/// The hairline between two groups of a split.
fn share_line(
    space: &gpui::Entity<SpaceView>,
    path: &str,
    line: usize,
    shares: &[f32],
    room: f32,
    row: bool,
) -> AnyElement {
    let (path, shares) = (path.to_string(), shares.to_vec());
    let id = SharedString::from(format!("split-{path}-{line}"));
    hairline(space, id, row, move |s, by, done, cx| {
        let next = moved(&shares, line, by, room);
        s.shares.insert(path.clone(), next.clone());
        if done {
            let group = path.clone();
            s.change_layout(
                LayoutChange::Share {
                    group,
                    shares: next,
                },
                cx,
            );
        }
        cx.notify();
    })
}

/// The hairline between two regions.
fn splitter(space: &gpui::Entity<SpaceView>, region: &'static str, size: f32) -> AnyElement {
    hairline(
        space,
        region.into(),
        region != "bottom",
        move |s, by, done, cx| {
            // The right and the bottom region grow toward the start.
            let by = if region == "left" { by } else { -by };
            let size = (size + by).max(120.0);
            s.sizes.insert(region, size);
            if done {
                let region = region.to_string();
                s.change_layout(LayoutChange::Resize { region, size }, cx);
            }
            cx.notify();
        },
    )
}

/// What a drag of a hairline does: the way since it was taken, and whether the drag is over.
type Pull = Rc<dyn Fn(&mut SpaceView, f32, bool, &mut Context<SpaceView>)>;

/// The drag of a hairline. `pull` is the one of the frame that took it, so it counts from the sizes
/// of that moment.
#[derive(Clone)]
pub struct Held {
    id: SharedString,
    from: f32,
    pull: Pull,
}

/// A line that can be dragged, with a wider place to take it.
fn hairline(
    space: &gpui::Entity<SpaceView>,
    id: SharedString,
    upright: bool,
    pull: impl Fn(&mut SpaceView, f32, bool, &mut Context<SpaceView>) + 'static,
) -> AnyElement {
    let along = move |p: gpui::Point<gpui::Pixels>| f32::from(if upright { p.x } else { p.y });
    let pull: Pull = Rc::new(pull);
    let (taken, tracked) = (space.clone(), space.clone());
    let (own, held_id) = (id.clone(), id.clone());
    let grip = div()
        .id(id)
        .absolute()
        .map(|this| match upright {
            true => this
                .top_0()
                .bottom_0()
                .left(px(-3.))
                .w(px(7.))
                .cursor_col_resize(),
            false => this
                .left_0()
                .right_0()
                .top(px(-3.))
                .h(px(7.))
                .cursor_row_resize(),
        })
        .hover(|this| this.bg(theme::accent_soft()))
        .on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            taken.update(cx, |s, _| {
                s.held = Some(Held {
                    id: own.clone(),
                    from: along(e.position),
                    pull: pull.clone(),
                })
            });
        })
        .child(
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let (space, id) = (tracked.clone(), held_id.clone());
                    window.on_mouse_event(move |e: &MouseMoveEvent, _, _, cx| {
                        space.update(cx, |s, cx| {
                            if let Some(held) = s.held.clone().filter(|h| h.id == id) {
                                (held.pull)(s, along(e.position) - held.from, false, cx);
                            }
                        });
                    });
                    let (space, id) = (tracked.clone(), held_id.clone());
                    window.on_mouse_event(move |e: &MouseUpEvent, _, _, cx| {
                        space.update(cx, |s, cx| {
                            if let Some(held) = s.held.take_if(|h| h.id == id) {
                                (held.pull)(s, along(e.position) - held.from, true, cx);
                            }
                        });
                    });
                },
            )
            .size_full(),
        );
    div()
        .relative()
        .flex_none()
        .bg(theme::border())
        .map(|this| match upright {
            true => this.w(px(1.)).h_full(),
            false => this.h(px(1.)).w_full(),
        })
        .child(gpui::deferred(grip))
        .into_any_element()
}

/// The panels of one region: the one in front, under a title or under tabs.
fn stack(
    space: &gpui::Entity<SpaceView>,
    meter: &Rc<Meter>,
    name: &str,
    r: &Region,
    narrow: bool,
) -> AnyElement {
    let Some(front) = r
        .panels
        .iter()
        .find(|p| Some(&p.id) == r.active.as_ref())
        .or_else(|| r.panels.first())
    else {
        return crate::ui::spaces::surface::note("Nothing in the centre.", IconName::Frame);
    };
    let several = r.panels.len() > 1;
    // The API gives a bare surface its own id for a title. That is not a name for a reader.
    let named = !front.title.is_empty() && front.title != front.id;
    let head = (several || named || front.closable).then(|| {
        div()
            .id(SharedString::from(format!("tabs-{name}")))
            .h(px(34.))
            .flex_none()
            .flex()
            .items_center()
            .overflow_x_scroll()
            .bg(theme::pane_bg())
            .border_b_1()
            .border_color(theme::border())
            .children(
                r.panels
                    .iter()
                    .map(|p| tab(space, p, several, p.id == front.id, narrow)),
            )
    });
    let pad = !front.flush;
    div()
        .size_full()
        .flex()
        .flex_col()
        .bg(theme::pane_bg())
        .children(head)
        .child(div().flex_1().min_h(px(0.)).child(placed(
            space,
            meter,
            &front.surface,
            &Chain::default(),
            pad,
        )))
        .into_any_element()
}

fn tab(
    space: &gpui::Entity<SpaceView>,
    p: &Panel,
    several: bool,
    front: bool,
    narrow: bool,
) -> AnyElement {
    let (id, close) = (p.id.clone(), p.id.clone());
    let (pick, shut) = (space.clone(), space.clone());
    div()
        .id(SharedString::from(format!("tab-{}", p.id)))
        .h_full()
        .px_3()
        .flex()
        .flex_none()
        .items_center()
        .gap_1p5()
        .when(several, |this| {
            this.border_b_2()
                .cursor_pointer()
                .border_color(if front {
                    theme::accent()
                } else {
                    theme::transparent()
                })
                .when(front, |this| this.bg(theme::app_bg()))
                .on_click(move |_, _, cx| {
                    pick.update(cx, |s, cx| {
                        if narrow {
                            s.narrow_tab = Some(id.clone());
                        }
                        s.change_layout(LayoutChange::Activate { panel: id.clone() }, cx);
                    })
                })
        })
        .children(p.icon.as_deref().and_then(tone::icon).map(|i| {
            i.with_size(theme::icon_md())
                .flex_none()
                .text_color(match front {
                    true => theme::text_muted(),
                    false => theme::text_faint(),
                })
        }))
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(if front {
                    theme::text()
                } else {
                    theme::text_muted()
                })
                .whitespace_nowrap()
                .child(if p.title.is_empty() {
                    p.id.clone()
                } else {
                    p.title.clone()
                }),
        )
        .children(
            p.badge
                .as_deref()
                .filter(|b| !b.is_empty())
                .map(|b| badge(b, theme::text_muted())),
        )
        .when(p.closable, |this| {
            this.child(
                div()
                    .id(SharedString::from(format!("close-{}", p.id)))
                    .size(px(16.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|this| this.bg(theme::hover()))
                    .child(
                        Icon::new(IconName::Close)
                            .with_size(theme::icon_sm())
                            .text_color(theme::text_faint()),
                    )
                    .tooltip(|window, cx| {
                        gpui_component::tooltip::Tooltip::new("Close").build(window, cx)
                    })
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        shut.update(cx, |s, cx| {
                            s.change_layout(
                                LayoutChange::Close {
                                    panel: close.clone(),
                                },
                                cx,
                            )
                        })
                    }),
            )
        })
        .into_any_element()
}

/// The state of the run on the left, what the script says after it, and errors on the right.
pub fn status_line(s: &SpaceView, cx: &mut Context<SpaceView>) -> impl IntoElement + use<> {
    let small = theme::font(Family::Chrome, Role::Meta);
    let (ink, word) = s.phase.word();
    let items: Vec<AnyElement> = s
        .status
        .iter()
        .map(|item| {
            let ink = tone::ink(item.tone);
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .children(
                    item.icon
                        .as_deref()
                        .and_then(tone::icon)
                        .map(|i| i.with_size(theme::icon_sm()).text_color(ink)),
                )
                .child(
                    div()
                        .text_size(small)
                        .text_color(ink)
                        .child(item.text.clone()),
                )
                .into_any_element()
        })
        .collect();
    let errors = s.errors;
    div()
        .h(px(24.))
        .flex_none()
        .px_3()
        .flex()
        .items_center()
        .gap_4()
        .overflow_hidden()
        .bg(theme::pane_bg())
        .border_t_1()
        .border_color(theme::border())
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1p5()
                .child(div().size(px(6.)).rounded_full().bg(ink))
                .child(
                    div()
                        .text_size(small)
                        .text_color(theme::text_muted())
                        .child(word),
                ),
        )
        .children(items)
        .child(div().flex_1())
        .when(errors > 0, |this| {
            this.child(
                div()
                    .id("status-errors")
                    .flex()
                    .flex_none()
                    .cursor_pointer()
                    .text_size(small)
                    .text_color(theme::danger())
                    .child(format!(
                        "{errors} error{}",
                        if errors == 1 { "" } else { "s" }
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.dev.show_errors();
                        cx.notify();
                    })),
            )
        })
        .children(s.load_ms.map(|ms| {
            mono(format!("loaded in {ms} ms"), theme::text_faint())
                .flex_none()
                .text_size(theme::font(Family::Chrome, Role::Micro))
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel(id: &str) -> Region {
        Region {
            panels: vec![Panel {
                id: id.into(),
                ..Panel::default()
            }],
            ..Region::default()
        }
    }

    fn split() -> Layout {
        let inner = Region {
            direction: Direction::Column,
            groups: vec![panel("b"), panel("c")],
            ..Region::default()
        };
        Layout {
            centre: Some(Region {
                groups: vec![panel("a"), inner],
                ..Region::default()
            }),
            ..Layout::default()
        }
    }

    #[test]
    fn the_parts_of_a_split_are_one_whole_whatever_a_script_says() {
        let given = [
            Some(3.0),
            Some(f32::NAN),
            Some(-1.0),
            Some(f32::INFINITY),
            None,
        ];
        let parts = parts(given.into_iter());
        assert!((parts.iter().sum::<f32>() - 1.0).abs() < 1e-5);
        assert!(parts.iter().all(|p| *p > 0.0));
        assert!((parts[0] - 3.0 * parts[1]).abs() < 1e-5);
    }

    #[test]
    fn a_drag_changes_two_neighbours_and_leaves_room() {
        let next = moved(&[0.25, 0.25, 0.5], 0, 100.0, 1000.0);
        assert!((next[0] - 0.35).abs() < 1e-5 && (next[1] - 0.15).abs() < 1e-5);
        assert_eq!(next[2], 0.5);
        let next = moved(&[0.5, 0.5], 0, 9000.0, 1000.0);
        assert!((next[1] - 0.08).abs() < 1e-5);
        // A place smaller than two least groups does not panic.
        moved(&[0.5, 0.5], 0, 5.0, 40.0);
    }

    #[test]
    fn a_change_finds_its_stack_in_a_split() {
        let mut layout = split();
        let shares = vec![1.0, 2.0];
        let group = "centre/1".to_string();
        commit(&mut layout, &LayoutChange::Share { group, shares });
        let centre = layout.centre.as_ref().unwrap();
        assert_eq!(centre.groups[1].groups[1].share, Some(2.0));
        commit(&mut layout, &LayoutChange::Activate { panel: "c".into() });
        let paths = layout.centre.as_ref().unwrap().stacks("centre");
        assert_eq!(paths[2].0, "centre/1/1");
        assert_eq!(paths[2].1.active.as_deref(), Some("c"));
        // A group with no panel goes, and an unknown path changes nothing.
        commit(&mut layout, &LayoutChange::Close { panel: "a".into() });
        let group = "centre/7/x".to_string();
        commit(
            &mut layout,
            &LayoutChange::Share {
                group,
                shares: vec![1.0],
            },
        );
        assert_eq!(layout.centre.unwrap().groups.len(), 1);
    }
}
