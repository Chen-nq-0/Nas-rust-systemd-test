//! 窄权限特权助手：只接受强类型 RPC，不提供任意命令执行。

use std::{
    env, io,
    os::unix::fs::{FileTypeExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{ExitCode, Stdio},
    time::Duration,
};

use nas_protocol::privd::{
    DEFAULT_PRIVD_SOCKET, MOUNT_ROOT, PRIVD_MAX_FRAME, PrivdErrorCode, PrivdRequest, PrivdResponse,
    decode_frame, encode_frame, valid_device_name, valid_filesystem, valid_mount_point,
    valid_unit_name,
};
use nas_protocol::{LinuxUserStatus, ShareSpec};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    process::Command,
    signal::unix::{SignalKind, signal},
};
use tracing_subscriber::{EnvFilter, filter::LevelFilter};

const SYSTEMCTL: &str = "/usr/bin/systemctl";
const SMARTCTL: &str = "/usr/bin/smartctl";
const USERADD: &str = "/usr/bin/useradd";
const USERMOD: &str = "/usr/bin/usermod";
const USERDEL: &str = "/usr/bin/userdel";
const SMBPASSWD: &str = "/usr/bin/smbpasswd";
const PDBEDIT: &str = "/usr/bin/pdbedit";
const TESTPARM: &str = "/usr/bin/testparm";
const SMBCONTROL: &str = "/usr/bin/smbcontrol";
const SAMBA_CONFIG: &str = "/etc/samba/rust-nas.conf";
const SAMBA_CONFIG_BACKUP: &str = "/etc/samba/rust-nas.conf.bak";
const PASSWD: &str = "/etc/passwd";
const SHADOW: &str = "/etc/shadow";
const COMMAND_TIMEOUT: Duration = Duration::from_secs(10);
const MOUNT: &str = "/usr/bin/mount";
const UMOUNT: &str = "/usr/bin/umount";
const MOUNTS: &str = "/proc/self/mounts";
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
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(error = %error, "nas-privd 启动或运行失败");
            ExitCode::FAILURE
        }
    }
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
    write_response(&mut stream, &response).await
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
        PrivdRequest::LinuxUsers => linux_users().await,
        PrivdRequest::CreateLinuxUser { name } => create_linux_user(&name).await,
        PrivdRequest::SetLinuxUserLocked { name, locked } => {
            set_linux_user_locked(&name, locked).await
        }
        PrivdRequest::DeleteLinuxUser { name } => delete_linux_user(&name).await,
        PrivdRequest::SetSambaPassword { name, password } => {
            set_samba_password(&name, &password).await
        }
        PrivdRequest::WriteShares { shares } => write_shares(&shares).await,
        PrivdRequest::SambaStatus => samba_status().await,
    }
}

struct CommandOutput {
    success: bool,
    stdout: String,
    stderr: String,
}

/// 固定可执行文件与参数数组，统一超时与输出上限；超时会杀掉子进程。
async fn run_command(
    program: &str,
    args: &[&str],
    input: Option<&str>,
) -> Result<CommandOutput, String> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if input.is_some() {
        command.stdin(Stdio::piped());
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("无法执行 {program}：{error}"))?;
    if let Some(input) = input {
        let Some(mut stdin) = child.stdin.take() else {
            return Err("无法写入标准输入".to_owned());
        };
        stdin
            .write_all(input.as_bytes())
            .await
            .map_err(|error| format!("无法写入标准输入：{error}"))?;
    }
    let output = tokio::time::timeout(COMMAND_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| format!("{program} 执行超时"))?
        .map_err(|error| format!("无法等待 {program}：{error}"))?;
    Ok(CommandOutput {
        success: output.status.success(),
        stdout: clip(&output.stdout),
        stderr: clip(&output.stderr),
    })
}

fn clip(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .trim()
        .chars()
        .take(OUTPUT_LIMIT)
        .collect()
}

fn command_detail(output: &CommandOutput) -> String {
    if output.stderr.is_empty() {
        output.stdout.clone()
    } else {
        output.stderr.clone()
    }
}

fn user_exists(name: &str) -> bool {
    std::fs::read_to_string(PASSWD)
        .map(|data| {
            nas_users::parse_passwd(&data)
                .iter()
                .any(|user| user.name == name)
        })
        .unwrap_or(false)
}

async fn linux_users() -> PrivdResponse {
    let passwd = std::fs::read_to_string(PASSWD).unwrap_or_default();
    let locked = std::fs::read_to_string(SHADOW)
        .ok()
        .map(|data| nas_users::parse_shadow_locked(&data));
    let samba = match run_command(PDBEDIT, &["-L"], None).await {
        Ok(output) if output.success => nas_users::parse_pdbedit(&output.stdout),
        _ => Vec::new(),
    };
    PrivdResponse::LinuxUsers {
        users: nas_users::parse_passwd(&passwd)
            .into_iter()
            .map(|user| LinuxUserStatus {
                samba: samba.iter().any(|name| name == &user.name),
                locked: locked
                    .as_ref()
                    .and_then(|entries| entries.get(&user.name).copied()),
                name: user.name,
                uid: user.uid,
                gid: user.gid,
                home: user.home,
                shell: user.shell,
            })
            .collect(),
    }
}

async fn create_linux_user(name: &str) -> PrivdResponse {
    if !nas_users::valid_user_name(name) {
        return invalid_request("用户名不合法或属于保留账号");
    }
    if user_exists(name) {
        return PrivdResponse::Error {
            code: PrivdErrorCode::UserExists,
            message: "用户已存在".to_owned(),
        };
    }
    // -M 不创建家目录：共享账号只需要认证，不需要可写的 home。
    match run_command(
        USERADD,
        &["-M", "-U", "-s", "/usr/sbin/nologin", name],
        None,
    )
    .await
    {
        Ok(output) if output.success => {
            tracing::info!(
                user = name,
                action = "linux_user.create",
                outcome = "success"
            );
            PrivdResponse::LinuxUserChanged {
                name: name.to_owned(),
                locked: false,
            }
        }
        Ok(output) => {
            tracing::warn!(
                user = name,
                detail = command_detail(&output),
                action = "linux_user.create",
                outcome = "failure"
            );
            PrivdResponse::Error {
                code: PrivdErrorCode::OperationFailed,
                message: format!("创建用户失败：{}", command_detail(&output)),
            }
        }
        Err(error) => operation_failed(error),
    }
}

async fn set_linux_user_locked(name: &str, locked: bool) -> PrivdResponse {
    if !nas_users::valid_user_name(name) {
        return invalid_request("用户名不合法或属于保留账号");
    }
    if !user_exists(name) {
        return PrivdResponse::Error {
            code: PrivdErrorCode::UserNotFound,
            message: "用户不存在".to_owned(),
        };
    }
    let flag = if locked { "-L" } else { "-U" };
    match run_command(USERMOD, &[flag, name], None).await {
        Ok(output) if output.success => {
            tracing::info!(
                user = name,
                locked,
                action = "linux_user.lock",
                outcome = "success"
            );
            PrivdResponse::LinuxUserChanged {
                name: name.to_owned(),
                locked,
            }
        }
        Ok(output) => {
            tracing::warn!(
                user = name,
                detail = command_detail(&output),
                action = "linux_user.lock",
                outcome = "failure"
            );
            PrivdResponse::Error {
                code: PrivdErrorCode::OperationFailed,
                message: format!("修改用户状态失败：{}", command_detail(&output)),
            }
        }
        Err(error) => operation_failed(error),
    }
}

async fn delete_linux_user(name: &str) -> PrivdResponse {
    if !nas_users::valid_user_name(name) {
        return invalid_request("用户名不合法或属于保留账号");
    }
    if !user_exists(name) {
        return PrivdResponse::Error {
            code: PrivdErrorCode::UserNotFound,
            message: "用户不存在".to_owned(),
        };
    }
    match run_command(USERDEL, &[name], None).await {
        Ok(output) if output.success => {
            tracing::info!(
                user = name,
                action = "linux_user.delete",
                outcome = "success"
            );
            PrivdResponse::LinuxUserDeleted {
                name: name.to_owned(),
            }
        }
        Ok(output) => {
            tracing::warn!(
                user = name,
                detail = command_detail(&output),
                action = "linux_user.delete",
                outcome = "failure"
            );
            PrivdResponse::Error {
                code: PrivdErrorCode::OperationFailed,
                message: format!("删除用户失败：{}", command_detail(&output)),
            }
        }
        Err(error) => operation_failed(error),
    }
}

async fn set_samba_password(name: &str, password: &str) -> PrivdResponse {
    if !nas_users::valid_user_name(name) {
        return invalid_request("用户名不合法或属于保留账号");
    }
    if !nas_users::valid_password(password) {
        return invalid_request("SMB 密码需为 8-128 个字符，且不能包含换行");
    }
    if !user_exists(name) {
        return PrivdResponse::Error {
            code: PrivdErrorCode::UserNotFound,
            message: "用户不存在".to_owned(),
        };
    }
    if !Path::new(SMBPASSWD).exists() {
        return PrivdResponse::Error {
            code: PrivdErrorCode::SambaUnavailable,
            message: "未安装 samba".to_owned(),
        };
    }
    // 密码只经 stdin 传递，不进入参数、审计和日志。
    let input = format!("{password}\n{password}\n");
    match run_command(SMBPASSWD, &["-s", "-a", name], Some(&input)).await {
        Ok(output) if output.success => {
            tracing::info!(user = name, action = "samba.password", outcome = "success");
            PrivdResponse::SambaPasswordSet {
                name: name.to_owned(),
            }
        }
        Ok(output) => {
            tracing::warn!(
                user = name,
                detail = command_detail(&output),
                action = "samba.password",
                outcome = "failure"
            );
            PrivdResponse::Error {
                code: PrivdErrorCode::OperationFailed,
                message: format!("设置 SMB 密码失败：{}", command_detail(&output)),
            }
        }
        Err(error) => operation_failed(error),
    }
}

async fn samba_service_state() -> Result<(bool, String, String), String> {
    let output = run_command(
        SYSTEMCTL,
        &[
            "show",
            "--no-pager",
            "--property=LoadState,ActiveState,SubState",
            "smb.service",
        ],
        None,
    )
    .await?;
    if !output.success {
        return Err(command_detail(&output));
    }
    let mut load_state = String::new();
    let mut active_state = String::new();
    let mut sub_state = String::new();
    for line in output.stdout.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key {
            "LoadState" => load_state = value.to_owned(),
            "ActiveState" => active_state = value.to_owned(),
            "SubState" => sub_state = value.to_owned(),
            _ => {}
        }
    }
    Ok((load_state != "not-found", active_state, sub_state))
}

async fn samba_status() -> PrivdResponse {
    match samba_service_state().await {
        Ok((installed, active_state, sub_state)) => PrivdResponse::SambaStatus {
            installed,
            active_state,
            sub_state,
        },
        Err(error) => PrivdResponse::Error {
            code: PrivdErrorCode::SambaUnavailable,
            message: format!("无法查询 Samba 服务：{error}"),
        },
    }
}

fn restore_samba_config() {
    if Path::new(SAMBA_CONFIG_BACKUP).exists() {
        if let Err(error) = std::fs::copy(SAMBA_CONFIG_BACKUP, SAMBA_CONFIG) {
            tracing::error!(%error, action = "share.write", "无法恢复旧的 Samba 配置");
        }
    } else if let Err(error) = std::fs::remove_file(SAMBA_CONFIG)
        && error.kind() != io::ErrorKind::NotFound
    {
        tracing::error!(%error, action = "share.write", "无法移除未生效的 Samba 配置");
    }
}

async fn write_shares(shares: &[ShareSpec]) -> PrivdResponse {
    for share in shares {
        if let Err(message) = nas_shares::validate(share) {
            return invalid_request(message);
        }
    }
    if !Path::new(TESTPARM).exists() {
        return PrivdResponse::Error {
            code: PrivdErrorCode::SambaUnavailable,
            message: "未安装 samba".to_owned(),
        };
    }
    let mut ordered = shares.to_vec();
    ordered.sort_by(|left, right| left.name.cmp(&right.name));
    let content = nas_shares::render_config(&ordered);
    if let Err(error) = std::fs::create_dir_all("/etc/samba") {
        tracing::error!(%error, action = "share.write", "无法创建 Samba 配置目录");
        return operation_failed(format!("无法创建 Samba 配置目录：{error}"));
    }
    let candidate = format!("{SAMBA_CONFIG}.new");
    if let Err(error) = std::fs::write(&candidate, &content) {
        tracing::error!(%error, action = "share.write", "无法写入候选配置");
        return operation_failed(format!("无法写入候选配置：{error}"));
    }
    match run_command(TESTPARM, &["-s", &candidate], None).await {
        Ok(output) if output.success => {}
        Ok(output) => {
            let _ = std::fs::remove_file(&candidate);
            tracing::warn!(
                detail = command_detail(&output),
                action = "share.write",
                outcome = "failure",
                "Samba 配置校验失败"
            );
            return PrivdResponse::Error {
                code: PrivdErrorCode::ConfigInvalid,
                message: format!("配置校验失败：{}", command_detail(&output)),
            };
        }
        Err(error) => {
            let _ = std::fs::remove_file(&candidate);
            return operation_failed(error);
        }
    }
    if Path::new(SAMBA_CONFIG).exists()
        && let Err(error) = std::fs::copy(SAMBA_CONFIG, SAMBA_CONFIG_BACKUP)
    {
        let _ = std::fs::remove_file(&candidate);
        tracing::error!(%error, action = "share.write", "无法备份旧配置");
        return operation_failed(format!("无法备份旧配置：{error}"));
    }
    if let Err(error) = std::fs::rename(&candidate, SAMBA_CONFIG) {
        let _ = std::fs::remove_file(&candidate);
        tracing::error!(%error, action = "share.write", "无法替换 Samba 配置");
        return operation_failed(format!("无法替换 Samba 配置：{error}"));
    }
    let reload_needed = matches!(
        samba_service_state().await,
        Ok((_, active_state, _)) if active_state == "active"
    );
    if reload_needed {
        match run_command(SMBCONTROL, &["all", "reload-config"], None).await {
            Ok(output) if output.success => {}
            Ok(output) => {
                restore_samba_config();
                tracing::warn!(
                    detail = command_detail(&output),
                    action = "share.write",
                    outcome = "failure",
                    "Samba reload 失败，已恢复旧配置"
                );
                return PrivdResponse::Error {
                    code: PrivdErrorCode::OperationFailed,
                    message: format!("重新加载 Samba 失败：{}", command_detail(&output)),
                };
            }
            Err(error) => {
                restore_samba_config();
                return operation_failed(error);
            }
        }
    } else {
        tracing::info!(
            action = "share.write",
            "Samba 未运行，配置将在下次启动时生效"
        );
    }
    tracing::info!(
        count = ordered.len(),
        action = "share.write",
        outcome = "success"
    );
    PrivdResponse::SharesWritten {
        count: ordered.len() as u32,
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
    async fn linux_users_lists_regular_accounts() {
        match handle_request(PrivdRequest::LinuxUsers).await {
            PrivdResponse::LinuxUsers { users } => {
                assert!(users.iter().all(|user| user.uid >= 1000));
            }
            other => panic!("意外响应：{other:?}"),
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
