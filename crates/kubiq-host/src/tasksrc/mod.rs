//! The task-source layer: what a provider must answer, what a project's board is bound to, and
//! the registry a boot fills.
//!
//! The neutral half — [`RemoteItem`] and the rest of the vocabulary — is
//! [`kubiq_proto::tasksrc`], because both halves of Kubiq eventually name it. What lives here is the
//! half only the host has any business holding: the trait, the registry, and the file a binding
//! is written to.
//!
//! **[`Binding`], [`Filter`], [`Direction`], [`Authority`], [`LinkState`] and [`TaskLink`] were
//! defined here and are now the contract crate's** (`D187`), re-exported below so every existing
//! path still reads. The move is what M7's settings surface forced and nothing more: the surface
//! edits a binding and `SetTaskSource` carries it back, so a binding is vocabulary both halves
//! name. The file it is written to is still `store`'s alone.
//!
//! - [`TaskProvider`]: the one seam. Blocking, on a thread of its own, because every call is
//!   already off the coordinator's thread and an async runtime would be a second scheduler for
//!   nobody — the same reasoning that picked `ureq` for the connector family.
//! - [`Binding`]: one project's configuration. Provider-agnostic by construction: every map in it
//!   is keyed by a string the *provider* supplied, so nothing here learns what a Trello list is.
//! - [`Registry`]: a plain list of providers, filled at boot. Not
//!   [`crates/kubiq/src/ext`](../../../kubiq/src/ext)'s `Registry<T>`, which is the interface's
//!   extension machinery and a different thing entirely — the host has no dependency on it and
//!   gains nothing from one.
//! - `sync`: the inbound pass and the thread that runs it — the third holder of
//!   `crate::work::Handle` (`D120`), and where the two rules of the *layer* live: an unmapped
//!   lane parks its task, and an item that leaves the filter loses its link and nothing else.
//!   Behind `harness` **and** `listener`, because it needs a board to write and an identity to
//!   call as.
//! - `store`: `tasksrc.toml`, one per project.
//! - `trello` and `github`: the providers of this build, behind `listener` because they make HTTP
//!   requests, and `wire`: those requests, and what a refused one means.
//!
//! **Nothing here holds credential material.** A [`Binding`] names a [`ConnectionId`] and the
//! token stays in the connector family's secret store; [`Identity`] is what a resolved one looks
//! like for the length of one call, and it is never written down.

use anyhow::Result;
use kubiq_proto::connectors::ProviderId;
use kubiq_proto::providers::{
    Action, Category, CycleFilter, Description, FieldInfo, ItemQuery, ItemWrite, NewItem, Person,
    Reach, Refusal, StateInfo, StateSetup, Steps, Traits, Whose,
};
use kubiq_proto::tasksrc::{
    Facets, ProviderCaps, ProviderInfo, RemoteCheckId, RemoteComment, RemoteContainer, RemoteDraft,
    RemoteItem, RemoteItemId, RemoteLane, RemotePatch, Revision,
};

/// The binding vocabulary, which the contract crate owns since `D187`. Re-exported rather than
/// aliased so `tasksrc::Binding` — the path the worker, the store and the tests already use —
/// stays the one name for the one type.
pub use kubiq_proto::tasksrc::{
    Authority, Binding, Direction, DriftSide, FieldDrift, Filter, LinkState, POLL_DEFAULT,
    POLL_FLOOR, SyncScope, SyncState, TaskLink,
};

/// Pull requests: the second half that a provider can have.
pub mod forge;
#[cfg(feature = "listener")]
pub mod github;
/// The order of the user's changes, off the coordinator's thread.
#[cfg(all(feature = "harness", feature = "listener"))]
pub mod line;
/// The conflict table and the local side's hashes. Pure — no board, no thread, no network — so
/// the rule can be read and tested on its own, which is the only form a rule of this shape is
/// checkable in. Gated with [`sync`] because it hashes a [`crate::work`] task record, which is
/// what `harness` supplies; nothing in it makes a request.
#[cfg(all(feature = "harness", feature = "listener"))]
pub mod outbound;
/// The host's arms for the project providers. It needs git as well, because a verb makes a branch
/// and a workspace.
#[cfg(all(feature = "harness", feature = "listener", feature = "git"))]
pub mod projects;
/// What this user can do to one item. A verb and a pass ask the same one.
#[cfg(all(feature = "harness", feature = "listener"))]
pub mod rights;
/// The contract test of every provider, and the script that answers its requests. Not behind
/// `cfg(test)`, because an edition that has its own providers runs it too.
#[cfg(feature = "listener")]
#[doc(hidden)]
pub mod scenario;
/// The host's arms for the §3.6 wire family (`D188`) — what M7 drew a page against. Behind the
/// same two features as [`sync`], because every arm either runs a pass or resolves an identity.
#[cfg(all(feature = "harness", feature = "listener"))]
pub mod service;
pub mod store;
/// The pass needs both halves of what a lean build may leave out: [`crate::work`] to write a task
/// (`harness`) and [`crate::connectors`] to resolve the identity a provider is called as
/// (`listener`). A build with neither has a binding it can read and nothing to sync it with, which
/// is the honest shape — the model, the trait and the sidecar above stay unconditional so a lean
/// embedder can still hold one.
#[cfg(all(feature = "harness", feature = "listener"))]
pub mod sync;
#[cfg(feature = "listener")]
pub mod trello;
#[cfg(feature = "listener")]
pub mod wire;

/// One page of a query.
#[derive(Clone, Debug, Default)]
pub struct ItemPage {
    pub items: Vec<RemoteItem>,
    /// What [`TaskProvider::page`] is given to go on. `None` is the end.
    pub after: Option<String>,
    /// How many items the query has, when the provider says.
    pub total: Option<u32>,
}

/// A connection, resolved into what one provider call needs.
///
/// The same five facts `repos::list::Identity` carries, and deliberately a second type rather than
/// a shared one: that one is behind the `git` feature, and a lean build that syncs a board but
/// compiles no version control must not have to take `git2` with it. Lifting both into the
/// connector family is `G363`.
///
/// Held for the length of a call and never written to a file.
#[derive(Clone)]
pub struct Identity {
    pub provider: ProviderId,
    /// `None` is the provider's own cloud. Trello has only that.
    pub instance: Option<String>,
    /// The provider's own name for the account, for a listing that scopes to it.
    pub account: String,
    /// What was filed under this connection. `None` is a connection whose secret is gone from the
    /// store, which is a call that fails rather than one made anonymously.
    pub token: Option<String>,
    /// The certificate vouched for at this instance's origin, if one was.
    pub pin: Option<String>,
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Identity")
            .field("provider", &self.provider)
            .field("instance", &self.instance)
            .field("account", &self.account)
            .field("token", &self.token.as_ref().map(|_| "(hidden)"))
            .field("pin", &self.pin)
            .finish()
    }
}

/// What a provider must answer.
///
/// Blocking, `Send + Sync`, and every call takes the resolved [`Identity`] beside the
/// [`Binding`] — a binding names a connection and holds no material, so the token reaches a call
/// without ever reaching the file the binding is written to.
pub trait TaskProvider: Send + Sync {
    /// The provider's stable key — `"trello"`. What a [`Binding::provider`] names.
    fn id(&self) -> &'static str;

    /// What it is called on screen.
    fn label(&self) -> &'static str;

    /// What it can do. The interface greys out the rest rather than failing when it is asked.
    fn caps(&self) -> ProviderCaps;

    /// Which connector family the connections this provider is called as belong to (`D189`).
    ///
    /// The setup surface offers exactly the held connections whose `provider` matches, which is
    /// how a binding is bound to a real connection instead of a minted placeholder. The default is
    /// `None`, and `None` is a claim rather than a shrug: **no connector family in this build can
    /// authenticate this provider**, so the surface offers nothing and says why. A provider that
    /// leaves the default in place while a matching [`ProviderId`] exists is a bug, not a
    /// configuration.
    fn connector(&self) -> Option<ProviderId> {
        None
    }

    /// What it needs configuring with, for the base to render. `&'static` because a schema is a
    /// compiled-in fact about the provider, never something built per binding.
    fn config_schema(&self) -> &'static [kubiq_proto::tasksrc::ConfigField];

    /// The containers this identity can reach — the boards a picker offers. Takes no binding,
    /// because this is what runs *before* there is one.
    fn containers(&self, who: &Identity) -> Result<Vec<RemoteContainer>>;

    /// The bound container's lanes, which are the candidate strings the lane map is built from.
    fn lanes(&self, who: &Identity, binding: &Binding) -> Result<Vec<RemoteLane>>;

    /// Every candidate list the declared `Choice`/`MultiChoice` fields draw from, in one call —
    /// they all come off the same container description, and three calls would be three round
    /// trips against one rate limit.
    fn facets(&self, who: &Identity, binding: &Binding) -> Result<Facets>;

    /// Everything under the binding's filter. Where [`ProviderCaps::server_query`] is off, the
    /// provider fetches the container and applies the filter itself — the layer never sees an
    /// unfiltered list.
    fn query(&self, who: &Identity, binding: &Binding) -> Result<Vec<RemoteItem>>;

    /// Named items, whatever the filter says. This is what a pass over the *linked* set uses, so
    /// an item the user narrowed the filter past still syncs until it is unlinked deliberately.
    fn fetch(
        &self,
        who: &Identity,
        binding: &Binding,
        ids: &[RemoteItemId],
    ) -> Result<Vec<RemoteItem>>;

    fn create(&self, who: &Identity, binding: &Binding, draft: &RemoteDraft) -> Result<RemoteItem>;

    /// Apply a patch. `expect` is the revision the caller believes is current: a provider with
    /// [`ProviderCaps::conditional_write`] sends it as a precondition, and one without re-reads
    /// and compares, which narrows the window to a round trip rather than closing it (`R8`).
    fn update(
        &self,
        who: &Identity,
        binding: &Binding,
        id: &RemoteItemId,
        patch: &RemotePatch,
        expect: &Revision,
    ) -> Result<RemoteItem>;

    fn comment(
        &self,
        who: &Identity,
        binding: &Binding,
        id: &RemoteItemId,
        text: &str,
    ) -> Result<RemoteComment>;

    fn set_check(
        &self,
        who: &Identity,
        binding: &Binding,
        id: &RemoteItemId,
        item: &RemoteCheckId,
        done: bool,
    ) -> Result<()>;

    // ── the project provider half ────────────────────────────────────
    //
    // Every method below has a default that is built from the ones above, so a provider that only
    // synchronises a board is still a project provider: it lists, filters, opens and writes what
    // its capabilities say. A provider overrides a method where it can do better.
    //
    // Errors are `Refusal` values where the provider said why (`refusal` reads one back out).

    /// What this provider is: its words, its halves and everything it can do.
    fn traits(&self) -> Traits {
        let caps = self.caps();
        let mut traits = Traits {
            tracker: true,
            steps: if caps.checklist_read {
                Steps::Checks
            } else {
                Steps::None
            },
            states: kubiq_proto::providers::States::Columns,
            ..Traits::default()
        };
        for (on, action) in [
            (caps.write_lane, Action::State),
            (caps.write_title, Action::Title),
            (caps.write_body, Action::Body),
            (caps.write_labels, Action::Labels),
            (caps.write_assignee, Action::Assign),
            (caps.comments_write, Action::Comment),
            (caps.checklist_write, Action::Step),
            (caps.write_lane, Action::Create),
        ] {
            if on {
                traits.actions.insert(action);
            }
        }
        traits
    }

    /// Who the connection signs in as. [`Person::me`] is true on it.
    fn whoami(&self, who: &Identity) -> Result<Person> {
        Ok(Person {
            id: who.account.clone(),
            name: who.account.clone(),
            me: true,
        })
    }

    /// What this identity can reach, one row for each kind of thing that Kubiq uses. `binding` is
    /// `None` right after a connection is made. The first row is the sign-in itself.
    fn reach(&self, who: &Identity, binding: Option<&Binding>) -> Result<Vec<Reach>> {
        let me = self.whoami(who)?;
        let mut rows = vec![Reach {
            label: format!("Signed in as {}", me.name),
            ok: true,
            note: String::new(),
            link: None,
        }];
        if let Some(binding) = binding {
            let lanes = self.lanes(who, binding);
            rows.push(Reach {
                label: self.traits().words.items,
                ok: lanes.is_ok(),
                note: lanes.err().map(|e| e.to_string()).unwrap_or_default(),
                link: None,
            });
        }
        Ok(rows)
    }

    /// What the container is made of. The settings page is drawn from it.
    fn describe(&self, who: &Identity, binding: &Binding) -> Result<Description> {
        let states = self
            .lanes(who, binding)?
            .into_iter()
            .map(|lane| StateInfo {
                id: lane.id.to_string(),
                category: category_of_name(&lane.name),
                name: lane.name,
            })
            .collect();
        Ok(Description {
            states,
            labels: self
                .facets(who, binding)?
                .get("labels")
                .iter()
                .map(|value| value.label.clone())
                .collect(),
            ..Description::default()
        })
    }

    /// One page of items: what `query` asks, inside the scope of the binding's settings. An item
    /// whose role is `Hidden`, `Step` or `Group` is not in a page. The provider sets
    /// [`Person::me`]. The default reads the whole container and filters here.
    fn page(
        &self,
        who: &Identity,
        binding: &Binding,
        query: &ItemQuery,
        _after: Option<&str>,
    ) -> Result<ItemPage> {
        let me = self.whoami(who)?;
        let mut items = self.query(who, binding)?;
        for item in &mut items {
            fill_facts(item, &me);
        }
        items.retain(|item| matches(item, binding, query));
        items.sort_by_key(|item| std::cmp::Reverse(item.updated_at));
        Ok(ItemPage {
            total: Some(items.len() as u32),
            items,
            after: None,
        })
    }

    /// One item with everything: comments, steps, links and the states it can reach.
    fn open(&self, who: &Identity, binding: &Binding, id: &RemoteItemId) -> Result<RemoteItem> {
        let me = self.whoami(who)?;
        let mut item = self
            .fetch(who, binding, std::slice::from_ref(id))?
            .into_iter()
            .next()
            .ok_or_else(|| Refusal::Missing(format!("There is no item {id}.")))?;
        fill_facts(&mut item, &me);
        item.facts.depth = kubiq_proto::providers::Depth::Full;
        Ok(item)
    }

    /// The states this item can go to now, by id. `None` is all of them.
    fn reachable(
        &self,
        _who: &Identity,
        _binding: &Binding,
        _item: &RemoteItem,
    ) -> Result<Option<Vec<String>>> {
        Ok(None)
    }

    /// The item that a typed id, key or address names, or `None` when the text is not one of this
    /// provider's. No request: this reads the text only.
    fn find(&self, _who: &Identity, _binding: &Binding, _text: &str) -> Option<RemoteItemId> {
        None
    }

    /// People whose name has `text` in it. Empty text is the team, or whoever the provider lists
    /// first.
    fn people(&self, who: &Identity, binding: &Binding, text: &str) -> Result<Vec<Person>> {
        let text = text.to_lowercase();
        let mut people = self.describe(who, binding)?.people;
        people.retain(|one| one.name.to_lowercase().contains(&text));
        Ok(people)
    }

    /// Make one change, and answer the item as it is afterwards, on [`Self::open`]'s terms.
    /// `expect` is the revision that the person saw. A change that is made never answers a plain
    /// error: when the read after it fails, the error is [`Unread`]. A new step whose read before
    /// the change fails answers [`Unsent`], and so does [`Self::make`].
    fn write(
        &self,
        who: &Identity,
        binding: &Binding,
        id: &RemoteItemId,
        write: &ItemWrite,
        expect: &Revision,
    ) -> Result<RemoteItem> {
        let patch = match write {
            ItemWrite::State(state) => RemotePatch {
                lane: Some(kubiq_proto::tasksrc::RemoteLaneId::new(state.clone())),
                ..RemotePatch::default()
            },
            ItemWrite::Title(title) => RemotePatch {
                title: Some(title.clone()),
                ..RemotePatch::default()
            },
            ItemWrite::Body(body) => RemotePatch {
                body: Some(body.clone()),
                ..RemotePatch::default()
            },
            ItemWrite::Labels(labels) => RemotePatch {
                labels: Some(labels.clone()),
                ..RemotePatch::default()
            },
            ItemWrite::Comment(text) => {
                self.comment(who, binding, id, text)?;
                return self.open(who, binding, id).map_err(unread);
            }
            ItemWrite::Step { step, done } => {
                let check = step.check.as_ref().ok_or(Refusal::Absent)?;
                self.set_check(who, binding, id, check, *done)?;
                return self.open(who, binding, id).map_err(unread);
            }
            _ => return Err(Refusal::Absent.into()),
        };
        self.update(who, binding, id, &patch, expect)?;
        self.open(who, binding, id).map_err(unread)
    }

    /// Make an item. Once it exists the answer is the item, also when a later part fails: what the
    /// provider said when it made it is enough. The default puts it in the first state that is not closed.
    fn make(&self, who: &Identity, binding: &Binding, new: &NewItem) -> Result<RemoteItem> {
        if new.parent.is_some() {
            return Err(Refusal::Absent.into());
        }
        let lane = self
            .lanes(who, binding)?
            .into_iter()
            .find(|lane| {
                !binding
                    .setup
                    .category(lane.id.as_str(), category_of_name(&lane.name))
                    .closed()
            })
            .ok_or_else(|| Refusal::Other("There is no open state for a new item.".into()))?;
        let made = self.create(
            who,
            binding,
            &RemoteDraft {
                lane: lane.id,
                title: new.title.clone(),
                body: new.body.clone(),
                ..RemoteDraft::default()
            },
        )?;
        Ok(self.open(who, binding, &made.id).unwrap_or(made))
    }

    /// The forge half, where this provider has one.
    fn forge(&self) -> Option<&dyn forge::Forge> {
        None
    }

    /// Everything the setup surface is told about this provider, assembled from the three
    /// questions above. Never overridden.
    fn info(&self) -> ProviderInfo {
        ProviderInfo {
            id: self.id(),
            label: self.label(),
            caps: self.caps(),
            config_schema: self.config_schema().to_vec(),
            connector: self.connector(),
            traits: self.traits(),
        }
    }
}

/// A change that the provider made, and then did not answer the item. The change must not look like
/// one that failed, because a person makes a failed one again.
#[derive(Debug)]
pub struct Unread(pub Refusal);

impl std::fmt::Display for Unread {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "The change is made. The item was not read again: {}",
            self.0
        )
    }
}

impl std::error::Error for Unread {}

/// The error of the read after a change that is made.
pub fn unread(error: anyhow::Error) -> anyhow::Error {
    Unread(refusal(&error)).into()
}

/// A change that failed in a read before it. The provider was asked to change nothing, so the same
/// change can be asked for again.
#[derive(Debug)]
pub struct Unsent(pub Refusal);

impl std::fmt::Display for Unsent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for Unsent {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

/// The error of a read before a change.
pub fn unsent(error: impl Into<anyhow::Error>) -> anyhow::Error {
    Unsent(refusal(&error.into())).into()
}

/// A change of more than one call that stopped between them. The item is not what the user saw and
/// not what they asked for, so it is read again.
#[derive(Debug)]
pub struct Halfway(pub Refusal);

impl std::fmt::Display for Halfway {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for Halfway {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

/// The refusal inside an error, or the error's own words.
pub fn refusal(error: &anyhow::Error) -> Refusal {
    error
        .chain()
        .find_map(|cause| cause.downcast_ref::<Refusal>())
        .cloned()
        .unwrap_or_else(|| Refusal::Other(format!("{error:#}")))
}

/// The category that a column's name suggests. For a provider that has columns and no category of
/// its own. The user corrects it in the settings.
pub fn category_of_name(name: &str) -> Category {
    let name = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| name.contains(word));
    if has(&["cancel", "drop", "removed", "won't", "wont", "rejected"]) {
        Category::Dropped
    } else if has(&["done", "closed", "complete", "shipped", "released"]) {
        Category::Done
    } else if has(&["review", "resolved", "testing", "verify", "qa"]) {
        Category::Review
    } else if has(&["doing", "progress", "active", "development"]) {
        Category::Active
    } else {
        Category::Proposed
    }
}

/// Fill the facts of an item that a provider answered in the older vocabulary only: its state's
/// words, its people by name, and its checklist as steps.
pub fn fill_facts(item: &mut RemoteItem, me: &Person) {
    if item.facts.state.is_empty() {
        item.facts.state = item.lane.to_string();
    }
    if item.facts.people.is_empty() {
        item.facts.people = item
            .assignees
            .iter()
            .map(|name| Person {
                id: name.clone(),
                name: name.clone(),
                me: *name == me.name || *name == me.id,
            })
            .collect();
        item.facts.people_read |= !item.facts.people.is_empty();
    }
    if item.facts.steps.is_empty() && !item.checklist.is_empty() {
        item.facts.steps = item
            .checklist
            .iter()
            .map(|check| kubiq_proto::providers::ItemShort {
                id: item.id.clone(),
                title: check.text.clone(),
                category: if check.done {
                    Category::Done
                } else {
                    Category::Proposed
                },
                check: Some(check.id.clone()),
                ..Default::default()
            })
            .collect();
        item.facts.steps_total = item.checklist.len() as u32;
        item.facts.steps_done = item.checklist.iter().filter(|check| check.done).count() as u32;
    }
}

/// Whether an item answers a query. What a provider with no filter of its own applies here, and
/// what a test compares a provider's own filter with.
pub fn matches(item: &RemoteItem, binding: &Binding, query: &ItemQuery) -> bool {
    let setup = &binding.setup;
    let state = setup.states.get(item.lane.as_str());
    let category = state.map_or(item.facts.category, |held: &StateSetup| held.category);
    let text = query.text.trim().to_lowercase();
    let people = &item.facts.people;
    let whose = query.whose.is_empty()
        || query.whose.iter().any(|one| match one {
            Whose::Everyone => true,
            Whose::Me => people.iter().any(|person| person.me),
            Whose::Unassigned => people.is_empty(),
            // A provider with teams filters by them itself.
            Whose::Team => !people.is_empty(),
            Whose::Person { id, name } => people
                .iter()
                .any(|person| person.id == *id || person.name.eq_ignore_ascii_case(name)),
        });
    whose
        && !state.is_some_and(|held| held.hidden)
        && (query.categories.is_empty() || query.categories.contains(&category))
        && (text.is_empty()
            || item.title.to_lowercase().contains(&text)
            || item
                .key
                .as_deref()
                .is_some_and(|key| key.trim_start_matches('#') == text.trim_start_matches('#')))
        && (query.cycle == CycleFilter::Any
            || item.facts.cycle.as_ref().is_none_or(|cycle| cycle.current))
        && query.fields.iter().all(|(key, value)| {
            item.facts
                .fields
                .get(key)
                .is_some_and(|held| held.eq_ignore_ascii_case(value))
        })
}

/// A field that fills a standard one, applied to an item. The host calls it on every item, so
/// every screen reads the standard field.
pub fn fill_standard(item: &mut RemoteItem, binding: &Binding, fields: &[FieldInfo]) {
    use kubiq_proto::providers::{PriorityFact, StandardField};
    for (key, held) in &binding.setup.fields {
        let (Some(target), Some(value)) = (held.fills, item.facts.fields.get(key).cloned()) else {
            continue;
        };
        if value.trim().is_empty() {
            continue;
        }
        match target {
            StandardField::Area => item.facts.area = Some(value),
            StandardField::Estimate => item.facts.estimate = Some(value),
            StandardField::Priority => {
                // The rank is the place in the field's own list. A list goes from high to low.
                let rank = fields
                    .iter()
                    .find(|field| field.key == *key)
                    .and_then(|field| field.values.iter().position(|one| *one == value))
                    .map_or(3, |at| (at + 1).min(9) as u8);
                item.facts.priority = Some(PriorityFact { name: value, rank });
            }
        }
    }
}

/// The providers this build has, filled once at boot.
///
/// A plain list. The registry exists so a provider shipping from outside this repository is one
/// entry point rather than a fork — and it has a base-side user from its first commit, which is
/// what a seam is supposed to have.
///
/// **This is the value `kubiq_app::Contributions::task_providers` carries** (`D189`), and it obeys
/// the same two rules every other container on that struct does: it arrives **seeded** with the
/// base's own providers, so a second edition can substitute or remove one rather than only append
/// to them; and [`Registry::register`] is the only way in. It is deliberately *not* a
/// `kubiq::ext::Registry<Spec>` — a host service is resolved by id and never drawn, so it needs no
/// group, no label, no icon and no predicate, and giving it them to make the two look alike would
/// be the framework mistake the pattern's own §4 names.
#[derive(Default)]
pub struct Registry {
    providers: Vec<Box<dyn TaskProvider>>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// What this build ships: Trello and GitHub, where the HTTP that they need is compiled in.
    pub fn with_defaults() -> Self {
        #[allow(unused_mut)]
        let mut registry = Self::new();
        #[cfg(feature = "listener")]
        {
            registry.register(Box::new(trello::Trello::new()));
            registry.register(Box::new(github::Github::new()));
        }
        registry
    }

    /// Add one. A second registration under an id already held **replaces** it, so an embedder can
    /// substitute a provider rather than having to prevent the default being registered.
    pub fn register(&mut self, provider: Box<dyn TaskProvider>) {
        let id = provider.id();
        self.providers.retain(|held| held.id() != id);
        self.providers.push(provider);
    }

    /// Drop one by id, and say whether there was one. What lets a second edition **remove** a
    /// seeded base provider rather than only add to the list — the same operation the UI
    /// containers give a contribution, on a registry that has no spec to relabel.
    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.providers.len();
        self.providers.retain(|held| held.id() != id);
        before != self.providers.len()
    }

    /// The provider a binding names, or `None` for a binding written by a build that had one this
    /// one does not — which parks the binding rather than failing the project.
    pub fn get(&self, id: &str) -> Option<&dyn TaskProvider> {
        self.providers
            .iter()
            .find(|held| held.id() == id)
            .map(AsRef::as_ref)
    }

    /// The provider that signs in with the connections of one family.
    pub fn for_connector(&self, connector: ProviderId) -> Option<&dyn TaskProvider> {
        self.providers
            .iter()
            .find(|held| held.connector() == Some(connector))
            .map(AsRef::as_ref)
    }

    /// What `ListTaskProviders` answers with.
    pub fn infos(&self) -> Vec<ProviderInfo> {
        self.providers.iter().map(|held| held.info()).collect()
    }

    pub fn len(&self) -> usize {
        self.providers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.providers.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // Named here rather than leaned on through `super::*`: `D187` moved the binding vocabulary
    // into the contract crate, and these four never travelled with it — the module re-exports the
    // binding types and not the ids and the closed sets the tests build one out of.
    use kubiq_proto::ids::ConnectionId;
    use kubiq_proto::tasksrc::{RemoteContainerId, RemoteLaneId};
    use kubiq_proto::work::Status;

    fn binding() -> Binding {
        Binding::new(
            "trello",
            ConnectionId::generate(),
            RemoteContainerId::new("board1"),
        )
    }

    #[test]
    fn a_fresh_binding_pulls_and_writes_nothing() {
        let binding = binding();
        assert_eq!(binding.direction, Direction::Pull);
        assert!(!binding.writes());
        assert!(!binding.auto_import);
        assert_eq!(binding.poll_seconds(), POLL_DEFAULT);
    }

    #[test]
    fn the_poll_floor_is_applied_on_read_and_never_written_back() {
        let mut binding = binding();
        binding.poll = 5;
        assert_eq!(binding.poll_seconds(), POLL_FLOOR);
        // What the user asked for is still what is stored: the floor is this build's rule, and a
        // later build with a lower one must not find the value rewritten.
        assert_eq!(binding.poll, 5);
    }

    #[test]
    fn an_unmapped_lane_parks_rather_than_guessing() {
        let mut binding = binding();
        binding.lanes.insert("list-a".into(), Status::InProgress);
        assert_eq!(
            binding.status_of(&RemoteLaneId::new("list-a")),
            Some(Status::InProgress)
        );
        assert_eq!(binding.status_of(&RemoteLaneId::new("list-z")), None);
        assert_eq!(
            binding.lane_of(Status::InProgress),
            Some(RemoteLaneId::new("list-a"))
        );
        assert_eq!(binding.lane_of(Status::Blocked), None);
    }

    #[test]
    fn an_unfilled_filter_field_is_no_constraint() {
        let mut filter = Filter::default();
        filter.set("lists", vec!["list-a".into(), "list-b".into()]);
        assert_eq!(filter.many("lists").len(), 2);
        assert!(filter.many("labels").is_empty());
        assert_eq!(filter.one("query"), None);
        assert!(!filter.flag("archived"));
    }

    #[test]
    fn a_registry_answers_by_id() {
        let registry = Registry::with_defaults();
        #[cfg(feature = "listener")]
        {
            assert!(registry.get("trello").is_some());
            assert!(registry.get("github").is_some());
            assert_eq!(registry.len(), 2);
            // The registry is what `ListTaskProviders` reads.
            assert_eq!(registry.infos().len(), 2);
            // `D189`: what a binding's connection picker offers for this provider is the family
            // it declares here, and the base's own provider declares one.
            assert_eq!(registry.infos()[0].connector, Some(ProviderId::Trello));
        }
        assert!(registry.get("nothing-ships-this").is_none());
    }
}
