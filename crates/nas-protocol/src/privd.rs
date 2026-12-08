//! nasd 与 nas-privd 之间的强类型 RPC。没有任意命令字符串入口。

use serde::{Deserialize, Serialize};

use crate::{
    FirewallTable, LinuxGroup, LinuxUserStatus, NetworkTransactionPhase, SambaLogs,
    SetShareAclRequest, ShareAcl, ShareSpec, SmartHealth,
};

pub const PRIVD_MAX_FRAME: usize = 64 * 1024;
pub const DEFAULT_PRIVD_SOCKET: &str = "/run/rust-nas/nas-privd.sock";
/// 单个 networkd 候选文件的上限。配置文件应当很小，超出视为误操作。
pub const MAX_NETWORK_CONFIG_BYTES: usize = 32 * 1024;
/// 自动回滚的默认等待时间（秒）。
pub const NETWORK_ROLLBACK_SECONDS: u64 = 120;

/// 受控挂载只允许落在固定目录下，避免任意路径挂载。
pub const MOUNT_ROOT: &str = "/data/mnt";
/// 允许通过特权助手挂载的文件系统类型。
pub const ALLOWED_FILESYSTEMS: [&str; 5] = ["xfs", "ext4", "btrfs", "vfat", "exfat"];

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PrivdRequest {
    Ping,
    ServiceStatus {
        unit: String,
    },
    /// 读取单块磁盘的 SMART 健康摘要。
    Smart {
        device: String,
    },
    /// 把块设备挂载到 `MOUNT_ROOT` 下的受控挂载点。
    Mount {
        device: String,
        mount_point: String,
        filesystem: String,
    },
    /// 卸载 `MOUNT_ROOT` 下的受控挂载点。
    Unmount {
        mount_point: String,
    },
    /// 列出 Linux 普通用户、锁定状态与 Samba 账号。
    LinuxUsers,
    /// 创建一个无登录 shell、无家目录的 Linux 用户。
    CreateLinuxUser {
        name: String,
    },
    /// 禁用或启用受管用户的 SMB 登录。
    SetLinuxUserLocked {
        name: String,
        locked: bool,
    },
    /// 删除 Linux 用户，不删除家目录。
    DeleteLinuxUser {
        name: String,
    },
    /// 设置 Samba 账号密码；密码只经 stdin 传给 smbpasswd。
    SetSambaPassword {
        name: String,
        password: String,
    },
    /// 用受控模板重写共享配置，校验失败时保留旧配置。
    WriteShares {
        shares: Vec<ShareSpec>,
    },
    /// 查询 Samba 服务是否安装与运行。
    SambaStatus,
    SambaLogs,
    CreateLinuxGroup {
        name: String,
    },
    DeleteLinuxGroup {
        name: String,
    },
    SetLinuxGroups {
        name: String,
        groups: Vec<String>,
    },
    ShareAcl {
        path: String,
    },
    SetShareAcl {
        path: String,
        entry: SetShareAclRequest,
    },
    /// 只读读取 nftables 规则集摘要，固定参数 `/usr/bin/nft -j list ruleset`。
    FirewallRuleset,
    /// 只读读取白名单服务的最近运行日志（journalctl，固定参数）。
    ServiceLogs {
        unit: String,
    },
    /// 校验候选文件与受保护接口，不写磁盘。
    NetworkConfigCheck {
        name: String,
        content: String,
        management_ip: Option<String>,
    },
    /// 应用受控 networkd 候选文件，并启动独立于 nasd 的自动回滚定时器。
    NetworkConfigApply {
        name: String,
        content: String,
        management_ip: Option<String>,
    },
    /// 管理员确认网络变更，取消自动回滚。
    NetworkConfigConfirm {
        transaction_id: String,
    },
    /// 立即恢复旧配置。
    NetworkConfigRollback {
        transaction_id: String,
    },
    /// 查询网络事务状态。
    NetworkConfigStatus {
        transaction_id: String,
    },
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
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
    Smart {
        health: SmartHealth,
    },
    Mounted {
        device: String,
        mount_point: String,
        filesystem: String,
    },
    Unmounted {
        mount_point: String,
    },
    LinuxUsers {
        users: Vec<LinuxUserStatus>,
        groups: Vec<LinuxGroup>,
    },
    LinuxUserChanged {
        name: String,
        locked: bool,
    },
    LinuxUserDeleted {
        name: String,
    },
    SambaPasswordSet {
        name: String,
    },
    SharesWritten {
        count: u32,
    },
    SambaStatus {
        installed: bool,
        active_state: String,
        sub_state: String,
    },
    SambaLogs {
        logs: SambaLogs,
    },
    LinuxGroupChanged {
        name: String,
    },
    LinuxGroupsChanged {
        name: String,
    },
    ShareAcl {
        acl: ShareAcl,
    },
    FirewallRuleset {
        tables: Vec<FirewallTable>,
        rule_count: u32,
        truncated: bool,
    },
    ServiceLogs {
        unit: String,
        lines: Vec<String>,
        truncated: bool,
    },
    NetworkConfigChecked {
        interfaces: Vec<String>,
        blocked_reason: Option<String>,
    },
    NetworkConfigApplied {
        transaction_id: String,
        name: String,
        rollback_at: i64,
        interfaces: Vec<String>,
    },
    NetworkConfigPhase {
        transaction_id: String,
        name: String,
        phase: NetworkTransactionPhase,
        rollback_at: Option<i64>,
        detail: Option<String>,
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
    DeviceNotFound,
    SmartFailed,
    MountFailed,
    NotMounted,
    UserNotFound,
    UserExists,
    SambaUnavailable,
    ConfigInvalid,
    OperationFailed,
    ApplyUncertain,
    TransactionNotFound,
}

/// 只接受普通块设备名（含分区），禁止斜杠、空白和大写。
pub fn valid_device_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
}

/// 挂载点名称：小写字母、数字、连字符和下划线，且不以连字符开头。
pub fn valid_mount_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && !name.starts_with('-')
        && name.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
        })
}

/// 挂载点必须是 `MOUNT_ROOT/<name>` 的规范形式，不接受 `..`、空名和尾随斜杠。
pub fn valid_mount_point(path: &str) -> bool {
    let Some(rest) = path.strip_prefix(MOUNT_ROOT) else {
        return false;
    };
    let Some(name) = rest.strip_prefix('/') else {
        return false;
    };
    valid_mount_name(name)
}

pub fn valid_filesystem(filesystem: &str) -> bool {
    ALLOWED_FILESYSTEMS.contains(&filesystem)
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

/// 受控 networkd 文件名：两位数字前缀、小写字母/数字/连字符，后缀必须是
/// `network`、`link` 或 `netdev`。与 `docs/NETWORK.md` 的允许规则一致。
pub fn valid_network_config_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 64 || name.contains('/') || name.contains('\\') {
        return false;
    }
    let Some((stem, extension)) = name.rsplit_once('.') else {
        return false;
    };
    if !matches!(extension, "network" | "link" | "netdev") {
        return false;
    }
    let mut chars = stem.chars();
    matches!(chars.next(), Some(first) if first.is_ascii_digit())
        && matches!(chars.next(), Some(second) if second.is_ascii_digit())
        && chars.all(|character| {
            character.is_ascii_lowercase() || character.is_ascii_digit() || character == '-'
        })
}

/// 网络事务 ID 固定为 16 位小写十六进制，不能携带路径。
pub fn valid_network_transaction_id(id: &str) -> bool {
    id.len() == 16
        && id
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

/// 4 字节大端长度前缀，便于双向读取定长帧。
pub fn encode_frame<T: Serialize>(value: &T) -> Result<Vec<u8>, serde_json::Error> {
    let body = serde_json::to_vec(value)?;
    if body.len() > PRIVD_MAX_FRAME {
        return Err(serde::ser::Error::custom("特权助手消息超过帧上限"));
    }
    let mut frame = Vec::with_capacity(4 + body.len());
    frame.extend_from_slice(&(body.len() as u32).to_be_bytes());
    frame.extend_from_slice(&body);
    Ok(frame)
}

pub fn decode_frame<T: for<'de> Deserialize<'de>>(body: &[u8]) -> Result<T, serde_json::Error> {
    serde_json::from_slice(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_share() -> ShareSpec {
        ShareSpec {
            name: "media".to_owned(),
            path: "/data/files/media".to_owned(),
            read_only: true,
            valid_users: vec!["alice".to_owned()],
            valid_groups: vec!["media".to_owned()],
            create_mask: "0664".to_owned(),
            browseable: true,
        }
    }

    #[test]
    fn share_and_user_requests_round_trip_through_frames() {
        for request in [
            PrivdRequest::LinuxUsers,
            PrivdRequest::CreateLinuxUser {
                name: "alice".to_owned(),
            },
            PrivdRequest::SetLinuxUserLocked {
                name: "alice".to_owned(),
                locked: true,
            },
            PrivdRequest::DeleteLinuxUser {
                name: "alice".to_owned(),
            },
            PrivdRequest::SetSambaPassword {
                name: "alice".to_owned(),
                password: "correct-horse".to_owned(),
            },
            PrivdRequest::WriteShares {
                shares: vec![sample_share()],
            },
            PrivdRequest::SambaStatus,
            PrivdRequest::FirewallRuleset,
            PrivdRequest::ServiceLogs {
                unit: "nasd.service".to_owned(),
            },
            PrivdRequest::NetworkConfigCheck {
                name: "20-wired.network".to_owned(),
                content: "[Match]\nName=en*\n".to_owned(),
                management_ip: None,
            },
            PrivdRequest::NetworkConfigApply {
                name: "20-wired.network".to_owned(),
                content: "[Match]\nName=en*\n".to_owned(),
                management_ip: Some("192.168.8.10".to_owned()),
            },
            PrivdRequest::NetworkConfigConfirm {
                transaction_id: "0123456789abcdef".to_owned(),
            },
            PrivdRequest::NetworkConfigRollback {
                transaction_id: "0123456789abcdef".to_owned(),
            },
            PrivdRequest::NetworkConfigStatus {
                transaction_id: "0123456789abcdef".to_owned(),
            },
        ] {
            let frame = encode_frame(&request).expect("编码请求");
            let decoded: PrivdRequest = decode_frame(&frame[4..]).expect("解码请求");
            assert!(decoded == request, "RPC 帧往返后应保持原值");
        }
    }

    #[test]
    fn share_and_user_responses_round_trip() {
        let responses = [
            PrivdResponse::LinuxUsers {
                users: vec![LinuxUserStatus {
                    name: "alice".to_owned(),
                    uid: 1000,
                    gid: 1000,
                    home: "/home/alice".to_owned(),
                    shell: "/usr/sbin/nologin".to_owned(),
                    locked: Some(false),
                    samba: true,
                    managed: true,
                }],
                groups: Vec::new(),
            },
            PrivdResponse::LinuxUserChanged {
                name: "alice".to_owned(),
                locked: true,
            },
            PrivdResponse::LinuxUserDeleted {
                name: "alice".to_owned(),
            },
            PrivdResponse::SambaPasswordSet {
                name: "alice".to_owned(),
            },
            PrivdResponse::SharesWritten { count: 1 },
            PrivdResponse::SambaStatus {
                installed: true,
                active_state: "active".to_owned(),
                sub_state: "running".to_owned(),
            },
            PrivdResponse::FirewallRuleset {
                tables: Vec::new(),
                rule_count: 0,
                truncated: false,
            },
            PrivdResponse::ServiceLogs {
                unit: "nasd.service".to_owned(),
                lines: vec!["line".to_owned()],
                truncated: false,
            },
            PrivdResponse::NetworkConfigChecked {
                interfaces: vec!["enp1s0".to_owned()],
                blocked_reason: None,
            },
            PrivdResponse::NetworkConfigApplied {
                transaction_id: "0123456789abcdef".to_owned(),
                name: "20-wired.network".to_owned(),
                rollback_at: 1_800_000_000,
                interfaces: vec!["enp1s0".to_owned()],
            },
            PrivdResponse::NetworkConfigPhase {
                transaction_id: "0123456789abcdef".to_owned(),
                name: "20-wired.network".to_owned(),
                phase: crate::NetworkTransactionPhase::Pending,
                rollback_at: Some(1_800_000_000),
                detail: None,
            },
        ];
        for response in responses {
            let frame = encode_frame(&response).expect("编码响应");
            let decoded: PrivdResponse = decode_frame(&frame[4..]).expect("解码响应");
            assert_eq!(decoded, response);
        }
    }

    #[test]
    fn validates_network_config_names_and_transaction_ids() {
        for name in [
            "20-wired.network",
            "99-default.link",
            "10-bond0.netdev",
            "50-a1.network",
        ] {
            assert!(valid_network_config_name(name), "{name}");
        }
        for name in [
            "",
            "20-wired.conf",
            "2-wired.network",
            "20-Wired.network",
            "20-wired.network/../x",
            "../20-wired.network",
            "20_wired.network",
            "20-wired.network.tmp",
        ] {
            assert!(!valid_network_config_name(name), "{name}");
        }
        assert!(valid_network_transaction_id("0123456789abcdef"));
        assert!(!valid_network_transaction_id("0123456789ABCDEF"));
        assert!(!valid_network_transaction_id("../0123456789ab"));
        assert!(!valid_network_transaction_id("0123"));
    }

    #[test]
    fn tagged_requests_use_snake_case_names() {
        let json = serde_json::to_string(&PrivdRequest::SetSambaPassword {
            name: "alice".to_owned(),
            password: "correct-horse".to_owned(),
        })
        .expect("序列化");
        assert!(json.contains("set_samba_password"), "{json}");
        assert!(json.contains("correct-horse"), "密码属于请求体");
    }
}
