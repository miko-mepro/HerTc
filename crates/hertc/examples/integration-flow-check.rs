//! 在真实 core 与临时 `$HOME` 上验证四个 target 的安装、状态、可执行位与撤销。
//!
//! 所有路径都由目标机器的环境求值得到，全部落在临时目录下；
//! 不读写用户真实的 `~/.claude`、`~/.codex`、`~/.config/opencode`、`~/.pi`。

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use hertc::app::{self, IntegrationResult};
use hertc::integration::assets;
use hertc::integration::config::{self, InstallError};
use hertc::integration::targets::{self, Environment, StatusInput, TargetPaths};
use hertc::integration::{Status, Target};
use hertc::overlay::overlay::{IntegrationAction, Overlay, OverlayOutcome};
use hertc_engine::file::File;
use hertc_engine::session;
use hertc_engine::terminal::Terminals;

const TIMEOUT: Duration = Duration::from_secs(30);
const ENV_KEYS: [&str; 16] = [
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "OPENCODE_CONFIG_DIR",
    "XDG_CONFIG_HOME",
    "XDG_STATE_HOME",
    "PI_CODING_AGENT_DIR",
    "PI_CONFIG_DIR",
    "KIMI_CODE_HOME",
    "COPILOT_HOME",
    "HERMES_HOME",
    "QODER_CONFIG_DIR",
    "QWEN_HOME",
    "CURSOR_CONFIG_DIR",
    "ANTIGRAVITY_CLI_CONFIG_DIR",
    "GROK_CONFIG_DIR",
    "GROK_HOME",
];

fn check(failures: &mut u32, what: &str, ok: bool) {
    println!("{} {what}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *failures += 1;
    }
}

fn temp_home(tag: &str) -> PathBuf {
    let home = std::env::temp_dir().join("opencode").join(format!(
        "integration-flow-{}-{tag}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&home);
    fs::create_dir_all(&home).expect("建立临时 HOME");
    home
}

/// 目标机器的临时环境：`HOME` 指向临时目录，配置目录覆盖变量清空。
fn pinned_env(home: &Path) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    env.insert("HOME".to_string(), home.to_string_lossy().into_owned());
    for key in ENV_KEYS {
        env.insert(key.to_string(), String::new());
    }
    env
}

/// 在目标机器上求值路径与环境；`HOME` 指向临时目录，覆盖变量清空。
async fn resolve_environment(terminals: &Terminals<'_>, home: &Path) -> Environment {
    let env = pinned_env(home);
    let output = terminals
        .exec(targets::ENV_SCRIPT, None, env, None, TIMEOUT)
        .await
        .expect("求值目标机器环境");
    assert_eq!(
        output.code,
        Some(0),
        "ENV_SCRIPT 失败：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Environment::parse(&output.stdout).expect("解析目标机器环境")
}

fn status_input(paths: &TargetPaths) -> (String, Vec<String>, Option<String>, Vec<Option<String>>) {
    let asset = fs::read_to_string(&paths.asset_path).expect("读取 asset");
    let tui: Vec<String> = paths
        .tui_configs
        .iter()
        .filter_map(|path| fs::read_to_string(path).ok())
        .collect();
    let cli = paths
        .cli_config
        .as_ref()
        .and_then(|path| fs::read_to_string(path).ok());
    let configs: Vec<Option<String>> = paths
        .config_paths
        .iter()
        .map(|path| fs::read_to_string(path).ok())
        .collect();
    (asset, tui, cli, configs)
}

#[tokio::main]
async fn main() {
    let mut failures = 0;
    let name = std::env::args()
        .nth(1)
        .or_else(|| std::env::var("HC_SESSION").ok());
    let connection = session::connect(name.as_deref(), None)
        .await
        .expect("连接 core");
    let terminals = Terminals::new(connection.client());
    let file = File::new(connection.client());

    // ---------- 安装 → 状态 → 撤销 ----------
    let base = temp_home("main");
    let environment = resolve_environment(&terminals, &base).await;
    let paths: Vec<TargetPaths> = Target::ALL
        .iter()
        .map(|target| environment.target_paths(*target).expect("target 路径"))
        .collect();

    // 模拟四个 agent 已安装：配置目录存在，用户已有自己的配置。
    let claude_original = concat!(
        "{\n",
        "  \"permissions\": {\"allow\": [\"Bash(ls:*)\"]},\n",
        "  \"hooks\": {\n",
        "    \"SessionStart\": [\n",
        "      {\"matcher\": \"startup\", \"hooks\": [{\"type\": \"command\", \"command\": \"echo user\"}]}\n",
        "    ]\n",
        "  }\n",
        "}\n",
    );
    let codex_hooks_original = concat!(
        "{\n",
        "  \"hooks\": {\n",
        "    \"SessionStart\": [\n",
        "      {\"hooks\": [{\"type\": \"command\", \"command\": \"echo user\"}]}\n",
        "    ]\n",
        "  }\n",
        "}\n",
    );
    let codex_config_original = concat!(
        "# keep\n",
        "model = \"x\"\n",
        "\n",
        "[features]\n",
        "web_search = true  # keep\n",
    );
    let opencode_tui_original = concat!(
        "{\n",
        "  // keep comment\n",
        "  \"theme\": \"system\",\n",
        "  \"plugin\": [\"example.js\"],\n",
        "}\n",
    );
    let opencode_cli_original = "{\"plugins\":[\"other.js\"],\"theme\":\"x\"}\n";
    let kimi_original = "# user kimi\nmodel = \"kimi-k2\"\n";
    let copilot_original = "{\n  \"theme\": \"dark\"\n}\n";
    let devin_original = "{\n  \"model\": \"devin\"\n}\n";
    let droid_settings_original = "{\n  \"user\": 1\n}\n";
    let droid_hooks_original = "{\n  \"hooks\": {\n    \"Stop\": [{\"hooks\": [{\"type\": \"command\", \"command\": \"echo stop\"}]}]\n  }\n}\n";
    let kilo_original = "{\n  // keep kilo\n  \"plugin\": [\"user.js\"],\n}\n";
    let hermes_original = "# user hermes\nplugins:\n  enabled:\n    - other-plugin\n";
    let qodercli_original = "{\n  \"keep\": true\n}\n";
    let qwen_original = "{\n  \"keep\": true\n}\n";
    let cursor_original = "{\n  \"version\": 1,\n  \"hooks\": {\n    \"sessionStart\": [{\"command\": \"echo user\"}]\n  }\n}\n";
    let mastracode_original = "{\n  \"AgentStart\": [{\"command\": \"echo user\", \"timeout\": 5000}]\n}\n";
    let agy_original = "{\n  \"other\": {\"PreInvocation\": [{\"type\": \"command\", \"command\": \"echo other\"}]}\n}\n";
    let grok_user_hook = "{\"PreToolUse\": []}\n";

    for &target in targets::PROBED_TARGETS {
        let tp = environment.target_paths(target).expect("target 路径");
        fs::create_dir_all(&tp.config_dir).expect("建立配置目录");
        match target {
            Target::Claude => {
                fs::write(&tp.config_paths[0], claude_original).expect("写入 claude 配置");
            }
            Target::Codex => {
                fs::write(&tp.config_paths[0], codex_hooks_original).expect("写入 codex hooks");
                fs::write(&tp.config_paths[1], codex_config_original).expect("写入 codex config");
            }
            Target::Opencode => {
                fs::write(&tp.tui_configs[0], opencode_tui_original).expect("写入 tui 配置");
                fs::write(
                    tp.cli_config.as_ref().expect("cli 配置路径"),
                    opencode_cli_original,
                )
                .expect("写入 cli 配置");
            }
            Target::Kimi => {
                fs::write(&tp.config_paths[0], kimi_original).expect("写入 kimi 配置");
            }
            Target::Copilot => {
                fs::write(&tp.config_paths[0], copilot_original).expect("写入 copilot 配置");
            }
            Target::Devin => {
                fs::write(&tp.config_paths[0], devin_original).expect("写入 devin 配置");
            }
            Target::Droid => {
                fs::write(&tp.config_paths[0], droid_settings_original).expect("写入 droid settings");
                fs::write(&tp.config_paths[1], droid_hooks_original).expect("写入 droid hooks");
            }
            Target::Kilo => {
                fs::write(&tp.config_paths[0], kilo_original).expect("写入 kilo 配置");
            }
            Target::Hermes => {
                fs::write(&tp.config_paths[1], hermes_original).expect("写入 hermes config.yaml");
            }
            Target::Qodercli => {
                fs::write(&tp.config_paths[0], qodercli_original).expect("写入 qodercli 配置");
            }
            Target::Qwen => {
                fs::write(&tp.config_paths[0], qwen_original).expect("写入 qwen 配置");
            }
            Target::Cursor => {
                fs::write(&tp.config_paths[0], cursor_original).expect("写入 cursor 配置");
            }
            Target::Mastracode => {
                fs::write(&tp.config_paths[0], mastracode_original).expect("写入 mastracode 配置");
            }
            Target::AntigravityCli => {
                fs::write(&tp.config_paths[0], agy_original).expect("写入 antigravity-cli 配置");
            }
            Target::Grok => {
                let hooks_dir = tp.config_dir.join("hooks");
                fs::create_dir_all(&hooks_dir).expect("建立 grok hooks 目录");
                fs::write(hooks_dir.join("user.json"), grok_user_hook).expect("写入 grok 用户 hook");
            }
            _ => {}
        }
    }

    for &target in targets::PROBED_TARGETS {
        let tp = &paths[target.index()];
        config::install(&file, &terminals, tp, None)
            .await
            .unwrap_or_else(|error| panic!("安装 {} 失败：{error}", target.label()));

        let metadata = fs::metadata(&tp.asset_path)
            .unwrap_or_else(|error| panic!("{} 的 asset 不存在：{error}", target.label()));
        check(
            &mut failures,
            &format!("3.3 {} asset 落点正确且可执行", target.label()),
            metadata.is_file() && metadata.permissions().mode() & 0o111 != 0,
        );

        let (asset, tui, cli, configs) = status_input(tp);
        let tui_refs: Vec<&str> = tui.iter().map(String::as_str).collect();
        let config_refs: Vec<Option<&str>> = configs.iter().map(|s| s.as_deref()).collect();
        let status = targets::status(
            target,
            StatusInput {
                asset: Some(&asset),
                tui_configs: &tui_refs,
                cli_config: cli.as_deref(),
                configs: &config_refs,
            },
        );
        check(
            &mut failures,
            &format!("3.4 {} 安装后状态为 current", target.label()),
            status == Status::Current,
        );

        config::uninstall(&file, &terminals, tp, None)
            .await
            .unwrap_or_else(|error| panic!("撤销 {} 失败：{error}", target.label()));
        check(
            &mut failures,
            &format!("3.4 {} 撤销后 asset 消失", target.label()),
            !tp.asset_path.exists(),
        );

        let unchanged = match target {
            Target::Claude => {
                fs::read_to_string(&tp.config_paths[0]).expect("读 claude 配置") == claude_original
            }
            Target::Codex => {
                fs::read_to_string(&tp.config_paths[0]).expect("读 codex hooks")
                    == codex_hooks_original
                    && fs::read_to_string(&tp.config_paths[1]).expect("读 codex config")
                        == codex_config_original
            }
            Target::Opencode => {
                fs::read_to_string(&tp.tui_configs[0]).expect("读 tui 配置")
                    == opencode_tui_original
                    && fs::read_to_string(tp.cli_config.as_ref().expect("cli 路径"))
                        .expect("读 cli 配置")
                        == opencode_cli_original
            }
            Target::Kimi => {
                fs::read_to_string(&tp.config_paths[0]).expect("读 kimi 配置") == kimi_original
            }
            Target::Copilot => {
                fs::read_to_string(&tp.config_paths[0]).expect("读 copilot 配置") == copilot_original
            }
            Target::Devin => {
                fs::read_to_string(&tp.config_paths[0]).expect("读 devin 配置") == devin_original
            }
            Target::Droid => {
                fs::read_to_string(&tp.config_paths[0]).expect("读 droid settings")
                    == droid_settings_original
                    && fs::read_to_string(&tp.config_paths[1]).expect("读 droid hooks")
                        == droid_hooks_original
            }
            Target::Kilo => {
                fs::read_to_string(&tp.config_paths[0]).expect("读 kilo 配置") == kilo_original
            }
            Target::Qodercli => {
                fs::read_to_string(&tp.config_paths[0]).expect("读 qodercli 配置")
                    == qodercli_original
            }
            Target::Qwen => {
                fs::read_to_string(&tp.config_paths[0]).expect("读 qwen 配置") == qwen_original
            }
            Target::Cursor => {
                let got: serde_json::Value = serde_json::from_str(
                    &fs::read_to_string(&tp.config_paths[0]).expect("读 cursor 配置"),
                )
                .expect("解析 cursor 配置");
                let want: serde_json::Value =
                    serde_json::from_str(cursor_original).expect("解析 cursor 原始配置");
                got == want
            }
            Target::Mastracode => {
                let got: serde_json::Value = serde_json::from_str(
                    &fs::read_to_string(&tp.config_paths[0]).expect("读 mastracode 配置"),
                )
                .expect("解析 mastracode 配置");
                let want: serde_json::Value =
                    serde_json::from_str(mastracode_original).expect("解析 mastracode 原始配置");
                got == want
            }
            Target::AntigravityCli => {
                fs::read_to_string(&tp.config_paths[0]).expect("读 antigravity-cli 配置")
                    == agy_original
            }
            Target::Grok => {
                !tp.config_paths[0].exists()
                    && fs::read_to_string(tp.config_dir.join("hooks").join("user.json"))
                        .expect("读 grok 用户 hook")
                        == grok_user_hook
            }
            Target::Hermes => {
                !tp.config_paths[0].exists()
                    && fs::read_to_string(&tp.config_paths[1]).expect("读 hermes config.yaml")
                        == hermes_original
            }
            _ => true,
        };
        check(
            &mut failures,
            &format!("3.4 {} 撤销后配置回到原始样本", target.label()),
            unchanged,
        );
        check(
            &mut failures,
            &format!("3.4 {} 配置文件本身保留", target.label()),
            match target {
                Target::Claude
                | Target::Kimi
                | Target::Copilot
                | Target::Devin
                | Target::Kilo
                | Target::Qodercli
                | Target::Qwen
                | Target::Cursor
                | Target::Mastracode
                | Target::AntigravityCli => tp.config_paths[0].is_file(),
                Target::Codex | Target::Droid => tp.config_paths.iter().all(|path| path.is_file()),
                Target::Opencode => {
                    tp.tui_configs[0].is_file()
                        && tp.cli_config.as_ref().is_some_and(|path| path.is_file())
                }
                Target::Grok => tp.config_dir.join("hooks").join("user.json").is_file(),
                _ => true,
            },
        );
        check(
            &mut failures,
            &format!("3.4 {} 撤销后状态为 not installed", target.label()),
            !tp.asset_path.exists(),
        );
    }

    // ---------- 失败如实暴露：目录不存在 ----------
    let missing_home = temp_home("missing");
    let missing_env = resolve_environment(&terminals, &missing_home).await;
    let missing_claude = missing_env
        .target_paths(Target::Claude)
        .expect("claude 路径");
    let missing = config::install(&file, &terminals, &missing_claude, None).await;
    check(
        &mut failures,
        "3.5 配置目录不存在时报出目录与原因",
        missing
            .as_ref()
            .is_err_and(|error| error.to_string().contains("配置目录不存在")),
    );
    check(
        &mut failures,
        "3.5 目录不存在时不写 asset",
        !missing_claude.asset_path.exists(),
    );

    // ---------- 失败如实暴露：JSON 损坏 ----------
    let broken_home = temp_home("broken");
    let broken_env = resolve_environment(&terminals, &broken_home).await;
    let broken_claude = broken_env.target_paths(Target::Claude).expect("claude 路径");
    fs::create_dir_all(&broken_claude.config_dir).expect("建立 claude 目录");
    let broken = "{\n  \"hooks\": [\n";
    fs::write(&broken_claude.config_paths[0], broken).expect("写入损坏配置");
    let broken_install = config::install(&file, &terminals, &broken_claude, None).await;
    check(
        &mut failures,
        "3.5 JSON 损坏时报出解析失败",
        broken_install
            .as_ref()
            .is_err_and(|error| error.to_string().contains("配置解析失败")),
    );
    check(
        &mut failures,
        "3.5 解析失败时配置内容不变",
        fs::read_to_string(&broken_claude.config_paths[0]).expect("读配置") == broken,
    );
    check(
        &mut failures,
        "3.5 解析失败时不写 asset",
        !broken_claude.asset_path.exists(),
    );

    // ---------- 失败如实暴露：settings.json 不可写 ----------
    let readonly_home = temp_home("readonly");
    let readonly_env = resolve_environment(&terminals, &readonly_home).await;
    let readonly_claude = readonly_env
        .target_paths(Target::Claude)
        .expect("claude 路径");
    fs::create_dir_all(&readonly_claude.config_dir).expect("建立 claude 目录");
    let readonly_dir = readonly_home.join("readonly-target");
    fs::create_dir_all(&readonly_dir).expect("建立只读目录");
    let readonly_settings = readonly_dir.join("settings.json");
    fs::write(&readonly_settings, claude_original).expect("写入只读配置");
    symlink(&readonly_settings, &readonly_claude.config_paths[0]).expect("建立配置符号链接");
    fs::set_permissions(&readonly_dir, fs::Permissions::from_mode(0o555))
        .expect("设置只读目录");
    let readonly = config::install(&file, &terminals, &readonly_claude, None).await;
    check(
        &mut failures,
        "3.5 settings.json 不可写时报出写入失败",
        readonly
            .as_ref()
            .is_err_and(|error| error.to_string().contains("写入")),
    );
    check(
        &mut failures,
        "3.5 不可写时配置内容不变",
        fs::read_to_string(&readonly_settings).expect("读只读配置") == claude_original,
    );
    let _ = fs::set_permissions(&readonly_dir, fs::Permissions::from_mode(0o755));

    // ---------- 5.3 装 pi：真实状态回填与重启提示 ----------
    let install_home = temp_home("install");
    let install_env = pinned_env(&install_home);
    let install_environment = resolve_environment(&terminals, &install_home).await;
    let pi_paths = install_environment
        .target_paths(Target::Pi)
        .expect("pi 路径");
    fs::create_dir_all(&pi_paths.config_dir).expect("建立 pi 目录");
    let installed =
        app::install_integration(&file, &terminals, None, Target::Pi, install_env.clone()).await;
    check(
        &mut failures,
        "5.3 worker 装 pi 后读回状态为 current",
        installed.status() == Some(Status::Current),
    );
    check(
        &mut failures,
        "5.3 成功状态行提示重启该 agent 生效",
        installed.message().contains("重启该 agent 生效"),
    );
    check(
        &mut failures,
        "5.3 worker 写入的 pi asset 可执行",
        fs::metadata(&pi_paths.asset_path)
            .map(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
            .unwrap_or(false),
    );
    let rows = app::integration_rows(&file, &terminals, None, install_env)
        .await
        .expect("打开浮层读取四行");
    check(
        &mut failures,
        "5.3 打开浮层时 pi 行状态为 current",
        rows.iter()
            .find(|row| row.target == Target::Pi)
            .is_some_and(|row| row.status == Status::Current),
    );

    // ---------- 5.4 卸载：取消不动，确认后删文件与条目 ----------
    let uninstall_home = temp_home("uninstall");
    let uninstall_env = pinned_env(&uninstall_home);
    let uninstall_environment = resolve_environment(&terminals, &uninstall_home).await;
    let opencode_paths = uninstall_environment
        .target_paths(Target::Opencode)
        .expect("opencode 路径");
    fs::create_dir_all(&opencode_paths.config_dir).expect("建立 opencode 目录");
    let opencode_tui_original = concat!(
        "{\n",
        "  // keep comment\n",
        "  \"theme\": \"system\",\n",
        "  \"plugin\": [\"user.js\"]\n",
        "}\n",
    );
    let opencode_cli_original = "{\"plugins\":[\"other.js\"]}\n";
    fs::write(&opencode_paths.tui_configs[0], opencode_tui_original).expect("写入 tui 配置");
    let opencode_cli_path = opencode_paths
        .cli_config
        .as_ref()
        .expect("opencode cli 路径");
    fs::write(opencode_cli_path, opencode_cli_original).expect("写入 cli 配置");
    let installed_opencode = app::install_integration(
        &file,
        &terminals,
        None,
        Target::Opencode,
        uninstall_env.clone(),
    )
    .await;
    check(
        &mut failures,
        "5.4 装 opencode 后读回状态为 current",
        installed_opencode.status() == Some(Status::Current),
    );
    let rows = app::integration_rows(&file, &terminals, None, uninstall_env.clone())
        .await
        .expect("读取全部 integration 行");
    let mut overlay = Overlay::integrations(rows);
    for _ in 0..Target::Opencode.index() {
        let _ = overlay.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
    }
    check(
        &mut failures,
        "5.4 j 选中 opencode 行",
        overlay.selected_integration() == Some(Target::Opencode),
    );
    let _ = overlay.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::NONE));
    check(
        &mut failures,
        "5.4 u 先进入 opencode 卸载确认",
        overlay.integration_confirming() == Some(Target::Opencode),
    );
    let _ = overlay.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    check(
        &mut failures,
        "5.4 esc 取消确认且资产与条目仍在",
        overlay.integration_confirming().is_none()
            && opencode_paths.asset_path.is_file()
            && fs::read_to_string(&opencode_paths.tui_configs[0])
                .is_ok_and(|text| text.contains(assets::OPENCODE_PLUGIN_SPEC))
            && fs::read_to_string(opencode_cli_path)
                .is_ok_and(|text| text.contains(assets::OPENCODE_PLUGIN_SPEC)),
    );
    let _ = overlay.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::NONE));
    let confirm = overlay.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    check(
        &mut failures,
        "5.4 确认产出 opencode 卸载意图",
        confirm == OverlayOutcome::Integration(IntegrationAction::Uninstall(Target::Opencode)),
    );
    let removed = app::uninstall_integration(
        &file,
        &terminals,
        None,
        Target::Opencode,
        uninstall_env,
    )
    .await;
    check(
        &mut failures,
        "5.4 卸载后读回状态为 not installed",
        removed.status() == Some(Status::NotInstalled),
    );
    check(
        &mut failures,
        "5.4 确认后文件与本 integration 条目消失，配置文件保留",
        !opencode_paths.asset_path.exists()
            && fs::read_to_string(&opencode_paths.tui_configs[0]).is_ok_and(|text| {
                text.contains("user.js") && !text.contains(assets::OPENCODE_PLUGIN_SPEC)
            })
            && fs::read_to_string(opencode_cli_path).is_ok_and(|text| {
                text.contains("other.js") && !text.contains(assets::OPENCODE_PLUGIN_SPEC)
            }),
    );

    // ---------- 5.5 失败回填：四种原因文本，状态不变 ----------
    // 目录不存在（agent 未安装）
    let flow_missing_home = temp_home("flow-missing");
    let flow_missing_env = pinned_env(&flow_missing_home);
    let flow_missing_environment = resolve_environment(&terminals, &flow_missing_home).await;
    let flow_missing_claude = flow_missing_environment
        .target_paths(Target::Claude)
        .expect("claude 路径");
    let flow_missing = app::install_integration(
        &file,
        &terminals,
        None,
        Target::Claude,
        flow_missing_env,
    )
    .await;
    check(
        &mut failures,
        "5.5 目录不存在时状态行带目录与原因且状态不变",
        flow_missing.status().is_none()
            && flow_missing.message().contains("配置目录不存在")
            && flow_missing
                .message()
                .contains(&flow_missing_claude.config_dir.display().to_string()),
    );

    // 配置解析失败
    let flow_broken_home = temp_home("flow-broken");
    let flow_broken_env = pinned_env(&flow_broken_home);
    let flow_broken_environment = resolve_environment(&terminals, &flow_broken_home).await;
    let flow_broken_claude = flow_broken_environment
        .target_paths(Target::Claude)
        .expect("claude 路径");
    fs::create_dir_all(&flow_broken_claude.config_dir).expect("建立 claude 目录");
    let flow_broken_settings = flow_broken_claude.config_paths[0].clone();
    let flow_broken_text = "{\n  \"hooks\": [\n";
    fs::write(&flow_broken_settings, flow_broken_text).expect("写入损坏配置");
    let flow_broken = app::install_integration(
        &file,
        &terminals,
        None,
        Target::Claude,
        flow_broken_env,
    )
    .await;
    check(
        &mut failures,
        "5.5 解析失败时状态行带文件与原因且配置不变",
        flow_broken.status().is_none()
            && flow_broken.message().contains("配置解析失败")
            && flow_broken
                .message()
                .contains(&flow_broken_settings.display().to_string())
            && fs::read_to_string(&flow_broken_settings).expect("读配置") == flow_broken_text,
    );

    // chmod 失败：PATH 上只放一个退出 1 的 chmod
    let flow_chmod_home = temp_home("flow-chmod");
    let flow_chmod_environment = resolve_environment(&terminals, &flow_chmod_home).await;
    let flow_chmod_pi = flow_chmod_environment
        .target_paths(Target::Pi)
        .expect("pi 路径");
    fs::create_dir_all(&flow_chmod_pi.config_dir).expect("建立 pi 目录");
    let fake_bin = flow_chmod_home.join("bin");
    fs::create_dir_all(&fake_bin).expect("建立缺 chmod 的 PATH");
    symlink("/bin/sh", fake_bin.join("sh")).expect("放入 sh");
    let mut flow_chmod_env = pinned_env(&flow_chmod_home);
    flow_chmod_env.insert("PATH".to_string(), fake_bin.to_string_lossy().into_owned());
    let flow_chmod =
        app::install_integration(&file, &terminals, None, Target::Pi, flow_chmod_env).await;
    check(
        &mut failures,
        "5.5 chmod 失败时状态行带文件与原因且状态不变",
        flow_chmod.status().is_none()
            && flow_chmod.message().contains("可执行失败")
            && flow_chmod
                .message()
                .contains(&flow_chmod_pi.asset_path.display().to_string())
            && !flow_chmod_pi.asset_path.exists(),
    );

    // machine.exec 不可用：与 worker 共用同一条失败文案
    let unavailable = IntegrationResult::failed(InstallError::ExecUnavailable {
        reason: "core test does not offer `machine.exec`".to_string(),
    });
    check(
        &mut failures,
        "5.5 machine.exec 不可用时状态行带原因且状态不变",
        unavailable.status().is_none()
            && unavailable.message().contains("machine.exec 不可用")
            && unavailable
                .message()
                .contains("core test does not offer `machine.exec`"),
    );

    for home in [
        &base,
        &missing_home,
        &broken_home,
        &readonly_home,
        &install_home,
        &uninstall_home,
        &flow_missing_home,
        &flow_broken_home,
        &flow_chmod_home,
    ] {
        let _ = fs::remove_dir_all(home);
    }
    println!("failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
}
