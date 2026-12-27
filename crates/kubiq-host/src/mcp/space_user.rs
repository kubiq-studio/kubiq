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
use std::sync::Arc;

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
