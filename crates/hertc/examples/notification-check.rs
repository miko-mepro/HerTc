//! 验证通知层：迁移判定与文案、完成证据、队列、抑制、通知目标与清理。
//!
//! 所有时刻都由本程序注入，模块不读系统时钟。

use std::time::{Duration, Instant};

use hertc::config::{AgentSound, Sound, Toast, ToastDelivery};
use hertc::endpoint::{ActivateEndpoint, ClientEndpointId, EndpointFocusTarget};
use hertc::notification::{Card, Context, Effect, Focus, Kind, Observation, PaneState, Policy};
use hertc_agent::{Agent, AgentState};

fn check(failures: &mut u32, what: &str, ok: bool) {
    println!("{} {what}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *failures += 1;
    }
}

fn toast(delivery: ToastDelivery, delay_seconds: u64) -> Toast {
    Toast {
        delivery,
        delay_seconds,
        ..Toast::default()
    }
}

fn silent() -> Sound {
    Sound {
        enabled: false,
        ..Sound::default()
    }
}

fn context(space_index: usize, tab_label: Option<&str>) -> Context {
    Context {
        space_label: "core".to_string(),
        space_index,
        tab_label: tab_label.map(str::to_string),
    }
}

fn target(pane: &str) -> ActivateEndpoint {
    ActivateEndpoint {
        id: ClientEndpointId::Local,
        target: Some(EndpointFocusTarget::Pane {
            space: "space".to_owned(),
            tab: "tab".to_owned(),
            pane: pane.to_owned(),
            terminal: pane.to_owned(),
            created_ms: Some(1),
        }),
    }
}

fn pane(card: &Card) -> Option<&str> {
    card.target.target.as_ref().map(EndpointFocusTarget::id)
}

fn focus_target(policy: &mut Policy, now: Instant) -> Option<String> {
    let id = policy.visible()?.id;
    let request = policy.focus_target(id, now)?;
    request.target.map(|target| target.id().to_owned())
}

fn observation(
    pane: &str,
    agent: Option<Agent>,
    previous: AgentState,
    current: AgentState,
    target_active: bool,
    focus: Focus,
    now: Instant,
    space_index: usize,
) -> Observation {
    Observation {
        target: target(pane),
        context: context(space_index, Some("dev")),
        agent,
        previous,
        current,
        target_active,
        focus,
        now,
    }
}

fn idle(_: &ActivateEndpoint) -> Option<PaneState> {
    Some(PaneState {
        state: AgentState::Idle,
        seen: false,
    })
}

fn working(_: &ActivateEndpoint) -> Option<PaneState> {
    Some(PaneState {
        state: AgentState::Working,
        seen: false,
    })
}

fn needs(
    policy: &mut Policy,
    pane: &str,
    agent: Agent,
    space_index: usize,
    now: Instant,
) -> Vec<Effect> {
    policy.observe(observation(
        pane,
        Some(agent),
        AgentState::Working,
        AgentState::Blocked,
        false,
        Focus::Focused,
        now,
        space_index,
    ))
}

fn needs_effects(
    delivery: ToastDelivery,
    target_active: bool,
    focus: Focus,
    now: Instant,
) -> Vec<Effect> {
    let mut policy = Policy::new(&toast(delivery, 0), &Sound::default());
    policy.observe(observation(
        "p",
        Some(Agent::Claude),
        AgentState::Working,
        AgentState::Blocked,
        target_active,
        focus,
        now,
        1,
    ))
}

fn finished_effects(
    delivery: ToastDelivery,
    target_active: bool,
    focus: Focus,
    now: Instant,
) -> Vec<Effect> {
    let mut policy = Policy::new(&toast(delivery, 0), &Sound::default());
    policy.observe(observation(
        "p",
        Some(Agent::Claude),
        AgentState::Working,
        AgentState::Idle,
        target_active,
        focus,
        now,
        1,
    ));
    policy.tick(&idle, &|_| None, now)
}

fn main() {
    let mut failures = 0;
    let base = Instant::now();

    // 2.2 迁移判定与文案
    {
        let mut policy = Policy::new(&toast(ToastDelivery::Herdr, 0), &silent());
        let effects = policy.observe(observation(
            "p1",
            Some(Agent::Claude),
            AgentState::Working,
            AgentState::Blocked,
            false,
            Focus::Focused,
            base,
            2,
        ));
        check(
            &mut failures,
            "2.2 Blocked 产生 needs attention",
            policy.visible()
                == Some(&Card {
                    id: 1,
                    kind: Kind::NeedsAttention,
                    title: "claude needs attention".to_string(),
                    body: Some("core · 2 · dev".to_string()),
                    target: target("p1"),
                }),
        );
        check(
            &mut failures,
            "2.2 卡片出现时发出 Repaint",
            effects == vec![Effect::Repaint],
        );
    }

    {
        let mut policy = Policy::new(&toast(ToastDelivery::Herdr, 0), &silent());
        let effects = policy.observe(observation(
            "p2",
            Some(Agent::Codex),
            AgentState::Working,
            AgentState::Idle,
            false,
            Focus::Focused,
            base,
            3,
        ));
        check(
            &mut failures,
            "2.2 finished 等复查后才投递",
            effects.is_empty() && policy.visible().is_none(),
        );
        let effects = policy.tick(&idle, &|_| None, base);
        check(
            &mut failures,
            "2.2 Working→Idle 产生 finished",
            policy.visible()
                == Some(&Card {
                    id: 1,
                    kind: Kind::Finished,
                    title: "codex finished".to_string(),
                    body: Some("core · 3 · dev".to_string()),
                    target: target("p2"),
                }),
        );
        check(
            &mut failures,
            "2.2 finished 卡片出现时发出 Repaint",
            effects == vec![Effect::Repaint],
        );
    }

    {
        let mut item = observation(
            "p3",
            Some(Agent::Claude),
            AgentState::Working,
            AgentState::Blocked,
            false,
            Focus::Focused,
            base,
            4,
        );
        item.context.tab_label = None;
        let mut policy = Policy::new(&toast(ToastDelivery::Herdr, 0), &silent());
        policy.observe(item);
        check(
            &mut failures,
            "2.2 只有一个 tab 时正文不追加 tab 名",
            policy.visible().and_then(|card| card.body.as_deref()) == Some("core · 4"),
        );
    }

    {
        let mut policy = Policy::new(&toast(ToastDelivery::Herdr, 0), &silent());
        let effects = policy.observe(observation(
            "p4",
            None,
            AgentState::Working,
            AgentState::Blocked,
            false,
            Focus::Focused,
            base,
            5,
        ));
        check(
            &mut failures,
            "2.2 取不到 agent 标签不产生通知",
            effects.is_empty() && policy.visible().is_none(),
        );
    }

    {
        let mut policy = Policy::new(&toast(ToastDelivery::Herdr, 0), &silent());
        let effects = policy.observe(observation(
            "p5",
            Some(Agent::Claude),
            AgentState::Idle,
            AgentState::Idle,
            false,
            Focus::Focused,
            base,
            6,
        ));
        check(
            &mut failures,
            "2.2 同值重复不产生通知",
            effects.is_empty() && policy.visible().is_none(),
        );

        let effects = policy.observe(observation(
            "p6",
            Some(Agent::Claude),
            AgentState::Unknown,
            AgentState::Idle,
            false,
            Focus::Focused,
            base,
            7,
        ));
        check(
            &mut failures,
            "2.2 非 Working→Idle 不产生通知",
            effects.is_empty() && policy.visible().is_none(),
        );

        let effects = policy.observe(observation(
            "p7",
            Some(Agent::Claude),
            AgentState::Blocked,
            AgentState::Idle,
            false,
            Focus::Focused,
            base,
            8,
        ));
        check(
            &mut failures,
            "2.2 Blocked→Idle 不产生 finished",
            effects.is_empty() && policy.visible().is_none(),
        );
    }

    // 2.3 完成证据
    {
        let mut policy = Policy::new(&toast(ToastDelivery::Herdr, 0), &silent());
        policy.observe(observation(
            "p8",
            Some(Agent::Claude),
            AgentState::Working,
            AgentState::Idle,
            false,
            Focus::Focused,
            base,
            1,
        ));
        let effects = policy.tick(&idle, &|_| None, base);
        check(
            &mut failures,
            "2.3 延迟为零时复查通过后立即放行",
            effects == vec![Effect::Repaint]
                && policy
                    .visible()
                    .is_some_and(|card| card.kind == Kind::Finished),
        );
    }

    {
        let mut policy = Policy::new(&toast(ToastDelivery::Herdr, 0), &silent());
        policy.observe(observation(
            "p9",
            Some(Agent::Claude),
            AgentState::Working,
            AgentState::Idle,
            false,
            Focus::Focused,
            base,
            1,
        ));
        let first = policy.tick(&working, &|_| None, base);
        check(
            &mut failures,
            "2.3 复查查到 Working 时推后 50ms",
            first.is_empty()
                && policy.visible().is_none()
                && policy.next_deadline() == Some(base + Duration::from_millis(50)),
        );
        let second = policy.tick(&working, &|_| None, base + Duration::from_millis(50));
        check(
            &mut failures,
            "2.3 继续 Working 时再推后 50ms",
            second.is_empty() && policy.next_deadline() == Some(base + Duration::from_millis(100)),
        );
        let dropped = policy.tick(&working, &|_| None, base + Duration::from_secs(1));
        check(
            &mut failures,
            "2.3 完成又开工的 finished 在 1s 后丢弃",
            dropped.is_empty() && policy.visible().is_none() && policy.next_deadline().is_none(),
        );
    }

    {
        let mut policy = Policy::new(&toast(ToastDelivery::Herdr, 0), &silent());
        policy.observe(observation(
            "p10",
            Some(Agent::Claude),
            AgentState::Working,
            AgentState::Idle,
            false,
            Focus::Focused,
            base,
            1,
        ));
        let dropped = policy.tick(&working, &|_| None, base + Duration::from_secs(1));
        check(
            &mut failures,
            "2.3 1s 后不再等待完成证据",
            dropped.is_empty() && policy.visible().is_none() && policy.next_deadline().is_none(),
        );
    }

    {
        let mut policy = Policy::new(&toast(ToastDelivery::Herdr, 0), &silent());
        policy.observe(observation(
            "p11",
            Some(Agent::Claude),
            AgentState::Working,
            AgentState::Blocked,
            false,
            Focus::Focused,
            base,
            1,
        ));
        let effects = policy.tick(&working, &|_| None, base);
        check(
            &mut failures,
            "2.3 needs attention 不做状态复查",
            effects.is_empty()
                && policy
                    .visible()
                    .is_some_and(|card| card.kind == Kind::NeedsAttention),
        );
    }

    {
        let mut policy = Policy::new(&toast(ToastDelivery::Herdr, 1), &silent());
        let effects = policy.observe(observation(
            "p12",
            Some(Agent::Claude),
            AgentState::Working,
            AgentState::Blocked,
            false,
            Focus::Focused,
            base,
            1,
        ));
        check(
            &mut failures,
            "2.3 needs attention 按 delay_seconds 延迟",
            effects.is_empty()
                && policy.visible().is_none()
                && policy.next_deadline() == Some(base + Duration::from_secs(1)),
        );
        let effects = policy.tick(&idle, &|_| None, base + Duration::from_secs(1));
        check(
            &mut failures,
            "2.3 needs attention 延迟到期后投递",
            effects == vec![Effect::Repaint]
                && policy
                    .visible()
                    .is_some_and(|card| card.kind == Kind::NeedsAttention),
        );
    }

    {
        let seen = |_: &ActivateEndpoint| {
            Some(PaneState {
                state: AgentState::Idle,
                seen: true,
            })
        };
        let mut policy = Policy::new(&toast(ToastDelivery::Herdr, 0), &silent());
        policy.observe(observation(
            "p13",
            Some(Agent::Claude),
            AgentState::Working,
            AgentState::Idle,
            false,
            Focus::Focused,
            base,
            1,
        ));
        let effects = policy.tick(&seen, &|_| None, base);
        check(
            &mut failures,
            "2.3 已查看的空闲不算完成证据",
            effects.is_empty() && policy.visible().is_none(),
        );
    }

    // 2.4 队列与生命周期
    {
        let mut policy = Policy::new(&toast(ToastDelivery::Herdr, 0), &silent());
        let first = needs(&mut policy, "q1", Agent::Claude, 1, base);
        check(
            &mut failures,
            "2.4 第一条通知立即成为可见卡片",
            first == vec![Effect::Repaint]
                && policy.visible().and_then(pane) == Some("q1")
                && policy.next_deadline() == Some(base + Duration::from_secs(8)),
        );
        let second = needs(&mut policy, "q2", Agent::Claude, 2, base);
        let third = needs(&mut policy, "q3", Agent::Claude, 3, base);
        check(
            &mut failures,
            "2.4 后续通知排队且不重绘",
            second.is_empty()
                && third.is_empty()
                && policy.visible().and_then(pane) == Some("q1")
                && policy.next_deadline() == Some(base + Duration::from_secs(8)),
        );
        let effects = policy.tick(&idle, &|_| None, base + Duration::from_secs(8));
        check(
            &mut failures,
            "2.4 8s 后 needs attention 让位给下一条",
            effects == vec![Effect::Repaint]
                && policy.visible().and_then(pane) == Some("q2")
                && policy.next_deadline() == Some(base + Duration::from_secs(16)),
        );
        let effects = policy.tick(&idle, &|_| None, base + Duration::from_secs(16));
        check(
            &mut failures,
            "2.4 队列按到达顺序逐条上位",
            effects == vec![Effect::Repaint]
                && policy.visible().and_then(pane) == Some("q3")
                && policy.next_deadline() == Some(base + Duration::from_secs(24)),
        );
        let effects = policy.tick(&idle, &|_| None, base + Duration::from_secs(24));
        check(
            &mut failures,
            "2.4 队列空后卡片关闭",
            effects == vec![Effect::Repaint]
                && policy.visible().is_none()
                && policy.next_deadline().is_none(),
        );
    }

    {
        let mut policy = Policy::new(&toast(ToastDelivery::Herdr, 0), &silent());
        policy.observe(observation(
            "q4",
            Some(Agent::Claude),
            AgentState::Working,
            AgentState::Idle,
            false,
            Focus::Focused,
            base,
            1,
        ));
        let effects = policy.tick(&idle, &|_| None, base);
        check(
            &mut failures,
            "2.4 finished 卡片显示 5s",
            effects == vec![Effect::Repaint]
                && policy.next_deadline() == Some(base + Duration::from_secs(5)),
        );
        let effects = policy.tick(&idle, &|_| None, base + Duration::from_secs(5));
        check(
            &mut failures,
            "2.4 finished 5s 后关闭",
            effects == vec![Effect::Repaint] && policy.visible().is_none(),
        );
    }

    {
        let mut policy = Policy::new(&toast(ToastDelivery::Herdr, 0), &silent());
        for index in 0..=9 {
            needs(
                &mut policy,
                &format!("o{index}"),
                Agent::Claude,
                index,
                base,
            );
        }
        check(
            &mut failures,
            "2.4 队列溢出前第一条仍在显示",
            policy.visible().and_then(pane) == Some("o0"),
        );
        let mut order = Vec::new();
        let mut when = base + Duration::from_secs(8);
        for _ in 0..8 {
            policy.tick(&idle, &|_| None, when);
            order.push(policy.visible().and_then(pane).map(str::to_owned));
            when += Duration::from_secs(8);
        }
        let expected: Vec<Option<String>> =
            (2..=9).map(|index| Some(format!("o{index}"))).collect();
        check(
            &mut failures,
            "2.4 溢出时丢弃排队最久的一条",
            order == expected,
        );
    }

    {
        let mut policy = Policy::new(&toast(ToastDelivery::Herdr, 0), &silent());
        needs(&mut policy, "r1", Agent::Claude, 1, base);
        let effects = needs(&mut policy, "r1", Agent::Codex, 2, base);
        check(
            &mut failures,
            "2.4 同一个 pane 的新通知替换可见卡片",
            effects == vec![Effect::Repaint]
                && policy.visible().is_some_and(|card| {
                    card.title == "codex needs attention" && card.kind == Kind::NeedsAttention
                }),
        );
    }

    {
        let mut policy = Policy::new(&toast(ToastDelivery::Herdr, 0), &silent());
        needs(&mut policy, "r2", Agent::Claude, 1, base);
        needs(&mut policy, "r3", Agent::Claude, 2, base);
        needs(&mut policy, "r4", Agent::Claude, 3, base);
        needs(&mut policy, "r3", Agent::Codex, 4, base);
        policy.tick(&idle, &|_| None, base + Duration::from_secs(8));
        check(
            &mut failures,
            "2.4 同 pane 替换排队项时其他 pane 不受影响",
            policy.visible().and_then(pane) == Some("r4"),
        );
        policy.tick(&idle, &|_| None, base + Duration::from_secs(16));
        check(
            &mut failures,
            "2.4 被替换的排队项以新通知回到队尾",
            policy.visible().is_some_and(|card| {
                pane(card) == Some("r3") && card.title == "codex needs attention"
            }),
        );
    }

    // 2.5 抑制与通知目标
    {
        let sound = Effect::Sound {
            kind: Kind::NeedsAttention,
            agent: Some(Agent::Claude),
        };
        let terminal = Effect::Terminal {
            title: "claude needs attention".to_string(),
            body: Some("core · 1 · dev".to_string()),
        };
        check(
            &mut failures,
            "2.5 聚焦 tab 且有焦点：needs attention 只发声",
            needs_effects(ToastDelivery::Terminal, true, Focus::Focused, base)
                == vec![sound.clone()],
        );
        check(
            &mut failures,
            "2.5 焦点未知时按有焦点处理",
            needs_effects(ToastDelivery::Terminal, true, Focus::Unknown, base)
                == vec![sound.clone()],
        );
        check(
            &mut failures,
            "2.5 聚焦 tab 且失焦：needs attention 发声并外发",
            needs_effects(ToastDelivery::Terminal, true, Focus::Unfocused, base)
                == vec![sound.clone(), terminal.clone()],
        );
        check(
            &mut failures,
            "2.5 非聚焦 tab 且外层有焦点：needs attention 发声并外发",
            needs_effects(ToastDelivery::Terminal, false, Focus::Focused, base)
                == vec![sound.clone(), terminal.clone()],
        );
        check(
            &mut failures,
            "2.5 非聚焦 tab 且失焦：needs attention 发声并外发",
            needs_effects(ToastDelivery::Terminal, false, Focus::Unfocused, base)
                == vec![sound.clone(), terminal],
        );
    }

    {
        let sound = Effect::Sound {
            kind: Kind::Finished,
            agent: Some(Agent::Claude),
        };
        let terminal = Effect::Terminal {
            title: "claude finished".to_string(),
            body: Some("core · 1 · dev".to_string()),
        };
        check(
            &mut failures,
            "2.5 聚焦 tab 且有焦点：finished 不发声也不外发",
            finished_effects(ToastDelivery::Terminal, true, Focus::Focused, base).is_empty(),
        );
        check(
            &mut failures,
            "2.5 焦点未知时 finished 不发声也不外发",
            finished_effects(ToastDelivery::Terminal, true, Focus::Unknown, base).is_empty(),
        );
        check(
            &mut failures,
            "2.5 聚焦 tab 且失焦：finished 发声并外发",
            finished_effects(ToastDelivery::Terminal, true, Focus::Unfocused, base)
                == vec![sound.clone(), terminal.clone()],
        );
        check(
            &mut failures,
            "2.5 非聚焦 tab 且外层有焦点：finished 发声并外发",
            finished_effects(ToastDelivery::Terminal, false, Focus::Focused, base)
                == vec![sound.clone(), terminal.clone()],
        );
        check(
            &mut failures,
            "2.5 非聚焦 tab 且失焦：finished 发声并外发",
            finished_effects(ToastDelivery::Terminal, false, Focus::Unfocused, base)
                == vec![sound.clone(), terminal],
        );
    }

    {
        let mut policy = Policy::new(&toast(ToastDelivery::Herdr, 0), &silent());
        let focused = policy.observe(observation(
            "s1",
            Some(Agent::Claude),
            AgentState::Working,
            AgentState::Blocked,
            true,
            Focus::Focused,
            base,
            1,
        ));
        check(
            &mut failures,
            "2.5 聚焦 tab 不画 herdr 卡片",
            focused.is_empty() && policy.visible().is_none(),
        );
        let background = policy.observe(observation(
            "s2",
            Some(Agent::Claude),
            AgentState::Working,
            AgentState::Blocked,
            false,
            Focus::Focused,
            base,
            2,
        ));
        check(
            &mut failures,
            "2.5 非聚焦 tab 才画 herdr 卡片",
            background == vec![Effect::Repaint]
                && policy.visible().and_then(pane) == Some("s2"),
        );
    }

    {
        let mut sound = Sound::default();
        sound.agents.insert("claude".to_string(), AgentSound::Off);
        let mut policy = Policy::new(&toast(ToastDelivery::Off, 0), &sound);
        let effects = policy.observe(observation(
            "s3",
            Some(Agent::Claude),
            AgentState::Working,
            AgentState::Blocked,
            false,
            Focus::Focused,
            base,
            1,
        ));
        check(
            &mut failures,
            "2.5 声音配置关掉该 agent 时不发声",
            effects.is_empty() && policy.visible().is_none(),
        );
    }

    {
        let mut policy = Policy::new(&toast(ToastDelivery::Herdr, 0), &silent());
        needs(&mut policy, "t1", Agent::Claude, 1, base);
        needs(&mut policy, "t2", Agent::Claude, 2, base);
        let targeted = focus_target(&mut policy, base + Duration::from_secs(1));
        check(
            &mut failures,
            "2.5 focus_target 返回可见 pane 并让下一条上位",
            targeted.as_deref() == Some("t1")
                && policy.visible().and_then(pane) == Some("t2")
                && policy.next_deadline() == Some(base + Duration::from_secs(9)),
        );
        let targeted = focus_target(&mut policy, base + Duration::from_secs(1));
        check(
            &mut failures,
            "2.5 focus_target 依次出队",
            targeted.as_deref() == Some("t2") && policy.visible().is_none(),
        );
        let targeted = focus_target(&mut policy, base + Duration::from_secs(1));
        check(
            &mut failures,
            "2.5 没有可见通知时 focus_target 返回 None",
            targeted.is_none() && policy.visible().is_none(),
        );
    }

    // 2.6 next_deadline
    {
        let empty = Policy::new(&toast(ToastDelivery::Herdr, 0), &silent());
        check(
            &mut failures,
            "2.6 无卡片无挂起时返回 None",
            empty.next_deadline().is_none(),
        );

        let mut policy = Policy::new(&toast(ToastDelivery::Herdr, 1), &silent());
        policy.observe(observation(
            "n1",
            Some(Agent::Claude),
            AgentState::Working,
            AgentState::Idle,
            false,
            Focus::Focused,
            base,
            1,
        ));
        check(
            &mut failures,
            "2.6 只有挂起表时返回复查时刻",
            policy.visible().is_none()
                && policy.next_deadline() == Some(base + Duration::from_secs(1)),
        );

        policy.observe(observation(
            "n2",
            Some(Agent::Claude),
            AgentState::Working,
            AgentState::Blocked,
            false,
            Focus::Focused,
            base,
            2,
        ));
        check(
            &mut failures,
            "2.6 只有挂起表时取最近的复查时刻",
            policy.next_deadline() == Some(base + Duration::from_secs(1)),
        );

        let effects = policy.tick(&idle, &|_| None, base + Duration::from_secs(1));
        check(
            &mut failures,
            "2.6 卡片显示后返回卡片到期时刻",
            effects == vec![Effect::Repaint]
                && policy.visible().is_some()
                && policy.next_deadline() == Some(base + Duration::from_secs(6)),
        );

        policy.observe(observation(
            "n3",
            Some(Agent::Claude),
            AgentState::Working,
            AgentState::Idle,
            false,
            Focus::Focused,
            base + Duration::from_secs(1),
            3,
        ));
        check(
            &mut failures,
            "2.6 卡片与挂起表并存时取较早者",
            policy.next_deadline() == Some(base + Duration::from_secs(2)),
        );
    }

    // 2.4 retain 与 clear_target
    {
        let mut policy = Policy::new(&toast(ToastDelivery::Herdr, 0), &silent());
        needs(&mut policy, "k1", Agent::Claude, 1, base);
        needs(&mut policy, "k2", Agent::Claude, 2, base);
        needs(&mut policy, "k3", Agent::Claude, 3, base);
        policy.retain(&[target("k2")]);
        check(
            &mut failures,
            "2.4 retain 只保留给定 pane 并让下一条上位",
            policy.visible().and_then(pane) == Some("k2")
                && policy.next_deadline() == Some(base + Duration::from_secs(8)),
        );
        let effects = policy.tick(&idle, &|_| None, base + Duration::from_secs(8));
        check(
            &mut failures,
            "2.4 retain 丢弃其他 pane 的排队项",
            effects == vec![Effect::Repaint] && policy.visible().is_none(),
        );
    }

    {
        let mut policy = Policy::new(&toast(ToastDelivery::Herdr, 1), &silent());
        policy.observe(observation(
            "k4",
            Some(Agent::Claude),
            AgentState::Working,
            AgentState::Idle,
            false,
            Focus::Focused,
            base,
            1,
        ));
        policy.observe(observation(
            "k5",
            Some(Agent::Claude),
            AgentState::Working,
            AgentState::Blocked,
            false,
            Focus::Focused,
            base,
            2,
        ));
        policy.retain(&[target("k5")]);
        let effects = policy.tick(&idle, &|_| None, base + Duration::from_secs(1));
        check(
            &mut failures,
            "2.4 retain 丢弃其他 pane 的挂起通知",
            effects == vec![Effect::Repaint]
                && policy.visible().and_then(pane) == Some("k5"),
        );
    }

    {
        let mut policy = Policy::new(&toast(ToastDelivery::Herdr, 0), &silent());
        needs(&mut policy, "c1", Agent::Claude, 1, base);
        needs(&mut policy, "c2", Agent::Claude, 2, base);
        needs(&mut policy, "c3", Agent::Claude, 3, base);
        policy.clear_target(&target("c1"));
        check(
            &mut failures,
            "2.4 clear_target 丢弃可见卡片并让下一条上位",
            policy.visible().and_then(pane) == Some("c2"),
        );
        policy.clear_target(&target("c3"));
        check(
            &mut failures,
            "2.4 clear_target 丢弃该 pane 的排队项",
            policy.visible().and_then(pane) == Some("c2"),
        );
        policy.clear_target(&target("c2"));
        check(
            &mut failures,
            "2.4 clear_target 清空后没有可见卡片",
            policy.visible().is_none(),
        );
    }

    {
        let mut policy = Policy::new(&toast(ToastDelivery::Herdr, 1), &silent());
        policy.observe(observation(
            "c4",
            Some(Agent::Claude),
            AgentState::Working,
            AgentState::Idle,
            false,
            Focus::Focused,
            base,
            1,
        ));
        policy.clear_target(&target("c4"));
        let effects = policy.tick(&idle, &|_| None, base + Duration::from_secs(1));
        check(
            &mut failures,
            "2.4 clear_target 丢弃该 pane 的挂起通知",
            effects.is_empty() && policy.visible().is_none() && policy.next_deadline().is_none(),
        );
    }

    println!("failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
}
