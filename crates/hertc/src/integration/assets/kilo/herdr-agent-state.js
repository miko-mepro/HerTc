// HERDR_INTEGRATION_ID=kilo
// HERDR_INTEGRATION_VERSION=1
// 本文件由 integration 安装并整体覆盖；自定义插件放在同目录其它文件。
// 职责：在 OSC7577_TOKEN 存在时，把本会话写成 core 的恢复指令，并上报状态。
// 前置条件：运行在 kilo 进程内，标准输出就是 pane 的终端。

import { Buffer } from "node:buffer";
import { createHash } from "node:crypto";

const TOKEN = process.env.OSC7577_TOKEN;
const AGENT = "kilo";
const SESSION_ID = /^[A-Za-z0-9._/-]{1,256}$/;

const childSessions = new Map();
const CHILD_EVENT_STATES = new Map([
  ["permission.asked", "blocked"],
  ["question.asked", "blocked"],
  ["permission.replied", "working"],
  ["question.replied", "working"],
  ["question.rejected", "working"],
]);

const SESSION_STATE_BY_STATUS = new Map([
  ["idle", "idle"],
  ["active", "working"],
  ["busy", "working"],
  ["pending", "working"],
  ["retry", "working"],
  ["running", "working"],
  ["streaming", "working"],
  ["working", "working"],
]);

function validSessionId(value) {
  return typeof value === "string" && SESSION_ID.test(value);
}

function b64(value) {
  return Buffer.from(value, "utf8").toString("base64");
}

function emitResume(sessionID) {
  if (!TOKEN || !validSessionId(sessionID)) {
    return;
  }
  const cwd = process.cwd();
  if (!cwd.startsWith("/")) {
    return;
  }
  const time = Math.floor(Date.now() / 1000);
  const argv = [b64(AGENT), b64("--session"), b64(sessionID)].join(",");
  const body = `pid=${process.pid}:time=${time}:argv=${argv}:cwd=${b64(cwd)}`;
  const mac = createHash("sha256").update(`${body}:${TOKEN}`).digest("hex");
  process.stdout.write(`\x1b]7577;${body}:mac=${mac}\x1b\\`);
}

function emitState(state) {
  if (!TOKEN) {
    return;
  }
  process.stdout.write(`\x1b]7501;state=${state}\x1b\\`);
}

function sessionIDFromProperties(properties) {
  return validSessionId(properties?.sessionID) ? properties.sessionID : undefined;
}

function stateFromSessionStatus(status) {
  const kind = typeof status === "string" ? status : status?.type;
  return typeof kind === "string"
    ? SESSION_STATE_BY_STATUS.get(kind.toLowerCase())
    : undefined;
}

export const HerdrAgentStatePlugin = async () => {
  if (!TOKEN) {
    return {};
  }

  let reportedRootSessionID;

  return {
    "chat.message": async ({ sessionID }) => {
      if (!validSessionId(sessionID) || childSessions.has(sessionID)) {
        return;
      }
      reportedRootSessionID = sessionID;
      emitResume(sessionID);
      emitState("working");
    },
    event: async ({ event }) => {
      const type = event?.type;
      const properties = event?.properties ?? {};
      const sessionID = sessionIDFromProperties(properties);

      const info = properties.info;
      if (validSessionId(info?.id) && validSessionId(info?.parentID)) {
        childSessions.set(info.id, info.parentID);
      }
      if (sessionID && childSessions.has(sessionID)) {
        const state = CHILD_EVENT_STATES.get(type);
        if (state) {
          emitState(state);
        }
        return;
      }

      switch (type) {
        case "session.created":
          if (sessionID) {
            reportedRootSessionID = sessionID;
            emitResume(sessionID);
          }
          break;
        case "session.updated":
          if (sessionID && sessionID !== reportedRootSessionID) {
            reportedRootSessionID = sessionID;
            emitResume(sessionID);
          }
          break;
        case "session.status": {
          const state = stateFromSessionStatus(properties.status);
          if (state) {
            emitState(state);
          } else if (sessionID) {
            emitResume(sessionID);
          }
          break;
        }
        case "tool.execute.before":
        case "tool.execute.after":
        case "permission.replied":
        case "question.replied":
        case "question.rejected":
        case "session.compacted":
          emitState("working");
          break;
        case "permission.asked":
        case "question.asked":
        case "session.error":
          emitState("blocked");
          break;
        case "session.idle":
          emitState("idle");
          break;
        case "session.deleted":
          break;
        default:
          break;
      }
    },
  };
};
