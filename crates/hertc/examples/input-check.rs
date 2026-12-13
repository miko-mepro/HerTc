//! 验证输入：键位表默认绑定与覆盖、冲突诊断、模式路由、鼠标命中与拖拽、粘贴、输入模式协商。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use hertc::config::{CommandEntry, CommandKind};
use hertc::input::keys::{Action, Combo, KeyMap, Trigger};
use hertc::input::modes::Mode;
use hertc::input::navigate::{Confirm, NavEntry, Navigate};
use hertc::input::route::{NavigateKey, Routed, Router};
use hertc::input::{mouse, paste, scroll};
use hertc::integration::{Status, Target};
use hertc::overlay::integration::Row;
use hertc::overlay::overlay::{Overlay, OverlayOutcome};
use hertc::overlay::slot::Overlays;
use hertc::runtime::View;
use hertc::workspace::model::Rect as PaneRect;
use hertc::render::scrollbar;
use hertc::render::vt::PaneVt;
use hertc::workspace::model::{Dir, Rect, Workspace};
use hc_vt::{
    Action as KeyAction, Key, KeyInput, Mods, MouseAction, MouseButton, MouseInput, MousePosition,
};

fn check(failures: &mut u32, what: &str, ok: bool) {
    println!("{} {what}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *failures += 1;
    }
}

fn key(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, mods)
}

/// 全部动作名，与 `Action::name` 一一对应。
const ACTION_NAMES: &[&str] = &[
    "focus_pane_left",
    "focus_pane_down",
    "focus_pane_up",
    "focus_pane_right",
    "previous_workspace",
    "next_workspace",
    "switch_workspace",
    "focus_agent",
    "new_workspace",
    "rename_workspace",
    "close_workspace",
    "new_tab",
    "rename_tab",
    "previous_tab",
    "next_tab",
    "move_tab_previous",
    "move_tab_next",
    "switch_tab",
    "close_tab",
    "rename_pane",
    "swap_pane_left",
    "swap_pane_down",
    "swap_pane_up",
    "swap_pane_right",
    "cycle_pane_next",
    "cycle_pane_previous",
    "split_vertical",
    "split_horizontal",
    "close_pane",
    "zoom",
    "resize_mode",
    "resize_pane_left",
    "resize_pane_down",
    "resize_pane_up",
    "resize_pane_right",
    "last_pane",
    "previous_agent",
    "next_agent",
    "toggle_sidebar",
    "new_worktree",
    "open_worktree",
    "remove_worktree",
    "reload_config",
    "detach",
    "help",
    "copy_mode",
    "edit_scrollback",
    "workspace_picker",
    "goto",
    "open_notification_target",
    "settings",
];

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

fn prefix(combo: &str) -> Trigger {
    Trigger::Prefix(Combo::parse(combo).unwrap())
}

fn direct(combo: &str) -> Trigger {
    Trigger::Direct(Combo::parse(combo).unwrap())
}

fn main() {
    let mut failures = 0;

    // 1. 默认表逐项
    let map = KeyMap::defaults();
    check(
        &mut failures,
        "默认 focus_pane_left = prefix+h",
        map.action(prefix("h")) == Some(Action::FocusPaneLeft),
    );
    check(
        &mut failures,
        "默认 new_workspace = prefix+shift+n",
        map.action(prefix("shift+n")) == Some(Action::NewWorkspace),
    );
    check(
        &mut failures,
        "默认 close_tab = prefix+shift+x",
        map.action(prefix("shift+x")) == Some(Action::CloseTab),
    );
    check(
        &mut failures,
        "默认 close_workspace = prefix+shift+d",
        map.action(prefix("shift+d")) == Some(Action::CloseWorkspace),
    );
    check(
        &mut failures,
        "默认 rename_tab = prefix+shift+t",
        map.action(prefix("shift+t")) == Some(Action::RenameTab),
    );
    check(
        &mut failures,
        "默认 switch_tab 展开 1..9 九个索引",
        (1..=9).all(|index| {
            map.action(prefix(&index.to_string())) == Some(Action::SwitchTab(index))
        }) && map
            .bindings()
            .keys()
            .filter(|action| matches!(action, Action::SwitchTab(_)))
            .count()
            == 9,
    );
    check(
        &mut failures,
        "默认 switch_tab 第 1 与第 9 个绑定存在",
        map.bindings().get(&Action::SwitchTab(1)).is_some()
            && map.bindings().get(&Action::SwitchTab(9)).is_some(),
    );
    check(
        &mut failures,
        "默认 split_vertical = prefix+v",
        map.action(prefix("v")) == Some(Action::SplitVertical),
    );
    check(
        &mut failures,
        "默认 split_horizontal = prefix+minus",
        map.action(prefix("minus")) == Some(Action::SplitHorizontal),
    );
    check(
        &mut failures,
        "默认 close_pane = prefix+x",
        map.action(prefix("x")) == Some(Action::ClosePane),
    );
    check(
        &mut failures,
        "默认 toggle_sidebar = prefix+b",
        map.action(prefix("b")) == Some(Action::ToggleSidebar),
    );
    check(
        &mut failures,
        "默认 detach = prefix+q",
        map.action(prefix("q")) == Some(Action::Detach),
    );
    check(
        &mut failures,
        "默认 open_worktree 与 remove_worktree 为空",
        map.bindings().get(&Action::OpenWorktree).is_none()
            && map.bindings().get(&Action::RemoveWorktree).is_none(),
    );
    check(
        &mut failures,
        "默认表无诊断",
        map.diagnostics().is_empty(),
    );

    // 2. 值列表：一个动作写两个键位串时两个都触发
    let map = KeyMap::with_overrides(&overrides(&[(
        "new_tab",
        &["prefix+c", "ctrl+alt+t"],
    )]));
    check(
        &mut failures,
        "new_tab 值列表：prefix+c 与 ctrl+alt+t 都触发",
        map.action(prefix("c")) == Some(Action::NewTab)
            && map.action(direct("ctrl+alt+t")) == Some(Action::NewTab),
    );

    // 3. 直连写法：不带 prefix+ 的组合直接触发
    let mut router = Router::new(map);
    check(
        &mut failures,
        "直连 ctrl+alt+t 直接触发 new_tab",
        router.press(key(
            KeyCode::Char('t'),
            KeyModifiers::CONTROL | KeyModifiers::ALT,
        )) == Routed::Action(Action::NewTab),
    );
    check(
        &mut failures,
        "直连触发不需要前缀等待态",
        !router.waiting_prefix(),
    );

    // 4. 范围写法
    let map = KeyMap::with_overrides(&overrides(&[(
        "switch_workspace",
        &["prefix+shift+1..9"],
    )]));
    check(
        &mut failures,
        "switch_workspace 范围写法展开 1..9 九个绑定",
        (1..=9).all(|index| {
            map.action(prefix(&format!("shift+{index}"))) == Some(Action::SwitchWorkspace(index))
        }) && map
            .bindings()
            .keys()
            .filter(|action| matches!(action, Action::SwitchWorkspace(_)))
            .count()
            == 9,
    );
    check(
        &mut failures,
        "switch_workspace 第 1 与第 9 个绑定存在",
        map.bindings().get(&Action::SwitchWorkspace(1)).is_some()
            && map.bindings().get(&Action::SwitchWorkspace(9)).is_some(),
    );

    // 5. prefix 可以是列表
    let map = KeyMap::with_overrides(&overrides(&[("prefix", &["ctrl+b", "ctrl+g"])]));
    check(
        &mut failures,
        "prefix 列表同时保留 ctrl+b 与 ctrl+g",
        map.prefixes()
            == [Combo::parse("ctrl+b").unwrap(), Combo::parse("ctrl+g").unwrap()],
    );
    let prefix_map = KeyMap::with_overrides(&overrides(&[("prefix", &["ctrl+b", "ctrl+g"])]));
    let mut router = Router::new(prefix_map);
    let first = router.press(key(KeyCode::Char('b'), KeyModifiers::CONTROL));
    let first_waiting = router.waiting_prefix();
    let cancelled = router.press(key(KeyCode::Esc, KeyModifiers::NONE));
    let second = router.press(key(KeyCode::Char('g'), KeyModifiers::CONTROL));
    check(
        &mut failures,
        "prefix 列表：ctrl+b 进入前缀模式",
        first == Routed::Ignored && first_waiting,
    );
    check(
        &mut failures,
        "prefix 列表：ctrl+g 进入前缀模式",
        cancelled == Routed::Ignored && second == Routed::Ignored && router.waiting_prefix(),
    );

    // 6. 冲突：同一组合不触发任何动作
    let map = KeyMap::with_overrides(&overrides(&[
        ("new_tab", &["ctrl+y"]),
        ("close_tab", &["ctrl+y"]),
    ]));
    check(
        &mut failures,
        "冲突组合被诊断",
        map.diagnostics().iter().any(|line| line.contains("ctrl+y")),
    );
    check(
        &mut failures,
        "冲突组合不触发任何动作",
        map.action(direct("ctrl+y")).is_none(),
    );

    // 1.3 copy_mode 动作名与默认键
    let map = KeyMap::defaults();
    check(
        &mut failures,
        "1.3 copy_mode 解析为 Action::CopyMode 且默认键 prefix+[",
        hertc::input::keys::parse_action("copy_mode") == Some(Action::CopyMode)
            && map.action(prefix("[")) == Some(Action::CopyMode)
            && map.label_of(Action::CopyMode).as_deref() == Some("prefix+["),
    );
    check(
        &mut failures,
        "1.3 copy_mode 不再报尚未实现",
        !KeyMap::with_overrides(&overrides(&[("copy_mode", &["prefix+["])]))
            .diagnostics()
            .iter()
            .any(|line| line.contains("尚未实现")),
    );

    // 1.3 五个新动作与默认键
    let map = KeyMap::defaults();
    check(
        &mut failures,
        "1.3 动作名共 51 个",
        ACTION_NAMES.len() == 51
            && ACTION_NAMES.iter().all(|name| {
                hertc::input::keys::parse_action(name).is_some()
                    || KeyMap::with_overrides(&overrides(&[(name, &[])])).diagnostics().is_empty()
            }),
    );
    check(
        &mut failures,
        "1.3 workspace_picker 缺省 prefix+w",
        hertc::input::keys::parse_action("workspace_picker") == Some(Action::WorkspacePicker)
            && map.action(prefix("w")) == Some(Action::WorkspacePicker),
    );
    check(
        &mut failures,
        "1.3 edit_scrollback 缺省 prefix+e",
        hertc::input::keys::parse_action("edit_scrollback") == Some(Action::EditScrollback)
            && map.action(prefix("e")) == Some(Action::EditScrollback),
    );
    check(
        &mut failures,
        "1.3 agent 三个动作缺省不绑键",
        hertc::input::keys::parse_action("previous_agent") == Some(Action::PreviousAgent)
            && hertc::input::keys::parse_action("next_agent") == Some(Action::NextAgent)
            && map.label_of(Action::PreviousAgent).is_none()
            && map.label_of(Action::NextAgent).is_none()
            && map.label_of(Action::FocusAgent(1)).is_none(),
    );
    let map = KeyMap::with_overrides(&overrides(&[
        ("switch_tab", &[]),
        ("focus_agent", &["prefix+1..9"]),
    ]));
    check(
        &mut failures,
        "1.3 focus_agent 支持 1..9 展开",
        map.action(prefix("3")) == Some(Action::FocusAgent(3))
            && map.action(prefix("9")) == Some(Action::FocusAgent(9)),
    );
    let default_map = KeyMap::defaults();
    let map = KeyMap::with_overrides(&overrides(&[("goto", &["prefix+shift+e"])]));
    let unset = KeyMap::with_overrides(&overrides(&[("goto", &["unset"])]));
    check(
        &mut failures,
        "1.3 goto 缺省 prefix+g，支持覆盖与 unset",
        default_map.action(prefix("g")) == Some(Action::OpenNavigator)
            && map.action(prefix("shift+e")) == Some(Action::OpenNavigator)
            && map.action(prefix("g")).is_none()
            && unset.action(prefix("g")).is_none()
            && map.diagnostics().is_empty()
            && unset.diagnostics().is_empty(),
    );

    // 1.4 导航模式
    let mut router = Router::new(KeyMap::defaults());
    router.press(key(KeyCode::Char('b'), KeyModifiers::CONTROL));
    check(
        &mut failures,
        "1.4 prefix+w 触发 workspace_picker",
        router.press(key(KeyCode::Char('w'), KeyModifiers::NONE))
            == Routed::Action(Action::WorkspacePicker),
    );
    let spaces = vec!["s1".to_string(), "s2".to_string(), "s3".to_string()];
    let mut state = Navigate::enter(NavEntry::Space("s1".to_string()));
    check(
        &mut failures,
        "1.4 进入时选中当前 space",
        state.selected() == Some("s1"),
    );
    state.move_space(&spaces, true, false);
    state.move_space(&spaces, true, false);
    check(
        &mut failures,
        "1.4 逐个预览到第 3 个 space",
        state.selected() == Some("s3"),
    );
    state.move_space(&spaces, true, false);
    check(
        &mut failures,
        "1.4 移动回绕到第 1 个 space",
        state.selected() == Some("s1"),
    );
    state.move_space(&spaces, false, false);
    check(
        &mut failures,
        "1.4 反向移动回绕到最后一个 space",
        state.selected() == Some("s3"),
    );
    check(
        &mut failures,
        "1.4 确认时选中项仍有效则切到该 space",
        state.confirm(|entry| entry.space().is_some_and(|id| spaces.iter().any(|item| item == id)))
            == Confirm::Accept(NavEntry::Space("s3".to_string())),
    );
    check(
        &mut failures,
        "2.6 选中 space 已被删除时确认报失效并保留选择",
        state.confirm(|entry| entry.space() != Some("s3")) == Confirm::Stale
            && state.selected() == Some("s3"),
    );
    state.move_space(&spaces[..1], false, false);
    check(
        &mut failures,
        "2.6 目标失效后可预览当前唯一可用的 space",
        state.selected() == Some("s1"),
    );
    let command = |key: &str| CommandEntry {
        key: key.to_owned(),
        command: "true".to_string(),
        kind: CommandKind::Shell,
        description: None,
        width: None,
        height: None,
    };
    let router = Router::new(KeyMap::with_commands(
        &overrides(&[
            ("navigate_pane_left", &["2", "tab", "right"]),
            ("navigate_pane_down", &["down", "enter"]),
            ("switch_workspace", &["prefix+shift+1..9"]),
        ]),
        &[command("prefix+!"), command("prefix+ctrl+[")],
    ));
    let plain = |code| router.navigate(key(code, KeyModifiers::NONE), true);
    let binding = |action| NavigateKey::Binding(Routed::Action(action));
    check(
        &mut failures,
        "2.6 space 预览、确认、数字和固定 pane 动作优先于配置的 pane 方向",
        plain(KeyCode::Down) == NavigateKey::Preview { forward: true }
            && plain(KeyCode::Enter) == NavigateKey::Confirm
            && plain(KeyCode::Char('2')) == binding(Action::SwitchWorkspace(2))
            && plain(KeyCode::Tab) == binding(Action::CyclePaneNext)
            && router.navigate(key(KeyCode::Tab, KeyModifiers::SHIFT), true)
                == binding(Action::CyclePanePrevious)
            && plain(KeyCode::Right) == NavigateKey::FocusPane(Action::FocusPaneRight),
    );
    check(
        &mut failures,
        "2.6 方向保留 Navigate，前缀动作和自定义命令交给普通派发",
        plain(KeyCode::Char('k')) == NavigateKey::FocusPane(Action::FocusPaneUp)
            && plain(KeyCode::Char('c')) == binding(Action::NewTab)
            && plain(KeyCode::Char('!')) == NavigateKey::Binding(Routed::Command(0))
            && plain(KeyCode::Char('@')) == binding(Action::SwitchWorkspace(2))
            && plain(KeyCode::Char('h')) == NavigateKey::Ignored,
    );
    let ctrl_bracket = key(KeyCode::Char('['), KeyModifiers::CONTROL);
    let defaults = Router::new(KeyMap::defaults());
    check(
        &mut failures,
        "2.6 Ctrl+[ 先匹配绑定，Esc 和前缀键直接取消",
        router.navigate(ctrl_bracket, true) == NavigateKey::Binding(Routed::Command(1))
            && defaults.navigate(ctrl_bracket, true) == NavigateKey::Cancel
            && defaults.navigate(key(KeyCode::Char('['), KeyModifiers::CONTROL | KeyModifiers::SHIFT), true)
                == NavigateKey::Ignored
            && plain(KeyCode::Esc) == NavigateKey::Cancel
            && router.navigate(key(KeyCode::Char('b'), KeyModifiers::CONTROL), true) == NavigateKey::Cancel,
    );
    check(
        &mut failures,
        "2.6 预览失效时仍能移动、确认或取消",
        router.navigate(ctrl_bracket, false) == NavigateKey::Cancel
            && router.navigate(key(KeyCode::Char('2'), KeyModifiers::NONE), false) == NavigateKey::Unavailable
            && router.navigate(key(KeyCode::Up, KeyModifiers::NONE), false) == NavigateKey::Preview { forward: false }
            && router.navigate(key(KeyCode::Enter, KeyModifiers::NONE), false) == NavigateKey::Confirm,
    );

    // 7. help 动作、Shift 标点匹配、未实现动作名与未知动作名
    let map = KeyMap::defaults();
    check(
        &mut failures,
        "7 help 解析为 Action::Help 且默认键 prefix+?",
        hertc::input::keys::parse_action("help") == Some(Action::Help)
            && map.action(prefix("?")) == Some(Action::Help)
            && map.matches_action(Action::Help, key(KeyCode::Char('?'), KeyModifiers::SHIFT)),
    );
    let mut router = Router::new(KeyMap::defaults());
    router.press(key(KeyCode::Char('b'), KeyModifiers::CONTROL));
    check(
        &mut failures,
        "7 Shift+/ 触发 prefix+? 的 help",
        router.press(key(KeyCode::Char('?'), KeyModifiers::SHIFT)) == Routed::Action(Action::Help),
    );
    let mut router = Router::new(KeyMap::defaults());
    router.press(key(KeyCode::Char('b'), KeyModifiers::CONTROL));
    check(
        &mut failures,
        "7 不带修饰键的 ? 仍触发 help",
        router.press(key(KeyCode::Char('?'), KeyModifiers::NONE)) == Routed::Action(Action::Help),
    );
    let mut router = Router::new(KeyMap::defaults());
    router.press(key(KeyCode::Char('b'), KeyModifiers::CONTROL));
    check(
        &mut failures,
        "7 终端报未按 Shift 的 / 加 Shift 也触发 help",
        router.press(key(KeyCode::Char('/'), KeyModifiers::SHIFT))
            == Routed::Action(Action::Help),
    );
    let mut router = Router::new(KeyMap::defaults());
    router.press(key(KeyCode::Char('b'), KeyModifiers::CONTROL));
    check(
        &mut failures,
        "7 终端报未按 Shift 的 1 加 Shift 不触发 switch_tab",
        router.press(key(KeyCode::Char('1'), KeyModifiers::SHIFT)) == Routed::Ignored,
    );
    let mut router = Router::new(KeyMap::defaults());
    router.press(key(KeyCode::Char('b'), KeyModifiers::CONTROL));
    check(
        &mut failures,
        "7 Shift+1 不触发 prefix+1 的 switch_tab",
        KeyMap::defaults().action(prefix("1")) == Some(Action::SwitchTab(1))
            && router.press(key(KeyCode::Char('!'), KeyModifiers::SHIFT)) == Routed::Ignored,
    );
    let mut router = Router::new(KeyMap::defaults());
    router.press(key(KeyCode::Char('b'), KeyModifiers::CONTROL));
    check(
        &mut failures,
        "7 带 Shift 的 H 不触发 prefix+h",
        router.press(key(KeyCode::Char('H'), KeyModifiers::SHIFT))
            != Routed::Action(Action::FocusPaneLeft),
    );
    let map = KeyMap::with_overrides(&overrides(&[("help", &["prefix+ctrl+h"])]));
    check(
        &mut failures,
        "7 help = prefix+ctrl+h 覆盖默认键",
        map.action(prefix("ctrl+h")) == Some(Action::Help)
            && map.action(prefix("?")).is_none()
            && !map
                .diagnostics()
                .iter()
                .any(|line| line.contains("尚未实现")),
    );
    let map = KeyMap::with_overrides(&overrides(&[("clear_pane", &["prefix+h"])]));
    check(
        &mut failures,
        "7 clear_pane 报告缺少的 core 操作，原焦点键仍生效",
        map.action(prefix("h")) == Some(Action::FocusPaneLeft) && map.diagnostics()
            .iter()
            .any(|line| line.contains("keys.clear_pane") && line.contains("scrollback")),
    );
    let map = KeyMap::with_overrides(&overrides(&[("totally_unknown", &["prefix+h"])]));
    check(
        &mut failures,
        "totally_unknown 诊断包含「未知动作」",
        map.diagnostics()
            .iter()
            .any(|line| line.contains("未知动作")),
    );

    // 8. 前缀模式四分支
    let prefix_key = key(KeyCode::Char('b'), KeyModifiers::CONTROL);
    let mut router = Router::new(KeyMap::defaults());
    router.press(prefix_key);
    check(
        &mut failures,
        "前缀分支：Esc 取消等待态",
        router.press(key(KeyCode::Esc, KeyModifiers::NONE)) == Routed::Ignored
            && !router.waiting_prefix(),
    );

    let mut router = Router::new(KeyMap::defaults());
    router.press(prefix_key);
    check(
        &mut failures,
        "前缀分支：再按前缀键交给终端编码",
        router.press(prefix_key) == Routed::Key(prefix_key) && !router.waiting_prefix(),
    );

    let mut router = Router::new(KeyMap::defaults());
    router.press(prefix_key);
    check(
        &mut failures,
        "前缀分支：已绑定的第二键触发动作",
        router.press(key(KeyCode::Char('h'), KeyModifiers::NONE))
            == Routed::Action(Action::FocusPaneLeft),
    );

    let mut router = Router::new(KeyMap::defaults());
    router.press(prefix_key);
    check(
        &mut failures,
        "前缀分支：未绑定的第二键被忽略",
        router.map()
            .action(prefix("u"))
            .is_none()
            && router.press(key(KeyCode::Char('u'), KeyModifiers::NONE)) == Routed::Ignored
            && !router.waiting_prefix(),
    );

    // 9. 锁定模式与浮层模式
    let mut router = Router::new(KeyMap::defaults());
    router.stack_mut().push(Mode::Locked);
    check(
        &mut failures,
        "锁定模式前缀键原样送达",
        router.press(prefix_key) == Routed::Key(prefix_key) && !router.waiting_prefix(),
    );
    check(
        &mut failures,
        "锁定模式已绑定键原样送达",
        router.press(key(KeyCode::Char('h'), KeyModifiers::NONE))
            == Routed::Key(key(KeyCode::Char('h'), KeyModifiers::NONE)),
    );
    router.stack_mut().push(Mode::Overlay);
    check(
        &mut failures,
        "浮层持有焦点时按键不下传",
        router.press(key(KeyCode::Char('h'), KeyModifiers::NONE)) == Routed::Ignored,
    );

    // 10. 键位字符串的键名
    check(
        &mut failures,
        "键名 minus 解析为 '-'",
        Combo::parse("minus").unwrap().code == KeyCode::Char('-'),
    );
    let map = KeyMap::defaults();
    check(
        &mut failures,
        "prefix+tab 与 prefix+shift+tab 区分",
        map.action(prefix("tab")) == Some(Action::CyclePaneNext)
            && map.action(prefix("shift+tab")) == Some(Action::CyclePanePrevious)
            && Combo::parse("tab").unwrap() != Combo::parse("shift+tab").unwrap(),
    );
    let map = KeyMap::with_overrides(&overrides(&[("zoom", &["prefix++"])]));
    check(
        &mut failures,
        "prefix+加号 可用",
        map.action(prefix("+")) == Some(Action::Zoom),
    );

    // 2.1 / 3.2 调整动作与调整模式键位
    let map = KeyMap::defaults();
    check(
        &mut failures,
        "2.1 resize_pane_left 解析为对应动作",
        hertc::input::keys::parse_action("resize_pane_left")
            == Some(Action::ResizePaneLeft)
            && hertc::input::keys::parse_action("resize_pane_down")
                == Some(Action::ResizePaneDown)
            && hertc::input::keys::parse_action("resize_pane_up")
                == Some(Action::ResizePaneUp)
            && hertc::input::keys::parse_action("resize_pane_right")
                == Some(Action::ResizePaneRight),
    );
    check(
        &mut failures,
        "2.1 resize_pane_* 默认无绑定",
        map.bindings().get(&Action::ResizePaneLeft).is_none()
            && map.bindings().get(&Action::ResizePaneDown).is_none()
            && map.bindings().get(&Action::ResizePaneUp).is_none()
            && map.bindings().get(&Action::ResizePaneRight).is_none(),
    );
    let map = KeyMap::with_overrides(&overrides(&[(
        "resize_pane_left",
        &["prefix+left"],
    )]));
    check(
        &mut failures,
        "2.1 resize_pane_left = prefix+left 生效",
        map.action(prefix("left")) == Some(Action::ResizePaneLeft),
    );
    check(
        &mut failures,
        "4.2 last_pane 解析为对应动作且默认无绑定",
        hertc::input::keys::parse_action("last_pane") == Some(Action::LastPane)
            && KeyMap::defaults().bindings().get(&Action::LastPane).is_none(),
    );
    let map = KeyMap::with_overrides(&overrides(&[("last_pane", &["prefix+u"])]));
    check(
        &mut failures,
        "4.2 last_pane = prefix+u 生效",
        map.action(prefix("u")) == Some(Action::LastPane),
    );
    // 5.1 open_notification_target 动作名、默认键与覆盖
    let map = KeyMap::defaults();
    check(
        &mut failures,
        "5.1 open_notification_target 解析为对应动作且默认键 prefix+o",
        hertc::input::keys::parse_action("open_notification_target")
            == Some(Action::OpenNotificationTarget)
            && map.action(prefix("o")) == Some(Action::OpenNotificationTarget)
            && map.label_of(Action::OpenNotificationTarget).as_deref() == Some("prefix+o"),
    );
    check(
        &mut failures,
        "5.1 open_notification_target 不再报尚未实现",
        !KeyMap::with_overrides(&overrides(&[("open_notification_target", &["prefix+o"])]))
            .diagnostics()
            .iter()
            .any(|line| line.contains("尚未实现")),
    );
    let map = KeyMap::with_overrides(&overrides(&[(
        "open_notification_target",
        &["prefix+shift+o"],
    )]));
    check(
        &mut failures,
        "5.1 open_notification_target 改绑后旧键不再触发",
        map.action(prefix("shift+o")) == Some(Action::OpenNotificationTarget)
            && map.action(prefix("o")).is_none(),
    );
    let map = KeyMap::defaults();
    check(
        &mut failures,
        "3.2 resize_mode 默认 prefix+r",
        map.action(prefix("r")) == Some(Action::EnterResizeMode)
            && map.matches_action(Action::EnterResizeMode, key(KeyCode::Char('r'), KeyModifiers::NONE)),
    );
    let map = KeyMap::with_overrides(&overrides(&[("resize_mode", &["prefix+m"])]));
    check(
        &mut failures,
        "3.2 resize_mode 改绑后旧键不再触发",
        map.action(prefix("r")).is_none()
            && !map.matches_action(Action::EnterResizeMode, key(KeyCode::Char('r'), KeyModifiers::NONE))
            && map.matches_action(Action::EnterResizeMode, key(KeyCode::Char('m'), KeyModifiers::NONE)),
    );

    // 3.1 调整模式路由
    let mut router = Router::new(KeyMap::defaults());
    router.stack_mut().push(Mode::Resize);
    let resize_cases = [
        (KeyCode::Char('h'), Action::ResizePaneLeft),
        (KeyCode::Char('j'), Action::ResizePaneDown),
        (KeyCode::Char('k'), Action::ResizePaneUp),
        (KeyCode::Char('l'), Action::ResizePaneRight),
        (KeyCode::Left, Action::ResizePaneLeft),
        (KeyCode::Down, Action::ResizePaneDown),
        (KeyCode::Up, Action::ResizePaneUp),
        (KeyCode::Right, Action::ResizePaneRight),
    ];
    check(
        &mut failures,
        "3.1 调整模式下 hjkl 与方向键映射到 resize 动作",
        resize_cases
            .iter()
            .all(|(code, action)| router.press(key(*code, KeyModifiers::NONE)) == Routed::Action(*action)),
    );
    check(
        &mut failures,
        "3.1 调整模式下其余键被忽略且不下发",
        router.press(key(KeyCode::Char('x'), KeyModifiers::NONE)) == Routed::Ignored
            && router.stack().top() == Mode::Resize,
    );
    check(
        &mut failures,
        "3.1 esc 退出调整模式",
        router.press(key(KeyCode::Esc, KeyModifiers::NONE)) == Routed::Ignored
            && router.stack().top() == Mode::Normal,
    );
    let mut router = Router::new(KeyMap::defaults());
    router.stack_mut().push(Mode::Resize);
    check(
        &mut failures,
        "3.1 enter 退出调整模式",
        router.press(key(KeyCode::Enter, KeyModifiers::NONE)) == Routed::Ignored
            && router.stack().top() == Mode::Normal,
    );
    let mut router = Router::new(KeyMap::defaults());
    router.stack_mut().push(Mode::Resize);
    check(
        &mut failures,
        "3.1 resize_mode 键退出调整模式",
        router.press(key(KeyCode::Char('r'), KeyModifiers::NONE)) == Routed::Ignored
            && router.stack().top() == Mode::Normal,
    );
    let mut router = Router::new(KeyMap::with_overrides(&overrides(&[(
        "resize_mode",
        &["prefix+m"],
    )])));
    router.stack_mut().push(Mode::Resize);
    let old_key = router.press(key(KeyCode::Char('r'), KeyModifiers::NONE));
    let old_stays = router.stack().top() == Mode::Resize;
    check(
        &mut failures,
        "3.1 改绑后旧键不退出且新键退出",
        old_key == Routed::Ignored
            && old_stays
            && router.press(key(KeyCode::Char('m'), KeyModifiers::NONE)) == Routed::Ignored
            && router.stack().top() == Mode::Normal,
    );

    // 5.3 鼠标命中与分割线拖拽
    let mut ws = Workspace::with_terminal("t1");
    let space = ws.spaces[0].id.clone();
    let tab = ws.space(&space).unwrap().tabs[0].id.clone();
    ws.split(&space, &tab, Dir::H, "t2").unwrap();
    let area = Rect {
        x: 0,
        y: 0,
        w: 80,
        h: 24,
    };
    let tree = ws.tab(&space, &tab).unwrap().tree.clone();
    check(
        &mut failures,
        "5.3 点击命中右侧 pane",
        mouse::hit(&tree, area, 60, 5, false) == mouse::Hit::Pane("pane-2".to_string()),
    );
    let splitter = mouse::hit(&tree, area, 40, 5, false);
    check(
        &mut failures,
        "5.3 命中分割线",
        matches!(&splitter, mouse::Hit::Splitter { path, dir: Dir::H, line: 40 } if path.is_empty()),
    );
    if let mouse::Hit::Splitter { path, dir, .. } = splitter {
        let ratio = mouse::drag_ratio(area, dir, 50);
        ws.set_ratio(&space, &tab, &path, ratio).unwrap();
    }
    let mut layout = Vec::new();
    ws.tab(&space, &tab).unwrap().tree.layout(area, &mut layout);
    let first_width = layout
        .iter()
        .find(|(pane, _)| *pane == "pane-1")
        .map(|(_, rect)| rect.w)
        .unwrap_or(0);
    check(
        &mut failures,
        "5.3 拖拽改变相邻 pane 宽度",
        first_width == 50,
    );

    // 5.4 终端请求鼠标时转发
    let mut pane = PaneVt::new(20, 5, 100);
    pane.feed(b"\x1b[?1000h");
    check(&mut failures, "5.4 终端启用鼠标上报", pane.mouse_tracking());
    let bytes = pane
        .mouse(MouseInput {
            action: MouseAction::Press,
            button: Some(MouseButton::Left),
            mods: Mods::NONE,
            position: MousePosition::Cell { column: 3, row: 2 },
        })
        .expect("mouse encode");
    check(
        &mut failures,
        "5.4 点击被编码为终端鼠标序列",
        bytes.starts_with(b"\x1b[M") && !bytes.is_empty(),
    );

    // 5.5 粘贴
    let text = b"line1\nline2\nline3";
    check(
        &mut failures,
        "5.5 多行粘贴保留内容和行尾",
        paste::chunks(text, 8).concat() == text,
    );
    let text = vec![b'x'; 100];
    let chunks = paste::chunks(&text, 32);
    check(
        &mut failures,
        "5.5 超限分片顺序一致",
        chunks.len() == 4 && chunks.concat() == text,
    );

    // 5.6 输入模式协商
    let mut pane = PaneVt::new(20, 5, 100);
    pane.feed(b"\x1b[?2004h");
    let bracketed = pane.paste(b"hi\nthere").expect("paste");
    check(
        &mut failures,
        "5.6 括号粘贴格式",
        bracketed.starts_with(b"\x1b[200~") && bracketed.ends_with(b"\x1b[201~"),
    );
    let input = KeyInput {
        key: Key::Char('a'),
        mods: Mods::CTRL,
        action: KeyAction::Press,
    };
    let plain = pane.encode_key(&input).expect("key");
    pane.feed(b"\x1b[>1u");
    let extended = pane.encode_key(&input).expect("key");
    check(
        &mut failures,
        "5.6 扩展键盘协议后编码变化",
        plain != extended,
    );
    pane.feed(b"\x1b[>0u");
    let back = pane.encode_key(&input).expect("key");
    check(&mut failures, "5.6 切回后恢复普通编码", back == plain);


    // 5.1 滚动条那一列的命中
    let ws = Workspace::with_terminal("terminal-1");
    let space = ws.spaces[0].id.clone();
    let tab = ws.spaces[0].tabs[0].id.clone();
    let mut ws = ws;
    ws.split(&space, &tab, Dir::H, "terminal-2").expect("split");
    let tree = ws.tab(&space, &tab).unwrap().tree.clone();
    let area = PaneRect {
        x: 0,
        y: 0,
        w: 80,
        h: 24,
    };
    check(
        &mut failures,
        "5.1 左侧 pane 最右一列命中滚动条",
        matches!(
            mouse::hit(&tree, area, 39, 5, true),
            mouse::Hit::Scrollbar { pane, track }
                if pane == "pane-1" && track == PaneRect { x: 39, y: 0, w: 1, h: 24 }
        ),
    );
    check(
        &mut failures,
        "5.1 同一列在关掉滚动条时仍是分割线",
        matches!(
            mouse::hit(&tree, area, 39, 5, false),
            mouse::Hit::Splitter { dir: Dir::H, .. }
        ),
    );
    check(
        &mut failures,
        "5.1 内容列仍命中 pane",
        mouse::hit(&tree, area, 20, 5, true) == mouse::Hit::Pane("pane-1".to_string()),
    );

    // 5.2 滚轮分流
    check(
        &mut failures,
        "5.2 程序上报鼠标时滚轮转发",
        scroll::wheel_route(true, false, false) == scroll::WheelRoute::MouseReport
            && scroll::wheel_route(true, true, true) == scroll::WheelRoute::MouseReport,
    );
    check(
        &mut failures,
        "5.2 alternate screen 且开 MOUSE_ALTERNATE_SCROLL 时转方向键",
        scroll::wheel_route(false, true, true) == scroll::WheelRoute::AlternateScroll,
    );
    check(
        &mut failures,
        "5.2 其余情况滚本地视图",
        scroll::wheel_route(false, false, false) == scroll::WheelRoute::HostScroll
            && scroll::wheel_route(false, true, false) == scroll::WheelRoute::HostScroll,
    );
    let mut view = View::new(10_000_000, false);
    view.sync(&[(
        "pane-1",
        PaneRect {
            x: 0,
            y: 0,
            w: 20,
            h: 5,
        },
    )]);
    for index in 0..40 {
        view.feed("pane-1", format!("line {index}\r\n").as_bytes());
    }
    check(
        &mut failures,
        "5.2 宿主滚动按配置行数一次滚 3 行",
        {
            view.scroll("pane-1", 3);
            view.offset_from_bottom("pane-1") == 3
        },
    );

    // 5.4 整页键的条件矩阵
    check(
        &mut failures,
        "5.4 普通 shell 用 pageup 滚视图",
        scroll::plain_page_keys_scroll(false, false, false, false),
    );
    check(
        &mut failures,
        "5.4 alternate screen 下发 pageup",
        !scroll::plain_page_keys_scroll(false, true, false, false),
    );
    check(
        &mut failures,
        "5.4 程序上报鼠标时下发 pageup",
        !scroll::plain_page_keys_scroll(true, false, false, true),
    );
    check(
        &mut failures,
        "5.4 应用光标模式且无括号粘贴时下发 pageup",
        !scroll::plain_page_keys_scroll(false, false, true, false),
    );
    check(
        &mut failures,
        "5.4 应用光标模式但有括号粘贴时滚视图",
        scroll::plain_page_keys_scroll(false, false, true, true),
    );

    // 5.5 归底
    check(
        &mut failures,
        "5.5 归底把该 pane 的视图放回尾部",
        {
            view.scroll("pane-1", 10);
            view.scroll_to_bottom("pane-1");
            view.offset_from_bottom("pane-1") == 0
        },
    );
    let mut other = View::new(10_000_000, false);
    other.sync(&[
        (
            "pane-1",
            PaneRect {
                x: 0,
                y: 0,
                w: 20,
                h: 5,
            },
        ),
        (
            "pane-2",
            PaneRect {
                x: 20,
                y: 0,
                w: 20,
                h: 5,
            },
        ),
    ]);
    for index in 0..40 {
        other.feed("pane-1", format!("line {index}\r\n").as_bytes());
        other.feed("pane-2", format!("line {index}\r\n").as_bytes());
    }
    other.scroll("pane-1", 4);
    other.scroll("pane-2", 4);
    other.scroll_to_bottom("pane-1");
    check(
        &mut failures,
        "5.5 归底只作用于目标 pane",
        other.offset_from_bottom("pane-1") == 0 && other.offset_from_bottom("pane-2") == 4,
    );


    // 5.3 滚动条的点击与拖动映射
    let track = PaneRect {
        x: 19,
        y: 0,
        w: 1,
        h: 10,
    };
    let mut view = View::new(10_000_000, false);
    view.sync(&[(
        "pane-1",
        PaneRect {
            x: 0,
            y: 0,
            w: 19,
            h: 10,
        },
    )]);
    for index in 0..40 {
        view.feed("pane-1", format!("line {index}\r\n").as_bytes());
    }
    let scrollback = view.scrollback("pane-1").expect("scrollback");
    let metrics = scrollbar::metrics(scrollback);
    let max = scrollback.max_offset_from_bottom;
    let top = scrollbar::offset_from_row(track, metrics, track.y);
    view.scroll_to_row("pane-1", top);
    check(
        &mut failures,
        "5.3 点轨道顶端跳到最早的历史",
        view.offset_from_bottom("pane-1") == max,
    );
    let bottom = scrollbar::offset_from_row(track, metrics, track.y + track.h - 1);
    view.scroll_to_row("pane-1", bottom);
    check(
        &mut failures,
        "5.3 点轨道底端回到贴底",
        view.offset_from_bottom("pane-1") == 0,
    );
    check(
        &mut failures,
        "5.3 贴底时滑块贴轨道底端，按下返回抓取点",
        scrollbar::grab_offset(track, metrics, track.y + track.h - 1).is_some()
            && scrollbar::grab_offset(track, metrics, track.y + track.h - 2).is_some(),
    );
    check(
        &mut failures,
        "5.3 滑块外按下返回 None（按跳转处理）",
        scrollbar::grab_offset(track, metrics, track.y).is_none(),
    );
    let grab = scrollbar::grab_offset(track, metrics, track.y + track.h - 2).expect("grab");
    let dragged = scrollbar::offset_from_drag_row(track, metrics, track.y, grab);
    view.scroll_to_row("pane-1", dragged);
    check(
        &mut failures,
        "5.3 向下拖滑块走向历史",
        view.offset_from_bottom("pane-1") > 0,
    );

    // 5.1 settings 动作、默认键、覆盖与解绑
    let map = KeyMap::defaults();
    check(
        &mut failures,
        "5.1 settings 解析为 Action::Settings 且默认键 prefix+s",
        hertc::input::keys::parse_action("settings") == Some(Action::Settings)
            && Action::Settings.name() == "settings"
            && map.action(prefix("s")) == Some(Action::Settings)
            && map.label_of(Action::Settings).as_deref() == Some("prefix+s"),
    );
    let mut router = Router::new(KeyMap::defaults());
    router.press(key(KeyCode::Char('b'), KeyModifiers::CONTROL));
    check(
        &mut failures,
        "5.1 小写前缀状态下按 s 触发 settings",
        router.press(key(KeyCode::Char('s'), KeyModifiers::NONE))
            == Routed::Action(Action::Settings),
    );
    let map = KeyMap::with_overrides(&overrides(&[("settings", &["prefix+shift+s"])]));
    check(
        &mut failures,
        "5.1 settings 覆盖为 prefix+shift+s 后旧键不再触发且无诊断",
        map.action(prefix("shift+s")) == Some(Action::Settings)
            && map.action(prefix("s")).is_none()
            && !map.diagnostics().iter().any(|line| line.contains("settings")),
    );
    let map = KeyMap::with_overrides(&overrides(&[("settings", &[])]));
    check(
        &mut failures,
        "5.1 settings 解绑后没有任何组合触发且不产生诊断",
        map.bindings().get(&Action::Settings).is_none() && map.diagnostics().is_empty(),
    );

    // 5.2 浮层打开后按键只给浮层，esc 关闭回到普通模式
    let rows = Target::ALL.map(|target| Row {
        target,
        status: Status::NotInstalled,
        available: true,
    });
    let mut router = Router::new(KeyMap::defaults());
    let mut overlays = Overlays::new();
    overlays.open(Overlay::integrations(rows), &mut router);
    check(
        &mut failures,
        "5.2 打开 integrations 浮层进入浮层模式",
        router.stack().top() == Mode::Overlay,
    );
    check(
        &mut failures,
        "5.2 浮层期间按键不进下方终端",
        router.press(key(KeyCode::Char('h'), KeyModifiers::NONE)) == Routed::Ignored
            && router.press(key(KeyCode::Enter, KeyModifiers::NONE)) == Routed::Ignored,
    );
    let outcome = overlays
        .active_mut()
        .map(|overlay| overlay.handle_key(key(KeyCode::Esc, KeyModifiers::NONE)))
        .unwrap_or(OverlayOutcome::None);
    overlays.close(&mut router);
    check(
        &mut failures,
        "5.2 esc 关闭浮层后回到普通模式且按键重新路由",
        outcome == OverlayOutcome::Close
            && router.stack().top() == Mode::Normal
            && router.press(key(KeyCode::Char('j'), KeyModifiers::NONE))
                == Routed::Key(key(KeyCode::Char('j'), KeyModifiers::NONE)),
    );

    // 5.5 鼠标捕获开关的输出序列与热重载后的切换
    {
        use hertc::input::mouse::capture_sequence;
        let enable = capture_sequence(true);
        let disable = capture_sequence(false);
        check(
            &mut failures,
            "5.5 开启与撤回鼠标上报写出不同的序列，且两者都非空",
            !enable.is_empty() && !disable.is_empty() && enable != disable,
        );
        check(
            &mut failures,
            "5.5 撤回序列包含关闭鼠标上报的 CSI 序列",
            String::from_utf8_lossy(&disable).contains("\x1b[?1006l")
                && String::from_utf8_lossy(&enable).contains("\x1b[?1006h"),
        );
        check(
            &mut failures,
            "5.5 两种取值各写一条序列，热重载只切换一次",
            capture_sequence(true) == enable && capture_sequence(false) == disable,
        );
    }

    // 1.5 单列预览按 space 的显示顺序移动。
    let mut states = Navigate::enter(NavEntry::Space(spaces[0].clone()));
    states.move_space(&spaces, false, true);
    let clamped_first = states.selected_entry() == &NavEntry::Space(spaces[0].clone());
    for _ in 0..spaces.len() {
        states.move_space(&spaces, true, true);
    }
    let clamped_last = states.selected() == spaces.last().map(String::as_str);
    check(
        &mut failures,
        "1.5 单列预览夹在 space 条目的首尾",
        clamped_first && clamped_last,
    );

    let ws = Workspace::with_terminal("t1");
    let ws_space = ws.spaces[0].id.clone();
    let ws_tab = ws.spaces[0].tabs[0].id.clone();
    let missing_pane = NavEntry::Agent {
        space: ws_space,
        tab: ws_tab,
        pane: "pane-missing".to_string(),
    };
    let nav = Navigate::enter(missing_pane);
    check(
        &mut failures,
        "1.5 确认时 Agent 条目的 pane 不存在报失效",
        nav.confirm(|entry| match entry {
            NavEntry::Agent { space, tab, pane } => {
                ws.tab(space, tab).is_some_and(|tab| {
                    let mut panes = Vec::new();
                    tab.tree.panes(&mut panes);
                    panes.iter().any(|(id, _)| *id == pane)
                })
            }
            _ => true,
        }) == Confirm::Stale,
    );

    println!("failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
}
