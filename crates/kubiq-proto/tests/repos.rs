//! The repository family's payloads, and the one function that decides what a repository URL is.
//!
//! `parse_repo_url` is the whole reason this file is long: it is the single place URL sniffing
//! lives, so both its acceptances and its refusals are contract rather than detail. The two
//! round-trip tests guard the rest — that a clone request crosses whole, and that a settings blob
//! written before the two roots existed still reads.

use kubiq_proto::ids::CloneId;
use kubiq_proto::messages::Message;
use kubiq_proto::repos::{CloneRequest, RepoSource, is_fetchable_url, is_ssh_url, parse_repo_url};
use kubiq_proto::settings::{HOST_SETTINGS_SCHEMA, HostSettings};

#[test]
fn a_repository_url_is_taken_apart_and_normalised() {
    // (text, host, owner, name)
    let cases = [
        (
            "https://github.com/rust-lang/rust",
            "github.com",
            "rust-lang",
            "rust",
        ),
        (
            "https://github.com/rust-lang/rust.git",
            "github.com",
            "rust-lang",
            "rust",
        ),
        (
            "https://github.com/rust-lang/rust/",
            "github.com",
            "rust-lang",
            "rust",
        ),
        (
            "  https://github.com/rust-lang/rust  ",
            "github.com",
            "rust-lang",
            "rust",
        ),
        // Uppercase in a host is still the same host.
        (
            "https://GitHub.com/rust-lang/rust",
            "github.com",
            "rust-lang",
            "rust",
        ),
        // GitLab subgroups: everything but the last segment is the owner.
        (
            "https://gitlab.com/group/sub/name",
            "gitlab.com",
            "group/sub",
            "name",
        ),
        (
            "https://gitlab.com/group/sub/deeper/name.git",
            "gitlab.com",
            "group/sub/deeper",
            "name",
        ),
        // An unknown host is a repository only when the path says so.
        (
            "https://git.example.com/team/thing.git",
            "git.example.com",
            "team",
            "thing",
        ),
    ];

    for (text, host, owner, name) in cases {
        let parsed = parse_repo_url(text).unwrap_or_else(|| panic!("{text} is a repository"));
        assert_eq!(parsed.host, host, "{text}");
        assert_eq!(parsed.owner, owner, "{text}");
        assert_eq!(parsed.name, name, "{text}");
        // Whatever came in, the clone URL is one shape.
        assert_eq!(
            parsed.clone_url,
            format!("https://{host}/{owner}/{name}.git")
        );
    }
}

#[test]
fn an_ssh_url_keeps_its_transport_user_and_port() {
    // (text, host, owner, name, clone_url)
    let cases = [
        (
            "git@github.com:rust-lang/rust.git",
            "github.com",
            "rust-lang",
            "rust",
            "git@github.com:rust-lang/rust.git",
        ),
        // Any user name, and no `.git` needed: the scheme says it is a repository.
        (
            "deploy@Git.Example.com:team/thing",
            "git.example.com",
            "team",
            "thing",
            "deploy@git.example.com:team/thing",
        ),
        (
            "ssh://git@host.example:2222/team/thing.git",
            "host.example",
            "team",
            "thing",
            "ssh://git@host.example:2222/team/thing.git",
        ),
        (
            "ssh://host.example/team/thing.git",
            "host.example",
            "team",
            "thing",
            "ssh://host.example/team/thing.git",
        ),
        // A nested path.
        (
            "git@gitlab.com:group/sub/deeper/name.git",
            "gitlab.com",
            "group/sub/deeper",
            "name",
            "git@gitlab.com:group/sub/deeper/name.git",
        ),
        // A git wiki is a repository called `name.wiki`.
        // The path stays as typed: no `.git` is added.
        (
            "git@ssh.dev.azure.com:v3/org/proj/repo",
            "ssh.dev.azure.com",
            "v3/org/proj",
            "repo",
            "git@ssh.dev.azure.com:v3/org/proj/repo",
        ),
        // No owner at all, and an absolute path.
        ("git@host:repo.git", "host", "", "repo", "git@host:repo.git"),
        (
            "ssh://git@host/repo.git",
            "host",
            "",
            "repo",
            "ssh://git@host/repo.git",
        ),
        (
            "git@host:/srv/git/repo.git",
            "host",
            "srv/git",
            "repo",
            "git@host:/srv/git/repo.git",
        ),
        (
            "git@github.com:acme/router.wiki.git",
            "github.com",
            "acme",
            "router.wiki",
            "git@github.com:acme/router.wiki.git",
        ),
        (
            "ssh://git@host/acme/router.wiki.git",
            "host",
            "acme",
            "router.wiki",
            "ssh://git@host/acme/router.wiki.git",
        ),
    ];
    for (text, host, owner, name, clone_url) in cases {
        let parsed = parse_repo_url(text).unwrap_or_else(|| panic!("{text} is a repository"));
        assert_eq!(parsed.host, host, "{text}");
        assert_eq!(parsed.owner, owner, "{text}");
        assert_eq!(parsed.name, name, "{text}");
        assert_eq!(parsed.clone_url, clone_url, "{text}");
    }
}

#[test]
fn a_secret_in_an_ssh_url_is_refused() {
    assert!(parse_repo_url("ssh://user:secret@host/a/b.git").is_none());
    assert!(!is_fetchable_url("ssh://user:secret@host/a/b.git"));
}

#[test]
fn the_fetchable_predicate_says_what_this_build_can_fetch() {
    for url in [
        "https://github.com/a/b.git",
        "https://host/any/path",
        "git@github.com:a/b.git",
        "ssh://git@host:22/a/b.git",
        "ssh://host/a/b.git",
    ] {
        assert!(is_fetchable_url(url), "{url}");
    }
    for url in [
        "",
        "https://",
        "http://github.com/a/b.git",
        "git://github.com/a/b.git",
        "file:///srv/repos/a.git",
        "/srv/repos/a.git",
        "github.com:a/b.git",
        "git@host",
        "ssh://host",
        // Search text, not a URL.
        "error in user@db:5432/app",
        "user@host:a b/c",
        "us er@host:a/b.git",
        "git@host:a//b.git",
        "git@host:.git",
        "git@host:/",
        "-x@host:a/b.git",
        "git@-host:a/b.git",
        "ssh://host:port/a.git",
    ] {
        assert!(!is_fetchable_url(url), "{url}");
    }
    // The parser and the predicate agree on every ssh form.
    for url in [
        "git@host:repo.git",
        "git@host:/srv/git/repo.git",
        "ssh://git@host/repo.git",
        "git@ssh.dev.azure.com:v3/org/proj/repo",
        "git@host:.git",
        "git@host:a//b.git",
        "user@host:a b/c",
    ] {
        assert_eq!(
            parse_repo_url(url).is_some(),
            is_fetchable_url(url),
            "{url}"
        );
    }
    assert!(is_ssh_url("git@github.com:a/b.git"));
    assert!(!is_ssh_url("https://github.com/a/b.git"));
}

#[test]
fn anything_that_is_not_a_repository_is_refused() {
    let cases = [
        "",
        "rust-lang/rust",
        "just some text",
        // An owner is not a repository.
        "https://github.com/rust-lang",
        "https://github.com/",
        "https://github.com",
        // A page inside a repository is a page.
        "https://github.com/rust-lang/rust/issues",
        // A query string or a fragment means a page, not a clone target.
        "https://github.com/rust-lang/rust?tab=readme",
        "https://github.com/rust-lang/rust#install",
        // GitHub paths that look like `owner/name` and are not.
        "https://github.com/settings/definition",
        "https://github.com/marketplace/actions/checkout",
        "https://github.com/orgs/rust-lang",
        "https://github.com/notifications/beta",
        "https://github.com/explore/things",
        // An unknown host with no `.git` to identify it.
        "https://example.com/team/thing",
        // Not https, and not an ssh form either.
        "http://github.com/rust-lang/rust",
        "ftp://github.com/rust-lang/rust",
        "git://github.com/rust-lang/rust.git",
        "file:///srv/repos/rust.git",
        // An ssh URL with no path, or with a password in it.
        "git@github.com:",
        "error in user@db:5432/app",
        "https://",
    ];

    for text in cases {
        assert!(parse_repo_url(text).is_none(), "{text} is not a repository");
    }
}

#[test]
fn a_clone_request_crosses_whole() {
    let message = Message::CloneRepo {
        request: CloneRequest {
            clone_id: CloneId::generate(),
            source: RepoSource::Url("https://github.com/rust-lang/rust.git".to_string()),
            branch: Some("main".to_string()),
            shallow: true,
            parent: "/Users/someone/code".to_string(),
            name: "rust".to_string(),
            ephemeral: false,
        },
    };

    let json = serde_json::to_string(&message).unwrap();
    let back = serde_json::from_str::<Message>(&json).unwrap();
    let Message::CloneRepo { request } = back else {
        panic!("not a clone");
    };
    let Message::CloneRepo { request: sent } = message else {
        unreachable!()
    };
    assert_eq!(request, sent);
    // The destination is `parent/name`, so both halves have to survive as they were typed.
    assert_eq!(request.parent, "/Users/someone/code");
    assert_eq!(request.name, "rust");
}

#[test]
fn a_settings_record_written_before_the_two_roots_still_reads() {
    // A schema-3 blob: every field added since defaults, which is what lets an older record parse.
    let json = r#"{
        "schema": 3,
        "isolate_agents": false,
        "search_excludes": ["target"],
        "search_fallbacks": ["grep"]
    }"#;

    let settings = serde_json::from_str::<HostSettings>(json).unwrap();
    assert_eq!(settings.schema, 3);
    assert_eq!(settings.projects_root, None);
    assert_eq!(settings.ephemeral_root, None);

    // And a record this build writes round-trips with both roots set.
    let written = HostSettings {
        projects_root: Some("/Users/someone/code".to_string()),
        ephemeral_root: Some("/Users/someone/.cache/kubiq".to_string()),
        ..HostSettings::default()
    };
    assert_eq!(written.schema, HOST_SETTINGS_SCHEMA);
    let json = serde_json::to_string(&written).unwrap();
    assert_eq!(
        serde_json::from_str::<HostSettings>(&json).unwrap(),
        written
    );
}
