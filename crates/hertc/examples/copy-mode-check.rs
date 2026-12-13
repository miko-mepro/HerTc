//! 验证 W2 copy mode 的键表、状态机、搜索与呈现。
//!
//! 文本断言用真实字节流喂 `PaneVt`，按绝对屏幕行读取 `rows_range`；渲染断言
//! 直接检查 ratatui 缓冲区里的字形与样式。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use hc_vt::ScreenTextRow;
use hertc::input::copy_mode::{CopyOutcome, CopyState};
use hertc::render::pane::{self, Overlay};
use hertc::render::theme::{self, Palette};
use hertc::render::vt::PaneVt;
use hertc::runtime::View;
use hertc::selection::motion;
use hertc::selection::text::selection_text;
use hertc::selection::{Motion, Point, Selection};
use hertc::workspace::model::Rect as PaneRect;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;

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

fn screen(lines: &[&str], cols: u16, rows: u16) -> PaneVt {
    let text = lines.join("\r\n");
    pane(cols, rows, text.as_bytes())
}

fn all_rows(vt: &PaneVt) -> Vec<ScreenTextRow> {
    let total = vt.total_rows().expect("total rows");
    vt.rows_range(0, total).expect("rows range")
}

fn selected(rows: &[ScreenTextRow], selection: &Selection) -> String {
    let start = selection.line_span().0;
    selection_text(&rows[start..], start, selection)
}

fn press(vt: &PaneVt, state: &mut CopyState, code: KeyCode) -> CopyOutcome {
    press_mod(vt, state, code, KeyModifiers::NONE)
}

fn press_mod(
    vt: &PaneVt,
    state: &mut CopyState,
    code: KeyCode,
    modifiers: KeyModifiers,
) -> CopyOutcome {
    let rows = |start: usize, end: usize| vt.rows_range(start, end).expect("rows");
    state.press(KeyEvent::new(code, modifiers), &rows)
}

fn type_text(vt: &PaneVt, state: &mut CopyState, text: &str) {
    for character in text.chars() {
        press(vt, state, KeyCode::Char(character));
    }
}

fn state_for(vt: &PaneVt) -> CopyState {
    let scroll = vt.scrollback().expect("scrollback");
    CopyState::enter("p1", scroll, vt.size(), None)
}

fn motion_at(vt: &PaneVt, point: Point, target: Motion, width: u16) -> Point {
    motion::target(&all_rows(vt), 0, point, target, width)
}

fn cursor_at(state: &mut CopyState, row: usize, col: u16) {
    state.cursor = Point::new(row, col);
    state.selection = None;
}

fn check_enter(failures: &mut u32) {
    let lines: Vec<String> = (0..12).map(|index| format!("line {index}")).collect();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let mut vt = screen(&refs, 20, 5);
    vt.scroll(3);
    let scroll = vt.scrollback().expect("scrollback");
    let state = state_for(&vt);
    check_eq(failures, "滚入历史后光标落在首列", state.cursor.col, 0);
    check_eq(
        failures,
        "enter 光标行在视口末行",
        state.cursor.row,
        scroll
            .max_offset_from_bottom
            .saturating_sub(scroll.offset_from_bottom)
            + usize::from(scroll.viewport_rows)
            - 1,
    );
    check_eq(
        failures,
        "enter 记录进入时的滚动位置",
        state.exit_offset(),
        scroll.offset_from_bottom,
    );
    check(
        failures,
        "enter 之后没有选区与查询",
        state.selection.is_none() && state.query.is_empty() && state.prompt.is_none(),
    );
}

fn check_step_moves(failures: &mut u32) {
    let lines: Vec<String> = (0..12).map(|index| format!("line {index}")).collect();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let vt = screen(&refs, 20, 5);
    let scroll = vt.scrollback().expect("scrollback");
    let mut state = CopyState::enter("p1", scroll, vt.size(), Some((7, 4)));
    check_eq(failures, "贴底时从可见的程序光标进入", state.cursor, Point::new(11, 7));
    let start = state.cursor;

    press(&vt, &mut state, KeyCode::Char('k'));
    check_eq(failures, "k 上移一行", state.cursor.row, start.row - 1);
    press(&vt, &mut state, KeyCode::Char('h'));
    check_eq(failures, "h 左移一列", state.cursor.col, start.col - 1);
    press(&vt, &mut state, KeyCode::Char('l'));
    check_eq(failures, "l 右移一列", state.cursor.col, start.col);
    press(&vt, &mut state, KeyCode::Char('j'));
    check_eq(failures, "j 下移一行", state.cursor.row, start.row);

    press(&vt, &mut state, KeyCode::Left);
    check_eq(failures, "方向键左移", state.cursor.col, start.col - 1);
    press(&vt, &mut state, KeyCode::Right);
    check_eq(failures, "方向键右移", state.cursor.col, start.col);
    press(&vt, &mut state, KeyCode::Up);
    check_eq(failures, "方向键上移", state.cursor.row, start.row - 1);
    press(&vt, &mut state, KeyCode::Down);
    check_eq(failures, "方向键下移", state.cursor.row, start.row);

    for _ in 0..40 {
        press(&vt, &mut state, KeyCode::Char('l'));
    }
    check_eq(failures, "列夹在内容宽度内", state.cursor.col, 19);
    for _ in 0..40 {
        press(&vt, &mut state, KeyCode::Char('j'));
    }
    check_eq(
        failures,
        "行夹在历史与视口总行内",
        state.cursor.row,
        start.row,
    );
    for _ in 0..40 {
        press(&vt, &mut state, KeyCode::Char('h'));
    }
    check_eq(failures, "列下界夹在 0", state.cursor.col, 0);
    for _ in 0..40 {
        press(&vt, &mut state, KeyCode::Char('k'));
    }
    check_eq(failures, "行下界夹在 0", state.cursor.row, 0);
}

fn check_page_moves(failures: &mut u32) {
    let lines: Vec<String> = (0..12).map(|index| format!("line {index}")).collect();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let vt = screen(&refs, 20, 5);
    let mut state = state_for(&vt);

    press(&vt, &mut state, KeyCode::PageUp);
    check_eq(failures, "pageup 光标上移一整页", state.cursor.row, 6);
    check_eq(
        failures,
        "pageup 视图上移一整页",
        state.viewport_start_row(),
        2,
    );
    press(&vt, &mut state, KeyCode::PageDown);
    check_eq(failures, "pagedown 回到末行", state.cursor.row, 11);
    check_eq(
        failures,
        "pagedown 视图回到底部",
        state.viewport_start_row(),
        7,
    );

    press_mod(&vt, &mut state, KeyCode::Char('b'), KeyModifiers::CONTROL);
    check_eq(failures, "ctrl+b 等价整页上移", state.cursor.row, 6);
    press_mod(&vt, &mut state, KeyCode::Char('f'), KeyModifiers::CONTROL);
    check_eq(failures, "ctrl+f 等价整页下移", state.cursor.row, 11);

    press_mod(&vt, &mut state, KeyCode::Char('u'), KeyModifiers::CONTROL);
    check_eq(failures, "ctrl+u 半页上移", state.cursor.row, 9);
    check_eq(failures, "ctrl+u 视图上半页", state.viewport_start_row(), 5);
    press_mod(&vt, &mut state, KeyCode::Char('d'), KeyModifiers::CONTROL);
    check_eq(failures, "ctrl+d 半页下移", state.cursor.row, 11);

    let mut top = state_for(&vt);
    press(&vt, &mut top, KeyCode::Char('g'));
    check_eq(failures, "g 到历史首行", top.cursor.row, 0);
    check_eq(failures, "g 视图到顶部", top.viewport_start_row(), 0);
    press(&vt, &mut top, KeyCode::Char('G'));
    check_eq(failures, "G 到历史末行", top.cursor.row, 11);
    check_eq(failures, "G 视图回到底部", top.viewport_start_row(), 7);
}

fn check_reveal(failures: &mut u32) {
    let lines: Vec<String> = (0..12).map(|index| format!("line {index}")).collect();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let vt = screen(&refs, 20, 5);
    let mut state = state_for(&vt);
    for _ in 0..5 {
        press(&vt, &mut state, KeyCode::Char('k'));
    }
    check_eq(failures, "移出视口后光标在视口首行", state.cursor.row, 6);
    check_eq(
        failures,
        "移出视口后视口起点跟随光标",
        state.viewport_start_row(),
        6,
    );
}

fn check_line_edges(failures: &mut u32) {
    let vt = screen(&["line 11", "second", "third"], 20, 5);
    let mut state = state_for(&vt);
    cursor_at(&mut state, 0, 10);
    press(&vt, &mut state, KeyCode::Char('0'));
    check_eq(failures, "0 到行首", state.cursor, Point::new(0, 0));
    press(&vt, &mut state, KeyCode::Char('$'));
    let expected = motion_at(&vt, Point::new(0, 0), Motion::LineEnd, 20);
    check_eq(failures, "$ 到行尾", state.cursor, expected);

    let vt = screen(&["  indented", "x"], 20, 5);
    let mut state = state_for(&vt);
    cursor_at(&mut state, 0, 9);
    press(&vt, &mut state, KeyCode::Char('^'));
    let expected = motion_at(&vt, Point::new(0, 9), Motion::FirstNonBlank, 20);
    check_eq(failures, "^ 到首个非空白", state.cursor, expected);
    check_eq(
        failures,
        "^ 落在首个非空白列",
        state.cursor,
        Point::new(0, 2),
    );
}

fn check_word_moves(failures: &mut u32) {
    let vt = screen(
        &[
            "foo.bar baz qux",
            "second error line",
            "",
            "para two",
            "last line",
        ],
        30,
        5,
    );
    let cases = [
        (KeyCode::Char('w'), Motion::NextWordStart, Point::new(0, 0)),
        (KeyCode::Char('e'), Motion::NextWordEnd, Point::new(0, 0)),
        (
            KeyCode::Char('b'),
            Motion::PreviousWordStart,
            Point::new(0, 8),
        ),
        (
            KeyCode::Char('W'),
            Motion::NextBigWordStart,
            Point::new(0, 0),
        ),
        (KeyCode::Char('E'), Motion::NextBigWordEnd, Point::new(0, 0)),
        (
            KeyCode::Char('B'),
            Motion::PreviousBigWordStart,
            Point::new(0, 8),
        ),
        (KeyCode::Char('}'), Motion::NextParagraph, Point::new(1, 0)),
        (
            KeyCode::Char('{'),
            Motion::PreviousParagraph,
            Point::new(3, 0),
        ),
    ];
    for (code, target_motion, from) in cases {
        let mut state = state_for(&vt);
        cursor_at(&mut state, from.row, from.col);
        let expected = motion_at(&vt, from, target_motion, 30);
        press(&vt, &mut state, code);
        check_eq(
            failures,
            &format!("{code:?} 与 motion {target_motion:?} 目标一致"),
            state.cursor,
            expected,
        );
    }
}

fn check_selection(failures: &mut u32) {
    let vt = screen(&["abcdef", "ghijkl", "mnopqr"], 10, 5);
    let rows = all_rows(&vt);

    let mut state = state_for(&vt);
    cursor_at(&mut state, 2, 0);
    press(&vt, &mut state, KeyCode::Char('v'));
    press(&vt, &mut state, KeyCode::Char('l'));
    press(&vt, &mut state, KeyCode::Char('l'));
    let mut expected = Selection::character("p1", Point::new(2, 0));
    expected.extend(Point::new(2, 2));
    check_eq(
        failures,
        "v 后选区端点跟随光标",
        state.selection.clone(),
        Some(expected.clone()),
    );
    let outcome = press(&vt, &mut state, KeyCode::Char('y'));
    check_eq(
        failures,
        "y 复制字符选区文本",
        outcome,
        CopyOutcome::Copy(selected(&rows, &expected)),
    );

    let mut state = state_for(&vt);
    cursor_at(&mut state, 0, 1);
    press(&vt, &mut state, KeyCode::Char('V'));
    press(&vt, &mut state, KeyCode::Char('j'));
    let mut expected = Selection::linewise("p1", Point::new(0, 1));
    expected.extend(Point::new(1, 1));
    let outcome = press(&vt, &mut state, KeyCode::Enter);
    check_eq(
        failures,
        "V 整行选区并 enter 复制",
        outcome,
        CopyOutcome::Copy(selected(&rows, &expected)),
    );

    let mut state = state_for(&vt);
    check_eq(
        failures,
        "无选区无命中时 y 只退出",
        press(&vt, &mut state, KeyCode::Char('y')),
        CopyOutcome::Exit,
    );

    let mut state = state_for(&vt);
    press(&vt, &mut state, KeyCode::Char('/'));
    type_text(&vt, &mut state, "ij");
    press(&vt, &mut state, KeyCode::Enter);
    check_eq(
        failures,
        "搜索命中把光标落到命中起点",
        state.cursor,
        Point::new(1, 2),
    );
    check_eq(
        failures,
        "有命中无选区时 y 复制命中文本",
        press(&vt, &mut state, KeyCode::Char('y')),
        CopyOutcome::Copy("ij".to_string()),
    );

    let mut state = state_for(&vt);
    press(&vt, &mut state, KeyCode::Char('v'));
    check_eq(
        failures,
        "esc 第一次清空选区",
        press(&vt, &mut state, KeyCode::Esc),
        CopyOutcome::Handled,
    );
    check(failures, "清空后没有选区", state.selection.is_none());
    check_eq(
        failures,
        "esc 第二次退出",
        press(&vt, &mut state, KeyCode::Esc),
        CopyOutcome::Exit,
    );
}

fn check_search(failures: &mut u32) {
    let vt = screen(
        &[
            "first error here",
            "second line",
            "third error there",
            "no match",
            "last error",
        ],
        30,
        5,
    );

    let mut state = state_for(&vt);
    cursor_at(&mut state, 4, 10);
    press(&vt, &mut state, KeyCode::Char('/'));
    check(failures, "斜杠打开前向搜索提示", state.prompt.is_some());
    type_text(&vt, &mut state, "error");
    check_eq(
        failures,
        "搜索提示态条文本",
        state.bar_text(),
        "COPY /error  enter search  esc cancel".to_string(),
    );
    check_eq(failures, "搜索提示态光标列", state.bar_cursor(), Some(11));
    press(&vt, &mut state, KeyCode::Enter);
    check_eq(
        failures,
        "提交后光标落在首个命中起点",
        state.cursor,
        Point::new(0, 6),
    );
    check_eq(failures, "提交后计数为 1/3", state.current, Some(0));
    check(
        failures,
        "普通模式条显示 1/3",
        state.bar_text().contains("1/3"),
    );

    press(&vt, &mut state, KeyCode::Char('n'));
    check_eq(
        failures,
        "n 前进到第二个命中",
        state.cursor,
        Point::new(2, 6),
    );
    check_eq(failures, "n 计数为 2/3", state.current, Some(1));
    press(&vt, &mut state, KeyCode::Char('n'));
    check_eq(
        failures,
        "n 前进到第三个命中",
        state.cursor,
        Point::new(4, 5),
    );
    check_eq(failures, "n 计数为 3/3", state.current, Some(2));
    press(&vt, &mut state, KeyCode::Char('n'));
    check_eq(failures, "n 到末尾回绕", state.cursor, Point::new(0, 6));
    check_eq(failures, "回绕后计数为 1/3", state.current, Some(0));
    press(&vt, &mut state, KeyCode::Char('N'));
    check_eq(
        failures,
        "N 反向到上一个命中",
        state.cursor,
        Point::new(4, 5),
    );
    check_eq(failures, "N 计数为 3/3", state.current, Some(2));

    press(&vt, &mut state, KeyCode::Char('?'));
    check(failures, "问号打开反向搜索提示", state.prompt.is_some());
    type_text(&vt, &mut state, "error");
    press(&vt, &mut state, KeyCode::Enter);
    check_eq(
        failures,
        "问号从光标之前找最近命中",
        state.cursor,
        Point::new(2, 6),
    );
    press(&vt, &mut state, KeyCode::Char('N'));
    check_eq(
        failures,
        "反向搜索的 N 改为同向重复",
        state.cursor,
        Point::new(4, 5),
    );

    let query = state.query.clone();
    let cursor = state.cursor;
    press(&vt, &mut state, KeyCode::Char('/'));
    type_text(&vt, &mut state, "zz");
    press(&vt, &mut state, KeyCode::Esc);
    check_eq(failures, "取消搜索不改查询", state.query.clone(), query);
    check_eq(failures, "取消搜索不改光标", state.cursor, cursor);
    check(failures, "取消后关闭提示态", state.prompt.is_none());
    check(
        failures,
        "取消后模式条恢复普通提示",
        !state.bar_text().contains("enter search"),
    );

    press(&vt, &mut state, KeyCode::Char('/'));
    type_text(&vt, &mut state, "zzz");
    press(&vt, &mut state, KeyCode::Enter);
    check_eq(
        failures,
        "无命中的查询总数为 0",
        state.matches.len(),
        0usize,
    );
    check_eq(failures, "无命中时没有当前命中", state.current, None);
    check(
        failures,
        "无命中时模式条显示 0/0",
        state.bar_text().contains("0/0"),
    );

    let mut state = state_for(&vt);
    press(&vt, &mut state, KeyCode::Char('v'));
    check(
        failures,
        "有选区时模式条显示 selecting",
        state.bar_text().contains("v/space selecting"),
    );
    check(
        failures,
        "有选区时退出键提示 esc clear",
        state.bar_text().contains("esc clear  q exit"),
    );
}

fn draw_cells(
    vt: &mut PaneVt,
    selection: Option<&Selection>,
    cursor: Option<Point>,
) -> (Buffer, Palette) {
    let frame = vt.frame().expect("frame");
    let initial = vt.initial_colors().cloned();
    let mut buffer = Buffer::empty(Rect::new(0, 0, 10, 4));
    let theme = Palette::default();
    pane::draw(
        &mut buffer,
        Rect::new(0, 0, 10, 4),
        &frame,
        initial.as_ref(),
        Some(Overlay {
            selection,
            cursor,
            theme: &theme,
        }),
    );
    (buffer, theme)
}

fn check_runtime_overlay(failures: &mut u32) {
    let lines: Vec<String> = (0..12).map(|index| format!("line {index}")).collect();
    let text = lines.join("\r\n");
    let pane = PaneRect {
        x: 0,
        y: 0,
        w: 20,
        h: 5,
    };
    let mut view = View::new(10_000_000, false);
    let rects = [("p1", pane)];
    view.sync(&rects);
    check(
        failures,
        "运行时覆盖：喂入输出",
        view.feed("p1", text.as_bytes()),
    );
    check(failures, "运行时覆盖：向上滚 5 行", view.scroll("p1", 5));
    let scroll = view.scrollback("p1").expect("scrollback");
    let start = scroll
        .max_offset_from_bottom
        .saturating_sub(scroll.offset_from_bottom);
    let mut selection = Selection::character("p1", Point::new(start + 1, 1));
    selection.extend(Point::new(start + 1, 3));
    let theme = Palette::default();
    let mut buffer = Buffer::empty(Rect::new(0, 0, 20, 5));
    let caret = view.draw(
        &mut buffer,
        &rects,
        Some("p1"),
        Some((
            Overlay {
                selection: Some(&selection),
                cursor: Some(Point::new(start + 2, 2)),
                theme: &theme,
            },
            "p1",
        )),
    );
    check_eq(
        failures,
        "运行时覆盖：贴视口滚离底部不给终端光标",
        caret,
        None,
    );
    check(
        failures,
        "运行时覆盖：绝对行选区落在正确的视口行",
        (1..=3).all(|x| buffer.cell((x, 1)).expect("cell").bg == theme.selection_bg)
            && buffer.cell((0, 1)).expect("cell").bg != theme.selection_bg,
    );
    check(
        failures,
        "运行时覆盖：绝对行光标落在正确的视口行",
        buffer.cell((2, 2)).expect("cell").bg == theme.accent,
    );
}

fn check_render(failures: &mut u32) {
    let mut vt = pane(10, 4, b"abcdef\r\nghijkl");
    let mut selection = Selection::character("p1", Point::new(0, 1));
    selection.extend(Point::new(0, 3));
    let (buffer, theme) = draw_cells(&mut vt, Some(&selection), Some(Point::new(1, 2)));

    check_eq(
        failures,
        "渲染保持选中单元格字形",
        buffer.cell((1, 0)).expect("cell").symbol(),
        "b",
    );
    check_eq(
        failures,
        "渲染保持未选中单元格字形",
        buffer.cell((0, 0)).expect("cell").symbol(),
        "a",
    );
    let expected_fg = theme::contrast_fg(theme.selection_bg, theme.text);
    check(
        failures,
        "选区单元格使用 selection_bg",
        (1..=3).all(|x| {
            let cell = buffer.cell((x, 0)).expect("cell");
            cell.bg == theme.selection_bg && cell.fg == expected_fg
        }),
    );
    check(
        failures,
        "选区外单元格样式不变",
        buffer.cell((4, 0)).expect("cell").bg != theme.selection_bg,
    );
    let cursor_cell = buffer.cell((2, 1)).expect("cell");
    check(
        failures,
        "copy 光标格是 accent 底与对比前景",
        cursor_cell.bg == theme.accent
            && cursor_cell.fg == theme.accent_foreground()
            && cursor_cell.modifier.contains(Modifier::BOLD),
    );

    let (buffer, theme) = draw_cells(&mut vt, None, Some(Point::new(99, 0)));
    check(
        failures,
        "光标在视口外不绘制",
        !(0..4).any(|y| (0..10).any(|x| buffer.cell((x, y)).expect("cell").bg == theme.accent)),
    );

    let mut wide = pane(10, 4, "中b".as_bytes());
    let mut selection = Selection::character("p1", Point::new(0, 0));
    selection.extend(Point::new(0, 0));
    let (buffer, theme) = draw_cells(&mut wide, Some(&selection), None);
    check_eq(
        failures,
        "宽字符字形不变",
        buffer.cell((0, 0)).expect("cell").symbol(),
        "中",
    );
    check(
        failures,
        "宽字符两列都覆盖选区底色",
        buffer.cell((0, 0)).expect("cell").bg == theme.selection_bg
            && buffer.cell((1, 0)).expect("cell").bg == theme.selection_bg,
    );

    let vt = screen(&["abcdef"], 10, 4);
    let state = state_for(&vt);
    check_eq(
        failures,
        "普通态模式条文本",
        state.bar_text(),
        "COPY  h/j/k/l w/b/e { } move  / ? search  n/N repeat  \
         v/space select  y/enter copy  q/esc exit"
            .to_string(),
    );
}

fn main() {
    let mut failures = 0;
    check_enter(&mut failures);
    check_step_moves(&mut failures);
    check_page_moves(&mut failures);
    check_reveal(&mut failures);
    check_line_edges(&mut failures);
    check_word_moves(&mut failures);
    check_selection(&mut failures);
    check_search(&mut failures);
    check_runtime_overlay(&mut failures);
    check_render(&mut failures);

    println!("failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
}
