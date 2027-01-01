//! 验证 integration 的路径、asset、恢复指令编码、状态与可用性（无需 core）。
//!
//! 恢复指令的 MAC 不在这里重写：字节序列由 asset 自己生成，这里用
//! `sha256sum` 对同一 body 复算，并与 core `resume/protocol.rs` 测试里的
//! 已发布向量对齐。

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use hertc::integration::assets;
use hertc::integration::config;
use hertc::integration::targets::{self, Availability, Environment, ParseError, StatusInput};
use hertc::integration::{Status, Target};

const CORE_TOKEN: &str = "dummy-token-replace-me";
const CORE_CLEAR_BODY: &str = "pid=74877:time=1795543200:clear=1";
const CORE_CLEAR_MAC: &str = "c30603369f98fef581a4098be889175b0c74f0641e49f8b25f4326cb38f97c93";
const CORE_LAZYGIT_BODY: &str =
    "pid=74877:time=1795543200:argv=bGF6eWdpdA==:cwd=L2hvbWUvdXNlci9zcmMvcHJvamVjdA==";
const CORE_LAZYGIT_MAC: &str = "35cb909805c380336efd3689a125acc774a9dec8422a1d21492ebec06ca758e1";

fn check(failures: &mut u32, what: &str, ok: bool) {
    println!("{} {what}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *failures += 1;
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = PathBuf::from("/tmp/opencode")
        .join(format!("integration-check-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn run_env_script(vars: &[(&str, Option<&str>)]) -> Output {
    let mut command = Command::new("/bin/sh");
    command.arg("-c").arg(targets::ENV_SCRIPT);
    command.env_clear();
    for (key, value) in vars {
        if let Some(value) = value {
            command.env(key, value);
        }
    }
    command.output().expect("run ENV_SCRIPT")
}

fn run_script(script: &str, vars: &[(&str, Option<&str>)]) -> Output {
    let mut command = Command::new("/bin/sh");
    command.arg("-c").arg(script);
    command.env_clear();
    for (key, value) in vars {
        if let Some(value) = value {
            command.env(key, value);
        }
    }
    command.output().expect("run availability script")
}

fn run_asset(
    content: &str,
    dir: &Path,
    token: Option<&str>,
    path_env: &str,
    cwd: &Path,
    input: &str,
) -> Output {
    let script = dir.join("asset.sh");
    fs::write(&script, content).expect("write asset copy");
    let mut command = Command::new("/bin/sh");
    command.arg(&script).arg("session");
    command.current_dir(cwd);
    command.env_clear();
    command.env("PATH", path_env);
    if let Some(token) = token {
        command.env("OSC7577_TOKEN", token);
    }
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().expect("spawn asset");
    child
        .stdin
        .as_mut()
        .expect("asset stdin")
        .write_all(input.as_bytes())
        .expect("write asset stdin");
    child.wait_with_output().expect("wait asset")
}

fn sha256_hex(text: &str) -> String {
    let mut child = Command::new("sha256sum")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn sha256sum");
    child
        .stdin
        .as_mut()
        .expect("sha256sum stdin")
        .write_all(text.as_bytes())
        .expect("write sha256sum stdin");
    let output = child.wait_with_output().expect("wait sha256sum");
    String::from_utf8(output.stdout)
        .expect("sha256sum output is utf-8")
        .split_whitespace()
        .next()
        .expect("sha256sum field")
        .to_owned()
}

fn path_of(home: &str, parts: &[&str]) -> PathBuf {
    let mut path = PathBuf::from(home);
    for part in parts {
        path.push(part);
    }
    path
}

/// 拆出 `ESC ] 7577 ; body :mac=hex ESC \` 里的 body 与 mac。
fn split_frame(output: &[u8]) -> Option<(String, String)> {
    let text = std::str::from_utf8(output).ok()?;
    let body = text.strip_prefix("\x1b]7577;")?;
    let body = body.strip_suffix("\x1b\\")?;
    let (body, mac) = body.rsplit_once(":mac=")?;
    Some((body.to_owned(), mac.to_owned()))
}

fn field<'a>(body: &'a str, key: &str) -> Option<&'a str> {
    let prefix = format!("{key}=");
    body.split(':').find_map(|pair| pair.strip_prefix(&prefix))
}

fn decode(text: &str) -> String {
    String::from_utf8(STANDARD.decode(text).expect("base64 field")).expect("utf-8 argv")
}

fn main() {
    let mut failures = 0;

    // 2.1 路径解析
    let defaults = run_env_script(&[("HOME", Some("/home/tester"))]);
    let env = Environment::parse(&defaults.stdout).expect("parse default environment");
    let paths = env.paths().expect("default target paths");
    let home = "/home/tester";
    let pi_paths = &paths[Target::Pi.index()];
    let opencode_paths = &paths[Target::Opencode.index()];
    let claude_paths = &paths[Target::Claude.index()];
    let codex_paths = &paths[Target::Codex.index()];
    check(
        &mut failures,
        "2.1 默认 pi 路径",
        pi_paths.config_dir == path_of(home, &[".pi", "agent"])
            && pi_paths.asset_path
                == path_of(
                    home,
                    &[".pi", "agent", "extensions", "herdr-agent-state.ts"],
                ),
    );
    check(
        &mut failures,
        "2.1 默认 opencode 路径",
        opencode_paths.config_dir == path_of(home, &[".config", "opencode"])
            && opencode_paths.asset_path
                == path_of(
                    home,
                    &[".config", "opencode", "plugins", "herdr-agent-state.js"],
                )
            && opencode_paths.state_dir.as_deref()
                == Some(path_of(home, &[".local", "state", "opencode"]).as_path()),
    );
    check(
        &mut failures,
        "2.1 默认 claude 路径",
        claude_paths.config_dir == path_of(home, &[".claude"])
            && claude_paths.asset_path
                == path_of(home, &[".claude", "hooks", "herdr-agent-state.sh"])
            && claude_paths.config_paths == vec![path_of(home, &[".claude", "settings.json"])],
    );
    check(
        &mut failures,
        "2.1 默认 codex 路径",
        codex_paths.config_dir == path_of(home, &[".codex"])
            && codex_paths.asset_path == path_of(home, &[".codex", "herdr-agent-state.sh"])
            && codex_paths.config_paths
                == vec![
                    path_of(home, &[".codex", "hooks.json"]),
                    path_of(home, &[".codex", "config.toml"]),
                ],
    );

    let overrides = run_env_script(&[
        ("HOME", Some("/home/tester")),
        ("CLAUDE_CONFIG_DIR", Some("/opt/claude")),
        ("CODEX_HOME", Some("/opt/codex")),
        ("OPENCODE_CONFIG_DIR", Some("/opt/opencode")),
        ("XDG_CONFIG_HOME", Some("/xdg/config")),
        ("XDG_STATE_HOME", Some("/xdg/state")),
        ("PI_CODING_AGENT_DIR", Some("/opt/pi")),
    ]);
    let env = Environment::parse(&overrides.stdout).expect("parse override environment");
    let paths = env.paths().expect("override target paths");
    check(
        &mut failures,
        "2.1 覆盖变量优先",
        paths[Target::Pi.index()].config_dir == PathBuf::from("/opt/pi")
            && paths[Target::Opencode.index()].config_dir == PathBuf::from("/opt/opencode")
            && paths[Target::Claude.index()].config_dir == PathBuf::from("/opt/claude")
            && paths[Target::Codex.index()].config_dir == PathBuf::from("/opt/codex")
            && paths[Target::Opencode.index()].state_dir.as_deref()
                == Some(Path::new("/xdg/state/opencode")),
    );

    let xdg = run_env_script(&[
        ("HOME", Some("/home/tester")),
        ("XDG_CONFIG_HOME", Some("/xdg/config")),
    ]);
    let env = Environment::parse(&xdg.stdout).expect("parse XDG environment");
    check(
        &mut failures,
        "2.1 XDG_CONFIG_HOME 作为 opencode 默认父目录",
        env.target_paths(Target::Opencode)
            .expect("opencode paths")
            .config_dir
            == Path::new("/xdg/config/opencode"),
    );

    let tilde = run_env_script(&[
        ("HOME", Some("/home/tester")),
        ("CLAUDE_CONFIG_DIR", Some("~/alt-claude")),
        ("PI_CODING_AGENT_DIR", Some("~")),
    ]);
    let env = Environment::parse(&tilde.stdout).expect("parse tilde environment");
    check(
        &mut failures,
        "2.1 覆盖变量里的 ~ 展开到 HOME",
        env.target_paths(Target::Claude)
            .expect("claude paths")
            .config_dir
            == Path::new("/home/tester/alt-claude")
            && env.target_paths(Target::Pi).expect("pi paths").config_dir
                == Path::new("/home/tester"),
    );

    let no_home = run_env_script(&[]);
    let env = Environment::parse(&no_home.stdout).expect("parse empty environment");
    check(
        &mut failures,
        "2.1 缺 HOME 直接失败",
        matches!(env.paths(), Err(ParseError::MissingHome)),
    );
    check(
        &mut failures,
        "2.1 非法环境项直接失败",
        matches!(
            Environment::parse(b"HOME=/x\0broken"),
            Err(ParseError::Malformed(_))
        ),
    );
    check(
        &mut failures,
        "2.1 非 UTF-8 环境项直接失败",
        matches!(
            Environment::parse(b"HOME=/x\0KEY=\xff"),
            Err(ParseError::NonUtf8)
        ),
    );

    // 0.1/2.2 17 个 target 顺序与已实现 asset 内容
    let expected_order = [
        "pi",
        "omp",
        "claude",
        "codex",
        "copilot",
        "devin",
        "droid",
        "kimi",
        "opencode",
        "kilo",
        "hermes",
        "qodercli",
        "qwen",
        "cursor",
        "mastracode",
        "antigravity-cli",
        "grok",
    ];
    check(
        &mut failures,
        "0.1 Target::ALL 严格匹配上游 17 项顺序",
        Target::ALL.len() == 17 && Target::ALL.map(Target::label) == expected_order,
    );
    let all = assets::all();
    check(
        &mut failures,
        "2.2 asset 行序与 Target::ALL 一致",
        all.iter().map(|asset| asset.target).eq(Target::ALL),
    );
    for asset in all
        .iter()
        .filter(|asset| targets::PROBED_TARGETS.contains(&asset.target))
    {
        let label = asset.target.label();
        let header_id = format!("HERDR_INTEGRATION_ID={label}");
        let header_version = format!("HERDR_INTEGRATION_VERSION={}", asset.version);
        check(
            &mut failures,
            &format!("2.2 {} 文件头", label),
            asset.content.contains(&header_id)
                && asset.content.contains(&header_version)
                && targets::parse_id(asset.content) == Some(label)
                && targets::parse_version(asset.content) == Some(asset.version),
        );
        check(
            &mut failures,
            &format!("2.2 {} 落点", label),
            asset
                .content
                .contains(&format!("HERDR_INTEGRATION_ID={label}\n")),
        );
    }
    for target in [Target::Claude, Target::Codex] {
        let content = assets::content(target);
        check(
            &mut failures,
            &format!("2.2 {} 只发 7577", target.label()),
            content.contains("7577") && !content.contains("7501"),
        );
    }
    for target in [Target::Pi, Target::Opencode] {
        let content = assets::content(target);
        check(
            &mut failures,
            &format!("2.2 {} 同时发 7577 与 7501", target.label()),
            content.contains("7577") && content.contains("7501"),
        );
    }

    // 3.1/3.2/3.5 上下文用量上报
    for target in [Target::Pi, Target::Opencode] {
        let content = assets::content(target);
        check(
            &mut failures,
            &format!("3.2 {} 写 context 标签且版本为 3", target.label()),
            content.contains("HERDR_INTEGRATION_VERSION=3\n")
                && assets::version(target) == 3
                && content.contains("const CONTEXT_LABEL = \"context\";")
                && content.contains("spawnSync(\"hc\", [\"label\", terminal, `${CONTEXT_LABEL}=${value}`]")
                && content.contains("writeContext(\"\")"),
        );
    }
    check(
        &mut failures,
        "3.1 pi 缺 hc 时报出原因",
        assets::content(Target::Pi).contains("herdr pi integration: hc label failed")
            && assets::content(Target::Pi).contains("herdr pi integration: cannot run hc label"),
    );
    check(
        &mut failures,
        "3.1 opencode 缺 hc 时报出原因",
        assets::content(Target::Opencode).contains("herdr opencode integration: hc label failed")
            && assets::content(Target::Opencode)
                .contains("herdr opencode integration: cannot run hc label"),
    );
    for target in [Target::Claude, Target::Codex] {
        let content = assets::content(target);
        check(
            &mut failures,
            &format!("3.5 {} 不上报 context 且版本保持 1", target.label()),
            content.contains("HERDR_INTEGRATION_VERSION=1\n")
                && assets::version(target) == 1
                && !content.contains("hc label")
                && !content.contains("CONTEXT_LABEL"),
        );
    }
    let clear = config::context_clear_labels();
    check(
        &mut failures,
        "3.4 卸载清理只带 context 一个键",
        config::CONTEXT_LABEL == "context"
            && clear.len() == 1
            && clear.keys().all(|key| key == "context")
            && clear.get("context").is_some_and(String::is_empty),
    );
    check(
        &mut failures,
        "2.2 claude 使用 claude --resume",
        assets::content(Target::Claude).contains("b64 claude")
            && assets::content(Target::Claude).contains("b64 --resume"),
    );
    check(
        &mut failures,
        "2.2 codex 使用 codex resume",
        assets::content(Target::Codex).contains("b64 codex")
            && assets::content(Target::Codex).contains("b64 resume"),
    );
    for target in [Target::Pi, Target::Opencode] {
        let content = assets::content(target);
        check(
            &mut failures,
            &format!("2.2 {} 使用 --session", target.label()),
            content.contains(&format!("AGENT = \"{}\"", target.label()))
                && content.contains("b64(\"--session\")"),
        );
        check(
            &mut failures,
            &format!("2.3 {} 编码使用 sha256 与标准 base64", target.label()),
            content.contains("createHash(\"sha256\")")
                && content.contains("toString(\"base64\")")
                && content.contains("`${body}:${TOKEN}`")
                && content.contains("`\\x1b]7577;${body}:mac=${mac}\\x1b\\\\`")
                && content.contains("pid=${process.pid}")
                && content.contains("time=${time}")
                && content.contains("cwd=${b64(cwd)}")
                && content.contains("Math.floor(Date.now() / 1000)"),
        );
        check(
            &mut failures,
            &format!("2.3 {} 状态序列使用 7501", target.label()),
            content.contains("`\\x1b]7501;state=${state}:app=${AGENT}\\x1b\\\\`"),
        );
    }
    for target in [Target::Claude, Target::Codex] {
        check(
            &mut failures,
            &format!("2.5 {} 是 sh hook 且检查工具", target.label()),
            assets::content(target).starts_with("#!/bin/sh\n")
                && assets::content(target).contains("command -v"),
        );
    }

    // 2.3 恢复指令编码：sha256sum 与 core 已发布向量对齐
    check(
        &mut failures,
        "2.3 MAC 算法对齐 core clear 向量",
        sha256_hex(&format!("{CORE_CLEAR_BODY}:{CORE_TOKEN}")) == CORE_CLEAR_MAC,
    );
    check(
        &mut failures,
        "2.3 MAC 算法对齐 core lazygit 向量",
        sha256_hex(&format!("{CORE_LAZYGIT_BODY}:{CORE_TOKEN}")) == CORE_LAZYGIT_MAC,
    );

    let token = "integration-check-token";
    let cwd = temp_dir("cwd");
    let cwd_canonical = fs::canonicalize(&cwd).expect("canonical cwd");
    let host_path = std::env::var("PATH").unwrap_or_default();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_secs();

    for (target, input, expected_argv) in [
        (
            Target::Claude,
            r#"{"session_id":"8f2c1d","hook_event_name":"SessionStart"}"#,
            vec![
                "claude".to_string(),
                "--resume".to_string(),
                "8f2c1d".to_string(),
            ],
        ),
        (
            Target::Codex,
            r#"{"session_id":"abc-123","hook_event_name":"SessionStart"}"#,
            vec![
                "codex".to_string(),
                "resume".to_string(),
                "abc-123".to_string(),
            ],
        ),
    ] {
        let output = run_asset(
            assets::content(target),
            &cwd,
            Some(token),
            &host_path,
            &cwd,
            input,
        );
        let Some((body, mac)) = split_frame(&output.stdout) else {
            check(
                &mut failures,
                &format!("2.3 {} 输出整条 7577", target.label()),
                false,
            );
            continue;
        };
        let pid = field(&body, "pid").unwrap_or_default();
        let time = field(&body, "time").unwrap_or_default();
        let expected_argv_b64 = expected_argv
            .iter()
            .map(|part| STANDARD.encode(part.as_bytes()))
            .collect::<Vec<_>>()
            .join(",");
        let expected_cwd_b64 = STANDARD.encode(cwd_canonical.to_string_lossy().as_bytes());
        let expected_body = format!(
            "pid={pid}:time={time}:argv={expected_argv_b64}:cwd={expected_cwd_b64}"
        );
        let expected_mac = sha256_hex(&format!("{expected_body}:{token}"));
        let expected_frame = format!("\x1b]7577;{expected_body}:mac={expected_mac}\x1b\\");
        check(
            &mut failures,
            &format!("0.4/2.3 {} 固定 token 整条 OSC 7577 字节序列", target.label()),
            output.stdout.as_slice() == expected_frame.as_bytes(),
        );
        check(
            &mut failures,
            &format!("2.3 {} MAC 等于 sha256(body:token)", target.label()),
            sha256_hex(&format!("{body}:{token}")) == mac,
        );
        check(
            &mut failures,
            &format!("2.3 {} pid 是数字且 time 在范围内", target.label()),
            field(&body, "pid").is_some_and(|pid| pid.parse::<u32>().is_ok())
                && field(&body, "time")
                    .and_then(|time| time.parse::<u64>().ok())
                    .is_some_and(|time| time.abs_diff(now) <= 60),
        );
        let argv = field(&body, "argv")
            .map(|argv| argv.split(',').map(decode).collect::<Vec<_>>())
            .unwrap_or_default();
        check(
            &mut failures,
            &format!("2.3 {} argv 是真实续用命令", target.label()),
            argv == expected_argv,
        );
        check(
            &mut failures,
            &format!("2.3 {} cwd 是 hook 的绝对 cwd", target.label()),
            field(&body, "cwd")
                .map(decode)
                .is_some_and(|value| PathBuf::from(&value) == cwd_canonical),
        );
    }

    // 2.3/2.5 没有 token 时不发
    let output = run_asset(
        assets::content(Target::Claude),
        &cwd,
        None,
        &host_path,
        &cwd,
        r#"{"session_id":"8f2c1d"}"#,
    );
    check(
        &mut failures,
        "2.3 没有 token 时不写序列也不报错",
        output.stdout.is_empty() && output.stderr.is_empty() && output.status.success(),
    );

    // 2.3 合法与非法 id
    let output = run_asset(
        assets::content(Target::Claude),
        &cwd,
        Some(token),
        &host_path,
        &cwd,
        r#"{"session_id":"bad id"}"#,
    );
    check(
        &mut failures,
        "2.3 非法 id 不写序列并给出原因",
        output.stdout.is_empty()
            && String::from_utf8_lossy(&output.stderr).contains("invalid session id"),
    );
    let output = run_asset(
        assets::content(Target::Codex),
        &cwd,
        Some(token),
        &host_path,
        &cwd,
        r#"{"session_id":"abc_123.def"}"#,
    );
    check(
        &mut failures,
        "2.3 合法 id 输出序列",
        split_frame(&output.stdout).is_some(),
    );

    // 2.4 三档状态
    let current = assets::content(Target::Claude);
    check(
        &mut failures,
        "2.4 文件不存在是 not_installed",
        targets::status(Target::Claude, StatusInput::default()) == Status::NotInstalled,
    );
    check(
        &mut failures,
        "2.4 版本相符是 current",
        targets::status(
            Target::Claude,
            StatusInput {
                asset: Some(current),
                ..StatusInput::default()
            },
        ) == Status::Current,
    );
    check(
        &mut failures,
        "2.4 版本不符是 outdated",
        targets::status(
            Target::Claude,
            StatusInput {
                asset: Some("# HERDR_INTEGRATION_VERSION=0\n"),
                ..StatusInput::default()
            },
        ) == Status::Outdated,
    );
    check(
        &mut failures,
        "2.4 缺版本头是 outdated",
        targets::status(
            Target::Claude,
            StatusInput {
                asset: Some("#!/bin/sh\n"),
                ..StatusInput::default()
            },
        ) == Status::Outdated,
    );

    let opencode_asset = assets::content(Target::Opencode);
    let good_tui = r#"{"plugin":["./plugins/herdr-agent-state.js"]}"#;
    let good_cli = r#"{"plugins":["./plugins/herdr-agent-state.js"]}"#;
    check(
        &mut failures,
        "2.4 opencode 版本相符且配置指向插件是 current",
        targets::status(
            Target::Opencode,
            StatusInput {
                asset: Some(opencode_asset),
                tui_configs: &[good_tui],
                cli_config: None,
                ..StatusInput::default()
            },
        ) == Status::Current,
    );
    check(
        &mut failures,
        "2.4 opencode 有 cli 配置且指向插件是 current",
        targets::status(
            Target::Opencode,
            StatusInput {
                asset: Some(opencode_asset),
                tui_configs: &[good_tui],
                cli_config: Some(good_cli),
                ..StatusInput::default()
            },
        ) == Status::Current,
    );
    check(
        &mut failures,
        "2.4 opencode JSONC 注释与尾逗号仍指向插件",
        targets::status(
            Target::Opencode,
            StatusInput {
                asset: Some(opencode_asset),
                tui_configs: &[
                    "{\n  // 用户注释\n  \"plugin\": [\"./plugins/herdr-agent-state.js\",],\n}\n",
                ],
                cli_config: None,
                ..StatusInput::default()
            },
        ) == Status::Current,
    );
    check(
        &mut failures,
        "2.4 opencode 元组形式仍指向插件",
        targets::status(
            Target::Opencode,
            StatusInput {
                asset: Some(opencode_asset),
                tui_configs: &[
                    r#"{"plugin":[["./plugins/herdr-agent-state.js",{"enabled":true}]]}"#,
                ],
                cli_config: None,
                ..StatusInput::default()
            },
        ) == Status::Current,
    );
    check(
        &mut failures,
        "2.4 opencode tui 条目被删是 outdated",
        targets::status(
            Target::Opencode,
            StatusInput {
                asset: Some(opencode_asset),
                tui_configs: &[r#"{"plugin":["./other-plugin.js"]}"#],
                cli_config: None,
                ..StatusInput::default()
            },
        ) == Status::Outdated,
    );
    check(
        &mut failures,
        "2.4 opencode tui 配置不存在是 outdated",
        targets::status(
            Target::Opencode,
            StatusInput {
                asset: Some(opencode_asset),
                ..StatusInput::default()
            },
        ) == Status::Outdated,
    );
    check(
        &mut failures,
        "2.4 opencode cli 配置条目被删是 outdated",
        targets::status(
            Target::Opencode,
            StatusInput {
                asset: Some(opencode_asset),
                tui_configs: &[good_tui],
                cli_config: Some(r#"{"plugins":[]}"#),
                ..StatusInput::default()
            },
        ) == Status::Outdated,
    );
    check(
        &mut failures,
        "2.4 opencode 配置损坏是 outdated",
        targets::status(
            Target::Opencode,
            StatusInput {
                asset: Some(opencode_asset),
                tui_configs: &["{\"plugin\": ["],
                cli_config: None,
                ..StatusInput::default()
            },
        ) == Status::Outdated,
    );
    check(
        &mut failures,
        "2.4 claude/codex 不受 opencode 配置影响",
        targets::status(
            Target::Codex,
            StatusInput {
                asset: Some(assets::content(Target::Codex)),
                ..StatusInput::default()
            },
        ) == Status::Current,
    );
    let kimi_good_cfg = targets::kimi::install_config("", Path::new("/home/tester/.kimi-code/hooks/herdr-agent-state.sh"))
        .expect("kimi valid config");
    let grok_good_cfg = targets::grok::hook_config_json(Path::new("/home/tester/.grok/hooks/herdr-agent-state.sh"));
    let kilo_good_cfg = targets::kilo::install_config("{}
").expect("kilo valid config");
    let hermes_good_manifest = targets::hermes::manifest_content();
    let hermes_good_cfg = targets::hermes::install_config("");
    for &target in targets::PROBED_TARGETS {
        let tui: &[&str] = if target == Target::Opencode {
            &[good_tui]
        } else {
            &[]
        };
        let cli = (target == Target::Opencode).then_some(good_cli);
        let cfg_kimi = [Some(kimi_good_cfg.as_str())];
        let cfg_grok = [Some(grok_good_cfg.as_str())];
        let cfg_kilo = [Some(kilo_good_cfg.as_str()), None];
        let cfg_hermes = [Some(hermes_good_manifest), Some(hermes_good_cfg.as_str())];
        let configs: &[Option<&str>] = match target {
            Target::Kimi => &cfg_kimi,
            Target::Grok => &cfg_grok,
            Target::Kilo => &cfg_kilo,
            Target::Hermes => &cfg_hermes,
            _ => &[],
        };
        let installed = StatusInput {
            asset: Some(assets::content(target)),
            tui_configs: tui,
            cli_config: cli,
            configs,
        };
        check(
            &mut failures,
            &format!("2.4 {} 三档状态", target.label()),
            targets::status(target, installed) == Status::Current
                && targets::status(
                    target,
                    StatusInput {
                        asset: None,
                        ..installed
                    },
                ) == Status::NotInstalled
                && targets::status(
                    target,
                    StatusInput {
                        asset: Some("# HERDR_INTEGRATION_VERSION=0\n"),
                        ..installed
                    },
                ) == Status::Outdated,
        );
    }

    // 2.4 可用性：命令行与解析器
    let bin = temp_dir("bin");
    for name in ["pi", "claude"] {
        let path = bin.join(name);
        fs::write(&path, "#!/bin/sh\n").expect("write fake executable");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
            .expect("chmod fake executable");
    }
    let output = run_script(
        targets::AVAILABILITY_SCRIPT,
        &[("PATH", Some(&bin.to_string_lossy()))],
    );
    let available = Availability::parse(&output.stdout).expect("parse availability");
    check(
        &mut failures,
        "2.4 可用性取目标机器 command -v",
        available.get(Target::Pi)
            && available.get(Target::Claude)
            && !available.get(Target::Opencode)
            && !available.get(Target::Codex),
    );
    check(
        &mut failures,
        "2.4 可用性按 target 读取",
        Target::ALL
            .iter()
            .all(|target| available.get(*target) == matches!(target, Target::Pi | Target::Claude)),
    );
    let sample_all_17 = b"pi=1\0omp=0\0claude=1\0codex=0\0copilot=0\0devin=0\0droid=0\0kimi=0\0opencode=0\0kilo=0\0hermes=0\0qodercli=0\0qwen=0\0cursor=0\0mastracode=0\0antigravity-cli=0\0grok=0\0";
    check(
        &mut failures,
        "2.4 可用性解析器接受固定样本",
        Availability::parse(sample_all_17)
            == Ok(Availability::from_available(&[Target::Pi, Target::Claude])),
    );
    check(
        &mut failures,
        "2.4 可用性非法取值直接失败",
        matches!(
            Availability::parse(b"pi=1\0opencode=2\0claude=0\0codex=0\0"),
            Err(ParseError::InvalidValue { .. })
        ),
    );
    check(
        &mut failures,
        "2.4 可用性缺键直接失败",
        matches!(
            Availability::parse(b"pi=1\0opencode=0\0claude=0\0"),
            Err(ParseError::MissingKey(_))
        ),
    );

    // 2.5 缺工具：报原因且不写序列
    let empty_bin = temp_dir("empty-bin");
    let output = run_asset(
        assets::content(Target::Claude),
        &cwd,
        Some(token),
        &empty_bin.to_string_lossy(),
        &cwd,
        r#"{"session_id":"8f2c1d"}"#,
    );
    check(
        &mut failures,
        "2.5 缺工具时报原因且不写序列",
        output.stdout.is_empty()
            && !output.status.success()
            && String::from_utf8_lossy(&output.stderr).contains("missing required tool"),
    );

    // 落点与 hook 命令
    for asset in assets::all()
        .iter()
        .filter(|asset| targets::PROBED_TARGETS.contains(&asset.target))
    {
        let paths = Environment::parse(
            run_env_script(&[("HOME", Some("/home/tester"))])
                .stdout
                .as_slice(),
        )
        .expect("parse paths")
        .target_paths(asset.target)
        .expect("target paths");
        check(
            &mut failures,
            &format!("2.1 {} asset_path 与相对落点一致", asset.target.label()),
            paths.asset_path == paths.config_dir.join(asset.relative_path),
        );
    }
    check(
        &mut failures,
        "2.1 claude hook 命令重定向到 tty",
        assets::hook_command(Target::Claude, Path::new("/tmp/hook.sh")).is_some_and(|command| {
            command.contains(">/dev/tty") && command.contains("/tmp/hook.sh")
        }),
    );
    check(
        &mut failures,
        "2.1 codex hook 命令重定向到 tty",
        assets::hook_command(Target::Codex, Path::new("/tmp/hook.sh")).is_some_and(|command| {
            command.contains(">/dev/tty") && command.contains("/tmp/hook.sh")
        }),
    );
    check(
        &mut failures,
        "2.1 pi/opencode 没有 hook 命令",
        assets::hook_command(Target::Pi, Path::new("/tmp/x")).is_none()
            && assets::hook_command(Target::Opencode, Path::new("/tmp/x")).is_none(),
    );

    // 3.1 claude：SessionStart 命令写入与移除，其余键逐字保留
    let claude_command = assets::hook_command(
        Target::Claude,
        Path::new("/home/tester/.claude/hooks/herdr-agent-state.sh"),
    )
    .expect("claude hook command");
    let claude_settings = concat!(
        "{\n",
        "  \"permissions\": {\"allow\": [\"Bash(ls:*)\"]},\n",
        "  \"hooks\": {\n",
        "    \"SessionStart\": [\n",
        "      {\"matcher\": \"startup\", \"hooks\": [{\"type\": \"command\", \"command\": \"echo user\", \"timeout\": 5}]}\n",
        "    ],\n",
        "    \"Stop\": [{\"hooks\": [{\"type\": \"command\", \"command\": \"echo stop\"}]}]\n",
        "  },\n",
        "  \"model\": \"opus\"\n",
        "}\n",
    );
    let claude_installed = config::install_claude_settings(claude_settings, &claude_command)
        .expect("install claude settings");
    check(
        &mut failures,
        "3.1 claude 安装写入 SessionStart 命令",
        claude_installed.matches(&claude_command).count() == 1
            && claude_installed.contains("\"matcher\":\"^(startup|resume|clear|compact|fork)$\"")
            && claude_installed.contains("\"timeout\":10"),
    );
    check(
        &mut failures,
        "3.1 claude 其余键逐字保留",
        claude_installed.contains("\"permissions\": {\"allow\": [\"Bash(ls:*)\"]}")
            && claude_installed.contains("echo user")
            && claude_installed.contains("echo stop")
            && claude_installed.contains("\"model\": \"opus\""),
    );
    check(
        &mut failures,
        "3.1 claude 重复安装不产生第二条命令",
        config::install_claude_settings(&claude_installed, &claude_command)
            .expect("reinstall claude settings")
            == claude_installed,
    );
    check(
        &mut failures,
        "3.1 claude 撤销回到原始样本",
        config::uninstall_claude_settings(&claude_installed, &claude_command)
            .expect("uninstall claude settings")
            == claude_settings,
    );

    // 3.2 codex：hooks.json 与 config.toml
    let codex_command = assets::hook_command(
        Target::Codex,
        Path::new("/home/tester/.codex/herdr-agent-state.sh"),
    )
    .expect("codex hook command");
    let codex_hooks = concat!(
        "{\n",
        "  \"hooks\": {\n",
        "    \"SessionStart\": [\n",
        "      {\"hooks\": [{\"type\": \"command\", \"command\": \"echo user\"}]}\n",
        "    ],\n",
        "    \"Stop\": [{\"hooks\": [{\"type\": \"command\", \"command\": \"echo stop\"}]}]\n",
        "  },\n",
        "  \"other\": 1\n",
        "}\n",
    );
    let codex_installed = config::install_codex_hooks(codex_hooks, &codex_command)
        .expect("install codex hooks");
    check(
        &mut failures,
        "3.2 codex 安装写入 SessionStart 命令",
        codex_installed.matches(&codex_command).count() == 1
            && codex_installed.contains("echo user")
            && codex_installed.contains("echo stop")
            && codex_installed.contains("\"other\": 1"),
    );
    check(
        &mut failures,
        "3.2 codex 重复安装不产生第二条命令",
        config::install_codex_hooks(&codex_installed, &codex_command)
            .expect("reinstall codex hooks")
            == codex_installed,
    );
    check(
        &mut failures,
        "3.2 codex 撤销回到原始样本",
        config::uninstall_codex_hooks(&codex_installed, &codex_command)
            .expect("uninstall codex hooks")
            == codex_hooks,
    );

    let codex_config = concat!(
        "# user comment\n",
        "model = \"x\"\n",
        "\n",
        "[features]\n",
        "web_search = true  # keep\n",
        "other = \"v\"\n",
        "\n",
        "[other]\n",
        "k = 1\n",
    );
    let codex_config_installed =
        config::install_codex_config(codex_config).expect("install codex config");
    check(
        &mut failures,
        "3.2 codex config.toml 安装 hooks = true 且保留其它键与注释",
        codex_config_installed.contains("[features]\nhooks = true\nweb_search = true  # keep")
            && codex_config_installed.contains("# user comment")
            && codex_config_installed.contains("[other]\nk = 1"),
    );
    check(
        &mut failures,
        "3.2 codex config.toml 重复安装不产生第二条 hooks",
        codex_config_installed.matches("hooks = true").count() == 1
            && config::install_codex_config(&codex_config_installed)
                .expect("reinstall codex config")
                == codex_config_installed,
    );
    check(
        &mut failures,
        "3.2 codex config.toml 撤销回到原始样本",
        config::uninstall_codex_config(&codex_config_installed)
            .expect("uninstall codex config")
            == codex_config,
    );

    // 3.3 opencode / pi：插件条目与文件路径
    let env = Environment::parse(
        run_env_script(&[("HOME", Some("/home/tester"))])
            .stdout
            .as_slice(),
    )
    .expect("parse home for config paths");
    let opencode_paths = env.target_paths(Target::Opencode).expect("opencode paths");
    let pi_paths = env.target_paths(Target::Pi).expect("pi paths");
    check(
        &mut failures,
        "3.3 opencode 插件落在 plugins/",
        opencode_paths.asset_path
            == Path::new("/home/tester/.config/opencode/plugins/herdr-agent-state.js")
            && opencode_paths.asset_path.parent()
                == Some(Path::new("/home/tester/.config/opencode/plugins")),
    );
    check(
        &mut failures,
        "3.3 opencode tui/cli 配置路径",
        opencode_paths.tui_configs
            == vec![
                PathBuf::from("/home/tester/.config/opencode/tui.jsonc"),
                PathBuf::from("/home/tester/.config/opencode/tui.json"),
            ]
            && opencode_paths.cli_config.as_deref()
                == Some(Path::new("/home/tester/.config/opencode/cli.json")),
    );
    check(
        &mut failures,
        "3.3 pi extension 落在 extensions/",
        pi_paths.asset_path
            == Path::new("/home/tester/.pi/agent/extensions/herdr-agent-state.ts")
            && pi_paths.asset_path.parent()
                == Some(Path::new("/home/tester/.pi/agent/extensions")),
    );

    let tui_jsonc = concat!(
        "{\n",
        "  // keep comment\n",
        "  \"theme\": \"system\",\n",
        "  \"plugin\": [\"example.js\"],\n",
        "}\n",
    );
    let tui_installed =
        config::install_plugin_entry(tui_jsonc, assets::OPENCODE_TUI_KEY, assets::OPENCODE_PLUGIN_SPEC)
            .expect("install tui plugin");
    check(
        &mut failures,
        "3.3 opencode tui 登记插件并保留注释与其它条目",
        tui_installed.contains(assets::OPENCODE_PLUGIN_SPEC)
            && tui_installed.contains("// keep comment")
            && tui_installed.contains("\"example.js\"")
            && tui_installed.contains("\"theme\": \"system\""),
    );
    check(
        &mut failures,
        "3.3 opencode tui 重复登记不产生第二条",
        config::install_plugin_entry(&tui_installed, assets::OPENCODE_TUI_KEY, assets::OPENCODE_PLUGIN_SPEC)
            .expect("reinstall tui plugin")
            == tui_installed,
    );
    check(
        &mut failures,
        "3.4 opencode tui 撤销回到原始样本",
        config::uninstall_plugin_entry(&tui_installed, assets::OPENCODE_TUI_KEY, assets::OPENCODE_PLUGIN_SPEC)
            .expect("uninstall tui plugin")
            == tui_jsonc,
    );

    let cli_json = "{\"plugins\":[\"other.js\"],\"theme\":\"x\"}\n";
    let cli_installed =
        config::install_plugin_entry(cli_json, assets::OPENCODE_CLI_KEY, assets::OPENCODE_PLUGIN_SPEC)
            .expect("install cli plugin");
    check(
        &mut failures,
        "3.3 opencode cli 登记插件并保留其它键",
        cli_installed.matches(assets::OPENCODE_PLUGIN_SPEC).count() == 1
            && cli_installed.contains("\"other.js\"")
            && cli_installed.contains("\"theme\":\"x\""),
    );
    check(
        &mut failures,
        "3.4 opencode cli 撤销回到原始样本",
        config::uninstall_plugin_entry(&cli_installed, assets::OPENCODE_CLI_KEY, assets::OPENCODE_PLUGIN_SPEC)
            .expect("uninstall cli plugin")
            == cli_json,
    );

    // 3.4 空容器：安装到没有条目的配置再撤销也回到原始样本
    let empty_tui = "{\n  // 只有注释\n}\n";
    let empty_installed =
        config::install_plugin_entry(empty_tui, assets::OPENCODE_TUI_KEY, assets::OPENCODE_PLUGIN_SPEC)
            .expect("install into empty tui");
    check(
        &mut failures,
        "3.4 空配置安装后再撤销逐字一致",
        config::uninstall_plugin_entry(&empty_installed, assets::OPENCODE_TUI_KEY, assets::OPENCODE_PLUGIN_SPEC)
            .expect("uninstall from empty tui")
            == empty_tui,
    );
    let empty_hooks = "{}\n";
    let empty_hooks_installed = config::install_codex_hooks(empty_hooks, &codex_command)
        .expect("install into empty hooks");
    check(
        &mut failures,
        "3.4 空 hooks 安装后再撤销逐字一致",
        config::uninstall_codex_hooks(&empty_hooks_installed, &codex_command)
            .expect("uninstall from empty hooks")
            == empty_hooks,
    );

    // 3.5 解析失败：给出原文且不改动输入
    let broken = "{\n  \"hooks\": [\n";
    let broken_result = config::install_claude_settings(broken, &claude_command);
    check(
        &mut failures,
        "3.5 JSON 损坏时返回解析失败原文",
        broken_result
            .as_ref()
            .is_err_and(|error| error.to_string().contains("配置解析失败")),
    );
    check(
        &mut failures,
        "3.5 解析失败不改动配置内容",
        broken == "{\n  \"hooks\": [\n",
    );
    let wrong_root = "[]\n";
    check(
        &mut failures,
        "3.5 根不是对象时返回结构失败",
        config::install_claude_settings(wrong_root, &claude_command)
            .is_err_and(|error| error.to_string().contains("配置结构不符")),
    );
    let broken_plugin = "{\"plugin\": [}\n";
    check(
        &mut failures,
        "3.5 opencode 配置损坏时返回失败且原文不变",
        config::uninstall_plugin_entry(broken_plugin, assets::OPENCODE_TUI_KEY, assets::OPENCODE_PLUGIN_SPEC)
            .is_err_and(|error| error.to_string().contains("配置解析失败"))
            && broken_plugin == "{\"plugin\": [}\n",
    );


    // =========================================================================
    // 4.1 其余 13 个 target 全量覆盖（路径、资产、恢复指令、状态、配置、可用性）
    // =========================================================================

    // 路径默认与覆盖
    {
        let defaults = run_env_script(&[("HOME", Some("/home/tester"))]);
        let env = Environment::parse(&defaults.stdout).expect("parse 17 defaults");
        let p = env.paths().expect("17 default paths");
        check(
            &mut failures,
            "4.1 13 个新增 target 默认路径",
            p[Target::Omp.index()].config_dir == path_of(home, &[".omp", "agent"])
                && p[Target::Omp.index()].asset_path
                    == path_of(home, &[".omp", "agent", "extensions", "herdr-omp-agent-state.ts"])
                && p[Target::Copilot.index()].config_dir == path_of(home, &[".copilot"])
                && p[Target::Copilot.index()].asset_path
                    == path_of(home, &[".copilot", "hooks", "herdr-agent-state.sh"])
                && p[Target::Copilot.index()].config_paths
                    == vec![path_of(home, &[".copilot", "settings.json"])]
                && p[Target::Devin.index()].config_dir == path_of(home, &[".config", "devin"])
                && p[Target::Devin.index()].asset_path
                    == path_of(home, &[".config", "devin", "herdr-agent-state.sh"])
                && p[Target::Devin.index()].config_paths
                    == vec![path_of(home, &[".config", "devin", "config.json"])]
                && p[Target::Droid.index()].config_dir == path_of(home, &[".factory"])
                && p[Target::Droid.index()].asset_path
                    == path_of(home, &[".factory", "hooks", "herdr-agent-state.sh"])
                && p[Target::Droid.index()].config_paths
                    == vec![
                        path_of(home, &[".factory", "settings.json"]),
                        path_of(home, &[".factory", "hooks.json"]),
                    ]
                && p[Target::Kimi.index()].config_dir == path_of(home, &[".kimi-code"])
                && p[Target::Kimi.index()].asset_path
                    == path_of(home, &[".kimi-code", "hooks", "herdr-agent-state.sh"])
                && p[Target::Kimi.index()].config_paths
                    == vec![path_of(home, &[".kimi-code", "config.toml"])]
                && p[Target::Kilo.index()].config_dir == path_of(home, &[".config", "kilo"])
                && p[Target::Kilo.index()].asset_path
                    == path_of(home, &[".config", "kilo", "plugin", "herdr-agent-state.js"])
                && p[Target::Kilo.index()].config_paths
                    == vec![
                        path_of(home, &[".config", "kilo", "kilo.jsonc"]),
                        path_of(home, &[".config", "kilo", "kilo.json"]),
                    ]
                && p[Target::Hermes.index()].config_dir == path_of(home, &[".hermes"])
                && p[Target::Hermes.index()].asset_path
                    == path_of(home, &[".hermes", "plugins", "herdr-agent-state", "__init__.py"])
                && p[Target::Hermes.index()].config_paths
                    == vec![
                        path_of(home, &[".hermes", "plugins", "herdr-agent-state", "plugin.yaml"]),
                        path_of(home, &[".hermes", "config.yaml"]),
                    ]
                && p[Target::Qodercli.index()].config_dir == path_of(home, &[".qoder"])
                && p[Target::Qodercli.index()].asset_path
                    == path_of(home, &[".qoder", "hooks", "herdr-agent-state.sh"])
                && p[Target::Qodercli.index()].config_paths
                    == vec![path_of(home, &[".qoder", "settings.json"])]
                && p[Target::Qwen.index()].config_dir == path_of(home, &[".qwen"])
                && p[Target::Qwen.index()].asset_path
                    == path_of(home, &[".qwen", "hooks", "herdr-agent-session.sh"])
                && p[Target::Qwen.index()].config_paths
                    == vec![path_of(home, &[".qwen", "settings.json"])]
                && p[Target::Cursor.index()].config_dir == path_of(home, &[".cursor"])
                && p[Target::Cursor.index()].asset_path
                    == path_of(home, &[".cursor", "herdr-agent-state.sh"])
                && p[Target::Cursor.index()].config_paths
                    == vec![path_of(home, &[".cursor", "hooks.json"])]
                && p[Target::Mastracode.index()].config_dir == path_of(home, &[".mastracode"])
                && p[Target::Mastracode.index()].asset_path
                    == path_of(home, &[".mastracode", "hooks", "herdr-agent-state.sh"])
                && p[Target::Mastracode.index()].config_paths
                    == vec![path_of(home, &[".mastracode", "hooks.json"])]
                && p[Target::AntigravityCli.index()].config_dir
                    == path_of(home, &[".gemini", "config"])
                && p[Target::AntigravityCli.index()].asset_path
                    == path_of(home, &[".gemini", "config", "hooks", "herdr-agent-state.sh"])
                && p[Target::AntigravityCli.index()].config_paths
                    == vec![path_of(home, &[".gemini", "config", "hooks.json"])]
                && p[Target::Grok.index()].config_dir == path_of(home, &[".grok"])
                && p[Target::Grok.index()].asset_path
                    == path_of(home, &[".grok", "hooks", "herdr-agent-state.sh"])
                && p[Target::Grok.index()].config_paths
                    == vec![path_of(home, &[".grok", "hooks", "herdr.json"])],
        );

        let overrides = run_env_script(&[
            ("HOME", Some("/home/tester")),
            ("PI_CONFIG_DIR", Some(".custom-omp")),
            ("KIMI_CODE_HOME", Some("~/alt-kimi")),
            ("COPILOT_HOME", Some("/opt/copilot")),
            ("XDG_CONFIG_HOME", Some("/xdg/cfg")),
            ("HERMES_HOME", Some("/opt/hermes")),
            ("QODER_CONFIG_DIR", Some("/opt/qoder")),
            ("QWEN_HOME", Some("/opt/qwen")),
            ("CURSOR_CONFIG_DIR", Some("/opt/cursor")),
            ("ANTIGRAVITY_CLI_CONFIG_DIR", Some("/opt/agy")),
            ("GROK_HOME", Some("/opt/grok-home")),
            ("GROK_CONFIG_DIR", Some("/opt/grok-dir")),
        ]);
        let env = Environment::parse(&overrides.stdout).expect("parse 13 overrides");
        let p = env.paths().expect("13 override paths");
        check(
            &mut failures,
            "4.1 13 个新增 target 环境变量覆盖与优先级",
            p[Target::Omp.index()].config_dir == path_of(home, &[".custom-omp", "agent"])
                && p[Target::Kimi.index()].config_dir == Path::new("/home/tester/alt-kimi")
                && p[Target::Copilot.index()].config_dir == Path::new("/opt/copilot")
                && p[Target::Devin.index()].config_dir == Path::new("/xdg/cfg/devin")
                && p[Target::Kilo.index()].config_dir == Path::new("/xdg/cfg/kilo")
                && p[Target::Hermes.index()].config_dir == Path::new("/opt/hermes")
                && p[Target::Qodercli.index()].config_dir == Path::new("/opt/qoder")
                && p[Target::Qwen.index()].config_dir == Path::new("/opt/qwen")
                && p[Target::Cursor.index()].config_dir == Path::new("/opt/cursor")
                && p[Target::AntigravityCli.index()].config_dir == Path::new("/opt/agy")
                && p[Target::Grok.index()].config_dir == Path::new("/opt/grok-dir"),
        );
    }

    // 13 个新增 target 的 context 约束与 7501/7577 边界
    let state_reporting_new = [
        Target::Kimi,
        Target::Mastracode,
        Target::Kilo,
        Target::Hermes,
        Target::Omp,
    ];
    let session_only_new = [
        Target::Copilot,
        Target::Devin,
        Target::Droid,
        Target::Qodercli,
        Target::Qwen,
        Target::Cursor,
        Target::AntigravityCli,
        Target::Grok,
    ];
    for target in state_reporting_new {
        let content = assets::content(target);
        check(
            &mut failures,
            &format!("1.5/2.5/3.6 {} 报 7577+7501 且不含 hc label", target.label()),
            content.contains("7577")
                && content.contains("7501")
                && content.contains("working")
                && content.contains("blocked")
                && content.contains("idle")
                && !content.contains("hc label")
                && !content.contains("CONTEXT_LABEL"),
        );
    }
    for target in session_only_new {
        let content = assets::content(target);
        check(
            &mut failures,
            &format!("1.5/2.5/3.6 {} 只发 7577 不发 7501 且不含 hc label", target.label()),
            content.contains("7577")
                && !content.contains("7501")
                && !content.contains("hc label")
                && !content.contains("CONTEXT_LABEL"),
        );
    }

    // 逐 target 执行 sh hook 验证 OSC 7577 恢复指令 argv（除 TtyOutputAndEmptyJson 的 antigravity-cli 单独验证）
    for (target, input, expected_argv) in [
        (
            Target::Kimi,
            r#"{"session_id":"km-1"}"#,
            vec!["kimi", "--session", "km-1"],
        ),
        (
            Target::Copilot,
            r#"{"sessionId":"cp-2"}"#,
            vec!["copilot", "--resume=cp-2"],
        ),
        (
            Target::Devin,
            r#"{"session_id":"dv-3"}"#,
            vec!["devin", "--resume", "dv-3"],
        ),
        (
            Target::Droid,
            r#"{"session_id":"dr-4"}"#,
            vec!["droid", "--resume", "dr-4"],
        ),
        (
            Target::Qodercli,
            r#"{"session_id":"qd-5"}"#,
            vec!["qodercli", "--resume", "qd-5"],
        ),
        (
            Target::Qwen,
            r#"{"session_id":"qw-6"}"#,
            vec!["qwen", "--resume", "qw-6"],
        ),
        (
            Target::Cursor,
            r#"{"conversation_id":"cu-7"}"#,
            vec!["cursor-agent", "--resume", "cu-7"],
        ),
        (
            Target::Mastracode,
            r#"{"session_id":"mc-8"}"#,
            vec!["mastracode", "--thread", "mc-8"],
        ),
        (
            Target::Grok,
            r#"{"session_id":"gk-9"}"#,
            vec!["grok", "--resume", "gk-9"],
        ),
    ] {
        let output = run_asset(
            assets::content(target),
            &cwd,
            Some(token),
            &host_path,
            &cwd,
            input,
        );
        let parsed = split_frame(&output.stdout);
        let ok = parsed.is_some_and(|(body, mac)| {
            let argv = field(&body, "argv")
                .map(|a| a.split(',').map(decode).collect::<Vec<_>>())
                .unwrap_or_default();
            sha256_hex(&format!("{body}:{token}")) == mac
                && argv.iter().map(String::as_str).collect::<Vec<_>>() == expected_argv
        });
        check(
            &mut failures,
            &format!("1.5/2.5 {} sh hook 输出正确 OSC 7577 argv 与 MAC", target.label()),
            ok,
        );
    }

    // antigravity-cli：stdout 固定输出 {}，资产内含 agy --conversation 与 conversationId
    {
        let output = run_asset(
            assets::content(Target::AntigravityCli),
            &cwd,
            Some(token),
            &host_path,
            &cwd,
            r#"{"conversationId":"ag-10"}"#,
        );
        let content = assets::content(Target::AntigravityCli);
        check(
            &mut failures,
            "3.1 antigravity-cli 输出 {} 且 argv 为 agy --conversation",
            String::from_utf8_lossy(&output.stdout).trim() == "{}"
                && content.contains("b64 agy")
                && content.contains("b64 --conversation")
                && content.contains("conversationId"),
        );
    }

    // grok：无 stdin 时回退 GROK_SESSION_ID
    {
        let script = cwd.join("grok-env-fallback.sh");
        fs::write(&script, assets::content(Target::Grok)).expect("write grok script");
        let output = Command::new("/bin/sh")
            .arg(&script)
            .arg("session")
            .current_dir(&cwd)
            .env_clear()
            .env("PATH", &host_path)
            .env("OSC7577_TOKEN", token)
            .env("GROK_SESSION_ID", "gk-env-99")
            .stdin(Stdio::null())
            .output()
            .expect("run grok env fallback");
        let ok = split_frame(&output.stdout).is_some_and(|(body, mac)| {
            let argv = field(&body, "argv")
                .map(|a| a.split(',').map(decode).collect::<Vec<_>>())
                .unwrap_or_default();
            sha256_hex(&format!("{body}:{token}")) == mac
                && argv == vec!["grok", "--resume", "gk-env-99"]
        });
        check(
            &mut failures,
            "3.2 grok 支持 GROK_SESSION_ID 环境变量回退",
            ok,
        );
    }

    // omp / kilo / hermes 资产恢复 argv 检查（omp 同时接受 id 与绝对路径）
    {
        let omp_c = assets::content(Target::Omp);
        check(
            &mut failures,
            "3.5 omp 资产 argv 为 omp --resume=<id|path> 且接受 id 与路径",
            omp_c.contains("const AGENT = \"omp\";")
                && omp_c.contains("b64(`--resume=${session}`)")
                && omp_c.contains("getSessionFile")
                && omp_c.contains("getSessionId")
                && omp_c.contains("/^[A-Za-z0-9._/-]{1,256}$/"),
        );
        let kilo_c = assets::content(Target::Kilo);
        check(
            &mut failures,
            "3.3 kilo 资产 argv 为 kilo --session <id>",
            kilo_c.contains("const AGENT = \"kilo\";")
                && kilo_c.contains("b64(\"--session\")"),
        );
        let hermes_c = assets::content(Target::Hermes);
        let hermes_m = targets::hermes::manifest_content();
        check(
            &mut failures,
            "3.4 hermes 资产 argv 为 hermes --resume <id> 且 plugin.yaml 带版本头",
            hermes_c.contains("_AGENT = \"hermes\"")
                && hermes_c.contains("\"--resume\"")
                && targets::parse_id(hermes_m) == Some("hermes")
                && targets::parse_version(hermes_m) == Some(targets::hermes::VERSION),
        );
    }

    // 1.1 kimi config.toml：12 条事件 + 其余内容逐字不变
    {
        let hook_path = Path::new("/home/tester/.kimi-code/hooks/herdr-agent-state.sh");
        let orig = concat!(
            "# user kimi config\n",
            "model = \"kimi-k2\"\n",
            "\n",
            "[[hooks]]\n",
            "event = \"Stop\"\n",
            "command = \"echo user-stop\"\n",
        );
        let installed = targets::kimi::install_config(orig, hook_path).expect("kimi install");
        let events = targets::kimi::events();
        let expected_kimi_events = [
            "SessionStart",
            "UserPromptSubmit",
            "PreToolUse",
            "PreToolUse",
            "PostToolUse",
            "PostToolUseFailure",
            "SubagentStart",
            "PreCompact",
            "PermissionRequest",
            "PermissionResult",
            "Stop",
            "Interrupt",
        ];
        check(
            &mut failures,
            "1.1 kimi 12 条事件与 AskUserQuestion matcher 齐全",
            events.len() == 12
                && events.iter().map(|e| e.event).eq(expected_kimi_events)
                && installed.contains(targets::kimi::ASK_USER_QUESTION_MATCHER)
                && installed.contains(targets::kimi::OTHER_TOOL_MATCHER)
                && installed.contains("blocked")
                && targets::kimi::config_is_valid(&installed, hook_path),
        );
        check(
            &mut failures,
            "1.1 kimi 重复安装幂等且撤销后其余内容逐字不变",
            targets::kimi::install_config(&installed, hook_path).expect("kimi reinstall")
                == installed
                && targets::kimi::uninstall_config(&installed).expect("kimi uninstall") == orig,
        );
    }

    // 1.2 copilot settings.json
    {
        let cmd = assets::hook_command(
            Target::Copilot,
            Path::new("/home/tester/.copilot/hooks/herdr-agent-state.sh"),
        )
        .expect("copilot cmd");
        let orig = "{\n  \"theme\": \"dark\"\n}\n";
        let installed =
            targets::copilot::install_settings(orig, &cmd).expect("copilot install");
        check(
            &mut failures,
            "1.2 copilot 只写一条扁平 SessionStart（bash + timeoutSec:10）、幂等且撤销还原",
            installed.matches(&cmd).count() == 1
                && installed.contains("\"bash\":")
                && installed.contains("\"timeoutSec\":10")
                && targets::copilot::install_settings(&installed, &cmd).expect("copilot reinstall")
                    == installed
                && targets::copilot::uninstall_settings(&installed, &cmd)
                    .expect("copilot uninstall")
                    == orig,
        );
    }

    // 1.3 devin config.json（6 条事件）
    {
        let cmd = assets::hook_command(
            Target::Devin,
            Path::new("/home/tester/.config/devin/herdr-agent-state.sh"),
        )
        .expect("devin cmd");
        let orig = "{\n  \"model\": \"devin\"\n}\n";
        let installed = targets::devin::install_config(orig, &cmd).expect("devin install");
        let expected_devin = [
            "SessionStart",
            "UserPromptSubmit",
            "PreToolUse",
            "PostToolUse",
            "PermissionRequest",
            "Stop",
        ];
        check(
            &mut failures,
            "1.3 devin 6 条事件一致、幂等且撤销还原",
            targets::devin::events().iter().map(|e| e.event).eq(expected_devin)
                && installed.matches(&cmd).count() == 6
                && targets::devin::install_config(&installed, &cmd).expect("devin reinstall")
                    == installed
                && targets::devin::uninstall_config(&installed, &cmd).expect("devin uninstall")
                    == orig,
        );
    }

    // 1.4 droid settings.json 与 hooks.json
    {
        let cmd = assets::hook_command(
            Target::Droid,
            Path::new("/home/tester/.factory/hooks/herdr-agent-state.sh"),
        )
        .expect("droid cmd");
        let orig_s = "{\n  \"user\": 1\n}\n";
        let orig_h = "{\n  \"hooks\": {\n    \"Stop\": [{\"hooks\": [{\"type\": \"command\", \"command\": \"echo stop\"}]}]\n  }\n}\n";
        let ins_s = targets::droid::install_settings(orig_s, &cmd).expect("droid settings");
        let ins_h = targets::droid::install_hooks(orig_h, &cmd).expect("droid hooks");
        check(
            &mut failures,
            "1.4 droid 两处指向同一 hook、幂等且撤销干净",
            ins_s.matches(&cmd).count() == 1
                && ins_h.matches(&cmd).count() == 1
                && targets::droid::install_settings(&ins_s, &cmd).expect("droid re-s") == ins_s
                && targets::droid::install_hooks(&ins_h, &cmd).expect("droid re-h") == ins_h
                && targets::droid::uninstall_settings(&ins_s, &cmd).expect("droid un-s") == orig_s
                && targets::droid::uninstall_hooks(&ins_h, &cmd).expect("droid un-h") == orig_h,
        );
    }

    // 2.1 qodercli & 2.2 qwen settings.json
    {
        let qd_cmd = assets::hook_command(
            Target::Qodercli,
            Path::new("/home/tester/.qoder/hooks/herdr-agent-state.sh"),
        )
        .expect("qodercli cmd");
        let qw_cmd = assets::hook_command(
            Target::Qwen,
            Path::new("/home/tester/.qwen/hooks/herdr-agent-session.sh"),
        )
        .expect("qwen cmd");
        let orig = "{\n  \"keep\": true\n}\n";
        let qd_ins = targets::qodercli::install_settings(orig, &qd_cmd).expect("qodercli ins");
        let qw_ins = targets::qwen::install_settings(orig, &qw_cmd).expect("qwen ins");
        check(
            &mut failures,
            "2.1/2.2 qodercli 与 qwen settings.json（timeout:10000）安装幂等且撤销还原",
            qd_ins.matches(&qd_cmd).count() == 1
                && targets::qodercli::install_settings(&qd_ins, &qd_cmd).expect("qd re") == qd_ins
                && targets::qodercli::uninstall_settings(&qd_ins, &qd_cmd).expect("qd un") == orig
                && qw_ins.matches(&qw_cmd).count() == 1
                && qw_ins.contains("\"timeout\":10000")
                && targets::qwen::install_settings(&qw_ins, &qw_cmd).expect("qw re") == qw_ins
                && targets::qwen::uninstall_settings(&qw_ins, &qw_cmd).expect("qw un") == orig,
        );

        let hermes_orig = "# keep comment
model: claude
plugins:
  enabled:
    - other-plugin
";
        let hermes_ins = targets::hermes::install_config(hermes_orig);
        let hermes_re = targets::hermes::install_config(&hermes_ins);
        let hermes_un = targets::hermes::uninstall_config(&hermes_ins);
        let hermes_empty = targets::hermes::install_config("");
        let hermes_flow = targets::hermes::install_config("plugins:
  enabled: [alpha]
");
        check(
            &mut failures,
            "3.4 hermes config.yaml 启用/幂等/卸载保留同级条目与注释",
            targets::hermes::config_enables_plugin(&hermes_ins)
                && hermes_ins.contains("# keep comment")
                && hermes_ins.contains("- other-plugin")
                && hermes_re == hermes_ins
                && hermes_un == hermes_orig
                && targets::hermes::config_enables_plugin(&hermes_empty)
                && targets::hermes::config_enables_plugin(&hermes_flow)
                && !targets::hermes::config_enables_plugin(&targets::hermes::uninstall_config(&hermes_flow)),
        );
    }

    // 2.3 cursor hooks.json（保留 version: 1）
    {
        let cmd = assets::hook_command(
            Target::Cursor,
            Path::new("/home/tester/.cursor/herdr-agent-state.sh"),
        )
        .expect("cursor cmd");
        let orig = "{\n  \"version\": 1,\n  \"hooks\": {\n    \"sessionStart\": [{\"command\": \"echo user\"}]\n  }\n}\n";
        let ins = targets::cursor::install_hooks(orig, &cmd).expect("cursor ins");
        let un = targets::cursor::uninstall_hooks(&ins, &cmd).expect("cursor un");
        let ins_v: serde_json::Value = serde_json::from_str(&ins).expect("cursor ins json");
        let un_v: serde_json::Value = serde_json::from_str(&un).expect("cursor un json");
        check(
            &mut failures,
            "2.3 cursor hooks.json 安装与撤销都保留 version: 1 且不丢用户项",
            ins_v.get("version").and_then(|v| v.as_u64()) == Some(1)
                && un_v.get("version").and_then(|v| v.as_u64()) == Some(1)
                && ins.matches(&cmd).count() == 1
                && ins.contains("echo user")
                && targets::cursor::install_hooks(&ins, &cmd).expect("cursor re") == ins
                && un_v == serde_json::from_str::<serde_json::Value>(orig).expect("cursor orig json"),
        );
    }

    // 2.4 mastracode hooks.json（11 条事件）
    {
        let hook_path = Path::new("/home/tester/.mastracode/hooks/herdr-agent-state.sh");
        let orig = "{\n  \"AgentStart\": [{\"command\": \"echo user\", \"timeout\": 5000}]\n}\n";
        let ins = targets::mastracode::install_hooks(orig, hook_path).expect("mastracode ins");
        let expected_mc = [
            "SessionStart",
            "UserPromptSubmit",
            "AgentStart",
            "PreToolUse",
            "PermissionRequest",
            "PermissionResult",
            "SubagentStart",
            "SubagentEnd",
            "Interrupt",
            "AgentEnd",
            "Stop",
        ];
        let ins_v: serde_json::Value = serde_json::from_str(&ins).expect("mc ins json");
        let un = targets::mastracode::uninstall_hooks(&ins, hook_path).expect("mc un");
        let un_v: serde_json::Value = serde_json::from_str(&un).expect("mc un json");
        let orig_v: serde_json::Value = serde_json::from_str(orig).expect("mc orig json");
        check(
            &mut failures,
            "2.4 mastracode 11 条事件齐全、幂等且撤销还原",
            targets::mastracode::events().iter().map(|e| e.event).eq(expected_mc)
                && expected_mc.iter().all(|k| ins_v.get(*k).is_some())
                && ins.contains("echo user")
                && targets::mastracode::install_hooks(&ins, hook_path).expect("mc re") == ins
                && un_v == orig_v,
        );
    }

    // 3.1 antigravity-cli hooks.json（herdr 块）
    {
        let cmd = "/home/tester/.gemini/config/hooks/herdr-agent-state.sh";
        let orig = "{\n  \"other\": {\"PreInvocation\": [{\"type\": \"command\", \"command\": \"echo other\"}]}\n}\n";
        let ins = targets::antigravity_cli::install_hooks(orig, cmd).expect("agy ins");
        check(
            &mut failures,
            "3.1 antigravity-cli herdr 块安装幂等且撤销后块外逐字不变",
            targets::antigravity_cli::hooks_is_valid(&ins, cmd)
                && ins.contains("echo other")
                && targets::antigravity_cli::install_hooks(&ins, cmd).expect("agy re") == ins
                && targets::antigravity_cli::uninstall_hooks(&ins).expect("agy un") == orig,
        );
    }

    // 3.2 grok herdr.json
    {
        let hook_path = Path::new("/home/tester/.grok/hooks/herdr-agent-state.sh");
        let cfg = targets::grok::hook_config_json(hook_path);
        check(
            &mut failures,
            "3.2 grok herdr.json 格式合法且校验通过",
            targets::grok::config_is_valid(&cfg, hook_path),
        );
    }

    // 3.3 kilo kilo.jsonc
    {
        let orig = "{\n  // user kilo comment\n  \"plugin\": [\"user-plugin.js\"],\n}\n";
        let ins = targets::kilo::install_config(orig).expect("kilo ins");
        check(
            &mut failures,
            "3.3 kilo 插件条目登记、保留注释、幂等且撤销还原",
            ins.contains(targets::kilo::PLUGIN_SPEC)
                && ins.contains("// user kilo comment")
                && targets::kilo::config_is_valid(&[Some(ins.as_str()), None])
                && targets::kilo::install_config(&ins).expect("kilo re") == ins
                && targets::kilo::uninstall_config(&ins).expect("kilo un") == orig,
        );
    }

    // 1.6/2.6 可用性：覆盖新增命令名（cursor 取 cursor-agent 不取 cursor，kilo 认 kilo-code，antigravity-cli 认 agy）
    {
        let bin2 = temp_dir("bin-17");
        for name in [
            "kimi",
            "copilot",
            "devin",
            "droid",
            "qodercli",
            "qwen",
            "cursor", // 不应触发 Target::Cursor
            "mastracode",
            "agy",
            "grok",
            "kilo-code",
            "hermes",
            "omp",
        ] {
            let p = bin2.join(name);
            fs::write(&p, "#!/bin/sh\n").expect("write fake bin");
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).expect("chmod fake bin");
        }
        let out = run_script(
            targets::AVAILABILITY_SCRIPT,
            &[("PATH", Some(&bin2.to_string_lossy()))],
        );
        let avail = Availability::parse(&out.stdout).expect("parse 17 availability");
        check(
            &mut failures,
            "1.6/2.6 可用性：kimi/copilot/devin/droid/qodercli/qwen/mastracode/agy/grok/kilo-code/hermes/omp 命中且 cursor 不误命中",
            avail.get(Target::Kimi)
                && avail.get(Target::Copilot)
                && avail.get(Target::Devin)
                && avail.get(Target::Droid)
                && avail.get(Target::Qodercli)
                && avail.get(Target::Qwen)
                && !avail.get(Target::Cursor)
                && avail.get(Target::Mastracode)
                && avail.get(Target::AntigravityCli)
                && avail.get(Target::Grok)
                && avail.get(Target::Kilo)
                && avail.get(Target::Hermes)
                && avail.get(Target::Omp),
        );

        let ca = bin2.join("cursor-agent");
        fs::write(&ca, "#!/bin/sh\n").expect("write cursor-agent");
        fs::set_permissions(&ca, fs::Permissions::from_mode(0o755)).expect("chmod cursor-agent");
        let out2 = run_script(
            targets::AVAILABILITY_SCRIPT,
            &[("PATH", Some(&bin2.to_string_lossy()))],
        );
        let avail2 = Availability::parse(&out2.stdout).expect("parse cursor-agent availability");
        check(
            &mut failures,
            "2.6 cursor 可用性取 cursor-agent",
            avail2.get(Target::Cursor),
        );
        let _ = fs::remove_dir_all(&bin2);
    }

    let _ = fs::remove_dir_all(&cwd);
    println!("failures={failures}");
    if failures != 0 {
        std::process::exit(1);
    }
}
