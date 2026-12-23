//! The project providers of the project on screen, and the questions in flight.
//!
//! One per window: a window points at one project at a time, and everything here follows it. The
//! settings pages, the work item list and the pull requests all read [`ProvidersState::rows`], and
//! all ask through [`crate::app::AppState::ask_providers`]. What only the settings pages need is in
//! [`crate::state::providers_page`].
//!
//! No code here asks which provider a row is. A difference comes from
//! [`kubiq_proto::providers::Traits`].

use std::collections::BTreeMap;

use kubiq_proto::connectors::Connection;
use kubiq_proto::ids::{BindingId, ConnectionId, ProjectId, TaskSrcQueryId};
use kubiq_proto::providers::{ProviderRow, ProvidersEvent, Work};
use kubiq_proto::tasksrc::{Binding, ProviderInfo};

use crate::state::items::ItemsAsk;
use crate::state::providers_page::{Explore, ProviderPage, ProvidersMenu, SettingsAsk};
use crate::state::pulls::PullsAsk;

/// What a question was asked for, which is who gets its answer. A new consumer adds a variant here
/// and its arm in `AppState::apply_providers_answer`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    /// The settings pages.
    Settings(SettingsAsk),
    /// The work items of the Tasks mode, its dialogs, and the cards of the board.
    Items(ItemsAsk),
    Pulls(PullsAsk),
}

impl Ask {
    /// Whether the question still waits after `event`. One about several providers gets an answer
    /// from each, and its asker drops it. A verb at an item sends the item first and its end after.
    pub fn waits_after(&self, event: &ProvidersEvent) -> bool {
        match event {
            ProvidersEvent::Items { .. } | ProvidersEvent::Pulls { .. } => true,
            ProvidersEvent::Refused { provider, .. } => {
                provider.is_some()
                    && matches!(
                        self,
                        Ask::Items(
                            ItemsAsk::List
                                | ItemsAsk::More
                                | ItemsAsk::Browse
                                | ItemsAsk::BrowseMore
                        ) | Ask::Pulls(PullsAsk::List)
                    )
            }
            ProvidersEvent::Item { .. } => {
                matches!(self, Ask::Items(ItemsAsk::Verb(_) | ItemsAsk::Copy(_)))
            }
            _ => false,
        }
    }
}

/// How many items the settings of one provider match, for its row in the list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub matches: u32,
    pub mine: u32,
}

#[derive(Default)]
pub struct ProvidersState {
    /// The project that everything below is about. An event of another project is dropped.
    pub project: Option<ProjectId>,
    /// The first configuration arrived. Until then an empty list means nothing.
    pub loaded: bool,
    /// Every project provider, drafts included.
    pub rows: Vec<ProviderRow>,
    pub work: Work,
    /// The providers that this build has.
    pub infos: Vec<ProviderInfo>,
    /// The questions in flight. An answer to any other id is dropped.
    pub asking: BTreeMap<TaskSrcQueryId, Ask>,

    /// What the last count of each active provider found.
    pub totals: BTreeMap<BindingId, Totals>,
    /// The provider page, while it is open.
    pub page: Option<ProviderPage>,
    /// The *Add project provider* dialog, with the connection that is picked.
    pub adding: Option<Option<ConnectionId>>,
    pub explore: Option<Explore>,
    /// Which picker of the settings pages is open.
    pub menu: Option<ProvidersMenu>,
}

impl ProvidersState {
    pub fn info(&self, binding: &Binding) -> Option<&ProviderInfo> {
        self.infos.iter().find(|info| info.id == binding.provider)
    }

    pub fn row(&self, id: BindingId) -> Option<&ProviderRow> {
        self.rows.iter().find(|row| row.binding.id == id)
    }

    /// The providers in use: every row that is not a draft.
    pub fn active(&self) -> impl Iterator<Item = &ProviderRow> {
        self.rows.iter().filter(|row| !row.binding.setup.draft)
    }

    /// How many providers in use answer, and which ones refused. `true` when one did.
    pub fn count_line(&self) -> Option<(String, bool)> {
        let all = self.active().count();
        let refused: Vec<&str> = self
            .active()
            .filter(|row| row.refused.is_some())
            .map(|row| row.binding.title())
            .collect();
        let live = all - refused.len();
        let noun = if all == 1 { "provider" } else { "providers" };
        let mut line = format!("{live} of {all} project {noun}");
        if !refused.is_empty() {
            line.push_str(&format!(" \u{b7} {} refused", refused.join(", ")));
        }
        (all > 0).then_some((line, !refused.is_empty()))
    }

    /// The provider of this build that a connection signs in to.
    pub fn info_for(&self, connection: &Connection) -> Option<&ProviderInfo> {
        self.infos
            .iter()
            .find(|info| info.connector == Some(connection.provider))
    }

    /// The connections that a project provider can use, in the order they are held.
    pub fn connections<'a>(&self, held: &'a [Connection]) -> Vec<&'a Connection> {
        held.iter()
            .filter(|one| self.info_for(one).is_some())
            .collect()
    }

    /// Whether copies are kept in step. One switch for the project, kept on each provider.
    pub fn keeps_in_step(&self) -> bool {
        self.rows.iter().any(|row| row.binding.setup.keep_in_step)
    }
}

/// A product with the name of an account at it. A connection that has the name of its product says
/// it once.
pub fn named(product: &str, account: &str) -> String {
    if product.trim().to_lowercase() == account.trim().to_lowercase() {
        product.to_string()
    } else {
        format!("{product} \u{b7} {account}")
    }
}

/// The question that an event answers. `None` is one that nobody asked for: a change that every
/// window hears about.
pub fn answers(event: &ProvidersEvent) -> Option<TaskSrcQueryId> {
    match event {
        ProvidersEvent::Containers { ask, .. }
        | ProvidersEvent::Described { ask, .. }
        | ProvidersEvent::Tested { ask, .. }
        | ProvidersEvent::Explored { ask, .. }
        | ProvidersEvent::Items { ask, .. }
        | ProvidersEvent::Item { ask, .. }
        | ProvidersEvent::NotFound { ask }
        | ProvidersEvent::People { ask, .. }
        | ProvidersEvent::Refused { ask, .. }
        | ProvidersEvent::Done { ask, .. }
        | ProvidersEvent::CopyDiff { ask, .. }
        | ProvidersEvent::Pulls { ask, .. }
        | ProvidersEvent::Pull { ask, .. } => Some(*ask),
        ProvidersEvent::Config { .. }
        | ProvidersEvent::Unreadable { .. }
        | ProvidersEvent::Draft { .. }
        | ProvidersEvent::ItemChanged { .. } => None,
    }
}
