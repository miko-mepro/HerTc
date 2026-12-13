//! 验证 help 浮层：分组顺序与内容、索引合并、过滤与折行布局。

use hertc::input::keys::KeyMap;
use hertc::overlay::help::{self, HelpGroup};
use hertc::render::theme::Palette;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::Span;
use ratatui::widgets::Widget;

fn check(failures: &mut u32, what: &str, ok: bool) {
    println!("{} {what}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *failures += 1;
    }
}

fn overrides(items: &[(&str, &[&str])]) -> Vec<(String, Vec<String>)> {
    items
        .iter()
        .map(|(name, values)| {
            (
                name.to_string(),
                values.iter().map(|value| value.to_string()).collect(),
            )
        })
        .collect()
}

fn key_of<'a>(groups: &'a [HelpGroup], label: &str) -> Option<&'a str> {
    groups
        .iter()
        .flat_map(|group| group.entries.iter())
        .find(|(_, entry_label)| *entry_label == label)
        .map(|(key, _)| key.as_str())
}

fn display_width(text: &str) -> usize {
    Span::raw(text).width()
}

fn compact(text: &str) -> String {
    text.chars().filter(|character| !character.is_whitespace()).collect()
}

fn rendered_lines(map: &KeyMap, query: &str, width: u16) -> Vec<String> {
    let paragraph = help::paragraph(map, query, &Palette::default());
    let height = u16::try_from(paragraph.line_count(width)).unwrap();
    let area = Rect::new(0, 0, width, height);
    let mut buffer = Buffer::empty(area);
    paragraph.render(area, &mut buffer);
    (0..height).map(|y| {
        (0..width).map(|x| buffer[(x, y)].symbol()).collect::<String>().trim_end().to_owned()
    }).collect()
}

fn main() {
    let mut failures = 0;

    // 3.1 / 3.2 分组顺序与标题
    let map = KeyMap::defaults();
    let groups = help::groups(&map);
    check(
        &mut failures,
        "3.1 分组顺序为 global、navigation、workspaces / tabs、panes",
        groups.iter().map(|group| group.title).collect::<Vec<_>>()
            == vec!["global", "navigation", "workspaces / tabs", "panes"],
    );

    // global 首行是全部前缀键与说明 prefix mode
    let first = groups[0].entries.first().expect("global 首行");
    check(
        &mut failures,
        "3.2 global 首行含默认前缀 ctrl+b 与 prefix mode",
        first.0.contains("ctrl+b") && first.1 == "prefix mode",
    );
    check(
        &mut failures,
        "3.2 global 含 keybinds 且默认键为 prefix+?",
        key_of(&groups, "keybinds") == Some("prefix+?"),
    );

    // Navigator 使用当前键位表的绑定。
    let labels = groups
        .iter()
        .flat_map(|group| group.entries.iter())
        .map(|(_, label)| label.clone())
        .collect::<Vec<_>>();
    check(
        &mut failures,
        "3.2 session navigator 显示缺省 prefix+g",
        key_of(&groups, "session navigator") == Some("prefix+g"),
    );
    check(
        &mut failures,
        "1.3 copy mode 出现在 panes 组并带默认键",
        labels.iter().any(|label| label == "copy mode")
            && key_of(&groups, "copy mode") == Some("prefix+["),
    );

    // 空绑定显示 unset
    let empty = KeyMap::with_overrides(&overrides(&[("detach", &[])]));
    let empty_groups = help::groups(&empty);
    check(
        &mut failures,
        "3.2 覆盖为空绑定的动作键列显示 unset",
        key_of(&empty_groups, "detach") == Some("unset"),
    );

    // switch_tab 默认合并成 1..9，未绑定的 switch_workspace 显示 unset
    check(
        &mut failures,
        "3.2 默认 switch_tab 合并为 prefix+1..9",
        key_of(&groups, "switch tab 1-9") == Some("prefix+1..9"),
    );
    check(
        &mut failures,
        "3.2 无绑定的 switch_workspace 显示 unset",
        key_of(&groups, "switch workspace 1-9") == Some("unset"),
    );
    let changed = KeyMap::with_overrides(&overrides(&[(
        "switch_tab",
        &["prefix+alt+1..9"],
    )]));
    let changed_groups = help::groups(&changed);
    check(
        &mut failures,
        "3.2 switch_tab 覆盖后按新前缀合并",
        key_of(&changed_groups, "switch tab 1-9") == Some("prefix+alt+1..9"),
    );
    let partial = KeyMap::with_overrides(&overrides(&[("new_tab", &["prefix+3"])]));
    let partial_groups = help::groups(&partial);
    let partial_key = key_of(&partial_groups, "switch tab 1-9").expect("switch tab 行");
    check(
        &mut failures,
        "3.2 索引不连续时逐个列出实际标签",
        partial_key.contains(" / ")
            && !partial_key.contains("1..9")
            && partial_key.contains("prefix+1")
            && partial_key.contains("prefix+2")
            && partial_key.contains("prefix+4")
            && partial_key.contains("prefix+9"),
    );

    // 3.2 过滤
    let filtered = help::filter(help::groups(&map), "pane");
    check(
        &mut failures,
        "3.2 filter pane 保留 navigation 的 cycle pane 与 panes 中的匹配条目",
        filtered.iter().map(|group| group.title).collect::<Vec<_>>() == ["navigation", "panes"]
            && filtered.iter().flat_map(|group| &group.entries).all(|(key, label)| {
                key.to_lowercase().contains("pane") || label.to_lowercase().contains("pane")
            }),
    );
    let upper = help::filter(help::groups(&map), "PANE");
    check(
        &mut failures,
        "3.2 filter 大小写不敏感",
        upper.len() == filtered.len()
            && upper[0].entries.len() == filtered[0].entries.len(),
    );
    check(
        &mut failures,
        "3.2 filter zzz 无命中",
        help::filter(help::groups(&map), "zzz").is_empty(),
    );

    // 3.3 布局
    let none = rendered_lines(&map, "zzz", 40);
    check(
        &mut failures,
        "3.3 无命中文本",
        none == [" no matching keybinds"],
    );

    for width in [24u16, 40, 80] {
        let lines = rendered_lines(&map, "", width);
        let plain = help::layout(&map, "prefix mode", width);
        check(
            &mut failures,
            &format!("3.3 宽度 {width} 时每行不超宽"),
            lines.iter()
                .all(|line| display_width(line) <= width as usize)
                && plain.total_rows == 2
                && plain.lines == ["global", "ctrl+b  prefix mode"],
        );
        check(
            &mut failures,
            &format!("3.3 宽度 {width} 时显示末条目与组间空行"),
            lines.last().is_some_and(String::is_empty) && compact(&lines.concat()).contains("lastpane"),
        );
    }

    // 折行后不丢字：去掉空白后应与未折行的分组内容一致
    let narrow = rendered_lines(&map, "", 24);
    let mut expected = String::new();
    for group in help::groups(&map) {
        expected.push_str(group.title);
        for (key, label) in group.entries {
            expected.push_str(&key);
            expected.push_str(&label);
        }
    }
    check(
        &mut failures,
        "3.3 折行后说明不丢字",
        compact(&narrow.concat()) == compact(&expected),
    );
    check(
        &mut failures,
        "3.3 窄宽度确实产生折行",
        narrow.len() > help::groups(&map).len() * 2,
    );

    // 3.4 浮层键位：搜索态、滚动与关闭
    {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use hertc::overlay::overlay::{Overlay, OverlayOutcome};

        let press = |overlay: &mut Overlay, code: KeyCode| {
            overlay.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
        };
        let press_ctrl = |overlay: &mut Overlay, character: char| {
            overlay.handle_key(KeyEvent::new(
                KeyCode::Char(character),
                KeyModifiers::CONTROL,
            ))
        };
        let query = |overlay: &Overlay| {
            overlay
                .help_query()
                .map(|input| input.value().to_string())
                .unwrap_or_default()
        };

        let mut help = Overlay::help();
        help.set_help_geometry(50, 16);
        check(
            &mut failures,
            "3.4 非搜索态 / 进入搜索",
            press(&mut help, KeyCode::Char('/')) == OverlayOutcome::None
                && help.help_search_focused(),
        );
        for character in "pane".chars() {
            press(&mut help, KeyCode::Char(character));
        }
        check(
            &mut failures,
            "3.4 搜索态输入写入查询",
            query(&help) == "pane",
        );
        press(&mut help, KeyCode::Backspace);
        check(
            &mut failures,
            "3.4 搜索态退格改查询",
            query(&help) == "pan",
        );

        for _ in 0..3 {
            press(&mut help, KeyCode::Char('j'));
        }
        check(
            &mut failures,
            "3.4 搜索态 j 不滚动正文",
            help.help_scroll() == 0,
        );
        press_ctrl(&mut help, 'n');
        press_ctrl(&mut help, 'n');
        check(
            &mut failures,
            "3.4 搜索态 ctrl+n 滚动正文",
            help.help_scroll() == 2,
        );
        press_ctrl(&mut help, 'p');
        check(
            &mut failures,
            "3.4 搜索态 ctrl+p 回滚一行",
            help.help_scroll() == 1,
        );

        press(&mut help, KeyCode::Esc);
        check(
            &mut failures,
            "3.4 搜索态 esc 退出搜索并清空",
            !help.help_search_focused() && query(&help).is_empty() && help.help_scroll() == 0,
        );
        press(&mut help, KeyCode::Char('/'));
        press(&mut help, KeyCode::Char('z'));
        check(
            &mut failures,
            "3.4 查询变化把滚动归零",
            help.help_scroll() == 0 && query(&help) == "z",
        );
        check(
            &mut failures,
            "3.4 搜索态 enter 关闭浮层",
            press(&mut help, KeyCode::Enter) == OverlayOutcome::Close,
        );

        let mut help = Overlay::help();
        help.set_help_geometry(10, 16);
        press(&mut help, KeyCode::Char('j'));
        press(&mut help, KeyCode::Down);
        check(
            &mut failures,
            "3.4 j 与下方向键向下滚动",
            help.help_scroll() == 2,
        );
        press(&mut help, KeyCode::Char('k'));
        press(&mut help, KeyCode::Up);
        press(&mut help, KeyCode::Char('k'));
        check(
            &mut failures,
            "3.4 k 与上方向键在顶部夹住",
            help.help_scroll() == 0,
        );
        press(&mut help, KeyCode::PageDown);
        check(
            &mut failures,
            "3.4 pagedown 滚动 8 行",
            help.help_scroll() == 8,
        );
        press(&mut help, KeyCode::PageDown);
        check(
            &mut failures,
            "3.4 pagedown 按上限夹住",
            help.help_scroll() == 10,
        );
        press(&mut help, KeyCode::PageUp);
        check(
            &mut failures,
            "3.4 pageup 滚动 8 行",
            help.help_scroll() == 2,
        );
        press(&mut help, KeyCode::End);
        check(
            &mut failures,
            "3.4 end 跳到最大滚动",
            help.help_scroll() == 10,
        );
        press(&mut help, KeyCode::Home);
        check(
            &mut failures,
            "3.4 home 回到顶部",
            help.help_scroll() == 0,
        );
        press(&mut help, KeyCode::End);
        help.set_help_geometry(4, 16);
        check(
            &mut failures,
            "3.4 上限收紧时滚动跟着夹住",
            help.help_scroll() == 4,
        );
        check(
            &mut failures,
            "3.4 esc、enter 与 ? 都关闭浮层",
            press(&mut Overlay::help(), KeyCode::Esc) == OverlayOutcome::Close
                && press(&mut Overlay::help(), KeyCode::Enter) == OverlayOutcome::Close
                && press(&mut Overlay::help(), KeyCode::Char('?')) == OverlayOutcome::Close,
        );
    }

    println!("failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
}
