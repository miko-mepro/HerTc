//! hertc 独有功能的侧栏入口。注册顺序同时决定显示顺序和空间不足时的取舍。

mod folder;
mod sidebar;

use std::collections::BTreeMap;

use hc_proto::terminal::Terminal;
use tokio::task::JoinSet;

use crate::app::App;
use crate::endpoint::EndpointState;

pub(crate) use sidebar::layout;
pub use sidebar::{Icon, State};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Feature {
    Folder,
}

const FEATURES: &[Feature] = &[Feature::Folder];

type Jobs = JoinSet<Result<(), Failure>>;

impl State {
    /// 请求独立于 endpoint 的连接寿命，切换后仍接收原请求的结果。
    pub async fn failure(&mut self) -> Option<Failure> {
        while let Some(result) = self.jobs.join_next().await {
            match result {
                Ok(Ok(())) => continue,
                Ok(Err(error)) => return Some(error),
                Err(_) => {
                    return Some(Failure {
                        en: "The sidebar action was interrupted",
                        zh: "侧栏操作意外中断",
                    });
                }
            }
        }
        None
    }
}

impl Feature {
    fn dispatch(self, facts: &Facts<'_>, jobs: &mut Jobs) {
        match self {
            Self::Folder => {
                let target = folder::target(facts);
                jobs.spawn(async move { folder::open(target?).await });
            }
        }
    }

    fn appearance(self, facts: &Facts<'_>) -> ((&'static str, &'static str), bool) {
        match self {
            Self::Folder => (folder::GLYPHS, folder::target(facts).is_ok()),
        }
    }
}

/// 当次输入或绘制使用的活动 endpoint 与 space 事实。
pub struct Facts<'a> {
    pub app: &'a App<'a>,
    pub endpoint: &'a EndpointState,
    pub online: bool,
    pub records: &'a BTreeMap<String, Terminal>,
}

/// 保留两种文案，收到结果时按当时的界面语言显示。
#[derive(Debug)]
pub struct Failure {
    en: &'static str,
    zh: &'static str,
}

impl Failure {
    pub fn message(&self) -> &'static str {
        crate::i18n::text(self.en, self.zh)
    }
}
