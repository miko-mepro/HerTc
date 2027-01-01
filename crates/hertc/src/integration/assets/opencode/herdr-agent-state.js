// HERDR_INTEGRATION_ID=opencode
// HERDR_INTEGRATION_VERSION=3
// 本文件由 integration 安装并整体覆盖；自定义插件放在同目录其它文件。
// 职责：在 OSC7577_TOKEN 存在时，把本会话写成 core 的恢复指令，并上报状态与上下文用量。
// 前置条件：运行在 opencode 进程内，标准输出就是 pane 的终端。

import { Buffer } from "node:buffer";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { isAbsolute } from "node:path";

const TOKEN = process.env.OSC7577_TOKEN;
const AGENT = "opencode";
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
  if (!isAbsolute(cwd)) {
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
  process.stdout.write(`\x1b]7501;state=${state}:app=${AGENT}\x1b\\`);
}

const CONTEXT_LABEL = "context";
const contextLimits = new Map();

// 经 core CLI 写本终端的 `context` 标签；空值即删键。
// 失败时把原因写到 stderr，不写半个值。
function writeContext(value) {
  const terminal = process.env.HC_TERMINAL_ID;
  if (!terminal) {
    process.stderr.write(
      "herdr opencode integration: missing HC_TERMINAL_ID; context not reported\n",
    );
    return false;
  }
  const result = spawnSync("hc", ["label", terminal, `${CONTEXT_LABEL}=${value}`], {
    encoding: "utf8",
    stdio: ["ignore", "ignore", "pipe"],
    timeout: 5000,
  });
  if (result.error) {
    process.stderr.write(
      `herdr opencode integration: cannot run hc label: ${result.error.message}\n`,
    );
    return false;
  }
  if (result.status !== 0) {
    const reason = (result.stderr || "").trim();
    const detail = reason ? `: ${reason}` : "";
    process.stderr.write(
      `herdr opencode integration: hc label failed (exit ${result.status})${detail}\n`,
    );
    return false;
  }
  return true;
}

// 42k / 200k 这类紧凑写法；1000 以下原样输出。
function formatTokens(count) {
  if (count < 1000) {
    return String(count);
  }
  const value = count / 1000;
  const rounded = value >= 100 ? Math.round(value) : Math.round(value * 10) / 10;
  return `${rounded}k`;
}

// 上下文已用量：未命中缓存的输入加缓存读合计。
function contextUsed(tokens) {
  const input = tokens?.input;
  const cacheRead = tokens?.cache?.read;
  if (typeof input !== "number" || !Number.isFinite(input) || input < 0) {
    return undefined;
  }
  if (typeof cacheRead !== "number" || !Number.isFinite(cacheRead) || cacheRead < 0) {
    return undefined;
  }
  return input + cacheRead;
}

// 该会话模型的窗口上限；取不到就不写，不猜。
async function contextWindowFor(client, directory, providerID, modelID) {
  if (typeof providerID !== "string" || typeof modelID !== "string") {
    return undefined;
  }
  const key = `${providerID}/${modelID}`;
  if (contextLimits.has(key)) {
    return contextLimits.get(key);
  }
  let limit;
  try {
    const result = await client?.config?.providers?.(
      directory ? { query: { directory } } : undefined,
    );
    const providers = result?.data?.providers;
    const provider = Array.isArray(providers)
      ? providers.find((entry) => entry?.id === providerID)
      : undefined;
    const context = provider?.models?.[modelID]?.limit?.context;
    if (typeof context === "number" && Number.isFinite(context) && context > 0) {
      limit = context;
    }
  } catch (error) {
    process.stderr.write(
      `herdr opencode integration: provider lookup failed: ${error?.message ?? String(error)}\n`,
    );
    return undefined;
  }
  contextLimits.set(key, limit);
  return limit;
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

export const HerdrAgentStatePlugin = async ({ client, directory } = {}) => {
  if (!TOKEN) {
    return {};
  }

  let reportedRootSessionID;
  let lastContext;

  return {
    dispose: async () => {
      if (writeContext("")) {
        lastContext = "";
      }
    },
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
        case "message.updated": {
          const message = properties.info;
          if (message?.role !== "assistant") {
            break;
          }
          const messageSessionID = validSessionId(message.sessionID)
            ? message.sessionID
            : undefined;
          if (!messageSessionID || childSessions.has(messageSessionID)) {
            break;
          }
          if (reportedRootSessionID && messageSessionID !== reportedRootSessionID) {
            break;
          }
          const used = contextUsed(message.tokens);
          if (used === undefined) {
            break;
          }
          const window = await contextWindowFor(
            client,
            directory,
            message.providerID,
            message.modelID,
          );
          if (window === undefined) {
            break;
          }
          const value = `${formatTokens(used)}/${formatTokens(window)}`;
          if (value !== lastContext && writeContext(value)) {
            lastContext = value;
          }
          break;
        }
        case "session.deleted": {
          const deletedSessionID = validSessionId(properties.info?.id)
            ? properties.info.id
            : sessionID;
          if (
            deletedSessionID &&
            (!reportedRootSessionID || deletedSessionID === reportedRootSessionID)
          ) {
            if (writeContext("")) {
              lastContext = "";
            }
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
        default:
          break;
      }
    },
  };
};

export default {
  id: "herdr.opencode",
  server: HerdrAgentStatePlugin,
  setup() {},
};
