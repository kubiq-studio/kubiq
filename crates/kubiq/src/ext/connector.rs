//! The connector container (`D308`): the ways to sign a connection in that an edition adds to
//! Settings › Connectors.
//!
//! The section stays one section. An entry adds a flow to a provider's **Sign in with** on the
//! connect page, which asks for the address and the name as it does for the base's own flows.
//! It draws the rows of the connections it made, and may take the section's page over while it has
//! something to show, such as a terminal. The base registers none.
//!
//! The order is resolved **once** and cached for the process, never walked in a draw path.

use std::sync::OnceLock;

use gpui::{AnyElement, Context, Window};
use kubiq_proto::connectors::{Connection, ProviderId};

use super::{Registry, SlotId, Slotted, ids};
use crate::app::AppState;

/// The one group a flow is registered in.
pub const GROUPS: &[SlotId] = &[ids::CONNECTOR_FLOW];

/// What the connect page holds when the user presses Sign in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectDraft {
    /// Never empty.
    pub label: String,
    /// The instance as typed: a tenant for Microsoft Entra. It may be empty.
    pub instance: String,
}

/// One flow of an edition.
pub struct ConnectorSpec {
    pub id: SlotId,
    /// The provider whose flows it follows.
    pub provider: ProviderId,
    /// How the flow reads in the picker.
    pub label: &'static str,
    /// What the flow does, under **Sign in with** while it is picked.
    pub note: &'static str,
    /// Start the flow. The Add page stays up with what was typed until the edition closes it with
    /// [`AppState::close_connect`], so a refusal ([`Self::banner`]) costs no typing.
    pub start: fn(&mut AppState, ConnectDraft, &mut Context<AppState>),
    /// Whether the flow made this connection. Its row is then [`Self::row`].
    pub owns: fn(&Connection) -> bool,
    pub row: fn(&AppState, &Connection, &Window, &mut Context<AppState>) -> AnyElement,
    /// A page in place of the section, while there is one.
    pub page: fn(&AppState, &Window, &mut Context<AppState>) -> Option<AnyElement>,
    /// A notice over the Connections list and over the Add page.
    pub banner: fn(&AppState, &mut Context<AppState>) -> Option<AnyElement>,
    /// The section came on screen.
    pub on_show: fn(&mut AppState, &mut Context<AppState>),
}

impl Slotted for ConnectorSpec {
    fn id(&self) -> SlotId {
        self.id
    }
}

/// Registers a flow. The one way in.
pub fn register(reg: &mut Registry<ConnectorSpec>, spec: ConnectorSpec) {
    reg.insert(ids::CONNECTOR_FLOW, spec);
}

/// The base's own: none. Its flows are `AuthKind`s of the provider table.
pub fn base_registry() -> Registry<ConnectorSpec> {
    Registry::new()
}

static RESOLVED: OnceLock<Vec<&'static ConnectorSpec>> = OnceLock::new();

/// Installs the composed registry, before the first window. The base binary installs its empty
/// one.
///
/// # Panics
/// If the order has already been resolved.
pub fn install(reg: Registry<ConnectorSpec>) {
    if RESOLVED.set(resolve(reg)).is_err() {
        panic!("ext::connector: the connector container was already resolved before install");
    }
}

fn resolve(reg: Registry<ConnectorSpec>) -> Vec<&'static ConnectorSpec> {
    let reg: &'static mut Registry<ConnectorSpec> = Box::leak(Box::new(reg));
    Registry::resolve(reg, GROUPS)
}

/// Every flow, in order.
pub fn flows() -> &'static [&'static ConnectorSpec] {
    RESOLVED.get_or_init(|| resolve(base_registry()))
}

/// The flow registered under `id`.
pub fn flow(id: SlotId) -> Option<&'static ConnectorSpec> {
    flows().iter().copied().find(|spec| spec.id == id)
}
