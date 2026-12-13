//! 用固定屏幕文本驱动每份 manifest 的一条 idle/working/blocked 规则。
//!
//! 输出所有未按预期命中的 manifest；全部命中时以 `failures=0` 结束。

use hertc_agent::{
    AgentState, DetectionInput, detect_agent_with_osc, explain_with_input, manifest_summaries,
};

struct Fixture {
    id: &'static str,
    screen: &'static str,
    osc_title: &'static str,
    osc_progress: &'static str,
    expected: AgentState,
}

const FIXTURES: &[Fixture] = &[
    Fixture {
        id: "amp",
        screen: "esc to cancel",
        osc_title: "",
        osc_progress: "",
        expected: AgentState::Working,
    },
    Fixture {
        id: "agy",
        screen: "requesting permission for:\ndo you want to proceed?",
        osc_title: "",
        osc_progress: "",
        expected: AgentState::Blocked,
    },
    Fixture {
        id: "claude",
        screen: "run a dynamic workflow?\nesc to cancel",
        osc_title: "",
        osc_progress: "",
        expected: AgentState::Blocked,
    },
    Fixture {
        id: "cline",
        screen: "let cline use this tool",
        osc_title: "",
        osc_progress: "",
        expected: AgentState::Blocked,
    },
    Fixture {
        id: "codex",
        screen: "",
        osc_title: "Action Required",
        osc_progress: "",
        expected: AgentState::Blocked,
    },
    Fixture {
        id: "cursor",
        screen: "(y) (enter)",
        osc_title: "",
        osc_progress: "",
        expected: AgentState::Blocked,
    },
    Fixture {
        id: "devin",
        screen: "do you trust the authors of this directory?\nwith untrusted content.\nyes, trust ",
        osc_title: "",
        osc_progress: "",
        expected: AgentState::Blocked,
    },
    Fixture {
        id: "droid",
        screen: "esc to stop",
        osc_title: "",
        osc_progress: "",
        expected: AgentState::Working,
    },
    Fixture {
        id: "gemini",
        screen: "esc to cancel",
        osc_title: "",
        osc_progress: "",
        expected: AgentState::Working,
    },
    Fixture {
        id: "copilot",
        screen: "esc to cancel",
        osc_title: "",
        osc_progress: "",
        expected: AgentState::Working,
    },
    Fixture {
        id: "grok",
        screen: "yes, proceed\nno, reject\n←/→:scope",
        osc_title: "",
        osc_progress: "",
        expected: AgentState::Blocked,
    },
    Fixture {
        id: "hermes",
        screen: "ctrl+c cancel",
        osc_title: "",
        osc_progress: "",
        expected: AgentState::Working,
    },
    Fixture {
        id: "kilo",
        screen: "esc interrupt",
        osc_title: "",
        osc_progress: "",
        expected: AgentState::Working,
    },
    Fixture {
        id: "kimi",
        screen: "🌕",
        osc_title: "",
        osc_progress: "",
        expected: AgentState::Working,
    },
    Fixture {
        id: "kiro",
        screen: "kiro is working\ntype to steer\nctrl+s to queue",
        osc_title: "",
        osc_progress: "",
        expected: AgentState::Working,
    },
    Fixture {
        id: "letta",
        screen: "Run this command?\nEnter to select · Esc to cancel",
        osc_title: "",
        osc_progress: "",
        expected: AgentState::Blocked,
    },
    Fixture {
        id: "maki",
        screen: "permission required\ny allow\nn deny",
        osc_title: "",
        osc_progress: "",
        expected: AgentState::Blocked,
    },
    Fixture {
        id: "muse",
        screen: "esc to interrupt",
        osc_title: "",
        osc_progress: "",
        expected: AgentState::Working,
    },
    Fixture {
        id: "opencode",
        screen: "esc to interrupt",
        osc_title: "",
        osc_progress: "",
        expected: AgentState::Working,
    },
    Fixture {
        id: "pi",
        screen: "Working...",
        osc_title: "",
        osc_progress: "",
        expected: AgentState::Working,
    },
    Fixture {
        id: "qodercli",
        screen: "(esc to cancel,",
        osc_title: "",
        osc_progress: "",
        expected: AgentState::Working,
    },
    Fixture {
        id: "qwen",
        screen: "> type your message",
        osc_title: "",
        osc_progress: "",
        expected: AgentState::Idle,
    },
];

fn main() {
    let mut failures = 0;

    for summary in manifest_summaries() {
        let Some(fixture) = FIXTURES.iter().find(|fixture| fixture.id == summary.id) else {
            println!("FAIL {}: missing fixture", summary.id);
            failures += 1;
            continue;
        };
        let detection = detect_agent_with_osc(
            Some(summary.agent),
            fixture.screen,
            fixture.osc_title,
            fixture.osc_progress,
        );
        if detection.state != fixture.expected {
            let explain = explain_with_input(
                summary.agent,
                DetectionInput {
                    screen: fixture.screen,
                    osc_title: fixture.osc_title,
                    osc_progress: fixture.osc_progress,
                },
            );
            println!(
                "FAIL {}: expected {:?} got {:?} | {}",
                summary.id,
                fixture.expected,
                detection.state,
                hertc_agent::explain_text(&explain)
            );
            failures += 1;
        }
    }

    println!("failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
}
