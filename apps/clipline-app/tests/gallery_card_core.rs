//! Behavioral tests for the card title / time-label formulas in
//! `ui/gallery-card-core.js`. Only fields a Library card actually carries are used:
//! the user's title, the plugin card, plugin preview ticks, and the League
//! player summary.

use boa_engine::{Context, Source};
use std::fs;
use std::path::Path;

fn context() -> Context {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/gallery-card-core.js");
    let source = fs::read_to_string(path).expect("read ui/gallery-card-core.js");
    let mut context = Context::default();
    context
        .eval(Source::from_bytes(&source))
        .expect("gallery-card-core.js evaluates without DOM or Tauri globals");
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

fn title(context: &mut Context, input: &str) -> String {
    eval(
        context,
        &format!("(() => {{ const r = GalleryCardCore.cardTitle({input}); return r.title + '|' + r.source; }})()"),
    )
}

#[test]
fn a_user_title_always_wins() {
    let mut ctx = context();
    assert_eq!(
        title(
            &mut ctx,
            "{ customTitle: ' Clutch on A ', previewTitle: 'Mirage', titleSource: 'summary', fallbackTitle: 'Dec 9 · 9:14 PM' }"
        ),
        "Clutch on A|custom"
    );
}

#[test]
fn counter_strike_replays_lead_with_the_kill_count_before_the_map() {
    let mut ctx = context();
    let ticks = "[{t_s:1,category:'kill'},{t_s:3,category:'kill'},{t_s:6,category:'kill'},{t_s:6.2,category:'spree'},{t_s:9,category:'death'}]";
    assert_eq!(
        title(
            &mut ctx,
            &format!("{{ kind: 'replay', durationS: 30, previewTitle: 'Mirage', titleSource: 'summary', fallbackTitle: 'Dec 9 · 9:14 PM', pluginSummary: {{ ticks: {ticks} }} }}")
        ),
        "3K · Mirage|highlight"
    );
    // A single kill is not a highlight; the map alone carries the title.
    assert_eq!(
        title(
            &mut ctx,
            "{ kind: 'replay', durationS: 30, previewTitle: 'Mirage', titleSource: 'summary', fallbackTitle: 'x', pluginSummary: { ticks: [{t_s:1,category:'kill'}] } }"
        ),
        "Mirage|plugin"
    );
}

#[test]
fn kill_counts_are_not_claimed_for_sessions_or_truncated_tick_strips() {
    let mut ctx = context();
    let many = "Array.from({length: 64}, (_, i) => ({ t_s: i, category: 'kill' }))";
    assert_eq!(
        title(
            &mut ctx,
            &format!("{{ kind: 'replay', durationS: 30, previewTitle: 'Mirage', titleSource: 'summary', pluginSummary: {{ ticks: {many} }} }}")
        ),
        "Mirage|plugin"
    );
    assert_eq!(
        title(
            &mut ctx,
            "{ kind: 'session', durationS: 3600, previewTitle: 'Mirage', titleSource: 'summary', pluginSummary: { ticks: [{t_s:1,category:'kill'},{t_s:2,category:'kill'}] } }"
        ),
        "Mirage|plugin"
    );
}

#[test]
fn league_clips_read_as_champion_and_kda() {
    let mut ctx = context();
    assert_eq!(
        title(
            &mut ctx,
            "{ kind: 'session', previewTitle: '12/9/11 | 6.7 CS/min', titleSource: 'summary', playerSummary: { champion_name: 'Ezreal', kills: 12, deaths: 9, assists: 11 } }"
        ),
        "Ezreal · 12/9/11|champion"
    );
    // Without a champion the summary title survives.
    assert_eq!(
        title(
            &mut ctx,
            "{ kind: 'session', previewTitle: '12/9/11 | 6.7 CS/min', titleSource: 'summary', playerSummary: { kills: 12, deaths: 9, assists: 11 } }"
        ),
        "12/9/11 | 6.7 CS/min|preview"
    );
    assert_eq!(
        eval(&mut ctx, "GalleryCardCore.csPerMin({ creep_score: 201, game_time_s: 1800 })"),
        "6.7 CS/min"
    );
    assert_eq!(eval(&mut ctx, "GalleryCardCore.csPerMin({ creep_score: 5 })"), "");
}

#[test]
fn summary_titles_from_other_games_pass_through() {
    let mut ctx = context();
    assert_eq!(
        title(&mut ctx, "{ kind: 'session', previewTitle: '48 submitted plays', titleSource: 'summary' }"),
        "48 submitted plays|preview"
    );
}

#[test]
fn filename_stems_fall_back_to_a_readable_date_time() {
    let mut ctx = context();
    assert_eq!(
        title(
            &mut ctx,
            "{ kind: 'replay', nameStem: 'replay_20261209_211400', previewTitle: 'replay_20261209_211400', titleSource: 'clip', fallbackTitle: 'Dec 9 · 9:14 PM' }"
        ),
        "Dec 9 · 9:14 PM|date"
    );
    assert_eq!(
        title(&mut ctx, "{ kind: 'replay', previewTitle: '', titleSource: 'clip', fallbackTitle: 'Dec 9 · 9:14 PM' }"),
        "Dec 9 · 9:14 PM|date"
    );
}

const NOW: &str = "const at = (y, mo, d, h, mi) => new Date(y, mo, d, h, mi).getTime();\nconst now = at(2026, 11, 9, 21, 40);\nconst unix = (ms) => ms / 1000;";

#[test]
fn time_labels_read_naturally_and_always_include_the_time() {
    let mut ctx = context();
    eval(&mut ctx, NOW);
    for (when, expected) in [
        ("at(2026, 11, 9, 21, 14)", "Today 9:14 PM"),
        ("at(2026, 11, 9, 0, 5)", "Today 12:05 AM"),
        ("at(2026, 11, 8, 12, 0)", "Yesterday 12:00 PM"),
        ("at(2026, 11, 5, 8, 3)", "Dec 5, 8:03 AM"),
        ("at(2026, 10, 30, 23, 59)", "Nov 30, 11:59 PM"),
        ("at(2025, 11, 31, 10, 30)", "Dec 31, 2025, 10:30 AM"),
    ] {
        assert_eq!(
            eval(&mut ctx, &format!("GalleryCardCore.timeLabel(unix({when}), now)")),
            expected,
            "{when}"
        );
    }
    assert_eq!(eval(&mut ctx, "GalleryCardCore.timeLabel(NaN, now)"), "");
}

#[test]
fn line_two_starts_with_the_time_and_drops_facts_the_title_already_says() {
    let mut ctx = context();
    assert_eq!(
        eval(
            &mut ctx,
            "GalleryCardCore.metaLine({ time: 'Today 9:14 PM', title: '3K · Mirage', parts: ['0:30', '1.8 MB', 'Mirage', 'CT', ''] })"
        ),
        "Today 9:14 PM · 0:30 · 1.8 MB · CT"
    );
    assert_eq!(
        eval(&mut ctx, "GalleryCardCore.metaLine({ time: '', title: 'x', parts: ['0:30', null, ' 1.8 MB '] })"),
        "0:30 · 1.8 MB"
    );
}

#[test]
fn accessible_names_carry_the_facts_a_sighted_user_reads_off_the_card() {
    let mut ctx = context();
    assert_eq!(
        eval(
            &mut ctx,
            "GalleryCardCore.ariaLabel({ title: 'Mirage', kindLabel: 'Replay', duration: '0:30', time: 'Today 9:14 PM', favorite: true })"
        ),
        "Mirage, Replay, 0:30, Today 9:14 PM, favorite"
    );
    assert_eq!(
        eval(&mut ctx, "GalleryCardCore.ariaLabel({ title: 'Run', kindLabel: '', duration: '', time: '', favorite: false })"),
        "Run"
    );
}

#[test]
fn a_date_titled_card_does_not_repeat_the_clock_time_on_line_two() {
    let mut ctx = context();
    eval(&mut ctx, NOW);
    // The fallback title is already "Dec 9 · 4:01 PM", so line 2 keeps only what it adds.
    for (when, expected) in [
        ("at(2026, 11, 9, 16, 1)", "Today"),
        ("at(2026, 11, 8, 23, 50)", "Yesterday"),
        ("at(2026, 11, 5, 8, 3)", ""),
        ("at(2025, 11, 31, 10, 30)", "2025"),
    ] {
        assert_eq!(
            eval(&mut ctx, &format!("GalleryCardCore.leadLabel(unix({when}), 'date', now)")),
            expected,
            "{when}"
        );
    }
    // Every other title keeps the full time, so it still tells clips apart.
    for source in ["custom", "preview", "plugin", "champion", "highlight"] {
        assert_eq!(
            eval(
                &mut ctx,
                &format!("GalleryCardCore.leadLabel(unix(at(2026, 11, 9, 21, 14)), '{source}', now)")
            ),
            "Today 9:14 PM",
            "{source}"
        );
    }
    assert_eq!(
        eval(
            &mut ctx,
            "GalleryCardCore.metaLine({ time: GalleryCardCore.leadLabel(unix(at(2026, 11, 9, 16, 1)), 'date', now), title: 'Dec 9 · 4:01 PM', parts: ['15:00', '1.8 GB'] })"
        ),
        "Today · 15:00 · 1.8 GB"
    );
    assert_eq!(
        eval(
            &mut ctx,
            "GalleryCardCore.metaLine({ time: GalleryCardCore.leadLabel(unix(at(2026, 11, 5, 8, 3)), 'date', now), title: 'Dec 5 · 8:03 AM', parts: ['15:00', '1.8 GB'] })"
        ),
        "15:00 · 1.8 GB"
    );
}

#[test]
fn line_two_keeps_a_facet_that_only_appears_inside_another_word_of_the_title() {
    let mut ctx = context();
    for (title, facet) in [
        ("Dust II", "T"),
        ("Train", "T"),
        ("Clutch", "T"),
        ("Victory", "CT"),
        ("3K · Mirage", "CT"),
    ] {
        assert_eq!(
            eval(
                &mut ctx,
                &format!("GalleryCardCore.metaLine({{ time: '', title: '{title}', parts: ['0:30', '{facet}'] }})")
            ),
            format!("0:30 · {facet}"),
            "{title} must not hide the {facet} facet"
        );
    }
    // A real repeat is still dropped, whole-word and case-insensitively.
    assert_eq!(
        eval(&mut ctx, "GalleryCardCore.metaLine({ time: '', title: 'Dust II · T', parts: ['0:30', 't', 'Dust II'] })"),
        "0:30"
    );
}

#[test]
fn a_clip_stamped_after_today_is_labelled_by_its_own_date_not_today() {
    let mut ctx = context();
    eval(&mut ctx, NOW);
    assert_eq!(
        eval(&mut ctx, "GalleryCardCore.timeLabel(unix(at(2026, 11, 10, 8, 3)), now)"),
        "Dec 10, 8:03 AM"
    );
    assert_eq!(eval(&mut ctx, "GalleryCardCore.dayLabel(unix(at(2026, 11, 10, 8, 3)), now)"), "");
    assert_eq!(eval(&mut ctx, "GalleryCardCore.dayLabel(unix(at(2027, 0, 2, 8, 3)), now)"), "2027");
    // Later today (clock skew within the day) is still Today.
    assert_eq!(eval(&mut ctx, "GalleryCardCore.dayLabel(unix(at(2026, 11, 9, 23, 59)), now)"), "Today");
}
