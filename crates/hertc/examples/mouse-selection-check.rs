//! 验证 W3 鼠标选区手势：三阶段、反向拖拽、边缘自动滚动与双击选词。
//!
//! 选词断言用真实字节流喂 `PaneVt` 后从 `rows_range` 取该行单元格，覆盖词区间、
//! 标点分隔与空白落点。

use hc_vt::ScreenTextRow;
use hertc::input::mouse::{SelectionGesture, SelectionPhase, autoscroll, edge_scroll_lines};
use hertc::render::vt::PaneVt;
use hertc::selection::Point;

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

fn word_bounds(gesture: &SelectionGesture) -> (Point, Point) {
    (gesture.selection.start(), gesture.selection.end())
}

fn check_phases(failures: &mut u32) {
    let anchor = Point::new(3, 5);
    let mut gesture = SelectionGesture::press("p1", anchor);
    check_eq(
        failures,
        "phase after press",
        gesture.phase,
        SelectionPhase::Anchored,
    );
    check(
        failures,
        "anchored has no selection",
        !gesture.has_selection(),
    );
    check(failures, "anchored is not dragging", !gesture.is_dragging());

    gesture.drag(Point::new(4, 7));
    check_eq(
        failures,
        "phase after drag",
        gesture.phase,
        SelectionPhase::Dragging,
    );
    check(failures, "dragging is dragging", gesture.is_dragging());
    check(failures, "dragging has selection", gesture.has_selection());

    let formed = gesture.release();
    check(failures, "release after drag forms selection", formed);
    check_eq(
        failures,
        "phase after release",
        gesture.phase,
        SelectionPhase::Done,
    );
    check(failures, "done has selection", gesture.has_selection());
    check(failures, "done is not dragging", !gesture.is_dragging());
}

fn check_click_without_move(failures: &mut u32) {
    let mut gesture = SelectionGesture::press("p1", Point::new(8, 2));
    let formed = gesture.release();
    check(failures, "press then release forms no selection", !formed);
    check_eq(
        failures,
        "press then release stays anchored",
        gesture.phase,
        SelectionPhase::Anchored,
    );
    check(
        failures,
        "press then release leaves no selection",
        !gesture.has_selection(),
    );
}

fn check_reverse_drag(failures: &mut u32) {
    let mut gesture = SelectionGesture::press("p1", Point::new(6, 10));
    gesture.drag(Point::new(2, 4));

    check_eq(
        failures,
        "reverse drag start is top-left",
        gesture.selection.start(),
        Point::new(2, 4),
    );
    check_eq(
        failures,
        "reverse drag end is bottom-right",
        gesture.selection.end(),
        Point::new(6, 10),
    );
    check(
        failures,
        "reverse drag contains anchor",
        gesture.selection.contains(Point::new(6, 10)),
    );
    check(
        failures,
        "reverse drag contains head",
        gesture.selection.contains(Point::new(2, 4)),
    );
    check(
        failures,
        "reverse drag contains middle row",
        gesture.selection.contains(Point::new(4, 0)),
    );
    check(
        failures,
        "reverse drag excludes before start",
        !gesture.selection.contains(Point::new(1, 10)),
    );
    check(
        failures,
        "reverse drag excludes after end",
        !gesture.selection.contains(Point::new(6, 11)),
    );
}

fn check_edge_scroll(failures: &mut u32) {
    for (distance, expected) in [(0u16, 3usize), (1, 3), (2, 6), (5, 15), (9, 15)] {
        check_eq(
            failures,
            &format!("edge_scroll_lines({distance})"),
            edge_scroll_lines(distance),
            expected,
        );
    }
}

fn check_autoscroll(failures: &mut u32) {
    check_eq(
        failures,
        "autoscroll above by 1",
        autoscroll(-1),
        Some((-1, 3)),
    );
    check_eq(
        failures,
        "autoscroll below by 4",
        autoscroll(4),
        Some((1, 12)),
    );
    check_eq(failures, "autoscroll on edge row", autoscroll(0), None);
    check_eq(
        failures,
        "autoscroll above by 6 clamps to 15",
        autoscroll(-6),
        Some((-1, 15)),
    );
}

fn check_word(failures: &mut u32) {
    let vt = pane(40, 10, b"alpha beta.gamma\r\nhello world");
    let rows = all_rows(&vt);
    let cells = &rows[0].cells;

    let beta = SelectionGesture::word("p1", 0, cells, 7).expect("beta word");
    check(failures, "wordwise after double click", beta.wordwise);
    check_eq(
        failures,
        "word phase after double click",
        beta.phase,
        SelectionPhase::Dragging,
    );
    check_eq(
        failures,
        "word on beta range",
        word_bounds(&beta),
        (Point::new(0, 6), Point::new(0, 9)),
    );

    let gamma = SelectionGesture::word("p1", 0, cells, 12).expect("gamma word");
    check_eq(
        failures,
        "word after punctuation separator",
        word_bounds(&gamma),
        (Point::new(0, 11), Point::new(0, 15)),
    );

    let alpha = SelectionGesture::word("p1", 0, cells, 0).expect("alpha word");
    check_eq(
        failures,
        "word at line start",
        word_bounds(&alpha),
        (Point::new(0, 0), Point::new(0, 4)),
    );

    check(
        failures,
        "word on punctuation returns None",
        SelectionGesture::word("p1", 0, cells, 10).is_none(),
    );
    check(
        failures,
        "word on whitespace returns None",
        SelectionGesture::word("p1", 0, cells, 5).is_none(),
    );
}

fn check_word_expand(failures: &mut u32) {
    let vt = pane(40, 10, b"alpha beta.gamma\r\nhello world");
    let rows = all_rows(&vt);
    let mut gesture = SelectionGesture::word("p1", 0, &rows[0].cells, 7).expect("beta word");

    gesture.drag(Point::new(1, 7));
    check(failures, "wordwise survives drag", gesture.wordwise);
    check(failures, "word expand is dragging", gesture.is_dragging());
    check_eq(
        failures,
        "word expand start stays on anchor word",
        gesture.selection.start(),
        Point::new(0, 6),
    );
    check_eq(
        failures,
        "word expand end follows drag",
        gesture.selection.end(),
        Point::new(1, 7),
    );

    let formed = gesture.release();
    check(failures, "word expand release forms selection", formed);
    check_eq(
        failures,
        "word expand phase after release",
        gesture.phase,
        SelectionPhase::Done,
    );
}

fn main() {
    let mut failures = 0;
    check_phases(&mut failures);
    check_click_without_move(&mut failures);
    check_reverse_drag(&mut failures);
    check_edge_scroll(&mut failures);
    check_autoscroll(&mut failures);
    check_word(&mut failures);
    check_word_expand(&mut failures);
    println!("failures={failures}");
    if failures != 0 {
        std::process::exit(1);
    }
}
