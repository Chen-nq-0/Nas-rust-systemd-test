//! 存储中心 API：磁盘清单、SMART 与受控挂载。

use nas_protocol::{
    DisksResponse, MountRequest, MountResponse, STORAGE_DISKS_PATH, STORAGE_MOUNTS_PATH,
    SYSTEM_METRICS_PATH, SmartHealth, SystemMetricsResponse,
};

use super::http::{get_json, parse_json, response_error, send};

pub(crate) async fn disks() -> Result<DisksResponse, String> {
    get_json(STORAGE_DISKS_PATH).await
}

/// 挂载容量复用仪表盘的指标接口，保证与概览页数值一致。
pub(crate) async fn capacity() -> Result<SystemMetricsResponse, String> {
    get_json(SYSTEM_METRICS_PATH).await
}

pub(crate) async fn smart(name: &str) -> Result<SmartHealth, String> {
    get_json(&format!("{STORAGE_DISKS_PATH}/{name}/smart")).await
}

pub(crate) async fn mount(request: &MountRequest) -> Result<MountResponse, String> {
    let body = serde_json::to_string(request).map_err(|error| format!("无法编码请求：{error}"))?;
    let response = send("POST", STORAGE_MOUNTS_PATH, Some(body)).await?;
    if !response.ok() {
        let status = response.status();
        return Err(response_error(response, status).await);
    }
    parse_json(response).await
}

pub(crate) async fn unmount(mount_point: &str) -> Result<(), String> {
    let mount_point = encode(mount_point);
    let query = format!("{STORAGE_MOUNTS_PATH}?mount_point={mount_point}&confirm={mount_point}");
    let response = send("DELETE", &query, None).await?;
    if response.ok() {
        return Ok(());
    }
    let status = response.status();
    Err(response_error(response, status).await)
}

fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}
