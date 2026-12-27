//! The endpoint table: what each provider calls its own API, and where.
//!
//! A `const` row per provider, because the set is closed and compiled in — `ProviderId` says so.
//! Which *flows* a provider offers is not here: [`kubiq_proto::connectors::ProviderId::flows`]
//! already answers that, and two tables saying the same thing is one table that goes stale.
//!
//! The client id is `option_env!`, read at **compile time only**. A build either ships a
//! registered application or it does not; reading the environment at run time would let a user's
//! shell decide which application a flow authenticates as, which is a different question from
//! which account it logs in.

use kubiq_proto::connectors::{ConnectError, InstanceNeed, ProviderId, origin};
use serde_json::Value;

/// The providers this build ships a registered application for.
///
/// A compile-time fact — every `client_id` here is an `option_env!` — and the interface's only way
/// to know it, which is why it rides [`Message::Connections`](kubiq_proto::messages::Message)
/// rather than being guessed. A provider absent from this list has no browser flow until the user
/// registers an application.
pub fn bundled() -> Vec<ProviderId> {
    ProviderId::all()
        .iter()
        .copied()
        .filter(|provider| of(*provider).client_id.is_some())
        .collect()
}

/// One provider's endpoints, as this build knows them.
pub struct Provider {
    /// The API host for the provider's own cloud. Not always the web host — GitHub's API lives on
    /// `api.github.com` while its browser endpoints live on `github.com`.
    pub cloud_api: &'static str,
    /// The host a browser is sent to, and where the OAuth endpoints live.
    pub cloud_web: &'static str,
    /// What is appended to a self-hosted instance to reach its API. The cloud host already has it
    /// baked in, which is why the two are separate fields rather than one.
    pub api_base: &'static str,
    /// What a browser flow asks for, space separated as the specification wants it.
    pub scopes: &'static str,
    /// The endpoint that answers "who am I", under the API base.
    pub whoami: &'static str,
    /// Keys to look for in the whoami body, in order; the first present string wins. A body with
    /// none of them is not this product — which is how a Gitea URL typed into a GitLab connection
    /// fails at connect time rather than at first use.
    pub account_keys: &'static [&'static str],
    /// What the interface says above the paste field. Providers do not agree on a name for the
    /// thing, and the user is looking for the words their provider used.
    pub secret_prompt: &'static str,
    /// Browser endpoints, under the *web* root rather than the API base.
    pub authorize: &'static str,
    pub token: &'static str,
    /// Where a device flow starts. Empty for a provider with no device flow.
    pub device: &'static str,
    /// The application this build ships, if it ships one.
    pub client_id: Option<&'static str>,
}

const GITHUB: Provider = Provider {
    cloud_api: "https://api.github.com",
    cloud_web: "https://github.com",
    api_base: "/api/v3",
    scopes: "repo read:org read:user",
    whoami: "/user",
    account_keys: &["login"],
    secret_prompt: "Personal access token",
    authorize: "/login/oauth/authorize",
    token: "/login/oauth/access_token",
    device: "/login/device/code",
    client_id: option_env!("KUBIQ_OAUTH_GITHUB_CLIENT_ID"),
};

const GITLAB: Provider = Provider {
    cloud_api: "https://gitlab.com/api/v4",
    cloud_web: "https://gitlab.com",
    api_base: "/api/v4",
    scopes: "read_user api",
    whoami: "/user",
    account_keys: &["username"],
    secret_prompt: "Personal access token",
    authorize: "/oauth/authorize",
    token: "/oauth/token",
    device: "",
    client_id: option_env!("KUBIQ_OAUTH_GITLAB_CLIENT_ID"),
};

const GITEA: Provider = Provider {
    // Gitea ships no cloud, so the two cloud fields are never reached — `instance_need` is
    // `Required` and a connection without an instance is refused before either is read.
    cloud_api: "",
    cloud_web: "",
    api_base: "/api/v1",
    scopes: "read:user repo",
    whoami: "/user",
    account_keys: &["login", "username"],
    secret_prompt: "Access token",
    authorize: "/login/oauth/authorize",
    token: "/login/oauth/access_token",
    device: "",
    client_id: option_env!("KUBIQ_OAUTH_GITEA_CLIENT_ID"),
};

const AZURE_DEVOPS: Provider = Provider {
    cloud_api: "https://dev.azure.com",
    cloud_web: "https://app.vssps.visualstudio.com",
    api_base: "/_apis",
    scopes: "vso.profile vso.code",
    // Asked of an organization or a collection. It answers for a token of any scope, and it takes
    // no `api-version`: the resource is a preview one, which refuses a plain `7.0`.
    whoami: "/connectionData",
    // The first key is `connectionData`'s. The others are the profile service's.
    account_keys: &["providerDisplayName", "displayName", "emailAddress"],
    secret_prompt: "Personal access token",
    authorize: "/oauth2/authorize",
    token: "/oauth2/token",
    device: "",
    client_id: option_env!("KUBIQ_OAUTH_AZURE_DEVOPS_CLIENT_ID"),
};

const ATLASSIAN: Provider = Provider {
    cloud_api: "https://api.atlassian.com",
    cloud_web: "https://auth.atlassian.com",
    api_base: "",
    scopes: "read:jira-user offline_access",
    whoami: "/rest/api/3/myself",
    account_keys: &["displayName", "emailAddress"],
    secret_prompt: "API token",
    authorize: "/authorize",
    token: "/oauth/token",
    device: "",
    client_id: option_env!("KUBIQ_OAUTH_ATLASSIAN_CLIENT_ID"),
};

const GOOGLE: Provider = Provider {
    cloud_api: "https://www.googleapis.com",
    cloud_web: "https://accounts.google.com",
    api_base: "",
    scopes: "openid email profile",
    whoami: "/oauth2/v3/userinfo",
    account_keys: &["email"],
    secret_prompt: "Access token",
    authorize: "/o/oauth2/v2/auth",
    token: "/o/oauth2/token",
    device: "/o/oauth2/device/code",
    client_id: option_env!("KUBIQ_OAUTH_GOOGLE_CLIENT_ID"),
};

/// Trello: one cloud, no browser flow, and a secret that is a **pair**.
///
/// `secret_prompt` says what to paste and in what shape, because there is one field and two
/// strings to put in it — the API key from `trello.com/power-ups/admin` and the token the
/// `trello.com/1/authorize` page prints, joined by a colon (`D183`). Nothing splits it here: the
/// task-source layer's Trello client does that at read time, which is the only place both halves
/// are needed at once.
///
/// The authorize and token endpoints are empty: Trello's is a page the user copies from rather
/// than a redirect, so there is no callback to register and `flows` offers only the paste.
const TRELLO: Provider = Provider {
    cloud_api: "https://api.trello.com",
    cloud_web: "https://trello.com",
    api_base: "",
    scopes: "read,write",
    whoami: "/1/members/me",
    account_keys: &["username", "fullName"],
    secret_prompt: "API key and token, as key:token",
    authorize: "",
    token: "",
    device: "",
    // No registered application: the user's own API key *is* the registration, which is what the
    // paste flow asks for.
    client_id: None,
};

/// Microsoft Entra ID: the v2 endpoints of one tenant, and Microsoft Graph for "who am I".
///
/// The browser endpoints sit under the tenant (`<cloud_web>/<tenant>/oauth2/v2.0/…`), so
/// [`web_url`] puts [`tenant`] between the host and the path. The scopes ask for a refresh token
/// and Graph's `User.Read` only. A resource (storage, Databricks) is asked for later, through
/// `refresh::token_for`, with the same refresh token.
const ENTRA: Provider = Provider {
    cloud_api: "https://graph.microsoft.com",
    cloud_web: "https://login.microsoftonline.com",
    api_base: "",
    scopes: "offline_access openid profile https://graph.microsoft.com/User.Read",
    whoami: "/v1.0/me",
    account_keys: &["userPrincipalName", "mail"],
    secret_prompt: "Access token",
    authorize: "/oauth2/v2.0/authorize",
    token: "/oauth2/v2.0/token",
    device: "/oauth2/v2.0/devicecode",
    client_id: option_env!("KUBIQ_OAUTH_ENTRA_CLIENT_ID"),
};

/// The tenant an Entra connection signs in to.
pub const DEFAULT_TENANT: &str = "organizations";

/// The tenant an instance names: [`DEFAULT_TENANT`] when empty, the trimmed text otherwise.
///
/// A tenant is a GUID, a domain, `organizations` or `common`, so anything beyond letters, digits,
/// `.`, `-` and `_` is [`ConnectError::BadInstance`]. A URL is refused here: it would put a second
/// host into the endpoint.
pub fn tenant(instance: Option<&str>) -> Result<&str, ConnectError> {
    let tenant = instance.map(str::trim).filter(|text| !text.is_empty());
    let Some(tenant) = tenant else {
        return Ok(DEFAULT_TENANT);
    };
    let valid = tenant
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    if valid {
        Ok(tenant)
    } else {
        Err(ConnectError::BadInstance)
    }
}

/// The row for a provider.
pub fn of(provider: ProviderId) -> &'static Provider {
    match provider {
        ProviderId::Github => &GITHUB,
        ProviderId::Gitlab => &GITLAB,
        ProviderId::Gitea => &GITEA,
        ProviderId::AzureDevops => &AZURE_DEVOPS,
        ProviderId::Atlassian => &ATLASSIAN,
        ProviderId::Google => &GOOGLE,
        ProviderId::Trello => &TRELLO,
        ProviderId::Entra => &ENTRA,
    }
}

/// The instance, when it is a server of the user's own. `None` is the provider's cloud, whether no
/// address was given or the address is one inside the cloud, such as an Azure DevOps organization.
///
/// The sign-in endpoints and the application registrations follow this answer: every address in
/// the cloud signs in at the cloud's one web host.
pub fn own_server(provider: ProviderId, instance: Option<&str>) -> Option<&str> {
    instance.filter(|_| !provider.in_cloud(instance))
}

/// An API URL under `instance`, or under the provider's cloud when there is none.
///
/// The instance is *joined*, never rebuilt: an on-premises GitLab under `example.com/gitlab` keeps
/// its path, and a URL reconstructed from a host name would lose it. One trailing slash is trimmed
/// so `https://x/gitlab` and `https://x/gitlab/` are the same address.
///
/// Something that is not an absolute `http`/`https` URL is [`ConnectError::BadInstance`] here,
/// which is the earliest a bare host name typed into the instance field can be refused.
pub fn api_url(
    provider: ProviderId,
    instance: Option<&str>,
    path: &str,
) -> Result<String, ConnectError> {
    let row = of(provider);
    if provider.instance_need() == InstanceNeed::Tenant {
        tenant(instance)?;
        return Ok(format!("{}{path}", row.cloud_api));
    }
    // `https://github.com` typed as the address is the cloud, and its API has a host of its own.
    let instance = instance.filter(|address| {
        !(provider.in_cloud(instance) && origin(address) == origin(row.cloud_web))
    });
    Ok(match instance {
        Some(instance) => format!("{}{}{path}", root(instance)?, row.api_base),
        None => format!("{}{path}", row.cloud_api),
    })
}

/// A URL at the instance root — the OAuth endpoints, which do not live under the API base. For a
/// tenant provider the root is the cloud's web host and the tenant. For an address inside the
/// cloud it is the cloud's web host.
pub fn web_url(
    provider: ProviderId,
    instance: Option<&str>,
    path: &str,
) -> Result<String, ConnectError> {
    if provider.instance_need() == InstanceNeed::Tenant {
        return Ok(format!(
            "{}/{}{path}",
            of(provider).cloud_web,
            tenant(instance)?
        ));
    }
    Ok(match own_server(provider, instance) {
        Some(instance) => format!("{}{path}", root(instance)?),
        None => format!("{}{path}", of(provider).cloud_web),
    })
}

/// The origin a certificate is pinned against for this connection — the instance's, or the cloud
/// API host's.
pub fn instance_origin(
    provider: ProviderId,
    instance: Option<&str>,
) -> Result<String, ConnectError> {
    if provider.instance_need() == InstanceNeed::Tenant {
        tenant(instance)?;
        return origin(of(provider).cloud_api).ok_or(ConnectError::BadInstance);
    }
    match instance {
        Some(instance) => origin(instance).ok_or(ConnectError::BadInstance),
        None => origin(of(provider).cloud_api).ok_or(ConnectError::BadInstance),
    }
}

/// The provider's own display name for the identity, out of a whoami body.
///
/// `None` means the body is not this product's: every row names at least one key, so a body that
/// has none of them answered something else. Azure DevOps nests the identity one level down.
pub fn account_name(provider: ProviderId, body: &Value) -> Option<String> {
    let body = match provider {
        ProviderId::AzureDevops => body.get("authenticatedUser").unwrap_or(body),
        _ => body,
    };
    of(provider)
        .account_keys
        .iter()
        .find_map(|key| body.get(key)?.as_str())
        .map(str::to_string)
}

/// What the user typed, validated and with one trailing slash off.
fn root(instance: &str) -> Result<&str, ConnectError> {
    origin(instance).ok_or(ConnectError::BadInstance)?;
    Ok(instance.strip_suffix('/').unwrap_or(instance))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entra_endpoint_sits_under_the_tenant() {
        assert_eq!(
            web_url(ProviderId::Entra, None, ENTRA.token).unwrap(),
            "https://login.microsoftonline.com/organizations/oauth2/v2.0/token"
        );
        assert_eq!(
            web_url(
                ProviderId::Entra,
                Some(" contoso.onmicrosoft.com "),
                ENTRA.device
            )
            .unwrap(),
            "https://login.microsoftonline.com/contoso.onmicrosoft.com/oauth2/v2.0/devicecode"
        );
        assert_eq!(
            api_url(ProviderId::Entra, Some("common"), ENTRA.whoami).unwrap(),
            "https://graph.microsoft.com/v1.0/me"
        );
        assert_eq!(
            instance_origin(ProviderId::Entra, Some("common")).unwrap(),
            "https://graph.microsoft.com"
        );
        // A URL or a path is not a tenant: it would put another host into the endpoint.
        assert_eq!(
            web_url(ProviderId::Entra, Some("https://evil.example"), ENTRA.token),
            Err(ConnectError::BadInstance)
        );
        assert_eq!(tenant(Some("a/b")), Err(ConnectError::BadInstance));
    }
}
