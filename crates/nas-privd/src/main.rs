//! 窄权限特权助手：只接受强类型 RPC，不提供任意命令执行。

use std::{
    env, io,
    os::unix::fs::{FileTypeExt, PermissionsExt},
    path::{Path, PathBuf},
    process::ExitCode,
    time::Duration,
};

use nas_protocol::privd::{
    DEFAULT_PRIVD_SOCKET, PRIVD_MAX_FRAME, PrivdErrorCode, PrivdRequest, PrivdResponse,
    decode_frame, encode_frame, valid_unit_name,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    process::Command,
    signal::unix::{SignalKind, signal},
};
use tracing_subscriber::{EnvFilter, filter::LevelFilter};

const SYSTEMCTL: &str = "/usr/bin/systemctl";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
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
