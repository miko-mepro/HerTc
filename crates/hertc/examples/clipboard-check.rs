//! 验证剪贴板通道选择、OSC 52 编解码、平台工具执行与 OSC 采集上限。

#[cfg(unix)]
mod check_suite {
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::process;

    use base64::Engine as _;
    use hc_vt::OscScanner;
    use hertc::clipboard::{
        ClipboardEnv, PaneClipboard, WritePlan, execute, osc52_sequence, pane_osc52, plan,
    };

    fn check(failures: &mut u32, what: &str, ok: bool) {
        println!("{} {what}", if ok { "PASS" } else { "FAIL" });
        if !ok {
            *failures += 1;
        }
    }

    fn write_script(path: &Path, body: &str) {
        std::fs::write(path, body).expect("write script");
        let mut permissions = std::fs::metadata(path)
            .expect("script metadata")
            .permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(path, permissions).expect("chmod script");
    }

    pub fn run() {
        let mut failures = 0u32;

        // ---- plan：SSH / VS Code / WSL 环境只用 OSC 52 ----
        let all_tools = |_: &str| true;
        let remote_envs = [
            (
                "SSH_CONNECTION",
                ClipboardEnv {
                    ssh_connection: true,
                    ..Default::default()
                },
            ),
            (
                "SSH_TTY",
                ClipboardEnv {
                    ssh_tty: true,
                    ..Default::default()
                },
            ),
            (
                "VSCODE_IPC_HOOK_CLI",
                ClipboardEnv {
                    vscode_ipc_hook: true,
                    ..Default::default()
                },
            ),
            (
                "WSL_DISTRO_NAME",
                ClipboardEnv {
                    wsl: true,
                    ..Default::default()
                },
            ),
        ];
        for (label, env) in remote_envs {
            check(
                &mut failures,
                &format!("1.1 {label} 环境只用 OSC 52"),
                plan("hello", env, all_tools) == WritePlan::Osc52(osc52_sequence("hello")),
            );
        }

        // ---- plan：本机按 wl-copy、xclip、pbcopy 的顺序选路 ----
        let only_wl = |name: &str| name == "wl-copy";
        check(
            &mut failures,
            "1.2 只有 wl-copy 时选 wl-copy",
            plan("hello", ClipboardEnv::default(), only_wl) == WritePlan::Command("wl-copy"),
        );
        let only_xclip = |name: &str| name == "xclip";
        check(
            &mut failures,
            "1.3 只有 xclip 时选 xclip",
            plan("hello", ClipboardEnv::default(), only_xclip) == WritePlan::Command("xclip"),
        );
        let no_tools = |_: &str| false;
        check(
            &mut failures,
            "1.4 没有平台工具时回退 OSC 52",
            plan("hello", ClipboardEnv::default(), no_tools)
                == WritePlan::Osc52(osc52_sequence("hello")),
        );

        // ---- osc52_sequence：前缀、终止符与 base64 载荷 ----
        let sequence = osc52_sequence("hello");
        let prefix = b"\x1b]52;c;";
        check(
            &mut failures,
            "2.1 OSC 52 以 ESC ] 52 ; c ; 开头",
            sequence.starts_with(prefix),
        );
        check(
            &mut failures,
            "2.2 OSC 52 以 BEL 结尾",
            sequence.last() == Some(&0x07),
        );
        let encoded = &sequence[prefix.len()..sequence.len() - 1];
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok());
        check(
            &mut failures,
            "2.3 OSC 52 载荷解码回原文",
            decoded.as_deref() == Some("hello"),
        );

        // ---- execute：临时目录里的假平台工具 ----
        let temp = std::env::temp_dir().join(format!(
            "hertc-clipboard-check-{}",
            process::id()
        ));
        std::fs::create_dir_all(&temp).expect("temp dir");
        let original_path = std::env::var_os("PATH");
        // SAFETY: 本示例单线程运行；隔离后只启动临时目录里的假工具与故意缺失的命令。
        unsafe { std::env::set_var("PATH", &temp) };

        let payload = temp.join("payload");
        let wl_copy = temp.join("wl-copy");
        write_script(
            &wl_copy,
            &format!("#!/bin/sh\n/bin/cat > '{}'\n", payload.display()),
        );
        let text = "剪贴板 hello\n第二行\n";
        let wl_result = execute(&WritePlan::Command("wl-copy"), text);
        check(&mut failures, "3.1 假 wl-copy 执行成功", wl_result.is_ok());
        check(
            &mut failures,
            "3.2 写入内容按 UTF-8 原样落盘",
            std::fs::read_to_string(&payload).ok().as_deref() == Some(text),
        );

        let args_file = temp.join("xclip-args");
        let xclip_payload = temp.join("xclip-payload");
        let xclip = temp.join("xclip");
        write_script(
            &xclip,
            &format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\n/bin/cat > '{}'\n",
                args_file.display(),
                xclip_payload.display()
            ),
        );
        let xclip_result = execute(&WritePlan::Command("xclip"), "xclip text");
        let args = std::fs::read_to_string(&args_file).unwrap_or_default();
        check(
            &mut failures,
            "3.3 xclip 带 -selection clipboard",
            xclip_result.is_ok() && args == "-selection\nclipboard\n",
        );
        check(
            &mut failures,
            "3.4 xclip 收到标准输入",
            std::fs::read_to_string(&xclip_payload).ok().as_deref() == Some("xclip text"),
        );

        write_script(&wl_copy, "#!/bin/sh\nexit 7\n");
        let failed = execute(&WritePlan::Command("wl-copy"), "x");
        check(
            &mut failures,
            "3.5 非零退出返回带原因的错误",
            matches!(&failed, Err(reason) if !reason.is_empty()),
        );

        let missing = execute(&WritePlan::Command("hertc-check-no-such-tool"), "x");
        check(&mut failures, "3.6 命令不存在返回错误", missing.is_err());

        check(
            &mut failures,
            "3.7 OSC 52 计划不走 execute",
            execute(&WritePlan::Osc52(osc52_sequence("x")), "x").is_ok(),
        );

        match original_path {
            // SAFETY: 单线程运行，恢复检查前的 PATH。
            Some(path) => unsafe { std::env::set_var("PATH", path) },
            // SAFETY: 单线程运行，恢复检查前的 PATH。
            None => unsafe { std::env::remove_var("PATH") },
        }

        // ---- pane_osc52：pane 子程序的写请求 ----
        check(
            &mut failures,
            "4.1 解码 pane 的复制请求",
            pane_osc52("52", "c;aGVsbG8=") == PaneClipboard::Copy("hello".into()),
        );
        check(
            &mut failures,
            "4.2 选择目标为空也按 c 处理",
            pane_osc52("52", ";aGVsbG8=") == PaneClipboard::Copy("hello".into()),
        );
        check(
            &mut failures,
            "4.3 查询形态不写",
            pane_osc52("52", "c;?") == PaneClipboard::Ignore,
        );
        check(
            &mut failures,
            "4.4 非 52 命令不写",
            pane_osc52("2", "c;aGVsbG8=") == PaneClipboard::Ignore,
        );
        check(
            &mut failures,
            "4.5 非法 base64 报 Invalid",
            pane_osc52("52", "c;not base64!") == PaneClipboard::Invalid,
        );
        let non_utf8 = base64::engine::general_purpose::STANDARD.encode([0xffu8, 0xfeu8]);
        check(
            &mut failures,
            "4.6 非 UTF-8 载荷报 Invalid",
            pane_osc52("52", &format!("c;{non_utf8}")) == PaneClipboard::Invalid,
        );

        // ---- OscScanner：载荷上限与分片拼接 ----
        let big = "A".repeat(5000);
        let big_sequence = format!("\x1b]52;c;{big}\x07");

        let mut narrow = OscScanner::with_max_body_bytes(4096).expect("narrow scanner");
        let mut narrow_seen = Vec::new();
        narrow.feed(big_sequence.as_bytes(), |command| narrow_seen.push(command));
        check(
            &mut failures,
            "5.1 超过 4096 的载荷不回调",
            narrow_seen.is_empty(),
        );
        check(
            &mut failures,
            "5.2 超限丢弃计数加一",
            narrow.dropped() == 1,
        );

        let mut wide = OscScanner::with_max_body_bytes(1 << 20).expect("wide scanner");
        let mut wide_seen = Vec::new();
        wide.feed(big_sequence.as_bytes(), |command| wide_seen.push(command));
        check(
            &mut failures,
            "5.3 大上限下同一载荷完整回调",
            wide_seen.len() == 1
                && wide_seen[0].command == "52"
                && wide_seen[0].payload == format!("c;{big}"),
        );
        check(
            &mut failures,
            "5.4 大上限下丢弃计数不变",
            wide.dropped() == 0,
        );

        let split_text = "hello, clipboard";
        let full = osc52_sequence(split_text);
        let cut = full.len() / 2;
        let mut split = OscScanner::with_max_body_bytes(1 << 20).expect("split scanner");
        let mut split_seen = Vec::new();
        split.feed(&full[..cut], |command| split_seen.push(command));
        split.feed(&full[cut..], |command| split_seen.push(command));
        let expected_payload = format!(
            "c;{}",
            base64::engine::general_purpose::STANDARD.encode(split_text.as_bytes())
        );
        check(
            &mut failures,
            "5.5 分片到达的 OSC 52 拼出完整载荷",
            split_seen.len() == 1
                && split_seen[0].command == "52"
                && split_seen[0].payload == expected_payload,
        );

        let _ = std::fs::remove_dir_all(&temp);

        println!("failures={failures}");
        if failures > 0 {
            process::exit(1);
        }
    }
}

#[cfg(unix)]
fn main() {
    check_suite::run();
}

#[cfg(not(unix))]
fn main() {
    println!("FAIL clipboard-check 只在 unix 上运行平台工具检查");
    println!("failures=1");
    std::process::exit(1);
}
