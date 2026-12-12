//! The Token usage sums: local days, the previous period, the axis and the labels.

use chrono::{NaiveDate, TimeZone, Utc};
use kubiq::state::token_usage::{aggregate_in, axis, compact, mix, show_x_label, x_label};
use kubiq_proto::stats::UsageRow;

fn row(day: u32, hour: u32, project: &str, tin: u64, tout: u64) -> UsageRow {
    let bucket = Utc
        .with_ymd_and_hms(2026, 12, day, hour, 0, 0)
        .unwrap()
        .timestamp();
    UsageRow {
        bucket,
        project: project.into(),
        harness: "claude-code".into(),
        model: "opus".into(),
        tokens_in: tin,
        tokens_out: tout,
        tokens_other: 10,
        msgs_in: 1,
        msgs_out: 1,
        tool_calls: 2,
        ..Default::default()
    }
}

fn now() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 12, 15, 0, 0).unwrap()
}

#[test]
fn sums_today_range_and_previous() {
    let rows = vec![
        row(12, 1, "a", 100, 50), // today: 160
        row(12, 9, "b", 10, 0),   // today: 20
        row(6, 0, "a", 1000, 0),  // day 7 back: inside 7d
        row(5, 23, "a", 500, 0),  // 8 back: previous period for 7d
        row(1, 0, "a", 1, 0),     // 12 back: previous
        row(11, 0, "a", 5, 0),
    ];
    let usage = aggregate_in(&rows, now(), 7);
    assert_eq!(usage.days.len(), 7);
    assert_eq!(usage.today, 180);
    assert_eq!(usage.total, 160 + 20 + 1010 + 15);
    assert_eq!(usage.previous, 510 + 11);
    assert_eq!(usage.days[6].by_project[0], ("a".to_string(), 160));
    assert_eq!(
        usage.days[0].date,
        NaiveDate::from_ymd_opt(2026, 12, 6).unwrap()
    );
    assert_eq!(usage.msgs_in, 4);
    assert_eq!(usage.tool_calls, 8);
    assert_eq!(usage.top[0].total, 160 + 1010 + 15);
}

#[test]
fn future_and_old_rows_are_ignored() {
    let rows = vec![row(13, 0, "a", 99, 0)];
    assert_eq!(aggregate_in(&rows, now(), 7).total, 0);
    // Eleven days back is past both 3-day periods.
    let rows = vec![row(1, 0, "a", 99, 0)];
    let usage = aggregate_in(&rows, now(), 3);
    assert_eq!((usage.total, usage.previous), (0, 0));
}

#[test]
fn deltas_and_mix() {
    let rows = vec![row(12, 1, "a", 600, 300), row(4, 1, "a", 500, 0)];
    let usage = aggregate_in(&rows, now(), 7);
    assert_eq!(usage.total, 910);
    assert_eq!(usage.previous, 510);
    assert_eq!(usage.delta_percent(), Some(78));
    let (i, o, c) = mix(&usage);
    assert_eq!(i + o + c, 100);
    assert_eq!((i, o), (66, 33));
    assert_eq!(aggregate_in(&[], now(), 7).delta_percent(), None);
}

#[test]
fn axis_steps() {
    assert_eq!(axis(0), (1_000, 1_000));
    assert_eq!(axis(3_500), (1_000, 4_000));
    assert_eq!(axis(1_800_000), (500_000, 2_000_000));
    assert_eq!(axis(3_000_000), (1_000_000, 3_000_000));
    assert_eq!(axis(40_000), (10_000, 40_000));
}

#[test]
fn x_labels() {
    let shown = |n| (0..n).filter(|i| show_x_label(*i, n)).collect::<Vec<_>>();
    assert_eq!(shown(7), vec![0, 1, 2, 3, 4, 5, 6]);
    assert_eq!(shown(14), vec![1, 3, 5, 7, 9, 11, 13]);
    assert_eq!(shown(30), vec![4, 9, 14, 19, 24, 29]);
    let date = NaiveDate::from_ymd_opt(2026, 12, 5).unwrap();
    assert_eq!(x_label(date, 0, 7), "Dec 5");
    assert_eq!(x_label(date, 6, 7), "Today");
}

#[test]
fn compact_numbers() {
    assert_eq!(compact(842), "842");
    assert_eq!(compact(58_100), "58.1k");
    assert_eq!(compact(123_400), "123k");
    assert_eq!(compact(1_200_000), "1.2M");
}

#[test]
fn bucket_lands_on_its_local_day() {
    use chrono::FixedOffset;
    // 2026-12-12 03:00 UTC is still 12-11 at UTC-8, and already 08:30 on 12-12 at +05:30.
    let rows = vec![row(12, 3, "a", 100, 0)];
    let west = FixedOffset::west_opt(8 * 3600).unwrap();
    let now_west = west.with_ymd_and_hms(2026, 12, 12, 10, 0, 0).unwrap();
    let usage = aggregate_in(&rows, now_west, 7);
    assert_eq!(usage.today, 0);
    let day = usage.days.iter().find(|d| d.total > 0).unwrap();
    assert_eq!(day.date, NaiveDate::from_ymd_opt(2026, 12, 11).unwrap());

    // 2026-12-11 22:00 UTC is 12-12 03:30 at +05:30, but 12-11 in UTC.
    let rows = vec![row(11, 22, "a", 100, 0)];
    let east = FixedOffset::east_opt(5 * 3600 + 1800).unwrap();
    let now_east = east.with_ymd_and_hms(2026, 12, 12, 10, 0, 0).unwrap();
    let usage = aggregate_in(&rows, now_east, 7);
    assert!(usage.today > 0);
    let day = usage.days.iter().find(|d| d.total > 0).unwrap();
    assert_eq!(day.date, NaiveDate::from_ymd_opt(2026, 12, 12).unwrap());
}
