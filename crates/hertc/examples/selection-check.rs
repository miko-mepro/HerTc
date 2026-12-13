//! 验证 W1 选区底座：几何换算、词边界、文本抽取、motion 与搜索。
//!
//! 文本断言用真实字节流喂 `PaneVt` 后从 `rows_range` 取行，覆盖折行拼接、
//! logical line 分隔、行尾空白、行内空格、双宽字符与两种选区模式。

use hertc::render::vt::{PaneVt, Scrollback};
use hertc::selection::geom::{absolute_row, viewport_row};
use hertc::selection::motion;
use hertc::selection::search::{self, Direction, SearchMatch};
use hertc::selection::text::selection_text;
use hertc::selection::word::word_at;
use hertc::selection::{Motion, Point, Selection};
use hc_vt::ScreenTextRow;

fn check(failures: &mut u32, name: &str, ok: bool) {
    println!("{} {name}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *failures += 1;
    }
}

fn check_eq<T: std::fmt::Debug, U: std::fmt::Debug + PartialEq<T>>(
    failures: &mut u32,
    name: &str,
    actual: T,
    expected: U,
) {
    let ok = expected == actual;
    if ok {
        println!("PASS {name}");
    } else {
        println!("FAIL {name}: actual={actual:?} expected={expected:?}");
        *failures += 1;
    }
}

fn pane(cols: u16, rows: u16, bytes: &[u8]) -> PaneVt {
    let mut vt = PaneVt::new(cols, rows, 10_000_000);
    vt.feed(bytes);
    vt
}

fn all_rows(vt: &PaneVt) -> Vec<ScreenTextRow> {
    let total = vt.total_rows().expect("total rows");
    vt.rows_range(0, total).expect("rows range")
}

fn point(row: usize, col: u16) -> Point {
    Point::new(row, col)
}

fn character(anchor: Point, head: Point) -> Selection {
    let mut selection = Selection::character("p1", anchor);
    selection.extend(head);
    selection
}

fn linewise(anchor: Point, head: Point) -> Selection {
    let mut selection = Selection::linewise("p1", anchor);
    selection.extend(head);
    selection
}

fn text(vt: &PaneVt, selection: &Selection) -> String {
    selection_text(&all_rows(vt), 0, selection)
}

fn motion_target(vt: &PaneVt, cursor: Point, motion: Motion, width: u16) -> Point {
    motion::target(&all_rows(vt), 0, cursor, motion, width)
}

fn check_selection_text(failures: &mut u32) {
    let long: String = ('0'..='9')
        .chain('a'..='z')
        .chain('A'..='J')
        .collect();
    let vt = pane(40, 10, long.as_bytes());
    check_eq(
        failures,
        "selection-text soft-wrap joins without newline",
        text(&vt, &character(point(0, 0), point(1, 5))),
        long,
    );

    let vt = pane(40, 10, b"ab\r\ncd\r\nef");
    check_eq(
        failures,
        "selection-text logical lines use one newline",
        text(&vt, &linewise(point(0, 0), point(1, 0))),
        "ab\ncd",
    );
    check_eq(
        failures,
        "selection-text linewise vs character",
        text(&vt, &character(point(0, 0), point(1, 0))),
        "ab\nc",
    );

    let vt = pane(40, 10, b"hi   ");
    check_eq(
        failures,
        "selection-text trims trailing fill blanks",
        text(&vt, &linewise(point(0, 0), point(0, 0))),
        "hi",
    );
    check_eq(
        failures,
        "selection-text keeps inner spaces",
        text(&pane(40, 10, b"a  b"), &linewise(point(0, 0), point(0, 0))),
        "a  b",
    );

    let vt = pane(40, 10, "中z".as_bytes());
    check_eq(
        failures,
        "selection-text wide char whole on first cell",
        text(&vt, &character(point(0, 0), point(0, 0))),
        "中",
    );
    check_eq(
        failures,
        "selection-text wide char whole from tail cell",
        text(&vt, &character(point(0, 1), point(0, 1))),
        "中",
    );
    check_eq(
        failures,
        "selection-text wide char plus next cell",
        text(&vt, &character(point(0, 1), point(0, 2))),
        "中z",
    );

    let vt = pane(40, 10, b"abcdef");
    check_eq(
        failures,
        "selection-text character range includes both ends",
        text(&vt, &character(point(0, 1), point(0, 3))),
        "bcd",
    );
    check_eq(
        failures,
        "selection-text single-cell range",
        text(&vt, &character(point(0, 1), point(0, 1))),
        "b",
    );
}

fn check_motion(failures: &mut u32) {
    let vt = pane(
        20,
        6,
        b"  alpha beta\r\ngamma.delta\r\n\r\n\r\nomega",
    );
    let width = 20;

    check_eq(
        failures,
        "motion LineEnd",
        motion_target(&vt, point(0, 3), Motion::LineEnd, width),
        point(0, 11),
    );
    check_eq(
        failures,
        "motion FirstNonBlank skips leading blanks",
        motion_target(&vt, point(0, 9), Motion::FirstNonBlank, width),
        point(0, 2),
    );
    check_eq(
        failures,
        "motion NextWordStart",
        motion_target(&vt, point(0, 6), Motion::NextWordStart, width),
        point(0, 8),
    );
    check_eq(
        failures,
        "motion PreviousWordStart",
        motion_target(&vt, point(0, 8), Motion::PreviousWordStart, width),
        point(0, 2),
    );
    check_eq(
        failures,
        "motion PreviousWordStart at buffer start does not overflow",
        motion_target(&vt, point(0, 0), Motion::PreviousWordStart, width),
        point(0, 0),
    );
    check_eq(
        failures,
        "motion NextWordEnd",
        motion_target(&vt, point(0, 2), Motion::NextWordEnd, width),
        point(0, 6),
    );
    check_eq(
        failures,
        "motion NextWordStart stops at punctuation",
        motion_target(&vt, point(1, 0), Motion::NextWordStart, width),
        point(1, 5),
    );
    check_eq(
        failures,
        "motion NextBigWordStart skips the whole punctuation-joined big word",
        motion_target(&vt, point(1, 0), Motion::NextBigWordStart, width),
        point(4, 0),
    );
    check_eq(
        failures,
        "motion NextWordEnd stops before punctuation",
        motion_target(&vt, point(1, 0), Motion::NextWordEnd, width),
        point(1, 4),
    );
    check_eq(
        failures,
        "motion NextBigWordEnd crosses punctuation",
        motion_target(&vt, point(1, 0), Motion::NextBigWordEnd, width),
        point(1, 10),
    );
    check_eq(
        failures,
        "motion PreviousBigWordStart crosses punctuation",
        motion_target(&vt, point(1, 6), Motion::PreviousBigWordStart, width),
        point(1, 0),
    );
    check_eq(
        failures,
        "motion PreviousParagraph lands on nearest blank row",
        motion_target(&vt, point(4, 3), Motion::PreviousParagraph, width),
        point(3, 3),
    );
    check_eq(
        failures,
        "motion NextParagraph lands on first blank of a run",
        motion_target(&vt, point(1, 0), Motion::NextParagraph, width),
        point(2, 0),
    );
    check_eq(
        failures,
        "motion NextParagraph advances through blank rows",
        motion_target(&vt, point(2, 0), Motion::NextParagraph, width),
        point(3, 0),
    );
}

fn check_word(failures: &mut u32) {
    let vt = pane(40, 10, b"hello world\r\n(foo)\r\nstart here\r\n   ");
    let rows = all_rows(&vt);

    check_eq(
        failures,
        "word single word",
        word_at(&rows[0].cells, 1),
        Some((0, 4)),
    );
    check_eq(
        failures,
        "word after a space",
        word_at(&rows[0].cells, 7),
        Some((6, 10)),
    );
    check_eq(
        failures,
        "word on whitespace",
        word_at(&rows[0].cells, 5),
        None,
    );
    check_eq(
        failures,
        "word surrounded by punctuation",
        word_at(&rows[1].cells, 2),
        Some((1, 3)),
    );
    check_eq(
        failures,
        "word at line start",
        word_at(&rows[2].cells, 0),
        Some((0, 4)),
    );
    check_eq(
        failures,
        "word on all-whitespace row",
        word_at(&rows[3].cells, 0),
        None,
    );
}

fn check_search(failures: &mut u32) {
    let vt = pane(40, 10, b"Error error ERROR\r\nerror and error");
    let rows = all_rows(&vt);

    check_eq(
        failures,
        "search is case sensitive and finds each occurrence",
        search::matches(&rows, 0, "error"),
        vec![
            SearchMatch {
                start: point(0, 6),
                end: point(0, 10),
            },
            SearchMatch {
                start: point(1, 0),
                end: point(1, 4),
            },
            SearchMatch {
                start: point(1, 10),
                end: point(1, 14),
            },
        ],
    );
    check_eq(
        failures,
        "search uppercase query",
        search::matches(&rows, 0, "ERROR"),
        vec![SearchMatch {
            start: point(0, 12),
            end: point(0, 16),
        }],
    );
    check_eq(
        failures,
        "search no match",
        search::matches(&rows, 0, "zzz"),
        Vec::<SearchMatch>::new(),
    );

    let wrapped = pane(10, 10, b"1234567error");
    check_eq(
        failures,
        "search match across soft-wrap",
        search::matches(&all_rows(&wrapped), 0, "error"),
        vec![SearchMatch {
            start: point(0, 7),
            end: point(1, 1),
        }],
    );

    check(
        failures,
        "search Direction has Forward and Backward",
        Direction::Forward != Direction::Backward,
    );
}

fn check_geom(failures: &mut u32) {
    let bottom = Scrollback {
        offset_from_bottom: 0,
        max_offset_from_bottom: 10,
        viewport_rows: 5,
    };
    let scrolled = Scrollback {
        offset_from_bottom: 3,
        max_offset_from_bottom: 10,
        viewport_rows: 5,
    };

    let mut inverses = true;
    for scroll in [bottom, scrolled] {
        for viewport in 0..scroll.viewport_rows {
            let absolute = absolute_row(viewport, scroll);
            inverses &= viewport_row(absolute, scroll) == Some(viewport);
        }
    }
    check(failures, "geom absolute_row/viewport_row inverse", inverses);

    check_eq(
        failures,
        "geom absolute_row at bottom",
        absolute_row(2, bottom),
        12,
    );
    check_eq(
        failures,
        "geom absolute_row when scrolled",
        absolute_row(2, scrolled),
        9,
    );
    check_eq(
        failures,
        "geom viewport_row when scrolled",
        viewport_row(9, scrolled),
        Some(2),
    );
    check(
        failures,
        "geom row above viewport is None",
        viewport_row(6, scrolled).is_none(),
    );
    check(
        failures,
        "geom row below viewport is None",
        viewport_row(12, scrolled).is_none(),
    );
    check(
        failures,
        "geom row above bottom viewport is None",
        viewport_row(9, bottom).is_none(),
    );
    check(
        failures,
        "geom row below bottom viewport is None",
        viewport_row(15, bottom).is_none(),
    );
}

fn main() {
    let mut failures = 0;
    check_selection_text(&mut failures);
    check_motion(&mut failures);
    check_word(&mut failures);
    check_search(&mut failures);
    check_geom(&mut failures);
    println!("failures={failures}");
    if failures != 0 {
        std::process::exit(1);
    }
}
