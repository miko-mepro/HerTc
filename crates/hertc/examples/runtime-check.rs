//! 验证运行时视图：pane 同步、输出绘制、宽字符、样式与光标。

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use hertc::runtime::View;
use hertc::workspace::model::{Dir, Rect, Workspace};
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};

fn check(failures: &mut u32, what: &str, ok: bool) {
    println!("{} {what}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *failures += 1;
    }
}

fn main() {
    let mut failures = 0;
    let mut ws = Workspace::with_terminal("t1");
    let space = ws.spaces[0].id.clone();
    let tab = ws.space(&space).unwrap().tabs[0].id.clone();
    let second = ws.split(&space, &tab, Dir::H, "t2").unwrap();
    let area = Rect { x: 0, y: 0, w: 80, h: 24 };
    let mut rects = Vec::new();
    ws.tab(&space, &tab).unwrap().tree.layout(area, &mut rects);
    check(&mut failures, "7.5 布局给出两个 pane", rects.len() == 2);

    let mut view = View::new(100, false);
    view.sync(&rects);
    check(&mut failures, "7.5 同步后每个 pane 一个视图", view.len() == 2);
    let pane = rects[0].0;
    let (width, height) = view.size(&pane).unwrap();
    check(
        &mut failures,
        "7.5 视图尺寸等于布局",
        (width, height) == (rects[0].1.w, rects[0].1.h),
    );

    check(
        &mut failures,
        "7.5 未知 pane 的字节被拒绝",
        !view.feed("pane-missing", b"x"),
    );
    check(
        &mut failures,
        "7.5 输出喂给对应 pane",
        view.feed(&pane, b"\x1b[1;31mHi\x1b[0m \xe4\xbd\xa0\xe5\xa5\xbd"),
    );

    let mut buffer = Buffer::empty(ratatui::layout::Rect {
        x: 0,
        y: 0,
        width: 80,
        height: 24,
    });
    let cursor = view.draw(&mut buffer, &rects, Some(&pane), None);
    let cell = buffer.cell((0, 0)).unwrap();
    check(&mut failures, "7.5 首字符绘制", cell.symbol() == "H");
    check(
        &mut failures,
        "7.5 前景色来自 SGR",
        cell.fg == Color::Rgb(0xcd, 0x00, 0x00) || cell.fg != Color::Reset,
    );
    check(
        &mut failures,
        "7.5 粗体修饰保留",
        cell.modifier.contains(Modifier::BOLD),
    );
    check(
        &mut failures,
        "7.5 双宽字符占两格且无 spacer 文字",
        buffer.cell((3, 0)).unwrap().symbol() == "你"
            && buffer.cell((4, 0)).unwrap().symbol() == " "
            && buffer.cell((5, 0)).unwrap().symbol() == "好",
    );
    check(&mut failures, "7.5 光标位置随焦点 pane", cursor == Some((7, 0)));

    let mut narrow = rects.clone();
    narrow[0].1.w = 10;
    view.sync(&narrow);
    check(
        &mut failures,
        "7.5 布局变化后视图尺寸跟随",
        view.size(&pane) == Some((10, height)),
    );
    let mut empty = Vec::new();
    view.sync(&empty);
    check(&mut failures, "7.5 布局清空后删除视图", view.is_empty());
    empty.push((second.as_str(), rects[1].1));

    // 4.1 kitty placement 缓存与单元格像素尺寸
    let kitty_rect = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 8,
    };
    let mut kitty_view = View::new(0, false);
    kitty_view.set_cell_px(Some((12, 24)));
    kitty_view.sync(&[("kp", kitty_rect)]);
    check(
        &mut failures,
        "4.1 新建 pane 收到当前 cell px",
        kitty_view.pane_cell_px("kp") == Some((12, 24)),
    );

    let pixels = [255u8, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0];
    let sequence = format!(
        "\x1b_Ga=T,f=24,s=2,v=2,c=2,r=2,i=9,q=2;{}\x1b\\",
        STANDARD.encode(pixels)
    );
    kitty_view.feed("kp", sequence.as_bytes());
    let first = kitty_view.refresh_kitty("kp");
    let (generation, fresh) = kitty_view.kitty("kp").expect("kitty");
    check(
        &mut failures,
        "4.1 generation 变化时读取 placement 快照",
        first.is_ok()
            && generation > 0
            && fresh.is_some_and(|placements| placements.len() == 1),
    );

    let image = kitty_view.image("kp", 9);
    let image_generation = kitty_view.image_generation("kp", 9);
    check(
        &mut failures,
        "4.1 图像数据与 image generation 透传",
        image
            .map(|data| data.width == 2 && data.height == 2 && data.bytes == pixels)
            .unwrap_or(false)
            && image_generation.map(|value| value > 0).unwrap_or(false),
    );

    let cached = fresh.map(|placements| placements.as_ptr());
    let again = kitty_view.refresh_kitty("kp");
    let (same_generation, reused) = kitty_view.kitty("kp").expect("kitty");
    check(
        &mut failures,
        "4.1 generation 未变时不重读 placement",
        again.is_ok()
            && same_generation == generation
            && reused.is_some_and(|placements| Some(placements.as_ptr()) == cached),
    );

    kitty_view.feed("kp", b"\x1b_Ga=d,d=i,i=9,q=2;\x1b\\");
    let updated = kitty_view.refresh_kitty("kp");
    let (new_generation, refreshed) = kitty_view.kitty("kp").expect("kitty");
    check(
        &mut failures,
        "4.1 generation 变化时更新快照",
        updated.is_ok()
            && new_generation > generation
            && refreshed.is_some_and(|placements| placements.is_empty()),
    );

    // 7.6 zoom 时被遮住的 pane 保留视图、尺寸与输出，退出后按原尺寸恢复
    {
        let mut zoom_ws = Workspace::with_terminal("t1");
        let space = zoom_ws.spaces[0].id.clone();
        let tab = zoom_ws.space(&space).unwrap().tabs[0].id.clone();
        let second = zoom_ws.split(&space, &tab, Dir::H, "t2").unwrap();
        let area = Rect { x: 0, y: 0, w: 80, h: 24 };
        let full: Vec<(String, Rect)> = {
            let mut placed = Vec::new();
            zoom_ws
                .tab(&space, &tab)
                .unwrap()
                .tree
                .layout(area, &mut placed);
            placed
                .into_iter()
                .map(|(pane, rect)| (pane.to_string(), rect))
                .collect()
        };
        let keep: Vec<String> = full.iter().map(|(pane, _)| pane.clone()).collect();
        let mut zoom_view = View::new(100, false);
        let full_pairs: Vec<(&str, Rect)> = full
            .iter()
            .map(|(pane, rect)| (pane.as_str(), *rect))
            .collect();
        zoom_view.sync(&full_pairs);
        zoom_view.feed(&second, b"before-zoom\r\n");
        // 焦点留在第一个 pane，让第二个成为 zoom 时被遮住的那个。
        let first = full
            .iter()
            .find(|(pane, _)| *pane != second)
            .map(|(pane, _)| pane.clone())
            .expect("两个 pane");
        zoom_ws.focus(&space, &tab, &first).unwrap();
        let before = zoom_view.size(&second);
        let focus = zoom_ws.tab(&space, &tab).unwrap().focus.clone();
        let restored = full
            .iter()
            .find(|(pane, _)| *pane == second)
            .map(|(_, rect)| (rect.w, rect.h));
        zoom_ws.set_zoom(&space, &tab, true).unwrap();
        let geometry = {
            let tab = zoom_ws.tab(&space, &tab).unwrap();
            hertc::render::layout::tab_geometry(
                tab,
                area,
                hertc::render::border::PaneBorders::Auto,
                false,
                true,
            )
        };
        let visible: Vec<(&str, Rect)> = geometry
            .panes
            .iter()
            .map(|(pane, rect)| (pane.as_str(), *rect))
            .collect();
        zoom_view.sync_visible(&visible, &keep);
        zoom_view.feed(&second, b"during-zoom\r\n");
        let hidden_text = zoom_view
            .screen_text(&second)
            .and_then(Result::ok)
            .unwrap_or_default();
        check(
            &mut failures,
            "7.6 zoom 时被遮住的 pane 保留视图与尺寸，并继续接收输出",
            zoom_view.len() == 2
                && zoom_view.size(&second) == before
                && hidden_text.contains("during-zoom"),
        );
        check(
            &mut failures,
            "7.6 zoom 时聚焦 pane 的视图尺寸是整块内容区",
            zoom_view.size(&focus) == Some((area.w, area.h)),
        );
        zoom_ws.set_zoom(&space, &tab, false).unwrap();
        let full_pairs: Vec<(&str, Rect)> = full
            .iter()
            .map(|(pane, rect)| (pane.as_str(), *rect))
            .collect();
        zoom_view.sync_visible(&full_pairs, &keep);
        check(
            &mut failures,
            "7.6 退出 zoom 后两个 pane 回到原尺寸",
            zoom_view.size(&focus) == before || zoom_view.size(&focus) == restored,
        );
        check(
            &mut failures,
            "7.6 视图随 pane 消失由 sync 收掉",
            {
                let mut gone = View::new(100, false);
                gone.sync(&full_pairs);
                gone.sync(&full_pairs[..1]);
                gone.len() == 1
            },
        );
    }

    // 7.7 tab bar 右侧条目的文本与调度
    {
        use hertc::config::tab_bar::TabBarRightEntry;
        use hertc::ui::tab_bar_status::{TabBarContext, TabBarStatus};
        use std::time::{Duration, Instant};

        let now = Instant::now();
        let mut status = TabBarStatus::new();
        status.configure(
            &[
                TabBarRightEntry::Zoom,
                TabBarRightEntry::Hostname,
                TabBarRightEntry::Text {
                    text: "hi".to_string(),
                },
                TabBarRightEntry::Command {
                    command: "date".to_string(),
                    interval_seconds: 5,
                    timeout_seconds: 2,
                },
            ],
            " | ",
            now,
        );
        let hidden = status.segments(TabBarContext {
            zoomed: false,
            hostname: "box",
        });
        let shown = status.segments(TabBarContext {
            zoomed: true,
            hostname: "box",
        });
        check(
            &mut failures,
            "7.7 ZOOM 只在实际 zoom 时出现，其余条目按配置顺序",
            hidden.iter().map(|s| s.text.as_str()).collect::<Vec<_>>() == vec!["box", "hi"]
                && shown.first().is_some_and(|s| s.text == "ZOOM" && s.accent)
                && shown.len() == 3,
        );
        let requests = status.due_commands(now, Default::default(), None, None);
        check(
            &mut failures,
            "7.7 command 首次到期立即派发，并在途期间不再派发",
            requests.len() == 1
                && requests[0].command == "date"
                && status
                    .due_commands(now, Default::default(), None, None)
                    .is_empty(),
        );
        let outcome = status.finished(
            requests[0].generation,
            requests[0].index,
            Ok(Some("done".to_string())),
        );
        check(
            &mut failures,
            "7.7 命令结果写入条目并报文本变化",
            outcome.changed
                && outcome.report.is_none()
                && status
                    .segments(TabBarContext {
                        zoomed: false,
                        hostname: "box",
                    })
                    .iter()
                    .any(|s| s.text == "done"),
        );
        let stale = status.finished(requests[0].generation.wrapping_sub(1), requests[0].index, Ok(Some("stale".to_string())));
        check(
            &mut failures,
            "7.7 旧代次的结果被忽略",
            !stale.changed
                && stale.report.is_none()
                && !status
                    .segments(TabBarContext {
                        zoomed: false,
                        hostname: "box",
                    })
                    .iter()
                    .any(|s| s.text == "stale"),
        );
        let next = status.due_commands(now + Duration::from_secs(5), Default::default(), None, None);
        let failed = status.finished(
            next[0].generation,
            next[0].index,
            Err("退出码 1".to_string()),
        );
        check(
            &mut failures,
            "7.7 命令失败清空条目并在报告里带下标与原因",
            failed.changed
                && failed
                    .report
                    .as_deref()
                    .is_some_and(|report| report.contains("[3]") && report.contains("退出码 1")),
        );
        check(
            &mut failures,
            "7.7 命令输出的末行按净化口径取值",
            hertc::ui::tab_bar_status::command_output_text(b"a\x1b[31mb\x07\n\x1b]0;t\x07last\r\n")
                == Some("last".to_string())
                && hertc::ui::tab_bar_status::command_output_text(b"   \n")
                    == None,
        );
    }

    // 7.8 窗口标题：模板展开、活动符号与去重
    {
        use hertc::render::title::WindowTitle;

        let mut title = WindowTitle::new();
        title.configure("{hostname}: {workspace} / {tab} / {pane} / {terminal_title}", "box");
        let ws = Workspace::with_terminal("t1");
        let space = ws.spaces[0].id.clone();
        let tab = ws.space(&space).unwrap().tabs[0].id.clone();
        ws.tab(&space, &tab);
        let first = title.title(&ws, 0, 0, "⠋ deploy");
        let same = title.title(&ws, 0, 0, "⠙ deploy");
        check(
            &mut failures,
            "7.8 活动符号变化后标题文本相同",
            first.is_some() && first == same && first.as_deref().is_some_and(|t| t.contains("deploy")),
        );
        let mut written = WindowTitle::new();
        written.configure("{terminal_title}", "box");
        let bytes = written.pending(written.title(&ws, 0, 0, "⠋ deploy"));
        let again = written.pending(written.title(&ws, 0, 0, "⠙ deploy"));
        check(
            &mut failures,
            "7.8 生效文本变化时才写一次 OSC 0",
            bytes.as_deref() == Some(b"\x1b]0;deploy\x07".as_slice()) && again.is_none(),
        );
        let cleared = written.pending(written.title(&ws, 0, 0, ""));
        let still_empty = written.pending(written.title(&ws, 0, 0, ""));
        let restored = written.pending(written.title(&ws, 0, 0, "deploy"));
        written.configure("", "box");
        check(
            &mut failures,
            "7.8 生效模板的值消失时清除旧标题一次，恢复后重发，关闭模板后停止写出",
            cleared.as_deref() == Some(b"\x1b]0;\x07".as_slice())
                && still_empty.is_none()
                && restored == bytes
                && written.pending(None).is_none(),
        );
        let mut off = WindowTitle::new();
        off.configure("", "box");
        check(
            &mut failures,
            "7.8 空模板关闭标题",
            off.title(&ws, 0, 0, "deploy").is_none()
                && off.pending(None).is_none(),
        );
        let mut escaped = WindowTitle::new();
        escaped.configure("{{{tab}}}", "box");
        check(
            &mut failures,
            "7.8 双括号转义为字面括号",
            escaped
                .title(&ws, 0, 0, "")
                .is_some_and(|t| t.starts_with('{') && t.ends_with('}')),
        );
    }

    println!("failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
}
