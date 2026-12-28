//! `kubiq-browser` for a space: only its own tabs and the selected ones, and only on sites that the
//! user allowed one by one.
//!
//! The host finds out what the user allows, and the window compares it with the page in the step that
//! acts ([`SpaceReach`]). When a page is on another site, the window did nothing and says where the
//! page is. The user is asked, and the command goes out again, with the same check.
//!
//! `browser_screenshot` is not here (`kubiq_spaces::tools::REFUSED`). A picture also shows the frames
//! and the pictures of other sites, which no script can read.

use std::net::IpAddr;
use std::time::Duration;

use kubiq_proto::browser::{BROWSER_TIMEOUT_SECS, BrowserCmd, NEEDS_SITE, NEEDS_TAB, SpaceReach};
use kubiq_proto::bus::{ClientId, Voice};
use kubiq_proto::ids::ProjectId;
use serde_json::Value;
use url::{Host, Url};

use super::super::space_user::{Pickable, SpaceUser};
use super::super::{AgentFacts, BrowserReach};
use super::{command, send, wait_load};

/// One command goes out this often. A page that is on a new site each time ends it.
const TRIES: usize = 4;

const NO_PLACE: &str = "The tab shows a page that is not available here: only public `https://` and `http://` pages are, and no page of this computer.";

pub(super) struct Call<'a> {
    pub facts: &'a AgentFacts,
    pub project: ProjectId,
    pub user: &'a SpaceUser,
    pub voice: &'a Voice,
    pub reach: &'a BrowserReach,
}

/// The site of an address, as a browser writes it, and the address itself. A name and a password in
/// the address are refused, because the browser would sign in with them.
fn site_of(address: &str) -> Result<(Url, String), String> {
    let url = Url::parse(address.trim())
        .map_err(|_| "`url` must be a whole address that starts with https:// or http://.")?;
    if !matches!(url.scheme(), "https" | "http") {
        return Err("Only https:// and http:// addresses are available.".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("The address must have no user name and no password.".into());
    }
    let here = match url.host() {
        None => true,
        Some(Host::Domain(name)) => {
            let name = name.trim_end_matches('.');
            name == "localhost" || name.ends_with(".localhost") || name.is_empty()
        }
        Some(Host::Ipv4(ip)) => this_computer(IpAddr::V4(ip)),
        Some(Host::Ipv6(ip)) => this_computer(IpAddr::V6(ip)),
    };
    if here {
        return Err("Addresses of this computer are not available in the browser.".into());
    }
    let site = url.origin().ascii_serialization();
    Ok((url, site))
}

fn this_computer(ip: IpAddr) -> bool {
    let ip = ip.to_canonical();
    // `0.0.0.0/8` reaches this computer too, on some systems.
    ip.is_loopback() || ip.is_unspecified() || matches!(ip, IpAddr::V4(v4) if v4.octets()[0] == 0)
}

/// Is this the address of a page that a space may use after a yes?
pub(crate) fn usable(address: &str) -> bool {
    site_of(address).is_ok()
}

impl Call<'_> {
    pub fn run(&self, tool: &str, arguments: &Value) -> Result<Value, String> {
        if tool == "browser_wait_load" {
            return wait_load(arguments, |cmd, bound| self.command(cmd, bound));
        }
        let mut cmd = command(tool, arguments)?;
        if let BrowserCmd::Open { url, .. } | BrowserCmd::Navigate { url, .. } = &mut cmd {
            let (whole, site) = site_of(url)?;
            *url = whole.into();
            // Nobody is asked about a site for a tab that is not available.
            self.reachable(&cmd)?;
            self.user.site(&site, true)?;
        }
        self.command(cmd, Duration::from_secs(BROWSER_TIMEOUT_SECS))
    }

    /// What the space may use now. A command on another tab is refused, in the same words for a tab
    /// that is there and for one that is not.
    fn reachable(&self, cmd: &BrowserCmd) -> Result<super::super::space_user::Held, String> {
        let held = self.user.browser()?;
        match cmd.tab() {
            Some(tab) if !held.tabs.iter().any(|one| one == tab) => Err(
                "This tab is not available. Use one from browser_open, or select one with `tools.pick({ kind: \"tab\" })`."
                    .into(),
            ),
            _ => Ok(held),
        }
    }

    fn command(&self, cmd: BrowserCmd, bound: Duration) -> Result<Value, String> {
        for _ in 0..TRIES {
            let held = self.reachable(&cmd)?;
            let space = SpaceReach {
                name: self.facts.name.clone(),
                tabs: held.tabs,
                sites: held.sites,
            };
            // A place only for the way to the window, so a dialog holds none of the agents.
            let slot = self.reach.claim();
            let slot = slot.ok_or("The browser is busy. Try again in a moment.")?;
            let said = send(
                self.facts,
                self.project,
                cmd.clone(),
                Some((self.user.window(), space)),
                self.voice,
                self.reach,
                bound,
            )?;
            drop(slot);
            if said.get(NEEDS_TAB).is_some() {
                self.user.selected(Pickable::Tab)?;
                continue;
            }
            let tab = said.get("tab").and_then(Value::as_str);
            if let Some(site) = said.get(NEEDS_SITE) {
                let site = site.as_str().unwrap_or_default();
                let (_, site) = site_of(site).map_err(|_| NO_PLACE)?;
                // The user selected the other tabs, and where they are is not for the script.
                let own = tab.is_some_and(|tab| held.opened.iter().any(|one| one == tab));
                self.user.site(&site, own)?;
                continue;
            }
            if let (BrowserCmd::Open { .. }, Some(tab)) = (&cmd, tab) {
                self.user.opened(tab)?;
            }
            return Ok(said);
        }
        Err("The page goes to another site again and again.".into())
    }
}

/// The tabs that a window shows in a project, for the dialog in which the user selects one: the id,
/// the title and the address. A page that no space may use is not one of them.
pub(crate) fn tabs(
    window: ClientId,
    project: ProjectId,
    voice: &Voice,
    reach: &BrowserReach,
) -> Result<Vec<(String, String, String)>, String> {
    let slot = reach.claim();
    let _slot = slot.ok_or("The browser is busy. Try again in a moment.")?;
    let (req_id, waiting) = reach.commands.raise_in("", Some(window));
    voice.say(kubiq_proto::messages::Message::BrowserCommand {
        project_id: project,
        req_id,
        cmd: BrowserCmd::ListTabs,
        space: None,
    });
    let bound = Duration::from_secs(BROWSER_TIMEOUT_SECS);
    let said = reach.commands.wait(req_id, &waiting, bound)?;
    let said: Value = serde_json::from_str(&said).unwrap_or_default();
    let all = said["tabs"].as_array().cloned().unwrap_or_default();
    let text = |tab: &Value, key: &str| tab[key].as_str().unwrap_or_default().to_string();
    let all = all
        .iter()
        .map(|tab| (text(tab, "tab"), text(tab, "title"), text(tab, "url")));
    Ok(all.filter(|(_, _, url)| usable(url)).collect())
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use kubiq_proto::bus::{self, FromClient, HostEnd};
    use kubiq_proto::messages::Message;
    use serde_json::json;

    use super::super::super::space_user::{AskSpaceUser, Held, Step};
    use super::*;
    use crate::browser::Commands;

    #[test]
    fn a_site_is_the_origin_that_a_browser_writes() {
        for (address, want) in [
            ("https://GitHub.com:443/a?b#c", "https://github.com"),
            ("http://a.example:80", "http://a.example"),
            ("https://a.example:8443/x", "https://a.example:8443"),
            ("https://bücher.example/", "https://xn--bcher-kva.example"),
            ("https://a.example\\@b.example/", "https://a.example"),
            (" https://192.168.1.1/ ", "https://192.168.1.1"),
        ] {
            assert_eq!(site_of(address).unwrap().1, want, "{address}");
        }
    }

    #[test]
    fn other_addresses_and_this_computer_are_refused() {
        for bad in [
            "javascript:alert(1)",
            "JavaScript:alert(1)",
            "data:text/html,x",
            "file:///etc/passwd",
            "about:blank",
            "blob:https://a.example/1",
            "view-source:https://a.example",
            "ftp://a.example",
            "a.example",
            "rust lifetimes",
            "",
            "https://",
            "https://ann:secret@a.example/",
            "https://ann@a.example/",
            "https://github.com@evil.example/",
            "http://localhost:3000",
            "http://LOCALHOST./",
            "http://a.localhost/",
            "http://127.0.0.1:1/",
            "http://127.1/",
            "http://2130706433/",
            "http://0x7f.1/",
            "http://0177.0.0.1/",
            "http://0.0.0.0/",
            "http://0.1.2.3/",
            "http://[::1]/",
            "http://[::]/",
            "http://[::ffff:127.0.0.1]/",
            "http://１２７.0.0.1/",
        ] {
            assert!(site_of(bad).is_err(), "{bad}");
        }
    }

    fn window() -> ClientId {
        bus::hub().0.connect().id()
    }

    /// A user who allows `yes`, and what was asked.
    #[derive(Default)]
    struct User {
        yes: Vec<&'static str>,
        held: Mutex<Held>,
        asked: Mutex<Vec<String>>,
    }

    impl AskSpaceUser for User {
        fn confirm(&self, _: Step) -> Result<(), String> {
            Err("no".into())
        }
        fn site(&self, origin: &str, name_it: bool) -> Result<(), String> {
            let mut held = self.held.lock().unwrap();
            if held.sites.iter().any(|s| s == origin) {
                return Ok(());
            }
            self.asked
                .lock()
                .unwrap()
                .push(format!("{origin} {name_it}"));
            match self.yes.contains(&origin) {
                true => held.sites.push(origin.into()),
                false => return Err("denied".into()),
            }
            Ok(())
        }
        fn selected(&self, _: Pickable) -> Result<Vec<String>, String> {
            self.asked.lock().unwrap().push("tab".into());
            self.held.lock().unwrap().tabs.push("browser:9".into());
            Ok(vec!["browser:9".into()])
        }
        fn browser(&self) -> Result<Held, String> {
            Ok(self.held.lock().unwrap().clone())
        }
        fn opened(&self, tab: &str) -> Result<(), String> {
            let mut held = self.held.lock().unwrap();
            held.tabs.push(tab.into());
            held.opened.push(tab.into());
            Ok(())
        }
        fn window(&self) -> ClientId {
            window()
        }
    }

    type Sent = Vec<(BrowserCmd, SpaceReach)>;

    /// Run one tool. `answer` answers each command. Gives the result and what the window got.
    fn run(
        user: &Arc<User>,
        tool: &str,
        args: Value,
        answer: impl Fn(usize, &BrowserCmd, &SpaceReach) -> Value + Send + 'static,
    ) -> (Result<Value, String>, Sent) {
        let (_hub, host): (_, HostEnd) = bus::hub();
        let commands = Arc::new(Commands::new());
        let reach = BrowserReach::new(commands.clone());
        let voice = host.voice();
        let got = Arc::new(Mutex::new(Sent::new()));
        let seen = got.clone();
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let over = done.clone();
        let thread = std::thread::spawn(move || {
            while !over.load(std::sync::atomic::Ordering::SeqCst) {
                let Ok(FromClient::Said { message, .. }) =
                    host.recv_timeout(Duration::from_millis(20))
                else {
                    continue;
                };
                let Message::BrowserCommand {
                    req_id, cmd, space, ..
                } = message
                else {
                    continue;
                };
                assert_eq!(commands.window(req_id), Some(window()));
                let space = *space.expect("a command of a space says so");
                let n = seen.lock().unwrap().len();
                let said = answer(n, &cmd, &space);
                seen.lock().unwrap().push((cmd, space));
                commands.finish(req_id, Ok(said.to_string()));
            }
        });
        let facts = AgentFacts {
            name: "Space A".into(),
            space_user: Some(SpaceUser(user.clone())),
            ..AgentFacts::default()
        };
        let call = Call {
            facts: &facts,
            project: ProjectId::generate(),
            user: facts.space_user.as_ref().unwrap(),
            voice: &voice,
            reach: &reach,
        };
        let said = call.run(tool, &args);
        done.store(true, std::sync::atomic::Ordering::SeqCst);
        thread.join().unwrap();
        let got = got.lock().unwrap().clone();
        (said, got)
    }

    fn asked(user: &User) -> Vec<String> {
        user.asked.lock().unwrap().clone()
    }

    #[test]
    fn a_tab_opens_only_on_an_allowed_site_and_is_then_usable() {
        let user = Arc::new(User {
            yes: vec!["https://a.example"],
            ..User::default()
        });
        let nothing = |_: usize, _: &BrowserCmd, _: &SpaceReach| panic!("no command goes out");
        for url in [
            "https://evil.example",
            "file:///etc/passwd",
            "http://localhost:1",
        ] {
            let (said, sent) = run(&user, "browser_open", json!({ "url": url }), nothing);
            assert!(said.is_err() && sent.is_empty(), "{url}");
        }
        assert_eq!(asked(&user), ["https://evil.example true"]);
        let args = json!({"url": "HTTPS://A.example:443/x"});
        let (said, sent) = run(
            &user,
            "browser_open",
            args,
            |_, _, _| json!({"tab": "browser:1", "url": "https://a.example/x", "new_tab": true}),
        );
        said.unwrap();
        assert!(matches!(&sent[0].0, BrowserCmd::Open { url, .. } if url == "https://a.example/x"));
        assert_eq!(sent[0].1.sites, ["https://a.example"]);
        assert_eq!(user.held.lock().unwrap().opened, ["browser:1"]);
    }

    /// The page moved. The user is asked, and the command goes out again with the new site.
    #[test]
    fn a_page_on_a_new_site_asks_first() {
        let user = Arc::new(User {
            yes: vec!["https://b.example"],
            held: Mutex::new(Held {
                tabs: vec!["browser:1".into(), "browser:2".into()],
                opened: vec!["browser:1".into()],
                sites: vec!["https://a.example".into()],
            }),
            ..User::default()
        });
        let moved = |site: &'static str, tab: &'static str| {
            move |_: usize, _: &BrowserCmd, space: &SpaceReach| match space
                .sites
                .iter()
                .any(|s| s == site)
            {
                true => json!({"tab": tab, "value": 1}),
                false => json!({ NEEDS_SITE: site, "tab": tab }),
            }
        };
        let eval = |tab: &str| json!({"tab": tab, "script": "1"});
        let window = moved("https://b.example", "browser:1");
        let (said, sent) = run(&user, "browser_eval", eval("browser:1"), window);
        assert_eq!(said.unwrap()["value"], 1);
        assert_eq!(sent.len(), 2);
        // In a tab that the user selected, the error does not name the site.
        let window = moved("https://bank.example", "browser:2");
        let (said, sent) = run(&user, "browser_eval", eval("browser:2"), window);
        assert!(!said.unwrap_err().contains("bank"));
        assert_eq!(sent.len(), 1);
        assert_eq!(
            asked(&user),
            ["https://b.example true", "https://bank.example false"]
        );
        // Nobody is asked about a page of this computer.
        let window = moved("http://127.0.0.1:4242", "browser:1");
        let (said, _) = run(&user, "browser_info", json!({"tab": "browser:1"}), window);
        assert_eq!(said.unwrap_err(), NO_PLACE);
        assert_eq!(asked(&user).len(), 2);
    }

    #[test]
    fn a_tab_of_the_user_is_out_of_reach() {
        let user = Arc::new(User {
            yes: vec!["https://a.example"],
            ..User::default()
        });
        let nothing = |_: usize, _: &BrowserCmd, _: &SpaceReach| panic!("no command goes out");
        for tool in [
            "browser_navigate",
            "browser_back",
            "browser_forward",
            "browser_reload",
            "browser_stop",
            "browser_close",
            "browser_get_content",
            "browser_eval",
            "browser_info",
            "browser_screenshot",
            "browser_set_viewport",
            "browser_wait_load",
        ] {
            let args = json!({"tab": "browser:7", "url": "https://a.example", "script": "1"});
            let (said, _) = run(&user, tool, args, nothing);
            assert!(said.unwrap_err().contains("not available"), "{tool}");
        }
        assert!(
            asked(&user).is_empty(),
            "nobody is asked for a tab out of reach"
        );
    }

    /// Without a tab the dialog opens, and the command then has the selected one.
    #[test]
    fn a_command_with_no_tab_asks_for_one() {
        let user = Arc::new(User::default());
        let (said, sent) = run(&user, "browser_stop", json!({}), |n, _, space| match n {
            0 => json!({ NEEDS_TAB: true }),
            _ => json!({"tab": space.tabs[0]}),
        });
        assert_eq!(said.unwrap(), json!({"tab": "browser:9"}));
        assert_eq!((sent.len(), asked(&user)), (2, vec!["tab".to_string()]));
    }

    #[test]
    fn a_page_that_always_moves_ends_the_call() {
        let user = Arc::new(User {
            yes: vec!["https://n.example"],
            held: Mutex::new(Held {
                tabs: vec!["browser:1".into()],
                ..Held::default()
            }),
            ..User::default()
        });
        let window = |_: usize, _: &BrowserCmd, _: &SpaceReach| json!({ NEEDS_SITE: "https://n.example", "tab": "browser:1" });
        let (said, sent) = run(&user, "browser_reload", json!({}), window);
        assert!(said.unwrap_err().contains("again and again"));
        assert_eq!(sent.len(), TRIES);
    }
}
