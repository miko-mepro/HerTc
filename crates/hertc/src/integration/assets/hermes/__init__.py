"""Hermes plugin installed by Herdr to report resumable session identity and lifecycle state."""

# HERDR_INTEGRATION_ID=hermes
# HERDR_INTEGRATION_VERSION=1

from __future__ import annotations

import base64
import hashlib
import os
import re
import sys
import time

_AGENT = "hermes"
_INTERACTIVE_PLATFORMS = {"cli", "tui", "desktop", "acp"}
_SESSION_ID_RE = re.compile(r"^[A-Za-z0-9._/-]{1,256}$")


def _token() -> str | None:
    token = os.environ.get("OSC7577_TOKEN")
    return token if token else None


def _valid_session_id(value: object) -> bool:
    return isinstance(value, str) and _SESSION_ID_RE.fullmatch(value) is not None


def _b64(value: str) -> str:
    return base64.b64encode(value.encode("utf-8")).decode("ascii")


def _write_osc(sequence: str) -> None:
    try:
        with open("/dev/tty", "w", encoding="utf-8") as tty:
            tty.write(sequence)
            tty.flush()
            return
    except OSError:
        pass
    try:
        sys.stdout.write(sequence)
        sys.stdout.flush()
    except Exception:
        pass


def _emit_resume(session_id: str) -> None:
    token = _token()
    if token is None or not _valid_session_id(session_id):
        return
    try:
        cwd = os.getcwd()
    except OSError:
        return
    if not cwd.startswith("/"):
        return
    argv = ",".join(_b64(part) for part in (_AGENT, "--resume", session_id))
    body = f"pid={os.getpid()}:time={int(time.time())}:argv={argv}:cwd={_b64(cwd)}"
    mac = hashlib.sha256(f"{body}:{token}".encode("utf-8")).hexdigest()
    _write_osc(f"\x1b]7577;{body}:mac={mac}\x1b\\")


def _emit_state(state: str) -> None:
    if _token() is None:
        return
    _write_osc(f"\x1b]7501;state={state}\x1b\\")


def _is_interactive(kwargs: dict[str, object]) -> bool:
    platform = kwargs.get("platform")
    return platform is None or platform in _INTERACTIVE_PLATFORMS


def _report_session(**kwargs: object) -> None:
    if kwargs.get("platform") not in _INTERACTIVE_PLATFORMS:
        return
    session_id = kwargs.get("session_id")
    if isinstance(session_id, str) and _valid_session_id(session_id):
        _emit_resume(session_id)


def _session_started(**kwargs: object) -> None:
    _report_session(**kwargs)
    if _is_interactive(kwargs):
        _emit_state("idle")


def _session_reset(**kwargs: object) -> None:
    _report_session(**kwargs)
    if _is_interactive(kwargs):
        _emit_state("idle")


def _pre_llm_call(**kwargs: object) -> None:
    if kwargs.get("platform") == "cli":
        _report_session(**kwargs)
    if _is_interactive(kwargs):
        _emit_state("working")


def _mark_working(**kwargs: object) -> None:
    if _is_interactive(kwargs):
        _emit_state("working")


def _mark_blocked(**kwargs: object) -> None:
    if _is_interactive(kwargs):
        _emit_state("blocked")


def _mark_idle(**kwargs: object) -> None:
    if _is_interactive(kwargs):
        _emit_state("idle")


def _try_register_hook(ctx, name: str, handler) -> None:
    try:
        ctx.register_hook(name, handler)
    except Exception:
        pass


def register(ctx) -> None:
    ctx.register_hook("on_session_start", _session_started)
    ctx.register_hook("on_session_reset", _session_reset)
    ctx.register_hook("pre_llm_call", _pre_llm_call)
    _try_register_hook(ctx, "pre_tool_call", _mark_working)
    _try_register_hook(ctx, "post_tool_call", _mark_working)
    _try_register_hook(ctx, "on_approval_request", _mark_blocked)
    _try_register_hook(ctx, "on_permission_request", _mark_blocked)
    _try_register_hook(ctx, "post_llm_call", _mark_idle)
    _try_register_hook(ctx, "on_turn_end", _mark_idle)
    _try_register_hook(ctx, "on_agent_end", _mark_idle)
