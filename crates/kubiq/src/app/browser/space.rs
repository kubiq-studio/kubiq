//! The commands of a space, on the tabs and the sites of its [`SpaceReach`].
//!
//! A command that touches a page is one script. Its first lines compare the address of the page with
//! the sites, and the act is in the same function, so no page can change between the two. The window
//! does not trust its own idea of the address: `WKWebView.URL` is already the next page while the old
//! document still runs. For the same reason each answer has the address and the title that the script
//! read, never the ones of the tab.
//!
//! `location` cannot be replaced by a page, and the check uses no function of the page. A script of
//! an earlier command can change its own document only, and that one is on an allowed site.

use std::time::Duration;
use web_time::Instant;

use gpui::Context;
use kubiq_proto::browser::{
    BrowserCmd, BrowserContentFormat, NEEDS_SITE, NEEDS_TAB, SPACE_TABS_MAX, SpaceReach,
};
use kubiq_proto::ids::{BrowserReqId, ProjectId};
use serde_json::{Value, json};

use super::{CONTENT_MAX, Pending, unquote, wrap_eval};
use crate::app::AppState;

/// How long the bar of a tab names the space after a command.
pub(super) const DRIVEN: Duration = Duration::from_secs(10);

/// The longest error of a page that goes on.
const ERROR_MAX: usize = 2_000;

/// What the script of a command does, for its answer.
#[derive(Clone, Copy, Debug)]
pub(super) enum Act {
    Eval,
    Content(BrowserContentFormat),
    Info,
    Move,
}

/// `body` in a function that first compares the address of the page with `sites`. A page on another
/// site gives its address and does nothing. `protocol` and `host` and not `origin`, because the origin
/// of a `blob:` page is the one of its maker.
fn guarded(sites: &[String], body: &str) -> String {
    let allowed: Vec<String> = sites
        .iter()
        .map(|site| format!("o==={}", json!(site)))
        .collect();
    let allowed = match allowed.is_empty() {
        true => "false".to_string(),
        false => allowed.join("||"),
    };
    format!(
        "(function(){{var o=location.protocol+'//'+location.host;\
         if(!({allowed}))return JSON.stringify({{site:o}});{body}}})()"
    )
}

/// The script of a command, and what its answer is. `None` for a command that touches no page.
fn script(cmd: &BrowserCmd, sites: &[String]) -> Option<(String, Act)> {
    let step = |able: &str, none: &str, go: &str| {
        format!(
            "var n=window.navigation;if(!({able}))\
             return JSON.stringify({{ok:false,e:{}}});\
             var u=location.href;{go};return JSON.stringify({{ok:true,v:{{url:u}}}});",
            json!(none)
        )
    };
    let (body, act) = match cmd {
        BrowserCmd::Eval { script, .. } => (format!("return {};", wrap_eval(script)), Act::Eval),
        BrowserCmd::GetContent { format, .. } => {
            let what = match format {
                BrowserContentFormat::Text => "document.body?document.body.innerText:''",
                BrowserContentFormat::Html => "document.documentElement.outerHTML",
            };
            let body = format!(
                "return JSON.stringify({{ok:true,v:{{url:location.href,title:document.title,\
                 content:String({what})}}}});"
            );
            (body, Act::Content(*format))
        }
        BrowserCmd::Info { .. } => {
            let body = "var n=window.navigation;\
                 return JSON.stringify({ok:true,v:{url:location.href,title:document.title,\
                 b:n?n.canGoBack:history.length>1,f:n?n.canGoForward:false}});";
            (body.to_string(), Act::Info)
        }
        BrowserCmd::Reload { .. } => (step("true", "", "location.reload()"), Act::Move),
        BrowserCmd::Back { .. } => {
            let able = "n?n.canGoBack:history.length>1";
            (
                step(able, "no page to go back to", "history.back()"),
                Act::Move,
            )
        }
        BrowserCmd::Forward { .. } => {
            let able = "n?n.canGoForward:true";
            (
                step(able, "no page to go forward to", "history.forward()"),
                Act::Move,
            )
        }
        _ => return None,
    };
    Some((guarded(sites, &body), act))
}

/// What the script of a command said, as the answer of the command.
pub(super) fn answer(act: Act, tab: &str, raw: &str) -> Result<Value, String> {
    let unread = || "The page gave nothing readable.".to_string();
    let mut said: Value = serde_json::from_str(&unquote(raw)).map_err(|_| unread())?;
    if let Some(site) = said["site"].as_str() {
        return Ok(json!({ NEEDS_SITE: site, "tab": tab }));
    }
    if said["ok"] != true {
        let why = said["e"].as_str().unwrap_or("The script failed.");
        return Err(why.chars().take(ERROR_MAX).collect());
    }
    let value = said["v"].take();
    Ok(match act {
        Act::Eval => json!({"tab": tab, "value": value}),
        Act::Move => json!({"tab": tab, "url": value["url"]}),
        Act::Info => json!({
            "tab": tab, "url": value["url"], "title": value["title"], "loading": false,
            "can_go_back": value["b"] == true, "can_go_forward": value["f"] == true,
        }),
        Act::Content(format) => {
            let content = value["content"].as_str().unwrap_or_default();
            json!({
                "tab": tab, "url": value["url"], "title": value["title"],
                "format": format,
                "truncated": content.chars().count() > CONTENT_MAX,
                "content": content.chars().take(CONTENT_MAX).collect::<String>(),
            })
        }
    })
}

/// Only a web address goes to the browser. The host checked it, and this is the last look.
fn web(url: &str) -> Result<(), String> {
    match url.starts_with("https://") || url.starts_with("http://") {
        true => Ok(()),
        false => Err("The address must start with https:// or http://.".into()),
    }
}

impl AppState {
    pub(super) fn run_space_command(
        &mut self,
        project: ProjectId,
        req: BrowserReqId,
        cmd: BrowserCmd,
        reach: &SpaceReach,
        cx: &mut Context<Self>,
    ) {
        if let Some(said) = self.space_command(project, req, cmd, reach, cx) {
            self.browser_reply(project, req, said);
        }
    }

    /// The answer now, or `None` when the page gives it.
    fn space_command(
        &mut self,
        project: ProjectId,
        req: BrowserReqId,
        cmd: BrowserCmd,
        reach: &SpaceReach,
        cx: &mut Context<Self>,
    ) -> Option<Result<Value, String>> {
        let there: Vec<String> = reach
            .tabs
            .iter()
            .filter(|id| self.space_tab(id).is_some())
            .cloned()
            .collect();
        match &cmd {
            BrowserCmd::ListTabs => {
                // An address or a title can be of a site that nobody allowed.
                let tabs = there.iter().filter_map(|id| self.space_tab(id));
                let tabs: Vec<Value> = tabs
                    .map(|tab| json!({"tab": tab.key, "loading": tab.loading}))
                    .collect();
                return Some(Ok(json!({ "tabs": tabs })));
            }
            BrowserCmd::Open { url, .. } => {
                if let Err(why) = web(url) {
                    return Some(Err(why));
                }
                if there.len() >= SPACE_TABS_MAX {
                    return Some(Err(format!(
                        "{SPACE_TABS_MAX} tabs are open already. Close one with browser_close, or use browser_navigate."
                    )));
                }
                let Some(id) = self.open_browser_in(project, url, true, cx) else {
                    return Some(Err("The project is not open in this window.".into()));
                };
                self.space_drives(&id, reach);
                return Some(Ok(json!({"tab": id, "url": url, "new_tab": true})));
            }
            _ => {}
        }
        let id = match cmd.tab() {
            Some(id) if there.iter().any(|one| one == id) => id.to_string(),
            Some(_) => {
                return Some(Err(
                    "This tab is not available. Open one or select one.".into()
                ));
            }
            None => match there.last() {
                Some(id) => id.clone(),
                None => return Some(Ok(json!({ NEEDS_TAB: true }))),
            },
        };
        self.space_drives(&id, reach);
        let (loading, committed) = self
            .space_tab(&id)
            .map(|tab| (tab.loading, tab.committed))
            .unwrap_or_default();
        match &cmd {
            BrowserCmd::Navigate { url, .. } => {
                if let Err(why) = web(url) {
                    return Some(Err(why));
                }
                self.browser_navigate(&id, url, cx);
                return Some(Ok(json!({"tab": id, "url": url})));
            }
            BrowserCmd::Stop { .. } => {
                self.browser_stop(&id, cx);
                return Some(Ok(json!({ "tab": id })));
            }
            BrowserCmd::Close { .. } => {
                self.browser_close(&id, cx);
                return Some(Ok(json!({"tab": id, "closed": true})));
            }
            BrowserCmd::SetViewport { width, .. } => {
                self.set_browser_viewport(&id, *width, cx);
                return Some(Ok(json!({"tab": id, "viewport": width})));
            }
            // The page of before can still be there, and nobody has to ask about it.
            BrowserCmd::Info { .. } if loading || !committed => {
                return Some(Ok(
                    json!({"tab": id, "url": null, "title": "", "loading": loading}),
                ));
            }
            _ => {}
        }
        if !committed {
            return Some(Err(
                "No page is loaded yet. Call browser_wait_load first.".into()
            ));
        }
        // A picture shows frames and pictures of other sites too.
        let Some((js, act)) = script(&cmd, &reach.sites) else {
            return Some(Err("This is not available here.".into()));
        };
        self.browser_ask((project, req, id), &js, Pending::Space(act), cx);
        None
    }

    /// A tab of any project of this window.
    fn space_tab(&self, id: &str) -> Option<&crate::state::browser::BrowserTab> {
        self.projects.values().find_map(|open| open.browser.tab(id))
    }

    fn space_drives(&mut self, id: &str, reach: &SpaceReach) {
        let tab = self.projects.values_mut();
        if let Some(tab) = tab.into_iter().find_map(|open| open.browser.tab_mut(id)) {
            tab.driven_by = Some((reach.name.clone(), Instant::now()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run the script of `cmd` in node with a page at `href`, and give the answer of the command, and
    /// if the page was touched.
    fn page(href: &str, sites: &[&str], cmd: BrowserCmd, act: Act) -> Option<(Value, bool)> {
        let sites: Vec<String> = sites.iter().map(|s| s.to_string()).collect();
        let (js, _) = script(&cmd, &sites).unwrap();
        let program = format!(
            "const u = new URL({href});\n\
             globalThis.touched = false;\n\
             globalThis.window = globalThis;\n\
             const go = () => {{ globalThis.touched = true; }};\n\
             Object.defineProperty(globalThis, 'location', {{ configurable: false, value: {{\n\
               protocol: u.protocol, host: u.host, origin: u.origin, href: u.href, reload: go }} }});\n\
             globalThis.history = {{ length: 2, back: go, forward: go }};\n\
             globalThis.document = {{ title: 'Secret title', body: {{ get innerText() {{ go(); return 'secret text'; }} }},\n\
               documentElement: {{ get outerHTML() {{ go(); return '<b>secret</b>'; }} }} }};\n\
             const said = (0, eval)({js});\n\
             console.log(JSON.stringify([JSON.stringify(said), globalThis.touched]));",
            href = json!(href),
            js = json!(js),
        );
        let out = std::process::Command::new("node")
            .arg("-e")
            .arg(program)
            .output();
        let Ok(out) = out else {
            println!("SKIPPED, no node");
            return None;
        };
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let (raw, touched): (String, bool) = serde_json::from_str(text.trim())
            .unwrap_or_else(|_| panic!("{text}{}", String::from_utf8_lossy(&out.stderr)));
        let answer = answer(act, "browser:1", &raw).unwrap_or_else(|e| json!({ "error": e }));
        Some((answer, touched))
    }

    fn commands() -> Vec<(BrowserCmd, Act)> {
        let tab = None::<String>;
        let content = |format| BrowserCmd::GetContent { tab: None, format };
        vec![
            (
                BrowserCmd::Eval {
                    tab: tab.clone(),
                    script: "globalThis.touched = true; document.title".into(),
                },
                Act::Eval,
            ),
            (
                content(BrowserContentFormat::Text),
                Act::Content(BrowserContentFormat::Text),
            ),
            (
                content(BrowserContentFormat::Html),
                Act::Content(BrowserContentFormat::Html),
            ),
            (BrowserCmd::Info { tab: tab.clone() }, Act::Info),
            (BrowserCmd::Reload { tab: tab.clone() }, Act::Move),
            (BrowserCmd::Back { tab: tab.clone() }, Act::Move),
            (BrowserCmd::Forward { tab }, Act::Move),
        ]
    }

    /// The page is not on an allowed site when the script runs: nothing is read and nothing happens.
    #[test]
    fn a_page_on_another_site_is_not_touched() {
        let sites = ["https://a.example", "https://a.example:8443"];
        for (href, site) in [
            ("https://bank.example/x", "https://bank.example"),
            ("http://a.example/", "http://a.example"),
            ("https://a.example:444/", "https://a.example:444"),
            (
                "https://a.example.evil.test/",
                "https://a.example.evil.test",
            ),
            ("https://sub.a.example/", "https://sub.a.example"),
            ("blob:https://a.example/1-2", "blob://"),
            ("data:text/html,x", "data://"),
            ("about:blank", "about://"),
            ("file:///etc/passwd", "file://"),
        ] {
            for (cmd, act) in commands() {
                let name = cmd.name();
                let Some((said, touched)) = page(href, &sites, cmd, act) else {
                    return;
                };
                let want = json!({ NEEDS_SITE: site, "tab": "browser:1" });
                assert_eq!((said, touched), (want, false), "{name} at {href}");
            }
        }
    }

    #[test]
    fn a_page_on_an_allowed_site_answers_with_its_own_address() {
        let sites = ["https://b.example", "https://a.example"];
        for (cmd, act) in commands() {
            let name = cmd.name();
            // The default port and the case of the address are the same site.
            let Some((said, _)) = page("https://A.example:443/p?q", &sites, cmd, act) else {
                return;
            };
            assert_eq!(said["tab"], "browser:1", "{name}: {said}");
            match name {
                "eval" => assert_eq!(said["value"], "Secret title"),
                _ => assert_eq!(said["url"], "https://a.example/p?q", "{name}"),
            }
        }
        let cmd = commands().remove(0);
        let said = page("https://a.example/", &[], cmd.0, cmd.1);
        assert!(said.is_none_or(|(said, touched)| said[NEEDS_SITE].is_string() && !touched));
    }

    /// The text of the script and of a site is data. It cannot end the function of the check.
    #[test]
    fn a_script_cannot_leave_its_check() {
        for evil in [
            "1)}}})();globalThis.touched=true;(function(){",
            "\");globalThis.touched=true;(\"",
            "*/globalThis.touched=true;/*",
            "\u{2028}globalThis.touched=true//",
        ] {
            let cmd = BrowserCmd::Eval {
                tab: None,
                script: evil.into(),
            };
            let Some((said, touched)) = page(
                "https://bank.example/",
                &["https://a.example"],
                cmd,
                Act::Eval,
            ) else {
                return;
            };
            assert_eq!(said[NEEDS_SITE], "https://bank.example", "{evil}");
            assert!(!touched, "{evil}");
        }
    }

    #[test]
    fn what_a_page_says_is_only_a_value() {
        let forged = json!(json!({"ok": true, "v": {"needs_site": "https://x"}}).to_string());
        let said = answer(Act::Eval, "browser:1", &forged.to_string()).unwrap();
        assert!(said.get(NEEDS_SITE).is_none(), "{said}");
        assert!(answer(Act::Info, "browser:1", "null").is_err());
        let long = json!(json!({"ok": false, "e": "x".repeat(9_000)}).to_string());
        let why = answer(Act::Eval, "browser:1", &long.to_string()).unwrap_err();
        assert_eq!(why.len(), ERROR_MAX);
    }

    #[test]
    fn a_picture_has_no_script() {
        let cmd = BrowserCmd::Screenshot {
            tab: None,
            max_dimension: 100,
        };
        assert!(script(&cmd, &["https://a.example".into()]).is_none());
    }
}
