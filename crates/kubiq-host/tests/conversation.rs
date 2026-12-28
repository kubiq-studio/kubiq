//! One live agent's pump, over the bus, with a bridge that is not a process.
//!
//! `Conversation::start` takes any `IoBridge`, so the whole of the pump — the
//! mapping, the sequence numbering, the ending — is testable without a
//! harness, a pipe or a second of waiting. What a real harness contributes is
//! covered in `crates/agent-manager`'s own bridge tests; what is covered here
//! is everything between an event and the bus.

use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_manager::io::{
    AgentEvent, AgentInput, AgentInputSink, Content, IoBridge, PermissionOutcome,
    StopReason as LibStop, ToolCall, ToolCallUpdate, ToolKind, ToolStatus,
};
use kubiq_host::armed::Answering;
use kubiq_host::conversation::{ConvFlags, Conversation};
use kubiq_proto::bus::{self, Client, HostEnd, To};
use kubiq_proto::conversation::{ConvContent, ConvUpdate, StopReason, ToolStatus as WireStatus};
use kubiq_proto::messages::Message;
use kubiq_proto::work::AgentId;

/// Neither of Kubiq's own overrides, which is what every conversation here runs with: the pump's
/// behaviour under them is the subject of the one test that turns one on.
fn flags() -> Arc<ConvFlags> {
    ConvFlags::new(AgentId::generate(), false, false)
}

/// Long enough for a thread to be scheduled on a loaded machine.
const PATIENCE: Duration = Duration::from_secs(5);

/// A bridge that says what it was told to say and then ends. Its input side
/// records what was sent to it, so a prompt can be followed to the far end.
struct Scripted {
    events: mpsc::Receiver<AgentEvent>,
    sent: Arc<Mutex<Vec<AgentInput>>>,
}

struct ScriptedInput {
    sent: Arc<Mutex<Vec<AgentInput>>>,
}

impl AgentInputSink for ScriptedInput {
    fn send(&self, input: AgentInput) -> anyhow::Result<()> {
        self.sent.lock().unwrap().push(input);
        Ok(())
    }
}

impl Scripted {
    /// A bridge that will emit `events` and then reach end of stream.
    fn new(events: Vec<AgentEvent>) -> (Self, Arc<Mutex<Vec<AgentInput>>>) {
        let (tx, rx) = mpsc::channel();
        for event in events {
            tx.send(event).unwrap();
        }
        let sent = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                events: rx,
                sent: Arc::clone(&sent),
            },
            sent,
        )
    }
}

impl IoBridge for Scripted {
    fn send(&mut self, input: AgentInput) -> anyhow::Result<()> {
        self.sent.lock().unwrap().push(input);
        Ok(())
    }

    fn next_event(&mut self) -> anyhow::Result<Option<AgentEvent>> {
        Ok(self.events.recv().ok())
    }

    fn input(&self) -> Option<Arc<dyn AgentInputSink>> {
        Some(Arc::new(ScriptedInput {
            sent: Arc::clone(&self.sent),
        }))
    }
}

/// A bridge that blocks in `next_event` until cancelled — cancelling ends its stream, the same way
/// closing a real child's input makes it exit. What an unload/resume test needs: a pump genuinely
/// in flight, not one that has already reached end of stream on its own.
struct Cancellable {
    rx: mpsc::Receiver<Option<AgentEvent>>,
    tx: mpsc::Sender<Option<AgentEvent>>,
}

struct CancellableInput {
    tx: mpsc::Sender<Option<AgentEvent>>,
}

impl Cancellable {
    fn new() -> (Self, mpsc::Sender<Option<AgentEvent>>) {
        let (tx, rx) = mpsc::channel();
        (Self { rx, tx: tx.clone() }, tx)
    }
}

impl IoBridge for Cancellable {
    fn send(&mut self, _input: AgentInput) -> anyhow::Result<()> {
        Ok(())
    }

    fn next_event(&mut self) -> anyhow::Result<Option<AgentEvent>> {
        Ok(self.rx.recv().unwrap_or(None))
    }

    fn input(&self) -> Option<Arc<dyn AgentInputSink>> {
        Some(Arc::new(CancellableInput {
            tx: self.tx.clone(),
        }))
    }
}

impl AgentInputSink for CancellableInput {
    fn send(&self, input: AgentInput) -> anyhow::Result<()> {
        // A stop is a `Shutdown`; a cancel leaves the harness alive, so only the former ends
        // this fake's stream.
        if matches!(input, AgentInput::Shutdown) {
            let _ = self.tx.send(None);
        }
        Ok(())
    }
}

/// A bridge with no detached input handle — what a one-shot harness is.
struct OneShot;

impl IoBridge for OneShot {
    fn send(&mut self, _input: AgentInput) -> anyhow::Result<()> {
        Ok(())
    }

    fn next_event(&mut self) -> anyhow::Result<Option<AgentEvent>> {
        Ok(None)
    }
}

/// The host end comes back with the client because a mailbox is taken from it,
/// and the hub because dropping it would detach the client under the test.
fn bus_pair() -> (bus::Hub, HostEnd, Client) {
    let (hub, host) = bus::hub();
    let client = hub.connect();
    (hub, host, client)
}

fn drain(client: &Client, count: usize) -> Vec<Message> {
    let mut got = Vec::new();
    while got.len() < count {
        match client.from_host().recv_timeout(PATIENCE) {
            Ok(message) => got.push(message),
            Err(_) => panic!("only {} of {count} messages arrived: {got:#?}", got.len()),
        }
    }
    got
}

fn text(text: &str) -> AgentEvent {
    AgentEvent::AgentMessageChunk {
        content: Content::text(text),
        message_id: Some("m1".to_string()),
        origin: agent_manager::io::Origin::default(),
    }
}

/// A chunk of the agent's prose under a named message, so a test can say where one message ends
/// and the next begins — which is the only thing that distinguishes them.
fn text_under(message_id: &str, text: &str) -> AgentEvent {
    AgentEvent::AgentMessageChunk {
        content: Content::text(text),
        message_id: Some(message_id.to_string()),
        origin: agent_manager::io::Origin::default(),
    }
}

/// A chunk from something the agent spawned rather than from the agent itself. `parent_tool_use_id`
/// is what makes it a subagent's, and is what the naming pass filters on.
fn subagent_text(text: &str) -> AgentEvent {
    AgentEvent::AgentMessageChunk {
        content: Content::text(text),
        message_id: Some("sub".to_string()),
        origin: agent_manager::io::Origin {
            parent_tool_use_id: Some("t1".to_string()),
            ..agent_manager::io::Origin::default()
        },
    }
}

/// The turn is over, with nothing wrong.
fn turn_ended() -> AgentEvent {
    AgentEvent::TurnEnded {
        stop_reason: LibStop::EndTurn,
        error: None,
    }
}

/// The whole path: an event goes in, a bus message comes out, stamped with the
/// agent that produced it and a sequence number that starts at one.
#[test]
fn what_the_harness_says_reaches_the_bus_in_order() {
    let (_hub, host_end, client) = bus_pair();
    let id = AgentId::generate();
    let (bridge, _) = Scripted::new(vec![
        AgentEvent::SessionStarted {
            session_id: Some("s1".to_string()),
            model: Some("claude-opus-5".to_string()),
            mode: None,
            tools: Vec::new(),
            agents: Vec::new(),
        },
        text("hello"),
        AgentEvent::TurnEnded {
            stop_reason: LibStop::EndTurn,
            error: None,
        },
    ]);

    let host = host_end.mailbox(To::Client(client.id()));
    let conversation = Conversation::start(
        id,
        Box::new(bridge),
        host,
        0,
        None,
        None,
        false,
        flags(),
        None,
        None,
        Default::default(),
    );
    let messages = drain(&client, 4);

    let seqs: Vec<u64> = messages
        .iter()
        .filter_map(|message| match message {
            Message::ConversationUpdate { seq, .. } => Some(*seq),
            _ => None,
        })
        .collect();
    assert_eq!(seqs, vec![1, 2, 3], "one per event, in order");

    for message in &messages[..3] {
        let Message::ConversationUpdate { agent_id, .. } = message else {
            panic!("expected an update, got {message:?}");
        };
        assert_eq!(*agent_id, id, "every update names the agent it came from");
    }

    let Message::ConversationUpdate { update, .. } = &messages[1] else {
        panic!("expected an update");
    };
    let ConvUpdate::AgentChunk {
        content,
        message_id,
        subagent,
        at,
    } = &**update
    else {
        panic!("expected an agent chunk");
    };
    assert_eq!(*content, ConvContent::Text("hello".to_string()));
    assert_eq!(message_id.as_deref(), Some("m1"));
    assert_eq!(*subagent, None);
    // A live chunk is dated when the host hears it; the bridge here speaks no ACP, so nothing
    // it says is a replay.
    assert!(at.is_some_and(|ms| ms > 1_700_000_000_000), "{at:?}");

    // End of stream is the harness going, and the pump says so itself.
    assert!(matches!(
        messages[3],
        Message::ConversationEnded {
            stop_reason: StopReason::EndTurn,
            ..
        }
    ));
    conversation.stop(false);
}

/// The scripted bridge, claiming to speak ACP — whose `session/load` replays history ahead of
/// the handshake's `SessionStarted`.
struct AcpScripted(Scripted);

impl IoBridge for AcpScripted {
    fn send(&mut self, input: AgentInput) -> anyhow::Result<()> {
        self.0.send(input)
    }

    fn next_event(&mut self) -> anyhow::Result<Option<AgentEvent>> {
        self.0.next_event()
    }

    fn input(&self) -> Option<Arc<dyn AgentInputSink>> {
        self.0.input()
    }

    fn acp_capabilities(&self) -> Option<agent_manager::io::AcpCapabilities> {
        Some(agent_manager::io::AcpCapabilities::default())
    }
}

/// A replayed message is history, not speech: it is left undated rather than dated to the moment
/// it was reloaded, and only what follows the handshake carries the time it was heard.
#[test]
fn an_acp_replay_is_undated_and_what_follows_it_is_dated() {
    let (_hub, host_end, client) = bus_pair();
    let (bridge, _) = Scripted::new(vec![
        text_under("old", "said yesterday"),
        AgentEvent::SessionStarted {
            session_id: Some("s1".to_string()),
            model: None,
            mode: None,
            tools: Vec::new(),
            agents: Vec::new(),
        },
        text_under("new", "said now"),
    ]);
    let host = host_end.mailbox(To::Client(client.id()));
    let conversation = Conversation::start(
        AgentId::generate(),
        Box::new(AcpScripted(bridge)),
        host,
        0,
        None,
        None,
        false,
        flags(),
        None,
        None,
        Default::default(),
    );
    let ats: Vec<Option<i64>> = drain(&client, 3)
        .into_iter()
        .filter_map(|message| match message {
            Message::ConversationUpdate { update, .. } => match *update {
                ConvUpdate::AgentChunk { at, .. } => Some(at),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(ats.len(), 2);
    assert_eq!(ats[0], None, "the replayed message has no time of its own");
    assert!(ats[1].is_some(), "the live one is dated");
    conversation.stop(false);
}

/// A tool call and its completion are two messages about one block, which is
/// what lets a transcript patch rather than redraw.
#[test]
fn a_tool_call_and_its_completion_keep_the_same_id() {
    let (_hub, host_end, client) = bus_pair();
    let mut call = ToolCall::new("t1", "Bash ls");
    call.kind = ToolKind::Execute;
    call.status = ToolStatus::InProgress;
    let (bridge, _) = Scripted::new(vec![
        AgentEvent::ToolCall { call },
        AgentEvent::ToolCallUpdate {
            update: ToolCallUpdate::finished("t1", ToolStatus::Completed),
        },
    ]);

    let host = host_end.mailbox(To::Client(client.id()));
    let conversation = Conversation::start(
        AgentId::generate(),
        Box::new(bridge),
        host,
        0,
        None,
        None,
        false,
        flags(),
        None,
        None,
        Default::default(),
    );
    let messages = drain(&client, 3);

    let Message::ConversationUpdate { update, .. } = &messages[0] else {
        panic!("expected an update");
    };
    let ConvUpdate::ToolCall(record) = &**update else {
        panic!("expected a tool call, got {update:?}");
    };
    assert_eq!(record.id, "t1");

    let Message::ConversationUpdate { update, .. } = &messages[1] else {
        panic!("expected an update");
    };
    let ConvUpdate::ToolCallUpdate(patch) = &**update else {
        panic!("expected a patch, got {update:?}");
    };
    assert_eq!(patch.id, "t1", "the patch names the call it completes");
    assert_eq!(patch.status, Some(WireStatus::Completed));
    assert_eq!(patch.title, None, "a patch changes only what it names");
    conversation.stop(false);
}

/// A prompt reaches the harness from a thread that does not own the bridge —
/// which is the whole reason `IoBridge::input` exists, since `next_event`
/// blocks and the pump is sitting in it.
#[test]
fn a_prompt_reaches_a_bridge_the_pump_thread_owns() {
    let (_hub, host_end, client) = bus_pair();
    let (bridge, sent) = Scripted::new(Vec::new());

    let host = host_end.mailbox(To::Client(client.id()));
    let conversation = Conversation::start(
        AgentId::generate(),
        Box::new(bridge),
        host,
        0,
        None,
        None,
        false,
        flags(),
        None,
        None,
        Default::default(),
    );
    assert!(conversation.accepts_input());

    conversation.prompt("do the thing".to_string()).unwrap();

    let sent = sent.lock().unwrap();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].prompt_text().as_deref(), Some("do the thing"));
}

/// A harness that takes nothing after launch refuses here rather than
/// swallowing the turn, so a composer that should not have offered to send
/// finds out.
#[test]
fn a_one_shot_harness_refuses_a_second_turn() {
    let (_hub, host_end, client) = bus_pair();
    let host = host_end.mailbox(To::Client(client.id()));
    let conversation = Conversation::start(
        AgentId::generate(),
        Box::new(OneShot),
        host,
        0,
        None,
        None,
        false,
        flags(),
        None,
        None,
        Default::default(),
    );

    assert!(!conversation.accepts_input());
    assert!(conversation.prompt("again".to_string()).is_err());
}

/// The multiplexing claim, tested rather than asserted: two agents streaming
/// at once down one bus, told apart by nothing but the id on each message.
#[test]
fn two_conversations_share_one_bus_without_interleaving() {
    let (_hub, host_end, client) = bus_pair();
    let first = AgentId::generate();
    let second = AgentId::generate();

    let (one, _) = Scripted::new(vec![text("from one"), text("still one")]);
    let (two, _) = Scripted::new(vec![text("from two"), text("still two")]);

    let a = Conversation::start(
        first,
        Box::new(one),
        host_end.mailbox(To::Client(client.id())),
        0,
        None,
        None,
        false,
        flags(),
        None,
        None,
        Default::default(),
    );
    let b = Conversation::start(
        second,
        Box::new(two),
        host_end.mailbox(To::Client(client.id())),
        0,
        None,
        None,
        false,
        flags(),
        None,
        None,
        Default::default(),
    );

    let messages = drain(&client, 6);

    // Order is promised per agent, not across them, so each agent's own
    // sequence is what has to be intact.
    for id in [first, second] {
        let seqs: Vec<u64> = messages
            .iter()
            .filter_map(|message| match message {
                Message::ConversationUpdate { agent_id, seq, .. } if *agent_id == id => Some(*seq),
                _ => None,
            })
            .collect();
        assert_eq!(seqs, vec![1, 2], "agent {id} numbered its own updates");
    }

    a.stop(false);
    b.stop(false);
}

/// A pump started with a non-zero `start_seq` continues the count rather than restarting it —
/// what P3's pending-agent picker needs, since its own pre-launch message already claimed seq 1.
#[test]
fn a_pump_continues_from_its_start_seq() {
    let (_hub, host_end, client) = bus_pair();
    let (bridge, _) = Scripted::new(vec![text("hello")]);

    let host = host_end.mailbox(To::Client(client.id()));
    let conversation = Conversation::start(
        AgentId::generate(),
        Box::new(bridge),
        host,
        41,
        None,
        None,
        false,
        flags(),
        None,
        None,
        Default::default(),
    );
    let messages = drain(&client, 1);

    let Message::ConversationUpdate { seq, .. } = &messages[0] else {
        panic!("expected an update, got {:?}", messages[0]);
    };
    assert_eq!(*seq, 42, "the first frame continues start_seq, not 1");
    conversation.stop(false);
}

/// An unload is `stop(true)`: quiet, and it hands back the last `seq` the pump actually reached,
/// which is what the coordinator uses to pick up where a resume's own pump must continue.
#[test]
fn a_quiet_stop_sends_no_conversation_ended_and_returns_the_last_seq() {
    let (_hub, host_end, client) = bus_pair();
    let id = AgentId::generate();
    let (bridge, tx) = Cancellable::new();

    let host = host_end.mailbox(To::Client(client.id()));
    let conversation = Conversation::start(
        id,
        Box::new(bridge),
        host,
        0,
        None,
        None,
        false,
        flags(),
        None,
        None,
        Default::default(),
    );

    tx.send(Some(text("hello"))).unwrap();
    tx.send(Some(text("again"))).unwrap();
    let messages = drain(&client, 2);
    assert!(matches!(
        &messages[1],
        Message::ConversationUpdate { seq: 2, .. }
    ));

    let last_seq = conversation.stop(true);
    assert_eq!(
        last_seq, 2,
        "stop hands back the last seq the pump actually reached"
    );

    // In particular, no `ConversationEnded` — an unload produces exactly one lifecycle message,
    // and it is not this one.
    assert!(
        client
            .from_host()
            .recv_timeout(Duration::from_millis(200))
            .is_err(),
        "a quiet stop must send no ConversationEnded"
    );
}

/// The non-quiet path is unchanged: stopping a conversation still says so.
#[test]
fn a_stop_that_is_not_quiet_still_sends_conversation_ended() {
    let (_hub, host_end, client) = bus_pair();
    let id = AgentId::generate();
    let (bridge, _tx) = Cancellable::new();

    let host = host_end.mailbox(To::Client(client.id()));
    let conversation = Conversation::start(
        id,
        Box::new(bridge),
        host,
        0,
        None,
        None,
        false,
        flags(),
        None,
        None,
        Default::default(),
    );
    conversation.stop(false);

    let messages = drain(&client, 1);
    assert!(matches!(messages[0], Message::ConversationEnded { .. }));
}

/// The exact arithmetic `unload_conversation` relies on: a resumed pump, started at one past an
/// unloaded pump's last seq, continues the conversation's sequence rather than restarting it.
#[test]
fn a_relaunch_after_an_unload_continues_the_conversations_own_sequence() {
    let (_hub, host_end, client) = bus_pair();
    let id = AgentId::generate();
    let (bridge, tx) = Cancellable::new();

    let host = host_end.mailbox(To::Client(client.id()));
    let conversation = Conversation::start(
        id,
        Box::new(bridge),
        host,
        0,
        None,
        None,
        false,
        flags(),
        None,
        None,
        Default::default(),
    );
    tx.send(Some(text("hello"))).unwrap();
    drain(&client, 1);
    let last_seq = conversation.stop(true);
    assert_eq!(last_seq, 1);

    let (bridge2, _) = Scripted::new(vec![text("again")]);
    let resumed = Conversation::start(
        id,
        Box::new(bridge2),
        host_end.mailbox(To::Client(client.id())),
        last_seq + 1,
        None,
        None,
        false,
        flags(),
        None,
        None,
        Default::default(),
    );
    let messages = drain(&client, 1);
    assert!(matches!(
        &messages[0],
        Message::ConversationUpdate { seq: 3, .. }
    ));
    resumed.stop(false);
}

/// The opening reply is what a conversation is named after, and it is an accumulation: chunks
/// sharing a `message_id` are one message, so gathering it is the pump's job and nobody else can
/// do it — the coordinator is handed the finished sentence.
#[test]
fn the_opening_reply_is_gathered_whole_and_published_when_the_turn_ends() {
    let (_hub, host_end, client) = bus_pair();
    let (bridge, _) = Scripted::new(vec![
        text_under("m1", "Added a fold "),
        text_under("m1", "control to the header."),
        // Not the agent talking, so not what the conversation is about.
        subagent_text("I read every file under src/."),
        // A second message. The naming is after what the conversation opened with.
        text_under("m2", "Anything else?"),
        turn_ended(),
    ]);

    let host = host_end.mailbox(To::Client(client.id()));
    let conversation = Conversation::start(
        AgentId::generate(),
        Box::new(bridge),
        host,
        0,
        None,
        None,
        false,
        flags(),
        None,
        None,
        Default::default(),
    );
    // Draining past the turn's own update means the pump has already published: the publish
    // happens before the send that carries `TurnEnded` onto the bus.
    drain(&client, 6);

    assert_eq!(
        conversation.first_reply().as_deref(),
        Some("Added a fold control to the header."),
        "the opening reply should be the first message, whole and on its own",
    );
}

/// A turn in which only a spawned subagent said anything leaves nothing to name a conversation
/// after — better an unnamed conversation than one named after work it delegated.
#[test]
fn a_turn_of_only_subagent_prose_publishes_no_opening_reply() {
    let (_hub, host_end, client) = bus_pair();
    let (bridge, _) = Scripted::new(vec![subagent_text("I read every file."), turn_ended()]);

    let host = host_end.mailbox(To::Client(client.id()));
    let conversation = Conversation::start(
        AgentId::generate(),
        Box::new(bridge),
        host,
        0,
        None,
        None,
        false,
        flags(),
        None,
        None,
        Default::default(),
    );
    drain(&client, 3);

    assert_eq!(conversation.first_reply(), None);
}

/// One permission request the harness offers a plain allow for.
fn permission(request_id: &str) -> AgentEvent {
    AgentEvent::PermissionRequest {
        request_id: request_id.to_string(),
        tool_call: ToolCallUpdate {
            id: "call-1".to_string(),
            ..ToolCallUpdate::default()
        },
        options: vec![
            agent_manager::io::PermissionOption {
                option_id: "reject".to_string(),
                name: "No".to_string(),
                kind: agent_manager::io::PermissionKind::RejectOnce,
            },
            agent_manager::io::PermissionOption {
                option_id: "allow-once".to_string(),
                name: "Yes".to_string(),
                kind: agent_manager::io::PermissionKind::AllowOnce,
            },
        ],
    }
}

/// With `accept_all` on, the host answers the ask itself and the window never hears of it.
///
/// **Not shown and then auto-answered.** A permission update is drawn as a live prompt on the tool
/// call it authorises and nothing retracts one, so emitting it would leave every surface holding a
/// prompt already decided. The answer is the plain allow the request offered — `AllowOnce`, not
/// the standing `AllowAlways` that would outlive the flag.
#[test]
fn accept_all_answers_the_permission_and_emits_nothing() {
    let (_hub, host_end, client) = bus_pair();
    let id = AgentId::generate();
    let (bridge, sent) = Scripted::new(vec![permission("req-1"), text("carrying on")]);

    let host = host_end.mailbox(To::Client(client.id()));
    let _conversation = Conversation::start(
        id,
        Box::new(bridge),
        host,
        0,
        None,
        None,
        false,
        ConvFlags::new(id, true, false),
        None,
        None,
        Default::default(),
    );
    // Two events in, one update out: the permission is answered here and never sent.
    let messages = drain(&client, 2);
    assert!(
        !messages.iter().any(|message| matches!(
            message,
            Message::ConversationUpdate { update, .. }
                if matches!(**update, ConvUpdate::PermissionRequest { .. })
        )),
        "an accepted permission should never reach the window: {messages:#?}",
    );

    let answered = sent.lock().unwrap().clone();
    assert!(
        answered.iter().any(|input| matches!(
            input,
            AgentInput::AnswerPermission { request_id, outcome, .. }
                if request_id == "req-1"
                    && matches!(outcome, PermissionOutcome::Selected { option_id } if option_id == "allow-once")
        )),
        "the harness should have been told to allow it: {answered:#?}",
    );
}

/// A request offering nothing that allows anything is shown as normal. The flag says which of the
/// offered answers to give, never that one must be invented.
#[test]
fn accept_all_shows_a_request_it_has_no_allowing_answer_for() {
    let (_hub, host_end, client) = bus_pair();
    let id = AgentId::generate();
    let refusals = AgentEvent::PermissionRequest {
        request_id: "req-2".to_string(),
        tool_call: ToolCallUpdate {
            id: "call-1".to_string(),
            ..ToolCallUpdate::default()
        },
        options: vec![agent_manager::io::PermissionOption {
            option_id: "reject".to_string(),
            name: "No".to_string(),
            kind: agent_manager::io::PermissionKind::RejectOnce,
        }],
    };
    let (bridge, _) = Scripted::new(vec![refusals]);

    let host = host_end.mailbox(To::Client(client.id()));
    let _conversation = Conversation::start(
        id,
        Box::new(bridge),
        host,
        0,
        None,
        None,
        false,
        ConvFlags::new(id, true, false),
        None,
        None,
        Default::default(),
    );
    let messages = drain(&client, 1);
    assert!(
        matches!(
            &messages[0],
            Message::ConversationUpdate { update, .. }
                if matches!(**update, ConvUpdate::PermissionRequest { .. })
        ),
        "expected the request to be drawn, got {:#?}",
        messages[0],
    );
}

/// The capture writes one JSON object per update to a file named for the agent, in the folder the
/// process-wide tape dumps into.
#[test]
fn the_capture_writes_the_conversation_to_a_file() {
    let (_hub, host_end, client) = bus_pair();
    let id = AgentId::generate();
    let (bridge, _) = Scripted::new(vec![text("into the file")]);

    let host = host_end.mailbox(To::Client(client.id()));
    let conversation = Conversation::start(
        id,
        Box::new(bridge),
        host,
        0,
        None,
        None,
        false,
        ConvFlags::new(id, false, true),
        None,
        None,
        Default::default(),
    );
    let path = kubiq_host::conversation::ConvFlags::dump_path_for(id);
    assert_eq!(
        conversation.flags().dump_path(),
        Some(path.display().to_string()),
        "the open capture should name the file it is writing",
    );
    drain(&client, 2);
    // Closing the capture drops the sender, which ends the writer thread. Nobody joins that thread,
    // so wait for its first whole line.
    conversation.flags().set_debug_dump(false);

    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut written = String::new();
    while !written.contains('\n') && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(5));
        written = std::fs::read_to_string(&path).expect("the capture file");
    }
    let _ = std::fs::remove_file(&path);
    let line = written.lines().next().expect("one line at least");
    let parsed: serde_json::Value = serde_json::from_str(line).expect("one JSON object per line");
    assert_eq!(parsed["kind"], "ConversationUpdate");
    assert_eq!(parsed["agent"], id.to_string());
}

// ── the registered dialogs (`D175`) ─────────────────────────────────

/// One well-formed question, as `ask_user_question` files it.
fn armed_question() -> kubiq_proto::ask::AskQuestion {
    kubiq_proto::ask::AskQuestion {
        question: "Which way?".to_string(),
        header: "Direction".to_string(),
        options: vec![
            kubiq_proto::ask::AskOption {
                label: "Left".to_string(),
                description: String::new(),
                preview: None,
            },
            kubiq_proto::ask::AskOption {
                label: "Right".to_string(),
                description: String::new(),
                preview: None,
            },
        ],
        multi_select: false,
        fields: Vec::new(),
    }
}

/// The turn boundary is the whole mechanism: what the agent registered mid-turn is raised the
/// instant the turn ends, as the same `AskUser` the parked mode raises, on the host's own voice so
/// the coordinator can address it.
#[test]
fn a_turn_ending_raises_the_dialogs_that_turn_registered() {
    let (_hub, host_end, client) = bus_pair();
    let id = AgentId::generate();
    let armed = Arc::new(kubiq_host::armed::Armed::new());
    let ask_id = armed.arm(id, vec![armed_question()]);
    // A second conversation's registration, which this turn ending must not touch.
    let theirs = armed.arm(AgentId::generate(), vec![armed_question()]);

    let (bridge, _) = Scripted::new(vec![text("hello"), turn_ended()]);
    let mailbox = host_end.mailbox(To::Client(client.id()));
    let _conversation = Conversation::start(
        id,
        Box::new(bridge),
        mailbox,
        0,
        None,
        None,
        false,
        flags(),
        Some(kubiq_host::conversation::AskFire {
            armed: Arc::clone(&armed),
            voice: host_end.voice(),
        }),
        None,
        Default::default(),
    );

    let raised = loop {
        match host_end
            .recv_timeout(PATIENCE)
            .expect("the dialog is raised")
        {
            bus::FromClient::Said {
                message:
                    Message::AskUser {
                        agent_id, ask_id, ..
                    },
                ..
            } => break (agent_id, ask_id),
            _ => continue,
        }
    };
    assert_eq!(raised, (id, ask_id));
    // The other conversation's registration is still armed, and still not raised: a turn boundary
    // belongs to one conversation.
    assert_eq!(armed.len(), 2, "both rows are still held");
    let said = kubiq_proto::ask::AskOutcome::Answered(Vec::new());
    assert!(
        matches!(armed.answer(theirs, &said), Answering::NotOurs),
        "theirs was never raised",
    );
    assert!(
        matches!(armed.answer(ask_id, &said), Answering::Settled(_)),
        "ours was, and it was the whole of its batch",
    );
}

/// A turn that broke drops what it armed rather than putting a dialog on screen over an error:
/// the user is left with the failure, which is the honest reading (`D175`).
#[test]
fn a_failed_turn_drops_the_dialogs_it_registered() {
    let (_hub, host_end, client) = bus_pair();
    let id = AgentId::generate();
    let armed = Arc::new(kubiq_host::armed::Armed::new());
    armed.arm(id, vec![armed_question()]);

    let (bridge, _) = Scripted::new(vec![AgentEvent::TurnEnded {
        stop_reason: LibStop::Failed,
        error: Some("the model gave up".to_string()),
    }]);
    let mailbox = host_end.mailbox(To::Client(client.id()));
    let _conversation = Conversation::start(
        id,
        Box::new(bridge),
        mailbox,
        0,
        None,
        None,
        false,
        flags(),
        Some(kubiq_host::conversation::AskFire {
            armed: Arc::clone(&armed),
            voice: host_end.voice(),
        }),
        None,
        Default::default(),
    );

    // The turn's own update still goes to the window; no question is said on the host's voice.
    drain(&client, 1);
    while let Ok(said) = host_end.recv_timeout(Duration::from_millis(100)) {
        if let bus::FromClient::Said {
            message: Message::AskUser { .. },
            ..
        } = said
        {
            panic!("a failed turn raised a dialog");
        }
    }
    assert!(armed.is_empty(), "and forgets what it armed");
}

// ── figures ─────────────────────────────────────────────────────────

use agent_manager::io::{Origin, ToolContent};
use kubiq_host::figures::{Attempt, Figures, Filed, Registry};
use kubiq_host::settings::Settings;
use kubiq_host::store::memory::MemorySettingsStore;
use kubiq_proto::figure::{Drawn, FigureBlock, FigureId, Format};

/// A figure service over a temporary root, and the agent whose pump the tests run.
struct Drawing {
    figures: Figures,
    agent: AgentId,
    _root: tempfile::TempDir,
}

impl Drawing {
    fn new(host: &HostEnd) -> Self {
        let root = tempfile::tempdir().unwrap();
        Self {
            figures: Figures::new(
                root.path().to_path_buf(),
                Registry::with_defaults(),
                false,
                Arc::new(Settings::open(Box::new(MemorySettingsStore::new()))),
                host.mailbox(To::Everyone),
                host.voice(),
            ),
            agent: AgentId::generate(),
            _root: root,
        }
    }

    /// What a `draw_figure` call files.
    fn draw(&self, replaces: Option<&FigureId>, findings: &[&str]) -> FigureId {
        let mut drawn = Drawn::source_only(Format::Mermaid, "graph TD".to_string());
        drawn.findings = findings.iter().map(|it| it.to_string()).collect();
        let filed = self
            .figures
            .accept(
                &self.agent.to_string(),
                Attempt {
                    // The same title would say that the second figure corrects a held one.
                    title: Some(if findings.is_empty() { "T" } else { "Flawed" }.to_string()),
                    drawn,
                    replaces: replaces.cloned(),
                    project: None,
                },
            )
            .unwrap();
        match filed {
            Filed::Shown { id, .. } | Filed::Held { id, .. } => id,
        }
    }

    /// Run a pump over `bridge` to its end, and answer its updates.
    fn run(&self, host: &HostEnd, client: &Client, bridge: Box<dyn IoBridge>) -> Vec<ConvUpdate> {
        let conversation = Conversation::start(
            self.agent,
            bridge,
            host.mailbox(To::Client(client.id())),
            0,
            None,
            None,
            false,
            flags(),
            None,
            Some(self.figures.feed(self.agent).into()),
            Default::default(),
        );
        let mut updates = Vec::new();
        loop {
            match client.from_host().recv_timeout(PATIENCE).unwrap() {
                Message::ConversationUpdate { seq, update, .. } => {
                    updates.push(*update);
                    assert_eq!(seq, updates.len() as u64, "one unbroken sequence");
                }
                Message::ConversationEnded { .. } => break,
                other => panic!("unexpected {other:?}"),
            }
        }
        conversation.stop(false);
        updates
    }
}

const DRAW: &str = "mcp__kubiq-figure__draw_figure";

fn called(id: &str, title: &str, kind: ToolKind, parent: Option<&str>) -> AgentEvent {
    let mut call = ToolCall::new(id, title);
    call.kind = kind;
    call.origin = Origin {
        parent_tool_use_id: parent.map(str::to_string),
        ..Origin::default()
    };
    AgentEvent::ToolCall { call }
}

fn answered(id: &str, text: &str) -> AgentEvent {
    AgentEvent::ToolCallUpdate {
        update: ToolCallUpdate {
            content: Some(vec![ToolContent::Content {
                content: Content::text(text),
            }]),
            ..ToolCallUpdate::finished(id, ToolStatus::Completed)
        },
    }
}

/// Each figure with its index in the stream.
fn placed(updates: &[ConvUpdate]) -> Vec<(usize, &FigureBlock)> {
    updates
        .iter()
        .enumerate()
        .filter_map(|(at, update)| match update {
            ConvUpdate::Figure(block) => Some((at, &**block)),
            _ => None,
        })
        .collect()
}

/// A result places its figure right after itself, once, with its own call. What quotes the id later
/// moves nothing, and what another tool prints first claims nothing.
#[test]
fn a_figure_follows_the_call_that_drew_it() {
    let (_hub, host, client) = bus_pair();
    let drawing = Drawing::new(&host);
    let id = drawing.draw(None, &[]);
    let stranger = FigureId::generate();
    let (bridge, _) = Scripted::new(vec![
        called("read", "Read log.txt", ToolKind::Read, None),
        answered("read", &format!("an old line: {id}")),
        called("draw", DRAW, ToolKind::Other, None),
        answered(
            "draw",
            &format!("figure {id} drawn, 4 nodes. See {stranger}"),
        ),
        called("task", "Look again", ToolKind::Delegate, None),
        answered("task", &format!("I saw {id}")),
        turn_ended(),
    ]);
    let updates = drawing.run(&host, &client, Box::new(bridge));
    let placed = placed(&updates);
    assert_eq!(placed.len(), 1);
    let (at, block) = placed[0];
    assert_eq!(at, 4);
    assert_eq!(block.figure.id, id);
    assert_eq!(block.tool_call.as_deref(), Some("draw"));
    assert_eq!(block.subagent, None);
}

/// A patch does not say whose call it is, so the pump remembers. Codex states an MCP result only in
/// its raw item, which places a figure too.
#[test]
fn a_subagents_figure_names_the_subagent_and_a_raw_result_is_read() {
    let (_hub, host, client) = bus_pair();
    let drawing = Drawing::new(&host);
    let id = drawing.draw(None, &[]);
    let (bridge, _) = Scripted::new(vec![
        called("draw", DRAW, ToolKind::Other, Some("task")),
        AgentEvent::ToolCallUpdate {
            update: ToolCallUpdate {
                raw_output: Some(serde_json::json!({
                    "arguments": {"replaces": FigureId::generate().as_str()},
                    "result": {"content": [{"type": "text", "text": format!("figure {id} drawn")}]},
                })),
                ..ToolCallUpdate::finished("draw", ToolStatus::Completed)
            },
        },
    ]);
    let updates = drawing.run(&host, &client, Box::new(bridge));
    let placed = placed(&updates);
    assert_eq!(placed.len(), 1);
    assert_eq!(placed[0].1.tool_call.as_deref(), Some("draw"));
    assert_eq!(placed[0].1.subagent.as_ref().unwrap().id, "task");
}

/// A harness that shows no result text still shows its figure, before the turn ends.
#[test]
fn an_unclaimed_figure_goes_to_the_end_of_its_turn() {
    let (_hub, host, client) = bus_pair();
    let drawing = Drawing::new(&host);
    // The feed is what says that this agent has a transcript, and the coordinator takes it before
    // the harness can call.
    let _feed = drawing.figures.feed(drawing.agent);
    let id = drawing.draw(None, &[]);
    let (bridge, _) = Scripted::new(vec![text("done"), turn_ended(), text("more"), turn_ended()]);
    let updates = drawing.run(&host, &client, Box::new(bridge));
    let placed = placed(&updates);
    assert_eq!(placed.len(), 1);
    assert_eq!(placed[0].0, 1);
    assert_eq!(placed[0].1.figure.id, id);
    assert_eq!(placed[0].1.tool_call, None);
    assert!(matches!(updates[2], ConvUpdate::TurnEnded { .. }));
}

/// A held-back figure reaches no window before the end. A new revision is sent again, at the first
/// one's place.
#[test]
fn a_held_figure_waits_for_the_end_and_a_revision_is_sent_again() {
    let (_hub, host, client) = bus_pair();
    let drawing = Drawing::new(&host);
    let _feed = drawing.figures.feed(drawing.agent);
    let held = drawing.draw(None, &["\"A\" overlaps \"B\""]);
    let id = drawing.draw(None, &[]);
    let (bridge, tx) = Cancellable::new();
    let events = [
        called("one", DRAW, ToolKind::Other, None),
        answered(
            "one",
            &format!("figure {held} is not shown yet, {id} drawn"),
        ),
    ];
    for event in events {
        tx.send(Some(event)).unwrap();
    }
    let updates = std::thread::scope(|scope| {
        let later = scope.spawn(|| {
            // After the pump has read the first result.
            std::thread::sleep(Duration::from_millis(300));
            drawing.draw(Some(&id), &[]);
            tx.send(Some(called("two", DRAW, ToolKind::Other, None)))
                .unwrap();
            for _ in 0..2 {
                tx.send(Some(answered("two", &format!("figure {id} drawn"))))
                    .unwrap();
            }
            tx.send(None).unwrap();
        });
        let updates = drawing.run(&host, &client, Box::new(bridge));
        later.join().unwrap();
        updates
    });
    let mut placed = placed(&updates);
    // Nothing replaced the held one, so it comes at the end.
    let last = placed.pop().unwrap().1;
    assert_eq!((&last.figure.id, &last.tool_call), (&held, &None));
    assert_eq!(placed.len(), 2, "one for each revision");
    assert!(placed.iter().all(|(_, block)| block.figure.id == id));
    assert_eq!(placed[0].1.figure.revisions.len(), 1);
    assert_eq!(placed[1].1.figure.revisions.len(), 2);
    assert_eq!(placed[1].1.tool_call.as_deref(), Some("one"));
}

/// A resume replays the history through the same pump, so the figures come back in their places. One
/// that the history does not name comes at its end.
#[test]
fn a_replayed_history_brings_its_figures_back() {
    let (_hub, host, client) = bus_pair();
    let drawing = Drawing::new(&host);
    let named = drawing.draw(None, &[]);
    let unnamed = drawing.draw(None, &[]);
    let (bridge, _) = Scripted::new(vec![
        called("draw", DRAW, ToolKind::Other, None),
        answered("draw", &format!("figure {named} drawn")),
        AgentEvent::SessionStarted {
            session_id: Some("s1".to_string()),
            model: None,
            mode: None,
            tools: Vec::new(),
            agents: Vec::new(),
        },
    ]);
    let updates = drawing.run(&host, &client, Box::new(AcpScripted(bridge)));
    let placed = placed(&updates);
    assert_eq!(placed.len(), 2);
    assert_eq!((placed[0].0, &placed[0].1.figure.id), (2, &named));
    assert_eq!(placed[0].1.tool_call.as_deref(), Some("draw"));
    assert_eq!((placed[1].0, &placed[1].1.figure.id), (3, &unnamed));
    assert_eq!(placed[1].1.tool_call, None);
}
