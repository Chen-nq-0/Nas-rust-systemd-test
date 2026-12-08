//! 通过 smartctl 的 JSON 输出读取健康摘要。

use std::{path::PathBuf, time::Duration};

use serde_json::Value;
use thiserror::Error;
use tokio::{process::Command, time::timeout};

use nas_protocol::SmartHealth;

const SMARTCTL: &str = "/usr/bin/smartctl";
const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Error)]
pub enum SmartError {
    #[error("设备名无效")]
    InvalidDevice,
    #[error("无法执行 smartctl")]
    Spawn(#[source] std::io::Error),
    #[error("smartctl 查询超时")]
    Timeout,
    #[error("无法解析 smartctl 输出")]
    Parse,
}

pub(crate) async fn read(device: &str) -> Result<SmartHealth, SmartError> {
    if !crate::valid_device(device) {
        return Err(SmartError::InvalidDevice);
    }
    let path = PathBuf::from(format!("/dev/{device}"));
    let output = timeout(
        TIMEOUT,
        Command::new(SMARTCTL)
            .args(["-j", "-H", "-i", "-A"])
            .arg(&path)
            .output(),
    )
    .await
    .map_err(|_| SmartError::Timeout)?
    .map_err(SmartError::Spawn)?;
    let value: Value = serde_json::from_slice(&output.stdout).map_err(|_| SmartError::Parse)?;
    Ok(extract(device, &value, output.status.success()))
}

fn extract(device: &str, value: &Value, success: bool) -> SmartHealth {
    let number = |path: &[&str]| -> Option<f64> {
        let mut current = value;
        for key in path {
            current = current.get(key)?;
        }
        current.as_f64()
    };
    let integer = |path: &[&str]| -> Option<u64> {
        let mut current = value;
        for key in path {
            current = current.get(key)?;
        }
        current.as_u64()
    };
    let attribute = |id: u64| -> Option<u64> {
        value
            .get("ata_smart_attributes")?
            .get("table")?
            .as_array()?
            .iter()
            .find(|entry| entry.get("id").and_then(Value::as_u64) == Some(id))?
            .get("raw")?
            .get("value")?
            .as_u64()
    };
    let passed = value
        .get("smart_status")
        .and_then(|status| status.get("passed"))
        .and_then(Value::as_bool);
    let message = if passed.is_none() {
        value
            .get("messages")
            .and_then(Value::as_array)
            .and_then(|items| items.first())
            .and_then(|item| item.get("string"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| (!success).then(|| "smartctl 返回非零状态".to_owned()))
    } else {
        None
    };
    SmartHealth {
        device: device.to_owned(),
        passed,
        temperature_celsius: number(&["temperature", "current"]),
        power_on_hours: integer(&["power_on_time", "hours"]).or_else(|| attribute(9)),
        reallocated_sectors: attribute(5),
        percentage_used: number(&["nvme_smart_health_information_log", "percentage_used"]),
        message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ata_health_fields_and_ignores_unknown_devices() {
        let ata = serde_json::json!({
            "smart_status": {"passed": true},
            "temperature": {"current": 38},
            "power_on_time": {"hours": 1234},
            "ata_smart_attributes": {"table": [
                {"id": 5, "raw": {"value": 0}},
                {"id": 9, "raw": {"value": 1234}}
            ]}
        });
        let health = extract("sda", &ata, true);
        assert_eq!(health.passed, Some(true));
        assert_eq!(health.temperature_celsius, Some(38.0));
        assert_eq!(health.power_on_hours, Some(1234));
        assert_eq!(health.reallocated_sectors, Some(0));
        assert!(health.message.is_none());

        let unsupported = serde_json::json!({"messages": [{"string": "Unknown USB bridge"}]});
        let health = extract("sdz", &unsupported, false);
        assert_eq!(health.passed, None);
        assert_eq!(health.message.as_deref(), Some("Unknown USB bridge"));
    }

    #[test]
    fn device_names_cannot_escape_the_dev_directory() {
        assert!(crate::valid_device("nvme0n1"));
        for bad in ["../etc/passwd", "sda ", "SDA", "sda1/../sdb", ""] {
            assert!(!crate::valid_device(bad), "{bad}");
        }
    }
}
