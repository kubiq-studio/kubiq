//! The dialogs of Kubiq that one runtime opens: one at a time, and each one for a call that waits.
//!
//! A call takes a [`Turn`] and waits on its own thread, never on a loop. An explicit `pick` fails
//! while another dialog is open. A dialog that Kubiq opens by itself, for a call that needs an answer
//! of the user, waits in a short line. Two calls that need the same answer share one dialog.
//!
//! The line has the order in which the calls came to their dialog. A `pick` comes there on the loop, so
//! two of them keep the order of the script. A step of a tool comes there out of its handler, after work
//! that can take any time, so two calls that run at the same time can come in either order. A script that
//! needs an order awaits the first call. The line moves on when a dialog has its answer, so the step of
//! one call can still run while the next dialog is open.
//!
//! **The calm rule.** A script can ask in a loop, so [`CANCELS`] cancels in a row in one minute give
//! an error for one minute. The count is of the source of the code and lives as long as the process, so
//! a reload and a second window do not start a new one.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::instances::{Instance, InstanceKind};
use crate::picks::Browsing;
use crate::powers::{CallError, Code};
use crate::proto::{Chosen, PickAsk, Setup, Verb};

/// The calls that wait for a dialog, with the one that has it.
pub const LINE_CAP: usize = 8;
/// A call that opened a dialog by itself waits this long for its turn, and then for the answer.
pub const WAIT: Duration = Duration::from_secs(600);
/// This many cancels in a row in [`CALM`] stop all dialogs of the space for [`CALM`].
pub const CANCELS: usize = 3;
pub const CALM: Duration = Duration::from_secs(60);
/// After a cancel, the same dialog does not open by itself again for this long.
pub const AGAIN: Duration = Duration::from_secs(30);

type Answered = Result<Value, CallError>;

/// A step of a tool that runs only after a yes.
pub struct Confirm {
    /// What happens, in the words of Kubiq. A name of the script in it stands in quotes.
    pub title: String,
    /// What runs or changes, whole. The handler must then do exactly this.
    pub body: String,
    pub verb: Verb,
}

/// How the handler of a tool asks the user of the space that called it.
///
/// Each function shows a dialog in the window of the space and waits on the thread of the handler. An
/// error is a cancel, a space that closed or the end of the time, and the handler then does nothing.
/// Do not hold a lock or a place in a queue of the application over one of these.
pub trait AskUser: Send + Sync {
    /// Ask each time. Nothing is remembered.
    fn confirm(&self, step: Confirm) -> Result<(), CallError>;
    /// May the space use this origin in the browser? Asks when the user did not say so before.
    /// With `name_it`, the error names the origin.
    fn site(&self, origin: &str, name_it: bool) -> Result<(), CallError>;
    /// The ones that the user selected, the last one selected at the end. Asks when there are none.
    fn instances(&self, kind: InstanceKind) -> Result<Vec<Instance>, CallError>;
    /// The tabs and the sites of the browser that the space may use now. Asks nobody.
    fn browser(&self) -> Result<Browsing, CallError>;
    /// The space opened this tab, so it may use it until it closes.
    fn opened(&self, tab: &str) -> Result<(), CallError>;
}

/// How a call comes to its dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Way {
    /// The script asked for the dialog itself. The call fails while another one is open.
    Asked,
    /// Kubiq needs an answer for the call. It shares the dialog of the same key, or waits in the line.
    Needed,
}

/// What the user did.
#[derive(Clone, Default)]
pub struct Reply {
    /// Empty for a cancel.
    pub chosen: Chosen,
    pub remember: bool,
    pub setup: Option<Box<Setup>>,
}

/// For the window: a dialog that opens, or one that nobody waits for now.
pub(crate) enum Show {
    Open(u64, Box<PickAsk>),
    Over(u64),
}

/// The dialogs of one runtime. Without a window each of them fails.
#[derive(Default)]
pub struct Dialogs {
    /// The folder of the source of the code, for the calm rule.
    dir: PathBuf,
    /// Says to the loop of the instance that [`Dialogs::take`] has something.
    notice: Option<Arc<dyn Fn() + Send + Sync>>,
    /// The number of the runtime, so that a late answer to an older one opens nothing.
    generation: u64,
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    last: u64,
    closed: bool,
    /// The first one has the screen.
    line: VecDeque<Waiting>,
    /// The dialog that the window shows.
    shown: Option<u64>,
    reply: Option<Reply>,
    out: Vec<Show>,
}

struct Waiting {
    ticket: u64,
    key: String,
    result: Arc<OnceLock<Answered>>,
}

impl fmt::Debug for Dialogs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Dialogs")
    }
}

fn gone() -> CallError {
    CallError::fail("Closed before an answer: the space is closed or started again.")
}

impl Dialogs {
    pub fn new(dir: PathBuf, generation: u64, notice: Arc<dyn Fn() + Send + Sync>) -> Dialogs {
        Dialogs {
            dir,
            generation,
            notice: Some(notice),
            ..Dialogs::default()
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Take a place in the line. This does not wait, so the loop can keep the order of the calls.
    pub(crate) fn claim(self: &Arc<Self>, key: &str, way: Way) -> Result<Turn, CallError> {
        let mut state = self.lock();
        if state.closed {
            return Err(gone());
        }
        let same = state.line.iter().find(|w| !key.is_empty() && w.key == key);
        if let (Way::Needed, Some(same)) = (way, same) {
            return Ok(Turn {
                dialogs: self.clone(),
                ticket: None,
                key: key.into(),
                way,
                result: same.result.clone(),
            });
        }
        if (way == Way::Asked && !state.line.is_empty()) || state.line.len() >= LINE_CAP {
            return Err(CallError::fail(
                "another dialog of Kubiq is open. Wait for its answer.",
            ));
        }
        state.last += 1;
        let ticket = self.generation << 32 | state.last;
        let result = Arc::<OnceLock<Answered>>::default();
        state.line.push_back(Waiting {
            ticket,
            key: key.into(),
            result: result.clone(),
        });
        Ok(Turn {
            dialogs: self.clone(),
            ticket: Some(ticket),
            key: key.into(),
            way,
            result,
        })
    }

    /// The answer of the window. False when it is for no open dialog. Each dialog takes one.
    pub(crate) fn answer(&self, pick: u64, reply: Reply) -> bool {
        let mut state = self.lock();
        if state.closed || state.shown != Some(pick) {
            return false;
        }
        state.shown = None;
        state.reply = Some(reply);
        self.changed.notify_all();
        true
    }

    /// What the window has to hear.
    pub(crate) fn take(&self) -> Vec<Show> {
        std::mem::take(&mut self.lock().out)
    }

    /// The dialog that the window shows, also after [`Dialogs::close`].
    pub(crate) fn open(&self) -> Option<u64> {
        self.lock().shown
    }

    /// The runtime goes. Each call that waits ends with an error, and no answer counts.
    pub(crate) fn close(&self) {
        self.lock().closed = true;
        self.changed.notify_all();
    }

    /// Did the runtime go?
    pub(crate) fn closed(&self) -> bool {
        self.lock().closed
    }

    /// Wait until `ready` gives something, the runtime goes, or the time is up.
    fn wait<T>(
        &self,
        limit: Option<Duration>,
        mut ready: impl FnMut(&mut State) -> Option<T>,
    ) -> Result<T, CallError> {
        let end = limit.map(|limit| Instant::now() + limit);
        let mut state = self.lock();
        loop {
            if state.closed {
                return Err(gone());
            }
            if let Some(found) = ready(&mut state) {
                return Ok(found);
            }
            let left = end.map_or(CALM, |end| end.saturating_duration_since(Instant::now()));
            if left.is_zero() {
                return Err(CallError::new(
                    Code::Timeout,
                    "No answer to the dialog of Kubiq in time.",
                ));
            }
            let woken = self.changed.wait_timeout(state, left);
            state = woken.unwrap_or_else(|e| e.into_inner()).0;
        }
    }
}

/// The place of one call in the line, or its share in the dialog of another call.
pub(crate) struct Turn {
    dialogs: Arc<Dialogs>,
    /// `None` for a share.
    ticket: Option<u64>,
    key: String,
    way: Way,
    result: Arc<OnceLock<Answered>>,
}

impl Turn {
    /// Wait for the turn and do `work`, which can [`Turn::show`] one dialog. Each call that shares
    /// the turn gets the same result. `Null` stands for a cancel.
    pub fn run(self, work: impl FnOnce(&Self) -> Answered) -> Answered {
        let result = match self.ticket {
            None => {
                let shared = self.result.clone();
                self.dialogs.wait(None, |_| shared.get().cloned())?
            }
            Some(ticket) => {
                let limit = (self.way == Way::Needed).then_some(WAIT);
                let first = |state: &mut State| {
                    let first = state.line.front()?;
                    (first.ticket == ticket).then_some(())
                };
                let turn = self.dialogs.wait(limit, first);
                turn.and_then(|()| work(&self))
            }
        };
        let _ = self.result.set(result.clone());
        result
    }

    /// Does the calm rule let this dialog open now? [`Turn::show`] checks it too, so this is for a
    /// call whose dialog costs work to fill.
    pub fn may_show(&self) -> Result<(), CallError> {
        let needed = self.way == Way::Needed;
        let own = Some(self.key.as_str()).filter(|key| needed && !key.is_empty());
        calm(&self.dialogs.dir, |calm, now| calm.check(own, now))
    }

    /// Open the dialog and wait for the user. `None` is a cancel.
    pub fn show(&self, ask: PickAsk) -> Result<Option<Reply>, CallError> {
        let dialogs = &self.dialogs;
        let (Some(ticket), Some(notice)) = (self.ticket, &dialogs.notice) else {
            return Err(CallError::fail("No window for a dialog in this host."));
        };
        self.may_show()?;
        {
            let mut state = dialogs.lock();
            state.shown = Some(ticket);
            state.reply = None;
            state.out.push(Show::Open(ticket, Box::new(ask)));
        }
        notice();
        let limit = (self.way == Way::Needed).then_some(WAIT);
        let reply = dialogs.wait(limit, |state| state.reply.take());
        if let Err(e) = reply {
            let mut state = dialogs.lock();
            // A runtime that goes says it itself, for the dialog that is still on the screen.
            if !state.closed && state.shown.take().is_some() {
                state.out.push(Show::Over(ticket));
                drop(state);
                notice();
            }
            return Err(e);
        }
        let reply = reply?;
        let yes = !reply.chosen.0.is_empty() || reply.setup.is_some();
        calm(&dialogs.dir, |calm, now| calm.answer(&self.key, yes, now));
        Ok(yes.then_some(reply))
    }
}

/// The next call gets its turn, also when this one panicked.
impl Drop for Turn {
    fn drop(&mut self) {
        let Some(ticket) = self.ticket else { return };
        let failed = || Err(CallError::fail("The call failed inside the host."));
        self.result.get_or_init(failed);
        self.dialogs.lock().line.retain(|w| w.ticket != ticket);
        self.dialogs.changed.notify_all();
    }
}

/// What the user cancelled a short time ago.
#[derive(Default)]
struct Calm {
    in_a_row: VecDeque<Instant>,
    until: Option<Instant>,
    /// The last cancel of each dialog.
    last: HashMap<String, Instant>,
}

impl Calm {
    /// `own` is the key of a dialog that Kubiq opens by itself.
    fn check(&self, own: Option<&str>, now: Instant) -> Result<(), CallError> {
        let left = |end: Instant| end.checked_duration_since(now).filter(|d| !d.is_zero());
        let refuse = |why: &str, left: Duration| {
            let text = format!("{why} Next one possible in {} s.", left.as_secs() + 1);
            Err(CallError::denied("dialog", text))
        };
        if let Some(left) = self.until.and_then(left) {
            return refuse("Several dialogs cancelled.", left);
        }
        let last = own.and_then(|key| self.last.get(key));
        match last.and_then(|at| left(*at + AGAIN)) {
            Some(left) => refuse("Dialog cancelled.", left),
            None => Ok(()),
        }
    }

    fn answer(&mut self, key: &str, yes: bool, now: Instant) {
        if yes {
            self.in_a_row.clear();
            self.last.remove(key);
            return;
        }
        self.last.retain(|_, at| now.duration_since(*at) < AGAIN);
        self.last.insert(key.into(), now);
        self.in_a_row.push_back(now);
        self.in_a_row.retain(|at| now.duration_since(*at) < CALM);
        if self.in_a_row.len() >= CANCELS {
            self.in_a_row.clear();
            self.until = Some(now + CALM);
        }
    }
}

/// The folder of the source of `dir` for the dialogs that the script itself writes (`ui.confirm`,
/// `ui.prompt`). They have a count of their own, so a no to one of them stops no dialog of Kubiq.
fn own_dir(dir: &Path) -> PathBuf {
    dir.join("ui.dialog")
}

impl Dialogs {
    /// May the script open a dialog of its own now?
    pub(crate) fn may_open_own(&self) -> Result<(), CallError> {
        calm(&own_dir(&self.dir), |calm, now| calm.check(None, now))
    }

    /// The user answered a dialog of the script.
    pub(crate) fn answered_own(&self, yes: bool) {
        calm(&own_dir(&self.dir), |calm, now| calm.answer("", yes, now));
    }
}

fn calm<T>(dir: &Path, with: impl FnOnce(&mut Calm, Instant) -> T) -> T {
    static ALL: Mutex<Option<HashMap<PathBuf, Calm>>> = Mutex::new(None);
    let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
    let calm = all.get_or_insert_default().entry(dir.into()).or_default();
    with(calm, Instant::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_cancels_in_a_row_give_a_minute_of_calm() {
        let (mut calm, now) = (Calm::default(), Instant::now());
        let at = |s: u64| now + Duration::from_secs(s);
        calm.answer("a", false, at(0));
        // The dialog that opens by itself waits, and the one that the script asks for does not.
        assert_eq!(
            calm.check(Some("a"), at(29)).unwrap_err().code,
            Code::Denied
        );
        calm.check(Some("b"), at(1)).unwrap();
        calm.check(None, at(1)).unwrap();
        calm.check(Some("a"), at(30)).unwrap();
        calm.answer("b", false, at(31));
        // A yes between them starts the count again.
        calm.answer("b", true, at(32));
        calm.answer("a", false, at(33));
        calm.answer("b", false, at(34));
        calm.check(None, at(35)).unwrap();
        calm.answer("c", false, at(36));
        assert_eq!(calm.check(None, at(95)).unwrap_err().code, Code::Denied);
        calm.check(None, at(96)).unwrap();
        // Three cancels over a longer time are no loop.
        for s in [200, 240, 280, 320] {
            calm.answer("a", false, at(s));
            calm.check(None, at(s)).unwrap();
        }
    }
}
