#!/bin/sh
# 项目级工具链：Zig 与 Rust 都装在仓库的 .tools/ 下，不写用户目录。
# Zig 版本以 .zig-version 为唯一真相源；Rust 版本以 rust-toolchain.toml 为准。
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
version=$(cat "$root/.zig-version")
zig_dir="$root/.tools/zig-$version"

if [ ! -x "$zig_dir/zig" ]; then
    mkdir -p "$root/.tools"
    sh "$root/scripts/install-zig.sh" "$zig_dir"
fi

export CARGO_HOME="$root/.tools/cargo"
export RUSTUP_HOME="$root/.tools/rustup"

if [ ! -x "$CARGO_HOME/bin/cargo" ]; then
    mkdir -p "$root/.tools"
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
        | sh -s -- -y --no-modify-path --default-toolchain none --profile minimal
fi

ZIG="$zig_dir/zig"
export ZIG
PATH="$CARGO_HOME/bin:$zig_dir:$PATH"
export PATH

# Zig 的 atomic rename 在 fuseblk（SyncData）上返回 EINVAL，构建产物放本地 ext4。
CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/hertc-target}"
export CARGO_TARGET_DIR
mkdir -p "$CARGO_TARGET_DIR"

exec "$@"
