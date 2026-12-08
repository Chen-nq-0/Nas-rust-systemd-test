//! nftables 只读摘要：执行固定参数 `/usr/bin/nft -j list ruleset`。
//!
//! 不解析、不回显完整规则文本，只统计表、链、规则、集合与映射；
//! 输出有大小上限，超过上限时明确失败而不是返回残缺结果。

use std::{collections::BTreeMap, time::Duration};

use nas_protocol::{FirewallChain, FirewallTable};
use serde_json::Value;

use crate::command::run_command_limited;

const NFT: &str = "/usr/bin/nft";
const TIMEOUT: Duration = Duration::from_secs(8);
const OUTPUT_LIMIT: usize = 512 * 1024;
const MAX_TABLES: usize = 32;
const MAX_CHAINS: usize = 128;

/// 规则集摘要；`truncated` 表示表或链数量超过展示上限。
pub async fn ruleset() -> Result<(Vec<FirewallTable>, u32, bool), String> {
    let output =
        run_command_limited(NFT, &["-j", "list", "ruleset"], None, TIMEOUT, OUTPUT_LIMIT).await?;
    if !output.success {
        let detail: String = output
            .stderr
            .lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(200)
            .collect();
        return Err(if detail.is_empty() {
            "nft 返回失败".to_owned()
        } else {
            format!("nft 返回失败：{detail}")
        });
    }
    let value: Value =
        serde_json::from_str(&output.stdout).map_err(|_| "无法解析 nft JSON 输出".to_owned())?;
    Ok(parse_ruleset(&value))
}

fn parse_ruleset(value: &Value) -> (Vec<FirewallTable>, u32, bool) {
    // (family, name) -> 表
    let mut tables: BTreeMap<(String, String), FirewallTable> = BTreeMap::new();
    let mut truncated = false;
    let Some(entries) = value.get("nftables").and_then(Value::as_array) else {
        return (Vec::new(), 0, false);
    };
    for entry in entries {
        if let Some(table) = entry.get("table") {
            if tables.len() >= MAX_TABLES {
                truncated = true;
                continue;
            }
            let family = text(table.get("family"));
            let name = text(table.get("name"));
            tables
                .entry((family.clone(), name.clone()))
                .or_insert(FirewallTable {
                    family,
                    name,
                    chains: Vec::new(),
                    rule_count: 0,
                    set_count: 0,
                    map_count: 0,
                });
        } else if let Some(chain) = entry.get("chain") {
            let key = (text(chain.get("family")), text(chain.get("table")));
            let Some(table) = tables.get_mut(&key) else {
                continue;
            };
            if table.chains.len() >= MAX_CHAINS {
                truncated = true;
                continue;
            }
            if let Some(chain) = parse_chain(chain) {
                table.chains.push(chain);
            }
        } else if let Some(rule) = entry.get("rule") {
            let key = (text(rule.get("family")), text(rule.get("table")));
            let Some(table) = tables.get_mut(&key) else {
                continue;
            };
            table.rule_count = table.rule_count.saturating_add(1);
            let chain_name = text(rule.get("chain"));
            if let Some(chain) = table
                .chains
                .iter_mut()
                .find(|chain| chain.name == chain_name)
            {
                chain.rule_count = chain.rule_count.saturating_add(1);
            }
        } else if let Some(set) = entry.get("set") {
            let key = (text(set.get("family")), text(set.get("table")));
            if let Some(table) = tables.get_mut(&key) {
                table.set_count = table.set_count.saturating_add(1);
            }
        } else if let Some(map) = entry.get("map") {
            let key = (text(map.get("family")), text(map.get("table")));
            if let Some(table) = tables.get_mut(&key) {
                table.map_count = table.map_count.saturating_add(1);
            }
        }
    }
    let mut tables: Vec<FirewallTable> = tables.into_values().collect();
    let mut total = 0u32;
    for table in &mut tables {
        table
            .chains
            .sort_by(|left, right| left.name.cmp(&right.name));
        total = total.saturating_add(table.rule_count);
    }
    (tables, total, truncated)
}

fn parse_chain(value: &Value) -> Option<FirewallChain> {
    let name = value.get("name").and_then(Value::as_str)?.trim().to_owned();
    if name.is_empty() {
        return None;
    }
    Some(FirewallChain {
        name,
        kind: optional_text(value.get("type")),
        hook: optional_text(value.get("hook")),
        priority: value.get("prio").and_then(Value::as_i64),
        policy: optional_text(value.get("policy")),
        rule_count: 0,
    })
}

fn text(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned()
}

fn optional_text(value: Option<&Value>) -> Option<String> {
    let text = text(value);
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tables_chains_and_rule_counts() {
        let value = serde_json::json!({
            "nftables": [
                {"metainfo": {"version": "1.1.0"}},
                {"table": {"family": "inet", "name": "filter", "handle": 1}},
                {"chain": {"family": "inet", "table": "filter", "name": "input", "type": "filter", "hook": "input", "prio": 0, "policy": "drop"}},
                {"rule": {"family": "inet", "table": "filter", "chain": "input", "expr": []}},
                {"rule": {"family": "inet", "table": "filter", "chain": "input", "expr": []}},
                {"set": {"family": "inet", "table": "filter", "name": "blocked"}},
                {"map": {"family": "inet", "table": "filter", "name": "ports"}},
                {"table": {"family": "ip", "name": "nat"}}
            ]
        });
        let (tables, total, truncated) = parse_ruleset(&value);
        assert!(!truncated);
        assert_eq!(total, 2);
        assert_eq!(tables.len(), 2);
        let filter = tables
            .iter()
            .find(|table| table.name == "filter")
            .expect("filter");
        assert_eq!(filter.chains.len(), 1);
        assert_eq!(filter.chains[0].rule_count, 2);
        assert_eq!(filter.chains[0].policy.as_deref(), Some("drop"));
        assert_eq!(filter.set_count, 1);
        assert_eq!(filter.map_count, 1);
    }

    #[test]
    fn empty_ruleset_is_not_an_error() {
        let (tables, total, truncated) = parse_ruleset(&serde_json::json!({"nftables": []}));
        assert!(tables.is_empty());
        assert_eq!(total, 0);
        assert!(!truncated);
    }
}
