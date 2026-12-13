//! 验证外层终端通知序列与桌面通知的命令构造、跳过与回落。
//!
//! 只断言字节序列与命令行参数，不写标准输出、不启动任何外部命令。

use hertc::notify::system::{self, Platform};
use hertc::notify::terminal::{self, Backend, TerminalEnv};

fn check(failures: &mut u32, what: &str, ok: bool) {
    println!("{} {what}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *failures += 1;
    }
}

fn env(term_program: Option<&str>, term: Option<&str>) -> TerminalEnv {
    TerminalEnv {
        term_program: term_program.map(str::to_string),
        term: term.map(str::to_string),
        kitty_window_id: false,
        tmux: false,
    }
}

fn main() {
    let mut failures = 0u32;

    // ---- backend 选择 ----
    check(
        &mut failures,
        "1.1 TERM_PROGRAM=ghostty 选 Ghostty",
        terminal::backend(&env(Some("ghostty"), None)) == Some(Backend::Ghostty),
    );
    check(
        &mut failures,
        "1.2 TERM_PROGRAM=iTerm.app 选 iTerm2",
        terminal::backend(&env(Some("iTerm.app"), None)) == Some(Backend::Iterm2),
    );
    check(
        &mut failures,
        "1.3 TERM_PROGRAM=WezTerm 选 WezTerm",
        terminal::backend(&env(Some("WezTerm"), None)) == Some(Backend::WezTerm),
    );
    check(
        &mut failures,
        "1.4 KITTY_WINDOW_ID 选 Kitty",
        terminal::backend(&TerminalEnv {
            kitty_window_id: true,
            ..TerminalEnv::default()
        }) == Some(Backend::Kitty),
    );
    check(
        &mut failures,
        "1.5 TERM=xterm-kitty 选 Kitty",
        terminal::backend(&env(None, Some("xterm-kitty"))) == Some(Backend::Kitty),
    );
    check(
        &mut failures,
        "1.6 TERM=xterm-ghostty 选 Ghostty",
        terminal::backend(&env(None, Some("xterm-ghostty"))) == Some(Backend::Ghostty),
    );
    check(
        &mut failures,
        "1.7 TERM 含 wezterm 选 WezTerm",
        terminal::backend(&env(None, Some("wezterm-term"))) == Some(Backend::WezTerm),
    );
    check(
        &mut failures,
        "1.8 普通终端没有 backend",
        terminal::backend(&env(None, Some("xterm-256color"))).is_none(),
    );

    // ---- OSC 9 与 OSC 99 的完整字节 ----
    let ghostty = env(Some("ghostty"), None);
    check(
        &mut failures,
        "2.1 Ghostty 用 OSC 9 且拼出标题与正文",
        terminal::sequence(&ghostty, "agent done", Some("ws · 1"))
            == Some("\x1b]9;agent done: ws · 1\x1b\\".as_bytes().to_vec()),
    );
    let iterm = env(Some("iTerm.app"), None);
    check(
        &mut failures,
        "2.2 iTerm2 用 OSC 9",
        terminal::sequence(&iterm, "agent done", Some("ws · 1"))
            == Some("\x1b]9;agent done: ws · 1\x1b\\".as_bytes().to_vec()),
    );
    let wezterm = env(Some("WezTerm"), None);
    check(
        &mut failures,
        "2.3 WezTerm 用 OSC 9",
        terminal::sequence(&wezterm, "agent done", None)
            == Some(b"\x1b]9;agent done\x1b\\".to_vec()),
    );

    let kitty = env(None, Some("xterm-kitty"));
    check(
        &mut failures,
        "2.4 Kitty 有正文时写两条 OSC 99",
        terminal::sequence(&kitty, "pi finished", Some("ws · 1"))
            == Some(
                "\x1b]99;i=1:d=0;pi finished\x1b\\\x1b]99;i=1:p=body;ws · 1\x1b\\"
                    .as_bytes()
                    .to_vec(),
            ),
    );
    check(
        &mut failures,
        "2.5 Kitty 无正文时只写标题",
        terminal::sequence(&kitty, "pi finished", None)
            == Some(b"\x1b]99;;pi finished\x1b\\".to_vec()),
    );
    check(
        &mut failures,
        "2.6 空正文按无正文处理",
        terminal::sequence(&kitty, "pi finished", Some(""))
            == Some(b"\x1b]99;;pi finished\x1b\\".to_vec()),
    );

    // ---- tmux passthrough ----
    let tmux = TerminalEnv {
        term_program: Some("ghostty".to_string()),
        tmux: true,
        ..TerminalEnv::default()
    };
    check(
        &mut failures,
        "3.1 tmux 下整段包进 passthrough 并转义 ESC",
        terminal::sequence(&tmux, "T", None)
            == Some(b"\x1bPtmux;\x1b\x1b]9;T\x1b\x1b\\\x1b\\".to_vec()),
    );

    // ---- 文本清洗 ----
    check(
        &mut failures,
        "4.1 去掉 ESC/BEL/ST 并把换行折成空格",
        terminal::sequence(&ghostty, "a\x1bb\x07c\u{9c}d", None)
            == Some(b"\x1b]9;abcd\x1b\\".to_vec()),
    );
    check(
        &mut failures,
        "4.2 标题与正文的换行、tab 折成空格",
        terminal::sequence(&ghostty, "t\n\tb", Some("c\r\nd"))
            == Some(b"\x1b]9;t  b: c  d\x1b\\".to_vec()),
    );

    // ---- 桌面通知：Linux 跳过与参数 ----
    check(
        &mut failures,
        "5.1 Linux 无桌面会话时没有命令",
        system::commands_for(Platform::Linux, false, "T", Some("B")).is_empty(),
    );
    check(
        &mut failures,
        "5.2 Linux 用 notify-send --app-name Herdr --",
        system::commands_for(Platform::Linux, true, "T", Some("B"))
            == vec![(
                "notify-send".to_string(),
                vec![
                    "--app-name".to_string(),
                    "Herdr".to_string(),
                    "--".to_string(),
                    "T".to_string(),
                    "B".to_string(),
                ],
            )],
    );
    check(
        &mut failures,
        "5.3 无正文时只传标题",
        system::commands_for(Platform::Linux, true, "T", None)
            == vec![(
                "notify-send".to_string(),
                vec![
                    "--app-name".to_string(),
                    "Herdr".to_string(),
                    "--".to_string(),
                    "T".to_string(),
                ],
            )],
    );

    // ---- 桌面通知：macOS 先 terminal-notifier 再 osascript ----
    let macos = system::commands_for(Platform::Macos, true, "T", Some("B"));
    let macos_order: Vec<&str> = macos.iter().map(|(program, _)| program.as_str()).collect();
    check(
        &mut failures,
        "6.1 macOS 命令顺序是 terminal-notifier、osascript",
        macos_order == ["terminal-notifier", "/usr/bin/osascript"],
    );
    check(
        &mut failures,
        "6.2 terminal-notifier 带 -title 与 -message",
        macos.first()
            == Some(&(
                "terminal-notifier".to_string(),
                vec![
                    "-title".to_string(),
                    "T".to_string(),
                    "-message".to_string(),
                    "B".to_string(),
                ],
            )),
    );
    check(
        &mut failures,
        "6.3 osascript 用 display notification 并带标题正文",
        macos.get(1)
            == Some(&(
                "/usr/bin/osascript".to_string(),
                vec![
                    "-e".to_string(),
                    "on run argv".to_string(),
                    "-e".to_string(),
                    "display notification (item 2 of argv) with title (item 1 of argv)"
                        .to_string(),
                    "-e".to_string(),
                    "end run".to_string(),
                    "T".to_string(),
                    "B".to_string(),
                ],
            )),
    );

    // ---- emit_with：跳过、首个成功与全部失败 ----
    check(
        &mut failures,
        "7.1 没有命令时返回跳过",
        system::emit_with(Vec::new(), |_, _| Ok(())) == Ok(false),
    );

    let mut tried = Vec::new();
    let ok = system::emit_with(macos.clone(), |program, _| {
        tried.push(program.to_string());
        if program == "/usr/bin/osascript" {
            Ok(())
        } else {
            Err("未安装".to_string())
        }
    });
    check(
        &mut failures,
        "7.2 首个失败后回落下一个并返回成功",
        ok == Ok(true)
            && tried == ["terminal-notifier".to_string(), "/usr/bin/osascript".to_string()],
    );

    let failed = system::emit_with(macos, |_, _| Err("拒绝".to_string()));
    check(
        &mut failures,
        "7.3 全部失败时返回带原因的错误",
        matches!(&failed, Err(reason) if reason.contains("桌面通知全部失败")),
    );

    println!("failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
}
