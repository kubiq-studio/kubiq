//! A connection's token as a git credential, lent to the connection's own host and to no other.
//!
//! A clone address, a remote of a repository and a redirect all come from outside. So the address
//! is compared with the connection before the token is offered, the callback compares again, and a
//! call that carries a token follows no redirect.

use git2::{Cred, FetchOptions, PushOptions, RemoteCallbacks, RemoteRedirect};
use kubiq_proto::connectors::{Connection, ProviderId, origin};

use crate::connectors::providers;
use crate::connectors::store::Store;
use crate::git::auth::remote_auth;
use crate::settings::Settings;

/// Whether `url` is on the host that `connection` signs in to: the same scheme, host and port.
pub fn is_own_host(connection: &Connection, url: &str) -> bool {
    // Two URL parsers can disagree about these, and the one that decides here is not the one that
    // connects.
    if url.contains(['\\', ' ']) || url.chars().any(char::is_control) {
        return false;
    }
    let Some(at) = authority_is_plain(url).then(|| origin(url)).flatten() else {
        return false;
    };
    let provider = connection.provider;
    if let Some(own) = providers::own_server(provider, connection.instance.as_deref()) {
        return origin(own).as_deref() == Some(at.as_str());
    }
    match provider {
        ProviderId::Github => at == "https://github.com",
        ProviderId::Gitlab => at == "https://gitlab.com",
        // One organization has two addresses: `dev.azure.com/contoso` and
        // `contoso.visualstudio.com`.
        ProviderId::AzureDevops => {
            at == "https://dev.azure.com"
                || organization(connection.instance.as_deref())
                    .is_some_and(|name| at == format!("https://{name}.visualstudio.com"))
        }
        _ => false,
    }
}

/// At most one `@`, before the host.
fn authority_is_plain(url: &str) -> bool {
    url.split_once("://").is_some_and(|(_, rest)| {
        rest.split(['/', '?', '#'])
            .next()
            .is_some_and(|authority| authority.matches('@').count() <= 1)
    })
}

/// The organization that an Azure DevOps address names.
fn organization(instance: Option<&str>) -> Option<String> {
    let (_, rest) = instance?.split_once("://")?;
    let mut parts = rest.split('/');
    let host = parts.next()?.to_ascii_lowercase();
    match host.strip_suffix(".visualstudio.com") {
        Some(name) => Some(name.to_string()),
        None => parts
            .next()
            .filter(|name| !name.is_empty())
            .map(str::to_ascii_lowercase),
    }
}

/// The user and the password that a token is sent as, in the provider's own convention.
pub fn credential(provider: ProviderId, token: String) -> (String, String) {
    match provider {
        ProviderId::Github => ("x-access-token".to_string(), token),
        ProviderId::Gitlab => ("oauth2".to_string(), token),
        // Any user name does. A personal access token and an Entra token are both the password.
        ProviderId::AzureDevops => ("kubiq".to_string(), token),
        _ => (token, "x-oauth-basic".to_string()),
    }
}

/// What one git call to one address signs in with.
pub enum Lent {
    /// The user's own ssh keys and git credential helper.
    Own,
    /// The token of a connection, for its own host.
    Token {
        connection: Box<Connection>,
        token: String,
    },
}

impl Lent {
    /// The token of `connection` when `url` is an http address on its host. Every other address
    /// uses what the user's own git would use.
    pub fn to(settings: &Settings, store: &Store, connection: &Connection, url: &str) -> Self {
        if !is_own_host(connection, url) {
            return Lent::Own;
        }
        // Refreshed first when it is about to expire (`crate::connectors::refresh`).
        match crate::connectors::refresh::access_token(settings, store, connection) {
            Some(token) => Lent::Token {
                connection: Box::new(connection.clone()),
                token,
            },
            None => Lent::Own,
        }
    }

    pub fn callbacks(&self) -> RemoteCallbacks<'static> {
        let Lent::Token { connection, token } = self else {
            return remote_auth();
        };
        let connection = connection.clone();
        let mut offer = Some(credential(connection.provider, token.clone()));
        let mut callbacks = RemoteCallbacks::new();
        callbacks.credentials(move |url, _, _| {
            // Offered once: libgit2 asks again after a refusal, and the answer would be the same.
            match offer.take().filter(|_| is_own_host(&connection, url)) {
                Some((user, secret)) => Cred::userpass_plaintext(&user, &secret),
                None => Err(git2::Error::new(
                    git2::ErrorCode::Auth,
                    git2::ErrorClass::Http,
                    "the connection's token was refused",
                )),
            }
        });
        callbacks
    }

    fn redirects(&self) -> RemoteRedirect {
        match self {
            Lent::Own => RemoteRedirect::Initial,
            Lent::Token { .. } => RemoteRedirect::None,
        }
    }

    pub fn fetch_options(&self, callbacks: RemoteCallbacks<'static>) -> FetchOptions<'static> {
        let mut options = FetchOptions::new();
        options.remote_callbacks(callbacks);
        options.follow_redirects(self.redirects());
        options
    }

    pub fn push_options(&self, callbacks: RemoteCallbacks<'static>) -> PushOptions<'static> {
        let mut options = PushOptions::new();
        options.remote_callbacks(callbacks);
        options.follow_redirects(self.redirects());
        options
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubiq_proto::connectors::AuthKind;
    use kubiq_proto::ids::ConnectionId;

    fn connection(provider: ProviderId, instance: Option<&str>) -> Connection {
        Connection {
            id: ConnectionId::generate(),
            provider,
            label: String::new(),
            instance: instance.map(str::to_string),
            auth: AuthKind::Token,
            scopes: Vec::new(),
            account: String::new(),
            client_id: None,
            oauth_app: None,
            via: None,
            own_cli: false,
        }
    }

    #[test]
    fn a_token_goes_to_its_own_host_only() {
        let github = connection(ProviderId::Github, None);
        assert!(is_own_host(&github, "https://github.com/a/b.git"));
        assert!(is_own_host(&github, "https://ada@github.com:443/a/b"));
        for other in [
            "http://github.com/a/b",
            "https://github.com:8443/a/b",
            "https://github.com.evil.example/a/b",
            "https://evil.example/github.com",
            "https://github.com@evil.example/a",
            "https://evil.example\\@github.com/a",
            "https://a@evil.example@github.com/a",
            "git@github.com:a/b.git",
            "ssh://git@github.com/a/b",
        ] {
            assert!(!is_own_host(&github, other), "{other}");
        }
        let server = connection(ProviderId::Github, Some("https://git.example.com:8443/"));
        assert!(is_own_host(&server, "https://git.example.com:8443/a/b"));
        assert!(!is_own_host(&server, "https://git.example.com/a/b"));
        assert!(!is_own_host(&server, "https://github.com/a/b"));

        let devops = connection(
            ProviderId::AzureDevops,
            Some("https://dev.azure.com/contoso"),
        );
        assert!(is_own_host(
            &devops,
            "https://contoso@dev.azure.com/contoso/Shop/_git/web"
        ));
        assert!(is_own_host(
            &devops,
            "https://contoso.visualstudio.com/Shop/_git/web"
        ));
        assert!(!is_own_host(
            &devops,
            "https://fabrikam.visualstudio.com/Shop/_git/web"
        ));
    }
}
