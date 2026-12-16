//! The worker against a fake adapter whose run command `printf`s a JUnit report: no test tool
//! needed. Unix only, for the shell.
#![cfg(unix)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::*;
use kubiq_test::shell::quote;
use kubiq_test::{ReportFormat, TestSuite};

const JUNIT: &str = r#"<?xml version="1.0"?>
<testsuites><testsuite name="m" tests="3">
<testcase classname="m" name="ok" time="0.01"/>
<testcase classname="m" name="skipped"><skipped/></testcase>
<testcase classname="m" name="bad" time="0.02"><failure message="boom">trace</failure></testcase>
</testsuite></testsuites>
"#;

/// Writes [`JUNIT`] to the report path, after `sleep` seconds; records each selector it is asked.
struct Fake {
    sleep: u32,
    asked: Mutex<Vec<Selector>>,
}

impl Adapter for Fake {
    fn id(&self) -> &'static str {
        "fake"
    }
    fn label(&self) -> &'static str {
        "fake"
    }
    fn detect(&self, _probe: &dyn kubiq_test::ProjectProbe) -> Vec<Detection> {
        Vec::new()
    }
    fn discover_command(&self, _suite: &TestSuite, _ctx: &PlanContext) -> Option<String> {
        None
    }
    fn parse_discovery(&self, _suite: &TestSuite, _stdout: &str) -> Result<Vec<TestItem>, String> {
        Ok(Vec::new())
    }
    fn run_command(
        &self,
        _suite: &TestSuite,
        selector: &Selector,
        report: &str,
        _ctx: &PlanContext,
    ) -> Result<Invocation, String> {
        self.asked.lock().unwrap().push(selector.clone());
        Ok(Invocation {
            command: format!(
                "echo running; sleep {}; printf '%s' {} > {}",
                self.sleep,
                quote(JUNIT),
                quote(report)
            ),
            format: ReportFormat::JunitXml,
            source: ReportSource::File,
        })
    }
}

fn config() -> TestConfig {
    TestConfig {
        version: kubiq_test::CONFIG_VERSION,
        suites: vec![TestSuite {
            name: "unit".into(),
            adapter: "fake".into(),
            ..Default::default()
        }],
    }
}

fn setup(sleep: u32) -> (tempfile::TempDir, Tests, Arc<Fake>, ProjectId) {
    let dir = tempfile::tempdir().unwrap();
    // The process-wide execution models: the shipped `user` kind over an empty config root. A
    // second install in the same test binary is ignored.
    crate::exec::install(
        crate::exec::Registry::with_defaults(),
        &std::env::temp_dir().join("kubiq-tests-exec"),
    );
    let fake = Arc::new(Fake {
        sleep,
        asked: Mutex::new(Vec::new()),
    });
    let mut registry = Registry::default();
    registry.add(fake.clone());
    let tests = Tests::new(dir.path().join("config"), registry, Mailbox::nowhere());
    std::fs::create_dir_all(dir.path().join("project")).unwrap();
    (dir, tests, fake, ProjectId::generate())
}

fn all() -> RunTarget {
    RunTarget::Selector(Selector::All)
}

#[test]
fn a_saved_configuration_is_trusted_and_a_hand_edit_is_not() {
    let (dir, tests, _, project) = setup(0);
    let root = dir.path().join("project");
    tests.save_config(project, &config()).unwrap();
    assert!(tests.config_view(project, &root).trusted);

    let path = store::config_path(&dir.path().join("config"), project);
    let edited = std::fs::read_to_string(&path).unwrap().replace("unit", "other");
    std::fs::write(&path, edited).unwrap();
    let view = tests.config_view(project, &root);
    assert!(!view.trusted);
    let refused = tests.start(project, &root, None, all(), TestOrigin::User);
    assert_eq!(refused, Err(UNTRUSTED.to_string()));

    tests.approve(project, view.fingerprint.as_deref().unwrap());
    assert!(tests.config_view(project, &root).trusted);
}

#[test]
fn a_run_reads_its_report_and_reruns_what_failed() {
    let (dir, tests, fake, project) = setup(0);
    let root = dir.path().join("project");
    tests.save_config(project, &config()).unwrap();
    let runs = tests.start(project, &root, None, all(), TestOrigin::User).unwrap();
    assert_eq!(runs.len(), 1);
    assert!(tests.wait(&runs, Duration::from_secs(30)));

    let info = tests.info(runs[0]).unwrap();
    assert_eq!(info.state, RunState::Finished, "{:?}", info.error);
    assert_eq!((info.counts.passed, info.counts.failed, info.counts.skipped), (1, 1, 1));
    assert!(tests.output(runs[0], 10).iter().any(|line| line == "running"));

    let results = tests.results(project, Some(runs[0]), None);
    assert_eq!(results[0].1[0].status, Status::Failed, "failures first");
    let on_disk = store::load_last(&dir.path().join("config"), project);
    assert_eq!(on_disk.suites["unit"].info.run, runs[0]);

    let again = tests
        .start(project, &root, None, RunTarget::Failed, TestOrigin::User)
        .unwrap();
    assert!(tests.wait(&again, Duration::from_secs(30)));
    let asked = fake.asked.lock().unwrap().clone();
    assert!(matches!(&asked[1], Selector::Ids(ids) if ids.len() == 1));
}

#[test]
fn the_same_selector_attaches_another_queues_and_cancel_kills() {
    let (dir, tests, _, project) = setup(30);
    let root = dir.path().join("project");
    tests.save_config(project, &config()).unwrap();
    let first = tests.start(project, &root, None, all(), TestOrigin::User).unwrap();
    let same = tests.start(project, &root, None, all(), TestOrigin::User).unwrap();
    assert_eq!(first, same);
    let other = tests
        .start(
            project,
            &root,
            None,
            RunTarget::Selector(Selector::Ids(vec!["m.ok".into()])),
            TestOrigin::Agent {
                key: "agent".into(),
                name: "Agent".into(),
            },
        )
        .unwrap();
    assert_ne!(first, other);
    assert_eq!(tests.info(other[0]).unwrap().state, RunState::Queued);

    assert!(tests.cancel(other[0]));
    assert_eq!(tests.info(other[0]).unwrap().state, RunState::Cancelled);
    // Let the shell reach its sleep, then kill the group.
    std::thread::sleep(Duration::from_millis(300));
    assert!(tests.cancel(first[0]));
    assert!(tests.wait(&first, Duration::from_secs(10)));
    assert_eq!(tests.info(first[0]).unwrap().state, RunState::Cancelled);
}
