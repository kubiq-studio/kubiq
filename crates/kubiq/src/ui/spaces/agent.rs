//! "Ask an agent" on a space: a new chat whose first message names the folder and the tools.

use gpui::{Context, Window};

use crate::app::AppState;
use crate::state::new_agent::NewAgentOpen;

/// The first message. It ends where the user says what to do.
pub fn prompt(name: &str, path: &str) -> String {
    format!(
        "Work on the Kubiq space \u{201c}{name}\u{201d}. Its folder is `{path}`.\n\
         \n\
         Use the tools of the `kubiq-spaces` MCP server:\n\
         1. Read the documents first with `space_docs`.\n\
         2. After a change, check the space with `space_check` and test it with `space_test`.\n\
         3. Run it in this window with `space_run`. Then look at it with `space_screenshot`, and \
         look again after each change of how it looks.\n\
         4. Read its data with `space_state` and its console with `space_logs`. Use it with \
         `space_act`, and run code in it with `space_eval`.\n\
         5. Make a package with `space_pack` only when I ask for one.\n\
         \n\
         What I want: "
    )
}

/// Open the new-agent dialog with the prompt. The agent opens as a chat at the right.
pub fn ask(
    app: &mut AppState,
    name: &str,
    path: &str,
    window: &mut Window,
    cx: &mut Context<AppState>,
) {
    app.open_new_agent(
        NewAgentOpen {
            mcps: vec!["kubiq-spaces".into(), "kubiq-ask".into()],
            tags: None,
            autostart: false,
            initial_prompt: Some(prompt(name, path)),
        },
        window,
        cx,
    );
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_prompt_names_the_folder_and_the_tools() {
        let text = super::prompt("Board", "/work/spaces/board");
        let words = ["Board", "`/work/spaces/board`", "kubiq-spaces"];
        let tools = [
            "space_docs",
            "space_check",
            "space_test",
            "space_run",
            "space_screenshot",
            "space_state",
            "space_logs",
            "space_act",
            "space_eval",
        ];
        for word in words.into_iter().chain(tools) {
            assert!(text.contains(word), "{word}");
        }
    }
}
