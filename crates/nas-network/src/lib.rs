//! 网络只读信息：网卡、地址、路由与 DNS。
//!
//! 网卡属性来自 sysfs；地址与路由通过固定路径的 `ip -j` 读取（iproute2 是系统基础组件），
//! DNS 读取 resolv.conf。所有命令都有超时与输出上限，只读、不修改系统状态。

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use nas_protocol::{
    DnsConfig, NetworkAddress, NetworkConnectionCounts, NetworkInterface, NetworkOverviewResponse,
    NetworkRoute, NetworkdConfigFile,
};
use serde_json::Value;
use thiserror::Error;
use tokio::{process::Command, time::timeout};

pub mod connections;
pub mod networkd;

const DEFAULT_IP: &str = "/usr/bin/ip";
const TIMEOUT: Duration = Duration::from_secs(5);
const OUTPUT_LIMIT: usize = 256 * 1024;

#[derive(Debug, Error)]
pub enum NetworkError {
    #[error("无法读取网卡信息")]
    Sysfs(#[source] std::io::Error),
    #[error("无法执行 ip 命令")]
    Spawn(#[source] std::io::Error),
    #[error("ip 命令超时")]
    Timeout,
    #[error("ip 命令返回失败")]
    Command(String),
    #[error("ip 输出超过 256 KiB")]
    TooLarge,
    #[error("无法解析 ip 输出")]
    Parse(#[source] serde_json::Error),
    #[error("无法读取 networkd 配置")]
    Config(#[source] std::io::Error),
}

/// 可注入的只读数据源，测试与容器环境可以替换路径。
#[derive(Clone, Debug)]
pub struct NetworkSource {
    sysfs: PathBuf,
    resolv: PathBuf,
    ip: PathBuf,
    proc_net: PathBuf,
    networkd_etc: PathBuf,
    networkd_run: PathBuf,
}

impl Default for NetworkSource {
    fn default() -> Self {
        Self {
            sysfs: PathBuf::from("/sys/class/net"),
            resolv: PathBuf::from("/etc/resolv.conf"),
            ip: PathBuf::from(DEFAULT_IP),
            proc_net: PathBuf::from("/proc/net"),
            networkd_etc: PathBuf::from("/etc/systemd/network"),
            networkd_run: PathBuf::from("/run/systemd/network"),
        }
    }
}

impl NetworkSource {
    pub fn new(
        sysfs: impl Into<PathBuf>,
        resolv: impl Into<PathBuf>,
        ip: impl Into<PathBuf>,
    ) -> Self {
        Self {
            sysfs: sysfs.into(),
            resolv: resolv.into(),
            ip: ip.into(),
            proc_net: PathBuf::from("/proc/net"),
            networkd_etc: PathBuf::from("/etc/systemd/network"),
            networkd_run: PathBuf::from("/run/systemd/network"),
        }
    }

    /// 覆盖 `/proc/net` 与 networkd 配置目录，仅供测试注入。
    pub fn with_paths(
        mut self,
        proc_net: impl Into<PathBuf>,
        networkd_etc: impl Into<PathBuf>,
        networkd_run: impl Into<PathBuf>,
    ) -> Self {
        self.proc_net = proc_net.into();
        self.networkd_etc = networkd_etc.into();
        self.networkd_run = networkd_run.into();
        self
    }

    /// 只读列出 `/etc/systemd/network` 与 `/run/systemd/network`。
    pub fn networkd_configs(&self) -> Result<Vec<NetworkdConfigFile>, NetworkError> {
        networkd::list_configs(&self.networkd_etc, &self.networkd_run)
    }

    /// `/proc/net/tcp{,6,udp,udp6}` 的连接状态汇总。
    pub fn connection_counts(&self) -> NetworkConnectionCounts {
        connections::read(&self.proc_net)
    }

    pub async fn overview(&self) -> Result<NetworkOverviewResponse, NetworkError> {
        let interfaces = self.interfaces()?;
        let addresses = parse_addresses(&run_json(&self.ip, &["-j", "address", "show"]).await?);
        // 只取 main 表（`ip route show` 的默认行为）：
        // `table all` 会把 local 表里的 127.0.0.0/8 等回环条目排在前面，
        // 导致页面只看到回环、看不到 default 与子网路由。
        let mut routes = parse_routes(&run_json(&self.ip, &["-j", "route", "show"]).await?, "inet");
        routes.extend(parse_routes(
            &run_json(&self.ip, &["-j", "-6", "route", "show"]).await?,
            "inet6",
        ));
        // 排序：默认路由优先，其余按目标网段字典序，便于扫读。
        routes.sort_by(|left, right| {
            right
                .default
                .cmp(&left.default)
                .then_with(|| left.family.cmp(&right.family))
                .then_with(|| left.destination.cmp(&right.destination))
                .then_with(|| left.device.cmp(&right.device))
        });
        let dns = self.dns()?;
        let connections = self.connection_counts();
        Ok(NetworkOverviewResponse {
            interfaces,
            addresses,
            routes,
            dns,
            connections,
            collected_at: crate::unix_now(),
        })
    }

    fn interfaces(&self) -> Result<Vec<NetworkInterface>, NetworkError> {
        let entries = std::fs::read_dir(&self.sysfs).map_err(NetworkError::Sysfs)?;
        let mut interfaces = Vec::new();
        for entry in entries.flatten() {
            let root = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.is_empty() || name.contains('/') {
                continue;
            }
            interfaces.push(NetworkInterface {
                name,
                mac: read_trim(&root.join("address")),
                mtu: read_u64(&root.join("mtu")),
                operstate: read_trim(&root.join("operstate")),
                carrier: read_trim(&root.join("carrier")).map(|value| value == "1"),
                speed_mbps: read_u64(&root.join("speed")),
                duplex: read_trim(&root.join("duplex")),
            });
        }
        interfaces.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(interfaces)
    }

    fn dns(&self) -> Result<DnsConfig, NetworkError> {
        let candidates = [
            self.resolv.clone(),
            PathBuf::from("/run/systemd/resolve/resolv.conf"),
        ];
        for path in candidates {
            if let Ok(data) = std::fs::read_to_string(&path) {
                return Ok(parse_resolv(&data, &path.to_string_lossy()));
            }
        }
        Ok(DnsConfig {
            nameservers: Vec::new(),
            search: Vec::new(),
            source: self.resolv.to_string_lossy().into_owned(),
        })
    }
}

async fn run_json(ip: &Path, args: &[&str]) -> Result<Value, NetworkError> {
    let output = timeout(
        TIMEOUT,
        Command::new(ip).args(args).kill_on_drop(true).output(),
    )
    .await
    .map_err(|_| NetworkError::Timeout)?
    .map_err(NetworkError::Spawn)?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr)
            .trim()
            .chars()
            .take(512)
            .collect::<String>();
        return Err(NetworkError::Command(detail));
    }
    if output.stdout.len() > OUTPUT_LIMIT {
        return Err(NetworkError::TooLarge);
    }
    serde_json::from_slice(&output.stdout).map_err(NetworkError::Parse)
}

fn parse_addresses(value: &Value) -> Vec<NetworkAddress> {
    let mut addresses = Vec::new();
    let Some(interfaces) = value.as_array() else {
        return addresses;
    };
    for interface in interfaces {
        let Some(name) = interface.get("ifname").and_then(Value::as_str) else {
            continue;
        };
        let Some(entries) = interface.get("addr_info").and_then(Value::as_array) else {
            continue;
        };
        for entry in entries {
            let (Some(family), Some(local)) = (
                entry.get("family").and_then(Value::as_str),
                entry.get("local").and_then(Value::as_str),
            ) else {
                continue;
            };
            if !matches!(family, "inet" | "inet6") {
                continue;
            }
            addresses.push(NetworkAddress {
                family: family.to_owned(),
                address: local.to_owned(),
                prefix_len: entry
                    .get("prefixlen")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    .min(128) as u8,
                interface: name.to_owned(),
                scope: entry
                    .get("scope")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            });
        }
    }
    addresses.sort_by(|left, right| {
        (
            left.interface.clone(),
            left.family.clone(),
            left.address.clone(),
        )
            .cmp(&(
                right.interface.clone(),
                right.family.clone(),
                right.address.clone(),
            ))
    });
    addresses
}

fn parse_routes(value: &Value, family: &str) -> Vec<NetworkRoute> {
    let mut routes = Vec::new();
    let Some(entries) = value.as_array() else {
        return routes;
    };
    for entry in entries {
        let destination = entry.get("dst").and_then(Value::as_str);
        routes.push(NetworkRoute {
            family: family.to_owned(),
            default: destination == Some("default"),
            destination: destination.unwrap_or("-").to_owned(),
            gateway: entry
                .get("gateway")
                .and_then(Value::as_str)
                .map(str::to_owned),
            device: entry.get("dev").and_then(Value::as_str).map(str::to_owned),
            table: entry.get("table").map(|table| match table {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            }),
            metric: entry
                .get("metric")
                .and_then(Value::as_u64)
                .map(|value| value.min(u64::from(u32::MAX)) as u32),
        });
    }
    routes
}

fn parse_resolv(data: &str, source: &str) -> DnsConfig {
    let mut nameservers = Vec::new();
    let mut search = Vec::new();
    for line in data.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("nameserver ") {
            let value = value.trim();
            if !value.is_empty() {
                nameservers.push(value.to_owned());
            }
        } else if let Some(value) = line.strip_prefix("search ") {
            search.extend(value.split_whitespace().map(str::to_owned));
        }
    }
    DnsConfig {
        nameservers,
        search,
        source: source.to_owned(),
    }
}

fn read_trim(path: &Path) -> Option<String> {
    let value = std::fs::read_to_string(path).ok()?;
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn read_u64(path: &Path) -> Option<u64> {
    read_trim(path)?.parse().ok()
}

pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_addresses_and_routes_from_ip_json() {
        let addresses = serde_json::json!([{
            "ifname": "enp1s0",
            "addr_info": [
                {"family": "inet", "local": "192.168.8.170", "prefixlen": 24, "scope": "global"},
                {"family": "inet6", "local": "fd58::1", "prefixlen": 64},
                {"family": "link", "local": "fe80::1", "prefixlen": 64}
            ]
        }]);
        let parsed = parse_addresses(&addresses);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].family, "inet");
        assert_eq!(parsed[0].prefix_len, 24);
        assert_eq!(parsed[1].scope, None);

        let routes = serde_json::json!([
            {"dst": "default", "gateway": "192.168.8.1", "dev": "enp1s0", "metric": 100},
            {"dst": "192.168.8.0/24", "dev": "enp1s0", "table": "main", "metric": 0}
        ]);
        let parsed = parse_routes(&routes, "inet");
        assert_eq!(parsed.len(), 2);
        assert!(parsed[0].default);
        assert_eq!(parsed[0].gateway.as_deref(), Some("192.168.8.1"));
        assert_eq!(parsed[1].destination, "192.168.8.0/24");
        assert_eq!(parsed[1].table.as_deref(), Some("main"));
    }

    #[test]
    fn parses_resolv_conf_and_ignores_comments() {
        let dns = parse_resolv(
            "# comment\nnameserver 127.0.0.53\nnameserver 1.1.1.1\nsearch lan local\n",
            "/etc/resolv.conf",
        );
        assert_eq!(dns.nameservers, ["127.0.0.53", "1.1.1.1"]);
        assert_eq!(dns.search, ["lan", "local"]);
        assert_eq!(dns.source, "/etc/resolv.conf");
    }

    #[test]
    fn reads_interface_attributes_from_sysfs_fixture() {
        let dir = std::env::temp_dir().join(format!("nas-network-{}", std::process::id()));
        let interface = dir.join("enp1s0");
        std::fs::create_dir_all(&interface).expect("目录");
        for (name, value) in [
            ("address", "aa:bb:cc:dd:ee:ff"),
            ("mtu", "1500"),
            ("operstate", "up"),
            ("carrier", "1"),
            ("speed", "1000"),
            ("duplex", "full"),
        ] {
            std::fs::write(interface.join(name), format!("{value}\n")).expect("写入");
        }
        let source = NetworkSource::new(&dir, dir.join("resolv.conf"), "/usr/bin/ip");
        let interfaces = source.interfaces().expect("读取网卡");
        assert_eq!(interfaces.len(), 1);
        assert_eq!(interfaces[0].name, "enp1s0");
        assert_eq!(interfaces[0].mtu, Some(1500));
        assert_eq!(interfaces[0].carrier, Some(true));
        assert_eq!(interfaces[0].speed_mbps, Some(1000));
        std::fs::remove_dir_all(&dir).expect("清理");
    }
}
