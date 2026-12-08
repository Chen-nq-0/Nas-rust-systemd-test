//! 窄权限特权助手：只接受强类型 RPC，不提供任意命令执行。

use std::{
    env, io,
    os::unix::fs::{FileTypeExt, PermissionsExt},
    path::{Path, PathBuf},
    process::ExitCode,
    time::Duration,
};

use nas_protocol::privd::{
    DEFAULT_PRIVD_SOCKET, MOUNT_ROOT, PRIVD_MAX_FRAME, PrivdErrorCode, PrivdRequest, PrivdResponse,
    decode_frame, encode_frame, valid_device_name, valid_filesystem, valid_mount_point,
    valid_unit_name,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    process::Command,
    signal::unix::{SignalKind, signal},
};
use tracing_subscriber::{EnvFilter, filter::LevelFilter};

mod command;
mod firewall;
mod network_config;
mod samba;
mod samba_config;

use command::run_command;

const SYSTEMCTL: &str = "/usr/bin/systemctl";
const SMARTCTL: &str = "/usr/bin/smartctl";
const MOUNT: &str = "/usr/bin/mount";
const UMOUNT: &str = "/usr/bin/umount";
const MOUNTS: &str = "/proc/self/mounts";
const JOURNALCTL: &str = "/usr/bin/journalctl";
const LOG_LINES: usize = 200;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const SMART_TIMEOUT: Duration = Duration::from_secs(10);
const MOUNT_TIMEOUT: Duration = Duration::from_secs(15);
const OUTPUT_LIMIT: usize = 4096;

#[derive(Debug)]
struct Config {
    socket: PathBuf,
    allowed_uid: u32,
    socket_gid: Option<u32>,
}

impl Config {
    fn from_env() -> Result<Self, Box<dyn std::error::Error>> {
        let socket = env::var("NAS_PRIVD_SOCKET")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from(DEFAULT_PRIVD_SOCKET));
        let allowed_uid = env::var("NAS_PRIVD_ALLOWED_UID")
            .map_err(|_| "缺少 NAS_PRIVD_ALLOWED_UID")?
            .parse::<u32>()
            .map_err(|_| "NAS_PRIVD_ALLOWED_UID 必须是数字 UID")?;
        let socket_gid = match env::var("NAS_PRIVD_SOCKET_GID") {
            Ok(value) => Some(
                value
                    .parse::<u32>()
                    .map_err(|_| "NAS_PRIVD_SOCKET_GID 必须是数字 GID")?,
            ),
            Err(env::VarError::NotPresent) => None,
            Err(error) => return Err(error.into()),
        };
        Ok(Self {
            socket,
            allowed_uid,
            socket_gid,
        })
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    if let Err(error) = init_logging() {
        eprintln!("无法初始化日志：{error}");
        return ExitCode::FAILURE;
    }
    if let Some(exit) = handle_subcommand().await {
        return exit;
    }
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(error = %error, "nas-privd 启动或运行失败");
            ExitCode::FAILURE
        }
    }
}

/// 自动回滚单元以 `nas-privd net-rollback <事务ID>` 调用自身；不启动监听。
async fn handle_subcommand() -> Option<ExitCode> {
    let mut args = env::args().skip(1);
    if args.next().as_deref() != Some("net-rollback") {
        return None;
    }
    let Some(transaction_id) = args.next() else {
        tracing::error!("net-rollback 缺少事务 ID");
        return Some(ExitCode::from(64));
    };
    Some(
        match network_config::rollback_if_pending(&transaction_id).await {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                tracing::error!(error, transaction_id, "网络自动回滚失败");
                ExitCode::FAILURE
            }
        },
    )
}

fn init_logging() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let directives = match env::var("RUST_LOG") {
        Ok(value) => value,
        Err(env::VarError::NotPresent) => String::new(),
        Err(error) => return Err(error.into()),
    };
    let filter = EnvFilter::builder()
        .with_default_directive(LevelFilter::INFO.into())
        .parse(directives)?;
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .json()
        .try_init()
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::from_env()?;
    prepare_socket_path(&config.socket)?;
    let listener = UnixListener::bind(&config.socket)?;
    let mut permissions = std::fs::metadata(&config.socket)?.permissions();
    permissions.set_mode(if config.socket_gid.is_some() {
        0o660
    } else {
        0o600
    });
    std::fs::set_permissions(&config.socket, permissions)?;
    if let Some(gid) = config.socket_gid {
        std::os::unix::fs::chown(&config.socket, None, Some(gid))?;
    }
    tracing::info!(
        socket = %config.socket.display(),
        allowed_uid = config.allowed_uid,
        version = env!("CARGO_PKG_VERSION"),
        "nas-privd 已就绪"
    );

    let mut terminate = signal(SignalKind::terminate())?;
    loop {
        tokio::select! {
            _ = terminate.recv() => break,
            result = tokio::signal::ctrl_c() => {
                if let Err(error) = result {
                    tracing::warn!(error = %error, "无法监听中断信号");
                }
                break;
            }
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                if let Err(error) = handle_connection(stream, config.allowed_uid).await {
                    tracing::warn!(error = %error, "处理特权请求失败");
                }
            }
        }
    }
    drop(listener);
    if let Err(error) = std::fs::remove_file(&config.socket) {
        tracing::warn!(error = %error, "无法清理 Unix Socket");
    }
    tracing::info!("nas-privd 已停止");
    Ok(())
}

fn prepare_socket_path(path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_socket() => std::fs::remove_file(path),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Socket 路径已存在且不是 Unix Socket",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

async fn handle_connection(mut stream: UnixStream, allowed_uid: u32) -> io::Result<()> {
    let credentials = stream.peer_cred()?;
    if credentials.uid() != allowed_uid {
        tracing::warn!(uid = credentials.uid(), "拒绝未授权对端");
        let response = PrivdResponse::Error {
            code: PrivdErrorCode::Unauthorized,
            message: "对端 UID 未被授权".to_owned(),
        };
        write_response(&mut stream, &response).await?;
        return Ok(());
    }
    let request = match tokio::time::timeout(REQUEST_TIMEOUT, read_request(&mut stream)).await {
        Ok(Ok(Some(request))) => request,
        Ok(Ok(None)) => return Ok(()),
        Ok(Err(message)) => {
            let response = PrivdResponse::Error {
                code: PrivdErrorCode::InvalidRequest,
                message,
            };
            write_response(&mut stream, &response).await?;
            return Ok(());
        }
        Err(_) => {
            tracing::warn!("读取特权请求超时");
            return Ok(());
        }
    };
    let response = handle_request(request).await;
    tokio::time::timeout(REQUEST_TIMEOUT, write_response(&mut stream, &response))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "写入特权响应超时"))?
}

async fn read_request(stream: &mut UnixStream) -> Result<Option<PrivdRequest>, String> {
    let mut length = [0u8; 4];
    match stream.read_exact(&mut length).await {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(format!("无法读取帧长度：{error}")),
    }
    let length = u32::from_be_bytes(length) as usize;
    if length == 0 || length > PRIVD_MAX_FRAME {
        return Err("帧长度不合法".to_owned());
    }
    let mut body = vec![0u8; length];
    stream
        .read_exact(&mut body)
        .await
        .map_err(|error| format!("无法读取请求体：{error}"))?;
    decode_frame(&body)
        .map(Some)
        .map_err(|_| "请求不是受支持的强类型 RPC".to_owned())
}

async fn write_response(stream: &mut UnixStream, response: &PrivdResponse) -> io::Result<()> {
    let frame = encode_frame(response).map_err(|error| {
        io::Error::new(io::ErrorKind::InvalidData, format!("无法编码响应：{error}"))
    })?;
    stream.write_all(&frame).await?;
    stream.flush().await
}

async fn handle_request(request: PrivdRequest) -> PrivdResponse {
    match request {
        PrivdRequest::Ping => PrivdResponse::Pong {
            version: env!("CARGO_PKG_VERSION").to_owned(),
        },
        PrivdRequest::ServiceStatus { unit } => service_status(&unit).await,
        PrivdRequest::Smart { device } => smart_health(&device).await,
        PrivdRequest::Mount {
            device,
            mount_point,
            filesystem,
        } => mount_device(&device, &mount_point, &filesystem).await,
        PrivdRequest::Unmount { mount_point } => unmount_device(&mount_point).await,
        PrivdRequest::LinuxUsers => samba::linux_users().await.unwrap_or_else(|error| error),
        PrivdRequest::CreateLinuxUser { name } => samba::create_user(&name)
            .await
            .unwrap_or_else(|error| error),
        PrivdRequest::SetLinuxUserLocked { name, locked } => samba::set_locked(&name, locked)
            .await
            .unwrap_or_else(|error| error),
        PrivdRequest::DeleteLinuxUser { name } => samba::delete_user(&name)
            .await
            .unwrap_or_else(|error| error),
        PrivdRequest::SetSambaPassword { name, password } => samba::set_password(&name, &password)
            .await
            .unwrap_or_else(|error| error),
        PrivdRequest::WriteShares { shares } => samba_config::write_shares(&shares).await,
        PrivdRequest::SambaStatus => samba::status().await,
        PrivdRequest::SambaLogs => samba::logs().await.unwrap_or_else(|error| error),
        PrivdRequest::CreateLinuxGroup { name } => samba::create_group(&name)
            .await
            .unwrap_or_else(|error| error),
        PrivdRequest::DeleteLinuxGroup { name } => samba::delete_group(&name)
            .await
            .unwrap_or_else(|error| error),
        PrivdRequest::SetLinuxGroups { name, groups } => samba::set_groups(&name, groups)
            .await
            .unwrap_or_else(|error| error),
        PrivdRequest::ShareAcl { path } => samba_config::share_acl(&path, None).await,
        PrivdRequest::SetShareAcl { path, entry } => {
            samba_config::share_acl(&path, Some(entry)).await
        }
        PrivdRequest::ServiceLogs { unit } => service_logs(&unit).await,
        PrivdRequest::FirewallRuleset => match firewall::ruleset().await {
            Ok((tables, rule_count, truncated)) => PrivdResponse::FirewallRuleset {
                tables,
                rule_count,
                truncated,
            },
            Err(message) => operation_failed(message),
        },
        PrivdRequest::NetworkConfigCheck {
            name,
            content,
            management_ip,
        } => match network_config::check(&name, &content, management_ip.as_deref()).await {
            Ok(check) => PrivdResponse::NetworkConfigChecked {
                interfaces: check.interfaces,
                blocked_reason: check.blocked_reason,
            },
            Err(error) => PrivdResponse::Error {
                code: error.code(),
                message: error.message().to_owned(),
            },
        },
        PrivdRequest::NetworkConfigApply {
            name,
            content,
            management_ip,
        } => match network_config::apply(&name, &content, management_ip.as_deref(), "nasd").await {
            Ok(applied) => PrivdResponse::NetworkConfigApplied {
                transaction_id: applied.transaction_id,
                name: applied.name,
                rollback_at: applied.rollback_at,
                interfaces: applied.interfaces,
            },
            Err(error) => PrivdResponse::Error {
                code: error.code(),
                message: error.message().to_owned(),
            },
        },
        PrivdRequest::NetworkConfigConfirm { transaction_id } => {
            match network_config::confirm(&transaction_id) {
                Ok(status) => phase_response(&transaction_id, status),
                Err(error) => PrivdResponse::Error {
                    code: error.code(),
                    message: error.message().to_owned(),
                },
            }
        }
        PrivdRequest::NetworkConfigRollback { transaction_id } => {
            match network_config::rollback(&transaction_id).await {
                Ok(status) => phase_response(&transaction_id, status),
                Err(error) => PrivdResponse::Error {
                    code: error.code(),
                    message: error.message().to_owned(),
                },
            }
        }
        PrivdRequest::NetworkConfigStatus { transaction_id } => {
            match network_config::status(&transaction_id) {
                Ok(Some(status)) => phase_response(&transaction_id, status),
                Ok(None) => PrivdResponse::Error {
                    code: PrivdErrorCode::TransactionNotFound,
                    message: "网络事务不存在或已过期。".to_owned(),
                },
                Err(error) => PrivdResponse::Error {
                    code: error.code(),
                    message: error.message().to_owned(),
                },
            }
        }
    }
}

/// 只读白名单服务的运行日志；固定参数、固定行数，按最新在前返回。
async fn service_logs(unit: &str) -> PrivdResponse {
    if !nas_protocol::SYSTEM_LOG_UNITS.contains(&unit) {
        return PrivdResponse::Error {
            code: PrivdErrorCode::InvalidRequest,
            message: "只允许读取 nasd.service 与 nas-privd.service 的日志。".to_owned(),
        };
    }
    let lines_arg = LOG_LINES.to_string();
    let output = match run_command(
        JOURNALCTL,
        &[
            "-u",
            unit,
            "-n",
            &lines_arg,
            "--no-pager",
            "--output=short-iso",
        ],
        None,
    )
    .await
    {
        Ok(output) => output,
        Err(error) => {
            tracing::warn!(error, unit, "journalctl 执行失败");
            return operation_failed(format!("journalctl 执行失败：{error}"));
        }
    };
    if !output.success {
        return operation_failed(format!(
            "journalctl 返回失败：{}",
            output.stderr.lines().next().unwrap_or("")
        ));
    }
    let mut lines: Vec<String> = output
        .stdout
        .lines()
        .map(|line| line.chars().take(400).collect())
        .collect();
    lines.reverse();
    lines.truncate(LOG_LINES);
    PrivdResponse::ServiceLogs {
        unit: unit.to_owned(),
        lines,
        truncated: output.stdout.len() >= 60 * 1024,
    }
}

fn phase_response(
    transaction_id: &str,
    status: network_config::TransactionStatus,
) -> PrivdResponse {
    PrivdResponse::NetworkConfigPhase {
        transaction_id: transaction_id.to_owned(),
        name: status.name,
        phase: status.phase,
        rollback_at: status.rollback_at,
        detail: status.detail,
    }
}

fn operation_failed(message: String) -> PrivdResponse {
    PrivdResponse::Error {
        code: PrivdErrorCode::OperationFailed,
        message,
    }
}

/// 通过固定路径的 smartctl 读取健康摘要。smartctl 权限不足时会返回带说明的结果。
async fn smart_health(device: &str) -> PrivdResponse {
    if !valid_device_name(device) {
        return PrivdResponse::Error {
            code: PrivdErrorCode::InvalidRequest,
            message: "设备名不合法".to_owned(),
        };
    }
    let output = tokio::time::timeout(
        SMART_TIMEOUT,
        Command::new(SMARTCTL)
            .args(["-j", "-H", "-i", "-A"])
            .arg(format!("/dev/{device}"))
            .kill_on_drop(true)
            .output(),
    )
    .await;
    let output = match output {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => {
            tracing::error!(error = %error, device, action = "storage.smart", "无法执行 smartctl");
            return PrivdResponse::Error {
                code: PrivdErrorCode::SmartFailed,
                message: "无法调用 smartctl".to_owned(),
            };
        }
        Err(_) => {
            tracing::error!(device, action = "storage.smart", "smartctl 查询超时");
            return PrivdResponse::Error {
                code: PrivdErrorCode::SmartFailed,
                message: "SMART 查询超时".to_owned(),
            };
        }
    };
    match nas_storage::parse_smart(device, &output.stdout, output.status.success()) {
        Ok(health) => {
            tracing::info!(
                device,
                action = "storage.smart",
                outcome = "success",
                "SMART 查询完成"
            );
            PrivdResponse::Smart { health }
        }
        Err(error) => {
            tracing::warn!(
                device,
                error = %error,
                action = "storage.smart",
                outcome = "failure",
                "无法解析 SMART 输出"
            );
            PrivdResponse::Error {
                code: PrivdErrorCode::SmartFailed,
                message: "无法解析 smartctl 输出".to_owned(),
            }
        }
    }
}

fn invalid_request(message: &str) -> PrivdResponse {
    PrivdResponse::Error {
        code: PrivdErrorCode::InvalidRequest,
        message: message.to_owned(),
    }
}

fn mount_failed(message: String) -> PrivdResponse {
    PrivdResponse::Error {
        code: PrivdErrorCode::MountFailed,
        message,
    }
}

/// 读取挂载表：每行前两列是源设备与挂载点。
fn current_mounts() -> Option<Vec<(String, String)>> {
    let data = std::fs::read_to_string(MOUNTS).ok()?;
    Some(
        data.lines()
            .filter_map(|line| {
                let mut fields = line.split_whitespace();
                Some((fields.next()?.to_owned(), fields.next()?.to_owned()))
            })
            .collect(),
    )
}

fn is_mounted(mount_point: &str) -> bool {
    current_mounts()
        .map(|mounts| mounts.iter().any(|(_, target)| target == mount_point))
        .unwrap_or(false)
}

fn output_detail(stderr: &[u8], status: std::process::ExitStatus) -> String {
    let text = String::from_utf8_lossy(stderr);
    let clipped: String = text.trim().chars().take(OUTPUT_LIMIT).collect();
    if clipped.is_empty() {
        format!("mount 退出码 {status}")
    } else {
        clipped
    }
}

/// 挂载失败后若挂载表里已经出现目标，就执行一次回滚卸载。
async fn rollback_if_mounted(mount_point: &str) {
    if !is_mounted(mount_point) {
        return;
    }
    let result = tokio::time::timeout(
        MOUNT_TIMEOUT,
        Command::new(UMOUNT)
            .arg(mount_point)
            .kill_on_drop(true)
            .output(),
    )
    .await;
    match result {
        Ok(Ok(output)) if output.status.success() => {
            tracing::warn!(
                mount_point,
                action = "storage.mount",
                "挂载未通过核对，已回滚卸载"
            );
        }
        Ok(Ok(output)) => {
            tracing::error!(
                mount_point,
                status = %output.status,
                action = "storage.mount",
                "回滚卸载失败，需要人工处理"
            );
        }
        Ok(Err(error)) => {
            tracing::error!(mount_point, error = %error, action = "storage.mount", "回滚卸载无法执行");
        }
        Err(_) => {
            tracing::error!(mount_point, action = "storage.mount", "回滚卸载超时");
        }
    }
}

/// 受控挂载：固定设备路径、固定挂载根目录、固定参数数组，失败自动回滚。
async fn mount_device(device: &str, mount_point: &str, filesystem: &str) -> PrivdResponse {
    if !valid_device_name(device) {
        return invalid_request("设备名不合法");
    }
    if !valid_mount_point(mount_point) {
        return invalid_request("挂载点必须是 /data/mnt/<名称>");
    }
    if !valid_filesystem(filesystem) {
        return invalid_request("文件系统类型不受支持");
    }
    let device_path = format!("/dev/{device}");
    let Ok(metadata) = std::fs::metadata(&device_path) else {
        return PrivdResponse::Error {
            code: PrivdErrorCode::DeviceNotFound,
            message: "块设备不存在".to_owned(),
        };
    };
    if !metadata.file_type().is_block_device() {
        return PrivdResponse::Error {
            code: PrivdErrorCode::DeviceNotFound,
            message: "目标不是块设备".to_owned(),
        };
    }
    if let Err(error) = std::fs::create_dir_all(MOUNT_ROOT) {
        tracing::error!(error = %error, action = "storage.mount", "无法创建挂载根目录");
        return mount_failed("无法创建挂载根目录".to_owned());
    }
    let target = Path::new(mount_point);
    match std::fs::symlink_metadata(target) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return invalid_request("挂载点已存在且不是目录"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if let Err(error) = std::fs::create_dir(target) {
                tracing::error!(error = %error, mount_point, action = "storage.mount", "无法创建挂载点");
                return mount_failed("无法创建挂载点".to_owned());
            }
        }
        Err(error) => {
            tracing::error!(error = %error, mount_point, action = "storage.mount", "无法检查挂载点");
            return mount_failed("无法检查挂载点".to_owned());
        }
    }
    let empty = match std::fs::read_dir(target) {
        Ok(mut entries) => entries.next().is_none(),
        Err(error) => {
            tracing::error!(error = %error, mount_point, action = "storage.mount", "无法读取挂载点");
            return mount_failed("无法读取挂载点".to_owned());
        }
    };
    if !empty {
        return mount_failed("挂载点非空，拒绝遮盖已有数据".to_owned());
    }
    let Some(mounts) = current_mounts() else {
        return mount_failed("无法读取挂载表".to_owned());
    };
    if mounts.iter().any(|(_, mounted)| mounted == mount_point) {
        return invalid_request("挂载点已有文件系统挂载");
    }
    if mounts.iter().any(|(source, _)| source == &device_path) {
        return invalid_request("设备已经挂载到其他位置");
    }

    let output = tokio::time::timeout(
        MOUNT_TIMEOUT,
        Command::new(MOUNT)
            .args(["-t", filesystem, "-o", "nosuid,nodev"])
            .arg(&device_path)
            .arg(mount_point)
            .kill_on_drop(true)
            .output(),
    )
    .await;
    let failure = match output {
        Ok(Ok(output)) if output.status.success() => None,
        Ok(Ok(output)) => Some(output_detail(&output.stderr, output.status)),
        Ok(Err(error)) => Some(format!("无法执行 mount：{error}")),
        Err(_) => Some("mount 超时".to_owned()),
    };
    if let Some(detail) = failure {
        rollback_if_mounted(mount_point).await;
        tracing::warn!(
            device,
            mount_point,
            filesystem,
            detail,
            action = "storage.mount",
            outcome = "failure",
            "挂载失败"
        );
        return mount_failed(format!("挂载失败：{detail}"));
    }
    if !is_mounted(mount_point) {
        rollback_if_mounted(mount_point).await;
        return mount_failed("挂载后核对失败，已回滚".to_owned());
    }
    tracing::info!(
        device,
        mount_point,
        filesystem,
        action = "storage.mount",
        outcome = "success",
        "挂载完成"
    );
    PrivdResponse::Mounted {
        device: device.to_owned(),
        mount_point: mount_point.to_owned(),
        filesystem: filesystem.to_owned(),
    }
}

/// 受控卸载：只允许卸载受控挂载点，不做惰性卸载。
async fn unmount_device(mount_point: &str) -> PrivdResponse {
    if !valid_mount_point(mount_point) {
        return invalid_request("挂载点必须是 /data/mnt/<名称>");
    }
    if !is_mounted(mount_point) {
        return PrivdResponse::Error {
            code: PrivdErrorCode::NotMounted,
            message: "挂载点当前未挂载".to_owned(),
        };
    }
    let output = tokio::time::timeout(
        MOUNT_TIMEOUT,
        Command::new(UMOUNT)
            .arg(mount_point)
            .kill_on_drop(true)
            .output(),
    )
    .await;
    let failure = match output {
        Ok(Ok(output)) if output.status.success() => None,
        Ok(Ok(output)) => Some(output_detail(&output.stderr, output.status)),
        Ok(Err(error)) => Some(format!("无法执行 umount：{error}")),
        Err(_) => Some("umount 超时".to_owned()),
    };
    if let Some(detail) = failure {
        tracing::warn!(
            mount_point,
            detail,
            action = "storage.unmount",
            outcome = "failure",
            "卸载失败"
        );
        return mount_failed(format!("卸载失败：{detail}"));
    }
    if is_mounted(mount_point) {
        return mount_failed("卸载后仍在挂载表中".to_owned());
    }
    tracing::info!(
        mount_point,
        action = "storage.unmount",
        outcome = "success",
        "卸载完成"
    );
    PrivdResponse::Unmounted {
        mount_point: mount_point.to_owned(),
    }
}

async fn service_status(unit: &str) -> PrivdResponse {
    if !valid_unit_name(unit) {
        return PrivdResponse::Error {
            code: PrivdErrorCode::InvalidRequest,
            message: "unit 名称不合法".to_owned(),
        };
    }
    let output = tokio::time::timeout(
        REQUEST_TIMEOUT,
        Command::new(SYSTEMCTL)
            .args([
                "show",
                "--no-pager",
                "--property=LoadState,ActiveState,SubState,UnitFileState",
                unit,
            ])
            .kill_on_drop(true)
            .output(),
    )
    .await;
    let output = match output {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => {
            tracing::error!(error = %error, unit, "无法执行 systemctl show");
            return PrivdResponse::Error {
                code: PrivdErrorCode::SystemdUnavailable,
                message: "无法调用 systemd".to_owned(),
            };
        }
        Err(_) => {
            tracing::error!(unit, "systemctl show 超时");
            return PrivdResponse::Error {
                code: PrivdErrorCode::SystemdUnavailable,
                message: "查询 systemd 超时".to_owned(),
            };
        }
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail: String = stderr.trim().chars().take(OUTPUT_LIMIT).collect();
        tracing::warn!(unit, status = %output.status, detail, "systemctl show 失败");
        return PrivdResponse::Error {
            code: PrivdErrorCode::SystemdUnavailable,
            message: "systemd 查询失败".to_owned(),
        };
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut load_state = String::new();
    let mut active_state = String::new();
    let mut sub_state = String::new();
    let mut unit_file_state = String::new();
    for line in stdout.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key {
            "LoadState" => load_state = value.to_owned(),
            "ActiveState" => active_state = value.to_owned(),
            "SubState" => sub_state = value.to_owned(),
            "UnitFileState" => unit_file_state = value.to_owned(),
            _ => {}
        }
    }
    if load_state == "not-found" {
        return PrivdResponse::Error {
            code: PrivdErrorCode::UnitNotFound,
            message: "systemd unit 不存在".to_owned(),
        };
    }
    PrivdResponse::ServiceStatus {
        unit: unit.to_owned(),
        active_state,
        sub_state,
        unit_file_state,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nas_protocol::ShareSpec;

    fn invalid_share() -> ShareSpec {
        ShareSpec {
            name: "global".to_owned(),
            path: "/etc".to_owned(),
            read_only: true,
            valid_users: Vec::new(),
            valid_groups: Vec::new(),
            create_mask: "0664".to_owned(),
            browseable: true,
        }
    }

    #[tokio::test]
    async fn m6_requests_are_validated_before_running_commands() {
        for request in [
            PrivdRequest::CreateLinuxUser {
                name: "root".to_owned(),
            },
            PrivdRequest::CreateLinuxUser {
                name: "Bad Name".to_owned(),
            },
            PrivdRequest::SetLinuxUserLocked {
                name: "-bad".to_owned(),
                locked: true,
            },
            PrivdRequest::DeleteLinuxUser {
                name: String::new(),
            },
            PrivdRequest::SetSambaPassword {
                name: "alice".to_owned(),
                password: "short".to_owned(),
            },
            PrivdRequest::SetSambaPassword {
                name: "alice".to_owned(),
                password: "line\nbreak-123".to_owned(),
            },
            PrivdRequest::WriteShares {
                shares: vec![invalid_share()],
            },
            PrivdRequest::NetworkConfigApply {
                name: "../etc/passwd".to_owned(),
                content: "[Match]\nName=lo\n[Network]\nDHCP=yes\n".to_owned(),
                management_ip: None,
            },
            PrivdRequest::NetworkConfigConfirm {
                transaction_id: "../state".to_owned(),
            },
            PrivdRequest::NetworkConfigRollback {
                transaction_id: "0123456789ABCDEF".to_owned(),
            },
            PrivdRequest::NetworkConfigStatus {
                transaction_id: String::new(),
            },
        ] {
            match handle_request(request).await {
                PrivdResponse::Error { code, .. } => {
                    assert_eq!(code, PrivdErrorCode::InvalidRequest)
                }
                other => panic!("意外响应：{other:?}"),
            }
        }
    }

    #[test]
    fn unit_names_reject_option_injection_and_whitespace() {
        assert!(valid_unit_name("ssh.service"));
        assert!(valid_unit_name("getty@tty1.service"));
        assert!(!valid_unit_name("--help"));
        assert!(!valid_unit_name("ssh service"));
        assert!(!valid_unit_name("ssh.service; reboot"));
        assert!(!valid_unit_name(""));
    }

    #[tokio::test]
    async fn mount_and_smart_requests_are_validated_before_running_commands() {
        for request in [
            PrivdRequest::Mount {
                device: "../sda".to_owned(),
                mount_point: "/data/mnt/a".to_owned(),
                filesystem: "xfs".to_owned(),
            },
            PrivdRequest::Mount {
                device: "sdb1".to_owned(),
                mount_point: "/etc".to_owned(),
                filesystem: "xfs".to_owned(),
            },
            PrivdRequest::Mount {
                device: "sdb1".to_owned(),
                mount_point: "/data/mnt/../escape".to_owned(),
                filesystem: "xfs".to_owned(),
            },
            PrivdRequest::Mount {
                device: "sdb1".to_owned(),
                mount_point: "/data/mnt/a".to_owned(),
                filesystem: "tmpfs".to_owned(),
            },
            PrivdRequest::Unmount {
                mount_point: "/".to_owned(),
            },
            PrivdRequest::Smart {
                device: "sda;reboot".to_owned(),
            },
        ] {
            match handle_request(request).await {
                PrivdResponse::Error { code, .. } => {
                    assert_eq!(code, PrivdErrorCode::InvalidRequest)
                }
                other => panic!("意外响应：{other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn ping_returns_version_and_invalid_unit_is_rejected() {
        assert_eq!(
            handle_request(PrivdRequest::Ping).await,
            PrivdResponse::Pong {
                version: env!("CARGO_PKG_VERSION").to_owned()
            }
        );
        match handle_request(PrivdRequest::ServiceStatus {
            unit: "-bad".to_owned(),
        })
        .await
        {
            PrivdResponse::Error { code, .. } => assert_eq!(code, PrivdErrorCode::InvalidRequest),
            other => panic!("意外响应：{other:?}"),
        }
    }
}
