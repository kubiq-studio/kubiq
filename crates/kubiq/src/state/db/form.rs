//! The connection form's model — what Add and Edit are editing, before it is saved.
//!
//! The text fields live in window-owned inputs ([`DbFormInputs`]); everything else is on
//! [`DbConnForm::config`]. [`DbConnForm::collect`] folds the two into the config that is sent, and
//! [`DbConnForm::fill_from`] does the reverse for a pasted connection string, so both directions
//! are pure and tested without a window.
//!
//! **The password is write-only.** The form never holds one read back: a field the person types in,
//! a *Forget password* flag, and the [`PasswordState`] the list reported. An Edit that touches
//! nothing sends [`SecretEdit::Keep`].
//!
//! A Databricks connection keeps its warehouse HTTP path in a text field of its own, and its auth
//! kind and Kubiq connection in `config.params` ([`kubiq_db::conn::databricks`]). The user field is
//! the client id of a service principal, and the password field holds the token or the client
//! secret. Entra and the Azure CLI are offered only for an Azure Databricks workspace
//! ([`databricks_auths`]).
//!
//! A MongoDB connection is a server's form: its URI options stay in `config.params`, untouched.
//! A Cosmos DB connection keeps its account endpoint in the host field and its auth facts in
//! `config.params` ([`kubiq_db::conn::cosmos`]): the auth kind, the Kubiq connection, and the
//! tenant and client ids of a service principal, which have text fields of their own, and the
//! emulator and certificate-trust switches.

use gpui::Entity;
use gpui_component::input::InputState;
use kubiq_db::conn::cosmos::{self, CosmosAuth};
use kubiq_db::conn::databricks::{self, DatabricksAuth};
use kubiq_proto::db::{
    ConnectionConfig, DbAgentAccess, DbAgentSettings, DbConnection, DbKind, PasswordState,
    SecretEdit, engine_has_advanced,
};
use kubiq_proto::ids::{ConnectionId, DbConnId, DbProbeId, SshProfileId};
use kubiq_proto::messages::Secret;

/// The inputs a form types into. Built when the form opens, where there is a `Window`.
#[derive(Clone)]
pub struct DbFormInputs {
    pub name: Entity<InputState>,
    pub conn_string: Entity<InputState>,
    pub host: Entity<InputState>,
    pub port: Entity<InputState>,
    pub database: Entity<InputState>,
    pub user: Entity<InputState>,
    /// The warehouse HTTP path of a Databricks connection.
    pub http_path: Entity<InputState>,
    /// The tenant id of a Cosmos DB service principal.
    pub tenant_id: Entity<InputState>,
    /// The client id of a Cosmos DB service principal.
    pub client_id: Entity<InputState>,
    /// Masked, and empty unless the person typed: the saved password is never shown.
    pub password: Entity<InputState>,
    /// What an agent reads about the connection, on one line.
    pub description: Entity<InputState>,
}

/// What the form's text fields hold, as plain strings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FormText {
    pub name: String,
    pub host: String,
    pub port: String,
    pub database: String,
    pub user: String,
    /// The warehouse HTTP path (Databricks only).
    pub http_path: String,
    /// The tenant id of a service principal (Cosmos DB only).
    pub tenant_id: String,
    /// The client id of a service principal (Cosmos DB only).
    pub client_id: String,
    /// A password a pasted connection string carried; `None` when the field should be left alone.
    pub password: Option<String>,
    pub description: String,
}

pub struct DbConnForm {
    /// `None` for a new connection — the host mints the id on the first save.
    pub id: Option<DbConnId>,
    /// Everything but the text fields (and never a password).
    pub config: ConnectionConfig,
    /// What agents may do with it: access and the default flag (the description is a text field).
    pub agent: DbAgentSettings,
    /// The SSH profile the host tunnels through; `None` dials direct. A server's only.
    pub ssh: Option<SshProfileId>,
    /// The PostgreSQL advanced mode switch, as the person set it. [`Self::collect_advanced`] is
    /// what is sent.
    pub advanced: bool,
    /// *Forget password* was pressed: send `Clear` unless a new one is typed.
    pub forget_password: bool,
    /// What the host reported for the connection being edited.
    pub saved: PasswordState,
    /// Whether to seal a typed password under this install's key.
    pub remember: bool,
    /// The Test in flight or last answered, looked up in `DbState::probes`.
    pub probe: Option<DbProbeId>,
    /// What Parse, Save or *New database…* last refused, in words.
    pub error: Option<String>,
    pub inputs: Option<DbFormInputs>,
}

impl DbConnForm {
    pub fn new(kind: DbKind) -> Self {
        Self {
            id: None,
            config: ConnectionConfig::new(kind),
            agent: DbAgentSettings::default(),
            ssh: None,
            advanced: false,
            forget_password: false,
            saved: PasswordState::None,
            remember: true,
            probe: None,
            error: None,
            inputs: None,
        }
    }

    /// The form for an existing connection.
    pub fn editing(conn: &DbConnection) -> Self {
        let mut config = conn.config.clone();
        config.password = None;
        Self {
            id: Some(conn.id),
            config,
            agent: conn.agent.clone(),
            ssh: conn.ssh,
            advanced: conn.advanced,
            saved: conn.password,
            ..Self::new(conn.config.kind)
        }
    }

    pub fn kind(&self) -> DbKind {
        self.config.kind
    }

    /// Everything the person can change, as strings: the text fields, then the rest of the form.
    /// The leave guard compares it with what the form opened with.
    pub fn values(&self, cx: &gpui::App) -> Vec<String> {
        let mut values = match &self.inputs {
            Some(inputs) => [
                &inputs.name,
                &inputs.conn_string,
                &inputs.host,
                &inputs.port,
                &inputs.database,
                &inputs.user,
                &inputs.http_path,
                &inputs.tenant_id,
                &inputs.client_id,
                &inputs.password,
                &inputs.description,
            ]
            .into_iter()
            .map(|input| input.read(cx).value().to_string())
            .collect(),
            None => Vec::new(),
        };
        values.push(format!(
            "{:?}",
            (
                &self.config,
                &self.agent,
                self.ssh,
                self.advanced,
                self.forget_password,
                self.remember
            )
        ));
        values
    }

    /// The text the fields start with.
    pub fn text(&self) -> FormText {
        FormText {
            name: self.config.name.clone(),
            host: self.config.host.clone().unwrap_or_default(),
            port: self.config.port.map(|p| p.to_string()).unwrap_or_default(),
            database: self.config.database.clone().unwrap_or_default(),
            user: self.config.user.clone().unwrap_or_default(),
            http_path: databricks::http_path(&self.config)
                .unwrap_or_default()
                .to_string(),
            tenant_id: param(&self.config, cosmos::TENANT_ID),
            client_id: param(&self.config, cosmos::CLIENT_ID),
            password: None,
            description: self.agent.description.clone(),
        }
    }

    /// Choose the engine. The engine-specific parameters (URI options, auth facts) of another
    /// engine do not carry over: they mean something else there, or nothing.
    pub fn set_kind(&mut self, kind: DbKind) {
        if kind == self.config.kind {
            return;
        }
        self.config.kind = kind;
        self.config.params.clear();
        if kind != DbKind::MsSql {
            self.config.integrated_auth = false;
            self.config.instance = None;
        }
    }

    /// How a Cosmos DB connection signs its requests.
    pub fn cosmos_auth(&self) -> CosmosAuth {
        CosmosAuth::of(&self.config)
    }

    /// Choose how a Cosmos DB connection signs its requests.
    pub fn set_cosmos_auth(&mut self, auth: CosmosAuth) {
        self.config
            .params
            .insert(cosmos::AUTH.into(), auth.as_str().into());
    }

    /// Whether a Cosmos DB connection targets the local emulator.
    pub fn cosmos_emulator(&self) -> bool {
        cosmos::is_emulator(&self.config)
    }

    /// Switch the emulator on or off. On, the auth becomes the account key, and the endpoint
    /// to put in the host field comes back when `host` is empty. Off, the explicit certificate
    /// trust goes with it.
    pub fn set_cosmos_emulator(&mut self, on: bool, host: &str) -> Option<String> {
        let params = &mut self.config.params;
        if !on {
            params.remove(cosmos::EMULATOR);
            params.remove(cosmos::TRUST_CERT);
            return None;
        }
        params.insert(cosmos::EMULATOR.into(), "true".into());
        if self.cosmos_auth() != CosmosAuth::ConnectionString {
            self.set_cosmos_auth(CosmosAuth::Key);
        }
        host.trim()
            .is_empty()
            .then(|| format!("{}:{}", cosmos::EMULATOR_HOST, cosmos::EMULATOR_PORT))
    }

    /// Whether a remote emulator's self-signed certificate is trusted.
    pub fn cosmos_trust_cert(&self) -> bool {
        cosmos::param(&self.config, cosmos::TRUST_CERT).is_some_and(|v| v == "true")
    }

    /// Trust a remote emulator's certificate, or stop trusting it.
    pub fn set_cosmos_trust_cert(&mut self, on: bool) {
        match on {
            true => self
                .config
                .params
                .insert(cosmos::TRUST_CERT.into(), "true".into()),
            false => self.config.params.remove(cosmos::TRUST_CERT),
        };
    }

    /// The URI options of a MongoDB connection, as `key=value`, sorted by key. The `srv` marker
    /// is not an option.
    pub fn mongo_options(&self) -> Vec<String> {
        self.config
            .params
            .iter()
            .filter(|(key, _)| key.as_str() != kubiq_db::conn::mongo::SRV)
            .map(|(key, value)| format!("{key}={value}"))
            .collect()
    }

    /// Whether a MongoDB connection uses DNS seed list discovery (`mongodb+srv://`).
    pub fn mongo_srv(&self) -> bool {
        kubiq_db::conn::mongo::is_srv(&self.config)
    }

    /// Switch DNS seed list discovery on or off.
    pub fn set_mongo_srv(&mut self, srv: bool) {
        match srv {
            true => self
                .config
                .params
                .insert(kubiq_db::conn::mongo::SRV.into(), "true".into()),
            false => self.config.params.remove(kubiq_db::conn::mongo::SRV),
        };
    }

    /// How a Databricks connection gets its token.
    pub fn databricks_auth(&self) -> DatabricksAuth {
        DatabricksAuth::of(&self.config)
    }

    /// Choose how a Databricks connection gets its token.
    pub fn set_databricks_auth(&mut self, auth: DatabricksAuth) {
        self.config
            .params
            .insert(databricks::AUTH.into(), auth.as_str().into());
    }

    /// The Kubiq connection a Databricks connection signs in through, when one is named and valid.
    pub fn entra_connection(&self) -> Option<ConnectionId> {
        databricks::connection_id(&self.config).and_then(|id| id.parse().ok())
    }

    /// Name the Kubiq connection a Databricks connection signs in through.
    pub fn set_entra_connection(&mut self, id: ConnectionId) {
        self.config
            .params
            .insert(databricks::CONNECTION.into(), id.to_string());
    }

    /// Whether the password field applies: a server's, unless the engine signs in another way.
    pub fn uses_password(&self) -> bool {
        match self.kind() {
            DbKind::Databricks => self.databricks_auth().uses_password(),
            DbKind::Cosmos => self.cosmos_auth().uses_password(),
            kind => !kind.is_file_based() && !self.config.integrated_auth,
        }
    }

    /// Adopt a parsed connection string. The kind, the SSL mode, read-only, the path and the
    /// remaining parameters replace the form's; the text fields come back for the caller to put in
    /// their inputs. The name the person already typed is kept — only an empty one is filled in.
    pub fn fill_from(&mut self, mut parsed: ConnectionConfig, current_name: &str) -> FormText {
        let password = parsed.password.take();
        let name = match current_name.trim().is_empty() {
            true => parsed.name.clone(),
            false => current_name.to_string(),
        };
        let text = FormText {
            name: name.clone(),
            host: parsed.host.clone().unwrap_or_default(),
            port: parsed.port.map(|p| p.to_string()).unwrap_or_default(),
            database: parsed.database.clone().unwrap_or_default(),
            user: parsed.user.clone().unwrap_or_default(),
            http_path: databricks::http_path(&parsed)
                .unwrap_or_default()
                .to_string(),
            tenant_id: param(&parsed, cosmos::TENANT_ID),
            client_id: param(&parsed, cosmos::CLIENT_ID),
            password: password.clone(),
            description: self.agent.description.clone(),
        };
        parsed.name = name;
        self.config = parsed;
        if password.is_some() {
            self.forget_password = false;
        }
        self.error = None;
        text
    }

    /// The config to send: the form's own fields with the text folded in. A network engine's
    /// fields that do not belong to a file database (and the reverse) are dropped, so switching the
    /// kind back and forth never leaves a stale host on a SQLite connection.
    pub fn collect(&self, text: &FormText) -> Result<ConnectionConfig, String> {
        fn some(value: &str) -> Option<String> {
            let value = value.trim();
            (!value.is_empty()).then(|| value.to_string())
        }
        let mut config = self.config.clone();
        config.password = None;
        config.name = text.name.trim().to_string();
        if config.kind.is_file_based() {
            config.host = None;
            config.port = None;
            config.instance = None;
            config.database = None;
            config.user = None;
            config.integrated_auth = false;
        } else {
            config.path = None;
            config.host = some(&text.host);
            config.database = some(&text.database);
            config.user = some(&text.user);
            let no_port = matches!(config.kind, DbKind::Databricks | DbKind::Cosmos);
            config.port = match some(&text.port).filter(|_| !no_port) {
                Some(port) => Some(
                    port.parse::<u16>()
                        .map_err(|_| format!("`{port}` is not a port"))?,
                ),
                None => None,
            };
            if config.integrated_auth {
                config.user = None;
            }
        }
        if config.kind == DbKind::Databricks {
            let auth = DatabricksAuth::of(&config);
            match some(&text.http_path) {
                Some(path) => config.params.insert(databricks::HTTP_PATH.into(), path),
                None => config.params.remove(databricks::HTTP_PATH),
            };
            if auth != DatabricksAuth::Entra {
                config.params.remove(databricks::CONNECTION);
            }
            if auth != DatabricksAuth::M2m {
                config.user = None;
            }
            // The form draws no port, SSL or instance for Databricks: always HTTPS on 443.
            config.port = None;
            config.instance = None;
            config.ssl = Default::default();
        } else if config.kind == DbKind::Cosmos {
            let auth = CosmosAuth::of(&config);
            // The account endpoint may be pasted as a URL: it is kept as a host and a port.
            if let Some((host, port)) = config.host.as_deref().and_then(cosmos::normalize_endpoint)
            {
                config.host = Some(host);
                config.port = port;
            }
            let set = |config: &mut ConnectionConfig, key: &str, value: &str, keep: bool| {
                match some(value).filter(|_| keep) {
                    Some(value) => config.params.insert(key.into(), value),
                    None => config.params.remove(key),
                };
            };
            let sp = auth == CosmosAuth::ServicePrincipal;
            set(&mut config, cosmos::TENANT_ID, &text.tenant_id, sp);
            set(&mut config, cosmos::CLIENT_ID, &text.client_id, sp);
            if auth != CosmosAuth::Entra {
                config.params.remove(cosmos::CONNECTION);
            }
            // The form draws no user, SSL or instance for Cosmos DB: HTTPS, signed per request.
            config.user = None;
            config.instance = None;
            config.ssl = Default::default();
        } else if config.kind != DbKind::MongoDb {
            for key in [
                databricks::HTTP_PATH,
                databricks::AUTH,
                databricks::CONNECTION,
            ] {
                config.params.remove(key);
            }
        }
        config.validate().map_err(|error| error.to_string())?;
        if config.name.is_empty() {
            config.name = config.default_name();
        }
        Ok(config)
    }

    /// The SSH profile to send: none for a file database, which has nothing to tunnel to, and none
    /// for Databricks and Cosmos DB, whose HTTPS cannot go through a tunnel.
    pub fn collect_ssh(&self) -> Option<SshProfileId> {
        self.ssh.filter(|_| self.can_tunnel())
    }

    /// Whether the engine can go through an SSH tunnel.
    pub fn can_tunnel(&self) -> bool {
        !self.kind().is_file_based() && !matches!(self.kind(), DbKind::Databricks | DbKind::Cosmos)
    }

    /// The advanced mode is offered for a PostgreSQL or SQL Server connection that is not
    /// read-only.
    pub fn can_advance(&self) -> bool {
        engine_has_advanced(self.kind()) && !self.config.read_only
    }

    /// The advanced mode switch to send: off wherever it is not offered.
    pub fn collect_advanced(&self) -> bool {
        self.advanced && self.can_advance()
    }

    /// Read-write is not offered on a read-only connection.
    pub fn can_write(&self) -> bool {
        !self.config.read_only
    }

    /// *Default for agents* needs some access.
    pub fn can_default(&self) -> bool {
        self.agent.access != DbAgentAccess::None
    }

    /// Choose the agents' access; `none` drops the default, and `rw` is refused on a read-only
    /// connection.
    pub fn set_agent_access(&mut self, access: DbAgentAccess) {
        if access == DbAgentAccess::Rw && !self.can_write() {
            return;
        }
        self.agent.access = access;
        if access == DbAgentAccess::None {
            self.agent.default = false;
        }
    }

    /// Flag the connection read-only; an `rw` agent access follows down to `ro`.
    pub fn set_read_only(&mut self, read_only: bool) {
        self.config.read_only = read_only;
        if read_only && self.agent.access == DbAgentAccess::Rw {
            self.agent.access = DbAgentAccess::Ro;
        }
    }

    /// The agent settings to send, with the description folded in and the rules the host holds
    /// applied (so what is sent is what will be saved).
    pub fn collect_agent(&self, text: &FormText) -> DbAgentSettings {
        let mut agent = self.agent.clone();
        agent.description = text.description.trim().to_string();
        if agent.access == DbAgentAccess::Rw && self.config.read_only {
            agent.access = DbAgentAccess::Ro;
        }
        agent.default &= agent.access != DbAgentAccess::None;
        agent
    }

    /// Whether to say that read-only is only best-effort: SQL Server has no read-only session.
    pub fn read_only_is_best_effort(&self) -> bool {
        self.kind() == DbKind::MsSql && self.agent.access == DbAgentAccess::Ro
    }

    /// What this save does to the password, given what is typed in the field.
    pub fn secret_edit(&self, typed: &str) -> SecretEdit {
        if !self.uses_password() {
            return match self.saved {
                PasswordState::None => SecretEdit::Keep,
                _ => SecretEdit::Clear,
            };
        }
        match (typed.is_empty(), self.forget_password) {
            (false, _) => SecretEdit::Set(Secret::new(typed)),
            (true, true) => SecretEdit::Clear,
            (true, false) => SecretEdit::Keep,
        }
    }

    /// The word the form says beside the password field.
    pub fn saved_word(&self) -> &'static str {
        match (self.forget_password, self.saved) {
            (true, _) => "will be forgotten",
            (false, PasswordState::Saved) => "saved",
            (false, PasswordState::Session) => "kept for this session",
            (false, PasswordState::Missing) => "saved, but cannot be opened \u{2014} type it again",
            (false, PasswordState::None) => "No password saved",
        }
    }
}

/// A trimmed `params[key]`, empty when absent.
fn param(config: &ConnectionConfig, key: &str) -> String {
    cosmos::param(config, key).unwrap_or_default().to_string()
}

/// Whether a Databricks workspace host is on Azure: `….azuredatabricks.net`. An empty host counts,
/// so the choices do not jump while the person types.
pub fn is_azure_databricks(host: &str) -> bool {
    let host = host.trim().trim_end_matches('/').to_ascii_lowercase();
    let host = host.strip_prefix("https://").unwrap_or(&host);
    host.is_empty() || host.ends_with("azuredatabricks.net")
}

/// The sign-in choices the form offers for a Databricks workspace at `host`: Microsoft Entra and
/// the Azure CLI only on Azure. The saved choice `current` stays in the list, so the form never
/// hides what the connection uses ([`databricks_auth_mismatch`] says why it is wrong).
pub fn databricks_auths(host: &str, current: DatabricksAuth) -> Vec<DatabricksAuth> {
    let azure = is_azure_databricks(host);
    DatabricksAuth::ALL
        .into_iter()
        .filter(|auth| {
            azure
                || *auth == current
                || !matches!(auth, DatabricksAuth::Entra | DatabricksAuth::AzureCli)
        })
        .collect()
}

/// Whether `current` needs Azure and the workspace at `host` is not an Azure one.
pub fn databricks_auth_mismatch(host: &str, current: DatabricksAuth) -> bool {
    matches!(current, DatabricksAuth::Entra | DatabricksAuth::AzureCli)
        && !is_azure_databricks(host)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubiq_db::conn::{SslMode, parse_connection_string};

    #[test]
    fn a_pasted_url_fills_every_field_and_the_password_goes_to_its_own_field() {
        let mut form = DbConnForm::new(DbKind::MySql);
        let parsed = parse_connection_string(
            "postgres://ada:s3cret@db.internal:5433/shop?sslmode=require&application_name=kubiq&readonly=true",
        )
        .unwrap();
        let text = form.fill_from(parsed, "");
        assert_eq!(form.kind(), DbKind::Postgres);
        assert_eq!(
            text,
            FormText {
                name: "shop @ db.internal".into(),
                host: "db.internal".into(),
                port: "5433".into(),
                database: "shop".into(),
                user: "ada".into(),
                http_path: String::new(),
                tenant_id: String::new(),
                client_id: String::new(),
                password: Some("s3cret".into()),
                description: String::new(),
            }
        );
        assert_eq!(form.config.ssl, SslMode::Require);
        assert!(form.config.read_only);
        assert_eq!(form.config.params.get("application_name").unwrap(), "kubiq");
        assert_eq!(
            form.config.password, None,
            "the form never holds the password"
        );
        // Folding the text back gives the connection that was pasted, name included.
        let config = form.collect(&text).unwrap();
        assert_eq!(config.host.as_deref(), Some("db.internal"));
        assert_eq!(config.port, Some(5433));
        assert_eq!(config.password, None);
        assert_eq!(config.name, "shop @ db.internal");
    }

    #[test]
    fn a_databricks_form_keeps_its_http_path_and_auth_facts() {
        let mut form = DbConnForm::new(DbKind::Postgres);
        let parsed = parse_connection_string(
            "databricks://token:dapi1@adb-1.2.azuredatabricks.net/main?http_path=/sql/1.0/warehouses/w1",
        )
        .unwrap();
        let mut text = form.fill_from(parsed, "");
        assert_eq!(form.kind(), DbKind::Databricks);
        assert_eq!(text.http_path, "/sql/1.0/warehouses/w1");
        assert_eq!(text.password.as_deref(), Some("dapi1"));
        assert_eq!(form.databricks_auth(), DatabricksAuth::Pat);
        assert!(form.uses_password());
        let config = form.collect(&text).unwrap();
        assert_eq!(
            databricks::http_path(&config),
            Some("/sql/1.0/warehouses/w1")
        );
        assert_eq!(config.user, None);
        // An empty HTTP path does not save.
        text.http_path.clear();
        assert!(form.collect(&text).unwrap_err().contains("HTTP path"));
        text.http_path = "/sql/1.0/warehouses/w1".into();
        // Entra: a Kubiq connection, no password, and a typed user is dropped.
        form.set_databricks_auth(DatabricksAuth::Entra);
        assert!(!form.uses_password());
        assert!(
            form.collect(&text)
                .unwrap_err()
                .contains("Kubiq connection")
        );
        let id = ConnectionId::generate();
        form.set_entra_connection(id);
        assert_eq!(form.entra_connection(), Some(id));
        text.user = "someone".into();
        let config = form.collect(&text).unwrap();
        assert_eq!(config.user, None);
        assert_eq!(form.secret_edit("typed"), SecretEdit::Keep);
        // M2M keeps the client id; another auth drops the Kubiq connection.
        form.set_databricks_auth(DatabricksAuth::M2m);
        let config = form.collect(&text).unwrap();
        assert_eq!(config.user.as_deref(), Some("someone"));
        assert_eq!(databricks::connection_id(&config), None);
        // Never tunnelled.
        form.ssh = Some(SshProfileId::generate());
        assert_eq!(form.collect_ssh(), None);
    }

    #[test]
    fn databricks_offers_entra_and_the_azure_cli_only_on_azure() {
        use DatabricksAuth::*;
        assert!(is_azure_databricks(""));
        assert!(is_azure_databricks("adb-1.2.azuredatabricks.net"));
        assert!(is_azure_databricks("https://ADB-1.2.AzureDatabricks.net/"));
        assert!(!is_azure_databricks("dbc-1.cloud.databricks.com"));
        assert_eq!(databricks_auths("", Pat), vec![Pat, Entra, M2m, AzureCli]);
        assert_eq!(
            databricks_auths("dbc-1.cloud.databricks.com", Pat),
            vec![Pat, M2m]
        );
        // A saved Entra choice stays visible on a host that no longer matches, with a warning.
        assert_eq!(
            databricks_auths("dbc-1.cloud.databricks.com", Entra),
            vec![Pat, Entra, M2m]
        );
        assert!(databricks_auth_mismatch(
            "dbc-1.cloud.databricks.com",
            Entra
        ));
        assert!(!databricks_auth_mismatch(
            "adb-1.azuredatabricks.net",
            Entra
        ));
        assert!(!databricks_auth_mismatch("dbc-1.cloud.databricks.com", M2m));
    }

    #[test]
    fn a_pasted_mongodb_url_fills_the_server_fields_and_keeps_its_options() {
        let mut form = DbConnForm::new(DbKind::Postgres);
        let parsed = parse_connection_string(
            "mongodb://ada:pw@h1:27017,h2:27018/shop?replicaSet=rs0&authSource=admin",
        )
        .unwrap();
        let text = form.fill_from(parsed, "");
        assert_eq!(form.kind(), DbKind::MongoDb);
        assert_eq!(text.host, "h1:27017,h2:27018");
        assert_eq!(text.database, "shop");
        assert_eq!(text.user, "ada");
        assert_eq!(text.password.as_deref(), Some("pw"));
        assert!(form.uses_password());
        assert_eq!(
            form.mongo_options(),
            vec!["authSource=admin".to_string(), "replicaSet=rs0".to_string()]
        );
        let config = form.collect(&text).unwrap();
        assert_eq!(
            config.params.get("replicaSet").map(String::as_str),
            Some("rs0")
        );
        assert_eq!(config.port, None);
        // SRV is a switch, not an option.
        form.set_mongo_srv(true);
        assert!(form.mongo_srv());
        assert_eq!(form.mongo_options().len(), 2);
        // A tunnel is offered: one host goes through a local forward.
        assert!(form.can_tunnel());
    }

    #[test]
    fn a_cosmos_form_keeps_its_endpoint_and_auth_facts() {
        let mut form = DbConnForm::new(DbKind::Postgres);
        form.set_kind(DbKind::Cosmos);
        assert_eq!(form.cosmos_auth(), CosmosAuth::Key);
        assert!(form.uses_password());
        let mut text = FormText {
            host: "https://acct.documents.azure.com:443/".into(),
            port: "5432".into(),
            user: "someone".into(),
            database: "shop".into(),
            ..Default::default()
        };
        let config = form.collect(&text).unwrap();
        assert_eq!(config.host.as_deref(), Some("acct.documents.azure.com"));
        assert_eq!(config.port, None, "the port comes from the endpoint only");
        assert_eq!(config.user, None);
        assert_eq!(config.database.as_deref(), Some("shop"));
        assert!(!form.can_tunnel());
        form.ssh = Some(SshProfileId::generate());
        assert_eq!(form.collect_ssh(), None);
        // The emulator keeps its port.
        text.host = "https://localhost:8081/".into();
        assert_eq!(form.collect(&text).unwrap().port, Some(8081));
        text.host = "acct.documents.azure.com".into();
        // A service principal needs the tenant and the client ids; other auths drop them.
        form.set_cosmos_auth(CosmosAuth::ServicePrincipal);
        assert!(form.collect(&text).unwrap_err().contains("tenant id"));
        text.tenant_id = "t".into();
        text.client_id = " c ".into();
        let config = form.collect(&text).unwrap();
        assert_eq!(
            config.params.get(cosmos::CLIENT_ID).map(String::as_str),
            Some("c")
        );
        assert!(form.uses_password());
        form.set_cosmos_auth(CosmosAuth::Entra);
        assert!(!form.uses_password());
        assert!(
            form.collect(&text)
                .unwrap_err()
                .contains("Kubiq connection")
        );
        let id = ConnectionId::generate();
        form.set_entra_connection(id);
        let config = form.collect(&text).unwrap();
        assert_eq!(config.params.get(cosmos::TENANT_ID), None);
        assert_eq!(
            config.params.get(cosmos::AUTH).map(String::as_str),
            Some("entra")
        );
        // Another engine does not inherit the auth facts.
        form.set_kind(DbKind::Databricks);
        assert!(form.config.params.is_empty());
        assert_eq!(form.databricks_auth(), DatabricksAuth::Pat);
    }

    #[test]
    fn the_cosmos_emulator_switch_fills_the_preset() {
        let mut form = DbConnForm::new(DbKind::Cosmos);
        form.set_cosmos_auth(CosmosAuth::AzureCli);
        assert_eq!(
            form.set_cosmos_emulator(true, " ").as_deref(),
            Some("localhost:8081")
        );
        assert!(form.cosmos_emulator());
        assert_eq!(form.cosmos_auth(), CosmosAuth::Key);
        assert_eq!(form.set_cosmos_emulator(true, "box:8081"), None);
        form.set_cosmos_trust_cert(true);
        let text = FormText {
            host: "localhost:8081".into(),
            ..Default::default()
        };
        let config = form.collect(&text).unwrap();
        assert_eq!(config.host.as_deref(), Some("localhost"));
        assert_eq!(config.port, Some(8081));
        assert_eq!(
            config.params.get(cosmos::EMULATOR).map(String::as_str),
            Some("true")
        );
        // The emulator signs in with its key only.
        form.set_cosmos_auth(CosmosAuth::Entra);
        assert!(form.collect(&text).is_err());
        form.set_cosmos_auth(CosmosAuth::Key);
        // Off, the trust goes with the switch.
        form.set_cosmos_emulator(false, "");
        assert!(!form.cosmos_trust_cert());
        assert!(
            !form
                .collect(&text)
                .unwrap()
                .params
                .contains_key(cosmos::EMULATOR)
        );
    }

    #[test]
    fn a_pasted_cosmos_connection_string_fills_the_endpoint() {
        let mut form = DbConnForm::new(DbKind::Postgres);
        let parsed = parse_connection_string(
            "AccountEndpoint=https://acct.documents.azure.com:443/;AccountKey=abc==;",
        )
        .unwrap();
        let text = form.fill_from(parsed, "");
        assert_eq!(form.kind(), DbKind::Cosmos);
        assert_eq!(text.host, "acct.documents.azure.com");
        assert_eq!(text.password.as_deref(), Some("abc=="));
        assert_eq!(form.cosmos_auth(), CosmosAuth::Key);
        assert!(form.collect(&text).is_ok());
    }

    #[test]
    fn a_name_the_person_typed_survives_a_paste() {
        let mut form = DbConnForm::new(DbKind::Postgres);
        let parsed = parse_connection_string("mysql://root@localhost/app").unwrap();
        let text = form.fill_from(parsed, "my local");
        assert_eq!(text.name, "my local");
        assert_eq!(form.kind(), DbKind::MySql);
        assert_eq!(form.collect(&text).unwrap().name, "my local");
    }

    #[test]
    fn a_pasted_sqlite_path_fills_the_path_and_clears_the_network_fields() {
        let mut form = DbConnForm::new(DbKind::Postgres);
        let text = form.fill_from(parse_connection_string("/data/app.sqlite3").unwrap(), "");
        assert_eq!(form.kind(), DbKind::Sqlite);
        assert_eq!(
            form.config.path.as_deref().and_then(|p| p.to_str()),
            Some("/data/app.sqlite3")
        );
        assert_eq!(text.host, "");
        assert_eq!(text.name, "app.sqlite3");
        // A stale host typed before the kind changed is not carried onto a file database.
        let stale = FormText {
            host: "leftover".into(),
            ..text
        };
        assert_eq!(form.collect(&stale).unwrap().host, None);
    }

    #[test]
    fn a_form_that_cannot_be_saved_says_why() {
        let form = DbConnForm::new(DbKind::Sqlite);
        assert!(
            form.collect(&FormText::default())
                .unwrap_err()
                .contains("path")
        );
        let form = DbConnForm::new(DbKind::Postgres);
        let text = FormText {
            port: "http".into(),
            ..Default::default()
        };
        assert!(form.collect(&text).unwrap_err().contains("port"));
        // Nothing but a kind is enough for a server: `localhost` and the default port.
        assert!(form.collect(&FormText::default()).is_ok());
    }

    #[test]
    fn the_password_edit_is_keep_unless_the_person_acted() {
        let mut form = DbConnForm::new(DbKind::Postgres);
        form.saved = PasswordState::Saved;
        assert_eq!(form.secret_edit(""), SecretEdit::Keep);
        assert_eq!(
            form.secret_edit("hunter2"),
            SecretEdit::Set(Secret::new("hunter2"))
        );
        form.forget_password = true;
        assert_eq!(form.secret_edit(""), SecretEdit::Clear);
        assert_eq!(form.secret_edit("new"), SecretEdit::Set(Secret::new("new")));
        assert_eq!(form.saved_word(), "will be forgotten");
        form.forget_password = false;
        assert_eq!(form.saved_word(), "saved");
    }

    #[test]
    fn editing_starts_from_the_saved_connection_and_asks_for_no_password() {
        let mut config = ConnectionConfig::new(DbKind::MsSql);
        config.name = "erp".into();
        config.host = Some("sql1".into());
        config.port = Some(1444);
        let conn = DbConnection {
            id: DbConnId::generate(),
            config,
            password: PasswordState::Saved,
            agent: DbAgentSettings {
                access: DbAgentAccess::Rw,
                default: true,
                description: "the erp".into(),
            },
            ssh: Some(SshProfileId::generate()),
            advanced: true,
        };
        let form = DbConnForm::editing(&conn);
        assert_eq!(form.id, Some(conn.id));
        // SQL Server has an advanced mode too: kept as set, and sent.
        assert!(form.advanced && form.collect_advanced());
        assert_eq!(form.text().port, "1444");
        assert_eq!(form.secret_edit(""), SecretEdit::Keep);
        assert_eq!(form.collect(&form.text()).unwrap(), conn.config);
        // The agent settings and the tunnel round-trip through the form unchanged.
        assert_eq!(form.collect_agent(&form.text()), conn.agent);
        assert_eq!(form.collect_ssh(), conn.ssh);
    }

    #[test]
    fn a_file_database_sends_no_tunnel() {
        let mut form = DbConnForm::new(DbKind::Sqlite);
        form.ssh = Some(SshProfileId::generate());
        assert_eq!(form.collect_ssh(), None);
    }

    #[test]
    fn agent_access_rules_disable_the_dependent_controls() {
        let mut form = DbConnForm::new(DbKind::Postgres);
        assert!(!form.can_default(), "none has no default");
        form.set_agent_access(DbAgentAccess::Rw);
        form.agent.default = true;
        assert!(form.can_default());
        // Read-only on the connection takes rw down to ro and refuses it after.
        form.set_read_only(true);
        assert_eq!(form.agent.access, DbAgentAccess::Ro);
        form.set_agent_access(DbAgentAccess::Rw);
        assert_eq!(form.agent.access, DbAgentAccess::Ro);
        assert!(form.agent.default);
        // None clears the default.
        form.set_agent_access(DbAgentAccess::None);
        assert!(!form.agent.default && !form.can_default());
    }

    #[test]
    fn collect_agent_applies_the_rules_and_trims_the_description() {
        let mut form = DbConnForm::new(DbKind::MsSql);
        form.agent = DbAgentSettings {
            access: DbAgentAccess::Rw,
            default: true,
            description: String::new(),
        };
        form.config.read_only = true; // set behind the setters' back
        let text = FormText {
            description: "  orders  ".into(),
            ..Default::default()
        };
        let agent = form.collect_agent(&text);
        assert_eq!(agent.access, DbAgentAccess::Ro);
        assert_eq!(agent.description, "orders");
        assert!(agent.default);
        assert!(form.read_only_is_best_effort() == (form.agent.access == DbAgentAccess::Ro));
        form.agent.access = DbAgentAccess::None;
        assert!(!form.collect_agent(&text).default);
        assert!(!form.read_only_is_best_effort());
    }
}
