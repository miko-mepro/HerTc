fn main() {
    // Windows 默认预留 1 MiB。未优化构建在主线程从欢迎页进入集成时会耗尽栈。
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let stack = if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        "/STACK:16777216"
    } else {
        "-Wl,--stack,16777216"
    };
    println!("cargo:rustc-link-arg-bin=hertc={stack}");
}
