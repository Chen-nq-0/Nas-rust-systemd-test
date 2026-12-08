//! 浏览器与主服务共用的 HTTP 请求和响应类型。

use serde::{Deserialize, Serialize};

pub mod network;
pub mod privd;

pub use network::*;

pub const HEALTH_PATH: &str = "/api/v1/health";
pub const AUTH_STATUS_PATH: &str = "/api/v1/auth/status";
pub const AUTH_BOOTSTRAP_PATH: &str = "/api/v1/auth/bootstrap";
pub const AUTH_LOGIN_PATH: &str = "/api/v1/auth/login";
pub const AUTH_LOGOUT_PATH: &str = "/api/v1/auth/logout";
pub const AUTH_ME_PATH: &str = "/api/v1/auth/me";
pub const AUTH_SESSIONS_PATH: &str = "/api/v1/auth/sessions";
pub const AUTH_PASSWORD_PATH: &str = "/api/v1/auth/password";
pub const USERS_PATH: &str = "/api/v1/users";
pub const AUDIT_PATH: &str = "/api/v1/audit";
pub const JOBS_PATH: &str = "/api/v1/jobs";
pub const EVENTS_PATH: &str = "/api/v1/events";
pub const JOB_KIND_DATABASE_OPTIMIZE: &str = "database.optimize";
pub const SYSTEM_SERVICES_PATH: &str = "/api/v1/system/services";
pub const SYSTEM_LOGS_PATH: &str = "/api/v1/system/logs";
/// 允许读取运行日志的白名单 unit。
pub const SYSTEM_LOG_UNITS: [&str; 2] = ["nasd.service", "nas-privd.service"];
pub const STORAGE_DISKS_PATH: &str = "/api/v1/storage/disks";
pub const STORAGE_MOUNTS_PATH: &str = "/api/v1/storage/mounts";
pub const LINUX_USERS_PATH: &str = "/api/v1/linux-users";
pub const SHARES_PATH: &str = "/api/v1/shares";
pub const NETWORK_OVERVIEW_PATH: &str = "/api/v1/network/overview";
pub const LINUX_GROUPS_PATH: &str = "/api/v1/linux-groups";
pub const SHARE_CONFIRM_HEADER: &str = "x-nas-confirm";
pub const FILES_PATH: &str = "/api/v1/files";
pub const FILE_UPLOADS_PATH: &str = "/api/v1/files/uploads";
pub const FILE_TRASH_PATH: &str = "/api/v1/files/trash";
pub const SYSTEM_METRICS_EVENTS_PATH: &str = "/api/v1/system/metrics/events";
pub const SYSTEM_METRICS_PATH: &str = "/api/v1/system/metrics";

pub const SESSION_COOKIE_NAME: &str = "nas_session";

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HealthStatus {
    Ok,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct HealthResponse {
    pub status: HealthStatus,
    pub version: String,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UserRole {
    Admin,
    User,
    Readonly,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct UserSummary {
    pub id: String,
    pub username: String,
    pub role: UserRole,
    pub disabled: bool,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct AuthStatusResponse {
    pub initialized: bool,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct BootstrapRequest {
    /// Web 用户名以汉字、英文字母或数字开头，后续也可使用 `.`、`-`、`_`。
    /// 含汉字时允许 2 到 32 个字符，纯 ASCII 时允许 3 到 32 个字符。
    pub username: String,
    pub password: String,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct SessionInfo {
    pub id: i64,
    pub created_at: i64,
    pub last_seen_at: i64,
    pub expires_at: i64,
    pub source_ip: Option<String>,
    pub current: bool,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct SessionsResponse {
    pub sessions: Vec<SessionInfo>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RevokedSessionsResponse {
    pub revoked: u64,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ChangePasswordRequest {
    pub current_password: String,
    pub new_password: String,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct UpdateUserRequest {
    pub role: Option<UserRole>,
    pub disabled: Option<bool>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct SessionResponse {
    pub user: UserSummary,
    /// 会话过期的 Unix 秒数。
    pub expires_at: i64,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct CreateUserRequest {
    /// Web 用户名以汉字、英文字母或数字开头，后续也可使用 `.`、`-`、`_`。
    /// 含汉字时允许 2 到 32 个字符，纯 ASCII 时允许 3 到 32 个字符。
    pub username: String,
    pub password: String,
    pub role: UserRole,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct UsersResponse {
    pub users: Vec<UserSummary>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditOutcome {
    Success,
    Failure,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct AuditEventSummary {
    pub id: i64,
    pub occurred_at: i64,
    pub actor_name: String,
    pub action: String,
    pub target: Option<String>,
    pub outcome: AuditOutcome,
    pub detail: Option<String>,
    pub source_ip: Option<String>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct AuditResponse {
    pub events: Vec<AuditEventSummary>,
    pub next_before: Option<i64>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct PruneAuditRequest {
    /// 只删除该时间点（Unix 秒）之前的事件；缺省表示全部。
    pub before: Option<i64>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct PruneAuditResponse {
    pub removed: u64,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MountCapacity {
    pub mount_point: String,
    pub filesystem: String,
    pub source: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DiskIo {
    pub device: String,
    pub read_bytes_per_second: Option<f64>,
    pub write_bytes_per_second: Option<f64>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NetworkInterfaceMetrics {
    pub name: String,
    pub operstate: Option<String>,
    pub carrier: Option<bool>,
    pub receive_bytes_per_second: Option<f64>,
    pub transmit_bytes_per_second: Option<f64>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TemperatureReading {
    pub sensor: String,
    pub celsius: f64,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum KeyServiceState {
    Known {
        active_state: String,
        sub_state: String,
    },
    NotFound,
    Unavailable,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyServiceMetrics {
    pub unit: String,
    pub state: KeyServiceState,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    File,
    Directory,
    Symlink,
    Other,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    pub name: String,
    /// 相对共享根目录的路径，根目录本身为空字符串。
    pub path: String,
    pub kind: FileKind,
    /// 目录与特殊文件为 0。
    pub size: u64,
    /// 修改时间（Unix 秒），无法读取时为 0。
    pub modified: i64,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListSort {
    Name,
    Size,
    Modified,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListOrder {
    Ascending,
    Descending,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilesResponse {
    pub path: String,
    pub entries: Vec<FileEntry>,
    pub total: u32,
    pub page: u32,
    pub page_size: u32,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewKind {
    Text,
    Binary,
    Unsupported,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewResponse {
    pub entry: FileEntry,
    pub kind: PreviewKind,
    /// 仅文本预览返回，最多 64 KiB。
    pub text: Option<String>,
    pub truncated: bool,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashEntry {
    pub id: String,
    pub original_path: String,
    pub name: String,
    pub kind: FileKind,
    pub size: u64,
    pub deleted_at: i64,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashResponse {
    pub entries: Vec<TrashEntry>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathRequest {
    pub path: String,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenameRequest {
    pub path: String,
    pub name: String,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferRequest {
    pub from: String,
    pub to: String,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadStartRequest {
    pub path: String,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadStartResponse {
    pub id: String,
    pub received: u64,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadStatusResponse {
    pub id: String,
    pub path: String,
    pub received: u64,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadChunkResponse {
    pub received: u64,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartitionInfo {
    pub name: String,
    pub size_bytes: u64,
    pub filesystem: Option<String>,
    pub uuid: Option<String>,
    pub mount_point: Option<String>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskInfo {
    pub name: String,
    pub model: Option<String>,
    pub serial: Option<String>,
    /// 传输总线，例如 `ata`、`usb`、`nvme`。
    pub bus: Option<String>,
    pub size_bytes: u64,
    pub rotational: bool,
    pub removable: bool,
    pub partitions: Vec<PartitionInfo>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisksResponse {
    pub disks: Vec<DiskInfo>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SmartHealth {
    pub device: String,
    pub passed: Option<bool>,
    pub temperature_celsius: Option<f64>,
    pub power_on_hours: Option<u64>,
    pub reallocated_sectors: Option<u64>,
    pub percentage_used: Option<f64>,
    pub message: Option<String>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct MountRequest {
    /// 块设备名，例如 `sdb1`。
    pub device: String,
    /// 受控挂载点，例如 `/data/mnt/data2`。
    pub mount_point: String,
    /// 文件系统类型，必须在允许列表内。
    pub filesystem: String,
    /// 二次确认：必须与 `mount_point` 完全一致。
    pub confirm: String,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct MountResponse {
    pub device: String,
    pub mount_point: String,
    pub filesystem: String,
}

/// 一个 Samba 共享的受控配置。字段都经过校验后才会写入 smb.conf。
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ShareSpec {
    pub name: String,
    pub path: String,
    pub read_only: bool,
    pub valid_users: Vec<String>,
    pub valid_groups: Vec<String>,
    pub create_mask: String,
    pub browseable: bool,
}

/// Linux 用户与 Samba 账号的合并视图。
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct LinuxUserStatus {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub home: String,
    pub shell: String,
    /// SMB 禁用状态，未设置 SMB 账号时为空。
    pub locked: Option<bool>,
    pub samba: bool,
    pub managed: bool,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct SambaStatusInfo {
    pub installed: bool,
    pub active_state: String,
    pub sub_state: String,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct LinuxUsersResponse {
    pub users: Vec<LinuxUserStatus>,
    #[serde(default)]
    pub groups: Vec<LinuxGroup>,
    pub samba: SambaStatusInfo,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct SharesResponse {
    pub shares: Vec<ShareSpec>,
    pub samba: SambaStatusInfo,
    pub revision: String,
    /// 存在一项未确认结果的共享配置变更。
    pub pending: bool,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct CreateLinuxUserRequest {
    pub name: String,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct SetLinuxUserLockedRequest {
    pub locked: bool,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Deserialize, Serialize)]
pub struct SetSambaPasswordRequest {
    pub password: String,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct LinuxGroup {
    pub name: String,
    pub gid: u32,
    pub members: Vec<String>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct SetLinuxGroupsRequest {
    pub groups: Vec<String>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct SambaLogs {
    pub lines: Vec<String>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ShareAcl {
    pub uid: u32,
    pub gid: u32,
    pub mode: u32,
    pub entries: String,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AclPrincipal {
    User,
    Group,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct SetShareAclRequest {
    pub kind: AclPrincipal,
    pub name: String,
    /// 权限为 `rwx` 形式。空值表示移除该条目。
    pub permissions: Option<String>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct SystemLogsResponse {
    pub unit: String,
    /// 按时间倒序（最新在前）。
    pub lines: Vec<String>,
    pub truncated: bool,
    pub collected_at: i64,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct NetworkAddress {
    /// `inet` 或 `inet6`。
    pub family: String,
    pub address: String,
    pub prefix_len: u8,
    pub interface: String,
    pub scope: Option<String>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct NetworkInterface {
    pub name: String,
    pub mac: Option<String>,
    pub mtu: Option<u64>,
    pub operstate: Option<String>,
    pub carrier: Option<bool>,
    pub speed_mbps: Option<u64>,
    pub duplex: Option<String>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct NetworkRoute {
    pub family: String,
    pub destination: String,
    pub gateway: Option<String>,
    pub device: Option<String>,
    pub table: Option<String>,
    pub metric: Option<u32>,
    pub default: bool,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct DnsConfig {
    pub nameservers: Vec<String>,
    pub search: Vec<String>,
    pub source: String,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct NetworkOverviewResponse {
    pub interfaces: Vec<NetworkInterface>,
    pub addresses: Vec<NetworkAddress>,
    pub routes: Vec<NetworkRoute>,
    pub dns: DnsConfig,
    /// `/proc/net/tcp{,6,udp,udp6}` 的连接状态汇总。
    pub connections: NetworkConnectionCounts,
    pub collected_at: i64,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SystemMetricsResponse {
    pub host_name: String,
    pub kernel_version: String,
    /// 系统运行时间（秒）。
    pub uptime_seconds: u64,
    pub cpu_cores: u32,
    /// 约 250 毫秒采样窗口内的整机 CPU 使用率，缺少有效增量时为 null。
    pub cpu_usage_percent: Option<f64>,
    pub memory_total_bytes: u64,
    pub memory_available_bytes: u64,
    pub memory_used_bytes: u64,
    pub swap_total_bytes: u64,
    pub swap_used_bytes: u64,
    pub load_one: f64,
    pub load_five: f64,
    pub load_fifteen: f64,
    /// 采集时间，Unix 秒。
    pub collected_at: i64,
    pub mounts: Option<Vec<MountCapacity>>,
    pub disk_io: Option<Vec<DiskIo>>,
    pub network: Option<Vec<NetworkInterfaceMetrics>>,
    pub temperatures: Option<Vec<TemperatureReading>>,
    pub services: Vec<KeyServiceMetrics>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct JobSummary {
    pub id: String,
    pub kind: String,
    pub state: JobState,
    pub progress: u8,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub error: Option<String>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct JobsResponse {
    pub jobs: Vec<JobSummary>,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct CreateJobRequest {
    pub kind: String,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ServiceStatusResponse {
    pub unit: String,
    pub active_state: String,
    pub sub_state: String,
    pub unit_file_state: String,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    NotFound,
    MethodNotAllowed,
    ServiceUnavailable,
    Unauthorized,
    Forbidden,
    Conflict,
    Validation,
    RateLimited,
    Internal,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ErrorDetail {
    pub code: ErrorCode,
    pub message: String,
}

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ErrorResponse {
    pub error: ErrorDetail,
}
