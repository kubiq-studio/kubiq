//! The server side of the canvas walls (`D295`). `just canvas-walls` is the browser side.

use std::path::{Path, PathBuf};

use kubiq_proto::canvas::Pack;
use serde_json::{Value, json};

use super::bridge::{self, CanvasPalette, FromCanvas, ToCanvas};
use super::tests::{HeaderExt, write_vendor_archive};
use super::{WebSession, close_session, open_session, receive, send, set_pack_root};
use crate::theme::{ThemeId, palette_for};

type Response = ureq::http::Response<ureq::Body>;

fn get(url: &str) -> Response {
    ureq::get(url).call().unwrap()
}

fn missing(url: &str) -> bool {
    matches!(
        ureq::get(url).call(),
        Err(ureq::Error::StatusCode(404 | 403))
    )
}

fn text(response: Response) -> String {
    response.into_body().read_to_string().unwrap()
}

/// The address of the stage, as the chrome page names it.
fn stage_of(session: &WebSession) -> String {
    text(get(&session.url))
        .split("data-stage=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("the chrome names its stage")
        .to_string()
}

fn directives(policy: &str) -> Vec<&str> {
    policy.split(';').map(str::trim).collect()
}

fn pack_fixture(dir: &Path) -> PathBuf {
    write_vendor_archive(
        dir,
        &[
            (
                "importmap.json",
                br#"{"imports":{"one":"./npm/one@1/one.js"}}"#,
            ),
            ("npm/one@1/one.js", b"export default 1;"),
            ("npm/one@1/page.html", b"<script>1</script>"),
        ],
    )
}

#[test]
fn the_chrome_frames_one_address_and_takes_no_markup() {
    let session = open_session(bridge::CANVAS_APP).unwrap();
    let stage = stage_of(&session);
    let page = get(&session.url);
    let policy = page
        .header("Content-Security-Policy")
        .expect("a policy")
        .to_string();
    let policy = directives(&policy);
    for wall in [
        "default-src 'none'",
        "script-src 'self'",
        "connect-src 'self'",
        "frame-ancestors 'none'",
        "require-trusted-types-for 'script'",
        "trusted-types kubiq-watch",
    ] {
        assert!(policy.contains(&wall), "{wall} is not in {policy:?}");
    }
    assert!(
        policy.contains(&format!("frame-src {stage}").as_str()),
        "the frame can hold the stage alone: {policy:?}"
    );
    assert_eq!(page.header("Access-Control-Allow-Origin"), None);
    assert!(text(get(&format!("{}app.js", session.url))).contains("kubiq.post"));
    close_session(&session.token);
}

#[test]
fn the_stage_has_its_walls_and_not_the_token() {
    let session = open_session(bridge::CANVAS_APP).unwrap();
    let stage = stage_of(&session);
    assert!(!stage.contains(&session.token));

    let page = get(&stage);
    let policy = page
        .header("Content-Security-Policy")
        .expect("a policy")
        .to_string();
    assert!(!policy.contains(['{', '}', '#', '\n']), "{policy}");
    assert!(!policy.contains(&session.token));
    let policy = directives(&policy);
    let base = stage.strip_suffix("index.html").unwrap();
    let origin = &stage[..stage.find("/_stage/").unwrap()];
    for wall in [
        "default-src 'none'".to_string(),
        "connect-src 'none'".to_string(),
        "frame-src 'none'".to_string(),
        "worker-src 'none'".to_string(),
        "form-action 'none'".to_string(),
        "base-uri 'none'".to_string(),
        "sandbox allow-scripts".to_string(),
        "require-trusted-types-for 'script'".to_string(),
        "trusted-types default kubiq-document".to_string(),
        format!("script-src 'unsafe-inline' 'unsafe-eval' {base}pack/"),
        format!("frame-ancestors {origin}"),
    ] {
        assert!(policy.contains(&wall.as_str()), "{wall} not in {policy:?}");
    }
    for (name, value) in [
        ("X-DNS-Prefetch-Control", "off"),
        ("Referrer-Policy", "no-referrer"),
        ("X-Content-Type-Options", "nosniff"),
        ("Cache-Control", "no-store"),
    ] {
        assert_eq!(page.header(name), Some(value));
    }
    // Only the packs are for another origin.
    assert_eq!(page.header("Access-Control-Allow-Origin"), None);

    let body = text(page);
    assert!(!body.contains(&session.token), "the page reads its source");
    assert!(!body.contains("__KUBIQ_"), "each name has its value");

    // The id of the stage opens nothing of the bridge, and the token opens no stage.
    let id = base.rsplit('/').nth(1).unwrap();
    assert!(missing(&format!("{origin}/_web/{id}/index.html")));
    assert!(missing(&format!("{origin}/_web/{id}/poll")));
    assert!(missing(&format!(
        "{origin}/_stage/{}/index.html",
        session.token
    )));

    close_session(&session.token);
    assert!(missing(&stage), "a closed canvas has no stage");
}

#[test]
fn a_pack_is_readable_from_the_stage_and_is_never_a_page() {
    let dir = tempfile::tempdir().unwrap();
    let session = open_session(bridge::CANVAS_APP).unwrap();
    let stage = stage_of(&session);
    let base = stage.strip_suffix("index.html").unwrap();
    let script = format!("{base}pack/diagrams/npm/one@1/one.js");
    assert!(missing(&script), "the pack is not there yet");

    set_pack_root(&session.token, Pack::Diagrams, pack_fixture(dir.path())).unwrap();
    assert!(
        text(get(&stage)).contains(r#""one":"./pack/diagrams/npm/one@1/one.js""#),
        "the import map names the route"
    );
    let file = get(&script);
    assert_eq!(file.header("Access-Control-Allow-Origin"), Some("*"));
    assert_eq!(file.header("X-Content-Type-Options"), Some("nosniff"));
    assert_eq!(
        file.header("Content-Type"),
        Some("text/javascript; charset=utf-8")
    );
    assert_eq!(text(file), "export default 1;");
    assert_eq!(
        get(&format!("{base}pack/diagrams/npm/one@1/page.html")).header("Content-Type"),
        Some("text/plain; charset=utf-8")
    );
    assert!(missing(&format!("{base}pack/core/npm/one@1/one.js")));
    assert!(missing(&format!("{base}pack/nope/npm/one@1/one.js")));
    close_session(&session.token);

    let other = open_session(bridge::DEMO_APP).unwrap();
    assert!(set_pack_root(&other.token, Pack::Core, dir.path().join("vendor.bin")).is_err());
    close_session(&other.token);
}

#[test]
fn an_unknown_frame_is_dropped() {
    for frame in [
        json!({"type": "format_disk"}),
        json!({"type": "event", "revision": "one", "name": 2}),
        json!({"kind": "ready"}),
        json!(null),
    ] {
        assert_eq!(bridge::decode_from_canvas(&frame), None, "{frame}");
    }
    assert_eq!(
        bridge::decode_from_canvas(&json!({"type": "hung"})),
        Some(FromCanvas::Hung)
    );
}

#[test]
fn the_palette_has_the_same_names_in_each_theme() {
    let dark = CanvasPalette::of(&palette_for(ThemeId::DARK));
    let light = CanvasPalette::of(&palette_for(ThemeId::LIGHT));
    assert_eq!((dark.mode, light.mode), ("dark", "light"));
    assert!(dark.vars.keys().eq(light.vars.keys()));
    assert_ne!(dark.vars, light.vars);
    let frame = bridge::canvas_to_value(&ToCanvas::Palette { palette: dark });
    assert_eq!(frame["type"], "palette");
}

/// Serves a canvas to a real browser, for a person or a script that drives one.
///
/// `KUBIQ_CANVAS_BUNDLES` is the folder that `_tools/webassets.py pack --tenant canvas` wrote. The
/// test prints the address of a control server: `POST /open` starts a session, `POST /send` passes
/// one `ToCanvas` frame, `GET /receive` gives the decoded `FromCanvas` frames, `GET /palette/dark`
/// gives a palette, and `POST /quit` ends the test.
#[test]
#[ignore = "waits for a browser"]
fn serve_for_a_browser() {
    let bundles = PathBuf::from(std::env::var("KUBIQ_CANVAS_BUNDLES").expect("the bundles"));
    let control = tiny_http::Server::http("127.0.0.1:0").unwrap();
    eprintln!("control http://{}", control.server_addr());
    let mut session: Option<WebSession> = None;
    for mut request in control.incoming_requests() {
        let mut body = String::new();
        request.as_reader().read_to_string(&mut body).unwrap();
        let answer: Value = match request.url() {
            "/open" => {
                if let Some(old) = session.take() {
                    close_session(&old.token);
                }
                let new = open_session(bridge::CANVAS_APP).unwrap();
                for pack in Pack::ALL {
                    let folder = std::fs::read_dir(bundles.join(pack.app())).unwrap();
                    let bundle = folder.flatten().next().unwrap().path();
                    set_pack_root(&new.token, *pack, bundle).unwrap();
                }
                let url = json!(new.url);
                session = Some(new);
                url
            }
            "/send" => {
                let token = &session.as_ref().expect("open first").token;
                send(token, serde_json::from_str(&body).unwrap());
                Value::Null
            }
            "/receive" => receive(&session.as_ref().expect("open first").token)
                .iter()
                .map(|frame| match bridge::decode_from_canvas(frame) {
                    Some(_) => frame.clone(),
                    None => json!({"type": "REFUSED", "frame": frame}),
                })
                .collect(),
            "/palette/dark" => json!(CanvasPalette::of(&palette_for(ThemeId::DARK))),
            "/palette/light" => json!(CanvasPalette::of(&palette_for(ThemeId::LIGHT))),
            _ => {
                let _ = request.respond(tiny_http::Response::empty(204));
                return;
            }
        };
        let _ = request.respond(tiny_http::Response::from_string(answer.to_string()));
    }
}
