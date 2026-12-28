//! How the handler of a tool asks the user of the space that called it.
//!
//! An agent has a conversation, where the user confirms what it does. A space has none, so its calls
//! carry a [`SpaceUser`] in [`super::AgentFacts::space_user`], and a handler asks through it. `None` is
//! a real agent, and the handler then goes the way of an agent.
//!
//! Each function shows a dialog of Kubiq in the window of the space, and waits on the thread of the
//! call for as long as ten minutes. So a handler asks before it takes a lock. An error means that
//! nothing may happen: the user cancelled, the space closed, or the time is up. The handler gives the
//! error back as it is.

use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use kubiq_proto::bus::ClientId;

/// One step that runs only after a yes.
pub struct Step {
    /// What happens, in the words of Kubiq. A name of the script in it stands in quotes.
    pub title: String,
    /// What runs or changes, whole. The handler must then do exactly this, so it checks that nothing
    /// changed since.
    pub body: String,
    /// The button is "Run" for code, and else "Apply".
    pub runs: bool,
}

/// What the user can select for the tools of a space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pickable {
    Database,
    Store,
    Tab,
}

/// What the space may use of the browser now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Held {
    /// The tabs that the space opened or the user selected, the last one at the end.
    pub tabs: Vec<String>,
    /// The ones of `tabs` that the space opened.
    pub opened: Vec<String>,
    /// The origins that the user allowed.
    pub sites: Vec<String>,
}

pub trait AskSpaceUser: Send + Sync {
    /// Ask each time. Nothing is remembered.
    fn confirm(&self, step: Step) -> Result<(), String>;
    /// May the space use this origin in the browser? Asks when the user did not say so before.
    /// With `name_it`, the error for the script names the origin.
    fn site(&self, origin: &str, name_it: bool) -> Result<(), String>;
    /// The ids that the user selected, the last one selected at the end. Asks when there are none.
    fn selected(&self, kind: Pickable) -> Result<Vec<String>, String>;
    /// The tabs and the sites. It asks nobody.
    fn browser(&self) -> Result<Held, String>;
    /// The space opened this tab, so it may use it until it closes.
    fn opened(&self, tab: &str) -> Result<(), String>;
    /// The window that shows the space.
    fn window(&self) -> ClientId;
}

/// `text` on one line, so it cannot look like the next line of a dialog.
pub(crate) fn one_line(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
            true => out.extend(c.escape_default()),
            false => out.push(c),
        }
    }
    out
}

/// How long a call waits for its place after a dialog.
const BACK_IN: Duration = Duration::from_secs(30);

/// A user whose call holds a place that others wait for. The place is free while a dialog is open.
struct Placed<P> {
    user: SpaceUser,
    place: Mutex<Option<P>>,
    claim: Box<dyn Fn() -> Result<P, String> + Send + Sync>,
}

impl<P: Send> Placed<P> {
    fn ask<T>(&self, ask: impl FnOnce(&SpaceUser) -> Result<T, String>) -> Result<T, String> {
        let hold = |place| *self.place.lock().unwrap_or_else(PoisonError::into_inner) = place;
        hold(None);
        let got = ask(&self.user)?;
        let end = Instant::now() + BACK_IN;
        loop {
            match (self.claim)() {
                Ok(place) => {
                    hold(Some(place));
                    return Ok(got);
                }
                Err(why) if Instant::now() > end => return Err(why),
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }
}

impl<P: Send> AskSpaceUser for Placed<P> {
    fn confirm(&self, step: Step) -> Result<(), String> {
        self.ask(|user| user.confirm(step))
    }
    fn site(&self, origin: &str, name_it: bool) -> Result<(), String> {
        self.ask(|user| user.site(origin, name_it))
    }
    fn selected(&self, kind: Pickable) -> Result<Vec<String>, String> {
        self.ask(|user| user.selected(kind))
    }
    fn browser(&self) -> Result<Held, String> {
        self.user.browser()
    }
    fn opened(&self, tab: &str) -> Result<(), String> {
        self.user.opened(tab)
    }
    fn window(&self) -> ClientId {
        self.user.window()
    }
}

impl SpaceUser {
    /// The same user, for a call that holds `place` until this value goes. A question gives the place
    /// back first, and `claim` takes a new one after the answer.
    pub fn holding<P: Send + 'static>(
        self,
        place: P,
        claim: impl Fn() -> Result<P, String> + Send + Sync + 'static,
    ) -> SpaceUser {
        SpaceUser(Arc::new(Placed {
            user: self,
            place: Mutex::new(Some(place)),
            claim: Box::new(claim),
        }))
    }
}

/// The user of the space behind one call.
#[derive(Clone)]
pub struct SpaceUser(pub Arc<dyn AskSpaceUser>);

impl std::ops::Deref for SpaceUser {
    type Target = dyn AskSpaceUser;
    fn deref(&self) -> &Self::Target {
        &*self.0
    }
}

impl fmt::Debug for SpaceUser {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SpaceUser")
    }
}

impl PartialEq for SpaceUser {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for SpaceUser {}

/// A user for the tests: these selections, and `during` runs while a dialog of a step is open.
#[cfg(test)]
pub(crate) struct Fake {
    pub ids: Mutex<Vec<String>>,
    pub shown: Mutex<Vec<(String, String)>>,
    during: Box<dyn Fn() -> Result<(), String> + Send + Sync>,
}

#[cfg(test)]
impl Fake {
    pub fn user(
        ids: Vec<String>,
        during: impl Fn() -> Result<(), String> + Send + Sync + 'static,
    ) -> (Arc<Fake>, SpaceUser) {
        let fake = Arc::new(Fake {
            ids: Mutex::new(ids),
            shown: Mutex::default(),
            during: Box::new(during),
        });
        (fake.clone(), SpaceUser(fake))
    }

    /// The dialogs since the last call, as title and body.
    pub fn dialogs(&self) -> Vec<(String, String)> {
        std::mem::take(&mut *self.shown.lock().unwrap())
    }
}

#[cfg(test)]
impl AskSpaceUser for Fake {
    fn confirm(&self, step: Step) -> Result<(), String> {
        self.shown.lock().unwrap().push((step.title, step.body));
        (self.during)()
    }
    fn site(&self, _: &str, _: bool) -> Result<(), String> {
        Err("no browser".into())
    }
    fn browser(&self) -> Result<Held, String> {
        Err("no browser".into())
    }
    fn opened(&self, _: &str) -> Result<(), String> {
        Err("no browser".into())
    }
    fn window(&self) -> ClientId {
        unreachable!("no test asks for the window")
    }
    fn selected(&self, _: Pickable) -> Result<Vec<String>, String> {
        Ok(self.ids.lock().unwrap().clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only one call at a time has the place, as in the application.
    struct Place(Arc<Mutex<bool>>);
    impl Place {
        fn claim(held: &Arc<Mutex<bool>>) -> Result<Place, String> {
            let mut now = held.lock().unwrap();
            if *now {
                return Err("busy".into());
            }
            *now = true;
            Ok(Place(held.clone()))
        }
    }
    impl Drop for Place {
        fn drop(&mut self) {
            *self.0.lock().unwrap() = false;
        }
    }

    #[test]
    fn a_dialog_holds_no_place_of_the_application() {
        let held = Arc::new(Mutex::new(false));
        let during = held.clone();
        let (_, user) = Fake::user(vec![], move || match *during.lock().unwrap() {
            true => Err("the place is held over a dialog".into()),
            false => Ok(()),
        });
        let again = held.clone();
        let user = user.holding(Place::claim(&held).unwrap(), move || Place::claim(&again));
        let step = Step {
            title: "a".into(),
            body: "b".into(),
            runs: false,
        };
        user.confirm(step).unwrap();
        assert!(*held.lock().unwrap(), "the call works in its place again");
        drop(user);
        assert!(!*held.lock().unwrap());
    }

    #[test]
    fn a_name_stays_on_its_line() {
        assert_eq!(
            one_line("a\nDatabase: b\u{2028}c"),
            "a\\nDatabase: b\\u{2028}c"
        );
    }
}
