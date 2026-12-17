//! The storage connection form's model: what Add and Edit are editing, before it is saved.
//!
//! **Drawn from the driver's `DriverSpec` only.** The form keeps the values of the controls that
//! are not text (a toggle, a choice) in [`StoreConnForm::params`], and the text fields live in
//! window-owned inputs ([`StoreFormInputs`]). [`StoreConnForm::collect`] folds the two into the
//! [`StoreConnection`] that is sent, so the mapping is pure and tested without a window.
//!
//! **A secret is write-only.** The form never holds one read back: a field the person types in, a
//! *Forget* flag, and the [`SecretState`] the list reported.

use std::collections::BTreeMap;

use gpui::Entity;
use gpui_component::input::InputState;
use kubiq_proto::ids::{ConnectionId, SshProfileId, StoreConnId};
use kubiq_proto::messages::Secret;
use kubiq_proto::store::{
    AuthKind, CredentialRef, DriverSpec, FieldKind, Params, SecretParts, SecretState,
    StoreAgentAccess, StoreConnInfo, StoreConnection,
};

/// The inputs a form types into. Built when the form opens or its driver changes, where there is a
/// `Window`.
#[derive(Clone)]
pub struct StoreFormInputs {
    pub name: Entity<InputState>,
    /// One per text-like field (Text, Url, Path, Port), by field key.
    pub fields: BTreeMap<String, Entity<InputState>>,
    /// One per secret part of any of the driver's auth options, by part key. Empty on open.
    pub secrets: BTreeMap<String, Entity<InputState>>,
}

/// What the text fields hold, as plain strings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FormText {
    pub name: String,
    pub fields: BTreeMap<String, String>,
    pub secrets: BTreeMap<String, String>,
}

/// Whether a field is typed into rather than toggled or chosen.
pub fn is_text(kind: &FieldKind) -> bool {
    matches!(
        kind,
        FieldKind::Text | FieldKind::Url | FieldKind::Path | FieldKind::Port
    )
}

pub struct StoreConnForm {
    pub id: StoreConnId,
    /// A connection the host does not hold yet.
    pub is_new: bool,
    /// The driver id, from the host's list.
    pub driver: String,
    /// The values of every field, as the form opened with them. The text fields are read back from
    /// their inputs on Save; a toggle and a choice live only here.
    pub params: Params,
    /// The auth option id.
    pub auth: String,
    /// The SSH profile, for an `SshProfile` option.
    pub ssh: Option<SshProfileId>,
    /// The Kubiq connection, for a `Connection` option.
    pub connection: Option<ConnectionId>,
    pub read_only: bool,
    /// What the `kubiq-store-*` MCP servers may do with it. Never `Rw` on a read-only connection.
    pub agent: StoreAgentAccess,
    /// What the host holds for the secret parts.
    pub secret: SecretState,
    /// *Forget* was pressed: send an empty set unless parts are typed.
    pub forget: bool,
    /// The Test in flight or last answered, looked up in `StoreState::probes`.
    pub probe: Option<u64>,
    /// What Save last refused, in words.
    pub error: Option<String>,
    pub inputs: Option<StoreFormInputs>,
}

impl StoreConnForm {
    /// A new connection on `driver`: its fields' defaults, its first auth option, read-only on.
    pub fn new(id: StoreConnId, driver: &DriverSpec) -> Self {
        let mut form = Self {
            id,
            is_new: true,
            driver: driver.id.clone(),
            params: Params::new(),
            auth: String::new(),
            ssh: None,
            connection: None,
            read_only: true,
            agent: StoreAgentAccess::None,
            secret: SecretState::None,
            forget: false,
            probe: None,
            error: None,
            inputs: None,
        };
        form.set_driver(driver);
        form
    }

    /// The form for a saved connection.
    pub fn editing(info: &StoreConnInfo) -> Self {
        let conn = &info.conn;
        let (ssh, connection) = match &conn.cred {
            CredentialRef::SshProfile(id) => (Some(*id), None),
            CredentialRef::Connection(id) => (None, Some(*id)),
            _ => (None, None),
        };
        Self {
            id: conn.id,
            is_new: false,
            driver: conn.driver.clone(),
            params: conn.params.clone(),
            auth: conn.auth.clone(),
            ssh,
            connection,
            read_only: conn.read_only,
            agent: conn.agent,
            secret: info.secret,
            forget: false,
            probe: None,
            error: None,
            inputs: None,
        }
    }

    /// Change the driver: its defaults replace the old fields, and its first auth option is picked
    /// unless the old one exists there too.
    pub fn set_driver(&mut self, driver: &DriverSpec) {
        self.driver = driver.id.clone();
        self.params = driver
            .fields
            .iter()
            .filter_map(|field| Some((field.key.clone(), field.default.clone()?)))
            .collect();
        if driver.auth_option(&self.auth).is_none() {
            self.auth = driver
                .auth
                .first()
                .map(|option| option.id.clone())
                .unwrap_or_default();
        }
    }

    /// The auth option picked, from the driver.
    pub fn auth_kind<'a>(&self, driver: &'a DriverSpec) -> Option<&'a AuthKind> {
        driver.auth_option(&self.auth).map(|option| &option.kind)
    }
}

/// Whether a Kubiq connection's provider is the one an auth option names by its serde slug.
pub fn provider_is(provider: kubiq_proto::connectors::ProviderId, slug: &str) -> bool {
    serde_json::to_value(provider)
        .ok()
        .and_then(|value| value.as_str().map(|name| name == slug))
        .unwrap_or(false)
}

impl StoreConnForm {
    /// The text each field starts with.
    pub fn text(&self, driver: &DriverSpec) -> FormText {
        FormText {
            name: String::new(),
            fields: driver
                .fields
                .iter()
                .filter(|field| is_text(&field.kind))
                .map(|field| {
                    (
                        field.key.clone(),
                        self.params.get(&field.key).cloned().unwrap_or_default(),
                    )
                })
                .collect(),
            secrets: BTreeMap::new(),
        }
    }

    /// Fold the form into the connection that is sent. A refusal is the sentence Save shows.
    pub fn collect(&self, driver: &DriverSpec, text: &FormText) -> Result<StoreConnection, String> {
        let name = text.name.trim();
        if name.is_empty() {
            return Err("Name is required.".into());
        }
        let mut params = Params::new();
        for field in &driver.fields {
            let value = match is_text(&field.kind) {
                true => text.fields.get(&field.key).map(|v| v.trim().to_string()),
                false => self.params.get(&field.key).cloned(),
            };
            let Some(value) = value.filter(|v| !v.is_empty()) else {
                continue;
            };
            if field.kind == FieldKind::Port && value.parse::<u16>().is_err() {
                return Err(format!("{} is not a port number.", field.label));
            }
            params.insert(field.key.clone(), value);
        }
        let missing = driver.missing(&params);
        if !missing.is_empty() {
            return Err(format!("Missing: {}.", missing.join(", ")));
        }
        let Some(kind) = self.auth_kind(driver) else {
            return Err("Choose a credential.".into());
        };
        let cred = match kind {
            AuthKind::None => CredentialRef::None,
            AuthKind::Secret { .. } => CredentialRef::Sealed,
            AuthKind::SshProfile => match self.ssh {
                Some(id) => CredentialRef::SshProfile(id),
                None => return Err("Choose an SSH profile.".into()),
            },
            AuthKind::Connection { .. } => match self.connection {
                Some(id) => CredentialRef::Connection(id),
                None => return Err("Choose a Kubiq connection.".into()),
            },
            AuthKind::Ambient { .. } => CredentialRef::Ambient,
        };
        Ok(StoreConnection {
            id: self.id,
            name: name.to_string(),
            driver: driver.id.clone(),
            params,
            auth: self.auth.clone(),
            cred,
            read_only: self.read_only,
            agent: self.agent_access(),
        })
    }

    /// The agent access as it is saved: `Rw` reads `Ro` on a read-only connection.
    pub fn agent_access(&self) -> StoreAgentAccess {
        match self.agent {
            StoreAgentAccess::Rw if self.read_only => StoreAgentAccess::Ro,
            access => access,
        }
    }

    /// The secret parts a save or a test carries: only the typed ones. The host merges them over
    /// what is filed, so a part left blank keeps its filed value. Nothing typed keeps it all,
    /// unless *Forget* was pressed. An option with no parts sends nothing.
    pub fn secret_parts(&self, driver: &DriverSpec, text: &FormText) -> SecretParts {
        let Some(AuthKind::Secret { parts }) = self.auth_kind(driver) else {
            return None;
        };
        let typed: BTreeMap<String, Secret> = parts
            .iter()
            .filter_map(|part| {
                let value = text.secrets.get(&part.key)?;
                (!value.is_empty()).then(|| (part.key.clone(), Secret::new(value.clone())))
            })
            .collect();
        match (typed.is_empty(), self.forget) {
            (false, _) => Some(typed),
            (true, true) => Some(BTreeMap::new()),
            (true, false) => None,
        }
    }

    /// Everything the person can change, as strings: the leave guard compares it with what the form
    /// opened with.
    pub fn values(&self, cx: &gpui::App) -> Vec<String> {
        let mut values = Vec::new();
        if let Some(inputs) = &self.inputs {
            values.push(inputs.name.read(cx).value().to_string());
            for input in inputs.fields.values().chain(inputs.secrets.values()) {
                values.push(input.read(cx).value().to_string());
            }
        }
        values.push(format!(
            "{:?}",
            (
                &self.driver,
                &self.params,
                &self.auth,
                self.ssh,
                self.connection,
                self.read_only,
                self.agent,
                self.forget
            )
        ));
        values
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubiq_proto::store::{AuthOption, Caps, FieldSpec, SecretPart};

    fn driver() -> DriverSpec {
        DriverSpec {
            id: "test.store".into(),
            label: "Test".into(),
            caps: Caps::default(),
            fields: vec![
                FieldSpec {
                    key: "endpoint".into(),
                    label: "Endpoint".into(),
                    kind: FieldKind::Url,
                    required: true,
                    default: None,
                    help: None,
                },
                FieldSpec {
                    key: "port".into(),
                    label: "Port".into(),
                    kind: FieldKind::Port,
                    required: false,
                    default: Some("22".into()),
                    help: None,
                },
                FieldSpec {
                    key: "style".into(),
                    label: "Style".into(),
                    kind: FieldKind::Choice(vec!["path".into(), "virtual".into()]),
                    required: false,
                    default: Some("virtual".into()),
                    help: None,
                },
            ],
            auth: vec![
                AuthOption {
                    id: "keys".into(),
                    label: "Keys".into(),
                    kind: AuthKind::Secret {
                        parts: vec![SecretPart {
                            key: "secret".into(),
                            label: "Secret".into(),
                            masked: true,
                        }],
                    },
                },
                AuthOption {
                    id: "ssh".into(),
                    label: "SSH".into(),
                    kind: AuthKind::SshProfile,
                },
            ],
        }
    }

    fn text(endpoint: &str) -> FormText {
        FormText {
            name: "assets".into(),
            fields: [
                ("endpoint".to_string(), endpoint.to_string()),
                ("port".to_string(), "22".to_string()),
            ]
            .into(),
            secrets: BTreeMap::new(),
        }
    }

    #[test]
    fn a_new_form_takes_the_defaults_the_first_option_and_read_only() {
        let form = StoreConnForm::new(StoreConnId::generate(), &driver());
        assert_eq!(form.auth, "keys");
        assert!(form.read_only);
        assert_eq!(
            form.params.get("style").map(String::as_str),
            Some("virtual")
        );
    }

    #[test]
    fn collect_maps_the_form_to_the_connection() {
        let form = StoreConnForm::new(StoreConnId::generate(), &driver());
        let conn = form
            .collect(&driver(), &text("https://s3.example"))
            .unwrap();
        assert_eq!(conn.cred, CredentialRef::Sealed);
        assert_eq!(conn.auth, "keys");
        assert_eq!(conn.params["endpoint"], "https://s3.example");
        assert_eq!(conn.params["style"], "virtual");
        assert!(conn.read_only);
        assert_eq!(conn.agent, StoreAgentAccess::None);
    }

    #[test]
    fn agent_write_access_is_never_saved_on_a_read_only_connection() {
        let mut form = StoreConnForm::new(StoreConnId::generate(), &driver());
        form.agent = StoreAgentAccess::Rw;
        let text = text("https://s3.example");
        assert_eq!(
            form.collect(&driver(), &text).unwrap().agent,
            StoreAgentAccess::Ro
        );
        form.read_only = false;
        assert_eq!(
            form.collect(&driver(), &text).unwrap().agent,
            StoreAgentAccess::Rw
        );
    }

    #[test]
    fn collect_refuses_a_missing_field_a_bad_port_and_a_missing_profile() {
        let mut form = StoreConnForm::new(StoreConnId::generate(), &driver());
        assert_eq!(
            form.collect(&driver(), &text("  ")),
            Err("Missing: Endpoint.".into())
        );
        let mut bad = text("https://x");
        bad.fields.insert("port".into(), "ssh".into());
        assert!(form.collect(&driver(), &bad).is_err());
        form.auth = "ssh".into();
        assert!(form.collect(&driver(), &text("https://x")).is_err());
        let profile = SshProfileId::generate();
        form.ssh = Some(profile);
        assert_eq!(
            form.collect(&driver(), &text("https://x")).unwrap().cred,
            CredentialRef::SshProfile(profile)
        );
    }

    #[test]
    fn an_edit_reads_the_saved_connection_back() {
        let form = StoreConnForm::new(StoreConnId::generate(), &driver());
        let conn = form.collect(&driver(), &text("https://x")).unwrap();
        let info = StoreConnInfo {
            conn: conn.clone(),
            secret: SecretState::Saved,
            problem: None,
        };
        let edit = StoreConnForm::editing(&info);
        let mut again = text("https://x");
        again.name = conn.name.clone();
        assert_eq!(edit.collect(&driver(), &again), Ok(conn));
        assert!(!edit.is_new);
    }

    #[test]
    fn secrets_are_kept_replaced_or_forgotten() {
        let mut form = StoreConnForm::new(StoreConnId::generate(), &driver());
        let mut typed = text("https://x");
        assert!(
            form.secret_parts(&driver(), &typed).is_none(),
            "nothing typed keeps"
        );
        form.forget = true;
        assert_eq!(
            form.secret_parts(&driver(), &typed).map(|m| m.len()),
            Some(0)
        );
        typed.secrets.insert("secret".into(), "hunter2".into());
        let sent = form.secret_parts(&driver(), &typed).unwrap();
        assert_eq!(sent["secret"].expose(), "hunter2");
        form.auth = "ssh".into();
        assert!(form.secret_parts(&driver(), &typed).is_none());
    }
}
