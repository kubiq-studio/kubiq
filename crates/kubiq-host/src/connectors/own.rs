//! The connections as an extension handler reaches them ([`crate::ext::Ctx::connections`]).
//!
//! An edition that signs a connection in by a tool of its own has the record made here, so it is
//! an ordinary Entra connection to every consumer: the object stores, Databricks, Cosmos DB and
//! Azure DevOps pick it in their forms and redeem it through [`refresh::token_for`]. Only a
//! connection that owns its CLI sign-in ([`Connection::own_cli`]) can be changed from here.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use kubiq_proto::connectors::{AuthKind, Connection, ProviderId};
use kubiq_proto::ids::ConnectionId;
use kubiq_proto::messages::Message;

use super::refresh::{self, TokenError};
use super::store::Store;
use super::{announcement, http, providers};
use crate::settings::Settings;

/// A handle on the connections that own a CLI sign-in. Cheap to clone, and a worker thread may
/// keep it.
#[derive(Clone)]
pub struct OwnSignIns {
    settings: Arc<Settings>,
    store: Arc<Store>,
}

impl OwnSignIns {
    pub fn new(settings: Arc<Settings>, store: Arc<Store>) -> Self {
        Self { settings, store }
    }

    /// The connections that own a CLI sign-in, in the order they were made.
    pub fn own_cli(&self) -> Vec<Connection> {
        let mut held = self.settings.host().connections;
        held.retain(|connection| connection.own_cli);
        held
    }

    /// One of them, while it exists.
    pub fn get(&self, id: ConnectionId) -> Option<Connection> {
        self.own_cli().into_iter().find(|held| held.id == id)
    }

    /// Write a signed-out connection down, for `tenant` (empty: the tenant of whoever signs in).
    /// The answer carries what every window must be told.
    pub fn add(&self, label: &str, tenant: &str) -> Result<(Connection, Vec<Message>), String> {
        let label = label.trim();
        if label.is_empty() {
            return Err("a connection needs a name".to_string());
        }
        let tenant = Some(tenant.trim()).filter(|tenant| !tenant.is_empty());
        // A leading dash would be read as an option by the CLI.
        if tenant.is_some_and(|tenant| tenant.starts_with('-'))
            || providers::tenant(tenant).is_err()
        {
            return Err("a tenant is an id or a domain, such as contoso.com".to_string());
        }
        let connection = Connection {
            id: ConnectionId::generate(),
            provider: ProviderId::Entra,
            label: label.to_string(),
            instance: tenant.map(str::to_string),
            auth: AuthKind::Cli,
            scopes: Vec::new(),
            account: String::new(),
            client_id: None,
            oauth_app: None,
            via: None,
            own_cli: true,
        };
        let mut taken = false;
        let host = self.settings.update_host(|host| {
            taken = host
                .connections
                .iter()
                .any(|held| held.own_cli && held.label == connection.label);
            if !taken {
                host.connections.push(connection.clone());
            }
        })?;
        if taken {
            return Err(format!("a connection called '{label}' already exists"));
        }
        Ok((connection, announcement(&host, &self.store).into()))
    }

    /// Note who `id` is signed in as. Nothing to tell anybody when it is unchanged.
    pub fn set_account(&self, id: ConnectionId, account: &str) -> Result<Vec<Message>, String> {
        if self.get(id).is_none_or(|held| held.account == account) {
            return Ok(Vec::new());
        }
        let host = self.settings.update_host(|host| {
            if let Some(held) = host.connections.iter_mut().find(|held| held.id == id) {
                held.account = account.to_string();
            }
        })?;
        Ok(announcement(&host, &self.store).into())
    }

    /// The CLI folder of `id`, made when it is missing, and readable by this user only.
    pub fn cli_home(&self, id: ConnectionId) -> Result<PathBuf, String> {
        let home = self
            .store
            .cli_home(id)
            .ok_or("this host keeps no CLI folders")?;
        private_dir(&home).map_err(|error| format!("the CLI folder was not made: {error}"))?;
        Ok(home)
    }

    /// The sign-in of `id` may have changed: the tokens cached for it are dropped.
    pub fn forget_tokens(&self, id: ConnectionId) {
        refresh::forget(id);
    }

    /// A token of `connection` for `resource`. Blocking: a worker thread's call.
    pub fn token(&self, connection: &Connection, resource: &str) -> Result<String, TokenError> {
        refresh::token_for(&self.settings, &self.store, connection, resource)
    }

    /// Ask Microsoft Graph who `token` (a token for [`refresh::GRAPH`]) belongs to: the one check
    /// that reaches the service. Blocking: a worker thread's call.
    pub fn graph_account(&self, token: &str) -> Result<String, String> {
        let row = providers::of(ProviderId::Entra);
        let url = providers::api_url(ProviderId::Entra, None, row.whoami)
            .map_err(|error| format!("{error:?}"))?;
        let body = http::get_json(None, &url, Some(token)).map_err(|error| format!("{error:?}"))?;
        providers::account_name(ProviderId::Entra, &body)
            .ok_or_else(|| "Microsoft Graph named no account".to_string())
    }
}

fn private_dir(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connectors::{Connectors, status};
    use kubiq_proto::messages::LoginStatus;

    fn connectors(root: &Path) -> (Connectors, Arc<Settings>) {
        let settings = Arc::new(Settings::open(Box::new(
            crate::store::file::FileSettingsStore::new(root.to_path_buf()),
        )));
        (Connectors::new(settings.clone(), root), settings)
    }

    #[test]
    fn a_connection_keeps_its_own_cli_folder_and_loses_it_when_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let (connectors, settings) = connectors(dir.path());
        let reach = connectors.own_sign_ins();
        let (one, told) = reach.add(" work ", "contoso.com").unwrap();
        assert_eq!((one.label.as_str(), told.len()), ("work", 2));
        let (two, _) = reach.add("client", "").unwrap();
        assert_eq!(two.instance, None);
        let home = reach.cli_home(one.id).unwrap();
        assert_ne!(home, reach.cli_home(two.id).unwrap());
        assert!(home.starts_with(dir.path()));

        // A flow of the host would renew it as the user's own sign-in.
        let renews =
            |tenant| crate::connectors::renews(&settings.host(), one.id, ProviderId::Entra, tenant);
        assert!(renews(Some("contoso.com")).is_err());

        let store = connectors.store();
        let read = || status(&settings.host(), &store, &one, 0);
        assert_eq!(read(), LoginStatus::Missing);
        // As the CLI writes it: a byte order mark first.
        let profile = "\u{feff}{\"subscriptions\": [{\"id\": \"s\"}]}";
        std::fs::write(home.join("azureProfile.json"), profile).unwrap();
        assert_eq!(read(), LoginStatus::Unknown);
        std::fs::write(home.join("azureProfile.json"), "{\"subscriptions\": []}").unwrap();
        assert_eq!(read(), LoginStatus::Missing);

        connectors.delete(one.id);
        assert!(reach.get(one.id).is_none());
        // The folder goes on a thread of its own.
        for _ in 0..200 {
            if !home.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!home.exists());
        assert!(reach.cli_home(two.id).unwrap().exists());
    }

    #[test]
    fn a_name_is_needed_and_unique_and_a_tenant_is_no_url_and_no_option() {
        let dir = tempfile::tempdir().unwrap();
        let (connectors, _) = connectors(dir.path());
        let reach = connectors.own_sign_ins();
        assert!(reach.add("  ", "").is_err());
        assert!(reach.add("a", "https://evil.example").is_err());
        assert!(reach.add("a", "--debug").is_err());
        reach.add("a", "").unwrap();
        assert!(reach.add("a", "").is_err());
        assert_eq!(reach.own_cli().len(), 1);
    }
}
