//! The Outline panel over the three files of its design, and the link under a held `secondary`.

use super::*;

const JAVA: &str = "\
package demo;

@Service
public class NoticeService {
    private static final Logger LOG = null;
    private final NoticeRepository noticeRepository;
    private final AuditWriter auditWriter;

    public NoticeService(NoticeRepository repository, AuditWriter writer) {}

    @Transactional(readOnly = true)
    public StatusDomain getStatusDomain(NoticeId id) { return null; }

    protected void assertNoticeCanBeEdited(Notice notice) {}

    @Transactional
    public void transitionToErrorState(NoticeId id, ErrorCode code, Actor actor) {}

    void recordStatusChange(Notice notice, Status from, Status to) {}

    private static AuditRef of(Notice notice) { return null; }
    private static AuditRef of(NoticeId id, String title) { return null; }

    private synchronized void writeDispatch(Notice notice, Channel channel) {}

    public enum Channel { EMAIL, PEC, APP_PUSH }

    private record AuditRef(long id, String title) {}

    @FunctionalInterface
    public interface DispatchListener {
        void onDispatched(Notice notice, Channel channel);
    }
}
";

const PYTHON: &str = "\
logger = logging.getLogger(__name__)
_DEFAULT_WORKERS: int = 4
_DEFAULT_RETENTION_DAYS: int = 90


async def _consume_loop(queue: Queue, workers: int) -> None:
    def _on_task_done(task: Task) -> None:
        pass


def main() -> None:
    pass


@dataclass(frozen=True)
class PollConfig:
    interval_seconds: float
    retention_days: int
    workers: int = _DEFAULT_WORKERS

    @property
    def interval_ms(self) -> int:
        return 0

    @classmethod
    def from_env(cls) -> PollConfig:
        pass

    def __post_init__(self) -> None:
        pass


if __name__ == \"__main__\":
    main()
";

const MARKDOWN: &str = "\
# Audit trail design

One page on what is recorded and why.

## 1. Goal and scope

Every change of state leaves a trace.

## 3. Data model

### 3.1 Existing tables, usage and gaps

| audit_event | type |
|---|---|
| id | long |
| at | instant |

### 3.2 Actors

```sql
select 1;
```

### 3.4 Search key rule

TODO decide the prefix.

## 4. Event catalogue

### 4.2 Notices

#### 4.2.1 NC KO and NT KO failures

Text.
";

fn contents(fx: &mut Fx, rel: &str, text: &str) {
    let state = fx.state.clone();
    let path = rel.to_string();
    state.update(&mut fx.cx, |s, cx| s.select_file(path, cx));
    fx.cx.run_until_parked();
    let len = text.len() as u64;
    let project_id = fx.project;
    fx.send(Message::ProjectFileContents {
        project_id,
        rel_path: rel.to_string(),
        contents: kubiq_proto::files::FileContents {
            bytes: text.as_bytes().to_vec(),
            len,
            truncated: false,
            is_binary: false,
            version: Some(kubiq_proto::files::FileVersion {
                len,
                modified: None,
            }),
        },
    });
    fx.shot("outline-warmup");
}

fn caret(fx: &mut Fx, at: usize) {
    let state = fx.state.clone();
    state.update(&mut fx.cx, |s, cx| {
        let file = s.editor(cx).and_then(|e| e.active_file());
        if let Some(buffer) = file.and_then(|f| f.buffer()).cloned() {
            buffer.update(cx, |b, cx| b.set_selected_range(at..at, cx));
        }
        cx.notify();
    });
    fx.cx.run_until_parked();
}

#[test]
#[ignore]
fn outline_capture() {
    let mut fx = open();
    fx.mode(RailMode::IDE);
    let state = fx.state.clone();
    let window = fx.window;
    fx.cx
        .update_window(window, |_, w, cx| {
            state.update(cx, |s, cx| s.reveal_outline(w, cx))
        })
        .unwrap();
    for (name, text, at) in [
        ("Notice.java", JAVA, "getStatusDomain"),
        ("main.py", PYTHON, "interval_ms"),
        ("audit.md", MARKDOWN, "decide the prefix"),
    ] {
        contents(&mut fx, name, text);
        caret(&mut fx, text.find(at).unwrap());
        for (theme, tag) in [(ThemeId::DARK, "dark"), (ThemeId::LIGHT, "light")] {
            fx.theme(theme);
            let img = fx.shot(&format!("{tag}-outline-{name}"));
            crop(&img, &format!("{tag}-outline-{name}-crop"), 0, 40, 480, 860);
        }
    }

    // A filter by kind, and a kind hidden by its chip.
    contents(&mut fx, "Notice.java", JAVA);
    let filter = state.read_with(&fx.cx, |s, _| s.outline_filter.clone());
    for (query, tag) in [("m:sta", "filter"), ("zzz", "none")] {
        fx.cx
            .update_window(window, |_, w, cx| {
                filter.update(cx, |f, cx| f.set_value(query, w, cx));
                state.update(cx, |s, cx| {
                    s.outline_hidden.insert(kubiq_code::DefKind::Field);
                    cx.notify();
                });
            })
            .unwrap();
        fx.cx.run_until_parked();
        let img = fx.shot(&format!("outline-{tag}"));
        crop(&img, &format!("outline-{tag}-crop"), 0, 40, 480, 860);
    }

    // The pointer at rest on a name, and `secondary` pressed: the name is a link.
    contents(&mut fx, "main.py", PYTHON);
    fx.theme(ThemeId::DARK);
    let at = PYTHON.rfind("main()").unwrap();
    let point = state
        .read_with(&fx.cx, |s, cx| {
            let buffer = s.editor(cx)?.active_file()?.buffer()?.read(cx);
            buffer.range_to_bounds(&(at..at + 4)).map(|b| b.center())
        })
        .expect("the word is on screen");
    let secondary = fx.cx.update(|cx| gpui::Modifiers::secondary_key(cx));
    for event in [
        gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
            position: point,
            pressed_button: None,
            modifiers: gpui::Modifiers::default(),
        }),
        gpui::PlatformInput::ModifiersChanged(gpui::ModifiersChangedEvent {
            modifiers: secondary,
            capslock: gpui::Capslock { on: false },
        }),
    ] {
        fx.cx
            .update_window(window, |_, w, cx| w.dispatch_event(event, cx))
            .unwrap();
        fx.cx.run_until_parked();
    }
    let img = fx.shot("nav-link");
    crop(&img, "nav-link-crop", 300, 300, 800, 560);
}
