//! 验证 pane 的 scrollback：滚动状态换算、视图落位、gutter 与滚动条、归底。

use hertc::render::scrollbar;
use hertc::render::theme::Palette;
use hertc::render::vt::{PaneVt, Scrollback};
use hertc::runtime::View;
use hertc::workspace::model::Rect;
use hc_vt::Vt;
use ratatui::buffer::Buffer;
use ratatui::style::Color;

fn check(failures: &mut u32, what: &str, ok: bool) {
    println!("{} {what}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *failures += 1;
    }
}

fn rect(x: u16, y: u16, w: u16, h: u16) -> Rect {
    Rect { x, y, w, h }
}

/// 第 `row` 行（从视口顶部数）的文本。
fn row_text(vt: &mut PaneVt, row: u16) -> String {
    let frame = vt.frame().expect("frame");
    let Some(line) = frame.rows.iter().find(|line| line.y == row as i32) else {
        return String::new();
    };
    line.cells
        .iter()
        .map(|cell| {
            if cell.text.is_empty() {
                " ".to_string()
            } else {
                cell.text.clone()
            }
        })
        .collect::<String>()
        .trim_end()
        .to_string()
}

/// 喂 `count` 行 `line N` 进一个 40x10 的 pane。
fn buffered(count: usize) -> PaneVt {
    let mut vt = PaneVt::new(40, 10, 10_000_000);
    for index in 0..count {
        vt.feed(format!("line {index}\r\n").as_bytes());
    }
    vt
}

/// 底座自己算出的滚动状态，用来独立核对 `PaneVt` 的换算。
fn raw_scrollback(vt: &mut PaneVt) -> Scrollback {
    // 同一份输入喂给一个裸 VT，取它的 `{total, offset, len}` 现算。
    let mut raw = Vt::new(40, 10, 10_000_000);
    for index in 0..200 {
        raw.feed(format!("line {index}\r\n").as_bytes());
    }
    let _ = vt;
    let bar = raw.scrollbar().expect("scrollbar");
    Scrollback {
        offset_from_bottom: (bar.total - bar.offset - bar.len) as usize,
        max_offset_from_bottom: (bar.total - bar.len) as usize,
        viewport_rows: bar.len as u16,
    }
}

/// 一个 80x10 的视图，喂 `lines` 行 `line N`。
fn filled_view(lines: usize, gutter: bool) -> View {
    let mut view = View::new(10_000_000, gutter);
    view.sync(&[("p1", rect(0, 0, 80, 10))]);
    for index in 0..lines {
        view.feed("p1", format!("line {index}\r\n").as_bytes());
    }
    view
}

/// 把视图画进一块缓冲区，返回首行文本。
fn drawn_first_row(view: &mut View, area: Rect) -> String {
    let ratatui_area = ratatui::layout::Rect {
        x: area.x,
        y: area.y,
        width: area.w,
        height: area.h,
    };
    let mut buffer = Buffer::empty(ratatui_area);
    view.draw(&mut buffer, &[("p1", area)], None, None);
    (ratatui_area.x..ratatui_area.x + ratatui_area.width)
        .map(|x| buffer[(x, ratatui_area.y)].symbol().to_string())
        .collect::<String>()
        .trim_end()
        .to_string()
}

/// 一列 gutter 的字符与颜色，从顶行到底行。
fn gutter_column(view: &mut View, pane: Rect) -> Vec<(String, Color)> {
    let ratatui_area = ratatui::layout::Rect {
        x: 0,
        y: 0,
        width: 100,
        height: 40,
    };
    let mut buffer = Buffer::empty(ratatui_area);
    view.draw(&mut buffer, &[(pane_name(), view.content_rect(pane))], None, None);
    scrollbar::draw_pane(
        &mut buffer,
        view,
        &Palette::default(),
        pane_name(),
        pane,
        true,
    );
    let x = pane.x + pane.w - 1;
    (pane.y..pane.y + pane.h)
        .map(|y| {
            let cell = &buffer[(x, y)];
            (cell.symbol().to_string(), cell.fg)
        })
        .collect()
}

fn pane_name() -> &'static str {
    "p1"
}

fn main() {
    let mut failures = 0;

    // 1.1 滚动状态换算
    let mut vt = buffered(200);
    let expected = raw_scrollback(&mut vt);
    check(
        &mut failures,
        "1.1 贴底时 offset_from_bottom 为 0",
        vt.scrollback().is_some_and(|scroll| scroll.offset_from_bottom == 0),
    );
    check(
        &mut failures,
        "1.1 max_offset_from_bottom = total - len",
        vt.scrollback()
            .is_some_and(|scroll| scroll.max_offset_from_bottom == expected.max_offset_from_bottom),
    );
    check(
        &mut failures,
        "1.1 viewport_rows 是视口行数",
        vt.scrollback().is_some_and(|scroll| scroll.viewport_rows == 10),
    );
    check(
        &mut failures,
        "1.1 200 行输出留下可滚历史",
        vt.scrollback()
            .is_some_and(|scroll| scroll.max_offset_from_bottom > 100),
    );
    check(&mut failures, "1.1 向上滚 3 行", vt.scroll(3));
    check(
        &mut failures,
        "1.1 滚动后 offset_from_bottom 为 3",
        vt.scrollback().is_some_and(|scroll| scroll.offset_from_bottom == 3),
    );
    check(
        &mut failures,
        "1.1 向下滚过界被夹到底部",
        {
            let moved = vt.scroll(-10);
            moved && vt.scrollback().is_some_and(|scroll| scroll.offset_from_bottom == 0)
        },
    );
    vt.scroll(7);
    vt.scroll_to_bottom();
    check(
        &mut failures,
        "1.1 scroll_to_bottom 回到 0",
        vt.scrollback().is_some_and(|scroll| scroll.offset_from_bottom == 0),
    );
    check(
        &mut failures,
        "1.1 total_rows 等于 max_offset_from_bottom + viewport_rows",
        vt.total_rows()
            .zip(vt.scrollback())
            .is_some_and(|(total, scroll)| {
                total == scroll.max_offset_from_bottom + usize::from(scroll.viewport_rows)
            }),
    );

    // 1.1 绝对行读取：viewport_start_row 与 rows_range
    let mut vt = buffered(200);
    let bottom_start = vt.viewport_start_row();
    check(
        &mut failures,
        "1.1 贴底时 viewport_start_row 等于 max_offset_from_bottom",
        bottom_start
            .zip(vt.scrollback())
            .is_some_and(|(start, scroll)| start == scroll.max_offset_from_bottom),
    );
    vt.scroll(5);
    check(
        &mut failures,
        "1.1 向上滚 5 行后 viewport_start_row 减 5",
        bottom_start
            .zip(vt.viewport_start_row())
            .is_some_and(|(before, after)| after + 5 == before),
    );
    let start = vt.viewport_start_row().expect("viewport_start_row");
    let rows = vt.rows_range(start, start + 1).expect("rows_range");
    let read_row: String = rows
        .first()
        .map(|row| {
            row.cells
                .iter()
                .map(|cell| {
                    cell.graphemes
                        .iter()
                        .filter_map(|codepoint| char::from_u32(*codepoint))
                        .collect::<String>()
                })
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .unwrap_or_default();
    check(
        &mut failures,
        "1.1 rows_range 的首行与滚到的视口首行一致",
        !read_row.is_empty() && read_row == row_text(&mut vt, 0),
    );

    // 1.2 frame() 跟随 viewport 滚动
    let mut vt = buffered(200);
    let bottom_first = row_text(&mut vt, 0);
    // 最后一次输出以换行结尾，光标停在新的一行，所以最新文本在最后一行之上。
    let bottom_text: Vec<String> = (0..10).map(|row| row_text(&mut vt, row)).collect();
    check(
        &mut failures,
        "1.2 贴底时视口显示最新输出",
        bottom_text.iter().rev().find(|line| !line.is_empty())
            == Some(&"line 199".to_string()),
    );
    let max = vt.scrollback().expect("scrollback").max_offset_from_bottom;
    vt.scroll(isize::try_from(max).expect("max"));
    check(
        &mut failures,
        "1.2 滚到顶部时首行是最早输出",
        row_text(&mut vt, 0) == "line 0",
    );
    check(
        &mut failures,
        "1.2 滚到顶部时视口随之移动",
        row_text(&mut vt, 0) != bottom_first,
    );
    vt.scroll_to_bottom();
    check(
        &mut failures,
        "1.2 回到底部时首行恢复",
        row_text(&mut vt, 0) == bottom_first,
    );


    // 3.1 视图位置与重算
    let mut view = filled_view(200, false);
    check(
        &mut failures,
        "3.1 新视图贴底",
        view.offset_from_bottom("p1") == 0,
    );
    check(&mut failures, "3.1 向上滚 5 行", view.scroll("p1", 5));
    check(
        &mut failures,
        "3.1 滚后离底部 5 行",
        view.offset_from_bottom("p1") == 5,
    );
    let parked_first = drawn_first_row(&mut view, rect(0, 0, 80, 10));
    for index in 200..205 {
        view.feed("p1", format!("line {index}\r\n").as_bytes());
    }
    check(
        &mut failures,
        "3.1 停在历史里时新输出不改视图",
        drawn_first_row(&mut view, rect(0, 0, 80, 10)) == parked_first,
    );
    check(
        &mut failures,
        "3.1 新输出让离底部行数变大而不是跟着跑",
        view.offset_from_bottom("p1") == 10,
    );
    view.scroll_to_bottom("p1");
    let bottom_first = drawn_first_row(&mut view, rect(0, 0, 80, 10));
    view.feed("p1", b"line 205\r\n");
    let max = view
        .scrollback("p1")
        .expect("scrollback")
        .max_offset_from_bottom;
    check(
        &mut failures,
        "3.1 贴底时跟随新输出",
        drawn_first_row(&mut view, rect(0, 0, 80, 10)) != bottom_first,
    );
    check(
        &mut failures,
        "3.1 越界滚动被夹到最大可滚行数",
        {
            view.scroll("p1", isize::try_from(max + 50).expect("delta"));
            view.offset_from_bottom("p1") == max
        },
    );
    check(
        &mut failures,
        "3.1 向下滚过底部被夹到 0",
        {
            view.scroll("p1", -isize::try_from(max + 50).expect("delta"));
            view.offset_from_bottom("p1") == 0
        },
    );

    // 3.2 gutter 扣除
    let gutter_view = View::new(10_000_000, true);
    check(
        &mut failures,
        "3.2 留 gutter 时内容宽度少 1 列",
        gutter_view.content_rect(rect(0, 0, 80, 10)).w == 79,
    );
    check(
        &mut failures,
        "3.2 gutter 在 pane 最右一列",
        gutter_view.gutter_rect(rect(0, 0, 80, 10)) == Some(rect(79, 0, 1, 10)),
    );
    check(
        &mut failures,
        "3.2 宽度不大于 4 时不缩内容",
        gutter_view.content_rect(rect(0, 0, 4, 10)).w == 4
            && gutter_view.gutter_rect(rect(0, 0, 4, 10)).is_none()
            && gutter_view.content_rect(rect(0, 0, 5, 10)).w == 4,
    );
    let plain_view = View::new(10_000_000, false);
    check(
        &mut failures,
        "3.2 关掉滚动条时内容占满 pane",
        plain_view.content_rect(rect(0, 0, 80, 10)).w == 80
            && plain_view.gutter_rect(rect(0, 0, 80, 10)).is_none(),
    );

    // 3.3 尺寸变化后的历史位置与光标
    let mut view = filled_view(200, false);
    view.scroll("p1", 40);
    let area = rect(0, 0, 80, 10);
    let ratatui_area = ratatui::layout::Rect {
        x: area.x,
        y: area.y,
        width: area.w,
        height: area.h,
    };
    let mut buffer = Buffer::empty(ratatui_area);
    check(
        &mut failures,
        "3.3 滚离底部时不返回光标位置",
        view.draw(&mut buffer, &[("p1", area)], Some("p1"), None).is_none(),
    );
    check(
        &mut failures,
        "3.3 贴底时返回光标位置",
        {
            view.scroll_to_bottom("p1");
            view.draw(&mut buffer, &[("p1", area)], Some("p1"), None).is_some()
        },
    );
    view.scroll("p1", 40);
    view.sync(&[("p1", rect(0, 0, 80, 8))]);
    check(
        &mut failures,
        "3.3 尺寸变化后保留离底部的行数",
        view.offset_from_bottom("p1") == 40,
    );

    // 3.4 scrollback 上限按字节
    check(
        &mut failures,
        "3.4 上限以字节为单位传到 VT",
        PaneVt::new(80, 10, 4_096).scrollback_max_bytes() == Some(4_096)
            && PaneVt::new(80, 10, 10_000_000).scrollback_max_bytes() == Some(10_000_000),
    );
    let mut no_history = View::new(0, false);
    no_history.sync(&[("p1", rect(0, 0, 80, 10))]);
    for index in 0..200 {
        no_history.feed("p1", format!("line {index}\r\n").as_bytes());
    }
    check(
        &mut failures,
        "3.4 上限为 0 时不留历史",
        no_history
            .scrollback("p1")
            .is_some_and(|scroll| scroll.max_offset_from_bottom == 0),
    );
    let mut roomy = View::new(10_000_000, false);
    roomy.sync(&[("p1", rect(0, 0, 80, 10))]);
    for index in 0..200 {
        roomy.feed("p1", format!("line {index}\r\n").as_bytes());
    }
    check(
        &mut failures,
        "3.4 默认上限留下一整段历史",
        roomy
            .scrollback("p1")
            .is_some_and(|scroll| scroll.max_offset_from_bottom > 100),
    );

    // 4.1 滚动条绘制
    let theme = Palette::default();
    let mut view = filled_view(30, true);
    let pane = rect(0, 0, 12, 10);
    let column = gutter_column(&mut view, pane);
    check(
        &mut failures,
        "4.1 轨道铺满该列",
        column
            .iter()
            .all(|(symbol, _)| symbol == "\u{2595}" || symbol == "\u{2590}"),
    );
    check(
        &mut failures,
        "4.1 聚焦时滑块用实心字符与 overlay1",
        column
            .iter()
            .any(|(symbol, color)| symbol == "\u{2590}" && *color == theme.overlay1),
    );
    check(
        &mut failures,
        "4.1 轨道用 overlay0（聚焦）",
        column
            .iter()
            .filter(|(symbol, _)| symbol == "\u{2595}")
            .all(|(_, color)| *color == theme.overlay0),
    );
    let view = filled_view(30, true);
    let mut buffer = Buffer::empty(ratatui::layout::Rect {
        x: 0,
        y: 0,
        width: 12,
        height: 10,
    });
    scrollbar::draw_pane(&mut buffer, &view, &theme, "p1", pane, false);
    let unfocused: Vec<(String, Color)> = (pane.y..pane.y + pane.h)
        .map(|y| (buffer[(11, y)].symbol().to_string(), buffer[(11, y)].fg))
        .collect();
    check(
        &mut failures,
        "4.1 未聚焦时轨道用 surface_dim、滑块用 overlay0",
        unfocused
            .iter()
            .filter(|(symbol, _)| symbol == "\u{2595}")
            .any(|(_, color)| *color == theme.surface_dim)
            && unfocused.iter().any(|(_, color)| *color == theme.overlay0),
    );
    check(
        &mut failures,
        "4.1 未聚焦时滑块不用实心字符",
        unfocused
            .iter()
            .all(|(symbol, _)| symbol != "\u{2590}"),
    );
    let empty = filled_view(3, true);
    let mut buffer = Buffer::empty(ratatui::layout::Rect {
        x: 0,
        y: 0,
        width: 12,
        height: 10,
    });
    scrollbar::draw_pane(&mut buffer, &empty, &theme, "p1", pane, true);
    check(
        &mut failures,
        "4.1 没有历史时不画滚动条",
        (pane.y..pane.y + pane.h).all(|y| buffer[(11, y)].symbol() == " "),
    );
    let mut view = filled_view(30, true);
    let mut tops = Vec::new();
    for offset in 0..3 {
        view.scroll_to_bottom("p1");
        view.scroll("p1", offset * 5);
        let scrollback = view.scrollback("p1").expect("scrollback");
        let track = view.gutter_rect(pane).expect("gutter");
        let metrics = scrollbar::metrics(scrollback);
        tops.push(
            scrollbar::thumb(track, metrics)
                .map(|thumb| (thumb.y, thumb.h))
                .expect("thumb"),
        );
    }
    check(
        &mut failures,
        "4.1 滑块随滚动位置从底移到顶且不超出轨道",
        tops.iter().all(|(y, h)| *y >= pane.y && y + h <= pane.y + pane.h)
            && tops.windows(2).all(|pair| pair[0].0 >= pair[1].0),
    );

    println!("failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
}
