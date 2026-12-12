# UX review fixture: a populated config root

Copy this tree to a scratch directory, replace `@SAMPLE@` (the sample project, the base checkout) and `@ROOT@` (the copied config root itself) in every text file, then start the app with `--config-root <dir>`. The Studio overlay in `kubiq-studio/_tools/ux/fixture/` goes on top of the copy.

Every id is a fake ULID (`01K5…`). Every credential is a reference: an environment variable name, a `has_*` flag or a keychain id that does not exist. Hosts are `example.com` or `10.0.0.x`. Tunnel, remote host and drone mode ids are plain strings in the code, so they are not ULIDs.

Project ids: `…0001` kubiq (path `@SAMPLE@`), `…0002` agent-manager (`@SAMPLE@/crates/agent-manager`), `…0003` long name, path missing (error state).

Paths below are relative to the fixture root. `P1`, `P2`, `P3` stand for `projects/01K5PRJ000000000000000000{1,2,3}`.

| File | Settings section(s) | Notable | Struct |
|---|---|---|---|
| `projects.toml` | Project: General, Tools, Tasks (lanes), Agent definitions (scope) | P3 has a 98-character name and a missing path. P1 has a custom colour index, initials, managed repos, `harness_agents`, long exclude list and two tools (one with a 70-character name). P2 narrows the global definitions (`definitions_use_global = false`). | `ProjectRecord` `kubiq-proto/src/projects.rs:19`, file `kubiq-host/src/store/file.rs:64`, `LanePref` `projects.rs:215` |
| `host-settings.toml` | App: Search, Harnesses (commands, ACP agents), Isolation, Assist, Connectors, Remote (hosts, SSH profiles, drone modes), Tools, Feedback | See the next four rows for the parts that are lists. Scalars: `isolate_agents`, `agent_home`, retention days, `search_excludes`, `index_level`, `mission_term`, `feedback_url`, `drone_list_url`, `default_agent`. | `HostSettings` `kubiq-proto/src/settings.rs:33` |
| host-settings `[[connections]]`, `[[oauth_apps]]`, `[[trusted_certs]]` | Connectors | Seven connections (GitHub, self-hosted GitLab with a long label and account, two Azure DevOps, Gitea on 10.0.0.12, Trello, Jira with an empty account). One OAuth app with a 78-character name. One expired pinned certificate. | `Connection` `kubiq-proto/src/connectors.rs:263`, `OauthApp` `:306`, `TrustedCert` `:369` |
| host-settings `[[remote_hosts]]`, `[[ssh_profiles]]`, `[[drone_modes]]` | Remote (Hosts, SSH, Drones tabs) | Hosts: pinned HTTPS with three tunnels (tcp, http, proxy), SSH carrier, unix carrier, and one SSH host whose profile is deleted (error). SSH: key, agent, config alias, password, one long name. Drone modes are disabled on purpose, so nothing binds a port. One has a TLS cert and no key. | `SavedRemoteHost` `settings.rs:550`, `TunnelSpec` `:604`, `SshProfile` `:361`, `DroneMode` `:267` |
| host-settings `[[ai_providers]]`, `assist` | Assist | Three providers (Anthropic, local OpenAI-compatible with a long name, Gemini). None has a key in the keychain, so each reads "key missing". | `AiProvider` `kubiq-proto/src/assist.rs:192`, `AssistProvider` `:71` |
| host-settings `[[tools]]`, `[[extra_grants]]`, `[agent_commands]` | Tools, Isolation, Harnesses | Tool with a long name, one per platform filter, env table. Grants include a path that does not exist. | `ToolDef` `kubiq-proto/src/tools.rs:27`, `Grant` `settings.rs:536` |
| `ui-settings.toml` | File explorer, Editor, Experimental, Browser (app page), Teams and cache-ring options | Envelope whose `value` is a JSON string. Both `experimental` and `dev_settings` are on, so every tiered section shows. Vim mode, hidden files, Brave search engine, markdown options. | `UiSettings` `kubiq/src/state/settings.rs:267`, envelope `kubiq-host/src/store/file.rs:736` |
| `preferences.toml` | Appearance, Size | Theme `navy-dark`, accent `teal`, scale 1.15, two size presets (one 63 characters), two custom themes (one with a long name). Onboarding flows marked done so no modal opens. | `InterfacePrefs` `kubiq/src/state/prefs.rs:197`, `CustomTheme` `kubiq/src/theme.rs:1405`, envelope `store/file.rs:652` |
| `updates.toml` | Updates | Channel `beta`, auto-check on. | `UpdateSettings` `kubiq-proto/src/update.rs:83` |
| `environment.toml` | Isolation (machine environment) | Three env variables, two grants (one write). | `Environment` `kubiq-host/src/environment.rs:41` |
| `accounts/*.toml` | Harnesses (accounts) | Four accounts: API key env, gateway with helper command and long id, empty, and one whose env variable is not set. | `Account` `agent-manager/src/account.rs:33` |
| `agent-definitions/*/profile.toml` | Agent definitions | Four definitions: coordinator, reviewer, a 66-character name with a long description and tags that extends the reviewer and names a missing MCP and a missing skill, and a disabled one. | `Profile` `agent-manager/src/profile.rs:48` |
| `isol8/policies.toml`, `isol8/profiles/**` | Policies | Default policy, local layers (one with a 71-character name), one imported layer with its source URL. Layer files are isol8 profiles. | `Meta` `agent-manager/src/policy.rs:67`, isol8 `Profile` `isol8-core/src/profile.rs:207` |
| `catalog/catalog.toml`, `catalog/skills/**`, `catalog/mcp/*.json`, `linked-skills/**` | Skills, MCP servers | Skills: a scanned folder (`@SAMPLE@/.claude/skills`), a linked folder, a dangling link, two installed copies (one with an origin file, one with a 66-character id). Sources: git and index. MCP: stdio, http with `expose = "skill"` and a long id, sse with OAuth, and a JSON file. | `CatalogToml` `agent-manager/src/registry/fs.rs:215`, `McpToml` `:287`, `McpServer` `config.rs:75`, `RemoteOrigin` `registry/mod.rs:48`, `SkillMeta` `:95` |
| `P1/agent-definitions/*`, `P2/agent-definitions/*` | Project: Agent definitions | Project-local definitions. One extends a global one. | `Profile` as above |
| `P1/catalog/**` | Project: Skills, MCP servers | One project skill, one project MCP server. | as the app catalog |
| `P1/kb.toml` | Project: Knowledge base | Folder, git (cached clone, 82-character name), internal protected wiki, and a missing folder (error). | `KbFile` `kubiq-host/src/kb/store.rs:30`, `KbSource` `kubiq-proto/src/kb.rs:116` |
| `P1/db.toml`, `P1/local/db-agents.toml` | Project: Databases | Postgres read-only, MySQL with a long name, SQLite, SQL Server on an unreachable host. Agent access `ro`, `rw` and a default. | `DbFile` `kubiq-host/src/db/store.rs:109`, `SharedRow` `:88`, `LocalRow` `:98`, `ConnectionConfig` `kubiq-db/src/conn.rs:128` |
| `P1/tasks/boards.toml` | Project: Tasks | Two named boards, one disabled and one with a 63-character name. | `BoardsFile` `store/file.rs:629`, `BoardRecord` `store/mod.rs:118` |
| `P1/tasksrc.toml` | Project: Task sync | Trello binding, two-way, lane, kind and priority maps, filter. | `TasksrcFile` `kubiq-host/src/tasksrc/store.rs:76`, `Binding` `kubiq-proto/src/tasksrc.rs:636` |
| `P1/local/browser-history.json` | Project: Browser | Three history rows, one with a very long URL and title. | `HistoryFile` `kubiq-host/src/store/browser_history.rs:29`, `BrowserHistoryEntry` `kubiq-proto/src/browser.rs:26` |

## Studio overlay (`kubiq-studio/_tools/ux/fixture/`)

| File | Section | Notable | Struct |
|---|---|---|---|
| `projects/…0002/tasksrc.toml` | Project: Task sync, Azure DevOps block | On-premises server collection (connection `…CNX3`, instance URL), five lane mappings, a 90-character area path, WIQL. | `Binding` as above. Schema keys from `kubiq-studio-host/src/ado_provider.rs:89`. Collection rule `kubiq-studio/src/ado.rs:251` |
| `projects/…0003/tasksrc.toml` | Project: Task sync, Azure DevOps block | Error state: the binding names a connection that is not in `host-settings.toml`. | as above |

The Azure DevOps connections themselves are in the base `host-settings.toml`, because `ProviderId::AzureDevops` belongs to the base.

## Not filled from files

- **Documentation and Integrations (project dialog).** Static sink-only fixtures (`ui/sink/project.rs`, `SectionGate::SinkOnly`). They read no store.
- **Harnesses: installed binaries, versions, model lists, login state.** Found by probing the machine and the harness cache (`harness-models.toml`), so they depend on what is installed. The ACP registry list needs the network.
- **Command line and Shell integration.** Whether the shortcut is installed is a probe of the machine. Shell integration is Windows only.
- **Skills and MCP search, remote skill install, MCP registry search.** Network.
- **Connection probes, OAuth sign-in state, MCP sign-in grants (`mcp-sign-ins.json`).** Network, and grants hold tokens, so none is written.
- **Secrets state.** Keychain entries (SSH passphrases, AI keys, DB passwords, remote tokens) cannot be seeded from a file. Every row that expects one shows "missing".
- **Task sync boards, lists, labels, members and ADO projects, iterations, areas.** Facets come from the provider over the network. The bindings only hold ids.
- **Updates: current and available version, check result.** Network and the build version.
- **Projects: Remote (drone origin).** A `runs_on` project makes the host dial out. It is left out so the window does not wait on a connection.
- **Drone mode of kind `rdp` (Studio).** It lives in `host-settings.toml`, which the overlay cannot split. Add a `[drone_modes.kind] type = "ext"` row by hand if needed.
- **Project tasks and missions (`tasks/tasks.toml`).** Not a settings input. Add tasks in the app.
- **Project git state (managed repos, worktrees).** Read from the real repository on disk.
