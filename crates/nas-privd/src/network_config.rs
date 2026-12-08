//! 受控 networkd 配置事务：备份、原子替换、重新加载、接口核对与自动回滚。
//!
//! 安全边界：
//! - 只允许 `.network` 候选文件，且文件名必须符合 `docs/NETWORK.md` 的受控规则；
//! - 只写 `/etc/systemd/network` 与独立的备份/状态目录，拒绝符号链接；
//! - 应用前备份旧文件与 sha256，写入同目录临时文件后原子重命名；
//! - reload/reconfigure 后最多等待 10 秒核对接口与静态地址，失败立即恢复；
//! - 通过独立于 nasd 的 systemd 短生命周期定时器在超时后自动恢复；
//! - 禁止修改承载管理会话、默认路由或 loopback 的接口。
//!
//! 测试模式（仅当设置 `NAS_NETWORK_TEST_ROOT` 时启用）把配置、备份与状态目录
//! 指向沙箱，并可用 `NAS_NETWORK_TEST_RELOAD` 替换 `networkctl`，用于在
//! network namespace 中做端到端验收；生产单元不会设置这些变量。

use std::{
    env, fs,
    io::{ErrorKind, Write},
    net::IpAddr,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use nas_protocol::{
    NetworkTransactionPhase,
    privd::{
        MAX_NETWORK_CONFIG_BYTES, NETWORK_ROLLBACK_SECONDS, PrivdErrorCode,
        valid_network_transaction_id,
    },
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::time::{Instant, sleep};

use crate::command::run_command;

const CONFIG_DIR: &str = "/etc/systemd/network";
const BACKUP_DIR: &str = "/var/lib/rust-nas/network-backup";
const STATE_DIR: &str = "/var/lib/rust-nas/network-transactions";
const NETWORKCTL: &str = "/usr/bin/networkctl";
const IP: &str = "/usr/bin/ip";
const SYSTEMD_RUN: &str = "/usr/bin/systemd-run";
const SYSTEMCTL: &str = "/usr/bin/systemctl";
const VERIFY_TIMEOUT: Duration = Duration::from_secs(10);
const VERIFY_INTERVAL: Duration = Duration::from_millis(300);

#[derive(Debug)]
pub enum NetError {
    /// 输入不合法或目标文件不可操作。
    Invalid(String),
    /// 安全策略拒绝：目标接口承载管理会话、默认路由或 loopback。
    Blocked(String),
    /// 已尝试应用但失败；调用方已恢复旧配置。
    Failed(String),
    /// 失败且无法确认旧配置是否恢复，需要人工检查。
    Uncertain(String),
}

impl NetError {
    pub fn code(&self) -> PrivdErrorCode {
        match self {
            Self::Invalid(_) | Self::Blocked(_) => PrivdErrorCode::InvalidRequest,
            Self::Failed(_) => PrivdErrorCode::OperationFailed,
            Self::Uncertain(_) => PrivdErrorCode::ApplyUncertain,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::Invalid(message)
            | Self::Blocked(message)
            | Self::Failed(message)
            | Self::Uncertain(message) => message,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Applied {
    pub transaction_id: String,
    pub name: String,
    pub rollback_at: i64,
    pub interfaces: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct TransactionStatus {
    pub name: String,
    pub phase: NetworkTransactionPhase,
    pub rollback_at: Option<i64>,
    pub detail: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Transaction {
    transaction_id: String,
    name: String,
    existed: bool,
    sha256_original: Option<String>,
    sha256_applied: String,
    backup_file: Option<String>,
    rollback_at: i64,
    phase: NetworkTransactionPhase,
    detail: Option<String>,
    interfaces: Vec<String>,
    created_at: i64,
    requested_by: Option<String>,
}

struct Paths {
    config_dir: PathBuf,
    backup_dir: PathBuf,
    state_dir: PathBuf,
    networkctl: PathBuf,
    systemctl: PathBuf,
    systemd_run: PathBuf,
    /// 测试模式下由脚本代替 networkctl，参数为 `reload` 或 `reconfigure <接口>`。
    test_reload: Option<PathBuf>,
    /// 沙箱变量需要在自动回滚单元中继续生效。
    passthrough_env: Vec<(String, String)>,
    rollback_seconds: u64,
}

impl Paths {
    fn detect() -> Self {
        let test_root = env::var_os("NAS_NETWORK_TEST_ROOT").map(PathBuf::from);
        let mut passthrough_env = Vec::new();
        for name in [
            "NAS_NETWORK_TEST_ROOT",
            "NAS_NETWORK_TEST_RELOAD",
            "NAS_NETWORK_TEST_ROLLBACK_SECS",
        ] {
            if let Ok(value) = env::var(name) {
                passthrough_env.push((name.to_owned(), value));
            }
        }
        let rollback_seconds = env::var("NAS_NETWORK_TEST_ROLLBACK_SECS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|value| (2..=600).contains(value))
            .unwrap_or(NETWORK_ROLLBACK_SECONDS);
        match test_root {
            Some(root) => Self {
                config_dir: root.join("etc/network"),
                backup_dir: root.join("backup"),
                state_dir: root.join("state"),
                networkctl: PathBuf::from(NETWORKCTL),
                systemctl: env::var_os("NAS_NETWORK_TEST_SYSTEMCTL")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from(SYSTEMCTL)),
                systemd_run: env::var_os("NAS_NETWORK_TEST_SYSTEMD_RUN")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from(SYSTEMD_RUN)),
                test_reload: env::var_os("NAS_NETWORK_TEST_RELOAD").map(PathBuf::from),
                passthrough_env,
                rollback_seconds,
            },
            None => Self {
                config_dir: PathBuf::from(CONFIG_DIR),
                backup_dir: PathBuf::from(BACKUP_DIR),
                state_dir: PathBuf::from(STATE_DIR),
                networkctl: PathBuf::from(NETWORKCTL),
                systemctl: PathBuf::from(SYSTEMCTL),
                systemd_run: PathBuf::from(SYSTEMD_RUN),
                test_reload: None,
                passthrough_env,
                rollback_seconds: NETWORK_ROLLBACK_SECONDS,
            },
        }
    }

    async fn reload(&self) -> Result<(), String> {
        let output = match &self.test_reload {
            Some(script) => run_command(&script.to_string_lossy(), &["reload"], None).await?,
            None => run_command(&self.networkctl.to_string_lossy(), &["reload"], None).await?,
        };
        if output.success {
            Ok(())
        } else {
            Err(first_line(&output.stderr, "networkctl reload 失败"))
        }
    }

    async fn reconfigure(&self, interface: &str) -> Result<(), String> {
        let output = match &self.test_reload {
            Some(script) => {
                run_command(&script.to_string_lossy(), &["reconfigure", interface], None).await?
            }
            None => {
                run_command(
                    &self.networkctl.to_string_lossy(),
                    &["reconfigure", interface],
                    None,
                )
                .await?
            }
        };
        if output.success {
            Ok(())
        } else {
            Err(first_line(&output.stderr, "networkctl reconfigure 失败"))
        }
    }
}

fn first_line(value: &str, fallback: &str) -> String {
    let line = value.lines().next().unwrap_or("").trim();
    if line.is_empty() {
        fallback.to_owned()
    } else {
        line.chars().take(200).collect()
    }
}

pub struct Check {
    pub interfaces: Vec<String>,
    pub blocked_reason: Option<String>,
}

/// 只读检查候选：验证内容、匹配现有接口并判定受保护接口。
pub async fn check(
    name: &str,
    content: &str,
    management_ip: Option<&str>,
) -> Result<Check, NetError> {
    if !name.ends_with(".network") {
        return Err(NetError::Invalid(
            "第一阶段只允许使用 .network 候选文件。".to_owned(),
        ));
    }
    let parsed =
        nas_network::networkd::validate_candidate(name, content).map_err(NetError::Invalid)?;
    if content.len() > MAX_NETWORK_CONFIG_BYTES {
        return Err(NetError::Invalid("候选配置超过大小上限。".to_owned()));
    }
    let interfaces = list_interfaces().map_err(NetError::Failed)?;
    let matched = nas_network::networkd::matched_interfaces(&parsed.match_names, &interfaces);
    if matched.is_empty() {
        return Err(NetError::Invalid(format!(
            "候选配置没有匹配到任何现有接口（模式：{}）。",
            parsed.match_names.join(", ")
        )));
    }
    let protected = protected_interfaces(management_ip).await?;
    let hits: Vec<&String> = matched
        .iter()
        .filter(|interface| protected.contains(interface))
        .collect();
    let blocked_reason = (!hits.is_empty()).then(|| {
        let names: Vec<&str> = hits.iter().map(|name| name.as_str()).collect();
        format!(
            "目标接口 {} 承载管理会话、默认路由或 loopback，拒绝变更。",
            names.join(", ")
        )
    });
    Ok(Check {
        interfaces: matched,
        blocked_reason,
    })
}

pub async fn apply(
    name: &str,
    content: &str,
    management_ip: Option<&str>,
    requested_by: &str,
) -> Result<Applied, NetError> {
    let check = check(name, content, management_ip).await?;
    if let Some(reason) = check.blocked_reason {
        return Err(NetError::Blocked(reason));
    }
    let parsed =
        nas_network::networkd::validate_candidate(name, content).map_err(NetError::Invalid)?;
    let matched = check.interfaces;

    let paths = Paths::detect();
    ensure_dir(&paths.backup_dir).map_err(NetError::Failed)?;
    ensure_dir(&paths.state_dir).map_err(NetError::Failed)?;
    // 配置目录可能已存在（生产为 /etc/systemd/network）。不能收紧其权限，
    // 否则以 systemd-network 身份读取配置的 networkd 会失去访问权限。
    fs::create_dir_all(&paths.config_dir).map_err(|error| {
        NetError::Failed(format!(
            "无法创建配置目录 {}：{error}",
            paths.config_dir.display()
        ))
    })?;

    let target = paths.config_dir.join(name);
    if let Ok(metadata) = fs::symlink_metadata(&target) {
        if metadata.file_type().is_symlink() {
            return Err(NetError::Invalid(
                "目标文件是符号链接，拒绝修改。".to_owned(),
            ));
        }
        if !metadata.file_type().is_file() {
            return Err(NetError::Invalid("目标不是普通文件，拒绝修改。".to_owned()));
        }
    }

    let transaction_id = new_transaction_id().map_err(NetError::Failed)?;
    let original = read_original(&target).map_err(NetError::Failed)?;
    let backup_file = if let Some(bytes) = &original {
        let directory = paths.backup_dir.join(&transaction_id);
        fs::create_dir_all(&directory)
            .and_then(|_| fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)))
            .map_err(|error| NetError::Failed(format!("无法创建备份目录：{error}")))?;
        let path = directory.join(name);
        write_file(&path, bytes, 0o600)
            .map_err(|error| NetError::Failed(format!("无法写入备份：{error}")))?;
        Some(name.to_owned())
    } else {
        None
    };
    let rollback_at = now() + paths.rollback_seconds as i64;
    let mut transaction = Transaction {
        transaction_id: transaction_id.clone(),
        name: name.to_owned(),
        existed: original.is_some(),
        sha256_original: original
            .as_ref()
            .map(|bytes| hex::encode(Sha256::digest(bytes))),
        sha256_applied: hex::encode(Sha256::digest(content.as_bytes())),
        backup_file,
        rollback_at,
        phase: NetworkTransactionPhase::Pending,
        detail: None,
        interfaces: matched.clone(),
        created_at: now(),
        requested_by: (!requested_by.is_empty()).then(|| requested_by.to_owned()),
    };
    save_state(&paths, &transaction).map_err(NetError::Failed)?;

    tracing::info!(
        action = "network.apply",
        transaction_id = %transaction_id,
        name,
        interfaces = %matched.join(","),
        "开始应用 networkd 候选配置"
    );

    if let Err(error) = write_atomic(
        &paths.config_dir,
        &target,
        content.as_bytes(),
        &transaction_id,
    ) {
        let _ = restore(&paths, &transaction);
        transaction.phase = NetworkTransactionPhase::RolledBack;
        transaction.detail = Some(format!("写入候选失败，已恢复旧配置：{error}"));
        let _ = save_state(&paths, &transaction);
        return Err(NetError::Failed(format!(
            "写入候选失败，已恢复旧配置：{error}"
        )));
    }

    match settle(&paths, &parsed, name, &matched).await {
        Ok(()) => {}
        Err(reason) => {
            let restored = restore(&paths, &transaction);
            if restored.is_ok() {
                // 恢复后必须让 networkd 重新读取旧配置并重建接口。
                let _ = reload_and_reconfigure(&paths, &transaction.interfaces).await;
            }
            match restored {
                Ok(()) => {
                    transaction.phase = NetworkTransactionPhase::RolledBack;
                    transaction.detail = Some(format!("候选校验失败，已恢复旧配置：{reason}"));
                    let _ = save_state(&paths, &transaction);
                    return Err(NetError::Failed(format!(
                        "候选配置未通过接口核对，已恢复旧配置：{reason}"
                    )));
                }
                Err(error) => {
                    transaction.phase = NetworkTransactionPhase::Failed;
                    transaction.detail = Some(format!(
                        "候选校验失败（{reason}），恢复旧配置也失败（{error}），需要人工检查。"
                    ));
                    let _ = save_state(&paths, &transaction);
                    return Err(NetError::Uncertain(
                        "候选校验失败且无法确认旧配置已恢复，请立即通过 SSH 检查网络。".to_owned(),
                    ));
                }
            }
        }
    }

    if let Err(error) = start_rollback_timer(&paths, &transaction).await {
        let restored = restore(&paths, &transaction);
        let _ = paths.reload().await;
        match restored {
            Ok(()) => {
                transaction.phase = NetworkTransactionPhase::RolledBack;
                transaction.detail = Some(format!("无法启动自动回滚定时器，已恢复：{error}"));
                let _ = save_state(&paths, &transaction);
                Err(NetError::Failed(format!(
                    "无法启动自动回滚定时器，已恢复旧配置：{error}"
                )))
            }
            Err(restore_error) => {
                transaction.phase = NetworkTransactionPhase::Failed;
                transaction.detail = Some(format!(
                    "无法启动自动回滚定时器（{error}），恢复旧配置失败（{restore_error}）。"
                ));
                let _ = save_state(&paths, &transaction);
                Err(NetError::Uncertain(
                    "无法启动自动回滚定时器，且恢复旧配置失败，请立即通过 SSH 检查网络。"
                        .to_owned(),
                ))
            }
        }
    } else {
        tracing::info!(
            action = "network.apply",
            transaction_id = %transaction_id,
            name,
            rollback_at,
            "候选配置已应用，等待管理员确认"
        );
        Ok(Applied {
            transaction_id,
            name: name.to_owned(),
            rollback_at,
            interfaces: matched,
        })
    }
}

/// 管理员确认：标记事务并取消自动回滚定时器。
pub fn confirm(transaction_id: &str) -> Result<TransactionStatus, NetError> {
    if !valid_network_transaction_id(transaction_id) {
        return Err(NetError::Invalid("事务 ID 不合法。".to_owned()));
    }
    let paths = Paths::detect();
    let Some(mut transaction) = load_state(&paths, transaction_id)? else {
        return Err(NetError::Invalid("网络事务不存在或已过期。".to_owned()));
    };
    match transaction.phase {
        NetworkTransactionPhase::Pending => {
            transaction.phase = NetworkTransactionPhase::Confirmed;
            transaction.detail = Some("管理员已确认网络连接正常，变更已提交。".to_owned());
            save_state(&paths, &transaction).map_err(NetError::Failed)?;
            stop_timer(&paths, transaction_id);
            tracing::info!(
                action = "network.confirm",
                transaction_id,
                name = %transaction.name,
                "网络变更已确认"
            );
        }
        NetworkTransactionPhase::Confirmed => {}
        other => {
            return Err(NetError::Failed(format!(
                "事务已经是 {} 状态，无法确认。",
                other.as_str()
            )));
        }
    }
    Ok(status_of(&transaction))
}

/// 立即回滚尚未提交的事务。
pub async fn rollback(transaction_id: &str) -> Result<TransactionStatus, NetError> {
    if !valid_network_transaction_id(transaction_id) {
        return Err(NetError::Invalid("事务 ID 不合法。".to_owned()));
    }
    let paths = Paths::detect();
    let Some(mut transaction) = load_state(&paths, transaction_id)? else {
        return Err(NetError::Invalid("网络事务不存在或已过期。".to_owned()));
    };
    match transaction.phase {
        NetworkTransactionPhase::Pending => {
            restore_and_reload(&paths, &mut transaction, "管理员立即回滚").await?;
            Ok(status_of(&transaction))
        }
        NetworkTransactionPhase::RolledBack | NetworkTransactionPhase::Failed => {
            Ok(status_of(&transaction))
        }
        NetworkTransactionPhase::Confirmed => Err(NetError::Failed(
            "变更已确认提交，不能按事务回滚；如需撤销请创建新的候选配置。".to_owned(),
        )),
        NetworkTransactionPhase::Unknown => Err(NetError::Failed("事务状态未知。".to_owned())),
    }
}

/// 查询事务状态；`Ok(None)` 表示找不到。
pub fn status(transaction_id: &str) -> Result<Option<TransactionStatus>, NetError> {
    if !valid_network_transaction_id(transaction_id) {
        return Err(NetError::Invalid("事务 ID 不合法。".to_owned()));
    }
    let paths = Paths::detect();
    Ok(load_state(&paths, transaction_id)?.map(|transaction| status_of(&transaction)))
}

/// 由 systemd 定时器调用的自动回滚入口：确认标记存在时什么都不做。
pub async fn rollback_if_pending(transaction_id: &str) -> Result<(), String> {
    if !valid_network_transaction_id(transaction_id) {
        return Err("事务 ID 不合法".to_owned());
    }
    let paths = Paths::detect();
    let Some(mut transaction) =
        load_state(&paths, transaction_id).map_err(|error| error.message().to_owned())?
    else {
        return Ok(());
    };
    if transaction.phase != NetworkTransactionPhase::Pending {
        return Ok(());
    }
    match restore_and_reload(&paths, &mut transaction, "120 秒内未确认，自动回滚").await {
        Ok(()) => {
            tracing::warn!(
                action = "network.rollback",
                transaction_id,
                name = %transaction.name,
                "网络变更超时未确认，已自动恢复旧配置"
            );
            Ok(())
        }
        Err(error) => {
            tracing::error!(
                action = "network.rollback",
                transaction_id,
                name = %transaction.name,
                detail = error.message(),
                "自动回滚失败"
            );
            Err(error.message().to_owned())
        }
    }
}

async fn restore_and_reload(
    paths: &Paths,
    transaction: &mut Transaction,
    detail: &str,
) -> Result<(), NetError> {
    let restored = restore(paths, transaction);
    let reloaded = reload_and_reconfigure(paths, &transaction.interfaces).await;
    match (restored, reloaded) {
        (Ok(()), Ok(())) => {
            transaction.phase = NetworkTransactionPhase::RolledBack;
            transaction.detail = Some(detail.to_owned());
            save_state(paths, transaction).map_err(NetError::Failed)?;
            stop_timer(paths, &transaction.transaction_id);
            Ok(())
        }
        (restore_result, reload_result) => {
            let restore_note = match restore_result {
                Ok(()) => "已恢复旧文件".to_owned(),
                Err(error) => format!("恢复文件失败：{error}"),
            };
            let reload_note = match reload_result {
                Ok(()) => "已重新加载".to_owned(),
                Err(error) => format!("重新加载失败：{error}"),
            };
            transaction.phase = NetworkTransactionPhase::Failed;
            transaction.detail = Some(format!("回滚异常：{restore_note}；{reload_note}"));
            let _ = save_state(paths, transaction);
            Err(NetError::Uncertain(format!(
                "回滚未完成：{restore_note}；{reload_note}"
            )))
        }
    }
}

fn status_of(transaction: &Transaction) -> TransactionStatus {
    TransactionStatus {
        name: transaction.name.clone(),
        phase: transaction.phase,
        rollback_at: Some(transaction.rollback_at),
        detail: transaction.detail.clone(),
    }
}

async fn protected_interfaces(management_ip: Option<&str>) -> Result<Vec<String>, NetError> {
    let mut protected = vec!["lo".to_owned()];
    for args in [
        vec!["-j", "route", "show", "default"],
        vec!["-j", "-6", "route", "show", "default"],
    ] {
        let value = run_ip(&args).await?;
        if let Some(entries) = value.as_array() {
            for entry in entries {
                if let Some(device) = entry.get("dev").and_then(serde_json::Value::as_str) {
                    protected.push(device.to_owned());
                }
            }
        }
    }
    if let Some(ip) = management_ip {
        let address: IpAddr = ip
            .parse()
            .map_err(|_| NetError::Invalid("管理会话 IP 不合法。".to_owned()))?;
        let value = run_ip(&["-j", "route", "get", &address.to_string()])
            .await
            .map_err(|error| {
                NetError::Failed(format!(
                    "无法确认管理会话所在接口，拒绝变更：{}",
                    error.message()
                ))
            })?;
        if let Some(entries) = value.as_array() {
            for entry in entries {
                if let Some(device) = entry.get("dev").and_then(serde_json::Value::as_str) {
                    protected.push(device.to_owned());
                }
            }
        }
    }
    protected.sort();
    protected.dedup();
    Ok(protected)
}

async fn run_ip(args: &[&str]) -> Result<serde_json::Value, NetError> {
    let output = run_command(IP, args, None)
        .await
        .map_err(NetError::Failed)?;
    if !output.success {
        return Err(NetError::Failed(format!(
            "ip {} 失败：{}",
            args.join(" "),
            first_line(&output.stderr, "未知错误")
        )));
    }
    serde_json::from_str(&output.stdout)
        .map_err(|_| NetError::Failed("无法解析 ip JSON 输出。".to_owned()))
}

async fn settle(
    paths: &Paths,
    parsed: &nas_network::networkd::ParsedNetworkFile,
    name: &str,
    interfaces: &[String],
) -> Result<(), String> {
    paths
        .reload()
        .await
        .map_err(|error| format!("networkctl reload 失败（{error}）"))?;
    for interface in interfaces {
        // 目标接口可能由手工命令创建，networkctl 不管理它时 reconfigure 会失败；
        // 以随后的内核状态核对为准。
        if let Err(error) = paths.reconfigure(interface).await {
            tracing::warn!(
                interface,
                error,
                name,
                "networkctl reconfigure 失败，继续核对内核状态"
            );
        }
    }
    let deadline = Instant::now() + VERIFY_TIMEOUT;
    loop {
        match verify_interfaces(parsed, interfaces).await {
            Ok(()) => return Ok(()),
            Err(reason) => {
                if Instant::now() >= deadline {
                    return Err(reason);
                }
                sleep(VERIFY_INTERVAL).await;
            }
        }
    }
}

async fn verify_interfaces(
    parsed: &nas_network::networkd::ParsedNetworkFile,
    interfaces: &[String],
) -> Result<(), String> {
    for interface in interfaces {
        let value = run_ip(&["-j", "address", "show", "dev", interface])
            .await
            .map_err(|error| error.message().to_owned())?;
        let Some(entries) = value.as_array() else {
            return Err(format!("接口 {interface} 的地址信息不可读。"));
        };
        let Some(entry) = entries.first() else {
            return Err(format!("接口 {interface} 不存在。"));
        };
        let Some(addresses) = entry.get("addr_info").and_then(serde_json::Value::as_array) else {
            return Err(format!("接口 {interface} 没有地址信息。"));
        };
        for expected in &parsed.addresses {
            let Some((address, prefix)) = expected.split_once('/') else {
                continue;
            };
            let present = addresses.iter().any(|entry| {
                entry.get("local").and_then(serde_json::Value::as_str) == Some(address)
                    && entry.get("prefixlen").and_then(serde_json::Value::as_u64)
                        == prefix.parse::<u64>().ok()
            });
            if !present {
                return Err(format!(
                    "接口 {interface} 未出现候选地址 {expected}（可能被 networkd 拒绝或地址冲突）。"
                ));
            }
        }
    }
    Ok(())
}

fn list_interfaces() -> Result<Vec<String>, String> {
    let entries =
        fs::read_dir("/sys/class/net").map_err(|error| format!("无法读取网卡列表：{error}"))?;
    let mut interfaces = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.is_empty() && !name.contains('/') {
            interfaces.push(name);
        }
    }
    interfaces.sort();
    Ok(interfaces)
}

fn read_original(target: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::read(target) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("无法读取原配置文件：{error}")),
    }
}

fn restore(paths: &Paths, transaction: &Transaction) -> Result<(), String> {
    let target = paths.config_dir.join(&transaction.name);
    if transaction.existed {
        let Some(backup_file) = &transaction.backup_file else {
            return Err("事务缺少备份文件名。".to_owned());
        };
        let backup = paths
            .backup_dir
            .join(&transaction.transaction_id)
            .join(backup_file);
        let bytes = fs::read(&backup).map_err(|error| format!("无法读取备份：{error}"))?;
        write_atomic(
            &paths.config_dir,
            &target,
            &bytes,
            &transaction.transaction_id,
        )
    } else {
        match fs::remove_file(&target) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!("无法删除候选文件：{error}")),
        }
    }
}

/// networkctl reload 只重新读取配置；已经存在的接口需要 reconfigure 才会按新配置重建。
async fn reload_and_reconfigure(paths: &Paths, interfaces: &[String]) -> Result<(), String> {
    paths.reload().await?;
    for interface in interfaces {
        if let Err(error) = paths.reconfigure(interface).await {
            tracing::warn!(interface, error, "恢复旧配置后 reconfigure 失败");
        }
    }
    Ok(())
}

async fn start_rollback_timer(paths: &Paths, transaction: &Transaction) -> Result<(), String> {
    let executable = env::current_exe().map_err(|error| format!("无法定位 nas-privd：{error}"))?;
    let unit = format!("nas-netrollback-{}", transaction.transaction_id);
    let mut args: Vec<String> = vec![
        "--quiet".to_owned(),
        "--collect".to_owned(),
        format!("--unit={unit}"),
        format!("--on-active={}s", paths.rollback_seconds),
        "--description=Rust NAS 网络配置自动回滚".to_owned(),
    ];
    for (name, value) in &paths.passthrough_env {
        args.push(format!("--setenv={name}={value}"));
    }
    args.push(executable.to_string_lossy().into_owned());
    args.push("net-rollback".to_owned());
    args.push(transaction.transaction_id.clone());
    let borrowed: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = run_command(&paths.systemd_run.to_string_lossy(), &borrowed, None).await?;
    if output.success {
        Ok(())
    } else {
        Err(first_line(&output.stderr, "systemd-run 失败"))
    }
}

fn stop_timer(paths: &Paths, transaction_id: &str) {
    let unit = format!("nas-netrollback-{transaction_id}.timer");
    let systemctl = paths.systemctl.to_string_lossy().into_owned();
    // 同步尽力而为：失败不影响确认语义，超时后的回滚进程会复核确认标记。
    if let Err(error) = std::process::Command::new(systemctl)
        .args(["stop", &unit])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
    {
        tracing::warn!(unit, error = %error, "无法停止自动回滚定时器");
    }
}

fn load_state(paths: &Paths, transaction_id: &str) -> Result<Option<Transaction>, NetError> {
    let path = paths.state_dir.join(format!("{transaction_id}.json"));
    match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| NetError::Uncertain("事务状态文件已损坏，需要人工检查。".to_owned())),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(NetError::Failed(format!("无法读取事务状态：{error}"))),
    }
}

fn save_state(paths: &Paths, transaction: &Transaction) -> Result<(), String> {
    let path = paths
        .state_dir
        .join(format!("{}.json", transaction.transaction_id));
    let tmp = paths
        .state_dir
        .join(format!(".{}.json.tmp", transaction.transaction_id));
    let body =
        serde_json::to_vec(transaction).map_err(|error| format!("无法序列化事务状态：{error}"))?;
    write_file(&tmp, &body, 0o600).map_err(|error| format!("无法写入事务状态：{error}"))?;
    fs::rename(&tmp, &path).map_err(|error| format!("无法提交事务状态：{error}"))
}

fn ensure_dir(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path)
        .map_err(|error| format!("无法创建目录 {}：{error}", path.display()))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
        .map_err(|error| format!("无法设置目录权限 {}：{error}", path.display()))
}

fn write_file(path: &Path, bytes: &[u8], mode: u32) -> std::io::Result<()> {
    let mut file = fs::File::create(path)?;
    file.set_permissions(fs::Permissions::from_mode(mode))?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn write_atomic(
    dir: &Path,
    target: &Path,
    bytes: &[u8],
    transaction_id: &str,
) -> Result<(), String> {
    let file_name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .ok_or_else(|| "目标文件名缺失".to_owned())?;
    let tmp = dir.join(format!(".{file_name}.nas-tmp-{transaction_id}"));
    let result = write_file(&tmp, bytes, 0o644).and_then(|()| fs::rename(&tmp, target));
    if let Err(error) = result {
        let _ = fs::remove_file(&tmp);
        return Err(format!("原子写入失败：{error}"));
    }
    if let Ok(directory) = fs::File::open(dir) {
        let _ = directory.sync_all();
    }
    Ok(())
}

fn new_transaction_id() -> Result<String, String> {
    let mut bytes = [0u8; 8];
    use std::io::Read;
    if let Ok(mut file) = fs::File::open("/dev/urandom")
        && file.read_exact(&mut bytes).is_ok()
    {
        return Ok(hex::encode(bytes));
    }
    let seed = format!("{}:{}:{}", now(), std::process::id(), now_nanos());
    Ok(hex::encode(&Sha256::digest(seed.as_bytes())[..8]))
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

fn now_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nas_protocol::privd::valid_network_config_name;

    #[test]
    fn transaction_ids_are_strictly_hex() {
        for _ in 0..8 {
            let id = new_transaction_id().expect("事务 ID");
            assert!(valid_network_transaction_id(&id), "{id}");
        }
    }

    #[test]
    fn atomic_write_replaces_existing_file_and_cleans_temp_names() {
        let root = std::env::temp_dir().join(format!("nas-netcfg-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("目录");
        let target = root.join("20-wired.network");
        std::fs::write(&target, "old").expect("写入");
        write_atomic(&root, &target, b"new", "0123456789abcdef").expect("原子写入");
        assert_eq!(std::fs::read_to_string(&target).expect("读取"), "new");
        assert!(
            std::fs::read_dir(&root)
                .expect("目录")
                .flatten()
                .all(|entry| !entry.file_name().to_string_lossy().contains(".nas-tmp-"))
        );
        std::fs::remove_dir_all(&root).expect("清理");
    }

    #[test]
    fn safe_names_never_escape_the_config_dir() {
        for name in ["../x.network", "20-wired.network", "/etc/passwd"] {
            assert_eq!(
                valid_network_config_name(name),
                matches!(name, "20-wired.network")
            );
        }
    }
}
