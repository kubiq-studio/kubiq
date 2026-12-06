//! `am mcp` subcommands: manage the MCP servers of a catalog layer, import pasted configs,
//! search the official MCP registry, sign in to a remote server that needs OAuth, and bridge a
//! harness to it with the stored grant (`D247`): `am mcp bridge` holds the grant itself, and
//! `am mcp relay` reaches the bridge that the parent `am` hosts for a run.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::PathBuf;

use anyhow::{Result, anyhow, bail};
use clap::{Parser, Subcommand};

use super::skill::LayerArgs;
use crate::config::{McpServer, McpTransport};
use crate::mcp::oauth::relay::RelayHost;
use crate::registry::{
    CatalogStore, McpEntry, McpExpose, McpRegistryClient, ParamKind, Registry, parse_mcp_config,
};

/// `am mcp` argument parser.
#[derive(Debug, Parser)]
#[command(name = "am-mcp", disable_help_flag = false)]
struct McpArgs {
    #[command(flatten)]
    layer: LayerArgs,
    #[command(subcommand)]
    command: McpCommand,
}

/// Subcommands for `am mcp`.
#[derive(Debug, Subcommand)]
enum McpCommand {
    /// List the MCP servers of the layer.
    #[command(name = "ls")]
    List,
    /// Add a server: `add <id> -- <command> [args..]` (local) or `add <id> --url <url>` (remote).
    Add {
        /// The server id.
        id: String,
        /// Remote server URL.
        #[arg(long, conflicts_with = "command")]
        url: Option<String>,
        /// The remote server speaks SSE instead of streamable HTTP.
        #[arg(long, requires = "url")]
        sse: bool,
        /// Environment variable for a local server, `KEY=VALUE` (repeatable).
        #[arg(long = "env")]
        env: Vec<String>,
        /// HTTP header for a remote server, `KEY=VALUE` or `KEY: VALUE` (repeatable).
        #[arg(long = "header")]
        headers: Vec<String>,
        /// One line about what the server is for.
        #[arg(long)]
        description: Option<String>,
        /// The command and its arguments, after `--`.
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// Import servers from a pasted config (any harness's format; `-` reads stdin).
    Import {
        /// File to read, or `-`.
        file: String,
        /// Id for a config holding one unnamed server.
        #[arg(long)]
        id: Option<String>,
        /// Prefix for every imported id.
        #[arg(long)]
        id_prefix: Option<String>,
    },
    /// Remove a server.
    Rm {
        /// The server id.
        id: String,
    },
    /// Sign in to a remote server that needs OAuth, and keep the grant.
    Login {
        /// The server id.
        id: String,
        /// Read the redirect URL from stdin instead of waiting on the loopback listener (for a
        /// browser on another machine).
        #[arg(long)]
        paste: bool,
        /// Accept a credentials engine that keeps secrets in plain text (`files`, `keychain`).
        #[arg(long)]
        insecure_store: bool,
        /// Read the secret of the configured `oauth.client_id` from the first line of stdin. It
        /// is kept in the grant, never on the command line.
        #[arg(long)]
        client_secret_stdin: bool,
        /// The HTTPS URL of a client id metadata document you publish. Used as the client id
        /// when the authorization server accepts such documents.
        #[arg(long)]
        client_metadata_url: Option<String>,
    },
    /// Remove the stored grant of a server.
    Logout {
        /// The server id.
        id: String,
    },
    /// Show the sign-in state of one remote server, or of every remote server of the layer.
    Status {
        /// The server id.
        id: Option<String>,
    },
    /// Relay stdio JSON-RPC to a remote server with the stored grant. The server URL comes
    /// from `AM_MCP_BRIDGE_URL` when it is set, else from the catalog layer.
    Bridge {
        /// The server id.
        id: String,
        /// The server at `AM_MCP_BRIDGE_URL` speaks the legacy SSE transport.
        #[arg(long)]
        sse: bool,
    },
    /// Relay stdio to the bridge the parent `am` hosts for this run (a harness starts this). The
    /// token comes from `AM_MCP_RELAY_TOKEN`.
    #[command(hide = true)]
    Relay {
        /// The server id.
        id: String,
        /// The loopback port of the parent's relay host.
        #[arg(long)]
        port: u16,
    },
    /// Search the official MCP registry.
    Search {
        /// Text to search for.
        query: String,
        /// Maximum number of servers.
        #[arg(long, default_value_t = 10)]
        limit: usize,
    },
}

/// Run an mcp subcommand, given argv AFTER the `mcp` word.
pub(super) fn run(args: &[String]) -> Result<()> {
    let args = if args.is_empty() {
        vec!["ls".to_string()]
    } else {
        args.to_vec()
    };
    let args = McpArgs::try_parse_from(std::iter::once("am-mcp".to_string()).chain(args))?;
    // A relay reads no catalog, no settings and no store: it runs inside a confined run.
    if let McpCommand::Relay { id, port } = &args.command {
        return cmd_relay(id, *port);
    }
    // A bridge with a URL needs no catalog: `--mcp-json` servers have none.
    if let McpCommand::Bridge { id, sse } = &args.command
        && let Some(url) = std::env::var(BRIDGE_URL_ENV).ok().filter(|u| !u.is_empty())
    {
        return cmd_bridge(bridge_server(id, &url, *sse)?);
    }
    let store = args.layer.store()?;
    match args.command {
        McpCommand::List => cmd_list(&store),
        McpCommand::Add {
            id,
            url,
            sse,
            env,
            headers,
            description,
            command,
        } => {
            let server = build_server(&id, url, sse, &env, &headers, command)?;
            put(&store, server, description)?;
            println!("added MCP '{id}'");
            Ok(())
        }
        McpCommand::Import {
            file,
            id,
            id_prefix,
        } => cmd_import(&store, &file, id, id_prefix),
        McpCommand::Rm { id } => {
            store.remove_mcp(&id)?;
            println!("removed MCP '{id}'");
            Ok(())
        }
        McpCommand::Search { query, limit } => cmd_search(&query, limit),
        McpCommand::Login {
            id,
            paste,
            insecure_store,
            client_secret_stdin,
            client_metadata_url,
        } => cmd_login(
            &store,
            &id,
            LoginFlags {
                paste,
                insecure: insecure_store,
                secret_stdin: client_secret_stdin,
                metadata_url: client_metadata_url,
            },
        ),
        McpCommand::Bridge { id, .. } => cmd_bridge(remote(&store, &id)?.0),
        McpCommand::Relay { .. } => unreachable!("a relay returns above"),
        McpCommand::Logout { id } => cmd_logout(&store, &id),
        McpCommand::Status { id } => cmd_status(&store, id.as_deref()),
    }
}

/// The settings `am` runs with: discovered from the working directory, else the defaults.
pub(super) fn settings() -> Result<crate::settings::Settings> {
    let cwd = std::env::current_dir()?;
    Ok(crate::settings::resolve(&cwd)?
        .map(|(s, _)| s)
        .unwrap_or_default())
}

/// The remote server `id` of the layer, and its URL.
fn remote(store: &impl Registry, id: &str) -> Result<(McpServer, String)> {
    let entry = store
        .mcp(id)?
        .ok_or_else(|| anyhow!("no MCP server '{id}' in this catalog layer"))?;
    let url = match (entry.def.transport, &entry.def.url) {
        (McpTransport::Http | McpTransport::Sse, Some(url)) => url.clone(),
        _ => bail!("the MCP server '{id}' is not a remote server: it has no sign-in"),
    };
    Ok((entry.def, url))
}

/// Ask the system to open `url` in a browser. A failure is not an error: the URL is printed.
fn open_browser(url: &str) {
    let mut command = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", ""]);
        c
    } else {
        std::process::Command::new("xdg-open")
    };
    let _ = command
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

/// The flags of `am mcp login`.
struct LoginFlags {
    paste: bool,
    insecure: bool,
    secret_stdin: bool,
    metadata_url: Option<String>,
}

fn cmd_login(store: &impl Registry, id: &str, flags: LoginFlags) -> Result<()> {
    use crate::mcp::oauth::{self, GrantStore, LoginOptions, SecretGrantStore};

    let LoginFlags {
        paste,
        insecure,
        secret_stdin,
        metadata_url,
    } = flags;
    let (server, url) = remote(store, id)?;
    let client_secret = if secret_stdin {
        if server
            .oauth
            .as_ref()
            .and_then(|o| o.client_id.as_ref())
            .is_none()
        {
            bail!("--client-secret-stdin needs oauth.client_id in the configuration of '{id}'");
        }
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        let secret = line.trim().to_string();
        if secret.is_empty() {
            bail!("stdin gave no client secret");
        }
        Some(secret)
    } else {
        None
    };
    if let Some(u) = &metadata_url
        && !u.starts_with("https://")
    {
        bail!("--client-metadata-url must be an https URL");
    }
    let grants = SecretGrantStore::from_settings(&settings()?, insecure)?;
    let discovery = oauth::discover(&url, None)?;
    let options = LoginOptions {
        previous: grants.load(&discovery.resource)?,
        client_secret,
        cimd_client_id: metadata_url,
        ..LoginOptions::default()
    };
    let pending = oauth::begin(&server, &discovery, &options)?;
    println!("Open this URL to sign in to '{id}':");
    println!();
    println!("  {}", pending.authorize_url());
    println!();
    let grant = if paste {
        println!(
            "Then paste here the URL the browser went to (it starts with {}):",
            pending.redirect_uri()
        );
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        pending.finish_with_redirect(line.trim())?
    } else {
        open_browser(pending.authorize_url());
        println!("Waiting for the browser (5 minutes at most)...");
        pending.wait(std::time::Duration::from_secs(300), &|| false)?
    };
    grants.save(&grant)?;
    println!("signed in to MCP '{id}'");
    Ok(())
}

/// The environment variable that carries the HTTP headers of `am mcp bridge`, as a JSON object.
/// A header value then never lands in an argument list.
pub(super) const BRIDGE_HEADERS_ENV: &str = "AM_MCP_BRIDGE_HEADERS";

/// The environment variable that carries the server URL of `am mcp bridge`. A URL can hold a
/// key (`?api_key=`), so it never lands in an argument list.
pub(super) const BRIDGE_URL_ENV: &str = "AM_MCP_BRIDGE_URL";

/// The remote server of `am mcp bridge <id> [--sse]` with [`BRIDGE_URL_ENV`], with the headers
/// of [`BRIDGE_HEADERS_ENV`].
fn bridge_server(id: &str, url: &str, sse: bool) -> Result<McpServer> {
    let headers = match std::env::var(BRIDGE_HEADERS_ENV) {
        Ok(text) if !text.trim().is_empty() => serde_json::from_str(&text)
            .map_err(|e| anyhow!("{BRIDGE_HEADERS_ENV} is not a JSON object of strings: {e}"))?,
        _ => BTreeMap::new(),
    };
    Ok(McpServer {
        id: id.to_string(),
        transport: if sse {
            McpTransport::Sse
        } else {
            McpTransport::Http
        },
        command: None,
        args: vec![],
        env: BTreeMap::new(),
        url: Some(url.to_string()),
        headers,
        oauth: None,
    })
}

/// The remote servers of `mcps` that need the bridge: each one with `oauth` configuration or a
/// stored grant. `has_grant` answers from the local store only, with no network request.
fn oauth_servers(mcps: &[crate::spec::McpRef], has_grant: &dyn Fn(&str) -> bool) -> Vec<McpServer> {
    use crate::spec::McpRef;

    mcps.iter()
        .filter_map(|entry| match entry {
            McpRef::Catalog(server) | McpRef::Inline(server) => Some(server),
            _ => None,
        })
        .filter(|server| server.transport != McpTransport::Stdio)
        .filter(|server| {
            server
                .url
                .as_deref()
                .is_some_and(|url| server.oauth.is_some() || has_grant(url))
        })
        .cloned()
        .collect()
}

/// Route every remote server of `mcps` that has `oauth` configuration or a stored grant through
/// a bridge that this process hosts for the run (`D247`).
///
/// `start` starts the [`RelayHost`] for those servers. Each one becomes the stdio server
/// `exe mcp relay <id> --port <port>`, with the host's token in
/// [`RELAY_TOKEN_ENV`](crate::mcp::oauth::relay::RELAY_TOKEN_ENV). The server keeps its id. Its
/// URL, its headers and the grant stay in this process: a confined run gets no grant store and
/// no refresh token, and no URL or token of the server lands in a shared home. Returns the host,
/// which must live as long as the run, or `None` when no server needs it.
pub(super) fn relay_oauth_servers(
    mcps: &mut [crate::spec::McpRef],
    exe: &std::path::Path,
    has_grant: &dyn Fn(&str) -> bool,
    start: &dyn Fn(Vec<McpServer>) -> crate::Result<RelayHost>,
) -> Result<Option<RelayHost>> {
    use crate::mcp::oauth::relay::RELAY_TOKEN_ENV;
    use crate::spec::McpRef;

    let servers = oauth_servers(mcps, has_grant);
    if servers.is_empty() {
        return Ok(None);
    }
    let ids: Vec<String> = servers.iter().map(|s| s.id.clone()).collect();
    let host = start(servers)?;
    for entry in mcps.iter_mut() {
        let (McpRef::Catalog(server) | McpRef::Inline(server)) = entry else {
            continue;
        };
        if server.transport == McpTransport::Stdio || !ids.contains(&server.id) {
            continue;
        }
        *server = McpServer {
            id: server.id.clone(),
            transport: McpTransport::Stdio,
            command: Some(exe.to_string_lossy().into_owned()),
            args: vec![
                "mcp".to_string(),
                "relay".to_string(),
                server.id.clone(),
                "--port".to_string(),
                host.port().to_string(),
            ],
            env: BTreeMap::from([(RELAY_TOKEN_ENV.to_string(), host.token().to_string())]),
            url: None,
            headers: BTreeMap::new(),
            oauth: None,
        };
    }
    Ok(Some(host))
}

/// The local grant store of `settings`. When it cannot be opened, an empty store in memory:
/// each request then gets the sign-in error and never waits.
pub(super) fn open_grants(
    settings: &crate::settings::Settings,
) -> std::sync::Arc<dyn crate::mcp::oauth::GrantStore> {
    use crate::credentials::MemorySecretStore;
    use crate::mcp::oauth::SecretGrantStore;
    use std::sync::Arc;

    match SecretGrantStore::from_settings(settings, true) {
        Ok(store) => Arc::new(store),
        Err(e) => {
            tracing::warn!(reason = %format!("{e:#}"), "the MCP grant store is not available");
            Arc::new(SecretGrantStore::new(
                Box::new(MemorySecretStore::new()),
                std::env::temp_dir().join("am-mcp-auth"),
            ))
        }
    }
}

/// Whether the local grant store holds a grant for the server at a URL. A store that cannot be
/// opened holds none.
pub(super) fn stored_grant_lookup(
    settings: &crate::settings::Settings,
) -> Box<dyn Fn(&str) -> bool> {
    use crate::mcp::oauth::{SecretGrantStore, find_grant};

    match SecretGrantStore::from_settings(settings, true) {
        Ok(store) => Box::new(move |url| find_grant(&store, url).ok().flatten().is_some()),
        Err(_) => Box::new(|_| false),
    }
}

/// Bridge stdio to `server` with its stored grant.
fn cmd_bridge(server: McpServer) -> Result<()> {
    use crate::mcp::oauth::bridge;

    let settings = settings().unwrap_or_default();
    bridge::run(
        &server,
        open_grants(&settings),
        std::io::BufReader::new(std::io::stdin()),
        std::io::stdout(),
    )
}

/// Relay stdio to the parent's relay host on `port`, for the server `id`.
fn cmd_relay(id: &str, port: u16) -> Result<()> {
    use crate::mcp::oauth::relay::{RELAY_TOKEN_ENV, relay};

    let token = std::env::var(RELAY_TOKEN_ENV)
        .map_err(|_| anyhow!("{RELAY_TOKEN_ENV} is not set: `am mcp relay` is started by `am`"))?;
    relay(port, id, &token, std::io::stdin(), std::io::stdout())
}

fn cmd_logout(store: &impl Registry, id: &str) -> Result<()> {
    use crate::mcp::oauth::{self, GrantStore, SecretGrantStore};

    let (_, url) = remote(store, id)?;
    let grants = SecretGrantStore::from_settings(&settings()?, true)?;
    match oauth::find_grant(&grants, &url)? {
        Some(grant) => {
            grants.delete(&grant.resource)?;
            println!("signed out of MCP '{id}'");
        }
        None => println!("MCP '{id}' has no stored sign-in"),
    }
    Ok(())
}

fn cmd_status(store: &impl Registry, id: Option<&str>) -> Result<()> {
    use crate::mcp::oauth::{self, GrantState, SecretGrantStore};

    let grants = SecretGrantStore::from_settings(&settings()?, true)?;
    let servers: Vec<(String, String)> = match id {
        Some(id) => vec![(id.to_string(), remote(store, id)?.1)],
        None => store
            .mcps()?
            .into_iter()
            .filter(|m| m.def.transport != McpTransport::Stdio)
            .filter_map(|m| Some((m.id, m.def.url?)))
            .collect(),
    };
    if servers.is_empty() {
        println!("(no remote MCP servers)");
    }
    let now = oauth::now_ms();
    for (id, url) in servers {
        let state = oauth::find_grant(&grants, &url)?.map_or(GrantState::Missing, |g| g.state(now));
        let word = match state {
            GrantState::SignedIn => "signed in",
            GrantState::Expired => "expired",
            GrantState::Missing => "missing",
        };
        println!("  {id}  {word}  {url}");
    }
    Ok(())
}

/// Split `KEY=VALUE` (or `KEY: VALUE` when `colon`) at its first separator.
fn split_kv(s: &str, colon: bool) -> Result<(String, String)> {
    let at = s
        .find(|c| c == '=' || (colon && c == ':'))
        .ok_or_else(|| anyhow!("expected KEY=VALUE, got '{s}'"))?;
    Ok((s[..at].trim().to_string(), s[at + 1..].trim().to_string()))
}

fn kv_map(items: &[String], colon: bool) -> Result<BTreeMap<String, String>> {
    items.iter().map(|s| split_kv(s, colon)).collect()
}

fn build_server(
    id: &str,
    url: Option<String>,
    sse: bool,
    env: &[String],
    headers: &[String],
    mut command: Vec<String>,
) -> Result<McpServer> {
    let mut server = McpServer {
        id: id.to_string(),
        transport: McpTransport::Stdio,
        command: None,
        args: vec![],
        env: kv_map(env, false)?,
        url: None,
        headers: kv_map(headers, true)?,
        oauth: None,
    };
    match url {
        Some(url) => {
            server.transport = if sse {
                McpTransport::Sse
            } else {
                McpTransport::Http
            };
            server.url = Some(url);
        }
        None if command.is_empty() => {
            bail!("give a command after `--`, or --url for a remote server")
        }
        None => {
            server.command = Some(command.remove(0));
            server.args = command;
        }
    }
    Ok(server)
}

fn put(store: &impl CatalogStore, server: McpServer, description: Option<String>) -> Result<()> {
    store.put_mcp(&McpEntry {
        id: server.id.clone(),
        def: server,
        expose: McpExpose::Tools,
        summary: None,
        description,
    })
}

fn endpoint(s: &McpServer) -> String {
    match (&s.command, &s.url) {
        (Some(cmd), _) => std::iter::once(cmd.as_str())
            .chain(s.args.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" "),
        (_, Some(url)) => url.clone(),
        _ => "(no command or url)".to_string(),
    }
}

fn cmd_list(store: &impl Registry) -> Result<()> {
    let mcps = store.mcps()?;
    if mcps.is_empty() {
        println!("(no MCP servers)");
    }
    for m in mcps {
        let t = format!("{:?}", m.def.transport).to_lowercase();
        println!("  {}  [{t}] {}", m.id, endpoint(&m.def));
    }
    Ok(())
}

fn cmd_import(
    store: &impl CatalogStore,
    file: &str,
    id: Option<String>,
    prefix: Option<String>,
) -> Result<()> {
    let text = if file == "-" {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s)?;
        s
    } else {
        std::fs::read_to_string(PathBuf::from(file))?
    };
    let servers = parse_mcp_config(&text)?;
    let prefix = prefix.unwrap_or_default();
    for mut s in servers {
        if s.id.is_empty() {
            s.id = id
                .clone()
                .ok_or_else(|| anyhow!("the config holds one unnamed server: give it an --id"))?;
        }
        s.id = format!("{prefix}{}", s.id);
        let id = s.id.clone();
        put(store, s, None)?;
        println!("imported MCP '{id}'");
    }
    Ok(())
}

fn cmd_search(query: &str, limit: usize) -> Result<()> {
    let (servers, next) = McpRegistryClient::default().search(query, limit, None)?;
    if servers.is_empty() {
        println!("(no matches)");
    }
    for s in servers {
        println!(
            "{}  {}",
            s.name,
            s.version
                .as_deref()
                .map(|v| format!("v{v}"))
                .unwrap_or_default()
        );
        if let Some(d) = &s.description {
            println!("    {}", super::skill::short(d));
        }
        for (i, o) in s.options.iter().enumerate() {
            println!("    [{}] {}: {}", i + 1, o.label, endpoint(&o.server));
            for p in &o.params {
                let kind = match p.kind {
                    ParamKind::Env => "env",
                    ParamKind::Header => "header",
                    ParamKind::Arg => "arg",
                };
                let flags = format!(
                    "{}{}",
                    if p.required { " required" } else { "" },
                    if p.secret { " secret" } else { "" }
                );
                println!("          {kind} {}{flags}", p.name);
            }
        }
    }
    if next.is_some() {
        println!("(more results: raise --limit)");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &[&str]) -> Vec<String> {
        s.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn add_local_and_remote() {
        let cmd = McpArgs::try_parse_from([
            "am-mcp",
            "--catalog",
            "/x",
            "add",
            "fs",
            "--env",
            "A=b=c",
            "--",
            "npx",
            "-y",
            "pkg",
        ])
        .unwrap();
        let McpCommand::Add {
            id,
            env,
            command,
            url,
            ..
        } = cmd.command
        else {
            panic!()
        };
        let s = build_server(&id, url, false, &env, &[], command).unwrap();
        assert_eq!(s.command.as_deref(), Some("npx"));
        assert_eq!(s.args, ["-y", "pkg"]);
        assert_eq!(s.env["A"], "b=c");

        let s = build_server(
            "r",
            Some("https://h".into()),
            true,
            &[],
            &args(&["X-Key: v", "Auth=Bearer t"]),
            vec![],
        )
        .unwrap();
        assert_eq!(s.transport, McpTransport::Sse);
        assert_eq!(s.headers["X-Key"], "v");
        assert_eq!(s.headers["Auth"], "Bearer t");
        assert!(build_server("e", None, false, &[], &[], vec![]).is_err());
    }

    #[test]
    fn import_and_rm_against_a_temp_catalog() {
        let dir = tempfile::TempDir::new().unwrap();
        let cat = dir.path().join("cat");
        let file = dir.path().join("in.json");
        std::fs::write(&file, r#"{"mcpServers":{"a":{"command":"x"}}}"#).unwrap();
        let cat_s = cat.to_str().unwrap();
        run(&args(&[
            "--catalog",
            cat_s,
            "import",
            file.to_str().unwrap(),
            "--id-prefix",
            "p-",
        ]))
        .unwrap();
        run(&args(&[
            "--catalog",
            cat_s,
            "add",
            "b",
            "--url",
            "https://b",
        ]))
        .unwrap();
        let store = crate::registry::FsRegistry::new(&cat);
        let ids: Vec<_> = store.mcps().unwrap().into_iter().map(|m| m.id).collect();
        assert_eq!(ids, ["b", "p-a"]);
        run(&args(&["--catalog", cat_s, "rm", "b"])).unwrap();
        run(&args(&["--catalog", cat_s, "ls"])).unwrap();
        assert!(run(&args(&["--catalog", cat_s, "rm", "b"])).is_err());
    }

    #[test]
    fn login_logout_and_status_parse() {
        let cmd = McpArgs::try_parse_from(["am-mcp", "login", "gh", "--paste", "--insecure-store"])
            .unwrap();
        assert!(matches!(
            cmd.command,
            McpCommand::Login {
                paste: true,
                insecure_store: true,
                ..
            }
        ));
        let cmd = McpArgs::try_parse_from([
            "am-mcp",
            "login",
            "gh",
            "--client-secret-stdin",
            "--client-metadata-url",
            "https://me.example/client.json",
        ])
        .unwrap();
        assert!(matches!(
            cmd.command,
            McpCommand::Login {
                client_secret_stdin: true,
                client_metadata_url: Some(_),
                ..
            }
        ));
        let cmd = McpArgs::try_parse_from(["am-mcp", "bridge", "gh", "--sse"]).unwrap();
        assert!(matches!(cmd.command, McpCommand::Bridge { sse: true, .. }));
        // The URL never goes on the command line.
        assert!(McpArgs::try_parse_from(["am-mcp", "bridge", "gh", "--url", "https://h"]).is_err());
        let cmd = McpArgs::try_parse_from(["am-mcp", "relay", "gh", "--port", "4100"]).unwrap();
        assert!(matches!(cmd.command, McpCommand::Relay { port: 4100, .. }));
        let cmd = McpArgs::try_parse_from(["am-mcp", "status"]).unwrap();
        assert!(matches!(cmd.command, McpCommand::Status { id: None }));
        let cmd = McpArgs::try_parse_from(["am-mcp", "logout", "gh"]).unwrap();
        assert!(matches!(cmd.command, McpCommand::Logout { .. }));
    }

    #[test]
    fn oauth_and_signed_in_servers_become_relays() {
        use crate::config::McpOAuth;
        use crate::mcp::oauth::relay::RELAY_TOKEN_ENV;
        use crate::spec::McpRef;

        let remote = |id: &str, url: &str, sse: bool| {
            build_server(id, Some(url.into()), sse, &[], &[], vec![]).unwrap()
        };
        let mut with_oauth = remote("a", "https://a.example/mcp?api_key=k", false);
        with_oauth.oauth = Some(McpOAuth::default());
        let mut with_header = remote("b", "https://b.example/sse", true);
        with_header.headers.insert("X-Team".into(), "t1".into());
        let mut mcps = vec![
            McpRef::Catalog(with_oauth),
            McpRef::Inline(with_header),
            McpRef::Inline(remote("c", "https://c.example/mcp", false)),
            McpRef::Catalog(build_server("l", None, false, &[], &[], vec!["x".into()]).unwrap()),
        ];
        let exe = std::path::Path::new("/bin/am");
        let hosted = std::cell::RefCell::new(Vec::new());
        let start = |servers: Vec<McpServer>| {
            hosted.borrow_mut().extend(servers.clone());
            let dir = tempfile::TempDir::new().unwrap().keep();
            RelayHost::start(
                servers,
                std::sync::Arc::new(crate::mcp::oauth::SecretGrantStore::new(
                    Box::new(crate::credentials::MemorySecretStore::new()),
                    dir,
                )),
            )
        };
        let host = relay_oauth_servers(
            &mut mcps,
            exe,
            &|url: &str| url.starts_with("https://b."),
            &start,
        )
        .unwrap()
        .unwrap();

        // The host keeps the whole server: its URL and its headers.
        assert_eq!(hosted.borrow().len(), 2);
        assert_eq!(hosted.borrow()[1].headers["X-Team"], "t1");

        let McpRef::Catalog(a) = &mcps[0] else {
            panic!()
        };
        assert_eq!(a.id, "a");
        assert_eq!(a.transport, McpTransport::Stdio);
        assert_eq!(a.command.as_deref(), Some("/bin/am"));
        let port = host.port().to_string();
        assert_eq!(a.args, ["mcp", "relay", "a", "--port", port.as_str()]);
        assert_eq!(a.env[RELAY_TOKEN_ENV], host.token());
        assert!(a.url.is_none() && a.oauth.is_none());
        // Nothing of the server reaches the run: no URL, no key, no header.
        let shown = format!("{:?} {:?}", a.args, a.env);
        assert!(
            !shown.contains("api_key") && !shown.contains("a.example"),
            "{shown}"
        );

        let McpRef::Inline(b) = &mcps[1] else {
            panic!()
        };
        assert_eq!(b.args[1], "relay");
        assert!(b.headers.is_empty() && !b.env.contains_key(BRIDGE_HEADERS_ENV));

        // No oauth block and no grant: left alone. A local server: left alone.
        let McpRef::Inline(c) = &mcps[2] else {
            panic!()
        };
        assert_eq!(c.transport, McpTransport::Http);
        let McpRef::Catalog(l) = &mcps[3] else {
            panic!()
        };
        assert_eq!(l.command.as_deref(), Some("x"));

        // No server that needs it: no host.
        let mut none = vec![McpRef::Inline(remote("c", "https://c.example/mcp", false))];
        assert!(
            relay_oauth_servers(&mut none, exe, &|_: &str| false, &start)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_bridge_server_reads_its_headers_from_the_env_value() {
        let s = bridge_server("x", "https://h/mcp", true).unwrap();
        assert_eq!(s.transport, McpTransport::Sse);
        assert_eq!(s.url.as_deref(), Some("https://h/mcp"));
    }

    #[test]
    fn a_local_server_has_no_sign_in() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = crate::registry::FsRegistry::new(dir.path());
        put(
            &store,
            build_server("l", None, false, &[], &[], vec!["x".into()]).unwrap(),
            None,
        )
        .unwrap();
        let e = remote(&store, "l").unwrap_err();
        assert!(e.to_string().contains("not a remote server"), "{e}");
        assert!(remote(&store, "nope").is_err());
    }
}
