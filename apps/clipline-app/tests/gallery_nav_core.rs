//! Behavioral tests for the DOM-free gallery grid keyboard navigation math in
//! `ui/gallery-nav-core.js`. Card geometry is passed in as plain rectangles so the
//! arrow-key rules (including section breaks with partial rows) run in Boa.

use boa_engine::{Context, Source};
use std::fs;
use std::path::Path;

fn context() -> Context {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/gallery-nav-core.js");
    let source = fs::read_to_string(path).expect("read ui/gallery-nav-core.js");
    let mut context = Context::default();
    context
        .eval(Source::from_bytes(&source))
        .expect("gallery-nav-core.js evaluates without DOM or Tauri globals");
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

/// Two sections: a full row of 3 + a partial row of 1 (indexes 0-3), then a
/// section break and a row of 3 (indexes 4-6). 228px cards on a 244px pitch.
const GRID: &str = r#"
const card = (col, top) => ({ left: 22 + col * 244, top, width: 228, height: 200 });
const rects = [
  card(0, 40), card(1, 40), card(2, 40),
  card(0, 260),
  card(0, 520), card(1, 520), card(2, 520),
];
"#;

fn grid_context() -> Context {
    let mut context = context();
    eval(&mut context, GRID);
    context
}

#[test]
fn left_and_right_walk_the_cards_in_reading_order_and_clamp_at_the_ends() {
    let mut ctx = grid_context();
    assert_eq!(eval(&mut ctx, "GalleryNavCore.move(rects, 1, 'ArrowRight')"), "2");
    // Right at the end of a row wraps to the first card of the next row.
    assert_eq!(eval(&mut ctx, "GalleryNavCore.move(rects, 2, 'ArrowRight')"), "3");
    assert_eq!(eval(&mut ctx, "GalleryNavCore.move(rects, 3, 'ArrowLeft')"), "2");
    assert_eq!(eval(&mut ctx, "GalleryNavCore.move(rects, 0, 'ArrowLeft')"), "0");
    assert_eq!(eval(&mut ctx, "GalleryNavCore.move(rects, 6, 'ArrowRight')"), "6");
}

#[test]
fn up_and_down_keep_the_nearest_column_across_partial_rows_and_sections() {
    let mut ctx = grid_context();
    // Column 2 down into a one-card row lands on that card (the only choice).
    assert_eq!(eval(&mut ctx, "GalleryNavCore.move(rects, 2, 'ArrowDown')"), "3");
    // And the section below returns to column 0 of its first row.
    assert_eq!(eval(&mut ctx, "GalleryNavCore.move(rects, 3, 'ArrowDown')"), "4");
    // Full row to full row preserves the column.
    assert_eq!(eval(&mut ctx, "GalleryNavCore.move(rects, 5, 'ArrowUp')"), "3");
    assert_eq!(eval(&mut ctx, "GalleryNavCore.move(rects, 1, 'ArrowDown')"), "3");
    assert_eq!(eval(&mut ctx, "GalleryNavCore.move(rects, 6, 'ArrowUp')"), "3");
    // Edges stay put rather than wrapping.
    assert_eq!(eval(&mut ctx, "GalleryNavCore.move(rects, 1, 'ArrowUp')"), "1");
    assert_eq!(eval(&mut ctx, "GalleryNavCore.move(rects, 5, 'ArrowDown')"), "5");
}

#[test]
fn up_and_down_pick_the_closest_card_when_columns_differ() {
    let mut ctx = context();
    eval(
        &mut ctx,
        r#"
        const wide = [
          { left: 0, top: 0, width: 100, height: 80 }, { left: 110, top: 0, width: 100, height: 80 },
          { left: 220, top: 0, width: 100, height: 80 }, { left: 330, top: 0, width: 100, height: 80 },
          { left: 0, top: 100, width: 100, height: 80 }, { left: 110, top: 100, width: 100, height: 80 },
        ];
        "#,
    );
    assert_eq!(eval(&mut ctx, "GalleryNavCore.move(wide, 3, 'ArrowDown')"), "5");
    assert_eq!(eval(&mut ctx, "GalleryNavCore.move(wide, 2, 'ArrowDown')"), "5");
    assert_eq!(eval(&mut ctx, "GalleryNavCore.move(wide, 4, 'ArrowUp')"), "0");
}

#[test]
fn home_and_end_use_the_row_and_ctrl_uses_the_whole_grid() {
    let mut ctx = grid_context();
    assert_eq!(eval(&mut ctx, "GalleryNavCore.move(rects, 5, 'Home')"), "4");
    assert_eq!(eval(&mut ctx, "GalleryNavCore.move(rects, 4, 'End')"), "6");
    assert_eq!(eval(&mut ctx, "GalleryNavCore.move(rects, 5, 'Home', { ctrl: true })"), "0");
    assert_eq!(eval(&mut ctx, "GalleryNavCore.move(rects, 1, 'End', { ctrl: true })"), "6");
}

#[test]
fn column_count_is_the_width_of_the_first_row() {
    let mut ctx = grid_context();
    assert_eq!(eval(&mut ctx, "GalleryNavCore.columnCount(rects)"), "3");
    assert_eq!(eval(&mut ctx, "GalleryNavCore.columnCount([])"), "0");
    assert_eq!(eval(&mut ctx, "GalleryNavCore.columnCount([rects[3]])"), "1");
}

#[test]
fn unknown_keys_empty_grids_and_bad_indexes_do_not_move_focus() {
    let mut ctx = grid_context();
    assert_eq!(eval(&mut ctx, "GalleryNavCore.move(rects, 2, 'a')"), "2");
    assert_eq!(eval(&mut ctx, "GalleryNavCore.move([], 0, 'ArrowDown')"), "-1");
    assert_eq!(eval(&mut ctx, "GalleryNavCore.move(rects, -4, 'ArrowRight')"), "1");
    assert_eq!(eval(&mut ctx, "GalleryNavCore.move(rects, 99, 'ArrowLeft')"), "5");
    assert_eq!(eval(&mut ctx, "GalleryNavCore.isNavigationKey('ArrowUp')"), "true");
    assert_eq!(eval(&mut ctx, "GalleryNavCore.isNavigationKey('Tab')"), "false");
}

#[test]
fn rows_tolerate_subpixel_layout_jitter() {
    let mut ctx = context();
    eval(
        &mut ctx,
        r#"
        const jitter = [
          { left: 0, top: 40.0, width: 100, height: 80 }, { left: 110, top: 40.4, width: 100, height: 80 },
          { left: 0, top: 200.2, width: 100, height: 80 }, { left: 110, top: 200.0, width: 100, height: 80 },
        ];
        "#,
    );
    assert_eq!(eval(&mut ctx, "GalleryNavCore.columnCount(jitter)"), "2");
    assert_eq!(eval(&mut ctx, "GalleryNavCore.move(jitter, 1, 'ArrowDown')"), "3");
}

#[test]
fn focus_fallback_order_walks_outward_from_the_deleted_card() {
    let mut ctx = context();
    assert_eq!(eval(&mut ctx, "GalleryNavCore.nearestOrder(5, 2).join(',')"), "2,3,1,4,0");
    assert_eq!(eval(&mut ctx, "GalleryNavCore.nearestOrder(4, 0).join(',')"), "0,1,2,3");
    assert_eq!(eval(&mut ctx, "GalleryNavCore.nearestOrder(4, 3).join(',')"), "3,2,1,0");
    assert_eq!(eval(&mut ctx, "GalleryNavCore.nearestOrder(3, 99).join(',')"), "2,1,0");
    assert_eq!(eval(&mut ctx, "GalleryNavCore.nearestOrder(0, 0).length"), "0");
}
