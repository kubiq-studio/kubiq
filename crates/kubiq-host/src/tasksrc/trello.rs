//! Trello, the first provider.
//!
//! Chosen because it is free, personal, ubiquitous, and **weak in exactly the places a good
//! abstraction must survive**: no query language, no work-item type, no priority, no conditional
//! write, no hierarchy. A layer that fits Trello fits a richer tracker by relaxing, which is the
//! direction that works.
//!
//! The module is split so the network and the meaning are separable. Every `parse_*` function
//! takes a [`Value`] the API already answered and returns typed items; every `get`/`post`/`put`
//! wrapper does one round trip and nothing else. That is what lets the whole of what this file
//! *knows* be tested against recorded fixtures — see `crates/kubiq-host/tests/tasksrc_trello.rs` —
//! rather than against somebody's live board, which is the same as not testing it.
//!
//! Three facts shape everything here:
//!
//! - **No query language.** `GET /1/boards/{id}/cards` returns the board's open cards and that is
//!   the whole of what can be asked. Every filter is applied here, after the fetch, which is why
//!   [`ProviderCaps::server_query`] is off.
//! - **No `If-Match` on a card.** `dateLastActivity` is the only version token, and comparing it
//!   is a check in this client rather than a precondition at Trello, so
//!   [`ProviderCaps::conditional_write`] is off and `R8`'s window is stated rather than hidden.
//! - **A paired secret.** Trello authenticates with an API key *and* a token, sent as
//!   `Authorization: OAuth oauth_consumer_key="…", oauth_token="…"`. The connector family's
//!   secret store holds one string per connection, so the pair is stored joined by a colon and
//!   split here — the one place both halves are needed at once (`D183`).

use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, NaiveDate, Utc};
use kubiq_proto::providers::{
    Action, Category, Cycle, Depth, Description, Facts, ItemQuery, ItemShort, ItemWrite, NewItem,
    Person, Refusal, Setup, StateInfo, States, Steps, Traits, Words,
};
use kubiq_proto::tasksrc::{
    ConfigField, ConfigFieldKind, FacetValue, Facets, ProviderCaps, RemoteCheckId, RemoteCheckItem,
    RemoteComment, RemoteContainer, RemoteContainerId, RemoteDraft, RemoteItem, RemoteItemId,
    RemoteLane, RemoteLaneId, RemotePatch, Revision,
};
use serde_json::Value;

use super::wire::{Call, Net, USER_AGENT, Wire, encode};
use super::{Binding, Identity, ItemPage, TaskProvider, category_of_name, matches, unread, unsent};

/// The provider's stable key, which is what a binding names.
pub const ID: &str = "trello";

/// Where every request goes. Trello has one cloud and nothing to self-host, so this is not built
/// from an instance.
const API: &str = "https://api.trello.com";

// ── the declared configuration ───────────────────────────────────────

/// The board. A `Choice`, and **not** testable: picking from the list already proves the id
/// exists, and a Test would be a round trip that can only agree with the one that filled the list.
pub const FIELD_BOARD: &str = "board";
/// Which lists are offered. Empty is every list, never none.
pub const FIELD_LISTS: &str = "lists";
pub const FIELD_LABELS: &str = "labels";
pub const FIELD_MEMBERS: &str = "members";

/// The facet names the `Choice` and `MultiChoice` fields draw from.
pub const FACET_BOARDS: &str = "boards";
pub const FACET_LISTS: &str = "lists";
pub const FACET_LABELS: &str = "labels";
pub const FACET_MEMBERS: &str = "members";

/// What the setup surface renders. Four fields, all of them pickers: Trello has nothing to type
/// into, which is exactly why it is the provider that tests the schema (`R6`).
const SCHEMA: &[ConfigField] = &[
    ConfigField {
        key: FIELD_BOARD,
        label: "Board",
        kind: ConfigFieldKind::Choice(FACET_BOARDS),
        required: true,
        testable: false,
    },
    ConfigField {
        key: FIELD_LISTS,
        label: "Lists",
        kind: ConfigFieldKind::MultiChoice(FACET_LISTS),
        required: false,
        testable: true,
    },
    ConfigField {
        key: FIELD_LABELS,
        label: "Labels",
        kind: ConfigFieldKind::MultiChoice(FACET_LABELS),
        required: false,
        testable: true,
    },
    ConfigField {
        key: FIELD_MEMBERS,
        label: "Members",
        kind: ConfigFieldKind::MultiChoice(FACET_MEMBERS),
        required: false,
        testable: true,
    },
];

/// What Trello can do, and the four things it cannot.
const CAPS: ProviderCaps = ProviderCaps {
    write_lane: true,
    write_title: true,
    write_body: true,
    write_labels: true,
    // **Off, and it used to be on** (`D188`). `update` deliberately never pushes `assignees`: a
    // task's `assigned_to` is free text and a Trello member is an account, so writing one from the
    // other would invent a membership. A flag claiming a write the one method that could make it
    // refuses to make is the exact failure `T-237` names — a capability that means "sometimes" —
    // and outbound is where it bites, because M8 gates the patch on this flag. Under-declaring is
    // the safe direction: the interface greys the row with its reason beside it, and a local
    // assignee change is filed as drift that settles nowhere rather than silently dropped.
    write_assignee: false,
    comments_read: true,
    comments_write: true,
    checklist_read: true,
    checklist_write: true,
    // `dateLastActivity` is a token this client compares, never a precondition Trello honours.
    conditional_write: false,
    // `GET /1/boards/{id}/cards` is the whole query surface. Everything else is client-side.
    server_query: false,
    // Trello has no parent/child relation between cards.
    hierarchy: false,
};

/// The Trello client. Holds nothing: the identity arrives per call and the binding says which
/// board, so one instance serves every project.
#[derive(Clone)]
pub struct Trello {
    wire: Arc<dyn Wire>,
}

impl Trello {
    pub fn new() -> Self {
        Self::with_wire(Arc::new(Net::default()))
    }

    pub fn with_wire(wire: Arc<dyn Wire>) -> Self {
        Self { wire }
    }
}

impl Default for Trello {
    fn default() -> Self {
        Self::new()
    }
}

// ── the secret, which is a pair ──────────────────────────────────────

/// What joins the API key to the token in the one secret slot a connection has.
pub const PAIR_SEPARATOR: char = ':';

/// Split the stored secret into the API key and the token.
///
/// A colon, because neither half ever contains one — a Trello API key is 32 hex characters and a
/// token 64 — and because it is what the paste prompt asks the user for. A secret without one is a
/// refusal rather than a request made with half a credential.
pub fn split_secret(secret: &str) -> Result<(&str, &str)> {
    let (key, token) = secret
        .trim()
        .split_once(PAIR_SEPARATOR)
        .ok_or_else(|| anyhow!("a Trello credential is an API key and a token, as key:token"))?;
    if key.trim().is_empty() || token.trim().is_empty() {
        bail!("a Trello credential needs both an API key and a token");
    }
    Ok((key.trim(), token.trim()))
}

/// The `Authorization` header Trello wants. Not a bearer: the key identifies the application and
/// the token the user, and Trello refuses a request carrying only one of them.
pub fn auth_header(key: &str, token: &str) -> String {
    format!("OAuth oauth_consumer_key=\"{key}\", oauth_token=\"{token}\"")
}

// ── the network ──────────────────────────────────────────────────────

impl Trello {
    /// One GET that answers JSON.
    fn get(&self, who: &Identity, path: &str) -> Result<Value, Refusal> {
        self.request(who, "GET", path, &[])
    }

    /// One request with form parameters, for the three verbs that change something.
    fn request(
        &self,
        who: &Identity,
        method: &'static str,
        path: &str,
        fields: &[(&str, &str)],
    ) -> Result<Value, Refusal> {
        let secret = who
            .token
            .as_deref()
            .ok_or_else(|| Refusal::Auth("This Trello connection has no credential.".into()))?;
        let (key, token) = split_secret(secret).map_err(|e| Refusal::Auth(e.to_string()))?;
        let mut headers = vec![
            ("Accept", "application/json".to_string()),
            ("User-Agent", USER_AGENT.to_string()),
            ("Authorization", auth_header(key, token)),
        ];
        let form: Vec<String> = fields
            .iter()
            .map(|(name, value)| format!("{name}={}", encode(value)))
            .collect();
        if !form.is_empty() {
            headers.push((
                "Content-Type",
                "application/x-www-form-urlencoded".to_string(),
            ));
        }
        let answer = self.wire.send(
            who.pin.as_deref(),
            Call {
                method,
                url: format!("{API}{path}"),
                headers,
                body: (!form.is_empty()).then(|| form.join("&").into_bytes()),
            },
        )?;
        answer.json().map_err(|refused| match refused {
            // Trello answers 401 for a board that this member can only read, too. To sign in
            // again does not help there.
            Refusal::Auth(note) if note.contains("permission requested") => Refusal::Denied(note),
            Refusal::Other(note) if note.starts_with("invalid id") => Refusal::Missing(note),
            refused => refused,
        })
    }

    /// The card as it is now, when it is still the one that the person saw. Trello has no
    /// precondition, so a write in the short time after this read still wins (`R8`).
    fn unchanged(
        &self,
        who: &Identity,
        id: &RemoteItemId,
        expect: &Revision,
    ) -> Result<Value, Refusal> {
        let card = self.get(who, &with_members(id))?;
        let now = text(&card, "dateLastActivity").unwrap_or_default();
        if now != expect.as_str() {
            return Err(Refusal::Conflict(
                "This card changed at Trello since it was last read.".into(),
            ));
        }
        Ok(card)
    }
}

fn card_path(id: &RemoteItemId) -> String {
    format!("/1/cards/{}", encode(id.as_str()))
}

/// A card with the names of its members, and not only their ids.
fn with_members(id: &RemoteItemId) -> String {
    format!("{}?members=true", card_path(id))
}

/// Whether a card is on the board of the binding. An address, and a card that somebody moved, can
/// name a card of any board that this account sees.
fn on_board(card: &Value, binding: &Binding) -> bool {
    text(card, "idBoard").is_none_or(|board| board == binding.container.as_str())
}

fn board_path(binding: &Binding) -> String {
    format!("/1/boards/{}", encode(binding.container.as_str()))
}

// ── the parsing, which is everything worth testing ───────────────────

fn text(value: &Value, key: &str) -> Option<String> {
    value.get(key)?.as_str().map(str::to_string)
}

/// Trello stamps every date as RFC 3339 in UTC. A card whose date will not parse is not dropped —
/// the epoch is a value that sorts last and shows as obviously wrong, which is better than losing
/// the card.
fn when(value: &Value, key: &str) -> DateTime<Utc> {
    value
        .get(key)
        .and_then(Value::as_str)
        .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
        .map_or_else(DateTime::<Utc>::default, |stamped| {
            stamped.with_timezone(&Utc)
        })
}

/// The boards an identity can see, out of `GET /1/members/me/boards`.
///
/// A closed board is skipped: it is not something a project's tasks should be bound to, and
/// Trello returns them alongside the open ones.
pub fn parse_boards(value: &Value) -> Vec<RemoteContainer> {
    value
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter(|board| board.get("closed").and_then(Value::as_bool) != Some(true))
        .filter_map(|board| {
            Some(RemoteContainer {
                id: RemoteContainerId::new(text(board, "id")?),
                name: text(board, "name").unwrap_or_default(),
                url: text(board, "shortUrl")
                    .or_else(|| text(board, "url"))
                    .unwrap_or_default(),
            })
        })
        .collect()
}

/// A board's lists, out of `GET /1/boards/{id}/lists`, in the board's own order.
///
/// An archived list is skipped for [`parse_boards`]'s reason: it is not a column anything should
/// be mapped onto.
pub fn parse_lists(value: &Value) -> Vec<RemoteLane> {
    let mut lanes: Vec<RemoteLane> = value
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter(|list| list.get("closed").and_then(Value::as_bool) != Some(true))
        .filter_map(|list| {
            Some(RemoteLane {
                id: RemoteLaneId::new(text(list, "id")?),
                name: text(list, "name").unwrap_or_default(),
                // Trello's `pos` is a float it rebalances; only the order it implies is read.
                position: list
                    .get("pos")
                    .and_then(Value::as_f64)
                    .map(|pos| pos as i64),
            })
        })
        .collect();
    lanes.sort_by_key(|lane| lane.position.unwrap_or(i64::MAX));
    lanes
}

/// A board's labels as candidates.
///
/// **The id is the swatch and the label is the name**, which is the case that forces a facet value
/// to carry both: a Trello label may have no name at all, and then the colour is the only thing to
/// show. A colour is never carried onto a task — `crates/kubiq/src/theme.rs` keeps its monopoly.
pub fn parse_labels(value: &Value) -> Vec<FacetValue> {
    value
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|label| {
            let id = text(label, "id")?;
            let name = text(label, "name").filter(|name| !name.is_empty());
            let colour = text(label, "color").unwrap_or_else(|| "no colour".to_string());
            Some(FacetValue::new(id, name.unwrap_or(colour)))
        })
        .collect()
}

/// A board's members as candidates. The full name is what a card's `assigned_to` becomes, so it is
/// what the picker shows; the username is the fallback for an account that set no name.
pub fn parse_members(value: &Value) -> Vec<FacetValue> {
    value
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|member| {
            let id = text(member, "id")?;
            let name = text(member, "fullName")
                .filter(|name| !name.is_empty())
                .or_else(|| text(member, "username"))
                .unwrap_or_else(|| id.clone());
            Some(FacetValue::new(id, name))
        })
        .collect()
}

/// The three candidate lists in one [`Facets`], as `facets()` answers.
pub fn parse_facets(lists: &Value, labels: &Value, members: &Value) -> Facets {
    let mut facets = Facets::default();
    facets.insert(
        FACET_LISTS,
        parse_lists(lists)
            .into_iter()
            .map(|lane| FacetValue::new(lane.id.to_string(), lane.name))
            .collect(),
    );
    facets.insert(FACET_LABELS, parse_labels(labels));
    facets.insert(FACET_MEMBERS, parse_members(members));
    facets
}

/// One card, out of anything that returns one.
///
/// `revision` is `dateLastActivity`: the only version token Trello has, it moves on any action,
/// and this client compares it rather than sending it (`R8`).
pub fn parse_card(card: &Value) -> Option<RemoteItem> {
    let id = text(card, "id")?;
    let labels = card
        .get("labels")
        .and_then(Value::as_array)
        .map(|labels| {
            labels
                .iter()
                .filter_map(|label| text(label, "name").filter(|name| !name.is_empty()))
                .collect()
        })
        .unwrap_or_default();
    let revision = text(card, "dateLastActivity").unwrap_or_default();
    let members = owners(card);
    Some(RemoteItem {
        id: RemoteItemId::new(id),
        // `#{idShort}` is what a person says out loud about a card; the long id is not.
        key: card
            .get("idShort")
            .and_then(Value::as_i64)
            .map(|short| format!("#{short}")),
        url: text(card, "shortUrl")
            .or_else(|| text(card, "url"))
            .unwrap_or_default(),
        lane: RemoteLaneId::new(text(card, "idList").unwrap_or_default()),
        title: text(card, "name").unwrap_or_default(),
        // Trello's `desc` is markdown, and nothing here parses it.
        body: text(card, "desc").unwrap_or_default(),
        labels,
        // A card that carries only member *ids* gets the names from `name_assignees`: a task's
        // `assigned_to` is free text, and an id means nothing there.
        assignees: match card.get("members") {
            Some(_) => names(members.as_deref().unwrap_or_default()),
            None => Vec::new(),
        },
        // Trello has no type field and no priority field. The kind map is label → `Kind`, applied
        // above this by the binding, so nothing is hinted here.
        kind_hint: None,
        priority_hint: None,
        parent: None,
        checklist: Vec::new(),
        comments: Vec::new(),
        revision: Revision::new(revision),
        updated_at: when(card, "dateLastActivity"),
        facts: Facts {
            people_read: members.is_some(),
            people: members.unwrap_or_default(),
            ..Facts::default()
        },
    })
}

/// The members of a card. `None` when the answer does not say them. A member that came without a
/// name has the id for a name, so the card never reads as nobody's.
fn owners(card: &Value) -> Option<Vec<Person>> {
    let list = |key: &str| card.get(key).and_then(Value::as_array);
    match (list("members"), list("idMembers")) {
        (Some(members), _) => Some(members.iter().filter_map(member).collect()),
        (None, ids) => Some(
            ids?.iter()
                .filter_map(Value::as_str)
                .map(|id| Person {
                    id: id.into(),
                    name: id.into(),
                    me: false,
                })
                .collect(),
        ),
    }
}

fn names(people: &[Person]) -> Vec<String> {
    people.iter().map(|one| one.name.clone()).collect()
}

/// The board's cards, filtered.
///
/// **Every filter is applied here**, because Trello has no query language — that is what
/// [`ProviderCaps::server_query`] being off means, and it is honest about the cost: a board is a
/// fine thing to filter client-side and a hundred-thousand-item tracker is not.
///
/// An empty filter field is **no constraint**, never "match nothing": a binding nobody narrowed
/// offers the whole board.
pub fn parse_cards(value: &Value, binding: &Binding) -> Vec<RemoteItem> {
    let lists = binding.filter.many(FIELD_LISTS);
    let labels = binding.filter.many(FIELD_LABELS);
    let members = binding.filter.many(FIELD_MEMBERS);

    value
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        // An archived card is not on the board, so it is not in the answer.
        .filter(|card| card.get("closed").and_then(Value::as_bool) != Some(true))
        .filter(|card| {
            lists.is_empty() || text(card, "idList").is_some_and(|list| lists.contains(&list))
        })
        .filter(|card| labels.is_empty() || has_any_id(card, "idLabels", labels, "labels"))
        .filter(|card| members.is_empty() || has_any_id(card, "idMembers", members, "members"))
        .filter_map(parse_card)
        .collect()
}

/// Whether a card carries any of the wanted ids.
///
/// Trello answers a card's labels two ways depending on what was asked for — a bare `idLabels`
/// array, or a `labels` array of objects — and a filter that only understood one of them would
/// silently match nothing against the other. Both are read.
fn has_any_id(card: &Value, id_key: &str, wanted: &[String], object_key: &str) -> bool {
    if let Some(ids) = card.get(id_key).and_then(Value::as_array)
        && ids
            .iter()
            .filter_map(Value::as_str)
            .any(|held| wanted.iter().any(|want| want == held))
    {
        return true;
    }
    card.get(object_key)
        .and_then(Value::as_array)
        .is_some_and(|objects| {
            objects
                .iter()
                .filter_map(|object| object.get("id").and_then(Value::as_str))
                .any(|held| wanted.iter().any(|want| want == held))
        })
}

/// Fill a card's assignees from the members facet, by id.
///
/// A member id the facet does not name is dropped from the assignees rather than carried: the id
/// means nothing to a reader, and a task's `assigned_to` is what a person is called. The people of
/// the facts keep it, because the card is that member's.
pub fn name_assignees(item: &mut RemoteItem, card: &Value, members: &[FacetValue]) {
    let held: Vec<&FacetValue> = card
        .get("idMembers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(|id| members.iter().find(|member| member.id == id))
        .collect();
    item.assignees = held.iter().map(|member| member.label.clone()).collect();
    for person in &mut item.facts.people {
        if let Some(member) = held.iter().find(|member| member.id == person.id) {
            person.name = member.label.clone();
        }
    }
}

/// A card's comments, out of `GET /1/cards/{id}/actions?filter=commentCard`.
///
/// The author is carried for display and **never written onto a task's comment**: a task's comment
/// author is stamped by the host from the path the line arrived on (`D121`).
pub fn parse_comments(value: &Value) -> Vec<RemoteComment> {
    value
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter(|action| text(action, "type").as_deref() == Some("commentCard"))
        .filter_map(|action| {
            // An account that set no full name answers `""` rather than omitting the key, so the
            // fallback has to test for empty and not merely for absent.
            let author = action
                .get("memberCreator")
                .and_then(|member| {
                    text(member, "fullName")
                        .filter(|name| !name.is_empty())
                        .or_else(|| text(member, "username"))
                })
                .unwrap_or_default();
            Some(RemoteComment {
                id: RemoteItemId::new(text(action, "id")?),
                author,
                text: action
                    .get("data")
                    .and_then(|data| text(data, "text"))
                    .unwrap_or_default(),
                created_at: when(action, "date"),
            })
        })
        .collect()
}

/// **The card's first checklist**, out of `GET /1/cards/{id}/checklists`.
///
/// Kubiq has one ordered checklist and Trello has many; the first by position is the only
/// unambiguous choice, and a second checklist on the card is left alone rather than merged or
/// deleted (`R10`). A card with no checklist answers an empty list, which is not a claim that it
/// has none — `ProviderCaps::checklist_read` is.
pub fn parse_checklists(value: &Value) -> Vec<RemoteCheckItem> {
    let lists = value.as_array().map(Vec::as_slice).unwrap_or_default();
    let Some(first) = lists
        .iter()
        .min_by(|a, b| position(a).total_cmp(&position(b)))
    else {
        return Vec::new();
    };
    let mut items: Vec<(f64, RemoteCheckItem)> = first
        .get("checkItems")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|item| {
            Some((
                position(item),
                RemoteCheckItem {
                    id: RemoteCheckId::new(text(item, "id")?),
                    text: text(item, "name").unwrap_or_default(),
                    done: text(item, "state").as_deref() == Some("complete"),
                },
            ))
        })
        .collect();
    items.sort_by(|a, b| a.0.total_cmp(&b.0));
    items.into_iter().map(|(_, item)| item).collect()
}

fn position(value: &Value) -> f64 {
    value
        .get("pos")
        .and_then(Value::as_f64)
        .unwrap_or(f64::INFINITY)
}

/// The label ids a patch's label *names* mean on this board.
///
/// Trello writes labels by id, and the neutral model carries names — so the board's own label list
/// is what joins them. A name the board does not have is dropped rather than created: creating a
/// label on somebody's shared board is not something a sync pass should do unasked.
pub fn label_ids(names: &[String], board_labels: &[FacetValue]) -> Vec<String> {
    names
        .iter()
        .filter_map(|name| {
            board_labels
                .iter()
                .find(|label| label.label == *name)
                .map(|label| label.id.clone())
        })
        .collect()
}

// ── the neutral card ─────────────────────────────────────────────────

fn member(member: &Value) -> Option<Person> {
    Some(Person {
        id: text(member, "id")?,
        name: text(member, "fullName")
            .filter(|name| !name.is_empty())
            .or_else(|| text(member, "username"))
            .unwrap_or_default(),
        me: false,
    })
}

fn person(value: &Value, who: &Identity) -> Option<Person> {
    let username = text(value, "username").unwrap_or_default();
    Some(Person {
        me: !username.is_empty() && username.eq_ignore_ascii_case(who.account.trim()),
        ..member(value)?
    })
}

fn people(members: Option<&Value>, who: &Identity) -> Vec<Person> {
    members
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|member| person(member, who))
        .collect()
}

/// A due date as a cycle. It is a period that ends on that day, so today is inside it until the
/// day is over. A card that is late and not complete stays in the current one.
fn due(card: &Value, today: NaiveDate) -> Option<Cycle> {
    let due = when(card, "due").date_naive();
    text(card, "due")?;
    let complete = card.get("dueComplete").and_then(Value::as_bool) == Some(true);
    Some(Cycle {
        id: due.to_string(),
        name: due.to_string(),
        current: due >= today || !complete,
        due: Some(due),
    })
}

/// The steps of a card: the entries of every checklist, in the order of the card.
fn steps(card: &Value, id: &RemoteItemId) -> Vec<ItemShort> {
    let mut lists: Vec<&Value> = card
        .get("checklists")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    lists.sort_by(|a, b| position(a).total_cmp(&position(b)));
    lists
        .into_iter()
        .flat_map(|list| parse_checklists(&Value::Array(vec![list.clone()])))
        .map(|check| ItemShort {
            id: id.clone(),
            title: check.text,
            category: if check.done {
                Category::Done
            } else {
                Category::Proposed
            },
            check: Some(check.id),
            ..ItemShort::default()
        })
        .collect()
}

/// A card with its facts. `list` is the name of its list. The card has its members in it.
fn neutral(card: &Value, list: String, who: &Identity) -> Option<RemoteItem> {
    let mut item = parse_card(card)?;
    let people = people(card.get("members"), who);
    let steps = steps(card, &item.id);
    let count = |key: &str| {
        card.get("badges")
            .and_then(|badges| badges.get(key)?.as_u64())
            .unwrap_or(0) as u32
    };
    item.facts = Facts {
        category: category_of_name(&list),
        state: list,
        people,
        people_read: item.facts.people_read,
        cycle: due(card, Utc::now().date_naive()),
        // The first eight digits of an id are the time it was made.
        created_at: item
            .id
            .as_str()
            .get(..8)
            .and_then(|hex| i64::from_str_radix(hex, 16).ok())
            .and_then(|seconds| DateTime::from_timestamp(seconds, 0)),
        steps_done: count("checkItemsChecked"),
        steps_total: count("checkItems"),
        steps,
        ..Facts::default()
    };
    Some(item)
}

// ── the trait ────────────────────────────────────────────────────────

impl TaskProvider for Trello {
    fn id(&self) -> &'static str {
        ID
    }

    fn label(&self) -> &'static str {
        "Trello"
    }

    fn caps(&self) -> ProviderCaps {
        CAPS
    }

    /// Trello's own connector family. The connections screen does not offer one — a Trello
    /// identity is made through this layer's own setup surface (`R3`) — but once made it is an
    /// ordinary [`ProviderId::Trello`] connection, and that is what the binding's connection
    /// picker offers.
    fn connector(&self) -> Option<kubiq_proto::connectors::ProviderId> {
        Some(kubiq_proto::connectors::ProviderId::Trello)
    }

    fn config_schema(&self) -> &'static [ConfigField] {
        SCHEMA
    }

    fn containers(&self, who: &Identity) -> Result<Vec<RemoteContainer>> {
        let body = self.get(
            who,
            "/1/members/me/boards?filter=open&fields=id,name,url,shortUrl,closed",
        )?;
        Ok(parse_boards(&body))
    }

    fn lanes(&self, who: &Identity, binding: &Binding) -> Result<Vec<RemoteLane>> {
        let body = self.get(who, &format!("{}/lists", board_path(binding)))?;
        Ok(parse_lists(&body))
    }

    fn facets(&self, who: &Identity, binding: &Binding) -> Result<Facets> {
        let board = board_path(binding);
        let lists = self.get(who, &format!("{board}/lists"))?;
        let labels = self.get(who, &format!("{board}/labels"))?;
        let members = self.get(who, &format!("{board}/members"))?;
        Ok(parse_facets(&lists, &labels, &members))
    }

    fn query(&self, who: &Identity, binding: &Binding) -> Result<Vec<RemoteItem>> {
        let board = board_path(binding);
        let body = self.get(who, &format!("{board}/cards"))?;
        let members = self
            .get(who, &format!("{board}/members"))
            .map(|value| parse_members(&value))
            .unwrap_or_default();
        let cards = body.as_array().cloned().unwrap_or_default();
        let mut items = parse_cards(&body, binding);
        for item in &mut items {
            if let Some(card) = cards
                .iter()
                .find(|card| text(card, "id").as_deref() == Some(item.id.as_str()))
            {
                name_assignees(item, card, &members);
            }
        }
        Ok(items)
    }

    fn fetch(
        &self,
        who: &Identity,
        binding: &Binding,
        ids: &[RemoteItemId],
    ) -> Result<Vec<RemoteItem>> {
        // One call per card. `GET /1/batch?urls=` takes ten at a time and is the lever when the
        // rate limit bites; the budget is spent per *linked* card, not per board card, so this is
        // the honest shape until a board with hundreds of links exists to measure.
        let mut items = Vec::with_capacity(ids.len());
        for id in ids {
            match self.get(who, &with_members(id)) {
                // An archived card and a card of another board are gone from this one.
                Ok(card)
                    if card.get("closed").and_then(Value::as_bool) == Some(true)
                        || !on_board(&card, binding) => {}
                Ok(card) => items.extend(parse_card(&card)),
                // A card that is gone is not in the answer, which is how a link learns it.
                Err(Refusal::Missing(_)) => {}
                Err(refused) => return Err(refused.into()),
            }
        }
        Ok(items)
    }

    fn create(&self, who: &Identity, binding: &Binding, draft: &RemoteDraft) -> Result<RemoteItem> {
        if draft.lane.as_str().is_empty() {
            bail!("a Trello card needs a list to land in");
        }
        let body = self.request(
            who,
            "POST",
            "/1/cards",
            &[
                ("idList", draft.lane.as_str()),
                ("name", draft.title.as_str()),
                ("desc", draft.body.as_str()),
            ],
        )?;
        let mut item = parse_card(&body).context("Trello answered a card that has no id")?;
        if !draft.labels.is_empty() {
            let labels = self.board_labels(who, binding)?;
            let ids = label_ids(&draft.labels, &labels).join(",");
            if !ids.is_empty() {
                let body = self.request(
                    who,
                    "PUT",
                    &card_path(&item.id),
                    &[("idLabels", ids.as_str())],
                )?;
                item = parse_card(&body).unwrap_or(item);
            }
        }
        Ok(item)
    }

    fn update(
        &self,
        who: &Identity,
        binding: &Binding,
        id: &RemoteItemId,
        patch: &RemotePatch,
        expect: &Revision,
    ) -> Result<RemoteItem> {
        if patch.is_empty() {
            return self
                .fetch(who, binding, std::slice::from_ref(id))?
                .pop()
                .context("Trello no longer has this card");
        }
        // Trello honours no precondition, so the window is closed as far as a round trip can close
        // it: read immediately before writing and refuse when the token moved (`R8`). A write
        // inside that window still wins silently, and the settings surface says so.
        let was = self.unchanged(who, id, expect)?;

        let labels = if patch.labels.is_some() {
            self.board_labels(who, binding)?
        } else {
            Vec::new()
        };
        let joined = patch
            .labels
            .as_ref()
            .map(|names| label_ids(names, &labels).join(","));

        let mut fields: Vec<(&str, &str)> = Vec::new();
        if let Some(lane) = &patch.lane {
            fields.push(("idList", lane.as_str()));
        }
        if let Some(title) = &patch.title {
            fields.push(("name", title.as_str()));
        }
        if let Some(body) = &patch.body {
            fields.push(("desc", body.as_str()));
        }
        if let Some(joined) = &joined {
            fields.push(("idLabels", joined.as_str()));
        }
        // `assignees` is deliberately not pushed: a task's `assigned_to` is free text and a Trello
        // member is an account, so writing one from the other would invent a membership.
        let body = self.request(who, "PUT", &card_path(id), &fields)?;
        let mut item = parse_card(&body).context("Trello answered a card that has no id")?;
        // The answer has the ids of the members only, and this write did not change them.
        if let Some(was) = parse_card(&was) {
            item.assignees = was.assignees;
            item.facts.people = was.facts.people;
            item.facts.people_read = was.facts.people_read;
        }
        Ok(item)
    }

    fn comment(
        &self,
        who: &Identity,
        _binding: &Binding,
        id: &RemoteItemId,
        text: &str,
    ) -> Result<RemoteComment> {
        let body = self.request(
            who,
            "POST",
            &format!("{}/actions/comments", card_path(id)),
            &[("text", text)],
        )?;
        parse_comments(&Value::Array(vec![body]))
            .pop()
            .context("Trello answered a comment it will not describe")
    }

    fn set_check(
        &self,
        who: &Identity,
        _binding: &Binding,
        id: &RemoteItemId,
        item: &RemoteCheckId,
        done: bool,
    ) -> Result<()> {
        self.request(
            who,
            "PUT",
            &format!("{}/checkItem/{}", card_path(id), encode(item.as_str())),
            &[("state", if done { "complete" } else { "incomplete" })],
        )?;
        Ok(())
    }

    fn traits(&self) -> Traits {
        Traits {
            words: Words {
                container: "Board".into(),
                items: "Cards".into(),
                cycle: "Due date".into(),
                query: None,
            },
            steps: Steps::Checks,
            states: States::Columns,
            tracker: true,
            actions: [
                Action::State,
                Action::Assign,
                Action::Title,
                Action::Body,
                Action::Labels,
                Action::Comment,
                Action::Create,
                Action::Step,
                Action::CreateStep,
            ]
            .into(),
            ..Traits::default()
        }
    }

    fn whoami(&self, who: &Identity) -> Result<Person> {
        let me = self.get(who, "/1/members/me?fields=id,username,fullName")?;
        let me = person(&me, who).context("Trello did not say who this is")?;
        Ok(Person { me: true, ..me })
    }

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
                .board_labels(who, binding)?
                .into_iter()
                .map(|label| label.label)
                .collect(),
            people: self.people(who, binding, "")?,
            ..Description::default()
        })
    }

    fn people(&self, who: &Identity, binding: &Binding, text: &str) -> Result<Vec<Person>> {
        let typed = text.trim().to_lowercase();
        let members = self.get(who, &format!("{}/members", board_path(binding)))?;
        let mut people = people(Some(&members), who);
        people.retain(|one| one.name.to_lowercase().contains(&typed));
        Ok(people)
    }

    /// The whole board, filtered here. A card in an archived list is not on the board.
    fn page(
        &self,
        who: &Identity,
        binding: &Binding,
        query: &ItemQuery,
        _after: Option<&str>,
    ) -> Result<ItemPage> {
        let lists = self.lanes(who, binding)?;
        let path = format!("{}/cards/visible?members=true", board_path(binding));
        let cards = self.get(who, &path)?;
        let mut items: Vec<RemoteItem> = cards
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|card| {
                let list = text(card, "idList")?;
                let list = lists.iter().find(|one| one.id.as_str() == list)?;
                neutral(card, list.name.clone(), who)
            })
            .filter(|item| matches(item, binding, query))
            .collect();
        items.sort_by_key(|item| std::cmp::Reverse(item.updated_at));
        Ok(ItemPage {
            total: Some(items.len() as u32),
            items,
            after: None,
        })
    }

    /// One request: Trello nests the list, the members, the checklists and the comments.
    fn open(&self, who: &Identity, binding: &Binding, id: &RemoteItemId) -> Result<RemoteItem> {
        const ALL: &str =
            "list=true&members=true&checklists=all&actions=commentCard&actions_limit=1000";
        // The number that a person sees on a card is of the board. An id is 24 characters.
        let short = id.as_str().len() < 8 && id.as_str().bytes().all(|b| b.is_ascii_digit());
        let path = if short {
            format!("{}/cards/{id}", board_path(binding))
        } else {
            card_path(id)
        };
        let card = self.get(who, &format!("{path}?{ALL}"))?;
        if !on_board(&card, binding) {
            return Err(Refusal::Missing("This card is on another board.".into()).into());
        }
        let list = card
            .get("list")
            .and_then(|list| text(list, "name"))
            .unwrap_or_default();
        let mut item = neutral(&card, list, who).context("Trello answered a card with no id")?;
        item.facts.depth = Depth::Full;
        item.comments = parse_comments(card.get("actions").unwrap_or(&Value::Null));
        item.comments.sort_by_key(|comment| comment.created_at);
        item.checklist = parse_checklists(card.get("checklists").unwrap_or(&Value::Null));
        Ok(item)
    }

    fn find(&self, _who: &Identity, _binding: &Binding, text: &str) -> Option<RemoteItemId> {
        let text = text.trim();
        let id = match text.split_once("://") {
            Some((_, address)) => {
                let address = address.strip_prefix("www.").unwrap_or(address);
                let link = address.strip_prefix("trello.com/c/")?;
                let link = link.split(['/', '?', '#']).next()?;
                (link.len() == 8 && link.bytes().all(|b| b.is_ascii_alphanumeric())).then_some(link)
            }
            None => {
                let number = text.strip_prefix('#').unwrap_or(text);
                let short = (1..8).contains(&number.len());
                (short && number.bytes().all(|b| b.is_ascii_digit())).then_some(number)
            }
        };
        id.map(RemoteItemId::new)
    }

    fn write(
        &self,
        who: &Identity,
        binding: &Binding,
        id: &RemoteItemId,
        write: &ItemWrite,
        expect: &Revision,
    ) -> Result<RemoteItem> {
        let put = |field: &str, value: &str| -> Result<()> {
            self.unchanged(who, id, expect)?;
            self.request(who, "PUT", &card_path(id), &[(field, value)])?;
            Ok(())
        };
        match write {
            ItemWrite::State(list) => put("idList", list)?,
            ItemWrite::Title(title) => put("name", title)?,
            ItemWrite::Body(text) => put("desc", text)?,
            ItemWrite::Assign(people) => put("idMembers", &people.join(","))?,
            ItemWrite::AssignMe => {
                self.unchanged(who, id, expect)?;
                let me = self.whoami(who)?.id;
                let path = format!("{}/idMembers", card_path(id));
                match self.request(who, "POST", &path, &[("value", &me)]) {
                    // It was mine already.
                    Err(Refusal::Other(note)) if note.contains("already on the card") => {}
                    done => drop(done?),
                }
            }
            ItemWrite::Labels(names) => {
                let card = self.unchanged(who, id, expect)?;
                let board = self.board_labels(who, binding)?;
                let known = |name: &&String| board.iter().any(|label| label.label == **name);
                if let Some(name) = names.iter().find(|name| !known(name)) {
                    let note = format!("The board has no label {name}.");
                    return Err(Refusal::Other(note).into());
                }
                let mut ids = label_ids(names, &board);
                // A label with no name is a colour. The item does not show it, so it stays.
                ids.extend(
                    card.get("labels")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter(|label| text(label, "name").is_none_or(|name| name.is_empty()))
                        .filter_map(|label| text(label, "id")),
                );
                ids.dedup();
                let value = ids.join(",");
                self.request(who, "PUT", &card_path(id), &[("idLabels", &value)])?;
            }
            ItemWrite::Comment(text) => {
                self.comment(who, binding, id, text)?;
            }
            ItemWrite::Step { step, done } => {
                let check = step.check.as_ref().ok_or(Refusal::Absent)?;
                self.set_check(who, binding, id, check, *done)?;
            }
            ItemWrite::CreateStep { title } => {
                let lists = self.get(who, &format!("{}/checklists", card_path(id)))?;
                let first = lists
                    .as_array()
                    .into_iter()
                    .flatten()
                    .min_by(|a, b| position(a).total_cmp(&position(b)));
                let list = match first {
                    Some(list) => text(list, "id"),
                    None => {
                        let fields = [("idCard", id.as_str()), ("name", "Checklist")];
                        text(&self.request(who, "POST", "/1/checklists", &fields)?, "id")
                    }
                };
                let list = list.context("Trello answered a checklist with no id")?;
                let path = format!("/1/checklists/{}/checkItems", encode(&list));
                self.request(who, "POST", &path, &[("name", title)])?;
            }
            ItemWrite::Field { .. } | ItemWrite::LinkPull { .. } => {
                return Err(Refusal::Absent.into());
            }
        }
        self.open(who, binding, id).map_err(unread)
    }

    /// Make a card in the first list whose cards are not started.
    fn make(&self, who: &Identity, binding: &Binding, new: &NewItem) -> Result<RemoteItem> {
        if new.parent.is_some() {
            return Err(Refusal::Absent.into());
        }
        let lists = self.lanes(who, binding).map_err(unsent)?;
        let list = first_open(&lists, &binding.setup)
            .ok_or_else(|| Refusal::Other("The board has no list for a new card.".into()))?;
        let name = lists
            .iter()
            .find(|one| one.id == list)
            .map(|one| one.name.clone())
            .unwrap_or_default();
        let mut fields = vec![
            ("idList", list.to_string()),
            ("name", new.title.clone()),
            ("desc", new.body.clone()),
        ];
        if new.assign_me {
            fields.push(("idMembers", self.whoami(who).map_err(unsent)?.id));
        }
        let fields: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let made = self.request(who, "POST", "/1/cards", &fields)?;
        let made = neutral(&made, name, who).context("Trello answered a card with no id")?;
        // The card exists now, so a read that fails does not fail the call.
        Ok(self.open(who, binding, &made.id).unwrap_or(made))
    }
}

/// The first list that is not started, and else the first one that is not closed.
fn first_open(lists: &[RemoteLane], setup: &Setup) -> Option<RemoteLaneId> {
    let of = |lane: &RemoteLane| setup.category(lane.id.as_str(), category_of_name(&lane.name));
    lists
        .iter()
        .find(|lane| of(lane) == Category::Proposed)
        .or_else(|| lists.iter().find(|lane| !of(lane).closed()))
        .map(|lane| lane.id.clone())
}

impl Trello {
    /// The bound board's labels, which is what joins a label *name* to the id Trello writes by.
    fn board_labels(&self, who: &Identity, binding: &Binding) -> Result<Vec<FacetValue>> {
        let body = self.get(who, &format!("{}/labels", board_path(binding)))?;
        Ok(parse_labels(&body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_credential_is_a_pair_or_it_is_refused() {
        assert_eq!(split_secret("abc:def").expect("a pair"), ("abc", "def"));
        assert_eq!(split_secret(" abc : def ").expect("a pair"), ("abc", "def"));
        assert!(split_secret("just-a-token").is_err());
        assert!(split_secret(":def").is_err());
        assert!(split_secret("abc:").is_err());
    }

    #[test]
    fn the_header_names_both_halves() {
        assert_eq!(
            auth_header("k", "t"),
            "OAuth oauth_consumer_key=\"k\", oauth_token=\"t\""
        );
    }
}
