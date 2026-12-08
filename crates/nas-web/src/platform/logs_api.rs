//! 运行日志 API：只读取白名单服务（nasd / nas-privd）的最近 journal 行。

use nas_protocol::{SYSTEM_LOGS_PATH, SystemLogsResponse};

use super::http::get_json;

pub(crate) async fn logs(unit: &str) -> Result<SystemLogsResponse, String> {
    get_json(&format!("{SYSTEM_LOGS_PATH}?unit={}", encode(unit))).await
}

fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}
