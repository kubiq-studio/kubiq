//! The **presentation** of a browser tab: its page alone fills the window, and the window is full
//! screen. No titlebar, rail, status bar, region, tab strip or address bar is drawn.
//!
//! It is a way to draw the window, not an arrangement. `ui::shell` draws the page in place of the
//! dock, and the dock does not change, so no panel closes and the saved layout says nothing about
//! it. The webview is the same one, so the page keeps its state. Nothing here is saved.
//!
//! The page has the keyboard, so its keys do not come through gpui. `ui::web_view` reads them from
//! native events and reports them here ([`PresentationAsk`]).

use std::time::Duration;
use web_time::Instant;

use super::*;
use crate::ui::web_view::{self, PresentationAsk};

/// The longest time between the two presses of Escape that end a presentation.
const DOUBLE_ESCAPE: Duration = Duration::from_millis(500);

/// How often the window's full screen state is read. The system changes it behind an animation and
/// ignores a request that comes during one, so one read and one request are not enough.
const WATCH: Duration = Duration::from_millis(200);

/// How many reads in a row have to agree before the state counts as settled. Longer than the
/// system's animation: a reading taken during one can be that of the state being left.
const SETTLED: usize = 5;

/// How many reads after a request the next one waits. Longer than the animation, so a request the
/// system took is not taken back.
const RETRY: usize = 5;

/// How many reads a request is worth. A system that refuses is not asked for ever.
const GIVE_UP: usize = 40;

/// The full screen state the window has to reach.
pub(super) struct Screen {
    want: bool,
    /// How many reads in a row agreed.
    agreed: usize,
    /// How many reads ago the system was last asked.
    waited: usize,
    reads: usize,
}

/// What to do after one read of the window's state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Wait,
    Toggle,
    Settled,
    GaveUp,
}

impl Screen {
    /// `asked`: the system was asked just now. It was not when its reading agrees already, which
    /// can be the reading of a state the window is on its way out of.
    fn new(want: bool, asked: bool) -> Self {
        Self {
            want,
            agreed: 0,
            waited: if asked { 0 } else { RETRY },
            reads: 0,
        }
    }

    fn read(&mut self, full: bool) -> Step {
        self.reads += 1;
        if full == self.want {
            self.agreed += 1;
            // The state can still turn against this one, at the end of an animation that was
            // running before. Then there is nothing to wait for.
            self.waited = RETRY;
            return match self.agreed >= SETTLED {
                true => Step::Settled,
                false => Step::Wait,
            };
        }
        self.agreed = 0;
        self.waited += 1;
        if self.reads >= GIVE_UP {
            return Step::GaveUp;
        }
        if self.waited < RETRY {
            return Step::Wait;
        }
        self.waited = 0;
        Step::Toggle
    }
}

/// The tab that fills the window.
pub(super) struct Presentation {
    key: String,
    place: place::Place,
    /// The window was not full screen before, so it is not after.
    windowed: bool,
    /// The window has been full screen since the start. It takes the length of an animation.
    arrived: bool,
    /// The last Escape that was not the second of two.
    escaped: Option<Instant>,
    /// The user opened or revealed another panel, which the page hides.
    overruled: bool,
    /// How many of the queued panel edits are known not to overrule it.
    seen: usize,
}

impl AppState {
    /// The browser tab that fills the window, if one does.
    pub fn presented(&self) -> Option<&str> {
        self.presentation.as_ref().map(|shown| shown.key.as_str())
    }

    /// Enter the presentation of tab `key`, or leave it.
    pub fn toggle_presentation(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        match self.presented() == Some(key) {
            true => self.end_presentation(window, cx),
            false => self.present(key, window, cx),
        }
    }

    fn present(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let held = self
            .open_project(cx)
            .is_some_and(|open| open.browser.tab(key).is_some());
        let Some(place) = self.place(cx).filter(|_| held) else {
            return;
        };
        self.end_presentation(window, cx);
        self.browser_dropdown = None;
        // A state that is not settled is one an earlier presentation asked for, and that one left
        // a window that was not full screen before it.
        let windowed = self.screen.is_some() || !window.is_fullscreen();
        web_view::set_presented(key, true);
        self.presentation = Some(Presentation {
            key: key.to_string(),
            place,
            windowed,
            arrived: !windowed,
            escaped: None,
            overruled: false,
            seen: self.pending_panels.len(),
        });
        match windowed {
            true => self.set_full_screen(true, window, cx),
            false => self.watch_screen(window, cx),
        }
        cx.notify();
    }

    /// Put the window back as it was. Nothing when no tab fills it.
    pub(super) fn end_presentation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = self.presentation.take() else {
            return;
        };
        web_view::set_presented(&shown.key, false);
        if shown.windowed {
            self.set_full_screen(false, window, cx);
        }
        cx.notify();
    }

    /// Ask the system for a full screen state, and again until the window has it ([`Screen`]).
    fn set_full_screen(&mut self, want: bool, window: &mut Window, cx: &mut Context<Self>) {
        let asked = window.is_fullscreen() != want;
        if asked {
            window.toggle_fullscreen();
        }
        self.screen = Some(Screen::new(want, asked));
        self.watch_screen(window, cx);
    }

    /// Read the window's state every [`WATCH`] while a presentation or an unsettled request needs
    /// it. One loop at a time.
    fn watch_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.screen_watching, true) {
            return;
        }
        cx.spawn_in(window, async move |this: WeakEntity<Self>, cx| {
            loop {
                cx.background_executor().timer(WATCH).await;
                let on = this.update_in(cx, |this, window, cx| this.read_screen(window, cx));
                if !matches!(on, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// One read. Answers whether another one is needed.
    fn read_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let full = window.is_fullscreen();
        match self.screen.as_mut().map(|screen| screen.read(full)) {
            Some(Step::Wait) => {}
            Some(Step::Toggle) => window.toggle_fullscreen(),
            Some(Step::Settled) => self.screen = None,
            Some(Step::GaveUp) => {
                tracing::warn!(target: "kubiq::browser", full, "the window did not change its full screen state");
                self.screen = None;
            }
            None => {
                if let Some(shown) = self.presentation.as_mut() {
                    if full {
                        shown.arrived = true;
                    } else if shown.arrived {
                        // The user left full screen by the system's own means.
                        self.end_presentation(window, cx);
                    }
                }
            }
        }
        self.screen_watching = self.presentation.is_some() || self.screen.is_some();
        self.screen_watching
    }

    // ── Another panel ───────────────────────────────────────────────
    //
    // The page hides every panel, so one the user opens has to end the presentation. A host
    // message can open a panel too, for an agent, and that does not. All messages come in at one
    // place (`Self::route_host`), and that place tells the two apart.

    /// The user brought another panel on screen with a window in hand, past the queue.
    pub(super) fn leave_presentation(&mut self) {
        if let Some(shown) = self.presentation.as_mut() {
            shown.overruled = true;
        }
    }

    /// The panels queued since the last call, or since [`Self::skip_opens`], are the user's.
    pub(super) fn note_user_opens(&mut self) {
        let Some(shown) = self.presentation.as_mut() else {
            return;
        };
        let other = self
            .pending_panels
            .iter()
            .skip(shown.seen)
            .any(|edit| match edit {
                PanelEdit::Open(kind) | PanelEdit::Reveal(kind) => {
                    kind.browser_key() != Some(shown.key.as_str())
                }
                PanelEdit::Close(_) => false,
            });
        shown.overruled |= other;
        shown.seen = self.pending_panels.len();
    }

    /// The panels queued so far are not the user's, or are answered: a message or the frame itself
    /// queued them.
    pub(super) fn skip_opens(&mut self) {
        if let Some(shown) = self.presentation.as_mut() {
            shown.seen = self.pending_panels.len();
        }
    }

    /// Escape was pressed at `at` with nothing over the page. The second press ends the
    /// presentation. A dialog or a menu that is up has its own use for the key.
    pub fn escape_presentation(
        &mut self,
        at: Instant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let covered = self.top_layer().is_some() || crate::ui::shell::overlaid(self, cx);
        let Some(shown) = self.presentation.as_mut() else {
            return;
        };
        if covered {
            shown.escaped = None;
            return;
        }
        let second = shown
            .escaped
            .is_some_and(|first| at.saturating_duration_since(first) <= DOUBLE_ESCAPE);
        match second {
            true => self.end_presentation(window, cx),
            false => shown.escaped = Some(at),
        }
    }

    /// Runs in every frame, before anything is drawn. Answers what the pages asked for, ends a
    /// presentation whose tab or place is gone or that hides what the user opened, and keeps the
    /// keyboard in the page.
    pub(super) fn settle_presentation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (key, ask) in std::mem::take(&mut self.presentation_asks) {
            match ask {
                PresentationAsk::Toggle => self.toggle_presentation(&key, window, cx),
                PresentationAsk::Escape(at) if self.presented() == Some(key.as_str()) => {
                    self.escape_presentation(at, window, cx)
                }
                PresentationAsk::Escape(_) => {}
            }
        }
        self.note_user_opens();
        let Some(shown) = &self.presentation else {
            return;
        };
        let held = self
            .open_project(cx)
            .is_some_and(|open| open.browser.tab(&shown.key).is_some());
        if shown.overruled || !held || self.place(cx) != Some(shown.place) {
            self.end_presentation(window, cx);
            return;
        }
        if self.top_layer().is_some()
            || crate::ui::shell::overlaid(self, cx)
            || self.presentation_focus.contains_focused(window, cx)
        {
            return;
        }
        // After the frame: the page has to be on screen before it can take the keyboard.
        let key = shown.key.clone();
        cx.defer_in(window, move |this, window, cx| {
            if this.presented() == Some(key.as_str()) && !web_view::enter_page(&key, window, cx) {
                this.presentation_focus.clone().focus(window, cx);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A window system that ignores a request during its animation.
    struct Os {
        full: bool,
        /// The reading changes when the animation starts, not when it ends.
        early: bool,
        left: usize,
    }

    /// The length of the animation, in reads.
    const ANIMATION: usize = 4;

    impl Os {
        fn toggle(&mut self) {
            if self.left == 0 {
                self.left = ANIMATION;
                self.full ^= self.early;
            }
        }

        fn pass(&mut self) {
            if self.left > 0 {
                self.left -= 1;
                self.full ^= !self.early && self.left == 0;
            }
        }

        fn ask(&mut self, want: bool) -> Screen {
            let asked = self.full != want;
            if asked {
                self.toggle();
            }
            Screen::new(want, asked)
        }

        fn run(&mut self, screen: &mut Screen) -> Step {
            loop {
                self.pass();
                match screen.read(self.full) {
                    Step::Wait => {}
                    Step::Toggle => self.toggle(),
                    end => return end,
                }
            }
        }
    }

    #[test]
    fn the_window_reaches_the_last_state_asked_for() {
        for early in [true, false] {
            for full in [true, false] {
                for gap in 0..=ANIMATION + 1 {
                    let mut os = Os {
                        full,
                        early,
                        left: 0,
                    };
                    // Asked to leave a state, and to come back while the window is on its way.
                    os.ask(!full);
                    for _ in 0..gap {
                        os.pass();
                    }
                    let mut back = os.ask(full);
                    assert_eq!(os.run(&mut back), Step::Settled);
                    for _ in 0..ANIMATION {
                        os.pass();
                    }
                    assert_eq!(os.full, full, "early {early}, gap {gap}");
                }
            }
        }
    }

    #[test]
    fn a_system_that_refuses_is_not_asked_for_ever() {
        let mut screen = Screen::new(true, true);
        let mut asked = 0;
        let end = loop {
            match screen.read(false) {
                Step::Wait => {}
                Step::Toggle => asked += 1,
                end => break end,
            }
        };
        assert_eq!(end, Step::GaveUp);
        assert!(asked > 0 && asked < GIVE_UP);
    }
}
