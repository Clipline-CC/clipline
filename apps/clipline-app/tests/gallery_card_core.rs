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

/// Realistic legacy League library: a full session and a trim cut from it. The
/// trim sidecar carries the whole-match `player_summary` and no title (titles are
/// only ever written when the user types one). Runs the real chain a card uses:
/// `PlayerCore.resolveGalleryCard` -> `GalleryCardCore.cardTitle` -> `metaLine`.
fn league_card_context() -> Context {
    let mut context = Context::default();
    for name in ["presentation-core.js", "player-core.js", "gallery-card-core.js"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui").join(name);
        let source = fs::read_to_string(path).unwrap_or_else(|error| panic!("read {name}: {error}"));
        context
            .eval(Source::from_bytes(&source))
            .unwrap_or_else(|error| panic!("{name} evaluates without DOM or Tauri globals: {error}"));
    }
    eval(
        &mut context,
        r#"
        var presentation = { gallery: {
            summary: "player_summary_kda",
            full_session_title: "summary",
            card: { title: "summary_for_full_session", title_format: {
                type: "player_summary_stats", separator: " | ",
                stats: [{ type: "kda" }, { type: "cs_per_min", label: "CS/min" }] } } } };
        var summary = { champion_name: "Ezreal", kills: 12, deaths: 9, assists: 11, creep_score: 190, game_time_s: 1691 };
        // Dec 1, 2026 1:27 AM local; "now" is Dec 9, so line 2 shows a dated label.
        var stamp = Math.floor(new Date(2026, 11, 1, 1, 27).getTime() / 1000);
        var now = new Date(2026, 11, 9, 12, 0).getTime();
        var fallbackFor = (clip) => {
            const d = new Date(clip.modified_unix * 1000);
            return PresentationCore.formatClipTitle(d.getMonth(), d.getDate(), d.getHours(), d.getMinutes());
        };
        // One card's title + line 2, resolved the way library-cards.js does.
        var card = (clip, extra = {}) => {
            const kind = PlayerCore.clipKind(clip);
            const fallback = fallbackFor(clip);
            const preview = PlayerCore.resolveGalleryCard(clip, kind, fallback, presentation);
            const info = GalleryCardCore.cardTitle({
                customTitle: clip.title,
                nameStem: PresentationCore.clipNameStem(clip.name),
                previewTitle: preview.title,
                titleSource: preview.titleSource,
                fallbackTitle: fallback,
                kind,
                playerSummary: clip.markers && clip.markers.player_summary,
            });
            const parts = ["0:22"];
            if (info.source === "champion") parts.push(GalleryCardCore.csPerMin(clip.markers.player_summary));
            return {
                title: info.title,
                source: info.source,
                line2: GalleryCardCore.metaLine({
                    time: GalleryCardCore.leadLabel(clip.modified_unix, info.source, now),
                    title: info.title,
                    parts,
                }),
                line3: preview.summary && info.source !== "champion" && info.source !== "custom" ? preview.summary : "",
            };
        };
        var sessionClip = { name: "session_1796103879.mp4", title: null, kind: "session", modified_unix: stamp, markers: { player_summary: summary } };
        var trimClip = { name: "session_1796103879_trim_330007_352010.mp4", title: null, kind: "trim", modified_unix: stamp, markers: { player_summary: summary } };
        var replayTrim = { name: "clip_1794469421_trim_019000_030000.mp4", title: null, kind: "trim", modified_unix: stamp, markers: { player_summary: summary } };
        "ok"
        "#,
    );
    context
}

#[test]
fn a_league_trim_reads_like_its_source_session_without_repeating_the_time() {
    let mut ctx = league_card_context();
    let session = eval(&mut ctx, "JSON.stringify(card(sessionClip))");
    let trim = eval(&mut ctx, "JSON.stringify(card(trimClip))");
    assert_eq!(
        session,
        r#"{"title":"Ezreal · 12/9/11","source":"champion","line2":"Dec 1, 1:27 AM · 0:22 · 6.7 CS/min","line3":""}"#
    );
    // Same title and same single summary, no third line, and no date stamp.
    assert_eq!(trim, session);
}

#[test]
fn a_league_trim_of_a_replay_keeps_its_date_title_and_drops_the_repeated_time() {
    let mut ctx = league_card_context();
    assert_eq!(
        eval(&mut ctx, "JSON.stringify(card(replayTrim))"),
        // Title is the date; line 2 must not say "Dec 1, 1:27 AM" again.
        r#"{"title":"Dec 1 · 1:27 AM","source":"date","line2":"0:22","line3":"Ezreal | 12/9/11"}"#
    );
}

#[test]
fn a_renamed_league_trim_keeps_the_users_title() {
    let mut ctx = league_card_context();
    assert_eq!(
        eval(&mut ctx, "JSON.stringify(card({ ...trimClip, title: 'Pentakill' }))"),
        r#"{"title":"Pentakill","source":"custom","line2":"Dec 1, 1:27 AM · 0:22","line3":""}"#
    );
}

#[test]
fn a_clip_whose_resolved_title_is_the_date_fallback_counts_as_date_titled() {
    let mut ctx = context();
    // A trim's resolved preview title is the date fallback, not its file stem.
    assert_eq!(
        title(
            &mut ctx,
            "{ kind: 'trim', nameStem: 'session_1_trim_1_2', previewTitle: 'Dec 1 · 1:27 AM', titleSource: 'clip', fallbackTitle: 'Dec 1 · 1:27 AM' }"
        ),
        "Dec 1 · 1:27 AM|date"
    );
}
