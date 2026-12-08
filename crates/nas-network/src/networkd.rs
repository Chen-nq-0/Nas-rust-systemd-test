//! networkd 配置文件的只读列表与候选配置解析、渲染和校验。
//!
//! 只处理受控文件名与受控内容；不读写符号链接，不执行任何命令。
//! 候选文件的真正应用由 `nas-privd` 在事务中完成（备份、原子替换、回滚）。

use std::{fs::File, io::Read, net::IpAddr, path::Path, time::UNIX_EPOCH};

use nas_protocol::{
    NetworkCandidateSpec, NetworkdConfigFile,
    privd::{MAX_NETWORK_CONFIG_BYTES, valid_network_config_name},
};
use sha2::{Digest, Sha256};

use crate::NetworkError;

/// 内容预览上限，页面只展示前缀，完整文件由 root 侧事务读取。
pub const PREVIEW_LIMIT: usize = 4 * 1024;
/// 读取单个配置文件的上限，避免异常大文件拖垮列表。
const READ_LIMIT: u64 = 1024 * 1024;

/// 列出 `/etc/systemd/network` 与 `/run/systemd/network` 中的配置文件。
///
/// 符号链接、目录与非 networkd 后缀一律跳过；`applyable` 标记文件名是否
/// 满足候选事务的受控规则。
pub fn list_configs(etc: &Path, run: &Path) -> Result<Vec<NetworkdConfigFile>, NetworkError> {
    let mut files = Vec::new();
    for (source, root) in [("etc", etc), ("run", run)] {
        let entries = match std::fs::read_dir(root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(NetworkError::Config(error)),
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if !metadata.file_type().is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(kind) = config_kind(&name) else {
                continue;
            };
            files.push(read_config(source, root, &name, kind, &metadata)?);
        }
    }
    files.sort_by(|left, right| {
        (left.source.clone(), left.name.clone()).cmp(&(right.source.clone(), right.name.clone()))
    });
    Ok(files)
}

fn config_kind(name: &str) -> Option<&'static str> {
    let (_, extension) = name.rsplit_once('.')?;
    match extension {
        "network" => Some("network"),
        "link" => Some("link"),
        "netdev" => Some("netdev"),
        _ => None,
    }
}

fn read_config(
    source: &str,
    root: &Path,
    name: &str,
    kind: &str,
    metadata: &std::fs::Metadata,
) -> Result<NetworkdConfigFile, NetworkError> {
    let path = root.join(name);
    let mut bytes = Vec::new();
    File::open(&path)
        .map_err(NetworkError::Config)?
        .take(READ_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(NetworkError::Config)?;
    let over_limit = bytes.len() as u64 > READ_LIMIT;
    if over_limit {
        bytes.truncate(READ_LIMIT as usize);
    }
    let sha256 = hex::encode(Sha256::digest(&bytes));
    let text = String::from_utf8_lossy(&bytes);
    let truncated = over_limit || text.len() > PREVIEW_LIMIT;
    let preview: String = text.chars().take(PREVIEW_LIMIT).collect();
    let sections = section_names(&preview);
    let modified_at = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs() as i64);
    Ok(NetworkdConfigFile {
        source: source.to_owned(),
        name: name.to_owned(),
        kind: kind.to_owned(),
        applyable: valid_network_config_name(name),
        size_bytes: metadata.len(),
        modified_at,
        sha256,
        sections,
        content: preview,
        truncated,
    })
}

fn section_names(content: &str) -> Vec<String> {
    content
        .lines()
        .filter_map(|line| line.trim().strip_prefix('[')?.strip_suffix(']'))
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .take(32)
        .collect()
}

/// 解析后的 networkd 文件要点。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedNetworkFile {
    pub sections: Vec<String>,
    pub match_names: Vec<String>,
    pub addresses: Vec<String>,
    pub gateways: Vec<String>,
    pub dns: Vec<String>,
    pub dhcp: bool,
}

/// 容错解析；不负责安全校验。`validate_candidate` 负责拒绝不合法输入。
pub fn parse_network_file(content: &str) -> ParsedNetworkFile {
    let mut parsed = ParsedNetworkFile::default();
    let mut section = String::new();
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(name) = line
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            section = name.trim().to_owned();
            if !section.is_empty() && parsed.sections.len() < 32 {
                parsed.sections.push(section.clone());
            }
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        match (section.as_str(), key) {
            ("Match", "Name") => {
                for name in value.split_whitespace() {
                    push_unique(&mut parsed.match_names, name);
                }
            }
            ("Network", "Address") => push_unique(&mut parsed.addresses, value),
            ("Network", "Gateway") => push_unique(&mut parsed.gateways, value),
            ("Network", "DNS") => push_unique(&mut parsed.dns, value),
            ("Network", "DHCP") => {
                parsed.dhcp = matches!(value, "yes" | "true" | "ipv4" | "ipv6");
            }
            _ => {}
        }
    }
    parsed
}

fn push_unique(target: &mut Vec<String>, value: &str) {
    if !value.is_empty() && !target.iter().any(|existing| existing == value) {
        target.push(value.to_owned());
    }
}

/// 完整校验候选文件；错误信息直接面向管理员。
pub fn validate_candidate(name: &str, content: &str) -> Result<ParsedNetworkFile, String> {
    if !valid_network_config_name(name) {
        return Err(
            "文件名必须形如 20-wired.network：两位数字前缀、小写字母/数字/连字符，后缀为 network、link 或 netdev。"
                .to_owned(),
        );
    }
    if content.trim().is_empty() {
        return Err("候选配置为空。".to_owned());
    }
    if content.len() > MAX_NETWORK_CONFIG_BYTES {
        return Err(format!(
            "候选配置超过 {} KiB 上限。",
            MAX_NETWORK_CONFIG_BYTES / 1024
        ));
    }
    if content.chars().any(|character| {
        character != '\n' && character != '\r' && character != '\t' && character.is_control()
    }) {
        return Err("候选配置包含不可见控制字符。".to_owned());
    }
    let parsed = parse_network_file(content);
    if !parsed.sections.iter().any(|section| section == "Match") {
        return Err("候选配置缺少 [Match] 段。".to_owned());
    }
    if parsed.match_names.is_empty() {
        return Err("候选配置的 [Match] 段必须包含 Name=。".to_owned());
    }
    for pattern in &parsed.match_names {
        if !valid_interface_pattern(pattern) {
            return Err(format!(
                "接口匹配模式 {pattern} 不合法：只允许字母、数字、点、下划线、冒号、星号和问号。"
            ));
        }
    }
    if name.ends_with(".network") {
        for address in &parsed.addresses {
            validate_cidr(address)?;
        }
        for gateway in &parsed.gateways {
            if gateway.parse::<IpAddr>().is_err() {
                return Err(format!("网关 {gateway} 不是合法 IP 地址。"));
            }
        }
        for dns in &parsed.dns {
            if dns.parse::<IpAddr>().is_err() && !valid_hostname(dns) {
                return Err(format!("DNS 服务器 {dns} 不是合法地址。"));
            }
        }
        if parsed.addresses.is_empty() && !parsed.dhcp {
            return Err("候选配置既未启用 DHCP，也没有静态地址。".to_owned());
        }
    }
    Ok(parsed)
}

fn validate_cidr(value: &str) -> Result<(), String> {
    let Some((address, prefix)) = value.split_once('/') else {
        return Err(format!(
            "地址 {value} 必须带前缀长度，例如 192.168.8.50/24。"
        ));
    };
    let Ok(address) = address.parse::<IpAddr>() else {
        return Err(format!("地址 {value} 不是合法 IP 地址。"));
    };
    let Ok(prefix) = prefix.parse::<u8>() else {
        return Err(format!("地址 {value} 的前缀长度不合法。"));
    };
    let max = if address.is_ipv4() { 32 } else { 128 };
    if prefix > max {
        return Err(format!("地址 {value} 的前缀长度超过 {max}。"));
    }
    Ok(())
}

fn valid_interface_pattern(pattern: &str) -> bool {
    !pattern.is_empty()
        && pattern.len() <= 32
        && !pattern.starts_with('!')
        && pattern.chars().all(|character| {
            character.is_ascii_alphanumeric()
                || matches!(character, '.' | '_' | ':' | '-' | '*' | '?')
        })
}

fn valid_hostname(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 253
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '.' | '-'))
}

/// 供预览使用的提示；不阻断应用。
pub fn candidate_warnings(parsed: &ParsedNetworkFile) -> Vec<String> {
    let mut warnings = Vec::new();
    if parsed.dhcp && !parsed.addresses.is_empty() {
        warnings.push("同时启用了 DHCP 和静态地址，地址可能随 DHCP 租约变化。".to_owned());
    }
    if parsed
        .match_names
        .iter()
        .any(|pattern| pattern.contains(['*', '?']))
    {
        warnings.push("接口匹配包含通配符，会同时作用于多个匹配的接口。".to_owned());
    }
    if parsed.dhcp && !parsed.dns.is_empty() {
        warnings.push("DHCP 已启用；此处 DNS 会覆盖 DHCP 下发的 DNS。".to_owned());
    }
    if parsed.gateways.len() > 1 {
        warnings.push("候选包含多个网关，只有第一个默认网关会生效。".to_owned());
    }
    warnings
}

/// 把结构化输入渲染为 networkd `.network` 文件。只生成 `.network`。
pub fn render_candidate(spec: &NetworkCandidateSpec) -> Result<String, String> {
    if !valid_network_config_name(&spec.name) || !spec.name.ends_with(".network") {
        return Err("候选文件名必须是 20-wired.network 形式的 .network 文件。".to_owned());
    }
    if spec.match_names.is_empty() {
        return Err("至少填写一个接口匹配模式。".to_owned());
    }
    for pattern in &spec.match_names {
        if !valid_interface_pattern(pattern) {
            return Err(format!("接口匹配模式 {pattern} 不合法。"));
        }
    }
    if spec.addresses.is_empty() && !spec.dhcp {
        return Err("必须启用 DHCP 或填写至少一个静态地址。".to_owned());
    }
    for address in &spec.addresses {
        validate_cidr(address)?;
    }
    if let Some(gateway) = &spec.gateway
        && gateway.parse::<IpAddr>().is_err()
    {
        return Err(format!("网关 {gateway} 不是合法 IP 地址。"));
    }
    for dns in &spec.dns {
        if dns.parse::<IpAddr>().is_err() && !valid_hostname(dns) {
            return Err(format!("DNS 服务器 {dns} 不是合法地址。"));
        }
    }
    let mut content = String::new();
    content.push_str("# 由 Rust NAS 网络中心生成；应用后需在 120 秒内确认，否则自动回滚。\n");
    content.push_str("[Match]\n");
    content.push_str(&format!("Name={}\n", spec.match_names.join(" ")));
    content.push_str("\n[Network]\n");
    content.push_str(if spec.dhcp { "DHCP=yes\n" } else { "DHCP=no\n" });
    for address in &spec.addresses {
        content.push_str(&format!("Address={address}\n"));
    }
    if let Some(gateway) = &spec.gateway {
        content.push_str(&format!("Gateway={gateway}\n"));
    }
    for dns in &spec.dns {
        content.push_str(&format!("DNS={dns}\n"));
    }
    Ok(content)
}

/// 简单 glob：只支持 `*` 与 `?`，其余字符按字面匹配。
pub fn interface_pattern_matches(pattern: &str, name: &str) -> bool {
    fn matches(pattern: &[u8], name: &[u8]) -> bool {
        match pattern.split_first() {
            None => name.is_empty(),
            Some((b'*', rest)) => {
                matches(rest, name) || (!name.is_empty() && matches(pattern, &name[1..]))
            }
            Some((b'?', rest)) => !name.is_empty() && matches(rest, &name[1..]),
            Some((byte, rest)) => name.first() == Some(byte) && matches(rest, &name[1..]),
        }
    }
    matches(pattern.as_bytes(), name.as_bytes())
}

/// 返回真实网卡中命中任一模式的名字，按名称排序去重。
pub fn matched_interfaces(patterns: &[String], interfaces: &[String]) -> Vec<String> {
    let mut matched: Vec<String> = interfaces
        .iter()
        .filter(|name| {
            patterns
                .iter()
                .any(|pattern| interface_pattern_matches(pattern, name))
        })
        .cloned()
        .collect();
    matched.sort();
    matched.dedup();
    matched
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_only_regular_config_files_and_skips_symlinks() {
        let root = std::env::temp_dir().join(format!("nas-networkd-{}", std::process::id()));
        let etc = root.join("etc");
        let run = root.join("run");
        std::fs::create_dir_all(&etc).expect("目录");
        std::fs::create_dir_all(&run).expect("目录");
        std::fs::write(etc.join("20-wired.network"), "[Match]\nName=en*\n").expect("写入");
        std::fs::write(etc.join("99-default.link"), "[Match]\nOriginalName=*\n").expect("写入");
        std::fs::write(etc.join("notes.txt"), "ignored").expect("写入");
        std::fs::write(run.join("10-run.netdev"), "[NetDev]\nName=x\n").expect("写入");
        std::os::unix::fs::symlink(etc.join("20-wired.network"), etc.join("30-link.network"))
            .expect("符号链接");

        let files = list_configs(&etc, &run).expect("列出配置");
        assert_eq!(files.len(), 3, "{files:?}");
        assert!(files.iter().all(|file| file.name != "30-link.network"));
        assert!(!files.iter().any(|file| file.name == "notes.txt"));
        let wired = files
            .iter()
            .find(|file| file.name == "20-wired.network")
            .expect("找到 wired");
        assert_eq!(wired.sections, ["Match"]);
        assert!(wired.applyable);
        assert_eq!(wired.source, "etc");
        std::fs::remove_dir_all(&root).expect("清理");
    }

    #[test]
    fn validates_and_parses_candidate() {
        let content = "[Match]\nName=en*\n\n[Network]\nDHCP=no\nAddress=192.168.8.50/24\nGateway=192.168.8.1\nDNS=192.168.8.1\n";
        let parsed = validate_candidate("20-wired.network", content).expect("合法候选");
        assert_eq!(parsed.match_names, ["en*"]);
        assert_eq!(parsed.addresses, ["192.168.8.50/24"]);
        assert_eq!(parsed.gateways, ["192.168.8.1"]);
        assert_eq!(candidate_warnings(&parsed).len(), 1, "通配符提示");

        assert!(validate_candidate("../etc/passwd", content).is_err());
        assert!(validate_candidate("20-wired.network", "[Match]\nName=en*\n").is_err());
        assert!(
            validate_candidate(
                "20-wired.network",
                "[Match]\nName=en*\n[Network]\nAddress=10.0.0.1\n"
            )
            .is_err()
        );
        assert!(validate_candidate("20-wired.network", "[Network]\nDHCP=yes\n").is_err());
        assert!(
            validate_candidate(
                "20-wired.network",
                "[Match]\nName=en*;rm\n[Network]\nDHCP=yes\n"
            )
            .is_err()
        );
    }

    #[test]
    fn renders_candidate_and_matches_interfaces() {
        let spec = NetworkCandidateSpec {
            name: "20-wired.network".to_owned(),
            match_names: vec!["en*".to_owned(), "eth0".to_owned()],
            dhcp: false,
            addresses: vec!["192.168.8.50/24".to_owned()],
            gateway: Some("192.168.8.1".to_owned()),
            dns: vec!["1.1.1.1".to_owned()],
        };
        let content = render_candidate(&spec).expect("渲染");
        let parsed = validate_candidate(&spec.name, &content).expect("重新校验");
        assert!(!parsed.dhcp);
        assert_eq!(parsed.addresses, spec.addresses);

        let interfaces = vec!["enp1s0".to_owned(), "eth0".to_owned(), "lo".to_owned()];
        assert_eq!(
            matched_interfaces(&parsed.match_names, &interfaces),
            ["enp1s0", "eth0"]
        );
        assert!(interface_pattern_matches("en?1*", "enp1s0"));
        assert!(!interface_pattern_matches("en?1*", "eno2s0"));
    }
}
