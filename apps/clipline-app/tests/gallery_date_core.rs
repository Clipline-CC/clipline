//! Behavioral tests for the Library's relative-date section buckets in
//! `ui/gallery-date-core.js`. "Now" is Wednesday 2026-12-09, so the calendar
//! week (Monday start) is Dec 7-13 and last week is Nov 30 - Dec 6.

use boa_engine::{Context, Source};
use std::fs;
use std::path::Path;

fn context() -> Context {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/gallery-date-core.js");
    let source = fs::read_to_string(path).expect("read ui/gallery-date-core.js");
    let mut context = Context::default();
    context
        .eval(Source::from_bytes(&source))
        .expect("gallery-date-core.js evaluates without DOM or Tauri globals");
    eval(
        &mut context,
        r#"
        const at = (y, mo, d, h = 12) => new Date(y, mo, d, h, 0).getTime();
        const now = at(2026, 11, 9, 21);
        const clip = (name, ms) => ({ name, modified_unix: ms / 1000 });
        const summary = (clips) => GalleryDateCore.buckets(clips, now)
          .map((b) => b.label + ':' + b.clips.map((c) => c.name).join(',')).join(' | ');
        "#,
    );
    context
}

fn eval(context: &mut Context, expression: &str) -> String {
    context
        .eval(Source::from_bytes(expression))
        .unwrap_or_else(|error| panic!("eval `{expression}`: {error}"))
        .to_string(context)
        .expect("stringify result")
        .to_std_string_escaped()
}

#[test]
fn recent_clips_split_into_today_yesterday_this_week_and_last_week() {
    let mut ctx = context();
    assert_eq!(
        eval(
            &mut ctx,
            "summary([clip('a', at(2026,11,9,20)), clip('b', at(2026,11,9,1)), clip('c', at(2026,11,8,23)), clip('d', at(2026,11,7,9)), clip('e', at(2026,11,4)), clip('f', at(2026,10,29))])"
        ),
        "Today:a,b | Yesterday:c | This week:d | Last week:e | November 2026:f"
    );
}

#[test]
fn a_hundred_old_clips_spread_across_months_instead_of_one_earlier_pile() {
    let mut ctx = context();
    assert_eq!(
        eval(
            &mut ctx,
            "summary([clip('n1', at(2026,10,20)), clip('n2', at(2026,10,2)), clip('o1', at(2026,9,31)), clip('j1', at(2026,0,3))])"
        ),
        "November 2026:n1,n2 | October 2026:o1 | January 2026:j1"
    );
}

#[test]
fn clips_a_year_or_more_old_group_by_year() {
    let mut ctx = context();
    assert_eq!(
        eval(
            &mut ctx,
            "summary([clip('a', at(2025,11,20)), clip('b', at(2025,2,1)), clip('c', at(2024,5,5)), clip('d', at(2019,0,1))])"
        ),
        "2025:a,b | 2024:c | 2019:d"
    );
}

#[test]
fn bucket_order_is_recency_even_when_the_incoming_sort_is_oldest_first() {
    let mut ctx = context();
    assert_eq!(
        eval(
            &mut ctx,
            "summary([clip('old', at(2025,3,1)), clip('mid', at(2026,10,5)), clip('new', at(2026,11,9,8))])"
        ),
        "Today:new | November 2026:mid | 2025:old"
    );
}

#[test]
fn incoming_order_inside_a_bucket_is_preserved() {
    let mut ctx = context();
    assert_eq!(
        eval(&mut ctx, "summary([clip('big', at(2026,11,9,1)), clip('small', at(2026,11,9,20))])"),
        "Today:big,small"
    );
}

#[test]
fn on_a_monday_this_week_is_just_today_and_last_week_starts_before_yesterday() {
    let mut ctx = context();
    eval(&mut ctx, "const monday = at(2026, 11, 7, 10);");
    assert_eq!(
        eval(
            &mut ctx,
            "GalleryDateCore.buckets([clip('t', at(2026,11,7,9)), clip('y', at(2026,11,6,9)), clip('l', at(2026,11,2,9))], monday).map((b) => b.label).join('|')"
        ),
        "Today|Yesterday|Last week"
    );
}

#[test]
fn missing_timestamps_land_in_an_earlier_bucket_last_and_empty_input_is_empty() {
    let mut ctx = context();
    assert_eq!(
        eval(&mut ctx, "summary([clip('x', NaN), clip('a', at(2026,11,9,3))])"),
        "Today:a | Earlier:x"
    );
    assert_eq!(eval(&mut ctx, "summary([])"), "");
}

#[test]
fn relative_buckets_keep_a_strict_order_when_the_incoming_sort_is_oldest_first() {
    let mut ctx = context();
    assert_eq!(
        eval(
            &mut ctx,
            "summary([clip('lw', at(2026,11,2)), clip('tw', at(2026,11,7)), clip('y', at(2026,11,8)), clip('t', at(2026,11,9,8))])"
        ),
        "Today:t | Yesterday:y | This week:tw | Last week:lw"
    );
    assert_eq!(
        eval(
            &mut ctx,
            "summary([clip('lw', at(2026,11,2)), clip('tw', at(2026,11,7)), clip('y', at(2026,11,8)), clip('t', at(2026,11,9,8)), clip('m', at(2026,10,5)), clip('x', NaN)])"
        ),
        "Today:t | Yesterday:y | This week:tw | Last week:lw | November 2026:m | Earlier:x"
    );
}

#[test]
fn null_zero_and_blank_timestamps_are_earlier_not_1970() {
    let mut ctx = context();
    assert_eq!(
        eval(
            &mut ctx,
            "GalleryDateCore.buckets([{ name: 'n', modified_unix: null }, { name: 'z', modified_unix: 0 }, { name: 'e', modified_unix: '' }, { name: 'u' }], now).map((b) => b.label + ':' + b.clips.length).join('|')"
        ),
        "Earlier:4"
    );
}
