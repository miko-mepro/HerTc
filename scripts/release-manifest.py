#!/usr/bin/env python3
"""生成与校验 distribution/latest.json。

职责与上游 herdrsource/herdr/scripts/changelog.py 的 manifest 同步一致：版本只取根
Cargo.toml 的 workspace 版本，资产记录 url 与 sha256，历史版本保留在 releases，
公告用掉后把源文件清成 null；check 供发布流程在创建 Release 之前判定版本与 tag 一致。

用法：
    scripts/release-manifest.py update --asset linux-x86_64=<二进制路径> \
        --assets-base <发布资产基址> [--notes-file <文件>] [--announcement <文件>]
    scripts/release-manifest.py check [--tag v0.1.0]
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import sys
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parent.parent
MANIFEST_PATH = ROOT / "distribution" / "latest.json"
CARGO_PATH = ROOT / "Cargo.toml"
ANNOUNCEMENT_PATH = ROOT / "distribution" / "product-announcement.json"

PLATFORM_ASSETS = {
    "linux-x86_64": "hertc-linux-x86_64",
    "linux-aarch64": "hertc-linux-aarch64",
    "windows-x86_64": "hertc-windows-x86_64.exe",
}

SHA256_RE = re.compile(r"[0-9a-f]{64}")
VERSION_RE = re.compile(r"[0-9]+\.[0-9]+\.[0-9]+")
ANNOUNCEMENT_ID_RE = re.compile(r"[a-z0-9][a-z0-9._-]*")


class ManifestError(Exception):
    """manifest 内容或参数不满足契约。"""


def read_workspace_version(cargo_path: Path = CARGO_PATH) -> str:
    try:
        content = cargo_path.read_text(encoding="utf-8")
    except FileNotFoundError as exc:
        raise ManifestError(f"找不到 {cargo_path}") from exc
    section = re.search(r"^\[workspace\.package\]\s*$(.*?)(?=^\[|\Z)", content, re.MULTILINE | re.DOTALL)
    if section is None:
        raise ManifestError(f"{cargo_path} 里没有 [workspace.package]")
    version = re.search(r'^version\s*=\s*"([^"]+)"', section.group(1), re.MULTILINE)
    if version is None:
        raise ManifestError(f"{cargo_path} 的 [workspace.package] 没有 version")
    return normalize_version(version.group(1))


def normalize_version(value: str) -> str:
    version = value.strip()
    if version.startswith("v"):
        version = version[1:]
    if VERSION_RE.fullmatch(version) is None:
        raise ManifestError(f"版本必须是 X.Y.Z：{value!r}")
    return version


def read_revision() -> int:
    raw = (ROOT / "crates/hertc/src/revision.rs").read_text().strip()
    if not re.fullmatch(r"0|[1-9][0-9]*", raw) or int(raw) > 0xffffffff:
        raise ManifestError("revision 必须是 u32 整数")
    return int(raw)


def version_key(version: str) -> tuple[int, int, int]:
    major, minor, patch = version.split(".")
    return int(major), int(minor), int(patch)


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    try:
        with path.open("rb") as handle:
            for chunk in iter(lambda: handle.read(1 << 20), b""):
                digest.update(chunk)
    except FileNotFoundError as exc:
        raise ManifestError(f"找不到资产文件 {path}") from exc
    return digest.hexdigest()


def load_manifest(path: Path) -> dict[str, Any]:
    try:
        content = path.read_text(encoding="utf-8")
    except FileNotFoundError:
        return {}
    try:
        data = json.loads(content)
    except json.JSONDecodeError as exc:
        raise ManifestError(f"{path} 不是合法 JSON：{exc}") from exc
    if not isinstance(data, dict):
        raise ManifestError(f"{path} 顶层必须是对象")
    return data


def load_json_file(path: Path, label: str) -> Any:
    try:
        content = path.read_text(encoding="utf-8")
    except FileNotFoundError as exc:
        raise ManifestError(f"找不到{label} {path}") from exc
    try:
        return json.loads(content)
    except json.JSONDecodeError as exc:
        raise ManifestError(f"{path} 不是合法 JSON：{exc}") from exc


def normalize_announcement(value: Any, version: str, label: str) -> dict[str, str] | None:
    if value is None:
        return None
    if not isinstance(value, dict):
        raise ManifestError(f"{label} 必须是对象或 null")
    extra = sorted(set(value) - {"id", "title", "body", "version"})
    if extra:
        raise ManifestError(f"{label} 含未知字段：{', '.join(extra)}")
    stamped = {"version": version}
    for key in ("id", "title", "body"):
        field = value.get(key)
        if not isinstance(field, str) or not field.strip():
            raise ManifestError(f"{label} 缺少非空字符串字段 {key}")
        stamped[key] = field.strip()
    if ANNOUNCEMENT_ID_RE.fullmatch(stamped["id"]) is None:
        raise ManifestError(f"{label} 的 id 只能用小写字母、数字、点、下划线或连字符")
    if "version" in value and normalize_version(str(value["version"])) != version:
        raise ManifestError(f"{label} 的 version 与本次版本 {version} 不一致")
    return stamped


def normalize_asset_entry(key: str, value: Any) -> dict[str, str]:
    if not isinstance(value, dict):
        raise ManifestError(f"资产 {key} 必须是对象")
    extra = sorted(set(value) - {"url", "sha256"})
    if extra:
        raise ManifestError(f"资产 {key} 含未知字段：{', '.join(extra)}")
    url = value.get("url")
    digest = value.get("sha256")
    if not isinstance(url, str) or not url.strip():
        raise ManifestError(f"资产 {key} 缺少 url")
    if not isinstance(digest, str) or SHA256_RE.fullmatch(digest.strip().lower()) is None:
        raise ManifestError(f"资产 {key} 的 sha256 不是 64 位十六进制")
    return {"url": url.strip(), "sha256": digest.strip().lower()}


def normalize_assets(value: Any, label: str) -> dict[str, dict[str, str]]:
    if value is None:
        return {}
    if not isinstance(value, dict):
        raise ManifestError(f"{label} 必须是对象")
    return {
        key: normalize_asset_entry(key, value[key])
        for key in sorted(value)
    }


def parse_asset_arguments(values: list[str]) -> dict[str, Path]:
    assets: dict[str, Path] = {}
    for value in values:
        platform, _, path = value.partition("=")
        platform = platform.strip()
        if not path:
            raise ManifestError(f"--asset 需要 <平台>=<文件>，收到 {value!r}")
        if platform not in PLATFORM_ASSETS:
            raise ManifestError(
                f"未知平台 {platform}；当前只支持 {', '.join(sorted(PLATFORM_ASSETS))}"
            )
        expected = PLATFORM_ASSETS[platform]
        if Path(path).name != expected:
            raise ManifestError(f"资产文件名必须是 {expected}，收到 {Path(path).name}")
        assets[platform] = Path(path)
    return assets


def release_assets_base(explicit: str | None) -> str:
    base = (explicit or os.environ.get("HERDC_RELEASES_URL", "")).strip()
    if not base:
        raise ManifestError(
            "缺少发布资产基址：传 --assets-base 或设 HERDC_RELEASES_URL"
        )
    return base.rstrip("/")


def command_update(args: argparse.Namespace) -> int:
    version = read_workspace_version()
    assets = parse_asset_arguments(args.asset)
    base = release_assets_base(args.assets_base) if assets else ""
    manifest_path = Path(args.manifest)
    manifest = load_manifest(manifest_path)

    urls: dict[str, dict[str, str]] = {}
    for platform, path in assets.items():
        name = PLATFORM_ASSETS[platform]
        urls[platform] = {
            "url": f"{base}/{name}",
            "sha256": sha256_file(path),
        }

    if args.notes_file:
        notes = Path(args.notes_file).read_text(encoding="utf-8").strip()
    elif manifest.get("version") == version:
        notes = str(manifest.get("notes") or "")
    else:
        notes = ""

    announcement_path = Path(args.announcement)
    ann: dict[str, str] | None = None
    if announcement_path.exists():
        ann = normalize_announcement(
            load_json_file(announcement_path, "公告文件"), version, "announcement"
        )
    consumed = ann is not None
    if ann is None and manifest.get("version") == version:
        ann = normalize_announcement(
            manifest.get("announcement"), version, "已发布的 announcement"
        )
    announcement = ann

    core_min_version = normalize_version(str(manifest.get("core_min_version") or "0.1.23"))
    core_protocol = manifest.get("core_protocol")
    if not isinstance(core_protocol, int) or isinstance(core_protocol, bool):
        raise ManifestError("manifest 的 core_protocol 必须是整数")

    releases = manifest.get("releases")
    history: dict[str, dict[str, Any]] = {}
    if isinstance(releases, dict):
        for key, entry in releases.items():
            history[normalize_version(key)] = entry

    revision = read_revision()
    history[version] = {
        "revision": revision,
        "version": version,
        "notes": notes,
        "assets": urls,
        **({"announcement": announcement} if announcement else {}),
    }
    ordered_history = {
        key: history[key] for key in sorted(history, key=version_key, reverse=True)
    }

    merged: dict[str, Any] = {
        "revision": revision,
        "version": version,
        "core_min_version": core_min_version,
        "core_protocol": core_protocol,
        "notes": notes,
        "announcement": announcement,
        "assets": {key: urls[key] for key in sorted(urls)},
        "releases": ordered_history,
    }

    manifest_path.parent.mkdir(parents=True, exist_ok=True)
    manifest_path.write_text(json.dumps(merged, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    if consumed and not args.keep_announcement:
        announcement_path.parent.mkdir(parents=True, exist_ok=True)
        announcement_path.write_text("null\n", encoding="utf-8")
        print(f"公告已并入 manifest，源文件清为 null：{announcement_path}")

    print(f"已写入 {manifest_path}：version {version}，资产 {', '.join(sorted(urls)) or '（空）'}")
    return 0


def canonicalize(manifest: dict[str, Any], label: str) -> dict[str, Any]:
    version = manifest.get("version")
    if not isinstance(version, str):
        raise ManifestError(f"{label} 缺少 version")
    version = normalize_version(version)

    core_min_version = manifest.get("core_min_version")
    if not isinstance(core_min_version, str):
        raise ManifestError(f"{label} 缺少 core_min_version")
    core_min_version = normalize_version(core_min_version)

    core_protocol = manifest.get("core_protocol")
    if not isinstance(core_protocol, int) or isinstance(core_protocol, bool):
        raise ManifestError(f"{label} 的 core_protocol 必须是整数")

    notes = manifest.get("notes")
    if not isinstance(notes, str):
        raise ManifestError(f"{label} 的 notes 必须是字符串")

    announcement = normalize_announcement(manifest.get("announcement"), version, f"{label} 的 announcement")
    assets = normalize_assets(manifest.get("assets"), f"{label} 的 assets")
    releases = manifest.get("releases")
    if not isinstance(releases, dict):
        raise ManifestError(f"{label} 的 releases 必须是对象")

    return {
        "version": version,
        "core_min_version": core_min_version,
        "core_protocol": core_protocol,
        "notes": notes,
        "announcement": announcement,
        "assets": assets,
        "releases": releases,
    }


def command_check(args: argparse.Namespace) -> int:
    cargo_version = read_workspace_version()
    manifest_path = Path(args.manifest)
    if not manifest_path.exists():
        raise ManifestError(f"缺少 {manifest_path}")
    manifest = load_manifest(manifest_path)
    canonical = canonicalize(manifest, str(manifest_path))

    revision = manifest.get("revision", 0)
    if type(revision) is not int or revision != read_revision():
        raise ManifestError("manifest 的 revision 与 hertc 源码不一致")
    if canonical["version"] != cargo_version:
        raise ManifestError(
            f"manifest 版本 {canonical['version']} 与根 Cargo.toml 的 {cargo_version} 不一致"
        )
    if args.tag is not None:
        tag_version = normalize_version(args.tag)
        if tag_version != cargo_version:
            raise ManifestError(
                f"tag {args.tag} 与根 Cargo.toml 的版本 {cargo_version} 不一致"
            )

    assets = canonical["assets"]
    if args.distribution:
        if set(assets) != set(PLATFORM_ASSETS):
            raise ManifestError("发布需要 Linux x86_64、Linux ARM64 和 Windows x64 三个平台安装文件")
        if any(Path(args.distribution).glob("hertc-macos-*")):
            raise ManifestError("发行目录中仍有已停止维护的 macOS 安装文件")
        for platform, name in PLATFORM_ASSETS.items():
            path = Path(args.distribution) / name
            entry = assets[platform]
            if not path.is_file() or sha256_file(path) != entry["sha256"]:
                raise ManifestError(f"{name} 缺失或 SHA-256 与 manifest 不一致")
            if not entry["url"].endswith(f"/distribution/{name}"):
                raise ManifestError(f"{name} URL 必须指向仓库里的 distribution 目录")
    if assets:
        entry = canonical["releases"].get(cargo_version)
        if not isinstance(entry, dict):
            raise ManifestError(f"releases 缺少当前版本 {cargo_version} 的条目")
        if entry.get("assets") != assets:
            raise ManifestError(
                f"releases.{cargo_version}.assets 必须与顶层 assets 一致"
            )
        if type(entry.get("revision", 0)) is not int or entry.get("revision", 0) != revision:
            raise ManifestError("当前版本的 revision 与顶层不一致")
        if not str(canonical["notes"]).strip():
            raise ManifestError(f"{cargo_version} 的 notes 为空")

    print(f"manifest 校验通过：version {cargo_version}"
          + (f"，tag {args.tag}" if args.tag else ""))
    return 0


def command_notes(args: argparse.Namespace) -> int:
    manifest = load_manifest(Path(args.manifest))
    notes = manifest.get("notes")
    if not isinstance(notes, str):
        raise ManifestError("manifest 的 notes 必须是字符串")
    sys.stdout.write(notes if notes.endswith("\n") else notes + "\n")
    return 0


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description="生成与校验 distribution/latest.json")
    subparsers = parser.add_subparsers(dest="command", required=True)

    update = subparsers.add_parser("update", help="按当前版本与资产生成 manifest 条目")
    update.add_argument("--asset", action="append", default=[], metavar="平台=文件",
                        help=f"可重复；平台取 {', '.join(sorted(PLATFORM_ASSETS))}")
    update.add_argument("--assets-base", default=None,
                        help="发布资产基址，默认取 HERDC_RELEASES_URL")
    update.add_argument("--notes-file", default=None, help="release notes 正文文件")
    update.add_argument("--announcement", default=str(ANNOUNCEMENT_PATH),
                        help=f"公告源文件，默认 {ANNOUNCEMENT_PATH.relative_to(ROOT)}")
    update.add_argument("--keep-announcement", action="store_true",
                        help="保留公告源文件，不写回 null")
    update.add_argument("--manifest", default=str(MANIFEST_PATH))
    update.set_defaults(handler=command_update)

    check = subparsers.add_parser("check", help="校验 manifest 与版本、tag 一致")
    check.add_argument("--tag", default=None, help="发布 tag，形如 v0.1.0")
    check.add_argument("--distribution", help="核对发布目录的全部平台文件与 SHA-256")
    check.add_argument("--manifest", default=str(MANIFEST_PATH))
    check.set_defaults(handler=command_check)

    notes = subparsers.add_parser("notes", help="输出当前版本的 notes，供 Release 正文使用")
    notes.add_argument("--manifest", default=str(MANIFEST_PATH))
    notes.set_defaults(handler=command_notes)
    return parser


def main(argv: list[str]) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    try:
        return args.handler(args)
    except ManifestError as error:
        print(f"release-manifest: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
