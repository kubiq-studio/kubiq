//! The Control screen's Overview: how a conversation reads as a row state, how rows are ordered
//! and filtered, and how times and token counts are printed. Pure helpers, so no frame is needed.

use kubiq::state::ask::AskRecord;
use kubiq::state::conversation::{ConvBlock, Conversation, Run};
use kubiq::state::stats::{
    AgentFilter, AgentState, RetryPlan, StopPlan, elapsed, matches_query, relative_time,
    short_tokens,
};
use kubiq_proto::conversation::{
    ConvUpdate, StopReason, ToolCallPatch, ToolCallRecord, ToolKind, ToolStatus,
};
use kubiq_proto::ids::AskId;
use kubiq_proto::work::AgentId;

fn conversation() -> Conversation {
    Conversation::new(AgentId::generate(), "Claude Code".into(), String::new())
}

#[test]
fn a_conversation_reads_as_the_state_its_row_draws() {
    let mut c = conversation();
    // A new agent with no first prompt waits for one.
    assert_eq!(AgentState::of(&c), Some(AgentState::Idle));

    c.launched = true;
    c.started_at = Some(1);
    assert_eq!(AgentState::of(&c), Some(AgentState::Idle));

    c.run = Run::Working;
    assert_eq!(AgentState::of(&c), Some(AgentState::Running));

    c.run = Run::Idle;
    c.stop_reason = Some(StopReason::Failed);
    assert_eq!(AgentState::of(&c), Some(AgentState::Error));

    c.run = Run::Ended;
    assert_eq!(AgentState::of(&c), Some(AgentState::Error));

    // Stopped or ended cleanly: no harness behind it, so Control does not list it.
    c.stop_reason = Some(StopReason::Cancelled);
    assert_eq!(AgentState::of(&c), None);

    // A question can open after the turn ended.
    let mut asking = conversation();
    asking.file_ask(AskRecord::new(AskId::generate(), vec![], 0, None, 0, 0));
    assert_eq!(AgentState::of(&asking), Some(AgentState::Asking));
    assert!(AgentState::Asking.needs());

    // Unloaded: it started once and has no harness now.
    let mut unloaded = conversation();
    unloaded.started_at = Some(1);
    assert_eq!(AgentState::of(&unloaded), None);
}

#[test]
fn rows_order_what_needs_the_user_first() {
    let mut states = vec![
        AgentState::Idle,
        AgentState::Delegating,
        AgentState::Running,
        AgentState::Starting,
        AgentState::Error,
        AgentState::Waiting,
    ];
    states.sort();
    assert_eq!(
        states,
        vec![
            AgentState::Waiting,
            AgentState::Error,
            AgentState::Starting,
            AgentState::Running,
            AgentState::Delegating,
            AgentState::Idle,
        ]
    );
}

#[test]
fn the_filter_and_the_census_agree() {
    for state in [
        AgentState::Waiting,
        AgentState::Error,
        AgentState::Starting,
        AgentState::Running,
        AgentState::Delegating,
        AgentState::Idle,
    ] {
        assert!(state.passes(AgentFilter::All));
        assert_eq!(state.passes(AgentFilter::NeedsYou), state.needs());
        assert_eq!(state.passes(AgentFilter::Working), state.working());
        // Every state is in exactly one of the three narrower filters.
        let buckets = [
            AgentFilter::NeedsYou,
            AgentFilter::Working,
            AgentFilter::Idle,
        ]
        .iter()
        .filter(|filter| state.passes(**filter))
        .count();
        assert_eq!(buckets, 1, "{state:?}");
    }
}

#[test]
fn search_matches_name_and_task_ignoring_case() {
    assert!(matches_query("", "Fixer", None));
    assert!(matches_query("FIX", "Fixer", None));
    assert!(matches_query("cargo", "Fixer", Some("Run `cargo test`")));
    assert!(!matches_query("docs", "Fixer", Some("Run `cargo test`")));
}

#[test]
fn times_and_tokens_print_short() {
    assert_eq!(relative_time(600_000, 590_000), "now");
    assert_eq!(relative_time(600_000, 60_000), "9m");
    assert_eq!(relative_time(3_900_000, 0), "1h 5m");
    assert_eq!(elapsed(45_000), "45s");
    assert_eq!(elapsed(18 * 60_000), "18m");
    assert_eq!(elapsed(7_500_000), "2h 5m");
    assert_eq!(short_tokens(950), "950");
    assert_eq!(short_tokens(58_100), "58.1k");
    assert_eq!(short_tokens(1_200_000), "1.2M");
}

#[test]
fn a_new_agent_starts_only_once_its_first_prompt_goes() {
    let mut c = conversation();
    assert_eq!(AgentState::of(&c), Some(AgentState::Idle));
    assert!(!AgentState::of(&c).unwrap().working());

    // The first prompt went to the host, which launches the harness for it.
    c.expect_turn();
    assert_eq!(AgentState::of(&c), Some(AgentState::Starting));

    // A queued first prompt counts the same.
    let mut queued = conversation();
    queued.enqueue("hello".into());
    assert_eq!(AgentState::of(&queued), Some(AgentState::Starting));
}

#[test]
fn an_unloaded_conversation_is_not_listed_even_after_a_failure() {
    let mut c = conversation();
    c.started_at = Some(1);
    c.error = Some("boom".into());
    c.stop_reason = Some(StopReason::Failed);
    assert_eq!(AgentState::of(&c), None);
    assert_eq!(StopPlan::of(&c, false), StopPlan::Gone);
}

#[test]
fn stop_takes_each_kind_of_agent_off_the_list() {
    // Never launched and holds nothing: the host removes the recipe.
    let fresh = conversation();
    assert_eq!(StopPlan::of(&fresh, false), StopPlan::End);
    // A kept conversation is never ended, because that deletes its run directory.
    assert_eq!(StopPlan::of(&fresh, true), StopPlan::Keep);

    // Launching for its first prompt: the host holds a process to kill.
    let mut launching = conversation();
    launching.expect_turn();
    assert_eq!(StopPlan::of(&launching, false), StopPlan::Abort);

    let mut running = conversation();
    running.launched = true;
    running.started_at = Some(1);
    assert_eq!(StopPlan::of(&running, false), StopPlan::Abort);

    // Ended with a failure: no process, so the window lets it go.
    let mut ended = running.clone();
    ended.run = Run::Ended;
    ended.stop_reason = Some(StopReason::Failed);
    assert_eq!(StopPlan::of(&ended, false), StopPlan::Dismiss);
    ended.stop_reason = Some(StopReason::Cancelled);
    assert_eq!(AgentState::of(&ended), None);
}

#[test]
fn retry_runs_again_only_what_failed() {
    let mut c = conversation();
    c.launched = true;
    c.started_at = Some(1);
    c.error = Some("boom".into());

    // A prompt with no reply after it is a failed turn: send it again.
    c.blocks.push(ConvBlock::User {
        text: "fix it".into(),
        attached: Vec::new(),
        at: None,
    });
    assert_eq!(RetryPlan::of(&c), RetryPlan::Resend("fix it".into()));

    // The agent answered, so the error came from another act: only clear it.
    c.blocks.push(ConvBlock::Agent {
        body: "done".into(),
        subagent: None,
        at: None,
    });
    assert_eq!(RetryPlan::of(&c), RetryPlan::ClearError);

    // No harness: start it again.
    c.run = Run::Ended;
    assert_eq!(RetryPlan::of(&c), RetryPlan::Resume);
}

/// A `Delegate` call the parent made, as the wire states a spawn.
fn spawn(c: &mut Conversation, seq: u64, id: &str) {
    c.apply(
        seq,
        ConvUpdate::ToolCall(ToolCallRecord {
            id: id.into(),
            title: format!("Agent {id}"),
            kind: ToolKind::Delegate,
            status: ToolStatus::InProgress,
            content: Vec::new(),
            locations: Vec::new(),
            subagent: None,
        }),
    );
}

fn end_turn(c: &mut Conversation, seq: u64, stop_reason: StopReason) {
    c.apply(
        seq,
        ConvUpdate::TurnEnded {
            stop_reason,
            error: None,
        },
    );
}

#[test]
fn an_agent_that_waits_for_its_subagents_counts_as_working() {
    let mut c = conversation();
    c.launched = true;
    c.started_at = Some(1);
    spawn(&mut c, 1, "a");
    spawn(&mut c, 2, "b");
    assert_eq!(AgentState::of(&c), Some(AgentState::Running));

    // The parent's turn is over and both subagents still run, though neither has spoken.
    end_turn(&mut c, 3, StopReason::EndTurn);
    assert_eq!(c.run, Run::Idle);
    assert_eq!(AgentState::of(&c), Some(AgentState::Delegating));
    assert!(AgentState::Delegating.working());
    let names: Vec<String> = c.working_subagents().into_iter().map(|t| t.name).collect();
    assert_eq!(names, ["Agent a", "Agent b"]);

    // One ends: the other keeps the agent working. Both end: idle.
    for (seq, id, state) in [(4, "a", AgentState::Delegating), (5, "b", AgentState::Idle)] {
        c.apply(
            seq,
            ConvUpdate::ToolCallUpdate(ToolCallPatch {
                id: id.into(),
                status: Some(ToolStatus::Completed),
                ..Default::default()
            }),
        );
        assert_eq!(AgentState::of(&c), Some(state));
    }
}

#[test]
fn a_cancelled_turn_leaves_no_working_subagent() {
    let mut c = conversation();
    c.launched = true;
    c.started_at = Some(1);
    spawn(&mut c, 1, "a");
    end_turn(&mut c, 2, StopReason::Cancelled);
    assert!(c.working_subagents().is_empty());
    assert_eq!(AgentState::of(&c), Some(AgentState::Idle));
}
