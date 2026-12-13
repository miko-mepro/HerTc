//! git worktree：取值对象、命令构造、porcelain 解析与失败分类。
//!
//! 事实与改动都经目标机器上的 `git` 得到；本模块只生成 shell 行与解析输出，
//! 不直接调用 core。

pub mod model;
pub mod probe;
