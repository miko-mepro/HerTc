//! 验证配置：默认值、覆盖顺序、诊断、热重载与偏好隔离。

use std::fs;
use std::thread::sleep;
use std::time::Duration;

use hertc::config::prefs::{self, Preferences};
use hertc::config::sidebar::{
    SidebarCondition, SidebarConfig, SidebarTokenKind, SidebarTokenStyle,
};
use hertc::config::reload::{Reload, Watcher};
use hertc::config::{
    self, AgentPanelSort, AgentSound, ClipboardPosition, CommandKind, Config, Graphics, HerdrPosition,
    MAX_TOAST_DELAY_SECONDS, Overrides, Sound, StatusIndicatorStyle, Toast, ToastDelivery, Ui,
};
use crossterm::event::KeyModifiers;
use hertc::host::{self, HostFacts, HostReply};
use hertc::input::keys::{Action, KeyMap};
use hertc::render::theme;
use hertc_agent::Agent;
use ratatui::style::Color;

fn check(failures: &mut u32, what: &str, ok: bool) {
    println!("{} {what}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *failures += 1;
    }
}

fn write(path: &std::path::Path, text: &str) {
    sleep(Duration::from_millis(20));
    fs::write(path, text).expect("write config");
}

fn check_auto_switch(failures: &mut u32, path: &std::path::Path) {
    write(
        path,
        "[ui]\naccent = 'rgb(10,20,30)'\n[theme]\nname = 'tokyo-night'\nauto_switch = true\ndark_name = 'nord'\n[theme.custom]\ntext = '#abc'\n[theme.custom.light]\naccent = '#123'\ntext = '#456'\n",
    );
    let (config, parse_diagnostics) = config::load(path).expect("load appearance config");
    let mut facts = HostFacts::default();
    let resolve = |facts: &HostFacts| {
        theme::resolve_effective_theme(&config.theme, facts.appearance(), config.ui.accent)
    };
    let (unknown, diagnostics) = resolve(&facts);
    check(
        failures,
        "1.4 宿主明暗未知时选择配置的 dark 主题",
        parse_diagnostics.is_empty()
            && diagnostics.is_empty()
            && unknown.panel_bg == theme::Palette::from_name("nord").unwrap().panel_bg
            && unknown.accent == Color::Rgb(10, 20, 30)
            && unknown.text == Color::Rgb(0xaa, 0xbb, 0xcc),
    );

    host::apply_reply(
        HostReply::Background(hc_vt::Rgb {
            r: 128,
            g: 128,
            b: 128,
        }),
        &mut facts,
    );
    let (inferred, _) = resolve(&facts);
    check(
        failures,
        "1.4 OSC 11 推断 light，按主题配对和子表颜色呈现",
        inferred.panel_bg
            == theme::Palette::from_name("tokyo-night-day")
                .unwrap()
                .panel_bg
            && inferred.accent == Color::Rgb(0x11, 0x22, 0x33)
            && inferred.text == Color::Rgb(0x44, 0x55, 0x66),
    );
    host::apply_reply(HostReply::Dark, &mut facts);
    check(
        failures,
        "1.4 显式 dark 报告优先于浅底色推断",
        resolve(&facts).0 == unknown,
    );
    host::apply_reply(HostReply::Light, &mut facts);
    host::apply_reply(
        HostReply::Background(hc_vt::Rgb { r: 0, g: 0, b: 0 }),
        &mut facts,
    );
    check(
        failures,
        "1.4 切换后的显式 light 报告保持生效",
        resolve(&facts).0 == inferred,
    );

    let mut watcher = Watcher::new(path.to_path_buf(), config);
    write(
        path,
        "[ui]\naccent = '#αabcd'\n[theme]\nauto_switch = true\nlight_name = 'sunrise'\n[theme.custom]\naccent = 'red'\n[theme.custom.dark]\naccent = 123\n[theme.custom.light]\naccent = 'blue'\n",
    );
    let Reload::Applied(config, parse_diagnostics) = watcher.reload_now() else {
        panic!("reload appearance config");
    };
    let (light, diagnostics) =
        theme::resolve_effective_theme(&config.theme, facts.appearance(), config.ui.accent);
    let (dark, _) = theme::resolve_effective_theme(&config.theme, None, Some(Color::Green));
    check(
        failures,
        "1.4 热重载诊断精确定位非法主题名及颜色，合法覆盖继续生效",
        parse_diagnostics
            .iter()
            .any(|d| d.key == "ui.accent" && d.line == 2)
            && parse_diagnostics
                .iter()
                .any(|d| d.key == "theme.custom.dark.accent" && d.line == 9)
            && diagnostics.iter().any(|d| {
                d.key == "theme.light_name" && d.line == 5 && d.message.contains("sunrise")
            })
            && light.panel_bg
                == theme::Palette::from_name("catppuccin-latte")
                    .unwrap()
                    .panel_bg
            && light.accent == Color::Blue
            && dark.accent == Color::Red,
    );
}

fn main() {
    let mut failures = 0;
    let keep_fixtures = std::env::args().any(|arg| arg == "--keep-fixtures");
    let dir = std::env::temp_dir().join(format!("hertc-config-{}", std::process::id()));
    if !keep_fixtures {
        let _ = fs::remove_dir_all(&dir);
    }
    fs::create_dir(&dir).expect("temp dir");
    let path = dir.join("herdr").join("config.toml");

    // 6.1 无配置文件
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "6.1 无配置文件时使用内置默认值",
        config == Config::defaults() && diagnostics.is_empty(),
    );
    check(&mut failures, "6.1 不创建配置文件", !path.exists());

    // 6.2 覆盖顺序
    fs::create_dir_all(path.parent().unwrap()).expect("config dir");
    write(&path, "[keys]\nnew_tab = \"ctrl+y\"\n");
    let (file, _) = config::load(&path).expect("load");
    let overrides = Overrides {
        session: Some("s1".to_string()),
        theme: hertc::config::theme::ThemeConfig::default(),
    };
    let merged = config::apply(file, overrides);
    check(
        &mut failures,
        "6.2 键位来自配置文件",
        merged.keys.iter().any(|(action, values)| {
            action == "new_tab" && values == &vec!["ctrl+y".to_string()]
        }),
    );
    check(
        &mut failures,
        "6.2 未覆盖项来自默认值",
        merged.ui == Ui::default() && merged.theme == hertc::config::theme::ThemeConfig::default(),
    );
    check(
        &mut failures,
        "6.2 命令行覆盖会话",
        merged.session.as_deref() == Some("s1"),
    );

    // 6.2 键位的字符串与数组写法
    write(
        &path,
        "[keys]\nnew_tab = \"ctrl+y\"\nclose_tab = [\"ctrl+u\", \"ctrl+i\"]\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "6.2 字符串写法读入该动作的一项",
        config.keys.iter().any(|(action, values)| {
            action == "new_tab" && values == &vec!["ctrl+y".to_string()]
        }) && diagnostics.is_empty(),
    );
    check(
        &mut failures,
        "6.2 数组写法读入两个键位",
        config
            .keys
            .iter()
            .find(|(action, _)| action == "close_tab")
            .map(|(_, values)| values.len())
            == Some(2),
    );

    write(
        &path,
        "[keys]\nnew_tab = 42\nclose_tab = [\"ctrl+u\", 7]\n",
    );
    let (_, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "6.2 非字符串键位产生该动作诊断",
        diagnostics.iter().filter(|diag| diag.key == "new_tab").count() == 1,
    );
    check(
        &mut failures,
        "6.2 数组含非字符串键位产生该动作诊断",
        diagnostics
            .iter()
            .filter(|diag| diag.key == "close_tab")
            .count()
            == 1,
    );

    // 4.2 [ui] git
    check(
        &mut failures,
        "4.2 [ui] git 默认开启",
        Ui::default().git,
    );
    write(&path, "[ui]\ngit = false\n");
    let (config, _) = config::load(&path).expect("load");
    check(&mut failures, "4.2 git = false 生效", !config.ui.git);
    write(
        &path,
        "[ui]\ngit = \"no\"\nsidebar_min_width = 30\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "4.2 git 非布尔值产生该键诊断",
        diagnostics.iter().any(|diag| diag.key == "git"),
    );
    check(
        &mut failures,
        "4.2 git 非法值不影响其他配置",
        config.ui.git == Ui::default().git && config.ui.sidebar_min_width == 30,
    );

    // 4.2 [ui] prompt_new_workspace_name
    check(
        &mut failures,
        "4.2 prompt_new_workspace_name 默认关闭",
        !Ui::default().prompt_new_workspace_name,
    );
    write(&path, "[ui]\nprompt_new_workspace_name = true\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "4.2 prompt_new_workspace_name = true 生效",
        config.ui.prompt_new_workspace_name && diagnostics.is_empty(),
    );
    write(&path, "[ui]\nprompt_new_workspace_name = \"yes\"\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "4.2 prompt_new_workspace_name 非布尔值产生该键诊断",
        diagnostics
            .iter()
            .any(|diag| diag.key == "prompt_new_workspace_name"
                && diag.message.contains("必须是布尔值"))
            && !config.ui.prompt_new_workspace_name,
    );

    // 4.1 [ui] confirm_close
    check(
        &mut failures,
        "4.1 confirm_close 默认开启",
        Ui::default().confirm_close,
    );
    write(&path, "[ui]\nconfirm_close = false\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "4.1 confirm_close = false 生效",
        !config.ui.confirm_close && diagnostics.is_empty(),
    );
    write(&path, "[ui]\nconfirm_close = 1\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "4.1 confirm_close 非布尔值产生该键诊断",
        diagnostics.iter().any(|diag| diag.key == "confirm_close"
            && diag.message.contains("必须是布尔值"))
            && config.ui.confirm_close,
    );

    // 4.2 [ui] prompt_new_tab_name
    check(
        &mut failures,
        "4.2 prompt_new_tab_name 默认开启",
        Ui::default().prompt_new_tab_name,
    );

    // 2.1 滚动配置
    check(
        &mut failures,
        "2.1 pane_scrollbars 默认开启",
        Ui::default().pane_scrollbars,
    );
    check(
        &mut failures,
        "2.1 mouse_scroll_lines 默认 3",
        Ui::default().mouse_scroll_lines == 3,
    );
    check(
        &mut failures,
        "2.1 scrollback_limit_bytes 默认一千万",
        Config::defaults().advanced.scrollback_limit_bytes == 10_000_000,
    );
    write(
        &path,
        "[ui]\npane_scrollbars = false\nmouse_scroll_lines = 5\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "2.1 两个 ui 滚动键生效",
        !config.ui.pane_scrollbars
            && config.ui.mouse_scroll_lines == 5
            && diagnostics.is_empty(),
    );
    write(&path, "[ui]\nmouse_scroll_lines = 0\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "2.1 mouse_scroll_lines = 0 产生该键诊断并保持缺省值",
        diagnostics.iter().any(|diag| diag.key == "mouse_scroll_lines"
            && diag.message.contains("大于 0"))
            && config.ui.mouse_scroll_lines == 3,
    );
    write(&path, "[ui]\npane_scrollbars = 1\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "2.1 pane_scrollbars 非布尔值产生该键诊断",
        diagnostics
            .iter()
            .any(|diag| diag.key == "pane_scrollbars" && diag.message.contains("布尔"))
            && config.ui.pane_scrollbars,
    );
    write(&path, "[advanced]\nscrollback_limit_bytes = 65536\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "2.1 scrollback_limit_bytes 生效",
        config.advanced.scrollback_limit_bytes == 65_536 && diagnostics.is_empty(),
    );
    write(&path, "[advanced]\nscrollback_lines = 4096\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "2.1 scrollback_lines 别名不报未知键",
        config.advanced.scrollback_limit_bytes == 4_096 && diagnostics.is_empty(),
    );
    write(&path, "[advanced]\nscrollback_limit_bytes = \"big\"\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "2.1 scrollback_limit_bytes 非整数产生该键诊断",
        diagnostics
            .iter()
            .any(|diag| diag.key == "scrollback_limit_bytes")
            && config.advanced.scrollback_limit_bytes == 10_000_000,
    );
    write(&path, "[advanced]\nbogus = 1\n");
    let (_, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "2.1 未知 advanced 键产生诊断",
        diagnostics.iter().any(|diag| diag.key == "bogus"),
    );

    // 1.4 选区配置
    check(
        &mut failures,
        "1.4 copy_on_select 默认开启",
        Ui::default().copy_on_select && Config::defaults().ui.copy_on_select,
    );
    write(&path, "[ui]\ncopy_on_select = false\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.4 copy_on_select = false 生效",
        !config.ui.copy_on_select && diagnostics.is_empty(),
    );
    write(&path, "[ui]\ncopy_on_select = \"yes\"\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.4 copy_on_select 非布尔值产生该键诊断并保持缺省值",
        diagnostics
            .iter()
            .any(|diag| diag.key == "copy_on_select" && diag.message.contains("布尔"))
            && config.ui.copy_on_select,
    );
    // 内置主题的 selection_bg 都不是 Reset，派生只用于 terminal 这类透明底色
    let light = theme::Palette::from_name("catppuccin-latte").expect("catppuccin-latte");
    let derived = theme::derive_selection_bg(&light);
    check(
        &mut failures,
        "1.4 浅色主题的选区底色按主题值取",
        matches!(derived, Color::Rgb(r, _, _) if r > 0x80) && derived == light.selection_bg,
    );
    let terminal = theme::Palette::from_name("terminal").expect("terminal");
    check(
        &mut failures,
        "1.4 selection_bg 为 reset 时派生可见底色",
        terminal.selection_bg == Color::Reset
            && theme::derive_selection_bg(&terminal) != Color::Reset,
    );
    write(&path, "[theme.custom]\nselection_bg = \"#45475a\"\n");
    let (explicit, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.4 显式 selection_bg 覆盖主题值",
        diagnostics.is_empty() && explicit.theme.custom.selection_bg == Some(Color::Rgb(0x45, 0x47, 0x5a)),
    );
    write(&path, "[theme.custom]\nselection_bg = \"not-a-color\"\n");
    let (fallback, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.4 非法 selection_bg 报该键并沿用主题值",
        fallback.theme.custom.selection_bg.is_none()
            && diagnostics
                .iter()
                .any(|diag| diag.key == "theme.custom.selection_bg" && diag.line == 2),
    );
    check(
        &mut failures,
        "1.4 选区前景按底色对比度取黑或白",
        theme::contrast_fg(Color::Rgb(20, 20, 20), Color::Reset)
            == Color::Rgb(255, 255, 255)
            && theme::contrast_fg(Color::Rgb(240, 240, 240), Color::Reset)
                == Color::Rgb(0, 0, 0),
    );

    // 4.2 [worktrees] directory
    check(
        &mut failures,
        "4.2 worktrees directory 默认 ~/worktrees",
        Config::defaults().worktrees.directory == "~/worktrees",
    );
    write(&path, "[worktrees]\ndirectory = \"/srv/wt\"\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "4.2 worktrees directory 覆盖生效",
        config.worktrees.directory == "/srv/wt" && diagnostics.is_empty(),
    );
    write(
        &path,
        "[worktrees]\ndirectory = \"relative/wt\"\n[ui]\nsidebar_min_width = 34\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "4.2 无法展开的 directory 产生该键诊断",
        diagnostics.iter().any(|diag| diag.key == "directory"),
    );
    check(
        &mut failures,
        "4.2 非法 directory 不影响其他配置",
        config.worktrees.directory == "~/worktrees" && config.ui.sidebar_min_width == 34,
    );
    write(
        &path,
        "[worktrees]\ndirectory = 42\n[ui]\ngit = false\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "4.2 非字符串 directory 产生该键诊断",
        diagnostics.iter().any(|diag| diag.key == "directory")
            && config.worktrees.directory == "~/worktrees",
    );
    check(
        &mut failures,
        "4.2 非法 directory 时其余配置继续生效",
        !config.ui.git,
    );
    write(&path, "[worktrees]\nbogus = \"/srv/wt\"\n");
    let (_, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "4.2 未知 worktrees 键产生诊断",
        diagnostics.iter().any(|diag| diag.key == "bogus"),
    );

    // 3.1 ui.graphics
    check(
        &mut failures,
        "3.1 ui.graphics 缺省 kitty",
        Ui::default().graphics == Graphics::Kitty && Ui::default().graphics_cell_px.is_none(),
    );
    for (raw, expected) in [("off", Graphics::Off), ("kitty", Graphics::Kitty)] {
        write(&path, &format!("[ui]\ngraphics = \"{raw}\"\n"));
        let (config, diagnostics) = config::load(&path).expect("load");
        check(
            &mut failures,
            &format!("3.1 ui.graphics = {raw} 生效"),
            config.ui.graphics == expected && diagnostics.is_empty(),
        );
    }
    write(
        &path,
        "[ui]\ngraphics = \"sixel\"\nsidebar_min_width = 30\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "3.1 非法取值报告键与原因并保持缺省",
        diagnostics.iter().any(|diag| diag.key == "ui.graphics"
            && diag.message.contains("off")
            && diag.message.contains("kitty"))
            && config.ui.graphics == Graphics::Kitty
            && config.ui.sidebar_min_width == 30,
    );
    write(&path, "[ui]\ngraphics = 1\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "3.1 非字符串报告键与原因并保持缺省",
        diagnostics
            .iter()
            .any(|diag| diag.key == "ui.graphics" && diag.message.contains("字符串"))
            && config.ui.graphics == Graphics::Kitty,
    );

    // 3.2 ui.graphics_cell_px
    check(
        &mut failures,
        "3.2 ui.graphics_cell_px 未设置是 None",
        Config::defaults().ui.graphics_cell_px.is_none(),
    );
    write(&path, "[ui]\ngraphics_cell_px = \"10x20\"\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "3.2 10x20 解析为 (10, 20)",
        config.ui.graphics_cell_px == Some((10, 20)) && diagnostics.is_empty(),
    );
    for raw in ["10x0", "abc", "10x", "1x2x3", "-10x20", ""] {
        write(&path, &format!("[ui]\ngraphics_cell_px = \"{raw}\"\n"));
        let (config, diagnostics) = config::load(&path).expect("load");
        check(
            &mut failures,
            &format!("3.2 非法 {raw:?} 报告键与原因并保持未设置"),
            diagnostics
                .iter()
                .any(|diag| diag.key == "ui.graphics_cell_px" && !diag.message.is_empty())
                && config.ui.graphics_cell_px.is_none(),
        );
    }
    write(&path, "[ui]\ngraphics_cell_px = 20\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "3.2 非字符串报告键与原因并保持未设置",
        diagnostics
            .iter()
            .any(|diag| diag.key == "ui.graphics_cell_px" && diag.message.contains("字符串"))
            && config.ui.graphics_cell_px.is_none(),
    );

    // 3.3 图形键的热重载
    write(&path, "[ui]\ngraphics = \"off\"\n");
    let (config, _) = config::load(&path).expect("load");
    let mut watcher = Watcher::new(path.clone(), config);
    write(
        &path,
        "[ui]\ngraphics = \"kitty\"\ngraphics_cell_px = \"10x20\"\n",
    );
    match watcher.reload_now() {
        Reload::Applied(config, _) => check(
            &mut failures,
            "3.3 重载后新值生效",
            config.ui.graphics == Graphics::Kitty
                && config.ui.graphics_cell_px == Some((10, 20))
                && watcher.config().ui.graphics == Graphics::Kitty
                && watcher.config().ui.graphics_cell_px == Some((10, 20)),
        ),
        other => {
            failures += 1;
            println!("FAIL 3.3 重载后新值生效：{other:?}");
        }
    }
    write(
        &path,
        "[ui]\ngraphics = \"sixel\"\ngraphics_cell_px = \"0x10\"\nsidebar_min_width = 34\n",
    );
    match watcher.reload_now() {
        Reload::Applied(config, _) => check(
            &mut failures,
            "3.3 非法值重载后保留上一份生效值，其余键照常应用",
            config.ui.graphics == Graphics::Kitty
                && config.ui.graphics_cell_px == Some((10, 20))
                && config.ui.sidebar_min_width == 34
                && watcher.config().ui.graphics == Graphics::Kitty
                && watcher.config().ui.graphics_cell_px == Some((10, 20)),
        ),
        other => {
            failures += 1;
            println!("FAIL 3.3 非法值重载后保留上一份生效值：{other:?}");
        }
    }

    // 6.3 错误与未知键
    write(&path, "[keys\nnew_tab = \"a\"\n");
    let error = config::load(&path).expect_err("语法错误");
    let message = error.to_string();
    check(
        &mut failures,
        "6.3 语法错误带文件与行号",
        message.contains("config.toml") && message.contains("第 2 行"),
    );
    write(&path, "[bogus]\nx = 1\n");
    let (_, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "6.3 未知表报告键与行号",
        diagnostics
            .iter()
            .any(|diag| diag.key == "bogus" && diag.line == 1),
    );

    // 6.3 键位诊断
    let map = KeyMap::with_overrides(&[(
        "new_tab".to_string(),
        vec!["prefix+nosuchkey".to_string()],
    )]);
    check(
        &mut failures,
        "6.3 非法键位诊断以动作名开头",
        map.diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.starts_with("new_tab")),
    );
    let map =
        KeyMap::with_overrides(&[("clear_pane".to_string(), vec!["prefix+shift+h".to_string()])]);
    check(
        &mut failures,
        "6.3 clear_pane 的诊断给出清除屏幕与 scrollback 所缺的 core 操作",
        map.diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.starts_with("keys.clear_pane") && diagnostic.contains("core") && diagnostic.contains("终端屏幕与 scrollback")),
    );
    let map = KeyMap::with_overrides(&[(
        "nope".to_string(),
        vec!["prefix+shift+h".to_string()],
    )]);
    check(
        &mut failures,
        "6.3 未知动作报告未知动作",
        map.diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.contains("未知动作")),
    );

    // 1.2 help = prefix+? 不产生诊断
    write(&path, "[keys]\nhelp = \"prefix+?\"\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    let map = KeyMap::with_overrides(&config.keys);
    check(
        &mut failures,
        "1.2 help = prefix+? 无诊断",
        diagnostics.is_empty() && map.diagnostics().is_empty(),
    );
    check(
        &mut failures,
        "1.2 help 绑定到 Action::Help",
        map.action(hertc::input::keys::Trigger::Prefix(
            hertc::input::keys::Combo::parse("?").unwrap(),
        )) == Some(hertc::input::keys::Action::Help),
    );

    // 2.1 / 3.2 调整相关动作不再报「尚未实现」
    write(
        &path,
        "[keys]\nresize_mode = \"prefix+r\"\nresize_pane_left = [\"prefix+left\"]\nresize_pane_down = \"prefix+down\"\nresize_pane_up = \"prefix+up\"\nresize_pane_right = \"prefix+right\"\nlast_pane = \"prefix+shift+o\"\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    let map = KeyMap::with_overrides(&config.keys);
    check(
        &mut failures,
        "2.1/3.2 调整动作写入配置不报尚未实现",
        diagnostics.is_empty()
            && !map.diagnostics().iter().any(|line| line.contains("尚未实现"))
            && map.action(hertc::input::keys::Trigger::Prefix(
                hertc::input::keys::Combo::parse("r").unwrap(),
            )) == Some(hertc::input::keys::Action::EnterResizeMode),
    );
    check(
        &mut failures,
        "4.2 last_pane 写入配置不报尚未实现",
        map.action(hertc::input::keys::Trigger::Prefix(
            hertc::input::keys::Combo::parse("shift+o").unwrap(),
        )) == Some(hertc::input::keys::Action::LastPane),
    );

    // 6.4 热重载
    write(&path, "[theme.custom]\naccent = \"red\"\n");
    let (config, _) = config::load(&path).expect("load");
    let mut watcher = Watcher::new(path.clone(), config);
    check(
        &mut failures,
        "6.4 未变化不重载",
        matches!(watcher.poll(), Reload::Unchanged),
    );
    write(&path, "[theme.custom]\naccent = \"blue\"\n");
    match watcher.poll() {
        Reload::Applied(config, _) => check(
            &mut failures,
            "6.4 修改后主题即时生效",
            config.theme.custom.accent == theme::parse_color("blue"),
        ),
        other => {
            failures += 1;
            println!("FAIL 6.4 修改后主题即时生效：{other:?}");
        }
    }
    write(&path, "[theme\nbroken");
    match watcher.poll() {
        Reload::Failed(message) => {
            check(
                &mut failures,
                "6.4 无效配置有提示",
                message.contains("config.toml"),
            );
            check(
                &mut failures,
                "6.4 无效配置保留上一份",
                watcher.config().theme.custom.accent == theme::parse_color("blue"),
            );
        }
        other => {
            failures += 1;
            println!("FAIL 6.4 无效配置有提示：{other:?}");
        }
    }

    // 6.4 显式重载
    write(&path, "[theme.custom]\naccent = \"green\"\n");
    let (config, _) = config::load(&path).expect("load");
    let mut watcher = Watcher::new(path.clone(), config);
    write(&path, "[theme.custom]\naccent = \"blue\"\n");
    match watcher.reload_now() {
        Reload::Applied(config, _) => check(
            &mut failures,
            "6.4 reload_now 应用新配置",
            config.theme.custom.accent == theme::parse_color("blue")
                && watcher.config().theme.custom.accent == theme::parse_color("blue"),
        ),
        other => {
            failures += 1;
            println!("FAIL 6.4 reload_now 应用新配置：{other:?}");
        }
    }
    write(&path, "[theme\nbroken");
    match watcher.reload_now() {
        Reload::Failed(message) => check(
            &mut failures,
            "6.4 reload_now 语法错误报告原因并保留上一份",
            message.contains("config.toml")
                && watcher.config().theme.custom.accent == theme::parse_color("blue"),
        ),
        other => {
            failures += 1;
            println!("FAIL 6.4 reload_now 语法错误报告原因并保留上一份：{other:?}");
        }
    }

    // 2.2 滚动配置随热重载生效
    write(
        &path,
        "[ui]\npane_scrollbars = true\nmouse_scroll_lines = 3\n[advanced]\nscrollback_limit_bytes = 10000000\n",
    );
    let (config, _) = config::load(&path).expect("load");
    let mut watcher = Watcher::new(path.clone(), config);
    write(
        &path,
        "[ui]\npane_scrollbars = false\nmouse_scroll_lines = 7\n[advanced]\nscrollback_limit_bytes = 4096\n",
    );
    match watcher.reload_now() {
        Reload::Applied(config, _) => check(
            &mut failures,
            "2.2 热重载后三个滚动键立即是新值",
            !config.ui.pane_scrollbars
                && config.ui.mouse_scroll_lines == 7
                && config.advanced.scrollback_limit_bytes == 4_096,
        ),
        other => {
            failures += 1;
            println!("FAIL 2.2 热重载后三个滚动键立即是新值：{other:?}");
        }
    }

    // 6.5 偏好独立存储
    write(&path, "[ui]\nsidebar_min_width = 30\n");
    let before = fs::read_to_string(&path).expect("read");
    let before_mtime = fs::metadata(&path)
        .and_then(|metadata| metadata.modified())
        .expect("mtime");
    let prefs_path = dir.join("state").join("hertc").join("preferences.toml");
    let preferences = Preferences {
        session: Some("s1".to_string()),
        sidebar_visible: Some(false),
        sidebar_width: None,
        sidebar_section_split: None,
        ..Preferences::default()
    };
    prefs::save(&prefs_path, &preferences).expect("save prefs");
    check(&mut failures, "6.5 偏好写入独立文件", prefs_path.exists());
    let after_mtime = fs::metadata(&path)
        .and_then(|metadata| metadata.modified())
        .expect("mtime");
    check(
        &mut failures,
        "6.5 用户配置文件内容与修改时间不变",
        fs::read_to_string(&path).expect("read") == before && after_mtime == before_mtime,
    );
    check(
        &mut failures,
        "6.5 偏好可读回",
        prefs::load(&prefs_path) == preferences,
    );

    // 1.1 [ui.toast] 与 [ui.sound] 的缺省值
    let toast_default = Toast::default();
    check(
        &mut failures,
        "1.1 [ui.toast] 缺省 off/1/bottom-right/true/bottom-center",
        toast_default.delivery == ToastDelivery::Off
            && toast_default.delay_seconds == 1
            && toast_default.herdr_position == HerdrPosition::BottomRight
            && toast_default.clipboard_enabled
            && toast_default.clipboard_position == ClipboardPosition::BottomCenter
            && Config::defaults().ui.toast == toast_default,
    );
    let sound_default = Sound::default();
    check(
        &mut failures,
        "1.2 [ui.sound] 缺省启用、无自定义路径、无 agent 设置",
        sound_default.enabled
            && sound_default.path.is_none()
            && sound_default.done_path.is_none()
            && sound_default.request_path.is_none()
            && sound_default.agents.is_empty()
            && Config::defaults().ui.sound == sound_default,
    );

    // 1.1 四档 delivery
    for (raw, expected) in [
        ("off", ToastDelivery::Off),
        ("herdr", ToastDelivery::Herdr),
        ("terminal", ToastDelivery::Terminal),
        ("system", ToastDelivery::System),
    ] {
        write(&path, &format!("[ui.toast]\ndelivery = \"{raw}\"\n"));
        let (config, diagnostics) = config::load(&path).expect("load");
        check(
            &mut failures,
            &format!("1.1 ui.toast.delivery = {raw} 生效"),
            config.ui.toast.delivery == expected && diagnostics.is_empty(),
        );
    }

    // 1.1 旧写法 ui.toast.enabled
    write(&path, "[ui.toast]\nenabled = true\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.1 旧写法 enabled = true 映射到 herdr 且不报未知键",
        config.ui.toast.delivery == ToastDelivery::Herdr && diagnostics.is_empty(),
    );
    write(&path, "[ui.toast]\nenabled = false\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.1 旧写法 enabled = false 映射到 off 且不报未知键",
        config.ui.toast.delivery == ToastDelivery::Off && diagnostics.is_empty(),
    );
    write(
        &path,
        "[ui.toast]\nenabled = true\ndelivery = \"terminal\"\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.1 delivery 优先于旧写法 enabled",
        config.ui.toast.delivery == ToastDelivery::Terminal && diagnostics.is_empty(),
    );
    write(&path, "[ui.toast]\nenabled = \"yes\"\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.3 旧写法 enabled 非布尔值产生该键诊断并保持缺省",
        diagnostics
            .iter()
            .any(|diag| diag.key == "ui.toast.enabled" && diag.message.contains("布尔"))
            && config.ui.toast.delivery == ToastDelivery::Off,
    );

    // 1.3 delay_seconds 越界与类型
    write(
        &path,
        &format!(
            "[ui.toast]\ndelay_seconds = {}\n",
            MAX_TOAST_DELAY_SECONDS + 1
        ),
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.3 delay_seconds 越界报告键与范围并保持缺省",
        diagnostics
            .iter()
            .any(|diag| diag.key == "ui.toast.delay_seconds" && diag.message.contains("0..3600"))
            && config.ui.toast.delay_seconds == 1,
    );
    write(&path, "[ui.toast]\ndelay_seconds = 0\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.1 delay_seconds = 0 生效",
        config.ui.toast.delay_seconds == 0 && diagnostics.is_empty(),
    );
    write(&path, "[ui.toast]\ndelay_seconds = 3600\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.1 delay_seconds = 3600 生效",
        config.ui.toast.delay_seconds == 3600 && diagnostics.is_empty(),
    );
    write(&path, "[ui.toast]\ndelay_seconds = \"1\"\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.3 delay_seconds 非整数产生该键诊断并保持缺省",
        diagnostics
            .iter()
            .any(|diag| diag.key == "ui.toast.delay_seconds")
            && config.ui.toast.delay_seconds == 1,
    );

    // 1.1 / 1.3 卡片位置
    write(
        &path,
        "[ui.toast.herdr]\nposition = \"top-left\"\n[ui.toast.clipboard]\nenabled = false\nposition = \"top-center\"\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.1 herdr 与 clipboard 的位置生效",
        config.ui.toast.herdr_position == HerdrPosition::TopLeft
            && !config.ui.toast.clipboard_enabled
            && config.ui.toast.clipboard_position == ClipboardPosition::TopCenter
            && diagnostics.is_empty(),
    );
    write(&path, "[ui.toast.herdr]\nposition = \"middle\"\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.3 非法 herdr 位置报告键与原因且保持缺省",
        diagnostics.iter().any(|diag| {
            diag.key == "ui.toast.herdr.position" && diag.message.contains("bottom-right")
        }) && config.ui.toast.herdr_position == HerdrPosition::BottomRight,
    );
    write(&path, "[ui.toast.clipboard]\nposition = \"center\"\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.3 非法 clipboard 位置报告键与原因且保持缺省",
        diagnostics.iter().any(|diag| {
            diag.key == "ui.toast.clipboard.position" && diag.message.contains("bottom-center")
        }) && config.ui.toast.clipboard_position == ClipboardPosition::BottomCenter,
    );
    write(&path, "[ui.toast.clipboard]\nenabled = \"no\"\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.3 clipboard.enabled 非布尔值产生该键诊断并保持缺省",
        diagnostics
            .iter()
            .any(|diag| diag.key == "ui.toast.clipboard.enabled")
            && config.ui.toast.clipboard_enabled,
    );
    write(&path, "[ui.toast]\nbogus = 1\n");
    let (_, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.3 未知 ui.toast 键产生诊断",
        diagnostics
            .iter()
            .any(|diag| diag.key == "bogus" && diag.message.contains("未知")),
    );

    // 1.2 / 1.3 声音路径与诊断
    let sounds = path.parent().expect("config dir").join("sounds");
    fs::create_dir_all(sounds.join("dir.mp3")).expect("sound dir fixture");
    for name in ["all.mp3", "done.mp3", "request.mp3", "bad.wav"] {
        fs::write(sounds.join(name), b"ID3").expect("sound fixture");
    }
    let request_absolute = sounds.join("request.mp3");
    write(
        &path,
        &format!(
            "[ui.sound]\npath = \"sounds/all.mp3\"\ndone_path = \"sounds/done.mp3\"\nrequest_path = \"{}\"\n",
            request_absolute.display()
        ),
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    let all = sounds.join("all.mp3");
    let done = sounds.join("done.mp3");
    check(
        &mut failures,
        "1.2 三个声音路径按配置目录解析成绝对路径",
        config.ui.sound.path.as_deref() == Some(all.as_path())
            && config.ui.sound.done_path.as_deref() == Some(done.as_path())
            && config.ui.sound.request_path.as_deref() == Some(request_absolute.as_path())
            && diagnostics.is_empty(),
    );
    write(
        &path,
        "[ui.sound]\npath = \"sounds/bad.wav\"\n[ui]\nsidebar_min_width = 30\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.3 非 mp3 报告键与原因并改用内嵌声",
        diagnostics
            .iter()
            .any(|diag| diag.key == "ui.sound.path" && diag.message.contains(".mp3"))
            && config.ui.sound.path.is_none()
            && config.ui.sidebar_min_width == 30,
    );
    write(&path, "[ui.sound]\ndone_path = \"sounds/missing.mp3\"\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.3 声音文件不存在报告键与原因并改用内嵌声",
        diagnostics
            .iter()
            .any(|diag| diag.key == "ui.sound.done_path" && diag.message.contains("不存在"))
            && config.ui.sound.done_path.is_none(),
    );
    write(&path, "[ui.sound]\nrequest_path = \"sounds/dir.mp3\"\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.3 声音路径不是普通文件报告键与原因并改用内嵌声",
        diagnostics
            .iter()
            .any(|diag| diag.key == "ui.sound.request_path" && diag.message.contains("普通文件"))
            && config.ui.sound.request_path.is_none(),
    );

    // 1.2 按 agent 的声音设置
    write(
        &path,
        "[ui.sound.agents]\nopen_code = \"off\"\nclaude = \"on\"\ndroid = \"default\"\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    let sound = &config.ui.sound;
    check(
        &mut failures,
        "1.2 按 agent 的 off/on/default 生效",
        diagnostics.is_empty()
            && sound.setting(Some(Agent::OpenCode)) == AgentSound::Off
            && !sound.allows(Some(Agent::OpenCode))
            && sound.setting(Some(Agent::Claude)) == AgentSound::On
            && sound.allows(Some(Agent::Claude))
            && sound.setting(Some(Agent::Droid)) == AgentSound::Default
            && sound.allows(Some(Agent::Droid)),
    );
    write(
        &path,
        "[ui.sound]\nenabled = false\n[ui.sound.agents]\nclaude = \"on\"\n",
    );
    let (config, _) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.2 ui.sound.enabled = false 时全部不发声",
        !config.ui.sound.allows(Some(Agent::Claude)) && !config.ui.sound.allows(None),
    );
    write(&path, "[ui.sound.agents]\nopen_code = \"loud\"\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.3 agent 声音取值非法报告键与原因并保持缺省",
        diagnostics.iter().any(|diag| {
            diag.key == "ui.sound.agents.open_code" && diag.message.contains("default、on 或 off")
        }) && config.ui.sound.setting(Some(Agent::OpenCode)) == AgentSound::Default,
    );
    write(&path, "[ui.sound.agents]\nopencode = \"off\"\n");
    let (_, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.3 未知 agent 声音键产生诊断",
        diagnostics
            .iter()
            .any(|diag| diag.key == "opencode" && diag.message.contains("未知")),
    );

    // 1.4 两组键随热重载生效
    write(
        &path,
        "[ui.toast]\ndelivery = \"off\"\n[ui.sound]\nenabled = true\ndone_path = \"sounds/done.mp3\"\n[ui.sound.agents]\nclaude = \"on\"\n",
    );
    let (config, _) = config::load(&path).expect("load");
    let mut watcher = Watcher::new(path.clone(), config);
    write(
        &path,
        "[ui.toast]\ndelivery = \"system\"\ndelay_seconds = 5\n[ui.sound]\nenabled = false\n[ui.sound.agents]\nclaude = \"off\"\n",
    );
    match watcher.reload_now() {
        Reload::Applied(config, _) => check(
            &mut failures,
            "1.4 重载后两组键立即是新值",
            config.ui.toast.delivery == ToastDelivery::System
                && config.ui.toast.delay_seconds == 5
                && !config.ui.sound.enabled
                && config.ui.sound.setting(Some(Agent::Claude)) == AgentSound::Off
                && watcher.config().ui.toast == config.ui.toast
                && watcher.config().ui.sound == config.ui.sound,
        ),
        other => {
            failures += 1;
            println!("FAIL 1.4 重载后两组键立即是新值：{other:?}");
        }
    }
    write(
        &path,
        "[ui.toast]\ndelivery = \"system\"\n[ui.sound]\nenabled = false\n",
    );
    let (config, _) = config::load(&path).expect("load");
    let mut watcher = Watcher::new(path.clone(), config);
    write(&path, "[ui\nbroken");
    match watcher.reload_now() {
        Reload::Failed(message) => check(
            &mut failures,
            "1.4 无效配置保留上一份通知与声音设置",
            message.contains("config.toml")
                && watcher.config().ui.toast.delivery == ToastDelivery::System
                && !watcher.config().ui.sound.enabled,
        ),
        other => {
            failures += 1;
            println!("FAIL 1.4 无效配置保留上一份通知与声音设置：{other:?}");
        }
    }

    // 4.1 [theme.custom] 的三态颜色键
    let default_theme = theme::Palette::default();
    write(&path, "[theme.custom]\nred = \"red\"\ngreen = \"#00ff88\"\n");
    let (parsed, diagnostics) = config::load(&path).expect("load");
    let (palette, lines) = theme::resolve(&parsed.theme);
    check(
        &mut failures,
        "4.1 三态颜色键的有效值生效",
        diagnostics.is_empty()
            && lines.is_empty()
            && palette.red == Color::Red
            && palette.green == Color::Rgb(0, 255, 0x88),
    );
    write(&path, "[theme.custom]\nred = \"red\"\ngreen = \"notacolor\"\n");
    let (fallback, diagnostics) = config::load(&path).expect("load");
    let (palette, _) = theme::resolve(&fallback.theme);
    check(
        &mut failures,
        "4.1 无效值报该键与行号并回退主题值",
        palette.green == default_theme.green
            && palette.red == Color::Red
            && diagnostics.iter().any(|diag| {
                diag.key == "theme.custom.green" && diag.line == 3 && diag.message.contains("颜色")
            }),
    );
    write(&path, "[theme.custom]\nunknown = \"red\"\n");
    let (unknown, diagnostics) = config::load(&path).expect("load");
    let (palette, _) = theme::resolve(&unknown.theme);
    check(
        &mut failures,
        "4.1 未知键报该键与行号且不改变颜色",
        palette == default_theme
            && diagnostics
                .iter()
                .any(|diag| diag.key == "theme.custom.unknown" && diag.message.contains("未知键")),
    );

    // 1.1 缺省行
    write(&path, "");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.1 未写 [ui.sidebar] 时使用缺省行",
        diagnostics.is_empty() && config.ui.sidebar == SidebarConfig::default(),
    );
    check(
        &mut failures,
        "1.1 space 区缺省两行的 token 与 row_gap",
        config.ui.sidebar.spaces.rows.len() == 2
            && config.ui.sidebar.spaces.rows[0]
                .iter()
                .map(|token| token.kind.clone())
                .collect::<Vec<_>>()
                == vec![SidebarTokenKind::StateIcon, SidebarTokenKind::Workspace]
            && config.ui.sidebar.spaces.rows[1]
                .iter()
                .map(|token| token.kind.clone())
                .collect::<Vec<_>>()
                == vec![SidebarTokenKind::Branch, SidebarTokenKind::GitStatus]
            && config.ui.sidebar.spaces.row_gap == 0,
    );
    check(
        &mut failures,
        "1.1 agent 区缺省两行的 token 与 row_gap",
        config.ui.sidebar.agents.rows.len() == 2
            && config.ui.sidebar.agents.rows[0]
                .iter()
                .map(|token| token.kind.clone())
                .collect::<Vec<_>>()
                == vec![
                    SidebarTokenKind::StateIcon,
                    SidebarTokenKind::Machine,
                    SidebarTokenKind::Workspace,
                    SidebarTokenKind::Tab,
                ]
            && config.ui.sidebar.agents.rows[1]
                .iter()
                .map(|token| token.kind.clone())
                .collect::<Vec<_>>()
                == vec![SidebarTokenKind::Agent]
            && config.ui.sidebar.agents.row_gap == 0,
    );

    // 1.1 改写行与 row_gap
    write(
        &path,
        "[ui.sidebar.spaces]\nrows = [[\"state_icon\", \"workspace\", \"branch\", \"git_status\"]]\nrow_gap = 1\n\
         [ui.sidebar.agents]\nrows = [[\"state_icon\", \"agent\", \"$context\"]]\nrow_gap = 2\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.1 改写的行与 row_gap 生效",
        diagnostics.is_empty()
            && config.ui.sidebar.spaces.rows.len() == 1
            && config.ui.sidebar.spaces.rows[0]
                .iter()
                .map(|token| token.kind.clone())
                .collect::<Vec<_>>()
                == vec![
                    SidebarTokenKind::StateIcon,
                    SidebarTokenKind::Workspace,
                    SidebarTokenKind::Branch,
                    SidebarTokenKind::GitStatus,
                ]
            && config.ui.sidebar.spaces.row_gap == 1
            && config.ui.sidebar.agents.rows[0]
                .iter()
                .map(|token| token.kind.clone())
                .collect::<Vec<_>>()
                == vec![
                    SidebarTokenKind::StateIcon,
                    SidebarTokenKind::Agent,
                    SidebarTokenKind::Custom("context".to_string()),
                ]
            && config.ui.sidebar.agents.row_gap == 2,
    );

    // 1.1 行数超限：该段回退缺省行，row_gap 与其它 [ui] 键继续生效
    let seventeen_rows = vec!["[\"state_icon\"]"; 17].join(",\n");
    write(
        &path,
        &format!(
            "[ui.sidebar.spaces]\nrows = [\n{seventeen_rows}\n]\nrow_gap = 2\n\
             [ui]\nsidebar_min_width = 30\n"
        ),
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.1 行数超限报出全路径键与上限原因",
        diagnostics
            .iter()
            .any(|diag| diag.key == "ui.sidebar.spaces.rows" && diag.message.contains("最多 16 行")),
    );
    check(
        &mut failures,
        "1.1 行数超限后回退缺省行且其它键仍生效",
        config.ui.sidebar.spaces.rows == SidebarConfig::default().spaces.rows
            && config.ui.sidebar.spaces.row_gap == 2
            && config.ui.sidebar_min_width == 30,
    );

    // 1.1 单行 token 数超限
    let seventeen_tokens = vec!["\"state_icon\""; 17].join(", ");
    write(
        &path,
        &format!("[ui.sidebar.agents]\nrows = [[{seventeen_tokens}]]\n"),
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.1 每行 token 数超限报出原因并回退",
        diagnostics.iter().any(|diag| {
            diag.key == "ui.sidebar.agents.rows" && diag.message.contains("每行最多 16 个 token")
        }) && config.ui.sidebar.agents.rows == SidebarConfig::default().agents.rows,
    );

    // 1.1 一段非法不影响另一段
    write(
        &path,
        "[ui.sidebar.spaces]\nrows = [[\"context\"]]\n\
         [ui.sidebar.agents]\nrows = [[\"state_icon\", \"agent\"]]\nrow_gap = 3\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.1 非法键只让该段回退，其余配置继续生效",
        diagnostics
            .iter()
            .any(|diag| diag.key == "ui.sidebar.spaces.rows")
            && config.ui.sidebar.spaces.rows == SidebarConfig::default().spaces.rows
            && config.ui.sidebar.agents.rows[0]
                .iter()
                .map(|token| token.kind.clone())
                .collect::<Vec<_>>()
                == vec![SidebarTokenKind::StateIcon, SidebarTokenKind::Agent]
            && config.ui.sidebar.agents.row_gap == 3,
    );

    // 1.2 未知 token 与非法自定义名
    write(&path, "[ui.sidebar.agents]\nrows = [[\"context\"]]\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.2 不带 $ 的 context 报出原因并回退",
        diagnostics.iter().any(|diag| {
            diag.key == "ui.sidebar.agents.rows"
                && diag.message.contains("自定义 token 必须以 $ 开头")
        }) && config.ui.sidebar.agents.rows == SidebarConfig::default().agents.rows,
    );
    write(&path, "[ui.sidebar.agents]\nrows = [[\"$con text\"]]\n");
    let (_, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.2 含空格的 $con text 报出字符集原因",
        diagnostics
            .iter()
            .any(|diag| diag.key == "ui.sidebar.agents.rows"
                && diag.message.contains("只能包含 ASCII 字母、数字、_、-")),
    );
    let long_name = format!("${}", "a".repeat(33));
    write(
        &path,
        &format!("[ui.sidebar.agents]\nrows = [[\"{long_name}\"]]\n"),
    );
    let (_, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.2 33 个字符的自定义名报出长度原因",
        diagnostics
            .iter()
            .any(|diag| diag.key == "ui.sidebar.agents.rows"
                && diag.message.contains("最多 32 个字符")),
    );

    // 1.3 表格形式各字段
    write(
        &path,
        "[ui.sidebar.agents]\nrows = [[\n\
         { token = \"$context\", fg = \"#f00\", bold = true, dim = true, rules = [\n\
           { gt = 80, fg = \"#ff0000\" },\n\
           { equals = \"low\", ignore_case = true, bold = false, dim = true, fg = \"#0f0\", hide = true },\n\
         ] },\n\
         \"agent\",\n\
         ]]\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    let token = &config.ui.sidebar.agents.rows[0][0];
    check(
        &mut failures,
        "1.3 表格形式的 token 与样式字段解析正确",
        diagnostics.is_empty()
            && token.kind == SidebarTokenKind::Custom("context".to_string())
            && token.style
                == SidebarTokenStyle {
                    fg: Some(Color::Rgb(255, 0, 0)),
                    bold: Some(true),
                    dim: Some(true),
                },
    );
    check(
        &mut failures,
        "1.3 规则的首条数值条件与第二条字符串条件解析正确",
        token.rules.len() == 2
            && token.rules[0].condition == SidebarCondition::GreaterThan(80.0)
            && token.rules[0].style.fg == Some(Color::Rgb(255, 0, 0))
            && !token.rules[0].ignore_case
            && !token.rules[0].hide
            && token.rules[1].condition == SidebarCondition::Equals("low".to_string())
            && token.rules[1].ignore_case
            && token.rules[1].hide
            && token.rules[1].style
                == SidebarTokenStyle {
                    fg: Some(Color::Rgb(0, 255, 0)),
                    bold: Some(false),
                    dim: Some(true),
                },
    );

    // 1.3 规则条件不唯一、缺失、非法颜色与非有限阈值
    write(
        &path,
        "[ui.sidebar.agents]\nrows = [[{ token = \"$context\", rules = [{ equals = \"a\", contains = \"b\" }] }]]\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.3 一条规则写两个条件键报出原因并回退",
        diagnostics
            .iter()
            .any(|diag| diag.message.contains("只能写一个条件键"))
            && config.ui.sidebar.agents.rows == SidebarConfig::default().agents.rows,
    );
    write(
        &path,
        "[ui.sidebar.agents]\nrows = [[{ token = \"$context\", rules = [{ fg = \"#fff\" }] }]]\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.3 一条规则不写条件键报出原因并回退",
        diagnostics
            .iter()
            .any(|diag| diag.message.contains("必须写一个条件键"))
            && config.ui.sidebar.agents.rows == SidebarConfig::default().agents.rows,
    );
    write(
        &path,
        "[ui.sidebar.agents]\nrows = [[{ token = \"$context\", fg = \"#GGG\" }]]\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.3 #GGG 报出颜色格式原因并回退",
        diagnostics
            .iter()
            .any(|diag| diag.message.contains("#RGB 或 #RRGGBB"))
            && config.ui.sidebar.agents.rows == SidebarConfig::default().agents.rows,
    );
    write(
        &path,
        "[ui.sidebar.agents]\nrows = [[{ token = \"$context\", rules = [{ gt = inf }] }]]\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.3 非有限阈值报出原因并回退",
        diagnostics
            .iter()
            .any(|diag| diag.message.contains("gt") && diag.message.contains("有限数"))
            && config.ui.sidebar.agents.rows == SidebarConfig::default().agents.rows,
    );

    // 1.4 非文本 token 的规则：报诊断、丢规则、保留 token
    write(
        &path,
        "[ui.sidebar.agents]\nrows = [[\n\
         { token = \"state_icon\", fg = \"#fff\", rules = [{ equals = \"x\" }] },\n\
         \"agent\",\n\
         ]]\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.4 state_icon 带规则报出原因并保留 token",
        diagnostics.iter().any(|diag| {
            diag.key == "ui.sidebar.agents.rows"
                && diag.message.contains("规则只能用于有文本值的 token")
        }) && config.ui.sidebar.agents.rows[0][0].kind == SidebarTokenKind::StateIcon
            && config.ui.sidebar.agents.rows[0][0].rules.is_empty()
            && config.ui.sidebar.agents.rows[0][0].style
                == SidebarTokenStyle {
                    fg: Some(Color::Rgb(255, 255, 255)),
                    bold: None,
                    dim: None,
                }
            && config.ui.sidebar.agents.rows[0][1].kind == SidebarTokenKind::Agent,
    );
    write(
        &path,
        "[ui.sidebar.spaces]\nrows = [[\"branch\", { token = \"git_status\", rules = [{ equals = \"↑1\" }] }]]\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.4 git_status 带规则报出原因并保留 token",
        diagnostics.iter().any(|diag| {
            diag.key == "ui.sidebar.spaces.rows"
                && diag.message.contains("规则只能用于有文本值的 token")
        }) && config.ui.sidebar.spaces.rows[0][1].kind == SidebarTokenKind::GitStatus
            && config.ui.sidebar.spaces.rows[0][1].rules.is_empty(),
    );

    // 1.5 rows_by_agent
    write(
        &path,
        "[ui.sidebar.agents]\nrows = [[\"agent\"]]\n\
         rows_by_agent.opencode = [[\"state_icon\", \"agent\", \"$context\"]]\n\
         rows_by_agent.notanagent = [[\"agent\"]]\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.5 opencode 的覆盖行命中，notanagent 报出原因",
        diagnostics.iter().any(|diag| {
            diag.key == "ui.sidebar.agents.rows_by_agent.notanagent"
                && diag.message.contains("未知的 agent 名")
        }) && !diagnostics
            .iter()
            .any(|diag| diag.key == "ui.sidebar.agents.rows_by_agent.opencode")
            && config
                .ui
                .sidebar
                .agents
                .rows_for_agent(Some(Agent::OpenCode))[0]
                .iter()
                .map(|token| token.kind.clone())
                .collect::<Vec<_>>()
                == vec![
                    SidebarTokenKind::StateIcon,
                    SidebarTokenKind::Agent,
                    SidebarTokenKind::Custom("context".to_string()),
                ]
            && !config
                .ui
                .sidebar
                .agents
                .rows_by_agent
                .contains_key("notanagent"),
    );
    check(
        &mut failures,
        "1.5 没有覆盖的 agent 仍用 rows",
        config
            .ui
            .sidebar
            .agents
            .rows_for_agent(Some(Agent::Claude))[0][0]
            .kind
            == SidebarTokenKind::Agent
            && config.ui.sidebar.agents.rows_customized
            && !config.ui.sidebar.agents.uses_default_rows(Some(Agent::Claude))
            && !config.ui.sidebar.agents.uses_default_rows(Some(Agent::OpenCode)),
    );

    // 1.5 分组紧凑默认行判定：仅解析到 rows 或命中 rows_by_agent 时退出默认紧凑模板
    let default_sidebar = SidebarConfig::default();
    let grouped_default = hertc::config::sidebar::default_grouped_agent_rows();
    check(
        &mut failures,
        "1.5 默认配置未自定义 rows，使用紧凑单行 [state_icon, tab, agent]",
        !default_sidebar.agents.rows_customized
            && default_sidebar.agents.uses_default_rows(Some(Agent::Claude))
            && default_sidebar.agents.uses_default_rows(None)
            && grouped_default.len() == 1
            && grouped_default[0]
                .iter()
                .map(|token| token.kind.clone())
                .collect::<Vec<_>>()
                == vec![
                    SidebarTokenKind::StateIcon,
                    SidebarTokenKind::Tab,
                    SidebarTokenKind::Agent,
                ],
    );
    write(
        &path,
        "[ui.sidebar.agents]\n\
         rows = [[\"state_icon\", \"machine\", \"workspace\", \"tab\"], [\"agent\"]]\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.5 显式写入与默认值相同的 rows 仍视为自定义",
        diagnostics.is_empty()
            && config.ui.sidebar.agents.rows_customized
            && !config.ui.sidebar.agents.uses_default_rows(Some(Agent::Claude)),
    );
    write(
        &path,
        "[ui.sidebar.agents]\n\
         rows_by_agent.opencode = [[\"state_icon\", \"agent\", \"$context\"]]\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.5 仅配 rows_by_agent 时未命中的 agent 仍走默认紧凑模板",
        diagnostics.is_empty()
            && !config.ui.sidebar.agents.rows_customized
            && !config.ui.sidebar.agents.uses_default_rows(Some(Agent::OpenCode))
            && config.ui.sidebar.agents.uses_default_rows(Some(Agent::Claude)),
    );
    write(&path, "[ui.sidebar.agents]\nrows = \"bad\"\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.5 非法 rows 产生诊断且保持 rows_customized = false",
        diagnostics
            .iter()
            .any(|diag| diag.key == "ui.sidebar.agents.rows")
            && !config.ui.sidebar.agents.rows_customized
            && config.ui.sidebar.agents.uses_default_rows(Some(Agent::Claude)),
    );

    // 1.6 row_gap 非法与缺省
    write(&path, "[ui.sidebar.agents]\nrow_gap = -1\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.6 row_gap 非法时报出原因并保持缺省 0",
        diagnostics
            .iter()
            .any(|diag| diag.key == "ui.sidebar.agents.row_gap")
            && config.ui.sidebar.agents.row_gap == 0,
    );

    // 1.5 边框、侧栏、鼠标与导航键配置
    let ui = Ui::default();
    check(
        &mut failures,
        "1.5 边框、侧栏、鼠标与 tab bar 缺省值",
        ui.pane_borders == config::PaneBorders::Auto
            && ui.pane_outer_borders
            && ui.pane_gaps
            && !ui.show_agent_labels_on_pane_borders
            && ui.sidebar_width == 26
            && ui.sidebar_min_width == 18
            && ui.sidebar_max_width == 36
            && ui.sidebar_collapsed_mode == config::SidebarCollapsedMode::Compact
            && !ui.hide_tab_bar_when_single_tab
            && ui.mouse_capture
            && ui.right_click_passthrough_modifier.is_none(),
    );
    write(&path, "[ui]\npane_borders = \"always\"\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.5 pane_borders = always 生效且无诊断",
        config.ui.pane_borders == config::PaneBorders::Always && diagnostics.is_empty(),
    );
    write(&path, "[ui]\npane_borders = false\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.5 旧布尔写法按 off 处理且不报错",
        config.ui.pane_borders == config::PaneBorders::Off && diagnostics.is_empty(),
    );
    write(&path, "[ui]\npane_borders = \"sometimes\"\ngit = false\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.5 无法解析的 pane_borders 报键与原因并按 auto 处理",
        config.ui.pane_borders == config::PaneBorders::Auto
            && !config.ui.git
            && diagnostics
                .iter()
                .any(|diag| diag.key == "ui.pane_borders" && diag.message.contains("auto")),
    );
    write(
        &path,
        "[ui]\nsidebar_width = 80\nsidebar_max_width = 36\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.5 侧栏宽度越界夹到上限并报实际取值",
        config.ui.sidebar_width == 36
            && diagnostics
                .iter()
                .any(|diag| diag.key == "ui.sidebar_width" && diag.message.contains("36")),
    );
    write(
        &path,
        "[ui]\nsidebar_min_width = 40\nsidebar_max_width = 20\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.5 上下限颠倒报两个键并回退缺省值",
        config.ui.sidebar_min_width == 18
            && config.ui.sidebar_max_width == 36
            && diagnostics
                .iter()
                .any(|diag| diag.key == "ui.sidebar_min_width"
                    && diag.message.contains("sidebar_max_width")),
    );
    write(
        &path,
        "[ui]\nright_click_passthrough_modifier = \"ctrl+shift\"\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.5 含 shift 的透传修饰键被拒并按缺省值处理",
        config.ui.right_click_passthrough_modifier.is_none()
            && diagnostics
                .iter()
                .any(|diag| diag.key == "ui.right_click_passthrough_modifier"),
    );
    write(
        &path,
        "[ui]\nright_click_passthrough_modifier = \"alt\"\n\
         sidebar_collapsed_mode = \"hidden\"\n\
         hide_tab_bar_when_single_tab = true\n\
         mouse_capture = false\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.5 透传修饰键、收起呈现、tab bar 与鼠标捕获生效",
        config.ui.right_click_passthrough_modifier == Some(KeyModifiers::ALT)
            && config.ui.sidebar_collapsed_mode == config::SidebarCollapsedMode::Hidden
            && config.ui.hide_tab_bar_when_single_tab
            && !config.ui.mouse_capture
            && diagnostics.is_empty(),
    );
    write(&path, "[keys]\nnavigate_workspace_down = \"n\"\n");
    let (config, _) = config::load(&path).expect("load");
    let map = KeyMap::with_overrides(&config.keys);
    check(
        &mut failures,
        "1.5 导航键缺省值与覆盖",
        KeyMap::defaults().navigate_label(Action::PreviousWorkspace).as_deref() == Some("up")
            && KeyMap::defaults()
                .navigate_label(Action::NextWorkspace)
                .as_deref()
                == Some("down")
            && map.navigate_label(Action::NextWorkspace).as_deref() == Some("n"),
    );
    write(&path, "[keys]\nnavigate_workspace_up = \"prefix+k\"\n");
    let (config, _) = config::load(&path).expect("load");
    let map = KeyMap::with_overrides(&config.keys);
    check(
        &mut failures,
        "1.5 导航键的 prefix 写法被拒并沿用缺省值",
        map.navigate_label(Action::PreviousWorkspace).as_deref() == Some("up")
            && map
                .diagnostics()
                .iter()
                .any(|line| line.contains("navigate_workspace_up") && line.contains("prefix")),
    );
    write(&path, "[keys]\nnavigate_pane_left = \"1..9\"\n");
    let (config, _) = config::load(&path).expect("load");
    let map = KeyMap::with_overrides(&config.keys);
    // 1.6 偏好里的侧栏宽度
    let prefs_path = dir.join("state").join("hertc").join("preferences.toml");
    let ui = Ui::default();
    let bare = Preferences::default();
    check(
        &mut failures,
        "1.6 旧偏好文件缺 sidebar_width 时不报错并取配置初值",
        prefs::load(&prefs_path).sidebar_width.is_none()
            && prefs::sidebar_width(&bare, &ui) == ui.sidebar_width,
    );
    let stored = Preferences {
        sidebar_width: Some(30),
        sidebar_section_split: Some(0.625),
        ..Preferences::default()
    };
    prefs::save(&prefs_path, &stored).expect("save prefs");
    check(
        &mut failures,
        "1.6 写入后读回宽度和区段比例，生效宽度取偏好",
        prefs::load(&prefs_path) == stored && prefs::sidebar_width(&stored, &ui) == 30,
    );
    let wide = Preferences {
        sidebar_width: Some(80),
        ..Preferences::default()
    };
    check(
        &mut failures,
        "1.6 偏好宽度越界时夹到上限",
        prefs::sidebar_width(&wide, &ui) == ui.sidebar_max_width,
    );

    check(
        &mut failures,
        "1.5 导航键的范围写法被拒并沿用缺省值",
        map.navigate_label(Action::FocusPaneLeft).as_deref() == Some("h")
            && map
                .diagnostics()
                .iter()
                .any(|line| line.contains("navigate_pane_left") && line.contains("1..9")),
    );

    // 4.2 滚动条的三个颜色 token
    write(
        &path,
        "[theme.custom]\nsurface_dim = \"red\"\noverlay0 = \"red\"\noverlay1 = \"red\"\n",
    );
    let (scrolled, diagnostics) = config::load(&path).expect("load");
    let (palette, _) = theme::resolve(&scrolled.theme);
    check(
        &mut failures,
        "4.2 三个滚动条颜色键生效",
        diagnostics.is_empty()
            && palette.surface_dim == Color::Red
            && palette.overlay0 == Color::Red
            && palette.overlay1 == Color::Red,
    );
    write(
        &path,
        "[theme.custom]\nsurface_dim = \"red\"\noverlay1 = \"notacolor\"\n",
    );
    let (fallback, diagnostics) = config::load(&path).expect("load");
    let (palette, _) = theme::resolve(&fallback.theme);
    check(
        &mut failures,
        "4.2 无效的滚动条颜色报该键并回退主题值",
        palette.overlay1 == theme::Palette::default().overlay1
            && palette.surface_dim == Color::Red
            && diagnostics
                .iter()
                .any(|diag| diag.key == "theme.custom.overlay1"),
    );

    // 4.3 tab bar 右侧条目与窗口标题
    write(
        &path,
        "[ui]\ntab_bar_position = \"bottom\"\n\
         tab_bar_right_separator = \" | \"\n\
         tab_bar_right = [\n\
           { type = \"zoom\" },\n\
           { type = \"hostname\" },\n\
           { type = \"datetime\" },\n\
           { type = \"text\", text = \"hi\" },\n\
           { type = \"command\", command = \"date\" },\n\
         ]\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "4.3 tab bar 位置、分隔符与五类条目",
        config.ui.tab_bar_position == config::TabBarPosition::Bottom
            && config.ui.tab_bar_right_separator == " | "
            && config.ui.tab_bar_right
                == vec![
                    config::tab_bar::TabBarRightEntry::Zoom,
                    config::tab_bar::TabBarRightEntry::Hostname,
                    config::tab_bar::TabBarRightEntry::Datetime {
                        format: "%H:%M".to_string()
                    },
                    config::tab_bar::TabBarRightEntry::Text {
                        text: "hi".to_string()
                    },
                    config::tab_bar::TabBarRightEntry::Command {
                        command: "date".to_string(),
                        interval_seconds: 5,
                        timeout_seconds: 2,
                    },
                ]
            && diagnostics.is_empty(),
    );
    write(
        &path,
        "[ui]\ntab_bar_right = [\n\
           { type = \"nope\" },\n\
           { type = \"text\" },\n\
           { type = \"datetime\", format = \"%Q\" },\n\
           { type = \"text\", text = \"kept\" },\n\
         ]\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "4.3 未知类型与缺字段逐条报下标并跳过该条",
        config.ui.tab_bar_right
            == vec![
                config::tab_bar::TabBarRightEntry::Datetime {
                    format: "%Q".to_string()
                },
                config::tab_bar::TabBarRightEntry::Text {
                    text: "kept".to_string()
                },
            ]
            && diagnostics
                .iter()
                .filter(|diag| diag.key == "ui.tab_bar_right")
                .count()
                == 2
            && diagnostics
                .iter()
                .any(|diag| diag.message.contains("[0]"))
            && diagnostics
                .iter()
                .any(|diag| diag.message.contains("[1]")),
    );
    let many = (0..17)
        .map(|_| "{ type = \"zoom\" }")
        .collect::<Vec<_>>()
        .join(",\n  ");
    write(&path, &format!("[ui]\ntab_bar_right = [\n  {many},\n]\n"));
    let (config, _) = config::load(&path).expect("load");
    let lines = config::ui_diagnostics(&config.ui);
    check(
        &mut failures,
        "4.3 超过 16 条时报超限并保留前 16 条",
        config.ui.tab_bar_right.len() == 17
            && lines
                .iter()
                .any(|line| line.contains("at most 16 entries")),
    );
    write(
        &path,
        "[ui]\ntab_bar_right = [\n\
           { type = \"command\", command = \"  \" },\n\
           { type = \"command\", command = \"date\", interval_seconds = 0 },\n\
           { type = \"command\", command = \"date\", timeout_seconds = 3601 },\n\
         ]\n",
    );
    let (config, _) = config::load(&path).expect("load");
    let lines = config::ui_diagnostics(&config.ui);
    check(
        &mut failures,
        "4.3 空命令与越界秒数逐条给出原因",
        lines.iter().any(|line| line.contains("command is empty"))
            && lines
                .iter()
                .any(|line| line.contains("interval_seconds must be at least 1"))
            && lines
                .iter()
                .any(|line| line.contains("timeout_seconds may be at most 3600")),
    );
    write(
        &path,
        "[ui]\nwindow_title = \"{{hostname}}: {workspace} — {tab}\"\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "4.3 窗口标题模板读到原串且不报诊断",
        config.ui.window_title == "{{hostname}}: {workspace} — {tab}" && diagnostics.is_empty(),
    );
    write(&path, "[ui]\nwindow_title = \"{tab\"\n");
    let (config, _) = config::load(&path).expect("load");
    check(
        &mut failures,
        "4.3 未闭合括号的模板报出键与原因",
        config.ui.window_title == "{tab"
            && config::ui_diagnostics(&config.ui)
                .iter()
                .any(|line| line.contains("ui.window_title") && line.contains("unclosed")),
    );
    write(&path, "[ui]\nwindow_title = \"\"\n");
    let (config, _) = config::load(&path).expect("load");
    check(
        &mut failures,
        "4.3 空模板关闭标题且不报诊断",
        config.ui.window_title.is_empty() && config::ui_diagnostics(&config.ui).is_empty(),
    );

    // 4.7 [ui] mobile_width_threshold
    check(
        &mut failures,
        "4.7 mobile_width_threshold 缺省为 64",
        Ui::default().mobile_width_threshold == 64
            && config::DEFAULT_MOBILE_WIDTH_THRESHOLD == 64,
    );
    write(&path, "[ui]\nmobile_width_threshold = 100\n");
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "4.7 mobile_width_threshold = 100 生效",
        config.ui.mobile_width_threshold == 100 && diagnostics.is_empty(),
    );
    write(
        &path,
        "[ui]\nmobile_width_threshold = \"wide\"\nsidebar_min_width = 30\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "4.7 mobile_width_threshold 非整数报键名与行号且其它键仍生效",
        config.ui.mobile_width_threshold == 64
            && config.ui.sidebar_min_width == 30
            && diagnostics.iter().any(|diag| {
                diag.key == "ui.mobile_width_threshold"
                    && diag.line == 2
                    && diag.message.contains("整数")
            }),
    );

    // 1.1 侧栏启动值、agent 排序与状态图标缺省
    check(
        &mut failures,
        "1.1 sidebar_start_collapsed 缺省 false、agent_panel_sort 缺省 spaces、status_indicators 缺省 dots",
        !Config::defaults().ui.sidebar_start_collapsed
            && Config::defaults().ui.agent_panel_sort == AgentPanelSort::Spaces
            && Config::defaults().ui.status_indicators == StatusIndicatorStyle::Dots,
    );

    // 1.2 三个 ui 键的取值与别名
    write(
        &path,
        "[ui]\nsidebar_start_collapsed = true\nagent_panel_sort = \"priority\"\nstatus_indicators = \"symbols\"\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.2 三个 ui 键按配置生效",
        config.ui.sidebar_start_collapsed
            && config.ui.agent_panel_sort == AgentPanelSort::Priority
            && config.ui.status_indicators == StatusIndicatorStyle::Symbols
            && diagnostics.is_empty(),
    );
    write(&path, "[ui]\nagent_panel_sort = \"workspaces\"\n");
    let (config, _) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.2 agent_panel_sort 接受上游别名 workspaces",
        config.ui.agent_panel_sort == AgentPanelSort::Spaces,
    );
    write(
        &path,
        "[ui]\nagent_panel_sort = \"random\"\nstatus_indicators = \"blocks\"\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.2 两个枚举的非法值报键名并保持缺省",
        config.ui.agent_panel_sort == AgentPanelSort::Spaces
            && config.ui.status_indicators == StatusIndicatorStyle::Dots
            && diagnostics.iter().any(|diag| diag.key == "ui.agent_panel_sort")
            && diagnostics.iter().any(|diag| diag.key == "ui.status_indicators"),
    );

    // 1.3 启动初值与已保存的开关
    let unset = Preferences::default();
    let mut collapsed_ui = Ui::default();
    collapsed_ui.sidebar_start_collapsed = true;
    check(
        &mut failures,
        "1.3 没有保存值时启动收起按 ui.sidebar_start_collapsed 生效",
        !prefs::sidebar_expanded(&unset, &collapsed_ui)
            && prefs::sidebar_expanded(&unset, &Ui::default()),
    );
    let saved = Preferences {
        sidebar_visible: Some(true),
        ..Preferences::default()
    };
    check(
        &mut failures,
        "1.3 已保存的开关优先于启动值",
        prefs::sidebar_expanded(&saved, &collapsed_ui),
    );
    let legacy = dir.join("state").join("hertc").join("legacy.toml");
    fs::write(&legacy, "sidebar_visible = false\n").expect("write legacy prefs");
    check(
        &mut failures,
        "1.3 旧偏好文件的 sidebar_visible 仍可读回",
        prefs::load(&legacy).sidebar_visible == Some(false),
    );

    // 1.4 [[keys.command]] 的表项
    write(
        &path,
        "[keys]\nnew_tab = \"ctrl+y\"\n\n[[keys.command]]\nkey = \"prefix+g\"\ncommand = \"echo hi\"\n\n[[keys.command]]\nkey = \"prefix+shift+g\"\ncommand = \"htop\"\ntype = \"pane\"\ndescription = \"监控\"\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.4 命令表解析出两条且缺省 type 为 shell",
        config.commands.len() == 2
            && config.commands[0].key == "prefix+g"
            && config.commands[0].command == "echo hi"
            && config.commands[0].kind == CommandKind::Shell
            && config.commands[1].kind == CommandKind::Pane
            && config.commands[1].description.as_deref() == Some("监控")
            && diagnostics.is_empty(),
    );
    check(
        &mut failures,
        "1.4 命令表不影响同一 [keys] 下的动作键位",
        config.keys.iter().any(|(name, _)| name == "new_tab"),
    );

    // 1.5 命令表的诊断
    write(
        &path,
        "[[keys.command]]\nkey = \"prefix+g\"\ncommand = \"  \"\n\n[[keys.command]]\nkey = \"prefix+h\"\ncommand = \"x\"\ntype = \"overlay\"\n\n[[keys.command]]\ncommand = \"x\"\n",
    );
    let (config, diagnostics) = config::load(&path).expect("load");
    check(
        &mut failures,
        "1.5 空命令、非法 type 与缺 key 逐条报出并跳过",
        config.commands.is_empty()
            && diagnostics.iter().any(|diag| diag.key == "keys.command[0].command")
            && diagnostics.iter().any(|diag| diag.key == "keys.command[1].type")
            && diagnostics.iter().any(|diag| diag.key == "keys.command[2].key"),
    );

    check_auto_switch(&mut failures, &path);
    let settings_path = dir.join("settings.toml");
    let invalid = "[ui\nstatus_indicators = 'dots'\n";
    write(&settings_path, invalid);
    let edit = config::ConfigEdit::StatusIndicators(config::StatusIndicatorStyle::Symbols);
    let rejected = config::write::write_edit(&settings_path, edit);
    check(
        &mut failures,
        "7.1 Settings 保存失败保留磁盘原文并返回原因",
        rejected.is_err_and(|reason| reason.contains("settings.toml"))
            && fs::read_to_string(&settings_path).expect("read Settings fixture") == invalid,
    );
    let original = "# keep header\n[ui]\nstatus_indicators = 'dots' # keep choice\nmouse_capture = false\n[theme]\nname = 'nord' # keep theme\n";
    write(&settings_path, original);
    let saved = config::write::write_edit(&settings_path, edit);
    let (settings, diagnostics) = config::load(&settings_path).expect("reload Settings fixture");
    check(
        &mut failures,
        "7.1 Settings 修复后重试保留注释、其他值和分节",
        saved.is_ok()
            && diagnostics.is_empty()
            && settings.ui.status_indicators == config::StatusIndicatorStyle::Symbols
            && fs::read_to_string(&settings_path).expect("read saved settings")
                == original.replace("'dots'", "\"symbols\""),
    );

    if !keep_fixtures {
        let _ = fs::remove_dir_all(&dir);
    }

    println!("failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
}
