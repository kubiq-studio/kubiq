//! The plain names of the tools an agent calls: `mcp__kubiq-agents__agent_list` is drawn as
//! `Get agent list`, and the exact name is the tooltip.
//!
//! Each harness spells the name of an MCP tool in its own way, and [`alias`] reads them all. It
//! changes only what is drawn. A tool that Kubiq does not know keeps the title of its harness.

/// A tool title in plain words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alias {
    /// What is drawn: the plain name, then the target that the title carried.
    pub text: String,
    /// The exact name of the tool, as the harness wrote it.
    pub exact: String,
}

/// The slugs of Kubiq's servers that do not start with [`PREFIX`].
const SERVERS: [&str; 3] = ["project-info", "manage-kubiq-tasks", "use-task"];

/// What every other server of Kubiq, and of an edition of it, starts with.
const PREFIX: &str = "kubiq-";

/// The servers whose slug starts with the slug of another one, or has more than one word after
/// [`PREFIX`]. Only the forms that join server and tool with one `_` need them.
const LONG: [&str; 5] = [
    "kubiq-canvas-page",
    "kubiq-sql-read",
    "kubiq-sql-write",
    "kubiq-store-read",
    "kubiq-store-write",
];

/// The tools of the harnesses whose own name is not plain.
const HARNESS: &[(&str, &str)] = &[
    ("AskUserQuestion", "Ask you a question"),
    ("Bash", "Run"),
    ("BashOutput", "Read command output"),
    ("EnterPlanMode", "Start a plan"),
    ("ExitPlanMode", "Show the plan"),
    ("Glob", "Find files"),
    ("Grep", "Search files for"),
    ("KillShell", "Stop command"),
    ("LS", "List folder"),
    ("ListMcpResourcesTool", "List MCP resources"),
    ("MultiEdit", "Edit"),
    ("NotebookEdit", "Edit notebook"),
    ("NotebookRead", "Read notebook"),
    ("ReadMcpResourceTool", "Read MCP resource"),
    ("Skill", "Use a skill"),
    ("TaskCreate", "Add to the to-do list"),
    ("TaskGet", "Read a to-do item"),
    ("TaskList", "Read the to-do list"),
    ("TaskOutput", "Read background task output"),
    ("TaskStop", "Stop background task"),
    ("TaskUpdate", "Update the to-do list"),
    ("TodoWrite", "Update the to-do list"),
    ("ToolSearch", "Find tools"),
    ("WebFetch", "Read web page"),
    ("WebSearch", "Search the web"),
];

/// The tools of Kubiq's servers, by name. Servers that share a tool name share its meaning.
const KUBIQ: &[(&str, &str)] = &[
    // project-info
    ("project_info", "Get project info"),
    ("whoami", "Get own agent info"),
    ("list_workspaces", "Get workspace list"),
    ("create_workspace", "Create workspace"),
    // kubiq-agents
    ("agent_list", "Get agent list"),
    ("agent_inspect", "Inspect agent"),
    ("agent_start", "Start agent"),
    ("agent_send", "Send message to agent"),
    ("agent_report", "Send agent report"),
    ("agent_stop", "Stop agent"),
    // kubiq-cli
    ("how_to_call", "Get command line help"),
    // kubiq-projects
    ("project_list", "Get project list"),
    ("project_overview", "Get project overview"),
    ("project_open", "Open project"),
    ("project_create", "Create project"),
    // manage-kubiq-tasks, use-task
    ("overview", "Get task board overview"),
    ("search_tasks", "Search tasks"),
    ("list_tags", "Get tag list"),
    ("create_tag", "Create tag"),
    ("create_task", "Create task"),
    ("update_task", "Update task"),
    ("delete_task", "Delete task"),
    ("get_task", "Read task"),
    ("change_state", "Change task status"),
    ("submit_review", "Submit task review"),
    ("add_comment", "Comment on task"),
    ("add_todo", "Add task to-do"),
    ("update_todo", "Update task to-do"),
    ("delete_todo", "Delete task to-do"),
    // kubiq-doc
    ("list_annotated_docs", "Get commented document list"),
    ("list_my_docs", "Get own document list"),
    ("read_doc", "Read document"),
    ("write_doc", "Write document"),
    ("doc_changes", "Get document changes"),
    ("list_annotations", "Get document comments"),
    ("annotate_doc", "Comment on document"),
    ("reply_annotation", "Reply to document comment"),
    ("resolve_annotation", "Resolve document comment"),
    // kubiq-kb
    ("list_kb_sources", "Get knowledge source list"),
    ("list_kb_documents", "Get knowledge document list"),
    ("read_kb_document", "Read knowledge document"),
    ("write_kb_document", "Write knowledge document"),
    ("create_kb_entry", "Create knowledge entry"),
    ("rename_kb_entry", "Rename knowledge entry"),
    ("delete_kb_entry", "Delete knowledge entry"),
    ("sync_kb_source", "Sync knowledge source"),
    // kubiq-archify
    ("archify_schema", "Get diagram schema"),
    ("archify_validate", "Check diagram"),
    ("archify_layout", "Lay out diagram"),
    ("archify_render", "Draw diagram"),
    ("archify_new", "Create diagram"),
    ("archify_guide", "Read diagram guide"),
    // kubiq-help
    ("list_help_pages", "Get help page list"),
    ("read_help_page", "Read help page"),
    ("search_help", "Search help"),
    ("help_for_context", "Get help for this screen"),
    // kubiq-runbook, kubiq-notebook
    ("runbook_guide", "Read runbook guide"),
    ("read_runbook", "Read runbook"),
    ("write_runbook", "Write runbook"),
    ("ready_steps", "Get ready runbook steps"),
    ("runbook_changes", "Get runbook changes"),
    ("read_output", "Read runbook output"),
    ("request_run", "Request runbook run"),
    ("request_check", "Request runbook check"),
    ("list_runs", "Get runbook run list"),
    ("list_notebooks", "Get notebook list"),
    ("read_notebook", "Read notebook"),
    ("run_cells", "Run notebook cells"),
    ("kernel", "Manage notebook kernel"),
    ("edit_cell", "Edit cell"),
    ("insert_cell", "Insert cell"),
    ("delete_cell", "Delete cell"),
    ("move_cell", "Move cell"),
    ("rename_cell", "Rename cell"),
    // kubiq-tests
    ("tests_config_get", "Get test suites"),
    ("tests_list", "Get test list"),
    ("tests_run", "Run tests"),
    ("tests_results", "Get test results"),
    ("tests_cancel", "Stop tests"),
    // kubiq-spaces
    ("space_docs", "Read space guide"),
    ("space_list", "Get space list"),
    ("space_new", "Create space"),
    ("space_validate", "Validate space"),
    ("space_check", "Check space code"),
    ("space_test", "Run space tests"),
    ("space_run", "Run space"),
    ("space_restart", "Restart space"),
    ("space_stop", "Stop space"),
    ("space_devtools", "Read space developer tools"),
    ("space_screenshot", "Take space screenshot"),
    ("space_logs", "Read space logs"),
    ("space_eval", "Evaluate code in space"),
    ("space_state", "Read space state"),
    ("space_act", "Use space control"),
    ("space_functions", "Get space function list"),
    ("space_call", "Call space function"),
    ("space_subscribe", "Subscribe to space events"),
    ("space_events", "Get space events"),
    ("space_pin_libs", "Pin space libraries"),
    ("space_pack", "Pack space"),
    // kubiq-figure, kubiq-canvas, kubiq-canvas-page
    ("draw_figure", "Draw figure"),
    ("canvas", "Use canvas"),
    ("canvas_write", "Write canvas page"),
    ("canvas_patch", "Edit canvas page"),
    ("canvas_data", "Update canvas data"),
    ("canvas_look", "Look at canvas"),
    ("canvas_reply", "Reply to canvas comment"),
    // kubiq-nav
    ("find_definition", "Find definition"),
    ("find_references", "Find references"),
    ("project_symbols", "Search project symbols"),
    // kubiq-items
    ("my_item", "Read own work item"),
    ("my_pull_request", "Read own pull request"),
    ("propose_line_comment", "Propose line comment"),
    ("propose_reply", "Propose reply"),
    ("propose_summary", "Propose review summary"),
    ("comment_on_item", "Comment on work item"),
    ("set_item_state", "Change work item status"),
    ("open_pull_request", "Open pull request"),
    // kubiq-discovery
    ("discovery_context", "Get discovery context"),
    ("discovery_propose", "Propose discovery result"),
    ("discovery_remove", "Remove discovery result"),
    ("discovery_note", "Add discovery note"),
    ("discovery_done", "Finish discovery"),
    // kubiq-browser
    ("browser_list_tabs", "Get browser tab list"),
    ("browser_open", "Open browser tab"),
    ("browser_navigate", "Go to web page"),
    ("browser_back", "Go back in browser"),
    ("browser_forward", "Go forward in browser"),
    ("browser_reload", "Reload web page"),
    ("browser_stop", "Stop web page load"),
    ("browser_close", "Close browser tab"),
    ("browser_get_content", "Read web page"),
    ("browser_eval", "Run script in web page"),
    ("browser_info", "Get web page info"),
    ("browser_screenshot", "Take web page screenshot"),
    ("browser_set_viewport", "Set browser size"),
    ("browser_wait_load", "Wait for web page"),
    // kubiq-remote
    ("remote_info", "Get remote machine info"),
    ("remote_list", "List remote folder"),
    ("remote_read", "Read remote file"),
    ("remote_read_files", "Read remote files"),
    ("remote_write", "Write remote file"),
    ("remote_edit", "Edit remote file"),
    ("remote_glob", "Find remote files"),
    ("remote_grep", "Search remote files"),
    ("remote_run", "Run remote command"),
    // kubiq-ask
    ("ask_user_question", "Ask you a question"),
    // kubiq-mission
    ("mission_overview", "Get mission overview"),
    ("read_brief", "Read mission brief"),
    ("list_documents", "Get mission document list"),
    ("read_document", "Read mission document"),
    ("write_document", "Write mission document"),
    ("attach_document", "Attach mission document"),
    ("detach_document", "Detach mission document"),
    ("create_mission_task", "Create mission task"),
    ("create_mission_tasks", "Create mission tasks"),
    ("request_phase", "Request next mission phase"),
    ("start_task", "Start mission task"),
    // kubiq-sql-read, kubiq-sql-write
    ("list_connections", "Get database connection list"),
    ("list_objects", "Get database object list"),
    ("describe_table", "Describe table"),
    ("table_properties", "Get table properties"),
    ("object_properties", "Get database object properties"),
    ("object_ddl", "Get database object DDL"),
    ("list_roles", "Get database role list"),
    ("list_tablespaces", "Get tablespace list"),
    ("list_settings", "Get database settings"),
    ("list_activity", "Get database activity"),
    ("preview_changes", "Preview database changes"),
    ("export_dbml", "Export database schema"),
    ("query", "Query database"),
    ("explain", "Explain query"),
    ("analyze_plan", "Analyze query plan"),
    ("save_plan", "Save query plan"),
    ("read_plan", "Read query plan"),
    ("compare_plans", "Compare query plans"),
    ("show_plan", "Show query plan"),
    ("annotate_plan", "Annotate query plan"),
    ("propose", "Propose database change"),
    ("try_index", "Try database index"),
    ("execute", "Run SQL statement"),
    ("apply_changes", "Apply database changes"),
    ("edit_rows", "Edit table rows"),
    ("cancel_backend", "Cancel database query"),
    ("terminate_backend", "End database session"),
    ("run_maintenance", "Run database maintenance"),
    ("export_table", "Export table"),
    ("import_table", "Import table"),
    ("backup_database", "Back up database"),
    ("restore_database", "Restore database"),
    ("get_blob", "Get database blob"),
    ("collections", "Get collection list"),
    ("find", "Find database documents"),
    ("aggregate", "Aggregate database documents"),
    ("sample_schema", "Get collection schema"),
    ("edit_documents", "Edit database documents"),
    ("open_editor", "Open query editor"),
    ("read_editor", "Read query editor"),
    ("edit_editor", "Edit query editor"),
    ("run_editor", "Run query editor"),
    // kubiq-store-read, kubiq-store-write
    ("connections", "Get storage connection list"),
    ("roots", "Get storage root list"),
    ("list", "List storage folder"),
    ("stat", "Get storage object info"),
    ("read_text", "Read storage object"),
    ("download", "Download storage object"),
    ("upload", "Upload storage object"),
    ("delete", "Delete storage object"),
    ("copy", "Copy storage object"),
    ("mkdir", "Create storage folder"),
    ("presign", "Create storage link"),
];

/// The plain form of a tool title, or `None` where Kubiq does not know the tool.
pub fn alias(title: &str) -> Option<Alias> {
    let title = title.trim();
    let (word, rest) = title
        .split_once(char::is_whitespace)
        .map_or((title, ""), |(word, rest)| (word, rest.trim_start()));

    if let Some(plain) = look_up(HARNESS, word) {
        return Some(shown(plain.to_string(), rest, word.to_string()));
    }

    // Codex: `server: tool`.
    if let Some(server) = word.strip_suffix(':') {
        let (tool, rest) = rest
            .split_once(char::is_whitespace)
            .map_or((rest, ""), |(tool, rest)| (tool, rest.trim_start()));
        let plain = ours(server).then(|| plain(tool)).flatten()?;
        return Some(shown(plain, rest, format!("{word} {tool}")));
    }

    // Gemini CLI: `tool (server MCP Server)`.
    if let Some(server) = rest
        .strip_prefix('(')
        .and_then(|rest| rest.strip_suffix(" MCP Server)"))
    {
        let plain = ours(server).then(|| plain(word)).flatten()?;
        return Some(shown(plain, "", title.to_string()));
    }

    // `mcp__server__tool` of Claude Code, `server__tool`, and `server_tool` of opencode.
    let bare = word.strip_prefix("mcp__").unwrap_or(word);
    let plain = match bare.split_once("__") {
        Some((server, tool)) => ours(server).then(|| plain(tool)).flatten(),
        None => joined(bare).and_then(plain),
    }?;
    Some(shown(plain, rest, word.to_string()))
}

/// The title to draw: the plain form of a known tool, else the title as it is.
pub fn plain_title(title: &str) -> String {
    alias(title).map_or_else(|| title.to_string(), |alias| alias.text)
}

fn shown(plain: String, rest: &str, exact: String) -> Alias {
    let text = match rest {
        "" => plain,
        rest => format!("{plain} {rest}"),
    };
    Alias { text, exact }
}

fn look_up(table: &[(&'static str, &'static str)], name: &str) -> Option<&'static str> {
    table
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, plain)| *plain)
}

/// Whether the server is one of Kubiq's.
fn ours(server: &str) -> bool {
    let server = server.replace('_', "-");
    server.starts_with(PREFIX) || SERVERS.contains(&server.as_str())
}

/// The tool in `server_tool`, where one `_` joins the two and the server is one of Kubiq's.
fn joined(name: &str) -> Option<&str> {
    let slugs = name.replace('_', "-");
    let after = |server: &str| {
        slugs
            .strip_prefix(server)?
            .strip_prefix('-')
            .map(|_| &name[server.len() + 1..])
    };
    if let Some(tool) = LONG.iter().chain(&SERVERS).find_map(|server| after(server)) {
        return Some(tool);
    }
    // The other slugs have one word after the prefix.
    let word = slugs.strip_prefix(PREFIX)?.find('-')?;
    Some(&name[PREFIX.len() + word + 1..])
}

/// The plain name of a tool of Kubiq. A tool with no entry, such as one of an edition, is its own
/// name in words.
fn plain(tool: &str) -> Option<String> {
    let tool = tool.replace('-', "_");
    if let Some(plain) = known(&tool) {
        return Some(plain.to_string());
    }
    let words = tool.replace('_', " ");
    let words = words.trim();
    let first = words.chars().next()?;
    Some(first.to_uppercase().chain(words.chars().skip(1)).collect())
}

/// The entry of a tool of Kubiq's servers. The test of the binary asks it for every tool in the
/// catalogue.
pub fn known(tool: &str) -> Option<&'static str> {
    look_up(KUBIQ, tool)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(title: &str) -> Option<String> {
        alias(title).map(|alias| alias.text)
    }

    #[test]
    fn every_spelling_of_a_harness_has_the_same_plain_name() {
        for title in [
            "mcp__kubiq-agents__agent_list",
            "mcp__kubiq-agents_agent-list",
            "mcp__kubiq_agents__agent_list",
            "kubiq-agents: agent_list",
            "kubiq-agents_agent_list",
            "kubiq-agents__agent_list",
            "agent_list (kubiq-agents MCP Server)",
        ] {
            let alias = alias(title).unwrap_or_else(|| panic!("no alias for {title}"));
            assert_eq!(alias.text, "Get agent list", "{title}");
            assert_eq!(alias.exact, title);
        }
    }

    #[test]
    fn a_long_slug_is_not_read_as_a_short_one() {
        assert_eq!(
            text("kubiq-canvas-page_canvas_write").as_deref(),
            Some("Write canvas page")
        );
        assert_eq!(text("kubiq-canvas_canvas").as_deref(), Some("Use canvas"));
        assert_eq!(
            text("kubiq-sql-read_query").as_deref(),
            Some("Query database")
        );
        assert_eq!(text("use-task_get_task").as_deref(), Some("Read task"));
    }

    #[test]
    fn the_target_stays_and_is_not_part_of_the_exact_name() {
        let alias = alias("mcp__kubiq-doc__read_doc notes/a b.md").unwrap();
        assert_eq!(alias.text, "Read document notes/a b.md");
        assert_eq!(alias.exact, "mcp__kubiq-doc__read_doc");
        assert_eq!(
            text("Bash cargo test\nls").as_deref(),
            Some("Run cargo test\nls")
        );
    }

    #[test]
    fn a_tool_of_an_edition_is_its_name_in_words() {
        assert_eq!(
            text("mcp__kubiq-pg-admin__list_cron_jobs").as_deref(),
            Some("List cron jobs")
        );
    }

    #[test]
    fn an_unknown_tool_keeps_its_title() {
        for title in [
            "",
            "mcp__github__create_issue",
            "github: list",
            "list (github MCP Server)",
            "Read src/main.rs",
            "cargo test",
            "kubiq-agents",
            "kubiq-agents:",
            "mcp__kubiq-agents__",
        ] {
            assert_eq!(alias(title), None, "{title}");
            assert_eq!(plain_title(title), title);
        }
    }

    #[test]
    fn no_tool_has_two_entries() {
        for table in [HARNESS, KUBIQ] {
            let mut names: Vec<_> = table.iter().map(|(name, _)| name).collect();
            names.sort();
            names.dedup();
            assert_eq!(names.len(), table.len());
        }
    }
}
