//! 打印每份内置 manifest 的版本、规则数与来源。

fn main() {
    for summary in hertc_agent::manifest_summaries() {
        println!(
            "{:<10} version={:<16} rules={:<3} source={}",
            summary.id,
            summary.version.as_deref().unwrap_or("-"),
            summary.rule_count,
            summary.source
        );
    }
}
