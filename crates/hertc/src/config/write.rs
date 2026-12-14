use std::fmt::Display;
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use toml::Spanned;
use toml::de::{DeString, DeTable, DeValue};

use super::{ConfigEdit, StatusIndicatorStyle, ToastDelivery};

static WRITE_LOCK: Mutex<()> = Mutex::new(());
static TEMP_FILE_ID: AtomicUsize = AtomicUsize::new(0);

/// 将用户确认的配置编辑保存到指定路径。
pub fn write_edit(path: &Path, edit: ConfigEdit<'_>) -> Result<(), String> {
    let _guard = WRITE_LOCK
        .lock()
        .map_err(|_| save_error(path, "配置写入锁不可用"))?;
    let original = read_config(path)
        .map_err(|error| format!("无法读取配置文件（{error}），文件 {}", path.display()))?;
    let bytes = original
        .as_ref()
        .map_or(&[][..], |file| file.bytes.as_slice());
    let content = std::str::from_utf8(bytes)
        .map_err(|error| format!("配置文件不是有效的 UTF-8（{error}），文件 {}", path.display()))?;
    validate_toml(content)
        .map_err(|error| format!("配置文件无效（{error}），文件 {}", path.display()))?;

    let mut updated = content.to_owned();
    apply_edit(&mut updated, edit).map_err(|error| save_error(path, error))?;
    validate_toml(&updated).map_err(|error| save_error(path, format!("生成的 TOML 无效，{error}")))?;

    if updated == content {
        return ensure_unchanged(path, original.as_ref());
    }
    save_config(path, original.as_ref(), &updated)
}

fn save_error(path: &Path, error: impl Display) -> String {
    format!("保存配置失败（{error}），文件 {}", path.display())
}

fn validate_toml(content: &str) -> Result<(), String> {
    toml::from_str::<toml::Value>(content)
        .map(|_| ())
        .map_err(|error| {
            let line = error.span().map_or(1, |span| {
                content.as_bytes()[..span.start.min(content.len())]
                    .iter()
                    .filter(|&&byte| byte == b'\n')
                    .count()
                    + 1
            });
            format!("第 {line} 行，{}", error.message())
        })
}

fn apply_edit(content: &mut String, edit: ConfigEdit<'_>) -> Result<(), String> {
    match edit {
        ConfigEdit::Onboarding => upsert_section_value(content, &[], "onboarding", "false"),
        ConfigEdit::Theme(name) => {
            let name = serde_json::to_string(name).map_err(|error| error.to_string())?;
            // TOML 基本字符串要求转义 U+007F。
            let name = name.replace('\u{7f}', "\\u007F");
            upsert_section_value(content, &["theme"], "auto_switch", "false")?;
            upsert_section_value(content, &["theme"], "name", &name)
        }
        ConfigEdit::StatusIndicators(style) => {
            let value = match style {
                StatusIndicatorStyle::Dots => "\"dots\"",
                StatusIndicatorStyle::Symbols => "\"symbols\"",
            };
            upsert_section_value(content, &["ui"], "status_indicators", value)
        }
        ConfigEdit::Sound(enabled) => {
            upsert_section_value(content, &["ui", "sound"], "enabled", &enabled.to_string())
        }
        ConfigEdit::ToastDelivery(delivery) => {
            let section = &["ui", "toast"];
            let value = match delivery {
                ToastDelivery::Off => "\"off\"",
                ToastDelivery::Herdr => "\"herdr\"",
                ToastDelivery::Terminal => "\"terminal\"",
                ToastDelivery::System => "\"system\"",
            };
            upsert_section_value(content, section, "delivery", value)?;
            remove_section_key(content, section, "enabled")
        }
        ConfigEdit::Language(language) => {
            let value = format!("\"{}\"", language.as_str());
            upsert_section_value(content, &["ui"], "language", &value)
        }
    }
}

struct Section<'table, 'text> {
    table: Option<&'table DeTable<'text>>,
    explicit: Option<(&'table DeTable<'text>, Range<usize>)>,
    explicit_depth: usize,
}

fn section_at<'table, 'text>(
    content: &str,
    document: &'table DeTable<'text>,
    path: &[&str],
) -> Result<Section<'table, 'text>, String> {
    let mut section = Section {
        table: Some(document),
        explicit: None,
        explicit_depth: 0,
    };
    let mut table = document;
    for (index, key) in path.iter().enumerate() {
        let Some((_, value)) = entry(table, key) else {
            section.table = None;
            return Ok(section);
        };
        table = value
            .get_ref()
            .as_table()
            .ok_or_else(|| format!("配置项 {} 必须是表", path[..=index].join(".")))?;
        // 显式表的 span 始于表头或左花括号，隐式表的 span 指向键。
        let span = value.span();
        if matches!(content.as_bytes()[span.start], b'[' | b'{') {
            section.explicit = Some((table, span));
            section.explicit_depth = index + 1;
        }
    }
    section.table = Some(table);
    Ok(section)
}

fn entry<'table, 'text>(
    table: &'table DeTable<'text>,
    key: &str,
) -> Option<(&'table Spanned<DeString<'text>>, &'table Spanned<DeValue<'text>>)> {
    table.iter().find(|(name, _)| name.get_ref().as_ref() == key)
}

fn scalar_span(
    value: &Spanned<DeValue<'_>>,
    section: &[&str],
    key: &str,
) -> Result<Range<usize>, String> {
    if value.get_ref().is_table() || value.get_ref().is_array() {
        let path = section.iter().copied().chain([key]).collect::<Vec<_>>().join(".");
        return Err(format!("配置项 {path} 必须是标量值"));
    }
    Ok(value.span())
}

fn upsert_section_value(
    content: &mut String,
    path: &[&str],
    key: &str,
    value: &str,
) -> Result<(), String> {
    let document = DeTable::parse(content).map_err(|error| error.message().to_owned())?;
    let section = section_at(content, document.get_ref(), path)?;
    if let Some((_, existing)) = section.table.and_then(|table| entry(table, key)) {
        let span = scalar_span(existing, path, key)?;
        drop(document);
        content.replace_range(span, value);
        return Ok(());
    }

    let missing = section.table.is_none();
    let explicit = section.explicit.map(|(_, span)| span);
    let depth = section.explicit_depth;
    drop(document);
    let inline = explicit
        .as_ref()
        .is_some_and(|span| content.as_bytes()[span.start] == b'{');
    if missing && !inline {
        let newline = line_ending(content);
        let assignment = format!("[{}]{newline}{key} = {value}", path.join("."));
        let offset = content.len();
        insert_line(content, offset, &assignment);
        return Ok(());
    }

    let mut key_path = path[depth..].to_vec();
    key_path.push(key);
    let assignment = format!("{} = {value}", key_path.join("."));
    match explicit {
        Some(span) if inline => insert_inline(content, span.start, &assignment),
        Some(span) => {
            let offset = next_line(content, span.end);
            insert_line(content, offset, &assignment);
        }
        None => {
            let start = skip_trivia(content, bom_len(content));
            let offset = line_start(content, start);
            insert_line(content, offset, &assignment);
        }
    }
    Ok(())
}

fn insert_line(content: &mut String, offset: usize, assignment: &str) {
    let newline = if content[..offset].ends_with("\r\n") {
        "\r\n"
    } else if content[..offset].ends_with('\n') {
        "\n"
    } else {
        line_ending(content)
    };
    if offset == content.len() && offset != bom_len(content) && !content.ends_with('\n') {
        content.push_str(newline);
        content.push_str(assignment);
    } else {
        content.insert_str(offset, &format!("{assignment}{newline}"));
    }
}

fn insert_inline(content: &mut String, opening: usize, assignment: &str) {
    let first = skip_trivia(content, opening + 1);
    if content.as_bytes()[first] == b'}' {
        content.insert_str(opening + 1, &format!(" {assignment} "));
        return;
    }

    let line = line_start(content, first);
    let insertion = if line > opening {
        let indent = &content[line..first];
        let newline = line_ending(content);
        format!("{assignment},{newline}{indent}")
    } else {
        format!("{assignment}, ")
    };
    content.insert_str(first, &insertion);
}

fn remove_section_key(content: &mut String, path: &[&str], key: &str) -> Result<(), String> {
    let document = DeTable::parse(content).map_err(|error| error.message().to_owned())?;
    let section = section_at(content, document.get_ref(), path)?;
    let Some((name, value)) = section.table.and_then(|table| entry(table, key)) else {
        return Ok(());
    };
    let end = scalar_span(value, path, key)?.end;
    let key_start = name.span().start;

    if let Some((table, span)) = section.explicit
        && content.as_bytes()[span.start] == b'{'
    {
        let previous = preceding_inline_value(content, table, key_start);
        drop(document);
        remove_inline(content, span.start, previous, end);
        return Ok(());
    }
    drop(document);

    let line = line_start(content, key_start);
    let trailing = content[end..].trim_start_matches([' ', '\t']);
    if trailing.starts_with('#') {
        let start = skip_trivia(content, line);
        let comment = content.len() - trailing.len();
        content.replace_range(start..comment, "");
    } else {
        let next = next_line(content, end);
        let mut start = line;
        if next == content.len() && !content.ends_with('\n') && line > bom_len(content) {
            start -= if content[..line].ends_with("\r\n") { 2 } else { 1 };
        }
        content.replace_range(start..next, "");
    }
    Ok(())
}

fn preceding_inline_value(content: &str, table: &DeTable<'_>, before: usize) -> Option<usize> {
    table
        .values()
        .filter_map(|value| {
            let span = value.span();
            // 点分键形成的隐式表与这些键的值位于同一张内联表。
            if let Some(nested) = value.get_ref().as_table()
                && content.as_bytes()[span.start] != b'{'
            {
                return preceding_inline_value(content, nested, before);
            }
            (span.end <= before).then_some(span.end)
        })
        .max()
}

fn remove_inline(content: &mut String, opening: usize, previous: Option<usize>, end: usize) {
    let preceding_comma = previous.map(|offset| skip_trivia(content, offset));
    let start = skip_trivia(content, preceding_comma.map_or(opening + 1, |comma| comma + 1));
    let following = skip_trivia(content, end);
    if content.as_bytes()[following] == b',' {
        content.remove(following);
        content.replace_range(start..end, "");
    } else {
        content.replace_range(start..end, "");
        if let Some(comma) = preceding_comma {
            content.remove(comma);
        }
    }
}

fn bom_len(content: &str) -> usize {
    content.len() - content.strip_prefix('\u{feff}').unwrap_or(content).len()
}

fn line_ending(content: &str) -> &'static str {
    match content.find('\n') {
        Some(end) if content[..end].ends_with('\r') => "\r\n",
        _ => "\n",
    }
}

fn line_start(content: &str, offset: usize) -> usize {
    content[..offset]
        .rfind('\n')
        .map_or_else(|| bom_len(content), |newline| newline + 1)
}

fn next_line(content: &str, offset: usize) -> usize {
    content[offset..]
        .find('\n')
        .map_or(content.len(), |newline| offset + newline + 1)
}

fn skip_trivia(content: &str, mut offset: usize) -> usize {
    loop {
        match content.as_bytes().get(offset) {
            Some(b' ' | b'\t' | b'\r' | b'\n') => offset += 1,
            Some(b'#') => offset = next_line(content, offset),
            _ => return offset,
        }
    }
}

#[derive(PartialEq, Eq)]
struct ConfigFile {
    path: PathBuf,
    bytes: Vec<u8>,
    permissions: Permissions,
}

fn read_config(path: &Path) -> io::Result<Option<ConfigFile>> {
    match fs::symlink_metadata(path) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    let path = fs::canonicalize(path)?;
    if !fs::metadata(&path)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "配置路径必须是普通文件",
        ));
    }
    let mut file = File::open(&path)?;
    let permissions = file.metadata()?.permissions();
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(Some(ConfigFile {
        path,
        bytes,
        permissions,
    }))
}

fn ensure_unchanged(path: &Path, original: Option<&ConfigFile>) -> Result<(), String> {
    match read_config(path) {
        Ok(current) if current.as_ref() == original => Ok(()),
        Ok(_) => Err(format!("配置文件已被外部修改（{}）", path.display())),
        Err(error)
            if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::InvalidData) =>
        {
            Err(format!("配置文件已被外部修改（{error}），文件 {}", path.display()))
        }
        Err(error) => Err(format!("无法复核配置文件（{error}），文件 {}", path.display())),
    }
}

fn save_config(path: &Path, original: Option<&ConfigFile>, content: &str) -> Result<(), String> {
    let destination = original.map_or(path, |file| file.path.as_path());
    let parent = destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let io_error = |error| save_error(path, error);
    if original.is_none() {
        fs::create_dir_all(parent).map_err(io_error)?;
    }
    let (temporary, mut file) = create_temporary_file(parent).map_err(io_error)?;

    let saved = (|| {
        file.write_all(content.as_bytes()).map_err(io_error)?;
        if let Some(original) = original {
            file.set_permissions(original.permissions.clone())
                .map_err(io_error)?;
        }
        file.sync_all().map_err(io_error)?;
        drop(file);
        ensure_unchanged(path, original)?;
        fs::rename(&temporary, destination).map_err(io_error)
    })();

    if let Err(error) = saved {
        return Err(match fs::remove_file(&temporary) {
            Ok(()) => error,
            Err(cleanup) => format!("{error}，清理临时文件失败（{cleanup}）"),
        });
    }
    Ok(())
}

fn create_temporary_file(parent: &Path) -> io::Result<(PathBuf, File)> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let pid = std::process::id();
    for _ in 0..128 {
        let id = TEMP_FILE_ID.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!(".hertc-config-{pid}-{id}.tmp"));
        match options.open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "无法创建唯一的配置临时文件",
    ))
}
