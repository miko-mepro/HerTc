// HERDR_INTEGRATION_ID=omp
// HERDR_INTEGRATION_VERSION=1
// 本文件由 integration 安装并整体覆盖；自定义扩展放在同目录其它文件。
// 职责：在 OSC7577_TOKEN 存在时，把本会话写成 core 的恢复指令，并上报状态。
// 前置条件：运行在 omp 进程内，标准输出就是 pane 的终端。
// @ts-nocheck

import { Buffer } from "node:buffer";
import { createHash } from "node:crypto";

const TOKEN = process.env.OSC7577_TOKEN;
const AGENT = "omp";
const SESSION_ID = /^[A-Za-z0-9._/-]{1,256}$/;
const NESTED_OMP_SESSION = process.env.OMPCODE === "1";

type AgentState = "working" | "blocked" | "idle";

function validSessionId(value: unknown): value is string {
  return typeof value === "string" && SESSION_ID.test(value);
}

function b64(value: string): string {
  return Buffer.from(value, "utf8").toString("base64");
}

function emitResume(session: string): void {
  if (!TOKEN || NESTED_OMP_SESSION || !validSessionId(session)) {
    return;
  }
  const cwd = process.cwd();
  if (!cwd.startsWith("/")) {
    return;
  }
  const time = Math.floor(Date.now() / 1000);
  const argv = [b64(AGENT), b64(`--resume=${session}`)].join(",");
  const body = `pid=${process.pid}:time=${time}:argv=${argv}:cwd=${b64(cwd)}`;
  const mac = createHash("sha256").update(`${body}:${TOKEN}`).digest("hex");
  process.stdout.write(`\x1b]7577;${body}:mac=${mac}\x1b\\`);
}

function emitState(state: AgentState): void {
  if (!TOKEN || NESTED_OMP_SESSION) {
    return;
  }
  process.stdout.write(`\x1b]7501;state=${state}\x1b\\`);
}

function sessionRefOf(ctx: any): string | undefined {
  try {
    const file = ctx?.sessionManager?.getSessionFile?.();
    if (typeof file === "string" && file.startsWith("/") && validSessionId(file)) {
      return file;
    }
  } catch {
    // 忽略异常，回退到 session id。
  }
  try {
    const id = ctx?.sessionManager?.getSessionId?.();
    return validSessionId(id) ? id : undefined;
  } catch {
    return undefined;
  }
}

export default function (pi: any) {
  if (!TOKEN || NESTED_OMP_SESSION) {
    return;
  }

  let rootSession = false;
  let agentActive = false;
  let blockedCount = 0;

  function publish(): void {
    emitState(blockedCount > 0 ? "blocked" : agentActive ? "working" : "idle");
  }

  function activateRootSession(ctx: any): boolean {
    if (ctx?.hasUI !== true) {
      return false;
    }
    rootSession = true;
    const ref = sessionRefOf(ctx);
    if (ref) {
      emitResume(ref);
    }
    return true;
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

  pi.on("session_start", (_event: any, ctx: any) => {
    if (!activateRootSession(ctx)) {
      return;
    }
    agentActive = ctx?.isIdle?.() === false;
    publish();
  });

  pi.on("session_switch", (_event: any, ctx: any) => {
    if (!activateRootSession(ctx)) {
      return;
    }
    agentActive = false;
    blockedCount = 0;
    publish();
  });

  pi.on("agent_start", (_event: any, ctx: any) => {
    if (!rootSession && !activateRootSession(ctx)) {
      return;
    }
    const ref = sessionRefOf(ctx);
    if (ref) {
      emitResume(ref);
    }
    agentActive = true;
    publish();
  });

  pi.on("tool_approval_requested", (_event: any, ctx: any) => {
    if (!rootSession && !activateRootSession(ctx)) {
      return;
    }
    blockedCount += 1;
    publish();
  });

  pi.on("tool_approval_resolved", (_event: any, ctx: any) => {
    if (!rootSession && !activateRootSession(ctx)) {
      return;
    }
    blockedCount = Math.max(0, blockedCount - 1);
    publish();
  });

  pi.on("tool_execution_start", (event: any, ctx: any) => {
    if (event?.toolName !== "ask") {
      return;
    }
    if (!rootSession && !activateRootSession(ctx)) {
      return;
    }
    blockedCount += 1;
    publish();
  });

  pi.on("tool_execution_end", (event: any, ctx: any) => {
    if (event?.toolName !== "ask") {
      return;
    }
    if (!rootSession && !activateRootSession(ctx)) {
      return;
    }
    blockedCount = Math.max(0, blockedCount - 1);
    publish();
  });

  pi.on("agent_end", (event: any) => {
    if (!rootSession || !agentActive || event?.willContinue === true) {
      return;
    }
    agentActive = false;
    publish();
  });

  pi.on("session_shutdown", () => {
    if (!rootSession) {
      return;
    }
    agentActive = false;
    blockedCount = 0;
  });
}
