//! The connect page's form: what it asks for, what is wrong with it, and which row a refusal
//! belongs to.
//!
//! Everything here is a function of the values on the page, so the page draws no rule of its own.
//! What a provider needs comes from [`ProviderId`]'s table. No branch here names a provider.

use std::collections::BTreeMap;

use kubiq_proto::connectors::{AuthKind, ConnectError, InstanceNeed, OauthApp, ProviderId, origin};
use kubiq_proto::ids::ConnectionId;
use kubiq_proto::providers::Reach;

use crate::state::settings::ConnectApp;

/// One row of the form, in drawn order. A refusal stays beside the row that caused it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ConnectField {
    Way,
    Application,
    ClientId,
    Via,
    Address,
    Token,
    Name,
    /// The flow itself. No row can correct it, so it is drawn above the footer.
    Flow,
}

/// What is wrong, by row.
pub type ConnectFaults = BTreeMap<ConnectField, String>;

/// The values on the page, read at one moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectForm {
    pub provider: ProviderId,
    /// The way in that the user picked. [`Self::way`] is the one that is used.
    pub auth: Option<AuthKind>,
    /// An edition's flow signs in (`ext::connector`), so no way of the provider is used.
    pub ext: bool,
    /// *Own server*, where the provider asks.
    pub own_server: bool,
    pub app: ConnectApp,
    /// The registration that `app` names.
    pub registration: Option<OauthApp>,
    /// The connection that signs this one in ([`AuthKind::Entra`]).
    pub via: Option<ConnectionId>,
    pub address: String,
    pub token: String,
    pub client_id: String,
    pub name: String,
}

impl ConnectForm {
    /// Every way in that is drawn, each with the reason that blocks it.
    pub fn ways(&self) -> Vec<(AuthKind, Option<&'static str>)> {
        self.provider.ways_in(self.located().as_deref())
    }

    /// The way in that is used: the picked one while it is on offer, otherwise the first that works.
    /// None while an edition's flow is picked.
    pub fn way(&self) -> Option<AuthKind> {
        if self.ext {
            return None;
        }
        let ways = self.ways();
        let open = |kind: AuthKind| {
            ways.iter()
                .any(|(held, blocked)| *held == kind && blocked.is_none())
        };
        self.auth.filter(|kind| open(*kind)).or_else(|| {
            ways.iter()
                .find(|(_, blocked)| blocked.is_none())
                .map(|(kind, _)| *kind)
        })
    }

    /// Whether the way in opens a browser, and so needs a registered application.
    pub fn browses(&self) -> bool {
        matches!(self.way(), Some(AuthKind::Oauth | AuthKind::Device))
    }

    /// Whether the address row is drawn. A registration on an own server answers it.
    pub fn asks_address(&self) -> bool {
        self.provider.address().is_some()
            && (!self.provider.asks_where() || self.own_server)
            && self.registered_origin().is_none()
    }

    /// Whether the application id is typed: no application is picked, and the way in needs one.
    pub fn asks_client_id(&self) -> bool {
        self.browses() && self.app == ConnectApp::Instance
    }

    /// The address the flow goes to. `None` is the provider's own cloud.
    pub fn instance(&self) -> Option<String> {
        if let Some(origin) = self.registered_origin() {
            return Some(origin);
        }
        let typed = self.address.trim();
        (self.asks_address() && !typed.is_empty()).then(|| typed.to_string())
    }

    fn registered_origin(&self) -> Option<String> {
        let tenanted = self.provider.instance_need() == InstanceNeed::Tenant;
        self.registration
            .as_ref()
            .filter(|_| !tenanted && self.provider.asks_where() && self.own_server)
            .and_then(|app| app.origin.clone())
    }

    /// The server that a typed token is for. `None` is the cloud, or an own server with no
    /// address yet.
    pub fn token_place(&self) -> Option<String> {
        let address = self.instance()?;
        Some(origin(&address).unwrap_or(address))
    }

    /// The address that decides which ways in work. An own server with no address yet is still an
    /// own server, so the provider's example stands for it.
    fn located(&self) -> Option<String> {
        let typed = self.address.trim();
        match self.provider.address() {
            Some(words) if self.provider.asks_where() && self.own_server => Some(
                if origin(typed).is_some() {
                    typed
                } else {
                    words.example
                }
                .to_string(),
            ),
            Some(_) if !self.provider.asks_where() && !typed.is_empty() => Some(typed.to_string()),
            _ => None,
        }
    }

    /// The applications the page offers, in drawn order. A registration is offered only for the
    /// place it is registered at.
    pub fn applications(&self, bundled: bool, held: &[OauthApp]) -> Vec<ConnectApp> {
        let mut out = Vec::new();
        if bundled && !self.own_server {
            out.push(ConnectApp::Bundled);
        }
        out.extend(
            held.iter()
                .filter(|app| app.provider == self.provider)
                .filter(|app| {
                    !self.provider.asks_where() || app.origin.is_some() == self.own_server
                })
                .map(|app| ConnectApp::Registration(app.id)),
        );
        out.push(ConnectApp::Instance);
        out
    }

    /// Everything that is missing or malformed. Empty is a form that can be sent.
    pub fn check(&self) -> ConnectFaults {
        let mut faults = ConnectFaults::new();
        let way = self.way();
        if way.is_none() && !self.ext {
            faults.insert(
                ConnectField::Way,
                "No way to sign in works at this address.".into(),
            );
        }
        if way.is_some_and(|way| self.provider.needs_secret(way))
            && !self.registration.as_ref().is_some_and(|app| app.has_secret)
        {
            faults.insert(
                ConnectField::Way,
                "Browser login needs an app registration with a client secret. Add one under App \
                 registrations, or use Device code."
                    .into(),
            );
        } else if self.asks_client_id() && self.client_id.trim().is_empty() {
            faults.insert(
                ConnectField::ClientId,
                "Type the id of the application that you registered there.".into(),
            );
        }
        if way == Some(AuthKind::Entra) && self.via.is_none() {
            faults.insert(
                ConnectField::Via,
                "Pick the Microsoft connection that signs in.".into(),
            );
        }
        if self.asks_address()
            && let Some(words) = self.provider.address()
        {
            let typed = self.address.trim();
            if typed.is_empty() {
                if !self.provider.address_optional() {
                    faults.insert(
                        ConnectField::Address,
                        format!("Type the {}, for example {}", words.label, words.example),
                    );
                }
            } else if self.provider.instance_need() != InstanceNeed::Tenant
                && origin(typed).is_none()
            {
                faults.insert(
                    ConnectField::Address,
                    "Start the address with https://".into(),
                );
            }
        }
        if way == Some(AuthKind::Token) && self.token.trim().is_empty() {
            let label = self.token_label().to_lowercase();
            // The page that makes one can need the address first.
            let page = self.provider.token_page(self.instance().as_deref());
            let make = page.map_or(
                "",
                |_| " \u{201c}Create one\u{201d} opens the page that makes it.",
            );
            faults.insert(ConnectField::Token, format!("Paste the {label}.{make}"));
        }
        if self.name.trim().is_empty() {
            faults.insert(
                ConnectField::Name,
                "Give the connection a name, so the project providers can show it.".into(),
            );
        }
        faults
    }

    fn token_label(&self) -> &'static str {
        self.provider
            .token_words()
            .map_or("Access token", |words| words.label)
    }

    /// What a row is called, for the summary of a refused form.
    pub fn row_label(&self, field: ConnectField) -> &'static str {
        match field {
            ConnectField::Way => "Sign in with",
            ConnectField::Application => "Application",
            ConnectField::ClientId => "Application id",
            ConnectField::Via => "Microsoft connection",
            ConnectField::Address => self.provider.address().map_or("Address", |w| w.label),
            ConnectField::Token => self.token_label(),
            ConnectField::Name => "Name",
            ConnectField::Flow => "Sign-in",
        }
    }

    /// The place the sign-in goes to, for reading.
    pub fn host(&self) -> String {
        let place = self.place();
        match place.split_once("://") {
            Some((_, rest)) => rest.split('/').next().unwrap_or(rest).to_string(),
            None => place,
        }
    }

    /// The full address that the sign-in goes to, for reading.
    pub fn place(&self) -> String {
        if self.asks_address() && self.own_server && self.address.trim().is_empty() {
            return "your server".to_string();
        }
        self.instance()
            .or_else(|| self.provider.cloud_url().map(str::to_string))
            .unwrap_or_else(|| self.provider.label().to_string())
    }

    /// The name the page suggests: the organization or the server, then the provider.
    pub fn suggested_name(&self) -> String {
        let label = self.provider.label();
        let Some(address) = self.instance() else {
            return label.to_string();
        };
        let bare = address
            .split_once("://")
            .map_or(address.as_str(), |(_, rest)| rest)
            .trim_end_matches('/');
        let (host, path) = bare.split_once('/').unwrap_or((bare, ""));
        // A cloud address names the organization: in its path, or as the first part of its host.
        let place = if !self.provider.in_cloud(Some(&address)) {
            host
        } else if let Some(first) = path.split('/').find(|part| !part.is_empty()) {
            first
        } else if self.provider.cloud_url().and_then(origin) == origin(&address) {
            return label.to_string();
        } else {
            host.split('.').next().unwrap_or(host)
        };
        if place.is_empty() {
            label.to_string()
        } else {
            format!("{place} \u{b7} {label}")
        }
    }

    /// Which row a refusal of the flow belongs to, and what it says there.
    pub fn fault_of(&self, error: &ConnectError) -> (ConnectField, String) {
        let note = crate::state::settings::connect_error_note(error);
        let address = if self.asks_address() {
            ConnectField::Address
        } else {
            ConnectField::Flow
        };
        let token = self.way() == Some(AuthKind::Token);
        let refused = match error {
            ConnectError::Denied => Some(String::new()),
            ConnectError::Http(detail) => ["401", "403"]
                .into_iter()
                .find(|code| detail.contains(code))
                .map(|code| format!(" ({code})")),
            _ => None,
        };
        match (error, refused) {
            (_, Some(code)) if token => (
                ConnectField::Token,
                format!(
                    "{} refused the token{code}. It may have expired, or miss a permission. It \
                     stays here until you close the page.",
                    self.host()
                ),
            ),
            (ConnectError::BadInstance | ConnectError::Tls(_) | ConnectError::NotRenewed(_), _) => {
                (address, note)
            }
            (ConnectError::Http(detail), _) if detail.contains("404") => (address, note),
            (ConnectError::NoApplication, _) => (
                if self.asks_client_id() {
                    ConnectField::ClientId
                } else {
                    ConnectField::Way
                },
                note,
            ),
            (ConnectError::Denied | ConnectError::Expired | ConnectError::PortBusy, _) => {
                (ConnectField::Way, note)
            }
            _ => (ConnectField::Flow, note),
        }
    }
}

/// Whether the last check says that the sign-in itself is refused. Its first row is the sign-in.
pub fn sign_in_refused(reach: &[Reach]) -> bool {
    reach.first().is_some_and(|row| !row.ok)
}

/// The row of the last check that says why a list of repositories can be short: one with a page where
/// a person gives more. A right that is missing comes before a wider one.
pub fn short_list_row(reach: &[Reach]) -> Option<&Reach> {
    let linked = || reach.iter().filter(|row| row.link.is_some());
    linked().find(|row| !row.ok).or_else(|| linked().next())
}

/// A connection row's second line: who is signed in, and what the last check found.
pub fn reach_line(account: &str, reach: Option<&[Reach]>) -> String {
    let who = if account.is_empty() {
        "Signed in".to_string()
    } else {
        format!("Signed in as {account}")
    };
    let found: Vec<String> = reach
        .unwrap_or_default()
        .iter()
        .skip(1)
        .map(|row| {
            let mark = if row.ok { '\u{2713}' } else { '\u{2717}' };
            format!("{} {mark}", row.label)
        })
        .collect();
    if found.is_empty() {
        who
    } else {
        format!("{who} \u{b7} {}", found.join(", "))
    }
}
