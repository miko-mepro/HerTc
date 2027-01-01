// HERDR_INTEGRATION_ID=pi
// HERDR_INTEGRATION_VERSION=3
// 本文件由 integration 安装并整体覆盖；自定义扩展放在同目录其它文件。
// 职责：在 OSC7577_TOKEN 存在时，把本会话写成 core 的恢复指令，并上报状态与上下文用量。
// 前置条件：运行在 pi 的进程内，标准输出就是 pane 的终端。
// @ts-nocheck

import { Buffer } from "node:buffer";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { isAbsolute } from "node:path";

const TOKEN = process.env.OSC7577_TOKEN;
const AGENT = "pi";
const SESSION_ID = /^[A-Za-z0-9._/-]{1,256}$/;

type AgentState = "working" | "blocked" | "idle";

function validSessionId(value: unknown): value is string {
  return typeof value === "string" && SESSION_ID.test(value);
}

function b64(value: string): string {
  return Buffer.from(value, "utf8").toString("base64");
}

function emitResume(sessionId: string): void {
  if (!TOKEN || !validSessionId(sessionId)) {
    return;
  }
  const cwd = process.cwd();
  if (!isAbsolute(cwd)) {
    return;
  }
  const time = Math.floor(Date.now() / 1000);
  const argv = [b64(AGENT), b64("--session"), b64(sessionId)].join(",");
  const body = `pid=${process.pid}:time=${time}:argv=${argv}:cwd=${b64(cwd)}`;
  const mac = createHash("sha256").update(`${body}:${TOKEN}`).digest("hex");
  process.stdout.write(`\x1b]7577;${body}:mac=${mac}\x1b\\`);
}

function emitState(state: AgentState): void {
  if (!TOKEN) {
    return;
  }
  process.stdout.write(`\x1b]7501;state=${state}:app=${AGENT}\x1b\\`);
}

const CONTEXT_LABEL = "context";

// 经 core CLI 写本终端的 `context` 标签；空值即删键。
// 失败时把原因写到 stderr，不写半个值。
function writeContext(value: string): void {
  const terminal = process.env.HC_TERMINAL_ID;
  if (!terminal) {
    process.stderr.write(
      "herdr pi integration: missing HC_TERMINAL_ID; context not reported\n",
    );
    return;
  }
  const result = spawnSync("hc", ["label", terminal, `${CONTEXT_LABEL}=${value}`], {
    encoding: "utf8",
    stdio: ["ignore", "ignore", "pipe"],
    timeout: 5000,
  });
  if (result.error) {
    process.stderr.write(
      `herdr pi integration: cannot run hc label: ${result.error.message}\n`,
    );
    return;
  }
  if (result.status !== 0) {
    const reason = (result.stderr || "").trim();
    const detail = reason ? `: ${reason}` : "";
    process.stderr.write(
      `herdr pi integration: hc label failed (exit ${result.status})${detail}\n`,
    );
  }
}

// 每轮结束时按上下文百分比写一次；取不到百分比时不写，保留上一次的值。
function reportContext(ctx: any): void {
  let usage: any;
  try {
    usage = ctx?.getContextUsage?.();
  } catch {
    return;
  }
  const percent = usage?.percent;
  if (typeof percent !== "number" || !Number.isFinite(percent)) {
    return;
  }
  writeContext(`${Math.round(percent)}%`);
}

function sessionIdOf(ctx: any): string | undefined {
  try {
    const id = ctx?.sessionManager?.getSessionId?.();
    return validSessionId(id) ? id : undefined;
  } catch {
    return undefined;
  }
}

export default function (pi: any) {
  if (!TOKEN) {
    return;
  }

  let rootSession = false;
  let agentActive = false;
  let blockedCount = 0;

  function publish(): void {
    emitState(blockedCount > 0 ? "blocked" : agentActive ? "working" : "idle");
  }

  pi.events.on("herdr:blocked", (data: any) => {
    if (!rootSession) {
      return;
    }
    if (!data?.active) {
      blockedCount = Math.max(0, blockedCount - 1);
    } else {
      blockedCount += 1;
    }
    publish();
  });

  pi.on("session_start", async (_event: any, ctx: any) => {
    if (ctx?.mode !== "tui") {
      return;
    }
    rootSession = true;
    const id = sessionIdOf(ctx);
    if (id) {
      emitResume(id);
    }
    agentActive = ctx?.isIdle?.() === false;
    publish();
  });

  pi.on("agent_start", (_event: any, ctx: any) => {
    if (!rootSession) {
      return;
    }
    const id = sessionIdOf(ctx);
    if (id) {
      emitResume(id);
    }
    agentActive = true;
    publish();
  });

  pi.on("agent_settled", (_event: any, ctx: any) => {
    if (!rootSession || ctx?.isIdle?.() !== true) {
      return;
    }
    agentActive = false;
    publish();
    reportContext(ctx);
  });

  pi.on("session_shutdown", () => {
    if (!rootSession) {
      return;
    }
    writeContext("");
  });
}
