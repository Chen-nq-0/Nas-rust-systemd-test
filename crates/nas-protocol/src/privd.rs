//! nasd 与 nas-privd 之间的强类型 RPC。没有任意命令字符串入口。

use serde::{Deserialize, Serialize};

pub const PRIVD_MAX_FRAME: usize = 64 * 1024;
pub const DEFAULT_PRIVD_SOCKET: &str = "/run/rust-nas/nas-privd.sock";

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PrivdRequest {
    Ping,
    ServiceStatus { unit: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PrivdResponse {
    Pong {
        version: String,
    },
    ServiceStatus {
        unit: String,
        active_state: String,
        sub_state: String,
        unit_file_state: String,
    },
    Error {
        code: PrivdErrorCode,
        message: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PrivdErrorCode {
    InvalidRequest,
    Unauthorized,
    UnitNotFound,
    SystemdUnavailable,
}

/// 只接受普通 systemd unit 名称，禁止以连字符开头或包含空白。
pub fn valid_unit_name(unit: &str) -> bool {
    !unit.is_empty()
        && unit.len() <= 128
        && !unit.starts_with('-')
        && unit.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '@' | '.' | '_' | '-' | ':')
        })
        && unit.contains('.')
}

/// 4 字节大端长度前缀，便于双向读取定长帧。
pub fn encode_frame<T: Serialize>(value: &T) -> Result<Vec<u8>, serde_json::Error> {
    let body = serde_json::to_vec(value)?;
    let mut frame = Vec::with_capacity(4 + body.len());
    frame.extend_from_slice(&(body.len() as u32).to_be_bytes());
    frame.extend_from_slice(&body);
    Ok(frame)
}

pub fn decode_frame<T: for<'de> Deserialize<'de>>(body: &[u8]) -> Result<T, serde_json::Error> {
    serde_json::from_slice(body)
}
