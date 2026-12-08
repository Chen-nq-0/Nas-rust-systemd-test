//! 通过 smartctl 的 JSON 输出读取健康摘要。

use std::{path::PathBuf, time::Duration};

use serde_json::Value;
use thiserror::Error;
use tokio::{process::Command, time::timeout};

use nas_protocol::SmartHealth;

const DEFAULT_SMARTCTL: &str = "/usr/bin/smartctl";
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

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

/// smartctl 调用参数。可执行文件与超时都由调用方固定，便于测试和部署核对。
#[derive(Clone, Debug)]
pub struct Smartctl {
    executable: PathBuf,
    timeout: Duration,
}

impl Default for Smartctl {
    fn default() -> Self {
        Self {
            executable: PathBuf::from(DEFAULT_SMARTCTL),
            timeout: DEFAULT_TIMEOUT,
        }
    }
}

impl Smartctl {
    pub fn new(executable: impl Into<PathBuf>, timeout: Duration) -> Self {
        Self {
            executable: executable.into(),
            timeout,
        }
    }

    pub fn executable(&self) -> &std::path::Path {
        &self.executable
    }

    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    /// 读取单块设备的健康摘要。超时会杀掉 smartctl 子进程。
    pub async fn read(&self, device: &str) -> Result<SmartHealth, SmartError> {
        if !crate::valid_device(device) {
            return Err(SmartError::InvalidDevice);
        }
        let path = PathBuf::from("/dev").join(device);
        let output = timeout(
            self.timeout,
            Command::new(&self.executable)
                .args(["-j", "-H", "-i", "-A"])
                .arg(&path)
                .kill_on_drop(true)
                .output(),
        )
        .await
        .map_err(|_| SmartError::Timeout)?
        .map_err(SmartError::Spawn)?;
        parse(device, &output.stdout, output.status.success())
    }
}

/// 解析 smartctl 的 JSON 输出。`success` 表示进程退出码是否为零。
pub fn parse(device: &str, body: &[u8], success: bool) -> Result<SmartHealth, SmartError> {
    let value: Value = serde_json::from_slice(body).map_err(|_| SmartError::Parse)?;
    Ok(extract(device, &value, success))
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
    // smartctl 7.x 把说明放在顶层 messages；部分版本嵌在 smartctl.messages 下。
    let messages = |value: &Value| -> Option<String> {
        value
            .get("messages")?
            .as_array()?
            .first()?
            .get("string")?
            .as_str()
            .map(str::to_owned)
    };
    let message = if passed.is_none() {
        messages(value)
            .or_else(|| value.get("smartctl").and_then(messages))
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

        let nested = serde_json::json!({
            "smartctl": {"messages": [{"string": "Smartctl open device: /dev/sda failed: Permission denied"}]}
        });
        let health = extract("sda", &nested, false);
        assert_eq!(health.passed, None);
        assert_eq!(
            health.message.as_deref(),
            Some("Smartctl open device: /dev/sda failed: Permission denied")
        );
    }

    #[test]
    fn device_names_cannot_escape_the_dev_directory() {
        assert!(crate::valid_device("nvme0n1"));
        for bad in ["../etc/passwd", "sda ", "SDA", "sda1/../sdb", ""] {
            assert!(!crate::valid_device(bad), "{bad}");
        }
    }

    #[tokio::test]
    async fn slow_smartctl_is_killed_and_reports_timeout() {
        let dir = std::env::temp_dir().join(format!("nas-smart-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("目录");
        let script = dir.join("slow-smartctl");
        std::fs::write(&script, "#!/bin/sh\nsleep 30\n").expect("脚本");
        let mut permissions = std::fs::metadata(&script).expect("元数据").permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o700);
        std::fs::set_permissions(&script, permissions).expect("权限");

        let smartctl = Smartctl::new(&script, Duration::from_millis(200));
        let started = std::time::Instant::now();
        let error = smartctl.read("sda").await.expect_err("应超时");
        assert!(matches!(error, SmartError::Timeout), "{error}");
        assert!(started.elapsed() < Duration::from_secs(5));
        std::fs::remove_dir_all(&dir).expect("清理");
    }

    #[tokio::test]
    async fn invalid_device_is_rejected_before_spawning() {
        let smartctl = Smartctl::new("/nonexistent", Duration::from_millis(50));
        assert!(matches!(
            smartctl.read("../etc/shadow").await,
            Err(SmartError::InvalidDevice)
        ));
    }
}
