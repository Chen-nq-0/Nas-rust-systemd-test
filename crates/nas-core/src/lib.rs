//! NAS 主服务的配置与共享领域类型。

use ipnet::IpNet;
use std::env::{self, VarError};
use std::net::{AddrParseError, IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::path::PathBuf;

use thiserror::Error;

const DEFAULT_LISTEN: SocketAddr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 8080));
const LISTEN_ENV: &str = "NASD_LISTEN";
const WEB_DIST_ENV: &str = "NASD_WEB_DIST";
const DB_PATH_ENV: &str = "NASD_DB_PATH";
const PRIVD_SOCKET_ENV: &str = "NASD_PRIVD_SOCKET";
const AUDIT_RETENTION_ENV: &str = "NASD_AUDIT_RETENTION_DAYS";
const DEFAULT_AUDIT_RETENTION_DAYS: u32 = 90;
const FILES_ROOT_ENV: &str = "NASD_FILES_ROOT";
const METRICS_INTERVAL_ENV: &str = "NASD_METRICS_INTERVAL_SECONDS";
const TRUSTED_PROXIES_ENV: &str = "NASD_TRUSTED_PROXIES";

#[derive(Debug)]
pub struct Config {
    pub listen: SocketAddr,
    pub web_dist: Option<PathBuf>,
    pub database: PathBuf,
    pub privd_socket: Option<PathBuf>,
    pub audit_retention_days: u32,
    /// 文件中心的共享根目录；未配置时不提供文件接口。
    pub files_root: Option<std::path::PathBuf>,
    pub metrics_interval: std::time::Duration,
    pub trusted_proxies: Vec<ipnet::IpNet>,
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("NASD_LISTEN 必须为有效的 IP 地址与端口")]
    Listen(#[from] AddrParseError),
    #[error("NASD_LISTEN 必须为 UTF-8")]
    ListenEncoding,
    #[error("{0} 必须为非空路径")]
    EmptyPath(&'static str),
    #[error("NASD_AUDIT_RETENTION_DAYS 必须为不小于 1 的整数")]
    AuditRetention,
    #[error("NASD_TRUSTED_PROXIES 必须为逗号分隔的 IP 地址或 CIDR 网段")]
    TrustedProxies,
    #[error("NASD_METRICS_INTERVAL_SECONDS 必须为 2 到 60 之间的整数")]
    MetricsInterval,
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        let listen = match env::var(LISTEN_ENV) {
            Ok(value) => value.parse()?,
            Err(VarError::NotPresent) => DEFAULT_LISTEN,
            Err(VarError::NotUnicode(_)) => return Err(ConfigError::ListenEncoding),
        };
        Ok(Self {
            listen,
            web_dist: optional_path(WEB_DIST_ENV)?,
            database: optional_path(DB_PATH_ENV)?
                .unwrap_or_else(|| PathBuf::from(".nasd/nasd.sqlite3")),
            privd_socket: optional_path(PRIVD_SOCKET_ENV)?,
            audit_retention_days: audit_retention_days()?,
            files_root: optional_path(FILES_ROOT_ENV)?,
            metrics_interval: metrics_interval()?,
            trusted_proxies: trusted_proxies()?,
        })
    }
}

fn audit_retention_days() -> Result<u32, ConfigError> {
    match env::var(AUDIT_RETENTION_ENV) {
        Ok(value) => match value.trim().parse::<u32>() {
            Ok(days) if days >= 1 => Ok(days),
            _ => Err(ConfigError::AuditRetention),
        },
        Err(VarError::NotPresent) => Ok(DEFAULT_AUDIT_RETENTION_DAYS),
        Err(VarError::NotUnicode(_)) => Err(ConfigError::AuditRetention),
    }
}

fn trusted_proxies() -> Result<Vec<ipnet::IpNet>, ConfigError> {
    match env::var(TRUSTED_PROXIES_ENV) {
        Ok(value) => {
            let mut proxies = Vec::new();
            for entry in value.split(',') {
                let entry = entry.trim();
                if entry.is_empty() {
                    continue;
                }
                // ipnet 不接受裸 IP，统一归一化为单主机网段。
                let net = entry
                    .parse()
                    .or_else(|_| entry.parse::<IpAddr>().map(IpNet::from))
                    .map_err(|_| ConfigError::TrustedProxies)?;
                proxies.push(net);
            }
            Ok(proxies)
        }
        Err(VarError::NotPresent) => Ok(Vec::new()),
        Err(VarError::NotUnicode(_)) => Err(ConfigError::TrustedProxies),
    }
}

fn optional_path(key: &'static str) -> Result<Option<PathBuf>, ConfigError> {
    match env::var_os(key) {
        Some(value) if value.is_empty() => Err(ConfigError::EmptyPath(key)),
        Some(value) => Ok(Some(PathBuf::from(value))),
        None => Ok(None),
    }
}

fn metrics_interval() -> Result<std::time::Duration, ConfigError> {
    let seconds: u64 = match env::var(METRICS_INTERVAL_ENV) {
        Ok(value) => value.parse().map_err(|_| ConfigError::MetricsInterval)?,
        Err(VarError::NotPresent) => 5,
        Err(VarError::NotUnicode(_)) => return Err(ConfigError::MetricsInterval),
    };
    if !(2..=60).contains(&seconds) {
        return Err(ConfigError::MetricsInterval);
    }
    Ok(std::time::Duration::from_secs(seconds))
}
