//! The Control screen's Overview: how a conversation reads as a row state, how rows are ordered
//! and filtered, and how times and token counts are printed. Pure helpers, so no frame is needed.

use kubiq::state::conversation::{Conversation, Run};
use kubiq::state::stats::{
    AgentFilter, AgentState, elapsed, matches_query, relative_time, short_tokens,
};
use kubiq_proto::conversation::StopReason;
use kubiq_proto::work::AgentId;

fn conversation() -> Conversation {
    Conversation::new(AgentId::generate(), "Claude Code".into(), String::new())
}

#[test]
fn a_conversation_reads_as_the_state_its_row_draws() {
    let mut c = conversation();
    assert_eq!(AgentState::of(&c), Some(AgentState::Starting));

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

    // Unloaded: it started once and has no harness now.
    let mut unloaded = conversation();
    unloaded.started_at = Some(1);
    assert_eq!(AgentState::of(&unloaded), None);
}

#[test]
fn rows_order_what_needs_the_user_first() {
    let mut states = vec![
        AgentState::Idle,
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
