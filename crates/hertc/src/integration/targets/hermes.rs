//! `hermes` integration：进程内插件目录（`plugin.yaml` + `__init__.py`）与 `config.yaml` 启用项，负责 OSC 7577 与 OSC 7501。

use hertc_engine::file::File;
use hertc_engine::terminal::Terminals;

use crate::integration::config::{self, InstallError};
use crate::integration::registry::{BoxFuture, HookEvent, TargetOps};
use crate::integration::targets::{self, Environment, ParseError, StatusInput, TargetPaths};
use crate::integration::{Status, Target};

pub const VERSION: u32 = 1;
pub const PLUGIN_NAME: &str = "herdr-agent-state";
pub const RELATIVE_PATH: &str = "plugins/herdr-agent-state/__init__.py";
pub const MANIFEST_RELATIVE_PATH: &str = "plugins/herdr-agent-state/plugin.yaml";
pub const CONFIG_FILE: &str = "config.yaml";

const ASSET: &str = include_str!("../assets/hermes/__init__.py");
const MANIFEST: &str = include_str!("../assets/hermes/plugin.yaml");

pub fn content() -> &'static str {
    ASSET
}

pub fn manifest_content() -> &'static str {
    MANIFEST
}

pub fn resolve_paths(env: &Environment) -> Result<TargetPaths, ParseError> {
    let home = env.require_home()?;
    let config_dir = env
        .hermes_home
        .clone()
        .unwrap_or_else(|| home.join(".hermes"));
    let mut paths = TargetPaths::new(
        Target::Hermes,
        config_dir.clone(),
        config_dir.join(RELATIVE_PATH),
    );
    paths.config_paths = vec![
        config_dir.join(MANIFEST_RELATIVE_PATH),
        config_dir.join(CONFIG_FILE),
    ];
    Ok(paths)
}

pub fn events() -> &'static [HookEvent] {
    &[]
}

/// 在 `config.yaml` 中启用 `herdr-agent-state` 插件，保留无关配置、注释与同级条目。
pub fn install_config(content: &str) -> String {
    update_enabled_plugin(content, true)
}

/// 从 `config.yaml` 中移除 `herdr-agent-state` 插件启用项，保留其余配置。
pub fn uninstall_config(content: &str) -> String {
    update_enabled_plugin(content, false)
}

/// 判断 `config.yaml` 是否已启用 `herdr-agent-state` 插件。
pub fn config_enables_plugin(content: &str) -> bool {
    let lines: Vec<&str> = content.lines().collect();
    let Some(plugins_idx) = top_level_key_index(&lines, "plugins") else {
        return false;
    };
    let plugins_end = next_top_level_key_index(&lines, plugins_idx + 1).unwrap_or(lines.len());
    if let Some(items) = key_value_at_indent(lines[plugins_idx], 0, "plugins").and_then(flow_items) {
        return items.iter().any(|item| unquote(item) == PLUGIN_NAME);
    }
    let first_child = (plugins_idx + 1..plugins_end).find(|&i| line_indent(lines[i]).is_some());
    let flat_seq = first_child.is_some_and(|i| list_item_scalar(lines[i]).is_some());
    if flat_seq {
        let seq_indent = first_child.and_then(|i| line_indent(lines[i])).unwrap_or(2);
        return (plugins_idx + 1..plugins_end).any(|i| {
            line_indent(lines[i]) == Some(seq_indent)
                && list_item_scalar(lines[i]).is_some_and(|v| v == PLUGIN_NAME)
        });
    }
    let map_indent = first_child
        .and_then(|i| line_indent(lines[i]))
        .filter(|&ind| ind > 0)
        .unwrap_or(2);
    let Some(enabled_idx) =
        (plugins_idx + 1..plugins_end).find(|&i| key_at_indent(lines[i], map_indent) == Some("enabled"))
    else {
        return false;
    };
    if let Some(items) =
        key_value_at_indent(lines[enabled_idx], map_indent, "enabled").and_then(flow_items)
    {
        return items.iter().any(|item| unquote(item) == PLUGIN_NAME);
    }
    let enabled_end = next_key_at_or_above(&lines, enabled_idx + 1, plugins_end, map_indent);
    (enabled_idx + 1..enabled_end).any(|i| {
        line_indent(lines[i]).is_some_and(|ind| ind >= map_indent)
            && list_item_scalar(lines[i]).is_some_and(|v| v == PLUGIN_NAME)
    })
}

fn update_enabled_plugin(content: &str, enable: bool) -> String {
    let trailing_newline = content.ends_with('\n');
    let mut lines: Vec<String> = content.lines().map(str::to_string).collect();
    let line_refs: Vec<&str> = lines.iter().map(String::as_str).collect();

    let Some(plugins_idx) = top_level_key_index(&line_refs, "plugins") else {
        if !enable {
            return content.to_string();
        }
        let mut out = content.trim_end_matches('\n').to_string();
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str("plugins:\n  enabled:\n    - herdr-agent-state\n");
        return out;
    };

    let plugins_end = next_top_level_key_index(&line_refs, plugins_idx + 1).unwrap_or(lines.len());
    let first_child =
        (plugins_idx + 1..plugins_end).find(|&i| line_indent(&lines[i]).is_some());
    let flat_seq = first_child.is_some_and(|i| list_item_scalar(&lines[i]).is_some());
    let map_indent = first_child
        .and_then(|i| line_indent(&lines[i]))
        .filter(|&ind| ind > 0)
        .unwrap_or(2);
    let enabled_idx = (!flat_seq)
        .then(|| {
            (plugins_idx + 1..plugins_end)
                .find(|&i| key_at_indent(&lines[i], map_indent) == Some("enabled"))
        })
        .flatten();
    let plugins_flow = key_value_at_indent(&lines[plugins_idx], 0, "plugins").and_then(flow_items);

    let (key_idx, key_indent, key_name, flow) = if let Some(idx) = enabled_idx {
        let items = key_value_at_indent(&lines[idx], map_indent, "enabled").and_then(flow_items);
        (idx, map_indent, "enabled", items)
    } else if flat_seq || plugins_flow.is_some() {
        (plugins_idx, 0, "plugins", plugins_flow)
    } else {
        if !enable {
            return content.to_string();
        }
        let indent = " ".repeat(map_indent);
        lines.insert(plugins_idx + 1, format!("{indent}enabled:"));
        lines.insert(plugins_idx + 2, format!("{indent}  - {PLUGIN_NAME}"));
        return join_lines(lines, trailing_newline || content.is_empty());
    };

    if let Some(mut items) = flow {
        let exists = items.iter().any(|item| unquote(item) == PLUGIN_NAME);
        match (enable, exists) {
            (true, true) | (false, false) => return content.to_string(),
            (true, false) => items.push(PLUGIN_NAME.to_string()),
            (false, true) => items.retain(|item| unquote(item) != PLUGIN_NAME),
        }
        let (head, comment) = split_inline_comment(&lines[key_idx]);
        let indent_str = " ".repeat(key_indent);
        let new_line = if items.is_empty() {
            format!("{indent_str}{key_name}: []{comment}")
        } else {
            format!("{indent_str}{key_name}: [{}]{comment}", items.join(", "))
        };
        let _ = head;
        lines[key_idx] = new_line;
        return join_lines(lines, trailing_newline);
    }

    let section_end = if key_indent == 0 {
        plugins_end
    } else {
        next_key_at_or_above(&line_refs, key_idx + 1, plugins_end, key_indent)
    };
    let mut item_indices = Vec::new();
    let mut match_indices = Vec::new();
    let mut item_indent: Option<usize> = None;
    for i in key_idx + 1..section_end {
        if let Some(ind) = line_indent(&lines[i]) {
            if let Some(val) = list_item_scalar(&lines[i]) {
                if item_indent.is_none() {
                    item_indent = Some(ind);
                }
                if Some(ind) == item_indent {
                    item_indices.push(i);
                    if val == PLUGIN_NAME {
                        match_indices.push(i);
                    }
                }
            }
        }
    }

    match (enable, match_indices.is_empty()) {
        (true, false) | (false, true) => return content.to_string(),
        (true, true) => {
            let ind = item_indent.unwrap_or(key_indent + 2);
            let insert_at = item_indices.last().map(|&i| i + 1).unwrap_or(key_idx + 1);
            lines.insert(insert_at, format!("{}- {PLUGIN_NAME}", " ".repeat(ind)));
        }
        (false, false) => {
            let all_removed = match_indices.len() == item_indices.len();
            for &idx in match_indices.iter().rev() {
                lines.remove(idx);
            }
            if all_removed {
                let (head, comment) = split_inline_comment(&lines[key_idx]);
                lines[key_idx] = format!("{} []{comment}", head.trim_end());
            }
        }
    }

    join_lines(lines, trailing_newline)
}

fn join_lines(lines: Vec<String>, trailing_newline: bool) -> String {
    let mut out = lines.join("\n");
    if trailing_newline && !out.is_empty() {
        out.push('\n');
    }
    out
}

fn line_indent(line: &str) -> Option<usize> {
    let trimmed = line.trim_start();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    Some(line.len() - trimmed.len())
}

fn strip_comment(s: &str) -> &str {
    split_inline_comment(s).0
}

fn split_inline_comment(s: &str) -> (&str, &str) {
    let bytes = s.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'#' if !in_single && !in_double => {
                if i == 0 || bytes[i - 1].is_ascii_whitespace() {
                    let head = s[..i].trim_end();
                    return (head, &s[head.len()..]);
                }
            }
            _ => {}
        }
    }
    (s, "")
}

fn key_at_indent(line: &str, indent: usize) -> Option<&str> {
    if line_indent(line) != Some(indent) {
        return None;
    }
    let rest = strip_comment(&line[indent..]).trim_end();
    if rest.starts_with('-') {
        return None;
    }
    let (key, _) = rest.split_once(':')?;
    Some(key.trim())
}

fn key_value_at_indent<'a>(line: &'a str, indent: usize, expected: &str) -> Option<&'a str> {
    if line_indent(line) != Some(indent) {
        return None;
    }
    let rest = strip_comment(&line[indent..]).trim_end();
    let (key, val) = rest.split_once(':')?;
    if key.trim() != expected {
        return None;
    }
    Some(val.trim())
}

fn top_level_key_index(lines: &[&str], key: &str) -> Option<usize> {
    lines.iter().position(|line| key_at_indent(line, 0) == Some(key))
}

fn next_top_level_key_index(lines: &[&str], start: usize) -> Option<usize> {
    (start..lines.len()).find(|&i| line_indent(lines[i]) == Some(0))
}

fn next_key_at_or_above(lines: &[&str], start: usize, end: usize, indent: usize) -> usize {
    for i in start..end {
        if let Some(ind) = line_indent(lines[i]) {
            if ind <= indent && list_item_scalar(lines[i]).is_none() {
                return i;
            }
        }
    }
    end
}

fn list_item_scalar(line: &str) -> Option<&str> {
    let trimmed = strip_comment(line).trim();
    let rest = trimmed.strip_prefix('-')?;
    if !rest.is_empty() && !rest.starts_with(' ') && !rest.starts_with('\t') {
        return None;
    }
    Some(unquote(rest.trim()))
}

fn flow_items(val: &str) -> Option<Vec<String>> {
    let inner = val.strip_prefix('[')?.strip_suffix(']')?.trim();
    if inner.is_empty() {
        return Some(Vec::new());
    }
    Some(
        inner
            .split(',')
            .map(|part| part.trim().to_string())
            .filter(|part| !part.is_empty())
            .collect(),
    )
}

fn unquote(s: &str) -> &str {
    let s = s.trim();
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

pub fn install<'a>(
    file: &'a File<'a>,
    terminals: &'a Terminals<'a>,
    paths: &'a TargetPaths,
    on: Option<&'a str>,
) -> BoxFuture<'a, Result<(), InstallError>> {
    Box::pin(async move {
        let manifest_path = config::config_path(paths, 0)?;
        let config_path = config::config_path(paths, 1)?;
        let existing = config::read_optional(file, &config_path, on)
            .await?
            .unwrap_or_default();
        let updated = install_config(&existing);

        config::write_text(file, &manifest_path, manifest_content(), on).await?;
        config::write_text(file, &paths.asset_path, content(), on).await?;
        config::chmod_executable(terminals, &paths.asset_path, on).await?;
        if updated != existing {
            config::write_text(file, &config_path, &updated, on).await?;
        }
        Ok(())
    })
}

pub fn uninstall<'a>(
    file: &'a File<'a>,
    terminals: &'a Terminals<'a>,
    paths: &'a TargetPaths,
    on: Option<&'a str>,
) -> BoxFuture<'a, Result<(), InstallError>> {
    Box::pin(async move {
        let config_path = config::config_path(paths, 1)?;
        if let Some(existing) = config::read_optional(file, &config_path, on).await? {
            let updated = uninstall_config(&existing);
            if updated != existing {
                config::write_text(file, &config_path, &updated, on).await?;
            }
        }
        if let Some(plugin_dir) = paths.asset_path.parent() {
            config::remove_dir(terminals, plugin_dir, on).await?;
        } else {
            config::remove_file(terminals, &paths.asset_path, on).await?;
        }
        Ok(())
    })
}

pub fn status(input: StatusInput<'_>) -> Status {
    let base = targets::version_status(input.asset, VERSION);
    if base != Status::Current {
        return base;
    }
    let manifest = input.configs.first().copied().flatten();
    if manifest.and_then(targets::parse_version) != Some(VERSION) {
        return Status::Outdated;
    }
    let config = input.configs.get(1).copied().flatten();
    if !config.is_some_and(config_enables_plugin) {
        return Status::Outdated;
    }
    Status::Current
}

pub const OPS: TargetOps = TargetOps {
    target: Target::Hermes,
    command_names: &["hermes"],
    asset_relative_path: RELATIVE_PATH,
    asset_version: VERSION,
    asset_content: content,
    resolve_paths,
    events,
    install,
    uninstall,
    status,
};
