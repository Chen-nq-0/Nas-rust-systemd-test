//! 网络中心 DTO：只读汇总、networkd 配置、防火墙、网络服务与候选配置事务。
//!
//! 这些类型同时被 `nasd`、`nas-privd` 与 Web 前端使用，必须保持可在
//! native 与 wasm32 上编译，不包含任何系统调用。

use serde::{Deserialize, Serialize};

pub const NETWORK_NETWORKD_PATH: &str = "/api/v1/network/networkd";
pub const NETWORK_FIREWALL_PATH: &str = "/api/v1/network/firewall";
pub const NETWORK_SERVICES_PATH: &str = "/api/v1/network/services";
pub const NETWORK_NETWORKD_PREVIEW_PATH: &str = "/api/v1/network/networkd/preview";
pub const NETWORK_NETWORKD_APPLY_PATH: &str = "/api/v1/network/networkd/apply";
pub const NETWORK_NETWORKD_CONFIRM_PATH: &str = "/api/v1/network/networkd/confirm";
pub const NETWORK_NETWORKD_ROLLBACK_PATH: &str = "/api/v1/network/networkd/rollback";
pub const NETWORK_NETWORKD_TRANSACTION_PATH: &str = "/api/v1/network/networkd/transactions/{id}";

/// `/proc/net/tcp` 等文件的连接状态汇总。UDP 只有“已绑定端口”的概念。
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct NetworkConnectionCounts {
    pub tcp_listen: u32,
    pub tcp_established: u32,
    pub tcp_total: u32,
    pub udp_bound: u32,
    pub udp_total: u32,
}

/// 一个 networkd 配置文件的只读摘要。
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct NetworkdConfigFile {
    /// `etc` 或 `run`：分别对应 `/etc/systemd/network` 与 `/run/systemd/network`。
    pub source: String,
    pub name: String,
    /// `network`、`link` 或 `netdev`。
    pub kind: String,
    /// 该文件名是否满足受控应用规则（可用于候选事务）。
    pub applyable: bool,
    pub size_bytes: u64,
    pub modified_at: Option<i64>,
    pub sha256: String,
    /// 文件内容中出现的 `[Section]` 名称。
    pub sections: Vec<String>,
    /// 截断后的内容预览，最多 4 KiB。
    pub content: String,
    pub truncated: bool,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct NetworkdConfigsResponse {
    pub files: Vec<NetworkdConfigFile>,
    pub collected_at: i64,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct FirewallChain {
    pub name: String,
    /// nftables 链类型，例如 `filter`、`nat`。
    pub kind: Option<String>,
    /// `input`、`forward`、`output` 等钩子。
    pub hook: Option<String>,
    pub priority: Option<i64>,
    pub policy: Option<String>,
    pub rule_count: u32,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct FirewallTable {
    pub family: String,
    pub name: String,
    pub chains: Vec<FirewallChain>,
    pub rule_count: u32,
    pub set_count: u32,
    pub map_count: u32,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct FirewallResponse {
    pub tables: Vec<FirewallTable>,
    pub rule_count: u32,
    /// 规则集超过解析上限时为 true，页面必须提示结果被裁剪。
    pub truncated: bool,
    pub collected_at: i64,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct NetworkServiceState {
    pub unit: String,
    pub installed: bool,
    pub active_state: Option<String>,
    pub sub_state: Option<String>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct NetworkServicesResponse {
    pub services: Vec<NetworkServiceState>,
    pub collected_at: i64,
}

/// 候选配置的结构化输入：由服务端渲染为 networkd INI 文本，避免前端拼配置。
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct NetworkCandidateSpec {
    /// 受控文件名，例如 `20-wired.network`。
    pub name: String,
    /// `[Match] Name=` 模式，支持 `*` 与 `?`。
    pub match_names: Vec<String>,
    pub dhcp: bool,
    /// CIDR 地址，例如 `192.168.8.50/24`。
    pub addresses: Vec<String>,
    pub gateway: Option<String>,
    pub dns: Vec<String>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct NetworkCandidatePreviewRequest {
    pub spec: NetworkCandidateSpec,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct NetworkCandidatePreviewResponse {
    pub name: String,
    /// 服务端渲染出的候选文件全文。
    pub content: String,
    pub match_names: Vec<String>,
    pub addresses: Vec<String>,
    pub dhcp: bool,
    pub warnings: Vec<String>,
    /// 命中受保护接口时给出拒绝原因；不为空时不得应用。
    pub blocked_reason: Option<String>,
    pub management_ip: Option<String>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct NetworkConfigApplyRequest {
    pub name: String,
    /// 必须是预览返回的候选全文；服务端会再次完整校验。
    pub content: String,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct NetworkConfigApplyResponse {
    pub transaction_id: String,
    pub name: String,
    /// 自动回滚时刻，Unix 秒。
    pub rollback_at: i64,
    pub interfaces: Vec<String>,
    pub note: String,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct NetworkConfigConfirmRequest {
    pub transaction_id: String,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkTransactionPhase {
    /// 已应用，等待管理员确认；超时自动回滚。
    Pending,
    /// 管理员已确认，变更提交。
    Confirmed,
    /// 已恢复旧配置。
    RolledBack,
    /// 恢复失败或事务异常，需要人工检查。
    Failed,
    /// 找不到事务。
    Unknown,
}

impl NetworkTransactionPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Confirmed => "confirmed",
            Self::RolledBack => "rolled_back",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
        }
    }
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct NetworkTransactionResponse {
    pub transaction_id: String,
    pub name: String,
    pub phase: NetworkTransactionPhase,
    pub rollback_at: Option<i64>,
    pub detail: Option<String>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct NetworkConfigConfirmResponse {
    pub transaction_id: String,
    pub phase: NetworkTransactionPhase,
    pub note: String,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct NetworkConfigRollbackRequest {
    pub transaction_id: String,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct NetworkConfigRollbackResponse {
    pub transaction_id: String,
    pub phase: NetworkTransactionPhase,
    pub note: String,
}
