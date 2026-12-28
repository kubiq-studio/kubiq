//! The embedded browser a web panel draws in.
//!
//! A child webview is not an element: it is a native view the platform stacks **over** the whole
//! GPUI window, and it knows nothing about the dock, the tab strip or a modal. All this module
//! does is give it a rectangle each frame and take it away again the moment nothing asked for
//! one — which is what stops an Excalidraw canvas from floating over a settings page or over the
//! tab the user switched to.
//!
//! The mechanism is a mark and a sweep, both in prepaint:
//!
//! - [`element`] puts a zero-cost `canvas` beside the webview that marks its slot **seen**. It
//!   only runs when the panel that owns it is actually being drawn, which is the one fact GPUI
//!   will not tell us any other way — a dock tab that is not on screen is never rendered at all.
//! - [`sweeper`], the last child of the window's root, prepaints after every panel has and shows
//!   the seen ones, hides the rest, and clears the marks for the next frame.
//!
//! The registry is a thread-local rather than window state because every webview on the thread
//! has to be swept by whichever window is drawing, and because a `wry::WebView` is UI-thread-only
//! anyway. Slots are keyed by window as well as by tab, so one window's frame never hides
//! another's panels.
//!
//! **macOS and Windows only.** On Linux `gpui-webview` needs GTK and X11, so everywhere else
//! [`SUPPORTED`] is `false`, nothing here is compiled, and `app/web_panel.rs` keeps the external
//! browser that phase 5 shipped.

use gpui::{AnyElement, App, IntoElement, Window, div};
#[cfg(any(target_os = "macos", target_os = "windows"))]
use gpui::{ParentElement, Styled, canvas, px};

/// Whether this build can host a webview inside the window at all. The one thing the rest of the
/// interface asks before offering to edit in place.
pub const SUPPORTED: bool = cfg!(any(target_os = "macos", target_os = "windows"));

/// Whether a browser tab can be sent through a proxy ("Browse via remote"). WebView2 takes it as a
/// browser argument; macOS through wry's `mac-proxy` (macOS 14 symbols — the bundle's floor is 14.0).
pub const PROXY: bool = SUPPORTED;

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod platform {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use gpui::{App, AppContext as _, Entity, Window, WindowId};
    use gpui_webview::WebView;

    /// One open webview: the entity that lays it out, the window it belongs to, whether a panel
    /// asked for it this frame, and whether it is currently on screen.
    pub(super) struct Slot {
        pub(super) view: Entity<WebView>,
        pub(super) window: WindowId,
        pub(super) seen: bool,
        pub(super) shown: bool,
    }

    thread_local! {
        pub(super) static VIEWS: RefCell<HashMap<String, Slot>> =
            RefCell::new(HashMap::new());
    }

    /// Build a child webview over this window and register it under `key`.
    ///
    /// It starts hidden: the sweep is what puts it on screen, and only once a panel has asked for
    /// a rectangle. A webview that flashed at the window's origin before its first layout would
    /// be visible for exactly the frame the loader is meant to cover.
    pub(super) fn open(
        key: &str,
        url: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<(), String> {
        open_with(
            key,
            wry::WebViewBuilder::new().with_url(url),
            DEVTOOLS,
            window,
            cx,
        )
    }

    /// Whether a page that Kubiq trusts gets the inspector.
    pub(super) const DEVTOOLS: bool = cfg!(debug_assertions);

    /// [`open`] over a builder the caller already configured — the internal browser's, with its
    /// handlers on.
    pub(super) fn open_with(
        key: &str,
        builder: wry::WebViewBuilder<'_>,
        devtools: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<(), String> {
        let id = window.window_handle().window_id();
        // Spelled out rather than called as a method: `Window` carries both gpui's own
        // `window_handle` and `raw-window-handle`'s, and the inherent one wins.
        let raw = raw_window_handle::HasWindowHandle::window_handle(window)
            .map_err(|err| format!("this window has no native handle: {err}"))?;

        let webview = builder
            .with_devtools(devtools)
            .build_as_child(&raw)
            .map_err(|err| format!("could not start the embedded browser: {err}"))?;
        #[cfg(target_os = "macos")]
        super::quiet_host_input_context(&webview);

        let view = cx.new(|cx| WebView::new(webview, window, cx));
        view.update(cx, |view, _| view.hide());

        VIEWS.with(|views| {
            views.borrow_mut().insert(
                key.to_string(),
                Slot {
                    view,
                    window: id,
                    seen: false,
                    shown: false,
                },
            )
        });
        Ok(())
    }

    /// Drop a webview. The entity goes with the slot, and `WebView::drop` hides the native view.
    pub(super) fn close(key: &str) {
        VIEWS.with(|views| views.borrow_mut().remove(key));
    }

    pub(super) fn is_open(key: &str) -> bool {
        VIEWS.with(|views| views.borrow().contains_key(key))
    }

    pub(super) fn view(key: &str) -> Option<Entity<WebView>> {
        VIEWS.with(|views| views.borrow().get(key).map(|slot| slot.view.clone()))
    }

    pub(super) fn mark_seen(key: &str) {
        VIEWS.with(|views| {
            if let Some(slot) = views.borrow_mut().get_mut(key) {
                slot.seen = true;
            }
        });
    }

    /// Show what was asked for, hide what was not, and clear the marks — for `window` only.
    ///
    /// `suppressed` is the window saying "nothing may be on top of me this frame": a modal or a
    /// settings page is drawn by GPUI and a child webview would cover it.
    pub(super) fn sweep(window: WindowId, suppressed: bool, cx: &mut App) {
        let mut changed = Vec::new();
        VIEWS.with(|views| {
            for slot in views.borrow_mut().values_mut() {
                if slot.window != window {
                    continue;
                }
                let wanted = slot.seen && !suppressed;
                slot.seen = false;
                if wanted != slot.shown {
                    slot.shown = wanted;
                    changed.push((slot.view.clone(), wanted));
                }
            }
        });
        for (view, wanted) in changed {
            view.update(cx, |view, cx| {
                if wanted {
                    view.show();
                    // A webview that was hidden was never given bounds — `gpui-webview` skips that in
                    // prepaint while it is invisible — so it needs one more frame to be laid out,
                    // and this is what asks for it. Showing is what notifies, never staying
                    // shown, so there is no loop.
                    cx.notify();
                } else {
                    view.hide();
                }
            });
        }
    }
}

/// Open an embedded browser for `key` at `url`, or say why it could not be opened.
///
/// Idempotent: a key that already has one keeps it, because the session behind it is the same.
pub fn open(key: &str, url: &str, window: &mut Window, cx: &mut App) -> Result<(), String> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        if platform::is_open(key) {
            return Ok(());
        }
        platform::open(key, url, window, cx)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (key, url, window, cx);
        Err("an embedded browser is not available on this platform".to_string())
    }
}

/// What an internal-browser page reports. Pushed from the webview's handlers, which are `'static`
/// and know nothing of the window, and drained on the UI thread by `AppState`.
#[derive(Clone, Debug, PartialEq)]
pub enum BrowserEvent {
    Title(String),
    LoadStarted(String),
    LoadFinished(String),
    Navigated(String),
    /// A link the page wants somewhere else — `target=_blank`, `window.open`, ctrl/⌘-click.
    NewTab(String),
    /// The page was clicked or focused into, so it has the keyboard (see [`claim_keyboard`]).
    PageFocused,
    /// A script run for a pending command finished: the token it was started under, and the
    /// webview's JSON-encoded result.
    Script {
        token: u64,
        raw: String,
    },
    /// A snapshot of the visible page, as PNG bytes and their pixel size; empty when it could not
    /// be taken. `token` is the command that asked, `None` for the menu's clipboard copy.
    Screenshot {
        token: Option<u64>,
        png: Vec<u8>,
        size: (u32, u32),
    },
    /// The server asked for a username and password (HTTP Basic or Digest), and the page waits
    /// until [`answer_auth`]. `host` carries a port only when it is not the scheme's default;
    /// `failed` is the second ask after a wrong answer.
    Auth {
        host: String,
        realm: String,
        failed: bool,
    },
    /// A key or a menu row that enters or leaves the presentation (`app/present.rs`). Read from
    /// native events only: no page script can send it.
    Presentation(PresentationAsk),
}

/// What the user asked of the presentation while the page had the keyboard or the mouse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresentationAsk {
    /// The shortcut, or the row of the page's own menu.
    Toggle,
    /// Escape was pressed at this time. The page gets the key too.
    Escape(std::time::Instant),
}

/// The tabs that fill their window now, for the row of the page's own menu. The menu opens from a
/// native callback, which cannot read `AppState`.
static PRESENTED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Say whether tab `key` fills its window.
pub fn set_presented(key: &str, on: bool) {
    if let Ok(mut tabs) = PRESENTED.lock() {
        tabs.retain(|tab| tab != key);
        if on {
            tabs.push(key.to_string());
        }
    }
}

/// The row that enters or leaves the presentation of tab `key`, in the `⋯` menu and in the page's.
pub fn presentation_label(key: &str) -> &'static str {
    let on = PRESENTED
        .lock()
        .is_ok_and(|tabs| tabs.iter().any(|tab| tab == key));
    match on {
        true => "Exit full screen",
        false => "Enter full screen",
    }
}

static EVENTS: std::sync::Mutex<Vec<(String, BrowserEvent)>> = std::sync::Mutex::new(Vec::new());

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn push(key: &str, event: BrowserEvent) {
    if let Ok(mut events) = EVENTS.lock() {
        events.push((key.to_string(), event));
    }
}

/// What the pages of the tabs `mine` accepts have reported since the last call, oldest first.
///
/// The queue is process-wide but a window drains only its own tabs: another window's events stay
/// queued for it. An event for a key with no live webview at all (a tab closed under a late
/// callback) belongs to no one and is dropped.
pub fn take_events(mine: impl Fn(&str) -> bool) -> Vec<(String, BrowserEvent)> {
    let Ok(mut events) = EVENTS.lock() else {
        return Vec::new();
    };
    let mut taken = Vec::new();
    events.retain(|(key, event)| {
        if mine(key) {
            taken.push((key.clone(), event.clone()));
            false
        } else {
            is_open(key)
        }
    });
    taken
}

/// A newtab request is honoured only for a plain web address, and at most [`NEWTAB_BURST`] times a
/// second per tab: any page script can post one, so neither the scheme nor the rate is the page's.
#[cfg(any(target_os = "macos", target_os = "windows"))]
const NEWTAB_BURST: usize = 3;

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn newtab_allowed(
    url: &str,
    recent: &std::sync::Mutex<std::collections::VecDeque<std::time::Instant>>,
) -> bool {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return false;
    }
    let Ok(mut recent) = recent.lock() else {
        return false;
    };
    let now = std::time::Instant::now();
    while recent
        .front()
        .is_some_and(|at| now.duration_since(*at) > std::time::Duration::from_secs(1))
    {
        recent.pop_front();
    }
    if recent.len() >= NEWTAB_BURST {
        return false;
    }
    recent.push_back(now);
    true
}

/// Catches a ctrl/⌘-click (or a middle click) on a link, cancels it, and hands the address to the
/// host through the ipc handler: the page would otherwise open it in a window nobody asked for.
#[cfg(any(target_os = "macos", target_os = "windows"))]
const NEW_TAB_SCRIPT: &str = r#"
(function () {
  function hit(e) {
    if (!e.isTrusted) return;
    var a = e.target && e.target.closest ? e.target.closest('a[href]') : null;
    if (!a) return;
    e.preventDefault();
    e.stopPropagation();
    window.ipc.postMessage('newtab:' + a.href);
  }
  document.addEventListener('click', function (e) {
    if (e.ctrlKey || e.metaKey) hit(e);
  }, true);
  document.addEventListener('auxclick', function (e) {
    if (e.button === 1) hit(e);
  }, true);
  // The page took the keyboard: the host moves its own focus off the address field.
  function took() { window.ipc.postMessage('focus'); }
  document.addEventListener('mousedown', took, true);
  document.addEventListener('focusin', took, true);
})();
"#;

/// Open an internal-browser webview for `key` at `url`: a raw webview with handlers that report
/// into [`take_events`]. Idempotent, like [`open`].
pub fn open_browser(
    key: &str,
    url: &str,
    profile: crate::state::browser::Profile,
    persist: bool,
    proxy: Option<(&str, u16)>,
    window: &mut Window,
    cx: &mut App,
) -> Result<(), String> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        if platform::is_open(key) {
            return Ok(());
        }
        let (k_title, k_load, k_nav, k_win, k_ipc) = (
            key.to_string(),
            key.to_string(),
            key.to_string(),
            key.to_string(),
            key.to_string(),
        );
        let recent = std::sync::Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new()));
        let recent_win = recent.clone();
        let builder = profiled_builder(profile, persist, proxy)
            .with_url(url)
            .with_initialization_script(NEW_TAB_SCRIPT)
            .with_document_title_changed_handler(move |title| {
                push(&k_title, BrowserEvent::Title(title))
            })
            .with_on_page_load_handler(move |event, url| {
                push(
                    &k_load,
                    match event {
                        wry::PageLoadEvent::Started => BrowserEvent::LoadStarted(url),
                        wry::PageLoadEvent::Finished => BrowserEvent::LoadFinished(url),
                    },
                )
            })
            .with_navigation_handler(move |url| {
                push(&k_nav, BrowserEvent::Navigated(url));
                true
            })
            .with_new_window_req_handler(move |url, _| {
                if newtab_allowed(&url, &recent_win) {
                    push(&k_win, BrowserEvent::NewTab(url));
                }
                wry::NewWindowResponse::Deny
            })
            .with_ipc_handler(move |request| {
                if request.body() == "focus" {
                    push(&k_ipc, BrowserEvent::PageFocused);
                } else if let Some(url) = request.body().strip_prefix("newtab:")
                    && newtab_allowed(url, &recent)
                {
                    push(&k_ipc, BrowserEvent::NewTab(url.to_string()));
                }
            });
        platform::open_with(key, builder, platform::DEVTOOLS, window, cx)?;
        if let Some(view) = platform::view(key) {
            auth::register(view.read(cx).raw(), key, profile.dir_name());
            presentation::register(view.read(cx).raw(), key);
        }
        Ok(())
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (key, url, profile, persist, proxy, window, cx);
        Err("an embedded browser is not available on this platform".to_string())
    }
}

/// A builder on `profile`'s cookie jar and storage. macOS keys a persistent data store by a
/// 16-byte id (macOS 14 and later; older systems fall back to the shared store); Windows keeps a
/// directory per profile.
///
/// `proxy` ([`PROXY`] builds only) is the saved remote's id and the loopback port of its proxy:
/// every request goes through `127.0.0.1:<port>`, from a store of its own per profile and remote
/// ([`proxied_store`]) — WebKit proxies per data store, and WebView2 fixes browser arguments per
/// data directory and process. The loopback is proxied too (`<-loopback>`): on a remote,
/// `localhost` is the far machine's.
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn profiled_builder(
    profile: crate::state::browser::Profile,
    persist: bool,
    proxy: Option<(&str, u16)>,
) -> wry::WebViewBuilder<'static> {
    #[cfg(target_os = "windows")]
    {
        if let Some((save_id, port)) = proxy {
            use wry::WebViewBuilderExtWindows as _;
            thread_local! {
                static PROXIED: std::cell::RefCell<
                    std::collections::HashMap<
                        (crate::state::browser::Profile, String, Option<u16>),
                        *mut wry::WebContext,
                    >,
                > = std::cell::RefCell::new(std::collections::HashMap::new());
            }
            let slot = proxied_store(profile, save_id, port);
            let context = PROXIED.with(|contexts| {
                *contexts
                    .borrow_mut()
                    .entry((profile, save_id.to_string(), slot))
                    .or_insert_with(|| {
                        let mut name = format!("via-remote-{}", sanitise(save_id));
                        if let Some(port) = slot {
                            name.push_str(&format!("-{port}"));
                        }
                        let dir = windows_profile_dir(profile).join(name);
                        Box::into_raw(Box::new(wry::WebContext::new(Some(dir))))
                    })
            });
            // SAFETY: leaked like the profiles' contexts below, and only used on the UI thread.
            let builder = wry::WebViewBuilder::new_with_web_context(unsafe { &mut *context })
                .with_incognito(!persist)
                // wry's own defaults, which an explicit argument list replaces, then the proxy.
                .with_additional_browser_args(format!(
                    "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
                     --proxy-server=http://127.0.0.1:{port} --proxy-bypass-list=<-loopback>"
                ));
            return builder;
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some((save_id, port)) = proxy {
            use wry::WebViewBuilderExtDarwin as _;
            // WebKit sets the proxy on the data store, which every tab of a profile shares — so a
            // proxied tab gets a store of its own per profile and remote, derived from the
            // profile's id and a stable hash of the remote (an ephemeral one is already its own).
            let builder = if persist {
                let mut id = profile.data_id();
                let mut salt = save_id.to_string();
                if let Some(port) = proxied_store(profile, save_id, port) {
                    salt.push_str(&format!(":{port}"));
                }
                for (byte, hash) in id[8..].iter_mut().zip(fnv1a(&salt).to_be_bytes()) {
                    *byte ^= hash;
                }
                id[7] ^= 0xa5;
                wry::WebViewBuilder::new().with_data_store_identifier(id)
            } else {
                wry::WebViewBuilder::new().with_incognito(true)
            };
            return builder.with_proxy_config(wry::ProxyConfig::Http(wry::ProxyEndpoint {
                host: "127.0.0.1".into(),
                port: port.to_string(),
            }));
        }
    }
    // Ephemeral: a non-persistent store, so nothing reaches disk and there is no profile to name.
    if !persist {
        return wry::WebViewBuilder::new().with_incognito(true);
    }
    #[cfg(target_os = "macos")]
    {
        use wry::WebViewBuilderExtDarwin as _;
        wry::WebViewBuilder::new().with_data_store_identifier(profile.data_id())
    }
    #[cfg(target_os = "windows")]
    {
        // Leaked once per profile: the context has to outlive the webview built over it, and a
        // handful of profiles per process is all there ever is.
        thread_local! {
            static CONTEXTS: std::cell::RefCell<
                std::collections::HashMap<crate::state::browser::Profile, *mut wry::WebContext>,
            > = std::cell::RefCell::new(std::collections::HashMap::new());
        }
        let context = CONTEXTS.with(|contexts| {
            *contexts.borrow_mut().entry(profile).or_insert_with(|| {
                Box::into_raw(Box::new(wry::WebContext::new(Some(windows_profile_dir(
                    profile,
                )))))
            })
        });
        // SAFETY: the context is leaked, so it outlives every webview, and it is only ever handed
        // out on this one (UI) thread.
        wry::WebViewBuilder::new_with_web_context(unsafe { &mut *context })
    }
}

#[cfg(target_os = "windows")]
fn windows_profile_dir(profile: crate::state::browser::Profile) -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default())
        .join("Kubiq")
        .join("browser")
        .join(profile.dir_name())
}

/// Which store a proxied tab of `profile` on remote `save_id` uses, given its proxy's `port`:
/// `None` is the stable one — keyed by profile and remote, so its cookies survive a restart — and
/// `Some(port)` a store of that port's own.
///
/// The first port seen for a profile and remote in this process owns the stable store. The app
/// rebinds the same port on a restart where it can (`AppState::browser_proxy_port`), so a
/// different port is rare: the old one was taken, or another window runs its own proxy. It cannot
/// share the store, because WebView2 fixes `--proxy-server` per data directory while that
/// directory's browser process lives (a new value would be silently ignored), and on macOS the
/// store's proxy is shared by every tab on it — so it gets a store of its own, for this run only.
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn proxied_store(profile: crate::state::browser::Profile, save_id: &str, port: u16) -> Option<u16> {
    thread_local! {
        static FIRST: std::cell::RefCell<
            std::collections::HashMap<(crate::state::browser::Profile, String), u16>,
        > = std::cell::RefCell::new(std::collections::HashMap::new());
    }
    FIRST.with(|first| {
        let mut first = first.borrow_mut();
        let owner = *first.entry((profile, save_id.to_string())).or_insert(port);
        (owner != port).then_some(port)
    })
}

/// A saved host's id as a directory-name fragment.
#[cfg(target_os = "windows")]
fn sanitise(save_id: &str) -> String {
    save_id
        .chars()
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' => c,
            _ => '_',
        })
        .collect()
}

/// 64-bit FNV-1a: a hash stable across builds and Rust versions, unlike `DefaultHasher`, so a
/// store id derived from it keys the same cookies every run.
#[cfg(target_os = "macos")]
fn fnv1a(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// Page zoom for the webview behind `key`.
pub fn zoom(key: &str, factor: f64, cx: &App) -> Result<(), String> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        let view = platform::view(key).ok_or("no browser behind this tab")?;
        view.read(cx)
            .raw()
            .zoom(factor)
            .map_err(|err| err.to_string())
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (key, factor, cx);
        Err("an embedded browser is not available on this platform".to_string())
    }
}

/// Reload the page behind `key` bypassing the cache: `Ok(true)` when it was, `Ok(false)` where the
/// platform has no such reload (the caller reloads plainly), `Err` when there is no webview.
pub fn reload_from_origin(key: &str, cx: &App) -> Result<bool, String> {
    #[cfg(target_os = "macos")]
    {
        use wry::WebViewExtMacOS as _;
        let view = platform::view(key).ok_or("no browser behind this tab")?;
        let webview = view.read(cx).raw().webview();
        // SAFETY: `-[WKWebView reloadFromOrigin:]`, the action form, with a nil sender; main thread.
        let _: () = unsafe {
            objc2::msg_send![&*webview, reloadFromOrigin: std::ptr::null::<objc2::runtime::AnyObject>()]
        };
        Ok(true)
    }
    #[cfg(target_os = "windows")]
    {
        platform::view(key).ok_or("no browser behind this tab")?;
        let _ = cx;
        Ok(false)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (key, cx);
        Err("an embedded browser is not available on this platform".to_string())
    }
}

/// Clear a profile's cookies, storage and cache. `live` is a webview built on it, when one is up:
/// its store is in use, so it is cleared in place. With none, the store itself is removed.
pub fn reset_profile(live: Option<&str>, profile: crate::state::browser::Profile, cx: &App) {
    if let Some(key) = live {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        if let Some(view) = platform::view(key) {
            if let Err(err) = view.read(cx).raw().clear_all_browsing_data() {
                tracing::warn!("browser: could not clear the profile: {err}");
            }
        }
        let _ = (key, cx);
        return;
    }
    let _ = cx;
    #[cfg(target_os = "macos")]
    {
        use wry::WebViewExtDarwin as _;
        wry::WebView::remove_data_store(&profile.data_id(), |result| {
            if let Err(err) = result {
                tracing::debug!("browser: no data store to remove: {err}");
            }
        });
    }
    #[cfg(target_os = "windows")]
    {
        let _ = std::fs::remove_dir_all(windows_profile_dir(profile));
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = profile;
}

/// Run script in the page behind `key`.
pub fn eval(key: &str, js: &str, cx: &App) -> Result<(), String> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        let view = platform::view(key).ok_or("no browser behind this tab")?;
        view.read(cx)
            .raw()
            .evaluate_script(js)
            .map_err(|err| err.to_string())
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (key, js, cx);
        Err("an embedded browser is not available on this platform".to_string())
    }
}

/// [`eval`] with the script's result — a JSON-encoded string — handed to `callback`. The callback
/// runs on the webview's own thread and has to be `Send`.
pub fn eval_with_callback(
    key: &str,
    js: &str,
    cx: &App,
    callback: impl Fn(String) + Send + 'static,
) -> Result<(), String> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        let view = platform::view(key).ok_or("no browser behind this tab")?;
        view.read(cx)
            .raw()
            .evaluate_script_with_callback(js, callback)
            .map_err(|err| err.to_string())
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (key, js, cx, callback);
        Err("an embedded browser is not available on this platform".to_string())
    }
}

/// [`eval_with_callback`] whose result comes back through [`take_events`] as
/// [`BrowserEvent::Script`] under `token` — the way to answer on the UI thread from a callback that
/// runs on the webview's.
pub fn eval_token(key: &str, js: &str, token: u64, cx: &App) -> Result<(), String> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        let owner = key.to_string();
        eval_with_callback(key, js, cx, move |raw| {
            push(&owner, BrowserEvent::Script { token, raw })
        })
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (key, js, token, cx);
        Err("an embedded browser is not available on this platform".to_string())
    }
}

/// Whether [`screenshot`] can do anything on this platform.
pub const SCREENSHOT: bool = cfg!(target_os = "macos");

/// Snapshot the visible page; the PNG arrives as [`BrowserEvent::Screenshot`] under `token`,
/// scaled down proportionally so neither side exceeds `max` when one is given. macOS only, through
/// `WKWebView takeSnapshotWithConfiguration:completionHandler:`.
pub fn screenshot(key: &str, max: Option<u32>, token: Option<u64>, cx: &App) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let owner = key.to_string();
        take_snapshot(key, cx, move |img| {
            let (png, size) = img
                .and_then(|mut img| {
                    // `resize` keeps the aspect ratio, fitting inside the box it is given.
                    if let Some(max) = max
                        && (img.width() > max || img.height() > max)
                    {
                        img = img.resize(max, max, image::imageops::FilterType::Triangle);
                    }
                    let size = (img.width(), img.height());
                    let mut out = std::io::Cursor::new(Vec::new());
                    img.write_to(&mut out, image::ImageFormat::Png).ok()?;
                    Some((out.into_inner(), size))
                })
                .unwrap_or_default();
            push(&owner, BrowserEvent::Screenshot { token, png, size });
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (key, max, token, cx);
        Err("screenshots are not available on this platform".to_string())
    }
}

/// Snapshot the visible page as RGBA for the window capture's composite. The picture arrives on
/// the returned channel, once; `None` is a snapshot WebKit could not take, and a dropped sender is
/// a webview closed before it answered. macOS only, like [`screenshot`].
pub fn snapshot(key: &str, cx: &App) -> Result<flume::Receiver<Option<image::RgbaImage>>, String> {
    #[cfg(target_os = "macos")]
    {
        let (tx, rx) = flume::bounded(1);
        take_snapshot(key, cx, move |img| {
            tx.send(img.map(|img| img.to_rgba8())).ok();
        })?;
        Ok(rx)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (key, cx);
        Err("web view snapshots are not available on this platform".to_string())
    }
}

/// `WKWebView takeSnapshotWithConfiguration:completionHandler:` over `key`'s page, decoded; `done`
/// gets `None` when WebKit sent no image or one that does not decode.
#[cfg(target_os = "macos")]
fn take_snapshot(
    key: &str,
    cx: &App,
    done: impl Fn(Option<image::DynamicImage>) + 'static,
) -> Result<(), String> {
    use objc2_app_kit::NSImage;
    use objc2_foundation::NSError;
    use objc2_web_kit::WKSnapshotConfiguration;
    use wry::WebViewExtMacOS as _;

    let view = platform::view(key).ok_or("no browser behind this tab")?;
    let webview = view.read(cx).raw().webview();
    let handler = block2::RcBlock::new(move |image: *mut NSImage, _: *mut NSError| {
        done(
            unsafe { image.as_ref() }
                .and_then(|image| image.TIFFRepresentation())
                .and_then(|tiff| {
                    image::load_from_memory_with_format(&tiff.to_vec(), image::ImageFormat::Tiff)
                        .ok()
                }),
        );
    });
    let mtm = objc2::MainThreadMarker::new().ok_or("not on the main thread")?;
    let config = unsafe { WKSnapshotConfiguration::new(mtm) };
    unsafe { webview.takeSnapshotWithConfiguration_completionHandler(Some(&config), &handler) };
    Ok(())
}

/// The webviews on screen in `window` and their rectangles, in the window's logical pixels — what
/// a capture of the window's own scene does not contain, because a webview is a native view
/// stacked over it.
pub fn shown_in(window: &Window, cx: &App) -> Vec<(String, gpui::Bounds<gpui::Pixels>)> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        let id = window.window_handle().window_id();
        platform::VIEWS.with(|views| {
            views
                .borrow()
                .iter()
                .filter(|(_, slot)| slot.window == id && slot.shown)
                .filter_map(|(key, slot)| {
                    let view = slot.view.read(cx);
                    view.visible().then(|| (key.clone(), view.bounds()))
                })
                .collect()
        })
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (window, cx);
        Vec::new()
    }
}

/// How wide the page behind `key` was last laid out, in logical pixels; `None` before its first
/// frame on screen.
pub fn laid_out_width(key: &str, cx: &App) -> Option<f32> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        let width = f32::from(platform::view(key)?.read(cx).bounds().size.width);
        (width > 0.0).then_some(width)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (key, cx);
        None
    }
}

/// Whether an address stays inside `scope`, the only place a guarded page may be. The scope is an
/// address that ends with `/`, so `http://127.0.0.1:80/` never admits port 8000.
#[cfg_attr(
    not(any(target_os = "macos", target_os = "windows", test)),
    allow(dead_code)
)]
fn in_scope(url: &str, scope: &str) -> bool {
    scope.ends_with('/') && url.starts_with(scope) && !url[scope.len()..].contains("..")
}

/// Runs before the first script of a guarded page. WebRTC sends packets that no content policy
/// stops, and the capture calls would ask the user in the name of Kubiq.
#[cfg(any(target_os = "macos", target_os = "windows"))]
const GUARD_SCRIPT: &str = r#"
(function () {
  var none = { value: undefined, writable: false, configurable: false };
  ['RTCPeerConnection', 'webkitRTCPeerConnection', 'RTCDataChannel'].forEach(function (name) {
    try { Object.defineProperty(window, name, none); } catch (e) {}
  });
  ['mediaDevices', 'getUserMedia', 'webkitGetUserMedia', 'geolocation'].forEach(function (name) {
    try { Object.defineProperty(Navigator.prototype, name, none); } catch (e) {}
  });
})();
"#;

/// Open an embedded browser for a page that Kubiq does **not** trust, such as one of a plugin.
/// Idempotent, like [`open`].
///
/// The page stays inside `scope`: a navigation to any other address is refused, and so is every
/// new window and every download. Its store is in memory and goes with the browser. It has no
/// inspector, no message to the application, no WebRTC and no camera. What it may `fetch` is the
/// business of the content policy that its own server sends.
///
/// On Windows all in-memory stores of a process are one, so two guarded pages share cookies.
pub fn open_guarded(
    key: &str,
    url: &str,
    scope: &str,
    window: &mut Window,
    cx: &mut App,
) -> Result<(), String> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        if platform::is_open(key) {
            return Ok(());
        }
        if !in_scope(url, scope) {
            return Err("the page is outside the scope it asks for".to_string());
        }
        let scope = scope.to_string();
        let builder = wry::WebViewBuilder::new()
            .with_incognito(true)
            .with_initialization_script(GUARD_SCRIPT)
            .with_navigation_handler(move |url| in_scope(&url, &scope))
            .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
            .with_download_started_handler(|_, _| false)
            .with_url(url);
        platform::open_with(key, builder, false, window, cx)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (key, url, scope, window, cx);
        Err("an embedded browser is not available on this platform".to_string())
    }
}

/// Navigate the page behind `key`.
pub fn load(key: &str, url: &str, cx: &App) -> Result<(), String> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        let view = platform::view(key).ok_or("no browser behind this tab")?;
        view.read(cx)
            .raw()
            .load_url(url)
            .map_err(|err| err.to_string())
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (key, url, cx);
        Err("an embedded browser is not available on this platform".to_string())
    }
}

/// Where the page behind `key` is now. `None` before any page has committed.
pub fn current_url(key: &str, cx: &App) -> Option<String> {
    // Not `wry`'s `url()` on macOS: it unwraps `WKWebView.URL`, which is nil until a page commits —
    // a tab opened straight at an address that refuses the connection never gets one, and the
    // panic on the UI thread took the whole window with it.
    #[cfg(target_os = "macos")]
    {
        use wry::WebViewExtMacOS as _;
        let webview = platform::view(key)?.read(cx).raw().webview();
        let url = unsafe { webview.URL() }?;
        url.absoluteString().map(|url| url.to_string())
    }
    #[cfg(target_os = "windows")]
    {
        platform::view(key)?.read(cx).raw().url().ok()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (key, cx);
        None
    }
}

/// Close the one behind `key`. Silent when there is none — a tab may close before it ever had one.
pub fn close(key: &str) {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        auth::forget(key);
        #[cfg(target_os = "macos")]
        presentation::forget(key);
        platform::close(key);
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = key;
}

/// Answer the HTTP authentication question tab `key` raised ([`BrowserEvent::Auth`]): a username
/// and password signs in, `None` lets the page load without them — the server's own 401 page.
/// Silent when nothing is waiting.
pub fn answer_auth(key: &str, credentials: Option<(String, String)>) {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    auth::answer(key, credentials);
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = (key, credentials);
}

/// Credentials typed into an address (`https://user:pass@host/`), held for tab `key`'s first
/// challenge from `host:port`. The address itself is loaded without them, so they never reach the
/// address field or the history.
pub fn remember_url_credentials(key: &str, host: &str, port: u16, user: String, pass: String) {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    auth::remember_url(key, host, port, user, pass);
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = (key, host, port, user, pass);
}

// ── HTTP authentication (Windows) ───────────────────────────────────────
//
// WebView2 raises `BasicAuthenticationRequested` (`ICoreWebView2_10`) for a Basic challenge; with
// no handler it shows its own dialog. [`auth::register`] adds a handler to each browser tab's
// webview (web panels get none, so they keep WebView2's default): it answers from what it holds,
// or takes the event's deferral, parks it, and asks the window through [`BrowserEvent::Auth`] —
// the same modal and the same keying as macOS. A parked event is completed on the answer, on
// Cancel (`SetCancel(true)`: the server's own 401 page), or when the tab closes.
//
// WebView2 says nothing like WebKit's `previousFailureCount`, so a second challenge for a space
// this module already answered *is* the failure: the pair is forgotten and the user asked again,
// rather than the same wrong answer being sent for ever.

#[cfg(target_os = "windows")]
mod auth {
    use std::cell::RefCell;
    use std::collections::{HashMap, HashSet};

    use webview2_com::BasicAuthenticationRequestedEventHandler;
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2_10, ICoreWebView2BasicAuthenticationRequestedEventArgs, ICoreWebView2Deferral,
    };
    use windows_core::{HSTRING, Interface as _, PWSTR};

    use super::BrowserEvent;
    use crate::state::browser;

    /// What a credential answers for: the tab's profile, and the server's protection space.
    #[derive(Clone, PartialEq, Eq, Hash)]
    struct Space {
        profile: String,
        host: String,
        port: u16,
        realm: String,
    }

    /// One parked event. Dropped unanswered (Cancel, a closed tab, teardown) it cancels, and it
    /// always completes its deferral — WebView2 holds the navigation until it does.
    struct Parked {
        args: ICoreWebView2BasicAuthenticationRequestedEventArgs,
        deferral: ICoreWebView2Deferral,
        answered: bool,
    }

    impl Parked {
        fn answer(mut self, user: &str, pass: &str) {
            // SAFETY: COM calls on the UI thread the event was raised on.
            unsafe {
                if let Ok(response) = self.args.Response() {
                    let _ = response.SetUserName(&HSTRING::from(user));
                    let _ = response.SetPassword(&HSTRING::from(pass));
                    self.answered = true;
                }
            }
        }
    }

    impl Drop for Parked {
        fn drop(&mut self) {
            // SAFETY: as above; a webview already gone only fails the calls, which are ignored.
            unsafe {
                if !self.answered {
                    let _ = self.args.SetCancel(true);
                }
                let _ = self.deferral.Complete();
            }
        }
    }

    struct Waiting {
        space: Space,
        parked: Vec<Parked>,
    }

    #[derive(Default)]
    struct Auth {
        saved: HashMap<Space, (String, String)>,
        /// Spaces answered since their last challenge: a second challenge means the answer failed.
        answered: HashSet<Space>,
        /// From an address's userinfo, by tab, host and port — the realm is not known yet.
        from_url: HashMap<(String, String, u16), (String, String)>,
        waiting: HashMap<String, Waiting>,
    }

    thread_local! {
        static AUTH: RefCell<Auth> = RefCell::new(Auth::default());
    }

    /// Answer tab `key`'s challenges on this webview from here on.
    pub(super) fn register(webview: &wry::WebView, key: &str, profile: String) {
        use wry::WebViewExtWindows as _;
        let Ok(webview) = webview.webview().cast::<ICoreWebView2_10>() else {
            tracing::warn!(target: "kubiq::browser", "WebView2 older than ICoreWebView2_10; its own sign-in dialog stays");
            return;
        };
        let key = key.to_string();
        let handler = BasicAuthenticationRequestedEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                challenge(&key, &profile, args);
            }
            Ok(())
        }));
        let mut token = 0i64;
        // SAFETY: a COM registration on the UI thread; the handler lives as long as the webview.
        if let Err(err) = unsafe { webview.add_BasicAuthenticationRequested(&handler, &mut token) }
        {
            tracing::warn!(target: "kubiq::browser", "sign-in handler not added: {err}");
        }
    }

    pub(super) fn forget(key: &str) {
        let waiting = AUTH.with_borrow_mut(|auth| {
            auth.from_url.retain(|(tab, _, _), _| tab != key);
            auth.waiting.remove(key)
        });
        // Outside the borrow: each `Parked` cancels and completes as it drops.
        drop(waiting);
    }

    pub(super) fn remember_url(key: &str, host: &str, port: u16, user: String, pass: String) {
        AUTH.with_borrow_mut(|auth| {
            auth.from_url
                .insert((key.to_string(), host.to_lowercase(), port), (user, pass))
        });
    }

    pub(super) fn answer(key: &str, credentials: Option<(String, String)>) {
        let Some(mut waiting) = AUTH.with_borrow_mut(|auth| {
            let waiting = auth.waiting.remove(key)?;
            if let Some(credentials) = &credentials {
                auth.saved
                    .insert(waiting.space.clone(), credentials.clone());
                auth.answered.insert(waiting.space.clone());
            }
            Some(waiting)
        }) else {
            return;
        };
        for parked in waiting.parked.drain(..) {
            match &credentials {
                Some((user, pass)) => parked.answer(user, pass),
                None => drop(parked),
            }
        }
    }

    fn read(get: impl FnOnce(*mut PWSTR) -> windows_core::Result<()>) -> String {
        let mut value = PWSTR::null();
        match get(&mut value) {
            Ok(()) => webview2_com::take_pwstr(value),
            Err(_) => String::new(),
        }
    }

    enum Next {
        Default,
        Answer(String, String),
        Wait,
        Ask(Space, bool),
    }

    fn challenge(
        key: &str,
        profile: &str,
        args: ICoreWebView2BasicAuthenticationRequestedEventArgs,
    ) {
        // SAFETY: COM getters on the UI thread the event was raised on.
        let uri = read(|value| unsafe { args.Uri(value) });
        let header = read(|value| unsafe { args.Challenge(value) });
        let Some((host, port)) = browser::host_port(&uri) else {
            return;
        };
        let space = Space {
            profile: profile.to_string(),
            host,
            port,
            realm: browser::challenge_realm(&header),
        };
        let next = AUTH.with_borrow_mut(|auth| {
            let url_slot = (key.to_string(), space.host.clone(), port);
            let failed = auth.answered.remove(&space);
            if failed {
                auth.saved.remove(&space);
                auth.from_url.remove(&url_slot);
            } else if let Some((user, pass)) = auth.saved.get(&space).cloned() {
                auth.answered.insert(space.clone());
                return Next::Answer(user, pass);
            } else if let Some(found) = auth.from_url.remove(&url_slot) {
                auth.saved.insert(space.clone(), found.clone());
                auth.answered.insert(space.clone());
                return Next::Answer(found.0, found.1);
            }
            match auth.waiting.get(key) {
                Some(waiting) if waiting.space == space => Next::Wait,
                // One question per tab: a second space while one is open gets WebView2's own.
                Some(_) => Next::Default,
                None => Next::Ask(space.clone(), failed),
            }
        });
        let park = |args: ICoreWebView2BasicAuthenticationRequestedEventArgs| {
            // SAFETY: as above.
            unsafe { args.GetDeferral() }.ok().map(|deferral| Parked {
                args,
                deferral,
                answered: false,
            })
        };
        match next {
            Next::Default => {}
            Next::Answer(user, pass) => {
                // SAFETY: as above.
                if let Ok(response) = unsafe { args.Response() } {
                    unsafe {
                        let _ = response.SetUserName(&HSTRING::from(user));
                        let _ = response.SetPassword(&HSTRING::from(pass));
                    }
                }
            }
            Next::Wait => {
                if let Some(parked) = park(args) {
                    AUTH.with_borrow_mut(|auth| {
                        if let Some(waiting) = auth.waiting.get_mut(key) {
                            waiting.parked.push(parked);
                        }
                    });
                }
            }
            Next::Ask(space, failed) => {
                let Some(parked) = park(args) else {
                    return;
                };
                let host = if matches!(space.port, 80 | 443) {
                    space.host.clone()
                } else {
                    format!("{}:{}", space.host, space.port)
                };
                let realm = space.realm.clone();
                AUTH.with_borrow_mut(|auth| {
                    auth.waiting.insert(
                        key.to_string(),
                        Waiting {
                            space,
                            parked: vec![parked],
                        },
                    )
                });
                super::push(
                    key,
                    BrowserEvent::Auth {
                        host,
                        realm,
                        failed,
                    },
                );
            }
        }
    }
}

// ── HTTP authentication (macOS) ─────────────────────────────────────────
//
// `wry`'s `WryNavigationDelegate` does not implement
// `webView:didReceiveAuthenticationChallenge:completionHandler:`, so WebKit falls back to default
// handling and a Basic-protected page is only ever its 401. [`auth::install`] adds the method to
// that class at runtime (once per process, like `quiet_host_input_context`). For a browser tab's
// webview it answers a password challenge from what it already holds, or parks the completion
// handler and asks the window through [`BrowserEvent::Auth`]; every other challenge, and every
// webview that is not a browser tab (a web panel), gets WebKit's default handling unchanged.
//
// Credentials live in this thread-local only, keyed by profile, host, port and realm: never on
// disk, never logged. `ForSession` hands them to WebKit for the life of its network session too,
// which is memory as well. Windows has its own module of the same shape, above.

#[cfg(target_os = "macos")]
mod auth {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use block2::{DynBlock, RcBlock};
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, Sel};
    use objc2_foundation::{
        NSInteger, NSString, NSURLAuthenticationChallenge, NSURLAuthenticationMethodHTTPBasic,
        NSURLAuthenticationMethodHTTPDigest, NSURLCredential, NSURLCredentialPersistence,
    };

    use super::BrowserEvent;

    /// `NSURLSessionAuthChallengeDisposition`'s values.
    const USE_CREDENTIAL: NSInteger = 0;
    const DEFAULT_HANDLING: NSInteger = 1;
    const CANCEL: NSInteger = 2;

    type Handler = DynBlock<dyn Fn(NSInteger, *mut NSURLCredential)>;

    /// What a credential answers for: the tab's profile (a private tab never borrows the common
    /// one's), and the server's protection space.
    #[derive(Clone, PartialEq, Eq, Hash)]
    struct Space {
        profile: String,
        host: String,
        port: i64,
        realm: String,
    }

    /// One tab's open question, and every handler waiting on the same space (a page's
    /// subresources challenge alongside it).
    struct Waiting {
        space: Space,
        handlers: Vec<RcBlock<dyn Fn(NSInteger, *mut NSURLCredential)>>,
    }

    /// A completion handler WebKit gave out must be called before it is released — a tab closed,
    /// or the thread-local torn down at quit, would otherwise raise inside a Rust drop.
    impl Drop for Waiting {
        fn drop(&mut self) {
            for handler in self.handlers.drain(..) {
                handler.call((CANCEL, std::ptr::null_mut()));
            }
        }
    }

    #[derive(Default)]
    struct Auth {
        /// A browser tab's `WKWebView`, by address: its key and its profile.
        tabs: HashMap<usize, (String, String)>,
        saved: HashMap<Space, (String, String)>,
        /// From an address's userinfo, by tab, host and port — the realm is not known yet.
        from_url: HashMap<(String, String, i64), (String, String)>,
        waiting: HashMap<String, Waiting>,
    }

    thread_local! {
        static AUTH: RefCell<Auth> = RefCell::new(Auth::default());
    }

    /// Answer tab `key`'s challenges for this webview from here on.
    pub(super) fn register(webview: &wry::WebView, key: &str, profile: String) {
        use wry::WebViewExtMacOS as _;
        install();
        let wk = webview.webview();
        // WebKit reads which optional methods its delegate answers when the delegate is set, and
        // `wry` set this one before `install` could add the method — the first tab would never be
        // asked. Setting the same delegate again makes WebKit look afresh.
        // SAFETY: plain property accessors on the main thread; `wry` keeps the delegate alive.
        unsafe {
            let delegate: Option<Retained<AnyObject>> = objc2::msg_send![&*wk, navigationDelegate];
            let _: () = objc2::msg_send![&*wk, setNavigationDelegate: delegate.as_deref()];
        }
        let ptr = Retained::as_ptr(&wk) as usize;
        AUTH.with_borrow_mut(|auth| {
            auth.tabs.retain(|_, (tab, _)| tab != key);
            auth.tabs.insert(ptr, (key.to_string(), profile))
        });
    }

    /// Drop tab `key`: its webview, its address credentials, and any question still open (whose
    /// handlers `Waiting`'s drop cancels, outside the borrow).
    pub(super) fn forget(key: &str) {
        let waiting = AUTH.with_borrow_mut(|auth| {
            auth.tabs.retain(|_, (tab, _)| tab != key);
            auth.from_url.retain(|(tab, _, _), _| tab != key);
            auth.waiting.remove(key)
        });
        drop(waiting);
    }

    pub(super) fn remember_url(key: &str, host: &str, port: u16, user: String, pass: String) {
        AUTH.with_borrow_mut(|auth| {
            auth.from_url.insert(
                (key.to_string(), host.to_lowercase(), i64::from(port)),
                (user, pass),
            )
        });
    }

    pub(super) fn answer(key: &str, credentials: Option<(String, String)>) {
        let Some(mut waiting) = AUTH.with_borrow_mut(|auth| {
            let waiting = auth.waiting.remove(key)?;
            if let Some(credentials) = &credentials {
                auth.saved
                    .insert(waiting.space.clone(), credentials.clone());
            }
            Some(waiting)
        }) else {
            return;
        };
        let credential = credentials.map(|(user, pass)| credential(&user, &pass));
        for handler in waiting.handlers.drain(..) {
            match &credential {
                Some(credential) => {
                    handler.call((USE_CREDENTIAL, Retained::as_ptr(credential).cast_mut()))
                }
                None => handler.call((DEFAULT_HANDLING, std::ptr::null_mut())),
            }
        }
    }

    fn credential(user: &str, pass: &str) -> Retained<NSURLCredential> {
        NSURLCredential::credentialWithUser_password_persistence(
            &NSString::from_str(user),
            &NSString::from_str(pass),
            NSURLCredentialPersistence::ForSession,
        )
    }

    enum Next {
        Default,
        Answer(String, String),
        Wait,
        Ask(String, Space, bool),
    }

    /// `-webView:didReceiveAuthenticationChallenge:completionHandler:` on `WryNavigationDelegate`.
    unsafe extern "C-unwind" fn did_receive_challenge(
        _this: *mut AnyObject,
        _cmd: Sel,
        webview: *mut AnyObject,
        challenge: *mut NSURLAuthenticationChallenge,
        handler: *mut Handler,
    ) {
        // SAFETY: WebKit passes a live challenge and handler, on the main thread.
        let (challenge, handler) = unsafe { (&*challenge, &*handler) };
        let space = challenge.protectionSpace();
        let method = space.authenticationMethod();
        // SAFETY: Foundation's own constant strings.
        let password = unsafe {
            *method == *NSURLAuthenticationMethodHTTPBasic
                || *method == *NSURLAuthenticationMethodHTTPDigest
        };
        let next = if !password || space.isProxy() {
            Next::Default
        } else {
            let host = space.host().to_string().to_lowercase();
            let port = space.port() as i64;
            let realm = space.realm().map(|r| r.to_string()).unwrap_or_default();
            let failed = challenge.previousFailureCount() > 0;
            AUTH.with_borrow_mut(|auth| {
                let Some((key, profile)) = auth.tabs.get(&(webview as usize)).cloned() else {
                    return Next::Default;
                };
                let space = Space {
                    profile,
                    host,
                    port,
                    realm,
                };
                let url_slot = (key.clone(), space.host.clone(), port);
                if failed {
                    // What was tried is wrong: forget it and ask again.
                    auth.saved.remove(&space);
                    auth.from_url.remove(&url_slot);
                } else if let Some((user, pass)) = auth.saved.get(&space).cloned() {
                    return Next::Answer(user, pass);
                } else if let Some(found) = auth.from_url.remove(&url_slot) {
                    auth.saved.insert(space, found.clone());
                    return Next::Answer(found.0, found.1);
                }
                match auth.waiting.get_mut(&key) {
                    Some(waiting) if waiting.space == space => {
                        waiting.handlers.push(handler.copy());
                        Next::Wait
                    }
                    // One question per tab: a second space while one is open loads without.
                    Some(_) => Next::Default,
                    None => {
                        auth.waiting.insert(
                            key.clone(),
                            Waiting {
                                space: space.clone(),
                                handlers: vec![handler.copy()],
                            },
                        );
                        Next::Ask(key, space, failed)
                    }
                }
            })
        };
        match next {
            Next::Default => handler.call((DEFAULT_HANDLING, std::ptr::null_mut())),
            Next::Answer(user, pass) => {
                let credential = credential(&user, &pass);
                handler.call((USE_CREDENTIAL, Retained::as_ptr(&credential).cast_mut()));
            }
            Next::Wait => {}
            Next::Ask(key, space, failed) => {
                let default_port = matches!(space.port, 80 | 443);
                let host = if default_port {
                    space.host
                } else {
                    format!("{}:{}", space.host, space.port)
                };
                super::push(
                    &key,
                    BrowserEvent::Auth {
                        host,
                        realm: space.realm,
                        failed,
                    },
                );
            }
        }
    }

    /// Add [`did_receive_challenge`] to `wry`'s navigation delegate class, once per process.
    fn install() {
        static INSTALL: std::sync::Once = std::sync::Once::new();
        INSTALL.call_once(|| {
            let Some(class) = AnyClass::get(c"WryNavigationDelegate") else {
                tracing::warn!(target: "kubiq::browser", "no WryNavigationDelegate class; HTTP authentication is not answered");
                return;
            };
            let imp: unsafe extern "C-unwind" fn(
                *mut AnyObject,
                Sel,
                *mut AnyObject,
                *mut NSURLAuthenticationChallenge,
                *mut Handler,
            ) = did_receive_challenge;
            // SAFETY: `wry` does not implement this optional `WKNavigationDelegate` method, so this
            // adds it with the protocol's `v@:@@@?` signature, which `imp` matches.
            let added = unsafe {
                objc2::ffi::class_addMethod(
                    class as *const _ as *mut _,
                    objc2::sel!(webView:didReceiveAuthenticationChallenge:completionHandler:),
                    std::mem::transmute::<_, objc2::runtime::Imp>(imp),
                    c"v@:@@@?".as_ptr(),
                )
            };
            tracing::debug!(target: "kubiq::browser", added = added.as_bool(), "browser answers HTTP authentication");
        });
    }
}

// ── Presentation (Windows) ──────────────────────────────────────────────
//
// WebView2 is a window of its own, so gpui hears no key a page has. `AcceleratorKeyPressed` is
// raised in this process before the page for Escape and for every key held with Alt, whatever frame
// has the focus. `ContextMenuRequested` (`ICoreWebView2_11`) lets the host add a row to the page's
// own menu, and WebView2 still draws that menu.

#[cfg(target_os = "windows")]
mod presentation {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND, COREWEBVIEW2_KEY_EVENT_KIND,
        COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN, COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN,
        COREWEBVIEW2_PHYSICAL_KEY_STATUS, ICoreWebView2_11,
        ICoreWebView2AcceleratorKeyPressedEventArgs, ICoreWebView2ContextMenuRequestedEventArgs,
        ICoreWebView2Environment9,
    };
    use webview2_com::{
        AcceleratorKeyPressedEventHandler, ContextMenuRequestedEventHandler,
        CustomItemSelectedEventHandler,
    };
    use windows_core::{HSTRING, Interface as _};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyState, VK_CONTROL, VK_ESCAPE, VK_F, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
    };

    use super::{BrowserEvent, PresentationAsk, presentation_label, push};

    /// Report tab `key`'s presentation gestures from here on.
    pub(super) fn register(webview: &wry::WebView, key: &str) {
        use wry::WebViewExtWindows as _;
        let mut token = 0i64;

        let owner = key.to_string();
        let keys = AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args
                // SAFETY: COM calls on the UI thread, on the event's own arguments.
                && let Some((ask, taken)) = unsafe { pressed(&args) }
            {
                if let Some(ask) = ask {
                    push(&owner, BrowserEvent::Presentation(ask));
                }
                if taken {
                    // SAFETY: as above.
                    unsafe { args.SetHandled(true)? };
                }
            }
            Ok(())
        }));
        // SAFETY: a COM registration on the UI thread; the handler lives as long as the webview.
        if let Err(err) = unsafe {
            webview
                .controller()
                .add_AcceleratorKeyPressed(&keys, &mut token)
        } {
            tracing::warn!(target: "kubiq::browser", "page keys not watched: {err}");
        }

        let (Ok(view), Ok(environment)) = (
            webview.webview().cast::<ICoreWebView2_11>(),
            webview.environment().cast::<ICoreWebView2Environment9>(),
        ) else {
            tracing::warn!(target: "kubiq::browser", "WebView2 older than ICoreWebView2_11; its menu has no full screen row");
            return;
        };
        let owner = key.to_string();
        let menu = ContextMenuRequestedEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                // SAFETY: as above.
                unsafe { add_row(&owner, &environment, &args)? };
            }
            Ok(())
        }));
        // SAFETY: as above.
        if let Err(err) = unsafe { view.add_ContextMenuRequested(&menu, &mut token) } {
            tracing::warn!(target: "kubiq::browser", "page menu not extended: {err}");
        }
    }

    /// What a key means for the presentation, and whether the page must not see it. A key that
    /// repeats means nothing, but a held shortcut still stays away from the page.
    unsafe fn pressed(
        args: &ICoreWebView2AcceleratorKeyPressedEventArgs,
    ) -> Option<(Option<PresentationAsk>, bool)> {
        let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
        let mut code = 0u32;
        let mut status = COREWEBVIEW2_PHYSICAL_KEY_STATUS::default();
        unsafe {
            args.KeyEventKind(&mut kind).ok()?;
            args.VirtualKey(&mut code).ok()?;
            args.PhysicalKeyStatus(&mut status).ok()?;
        }
        if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
            && kind != COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN
        {
            return None;
        }
        let down = |key: u16| unsafe { GetKeyState(i32::from(key)) } < 0;
        let (alt, shift) = (down(VK_MENU), down(VK_SHIFT));
        if down(VK_CONTROL) || down(VK_LWIN) || down(VK_RWIN) {
            return None;
        }
        let first = !status.WasKeyDown.as_bool();
        if code == u32::from(VK_F) && alt && shift {
            return Some((first.then_some(PresentationAsk::Toggle), true));
        }
        let escape = code == u32::from(VK_ESCAPE) && !alt && !shift && first;
        escape.then(|| {
            (
                Some(PresentationAsk::Escape(std::time::Instant::now())),
                false,
            )
        })
    }

    /// Put "Enter full screen" or "Exit full screen" last in the page's menu.
    unsafe fn add_row(
        key: &str,
        environment: &ICoreWebView2Environment9,
        args: &ICoreWebView2ContextMenuRequestedEventArgs,
    ) -> windows_core::Result<()> {
        let owner = key.to_string();
        let chosen = CustomItemSelectedEventHandler::create(Box::new(move |_, _| {
            push(&owner, BrowserEvent::Presentation(PresentationAsk::Toggle));
            Ok(())
        }));
        let (mut count, mut token) = (0u32, 0i64);
        unsafe {
            let row = environment.CreateContextMenuItem(
                &HSTRING::from(presentation_label(key)),
                None,
                COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND,
            )?;
            row.add_CustomItemSelected(&chosen, &mut token)?;
            let rows = args.MenuItems()?;
            rows.Count(&mut count)?;
            rows.InsertValueAtIndex(count, &row)
        }
    }
}

// ── Presentation (macOS) ────────────────────────────────────────────────
//
// A key the page has goes from AppKit to the page: gpui hears the ones with ⌘ and a few function
// keys, and ⌥⇧F would type a glyph in the page. A local event monitor sees every key down of this
// process before any view does, so the shortcut is taken there and Escape is noted there. It works
// for a page with frames, and no page script takes part.
//
// `wry`'s webview class does not answer `willOpenMenu:withEvent:`. This adds the method, so the
// page's own menu keeps its rows and gets one more.

#[cfg(target_os = "macos")]
mod presentation {
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::ptr::NonNull;

    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
    use objc2::{MainThreadMarker, MainThreadOnly as _};
    use objc2_app_kit::{NSEvent, NSEventMask, NSEventModifierFlags, NSMenu, NSMenuItem, NSView};
    use objc2_foundation::NSString;

    use super::{BrowserEvent, PresentationAsk, presentation_label, push};

    /// The Escape key and the F key of a Latin layout, as hardware key codes.
    const ESCAPE: u16 = 53;
    const F: u16 = 3;

    thread_local! {
        /// Each browser tab's webview, by address.
        static TABS: RefCell<HashMap<usize, String>> = RefCell::new(HashMap::new());
        /// The time of the last key event that meant something for the presentation.
        static LAST: Cell<f64> = const { Cell::new(0.0) };
    }

    /// What the webview's class answered `willOpenMenu:withEvent:` with before [`install_menu`].
    static INHERITED: std::sync::OnceLock<Imp> = std::sync::OnceLock::new();

    type WillOpenMenu = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut NSMenu, *mut NSEvent);

    /// Report tab `key`'s presentation gestures from here on.
    pub(super) fn register(webview: &wry::WebView, key: &str) {
        use wry::WebViewExtMacOS as _;
        let wk = webview.webview();
        let object: &AnyObject = wk.as_ref();
        install_menu(object.class());
        watch_keys();
        TABS.with_borrow_mut(|tabs| {
            tabs.retain(|_, tab| tab != key);
            tabs.insert(Retained::as_ptr(&wk) as usize, key.to_string());
        });
    }

    pub(super) fn forget(key: &str) {
        TABS.with_borrow_mut(|tabs| tabs.retain(|_, tab| tab != key));
    }

    /// The browser tab whose page `event` is for.
    fn page_of(event: &NSEvent) -> Option<String> {
        let window = event.window(MainThreadMarker::new()?)?;
        let responder = window.firstResponder()?;
        let mut view: Retained<NSView> = responder.downcast::<NSView>().ok()?;
        loop {
            let at = Retained::as_ptr(&view) as usize;
            if let Some(key) = TABS.with_borrow(|tabs| tabs.get(&at).cloned()) {
                return Some(key);
            }
            // SAFETY: a plain accessor, on the main thread.
            view = unsafe { view.superview() }?;
        }
    }

    /// What a key of the page means for the presentation, and whether the page must not see it.
    /// A key that repeats means nothing, but a held shortcut still stays away from the page.
    fn pressed(
        code: u16,
        letter: &str,
        flags: NSEventModifierFlags,
        repeat: bool,
    ) -> Option<(Option<PresentationAsk>, bool)> {
        let held = flags
            & (NSEventModifierFlags::Command
                | NSEventModifierFlags::Control
                | NSEventModifierFlags::Option
                | NSEventModifierFlags::Shift);
        // The key that types F. A layout with no Latin letters has it by position only.
        let f = letter.eq_ignore_ascii_case("f") || (code == F && !letter.is_ascii());
        if f && held == NSEventModifierFlags::Option | NSEventModifierFlags::Shift {
            return Some(((!repeat).then_some(PresentationAsk::Toggle), true));
        }
        (code == ESCAPE && held.is_empty() && !repeat).then(|| {
            (
                Some(PresentationAsk::Escape(std::time::Instant::now())),
                false,
            )
        })
    }

    /// [`pressed`], for an event that may come a second time. WebKit can give a key the page did
    /// not use back to the application, and the monitor then sees the same event again. `last` is
    /// the time of the last event that had a meaning. The second sight means nothing more, and a
    /// shortcut still stays away from the page. A time of zero is no time.
    fn once(
        (ask, taken): (Option<PresentationAsk>, bool),
        at: f64,
        last: f64,
    ) -> (Option<PresentationAsk>, bool) {
        (ask.filter(|_| at == 0.0 || at != last), taken)
    }

    /// Watch this process's key downs, once. The monitor lives as long as the process.
    fn watch_keys() {
        static WATCH: std::sync::Once = std::sync::Once::new();
        WATCH.call_once(|| {
            let seen = RcBlock::new(|event: NonNull<NSEvent>| -> *mut NSEvent {
                // SAFETY: AppKit hands the block a live event for the length of the call.
                let key = unsafe { event.as_ref() };
                let letter = key
                    .charactersIgnoringModifiers()
                    .map(|text| text.to_string())
                    .unwrap_or_default();
                let meaning = pressed(key.keyCode(), &letter, key.modifierFlags(), key.isARepeat());
                let Some(meaning) = meaning else {
                    return event.as_ptr();
                };
                let Some(page) = page_of(key) else {
                    return event.as_ptr();
                };
                let at = key.timestamp();
                let (ask, taken) = once(meaning, at, LAST.replace(at));
                if let Some(ask) = ask {
                    push(&page, BrowserEvent::Presentation(ask));
                }
                match taken {
                    true => std::ptr::null_mut(),
                    false => event.as_ptr(),
                }
            });
            // SAFETY: the block returns the event it was given, or null to end its dispatch.
            let monitor = unsafe {
                NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &seen)
            };
            match monitor {
                Some(monitor) => std::mem::forget(monitor),
                None => {
                    tracing::warn!(target: "kubiq::browser", "page keys not watched")
                }
            }
        });
    }

    /// `willOpenMenu:withEvent:`: the inherited one, then one row for the presentation.
    unsafe extern "C-unwind" fn will_open_menu(
        this: *mut AnyObject,
        cmd: Sel,
        menu: *mut NSMenu,
        event: *mut NSEvent,
    ) {
        if let Some(&inherited) = INHERITED.get() {
            // SAFETY: the inherited method has exactly this signature.
            unsafe {
                let inherited: WillOpenMenu = std::mem::transmute(inherited);
                inherited(this, cmd, menu, event);
            }
        }
        let key = TABS.with_borrow(|tabs| tabs.get(&(this as usize)).cloned());
        let (Some(key), Some(mtm)) = (key, MainThreadMarker::new()) else {
            return;
        };
        // SAFETY: AppKit passes a live menu, on the main thread.
        let Some(menu) = (unsafe { menu.as_ref() }) else {
            return;
        };
        // SAFETY: `toggle` is added to this object's class beside this method, and the menu closes
        // before the webview goes.
        let row = unsafe {
            let row = NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(presentation_label(&key)),
                Some(objc2::sel!(kubiqTogglePresentation:)),
                &NSString::from_str("f"),
            );
            row.setTarget(this.as_ref());
            row
        };
        row.setKeyEquivalentModifierMask(
            NSEventModifierFlags::Option | NSEventModifierFlags::Shift,
        );
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        menu.addItem(&row);
    }

    /// The row's action.
    unsafe extern "C-unwind" fn toggle(this: *mut AnyObject, _cmd: Sel, _sender: *mut AnyObject) {
        if let Some(key) = TABS.with_borrow(|tabs| tabs.get(&(this as usize)).cloned()) {
            push(&key, BrowserEvent::Presentation(PresentationAsk::Toggle));
        }
    }

    /// Add [`will_open_menu`] and [`toggle`] to `wry`'s webview class, once per process. Other
    /// webviews of that class (a web panel) are not in `TABS`, so their menu does not change.
    fn install_menu(class: &AnyClass) {
        static INSTALL: std::sync::Once = std::sync::Once::new();
        INSTALL.call_once(|| {
            let opens = objc2::sel!(willOpenMenu:withEvent:);
            if let Some(method) = class.instance_method(opens) {
                let _ = INHERITED.set(method.implementation());
            }
            let menu: WillOpenMenu = will_open_menu;
            let action: unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) = toggle;
            // SAFETY: `wry`'s class does not define either method itself, so both are added. The
            // first has the `v@:@@` signature it inherits from `NSView`, the second an action's.
            let added = unsafe {
                let class = class as *const _ as *mut _;
                let row = objc2::ffi::class_addMethod(
                    class,
                    objc2::sel!(kubiqTogglePresentation:),
                    std::mem::transmute::<_, Imp>(action),
                    c"v@:@".as_ptr(),
                );
                row.as_bool()
                    && objc2::ffi::class_addMethod(
                        class,
                        opens,
                        std::mem::transmute::<_, Imp>(menu),
                        c"v@:@@".as_ptr(),
                    )
                    .as_bool()
            };
            if !added {
                tracing::warn!(target: "kubiq::browser", "page menu not extended");
            }
        });
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_shortcut_is_taken_from_the_page_and_escape_is_not() {
            let both = NSEventModifierFlags::Option | NSEventModifierFlags::Shift;
            let toggles = |code, letter: &str, flags, repeat| {
                matches!(
                    pressed(code, letter, flags, repeat),
                    Some((Some(PresentationAsk::Toggle), true))
                )
            };
            // Caps Lock and the like do not count.
            assert!(toggles(
                F,
                "F",
                both | NSEventModifierFlags::CapsLock,
                false
            ));
            assert!(toggles(F, "\u{410}", both, false), "a Cyrillic layout");
            assert!(!toggles(F, "U", both, false), "F's place on Dvorak");
            assert!(!toggles(F, "F", NSEventModifierFlags::Shift, false));
            assert!(!toggles(
                F,
                "F",
                both | NSEventModifierFlags::Command,
                false
            ));
            // Held down: nothing more happens, and no glyph reaches the page.
            assert!(matches!(pressed(F, "F", both, true), Some((None, true))));

            let none = NSEventModifierFlags::empty();
            assert!(matches!(
                pressed(ESCAPE, "\u{1b}", none, false),
                Some((Some(PresentationAsk::Escape(_)), false))
            ));
            assert!(pressed(ESCAPE, "\u{1b}", none, true).is_none());
            assert!(pressed(ESCAPE, "\u{1b}", both, false).is_none());
            assert!(pressed(0, "a", none, false).is_none());
        }

        #[test]
        fn one_event_seen_twice_counts_once() {
            let escape = (
                Some(PresentationAsk::Escape(std::time::Instant::now())),
                false,
            );
            assert_eq!(once(escape, 12.5, 0.0), escape);
            assert_eq!(once(escape, 12.5, 12.5), (None, false));
            assert_eq!(once(escape, 12.7, 12.5), escape, "a second press");
            assert_eq!(once(escape, 0.0, 0.0), escape, "an event with no time");
            let toggle = (Some(PresentationAsk::Toggle), true);
            assert_eq!(
                once(toggle, 12.5, 12.5),
                (None, true),
                "and no glyph reaches the page"
            );
        }
    }
}

// ── The keyboard, when a page holds it (macOS) ──────────────────────────
//
// A webview is a subview of gpui's own view, and gpui's view answers every key *equivalent*
// itself (`performKeyEquivalent:`) without passing it down. AppKit offers two kinds of key that
// way before the first responder ever sees them: anything with ⌘, and the function keys — the
// arrows, Page Up/Down, Home, End, forward delete, F1–F19. So with the page clicked into but gpui's
// focus still on the address field, ⌘C/⌘V went to the field, and an arrow went through gpui's
// text-input path into the field as its private-use character (U+F700…).
//
// Two halves. [`claim_keyboard`] moves gpui's focus off any text field and onto the webview's own
// focus handle, which has no text input: gpui then has nothing to do with an arrow, reports it
// unhandled, and AppKit delivers it to the page as an ordinary key — scrolling, caret moves and
// their modifiers all native. The window's own shortcuts (⌘W, ⌘K, F1) still match, because the
// handle sits inside the window's key contexts. [`forward_edit_key`] hands the edit shortcuts to
// the page outright, because the workbench binds ⌘V and ⌘Z itself.
//
// That alone still delivered every non-printing key twice. gpui's `performKeyEquivalent:` hands an
// arrow, Home/End, Page Up/Down, Esc, ⌫ or F-key to its view's text input context
// (`[[self inputContext] handleEvent:]`) *before* its keymap, whether or not gpui's view is the
// first responder; with the page holding the keyboard that context is not the active one, and the
// text system turns the key into its legacy character code — U+001C–U+001F for the arrows — and
// inserts it, into gpui's text field or into the page. Then gpui reports the key unhandled and
// AppKit gives the page its real `keyDown:`, so the caret moved *and* a glyph was typed. Every
// webview, browser tab or web panel alike, sits over the same gpui view, so the fix is that view's:
// [`quiet_host_input_context`] makes it answer `inputContext` with nil while a native subview of
// it is the first responder. gpui's `handleEvent:` becomes a message to nil (NO), its keymap still
// runs (F1, ⌘W), and the key reaches the page once, through the page's own input context.
//
// Windows needs none of this: WebView2 is a window of its own that takes the keyboard natively, so
// gpui never hears a key the page has, and a click back in gpui's area gives gpui's window the
// keyboard back (`gpui-webview` calls `focus_parent`).

/// The `inputContext` gpui's view class inherited, for [`host_input_context`] to fall back on.
#[cfg(target_os = "macos")]
static HOST_INPUT_CONTEXT: std::sync::OnceLock<objc2::runtime::Imp> = std::sync::OnceLock::new();

/// gpui's view's `inputContext` while a webview is on it: nil when a native subview (a webview) is
/// the window's first responder, the inherited `NSView` answer otherwise.
#[cfg(target_os = "macos")]
unsafe extern "C-unwind" fn host_input_context(
    this: *mut objc2::runtime::AnyObject,
    cmd: objc2::runtime::Sel,
) -> *mut objc2::runtime::AnyObject {
    use objc2_app_kit::NSView;

    // SAFETY: installed only on gpui's view class, an `NSView` subclass, and AppKit calls it on
    // the main thread.
    let view = unsafe { &*this.cast::<NSView>() };
    let page_has_keys = view
        .window()
        .and_then(|window| window.firstResponder())
        .and_then(|responder| {
            responder
                .downcast_ref::<NSView>()
                .map(|focused| !std::ptr::eq(focused, view) && focused.isDescendantOf(view))
        })
        .unwrap_or(false);
    if page_has_keys {
        return std::ptr::null_mut();
    }
    let Some(&inherited) = HOST_INPUT_CONTEXT.get() else {
        return std::ptr::null_mut();
    };
    // SAFETY: `inherited` is `-[NSView inputContext]` (or whatever gpui's class resolved it to),
    // whose signature is exactly this one.
    let inherited: unsafe extern "C-unwind" fn(
        *mut objc2::runtime::AnyObject,
        objc2::runtime::Sel,
    ) -> *mut objc2::runtime::AnyObject = unsafe { std::mem::transmute(inherited) };
    unsafe { inherited(this, cmd) }
}

/// Install [`host_input_context`] on the class of the gpui view `webview` was built on. Once per
/// process — every gpui window's view is the same class — and only on gpui's own class, never on
/// `NSView` itself.
#[cfg(target_os = "macos")]
fn quiet_host_input_context(webview: &wry::WebView) {
    use objc2::runtime::AnyObject;
    use wry::WebViewExtMacOS as _;

    static INSTALL: std::sync::Once = std::sync::Once::new();
    // SAFETY: a plain accessor, read on the main thread the webview was just built on.
    let Some(host) = (unsafe { webview.webview().superview() }) else {
        return;
    };
    let host: &AnyObject = host.as_ref();
    let class = host.class();
    if class.name() != c"GPUIView" {
        tracing::warn!(target: "kubiq::browser", class = ?class.name(), "webview host is not gpui's view; arrows may reach the page twice");
        return;
    }
    INSTALL.call_once(|| {
        let sel = objc2::sel!(inputContext);
        let Some(method) = class.instance_method(sel) else {
            return;
        };
        let _ = HOST_INPUT_CONTEXT.set(method.implementation());
        let imp: unsafe extern "C-unwind" fn(*mut AnyObject, objc2::runtime::Sel) -> *mut AnyObject =
            host_input_context;
        // SAFETY: gpui's class does not define `inputContext` itself (it inherits `NSView`'s), so
        // this adds an override with the inherited one's `@@:` signature; the fallback above calls
        // the inherited implementation.
        let added = unsafe {
            objc2::ffi::class_addMethod(
                class as *const _ as *mut _,
                sel,
                std::mem::transmute::<_, objc2::runtime::Imp>(imp),
                c"@@:".as_ptr(),
            )
        };
        tracing::debug!(target: "kubiq::browser", added = added.as_bool(), "gpui view's inputContext yields to a focused webview");
    });
}

/// The webview of `window` the macOS keyboard is in, and the native responder that has it.
#[cfg(target_os = "macos")]
fn keyboard_page(
    window: &Window,
    cx: &App,
) -> Option<(
    gpui::Entity<gpui_webview::WebView>,
    objc2::rc::Retained<objc2_app_kit::NSResponder>,
)> {
    use objc2_app_kit::NSView;
    use wry::WebViewExtMacOS as _;

    let id = window.window_handle().window_id();
    let views: Vec<_> = platform::VIEWS.with(|views| {
        views
            .borrow()
            .values()
            .filter(|slot| slot.window == id && slot.shown)
            .map(|slot| slot.view.clone())
            .collect()
    });
    views.into_iter().find_map(|view| {
        let webview = view.read(cx).raw().webview();
        let responder = webview.window()?.firstResponder()?;
        let inside = responder
            .downcast_ref::<NSView>()
            .is_some_and(|focused| focused.isDescendantOf(&webview));
        inside.then_some((view, responder))
    })
}

/// Put gpui's focus on the webview the keyboard is in, when the page has it and gpui's focus is
/// elsewhere. Idempotent; a no-op everywhere but macOS. Called on a key (late for that key, in time
/// for the next) and when a browser page reports a click ([`BrowserEvent::PageFocused`]) — before
/// the first key. Keyed on the native first responder, never on the page's word: a page that
/// focuses an input of its own while the user types an address must not take the field away.
pub fn claim_keyboard(window: &mut Window, cx: &mut App) {
    #[cfg(target_os = "macos")]
    if let Some((view, _)) = keyboard_page(window, cx) {
        let handle = gpui::Focusable::focus_handle(view.read(cx), cx);
        if !handle.is_focused(window) {
            window.focus(&handle, cx);
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (window, cx);
}

/// Whether a page of `window` has the native keyboard. Windows tells gpui nothing about it, and
/// gpui hears no key there either.
pub fn page_has_keyboard(window: &Window, cx: &App) -> bool {
    #[cfg(target_os = "macos")]
    return keyboard_page(window, cx).is_some();
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (window, cx);
        false
    }
}

/// Put the keyboard in the page of tab `key`: gpui's focus on its webview, and the native keyboard
/// in it. `false` when there is no webview.
pub fn enter_page(key: &str, window: &mut Window, cx: &mut App) -> bool {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    if let Some(view) = platform::view(key) {
        let handle = gpui::Focusable::focus_handle(view.read(cx), cx);
        window.focus(&handle, cx);
        focus_page(key, &handle, cx);
        return true;
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = (key, window, cx);
    false
}

/// Hand an edit shortcut to the page when a webview of `window` holds the keyboard: the matching
/// selector (`copy:`, `paste:` …) is sent down the responder chain from it, the way an Edit menu
/// would, and `true` says gpui must not dispatch the key. Anywhere else this is `false` and gpui
/// keeps the key. macOS only (see above).
pub fn forward_edit_key(keystroke: &gpui::Keystroke, window: &Window, cx: &App) -> bool {
    #[cfg(target_os = "macos")]
    {
        let modifiers = &keystroke.modifiers;
        if !modifiers.platform || modifiers.control || modifiers.alt || modifiers.function {
            return false;
        }
        let action = match (keystroke.key.as_str(), modifiers.shift) {
            ("c", false) => objc2::sel!(copy:),
            ("x", false) => objc2::sel!(cut:),
            ("v", false) => objc2::sel!(paste:),
            ("a", false) => objc2::sel!(selectAll:),
            ("z", false) => objc2::sel!(undo:),
            ("z", true) => objc2::sel!(redo:),
            _ => return false,
        };
        let Some((_, responder)) = keyboard_page(window, cx) else {
            return false;
        };
        // Whether or not the page had anything to do with it (an undo with nothing to undo), the
        // key was the page's: it must not fall through to the address field.
        // SAFETY: a standard edit selector, sent with no argument the way a menu sends it.
        let _ = unsafe { responder.tryToPerform_with(action, None) };
        true
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (keystroke, window, cx);
        false
    }
}

/// Give the native keyboard back to the page of tab `key`, when `handle` is the one its webview
/// holds gpui's focus with ([`claim_keyboard`]). Nothing for any other handle: the address field
/// is gpui's own.
pub fn focus_page(key: &str, handle: &gpui::FocusHandle, cx: &App) {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    if let Some(view) = platform::view(key) {
        let view = view.read(cx);
        if gpui::Focusable::focus_handle(view, cx) == *handle {
            let _ = view.raw().focus();
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = (key, handle, cx);
}

/// Whether `key` has a live webview behind it.
pub fn is_open(key: &str) -> bool {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    return platform::is_open(key);
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = key;
        false
    }
}

/// The element that gives `key`'s webview its rectangle, and marks it wanted this frame.
///
/// `None` when there is no webview behind the key — the caller draws its loader or its notice
/// instead, and the sweep takes the native view off screen.
pub fn element(key: &str) -> Option<AnyElement> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        let view = platform::view(key)?;
        let key = key.to_string();
        Some(
            div()
                .flex()
                .flex_1()
                .min_w(px(0.))
                .min_h(px(0.))
                .relative()
                // Marked in prepaint rather than here, so the mark means "this frame reached the
                // screen" rather than "an element was built for it".
                .child(
                    canvas(move |_, _, _| mark(&key), |_, _, _, _| {})
                        .absolute()
                        .size_full(),
                )
                .child(view)
                .into_any_element(),
        )
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = key;
        None
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn mark(key: &str) {
    platform::mark_seen(key);
}

/// The window root's last child: it shows every webview a panel asked for this frame and hides
/// the rest. `suppressed` hides all of them regardless — a modal or a full-window page is drawn
/// by GPUI, and a native child view would sit on top of it.
pub fn sweeper(suppressed: bool) -> AnyElement {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        canvas(
            move |_, window: &mut Window, cx: &mut App| {
                // A dialog of Kubiq for one space must not have the page of another one over it.
                let suppressed = suppressed || crate::ui::spaces::front::taken(window, cx);
                platform::sweep(window.window_handle().window_id(), suppressed, cx);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .w(px(0.))
        .h(px(0.))
        .into_any_element()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = suppressed;
        div().into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::in_scope;

    #[test]
    fn a_guarded_page_stays_inside_its_scope() {
        let scope = "http://127.0.0.1:4100/token/";
        assert!(in_scope(
            "http://127.0.0.1:4100/token/web/index.html",
            scope
        ));
        for url in [
            "http://127.0.0.1:4100/other/",
            "http://127.0.0.1:4100/token/../other/",
            "http://127.0.0.1:41000/token/",
            "https://example.com/?http://127.0.0.1:4100/token/",
            "about:blank",
            "file:///etc/passwd",
        ] {
            assert!(!in_scope(url, scope), "{url}");
        }
        assert!(!in_scope("http://127.0.0.1:4100/", "http://127.0.0.1:410"));
    }
}
