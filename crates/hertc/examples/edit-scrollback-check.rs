//! 验证 scrollback 编辑：文本拼接、临时文件写入与 `$EDITOR` 启动。

#[cfg(unix)]
mod check_suite {
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::process;

    use hertc::edit_scrollback;

    fn check(failures: &mut u32, what: &str, ok: bool) {
        println!("{} {what}", if ok { "PASS" } else { "FAIL" });
        if !ok {
            *failures += 1;
        }
    }

    fn lines(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_string()).collect()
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

        // ---- 6.1 文本拼接 ----
        check(
            &mut failures,
            "6.1 没有行时文本为空",
            edit_scrollback::text(&[]) == "",
        );
        check(
            &mut failures,
            "6.1 单行不加换行",
            edit_scrollback::text(&lines(&["only"])) == "only",
        );
        check(
            &mut failures,
            "6.1 行间只有一个换行",
            edit_scrollback::text(&lines(&["a", "b", "c"])) == "a\nb\nc",
        );
        check(
            &mut failures,
            "6.1 行尾空白原样保留",
            edit_scrollback::text(&lines(&["a  ", "b\t"])) == "a  \nb\t",
        );
        check(
            &mut failures,
            "6.1 空行只贡献一个换行",
            edit_scrollback::text(&lines(&["", "x", ""])) == "\nx\n"
                && edit_scrollback::text(&lines(&["a", "", "b"])) == "a\n\nb",
        );
        check(
            &mut failures,
            "6.1 宽字符原样拼接",
            edit_scrollback::text(&lines(&["宽字符", "a界b"])) == "宽字符\na界b",
        );
        check(
            &mut failures,
            "6.1 末尾不追加空行",
            edit_scrollback::text(&lines(&["a", "b"])) == "a\nb",
        );

        // ---- 6.1 临时文件写入 ----
        let request = edit_scrollback::request(&lines(&["line 0", "line 1  "]));
        check(
            &mut failures,
            "6.1 request 的文本与 text 一致",
            request.text == "line 0\nline 1  ",
        );
        let name = request
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let pid = process::id().to_string();
        check(
            &mut failures,
            "6.1 临时文件名带进程号",
            name.starts_with("hertc-scrollback-") && name.contains(&pid) && name.ends_with(".txt"),
        );
        check(
            &mut failures,
            "6.1 临时文件落在系统临时目录",
            request.path.starts_with(std::env::temp_dir()),
        );
        check(
            &mut failures,
            "6.1 写入临时文件成功",
            edit_scrollback::write(&request).is_ok(),
        );
        check(
            &mut failures,
            "6.1 临时文件内容与文本一致",
            std::fs::read_to_string(&request.path).ok().as_deref() == Some(request.text.as_str()),
        );
        let _ = std::fs::remove_file(&request.path);

        // ---- 6.1 编辑器启动 ----
        let temp =
            std::env::temp_dir().join(format!("hertc-edit-scrollback-check-{}", process::id()));
        std::fs::create_dir_all(&temp).expect("temp dir");
        let original_editor = std::env::var_os("EDITOR");

        let marker = temp.join("editor-ran");
        let fake = temp.join("fake-editor");
        write_script(
            &fake,
            &format!("#!/bin/sh\nprintf '%s' \"$1\" > '{}'\n", marker.display()),
        );
        // SAFETY: 本示例单线程运行；隔离后只启动临时目录里的假编辑器。
        unsafe { std::env::set_var("EDITOR", &fake) };

        let request = edit_scrollback::request(&lines(&["from editor"]));
        edit_scrollback::write(&request).expect("write request");
        let launched = edit_scrollback::launch(&request);
        check(
            &mut failures,
            "6.1 编辑器正常退出返回成功状态",
            matches!(&launched, Ok(status) if status.success()),
        );
        check(
            &mut failures,
            "6.1 编辑器收到临时文件路径",
            std::fs::read_to_string(&marker).ok().as_deref() == request.path.to_str(),
        );
        let _ = std::fs::remove_file(&request.path);
        let _ = std::fs::remove_file(&marker);

        // SAFETY: 本示例单线程运行；以下三种编辑器配置都只用于本次检查。
        unsafe { std::env::remove_var("EDITOR") };
        let unset_request = edit_scrollback::request(&lines(&["unset"]));
        let unset = edit_scrollback::launch(&unset_request);
        check(
            &mut failures,
            "6.1 $EDITOR 未设置时返回带原因的 Err",
            matches!(&unset, Err(reason) if reason.contains("EDITOR")),
        );
        check(
            &mut failures,
            "6.1 $EDITOR 未设置时不启动进程",
            !marker.exists(),
        );

        // SAFETY: 单线程运行；空白值与缺失命令都只用于本次检查。
        unsafe { std::env::set_var("EDITOR", "   ") };
        check(
            &mut failures,
            "6.1 空白 $EDITOR 视为未设置",
            edit_scrollback::launch(&unset_request).is_err(),
        );

        let missing = temp.join("no-such-editor");
        // SAFETY: 单线程运行；缺失命令只用于本次检查。
        unsafe { std::env::set_var("EDITOR", &missing) };
        let missing_launch = edit_scrollback::launch(&unset_request);
        check(
            &mut failures,
            "6.1 编辑器不存在时返回带原因的 Err",
            matches!(&missing_launch, Err(reason) if !reason.is_empty()),
        );
        let _ = std::fs::remove_file(&unset_request.path);

        let failing = temp.join("failing-editor");
        write_script(&failing, "#!/bin/sh\nexit 7\n");
        // SAFETY: 单线程运行；非零退出只用于本次检查。
        unsafe { std::env::set_var("EDITOR", &failing) };
        let status = edit_scrollback::launch(&unset_request);
        check(
            &mut failures,
            "6.1 编辑器非零退出时返回它的退出状态",
            matches!(&status, Ok(status) if status.code() == Some(7)),
        );
        let _ = std::fs::remove_file(&unset_request.path);

        match original_editor {
            // SAFETY: 单线程运行，恢复检查前的 EDITOR。
            Some(editor) => unsafe { std::env::set_var("EDITOR", editor) },
            // SAFETY: 单线程运行，恢复检查前的 EDITOR。
            None => unsafe { std::env::remove_var("EDITOR") },
        }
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
    println!("FAIL edit-scrollback-check 只在 unix 上运行编辑器检查");
    println!("failures=1");
    std::process::exit(1);
}
