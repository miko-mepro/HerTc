#!/bin/sh
# hertc 安装器：取 latest.json manifest，校验 sha256 后安装对应平台的程序，并检查 herdr-core。
#
#   curl -fsSL <releases>/install.sh | sh
#   HERDC_VERSION=0.1.0 sh install.sh        # 固定版本（取 manifest 的 releases 条目）
#   HERDC_INSTALL_DIR=~/bin sh install.sh    # 换安装目录
#   HERDC_RELEASES_URL=file:///tmp/mirror sh install.sh   # 镜像或演练
#
# 依赖：curl、awk、sha256sum（或 shasum / openssl）。herdr-core 缺失时执行官方安装脚本。
#
# manifest 由 scripts/release-manifest.py 生成（indent=2，每个标量独占一行）；
# 下面的取值函数按该布局解析，改生成脚本时必须同步改这里。
set -eu

BIN=hertc
# manifest、安装脚本和程序都从仓库 distribution 目录下载。
DEFAULT_RELEASES_URL='https://raw.githubusercontent.com/miko-mepro/HerTc/HEAD/distribution'
RELEASES_URL=${HERDC_RELEASES_URL:-$DEFAULT_RELEASES_URL}
RELEASES_URL=${RELEASES_URL%/}
INSTALL_DIR=${HERDC_INSTALL_DIR:-${HOME:?请先设置 HOME 或 HERDC_INSTALL_DIR}/.local/bin}
CORE_URL=${HERDC_CORE_URL:-https://releases.herdr.dev/core/install.sh}
STATE_DIR=${XDG_STATE_HOME:-${HOME:?}/.local/state}/hertc
PINNED_VERSION=${HERDC_VERSION:-}

log() { printf '  %s\n' "$*"; }
warn() { printf '  ! %s\n' "$*" >&2; }
die() { printf 'hertc install.sh: %s\n' "$*" >&2; exit 1; }

need() {
    command -v "$1" >/dev/null 2>&1 || die "需要 '$1'，请先安装它"
}

# --- 平台 -------------------------------------------------------------------

detect_platform() {
    os=$(uname -s 2>/dev/null || echo unknown)
    arch=$(uname -m 2>/dev/null || echo unknown)
    case "$os" in
        Linux) os=linux ;;
        Darwin) os=macos
            if [ "$(sysctl -in sysctl.proc_translated 2>/dev/null || true)" = 1 ]; then arch=arm64; fi ;;
        *) die "支持 Linux 和 macOS；Windows x64 请在 PowerShell 运行 install.ps1" ;;
    esac
    case "$arch" in
        x86_64|amd64) arch=x86_64 ;;
        arm64|aarch64) arch=aarch64 ;;
        *) die "不支持的架构 ${arch}，需要 x86_64 或 ARM64" ;;
    esac
    PLATFORM=$os-$arch
    ASSET=hertc-$PLATFORM
    log "平台 $PLATFORM"
}

# --- manifest 取值 ----------------------------------------------------------
# 把 manifest 按缩进摊平成 "dotted.path<TAB>原始值" 的表格。

flatten_manifest() {
    awk '
        {
            line = $0
            sub(/\r$/, "", line)
            indent = 0
            while (substr(line, indent + 1, 1) == " ") indent++
            rest = substr(line, indent + 1)
            sub(/,$/, "", rest)
            if (rest == "" || rest == "{" || rest == "}" || rest == "[" || rest == "]") next
            depth = indent / 2 - 1
            if (depth < 0) next
            quote = index(substr(rest, 2), "\"")
            if (quote <= 1) next
            key = substr(rest, 2, quote - 1)
            body = substr(rest, quote + 2)
            sub(/^:[[:space:]]*/, "", body)
            if (body == "{") { stack[depth] = key; next }
            if (body == "{}" || body == "[]") next
            path = ""
            for (i = 0; i < depth; i++) path = path stack[i] "."
            printf "%s%s\t%s\n", path, key, body
        }
    ' "$1"
}

value_of() {
    awk -F'\t' -v key="$1" '$1 == key { print $2; exit }' "$FLAT"
}

# 去掉 JSON 字符串的引号，得到原样（仍带转义）的内容。
unquote() {
    case $1 in
        \"*\") quoted=${1#\"}; printf '%s' "${quoted%\"}" ;;
        *) printf '%s' "$1" ;;
    esac
}

is_sha256() {
    case $1 in
        *[!0-9a-fA-F]*|"") return 1 ;;
    esac
    [ ${#1} -eq 64 ]
}

# --- herdr-core -------------------------------------------------------------

have_hc() {
    command -v hc >/dev/null 2>&1 ||
        [ -x "$INSTALL_DIR/hc" ] ||
        [ -x "${HOME:-}/.local/bin/hc" ]
}

# 按 X.Y.Z 数值比较：$1 不低于 $2 时返回 0。
version_at_least() {
    awk -v a="$1" -v b="$2" 'BEGIN {
        na = split(a, x, "."); nb = split(b, y, ".")
        if (na != 3 || nb != 3) exit 2
        for (i = 1; i <= 3; i++) {
            if (x[i] + 0 > y[i] + 0) exit 0
            if (x[i] + 0 < y[i] + 0) exit 1
        }
        exit 0
    }'
}

hc_version() {
    raw=$("$1" --version 2>/dev/null || true)
    candidate=$(printf '%s\n' "$raw" | awk '{
        for (i = 1; i <= NF; i++)
            if ($i ~ /^[0-9]+\.[0-9]+\.[0-9]+$/) { print $i; exit }
    }')
    printf '%s' "$candidate"
}

check_core() {
    min_version=$1
    if ! have_hc; then
        log "未发现 herdr-core（hc），执行官方安装脚本 $CORE_URL"
        curl -fsSL --retry 3 --connect-timeout 15 --max-time 600 "$CORE_URL" -o "$WORK/core-install.sh" ||
            die "下载 herdr-core 安装脚本失败：$CORE_URL"
        sh "$WORK/core-install.sh" || die "herdr-core 安装脚本执行失败；先装好 hc 再重跑本脚本"
        have_hc || die "herdr-core 安装后仍未找到 hc；先装好 hc（https://releases.herdr.dev/core/install.sh）再重跑"
    fi
    hc_path=$(command -v hc 2>/dev/null || true)
    [ -n "$hc_path" ] || hc_path="$INSTALL_DIR/hc"
    [ -x "$hc_path" ] || hc_path="${HOME:-}/.local/bin/hc"
    installed=$(hc_version "$hc_path")
    if [ -z "$installed" ]; then
        die "无法从 '$hc_path --version' 读出 X.Y.Z；本版本 hertc 需要 hc >= $min_version"
    fi
    if ! version_at_least "$installed" "$min_version"; then
        die "hc $installed 低于本版本 hertc 需要的 ${min_version}；请先执行 hc update"
    fi
    log "herdr-core hc ${installed}（要求 >= ${min_version}）"
}

# --- 状态目录 ---------------------------------------------------------------

# 从既有 product-announcements.json 取出 seen 的原始 JSON 值，升级时原样保留。
extract_seen() {
    [ -f "$1" ] || { printf '[]'; return; }
    awk '
        function balanced(s,   i, c, depth) {
            depth = 0
            for (i = 1; i <= length(s); i++) {
                c = substr(s, i, 1)
                if (c == "[") depth++
                else if (c == "]") depth--
            }
            return depth
        }
        !started && /^[[:space:]]*"seen"[[:space:]]*:/ {
            started = 1
            sub(/^[[:space:]]*"seen"[[:space:]]*:[[:space:]]*/, "", $0)
            buf = $0
            if (balanced(buf) == 0) { print buf; exit }
            next
        }
        started {
            buf = buf "\n" $0
            if (balanced(buf) == 0) { print buf; exit }
        }
    ' "$1" | sed '$ s/,[[:space:]]*$//'
}

write_state() {
    version=$1
    body=$2
    ann_version=$3
    ann_id=$4
    ann_title=$5
    ann_body=$6
    seen=$7

    mkdir -p "$STATE_DIR"
    cat > "$STATE_DIR/release-notes.json" <<EOF
{
  "version": "$version",
  "revision": $revision,
  "body": "$body",
  "update_install_command": "$update_command"
}
EOF
    if [ -n "$ann_version" ]; then
        latest="{
    \"version\": \"$ann_version\",
    \"id\": \"$ann_id\",
    \"title\": \"$ann_title\",
    \"body\": \"$ann_body\"
  }"
    else
        latest="null"
    fi
    case $seen in
        \[*\]) ;;
        *) seen='[]' ;;
    esac
    {
        printf '{\n  "latest": %s,\n  "seen": %s\n}\n' "$latest" "$seen"
    } > "$STATE_DIR/product-announcements.json"
    log "已写入 $STATE_DIR/release-notes.json 与 product-announcements.json"
}

# --- 安装 -------------------------------------------------------------------

install_binary() {
    url=$1
    expected=$2
    log "下载 ${ASSET}（版本 ${version}）"
    curl -fsSL --retry 3 --connect-timeout 10 --max-time 300 "$url" -o "$WORK/$ASSET" ||
        die "下载失败：$url"

    case $SHA256_TOOL in
        sha256sum) actual=$(sha256sum < "$WORK/$ASSET" | awk '{ print $1 }') ;;
        shasum) actual=$(shasum -a 256 < "$WORK/$ASSET" | awk '{ print $1 }') ;;
        openssl) actual=$(openssl dgst -sha256 < "$WORK/$ASSET" | awk '{ print $NF }') ;;
    esac
    actual=$(printf '%s' "$actual" | tr 'A-F' 'a-f')
    if [ "$actual" != "$expected" ]; then
        die "下载文件的 sha256 是 ${actual}，与 manifest 的 $expected 不一致；已中止，原有 $BIN 未改动"
    fi
    log "sha256 校验通过：$expected"

    mkdir -p "$INSTALL_DIR"
    tmp="$INSTALL_DIR/.$BIN.tmp.$$"
    cp "$WORK/$ASSET" "$tmp"
    chmod 755 "$tmp"
    mv -f "$tmp" "$INSTALL_DIR/$BIN"
    log "已安装 $BIN 到 $INSTALL_DIR/$BIN"
}

print_path_hint() {
    case ":${PATH:-}:" in
        *":$INSTALL_DIR:"*) ;;
        *)
            warn "$INSTALL_DIR 不在 PATH 里，把它加进 shell 配置（本脚本不修改任何 shell 配置）："
            printf '\n    export PATH="%s:$PATH"\n\n' "$INSTALL_DIR" >&2
            ;;
    esac
}

main() {
    detect_platform
    need curl
    need awk
    for tool in sha256sum shasum openssl; do
        if command -v "$tool" >/dev/null 2>&1; then SHA256_TOOL=$tool; break; fi
    done
    [ -n "${SHA256_TOOL:-}" ] || die "校验 sha256 需要 sha256sum、shasum 或 openssl"

    WORK=$(mktemp -d "${TMPDIR:-/tmp}/hertc-install.XXXXXX")
    trap 'rm -rf "$WORK"' EXIT HUP INT TERM

    manifest_url="$RELEASES_URL/latest.json"
    log "读取 manifest $manifest_url"
    curl -fsSL --retry 3 --connect-timeout 10 --max-time 30 "$manifest_url" -o "$WORK/latest.json" ||
        die "无法读取 $manifest_url"

    FLAT="$WORK/latest.flat"
    flatten_manifest "$WORK/latest.json" > "$FLAT"

    core_min_version=$(unquote "$(value_of core_min_version)")
    case $core_min_version in
        [0-9]*.[0-9]*.[0-9]*) ;;
        *) die "manifest 的 core_min_version 不是 X.Y.Z：$core_min_version" ;;
    esac
    core_protocol=$(unquote "$(value_of core_protocol)")
    [ -n "$core_protocol" ] || die "manifest 缺少 core_protocol"

    manifest_version=$(unquote "$(value_of version)")
    [ -n "$manifest_version" ] || die "manifest 缺少 version"

    if [ -n "$PINNED_VERSION" ]; then
        version=$(printf '%s' "$PINNED_VERSION" | sed 's/^v//')
        prefix="releases.$version"
        [ -n "$(value_of "$prefix.version")" ] ||
            die "manifest 没有记录 $version 的发行条目，无法安装该版本"
    else
        version=$manifest_version
        prefix=""
    fi
    case $version in
        [0-9]*.[0-9]*.[0-9]*) ;;
        *) die "版本号不是 X.Y.Z：$version" ;;
    esac

    if [ -n "$prefix" ]; then
        notes_raw=$(unquote "$(value_of "$prefix.notes")")
    else
        notes_raw=$(unquote "$(value_of notes)")
    fi

    if [ -n "$prefix" ]; then
        asset_url=$(unquote "$(value_of "$prefix.assets.$PLATFORM.url")")
        asset_sha=$(unquote "$(value_of "$prefix.assets.$PLATFORM.sha256")")
    else
        asset_url=$(unquote "$(value_of "assets.$PLATFORM.url")")
        asset_sha=$(unquote "$(value_of "assets.$PLATFORM.sha256")")
    fi
    [ -n "$asset_url" ] ||
        die "版本 $version 没有 $PLATFORM 的安装文件"
    is_sha256 "$asset_sha" ||
        die "manifest 里 $PLATFORM 的 sha256 不是 64 位十六进制，拒绝下载"

    revision=$(value_of "${prefix:+$prefix.}revision")
    if [ -z "$revision" ]; then
        revision=0
        update_command="curl -fsSL $RELEASES_URL/install.sh | sh"
    else
        update_command="hertc update"
    fi
    case "$revision" in
        *[!0-9]*|0?*) die "manifest 的 revision 无效" ;;
    esac
    check_core "$core_min_version"
    OLD_STATE=""
    [ -f "$STATE_DIR/product-announcements.json" ] && OLD_STATE="$STATE_DIR/product-announcements.json"
    seen=$(extract_seen "${OLD_STATE:-/dev/null}")

    if [ -n "$prefix" ]; then
        ann_version=$(unquote "$(value_of "$prefix.announcement.version")")
        ann_id=$(unquote "$(value_of "$prefix.announcement.id")")
        ann_title=$(unquote "$(value_of "$prefix.announcement.title")")
        ann_body=$(unquote "$(value_of "$prefix.announcement.body")")
    else
        ann_version=$(unquote "$(value_of announcement.version)")
        ann_id=$(unquote "$(value_of announcement.id)")
        ann_title=$(unquote "$(value_of announcement.title)")
        ann_body=$(unquote "$(value_of announcement.body)")
    fi

    install_binary "$asset_url" "$asset_sha"

    write_state "$version" "$notes_raw" "$ann_version" "$ann_id" "$ann_title" "$ann_body" "$seen"

    print_path_hint
    log "已安装 $BIN $version 到 $INSTALL_DIR/$BIN"
    case ":${PATH:-}:" in
        *":$INSTALL_DIR:"*) log "现在可以直接运行：$BIN" ;;
        *) log "把 $INSTALL_DIR 加进 PATH 后可直接运行：$BIN" ;;
    esac
}

main "$@"
