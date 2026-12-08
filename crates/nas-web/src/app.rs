use std::{borrow::Cow, time::Duration};

use gpui::{
    Animation, AnimationExt, App, ClickEvent, Context, Entity, Focusable, KeyBinding, Render,
    Window, WindowOptions, canvas, div, prelude::*, px, rgb, rgba,
};
use wasm_bindgen::prelude::wasm_bindgen;

use nas_protocol::{
    AclPrincipal, AuditEventSummary, AuditOutcome, DiskInfo, FileEntry, FileKind, FirewallResponse,
    JobState, JobSummary, LinuxUserStatus, ListOrder, ListSort, MountCapacity, MountRequest,
    NetworkCandidatePreviewResponse, NetworkCandidateSpec, NetworkConfigApplyResponse,
    NetworkOverviewResponse, NetworkServiceState, NetworkServicesResponse, NetworkdConfigsResponse,
    PreviewKind, PreviewResponse, SambaStatusInfo, SessionInfo, SetShareAclRequest, ShareSpec,
    SmartHealth, SystemLogsResponse, SystemMetricsResponse, TrashEntry, UserRole, UserSummary,
};

use crate::dashboard::{self, MetricHistory};
use crate::icons::{self, Icon};
use crate::input::{
    Backspace, Copy, Cut, Delete, End, Home, Left, NextField, Paste, PreviousField, Right,
    SelectAll, Submit, TEXT_FIELD_CONTEXT, TextField,
};
use crate::motion;
use crate::neon;
use crate::platform::{
    self, AuthProbe, PlatformEvent, RowActionKind, SelectedFile, ServerStatus, files_api, logs_api,
    network_api, shares_api, storage_api,
};
use crate::shell;
use crate::theme;

const OVERVIEW_DESCRIPTION: &str = "中文渲染验证：你好，世界。文件、存储、共享、网络。";
const FILES_DESCRIPTION: &str = "选择或拖放一个文件，再上传到同源测试服务。上限 1 MiB。";
const STORAGE_DESCRIPTION: &str = "存储中心：磁盘、分区、文件系统、UUID、挂载点与 SMART 健康。受控挂载只允许写入 /data/mnt/<名称>。";
const SHARES_DESCRIPTION: &str = "共享中心：受控生成 Samba 配置；Linux 用户与 SMB 密码独立于 Web 账号。未安装 Samba 时只能查看已保存的配置。";
const NETWORK_DESCRIPTION: &str =
    "网络中心：网卡、地址、路由与 DNS 的只读视图；网络配置变更需先预览并确认回滚。";
const MOUNT_FILESYSTEMS: [&str; 5] = ["xfs", "ext4", "btrfs", "vfat", "exfat"];
const TASKS_DESCRIPTION: &str =
    "任务由主服务真实执行；列表通过 SSE 实时更新，断线后自动重连并重新同步。";
const CONNECTION_FAILURE: &str = "无法读取主服务状态，请刷新页面重试。";

#[derive(Clone, PartialEq, Eq)]
enum AuthState {
    Checking,
    Setup,
    Login,
    SignedIn(UserSummary),
    Fixture,
    Error(String),
}

enum MetricsConnection {
    Connecting,
    Live,
    Reconnecting,
    Closed,
}

impl MetricsConnection {
    fn description(&self) -> (&'static str, u32) {
        match self {
            Self::Connecting => ("正在连接指标流", shell::muted()),
            Self::Live => ("指标实时更新", 0x216047),
            Self::Reconnecting => ("指标连接已断开，正在重连", 0x8d3b29),
            Self::Closed => ("指标连接已关闭，请刷新", 0x8d3b29),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NoticeLevel {
    Info,
    Success,
    Error,
}

/// 居中危险确认弹窗的内容：标题、说明、确认按钮文案与要执行的动作。
#[derive(Clone)]
struct DangerConfirm {
    id: String,
    title: String,
    detail: String,
    confirm_label: String,
    action: RowActionKind,
}

#[derive(Clone)]
struct Notice {
    at: i64,
    level: NoticeLevel,
    message: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JobFilter {
    All,
    Running,
    Failed,
    Succeeded,
}

impl JobFilter {
    fn label(self) -> &'static str {
        match self {
            Self::All => "全部任务",
            Self::Running => "进行中",
            Self::Failed => "失败",
            Self::Succeeded => "成功",
        }
    }

    fn matches(self, state: JobState) -> bool {
        match self {
            Self::All => true,
            Self::Running => matches!(state, JobState::Queued | JobState::Running),
            Self::Failed => state == JobState::Failed,
            Self::Succeeded => state == JobState::Succeeded,
        }
    }

    fn next(self) -> Self {
        match self {
            Self::All => Self::Running,
            Self::Running => Self::Failed,
            Self::Failed => Self::Succeeded,
            Self::Succeeded => Self::All,
        }
    }
}

/// 待确认的挂载草稿：确认按钮点击后再调用后端。
#[derive(Clone, PartialEq, Eq)]
struct MountDraft {
    device: String,
    mount_point: String,
    filesystem: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Route {
    Overview,
    Files,
    Storage,
    Shares,
    Network,
    Tasks,
    Account,
    Users,
    Audit,
}

impl Route {
    const ALL: [Self; 9] = [
        Self::Overview,
        Self::Files,
        Self::Storage,
        Self::Shares,
        Self::Network,
        Self::Tasks,
        Self::Account,
        Self::Users,
        Self::Audit,
    ];

    fn from_location() -> Self {
        let path = platform::current_route();
        if let Some(route) = Self::ALL.into_iter().find(|route| route.path() == path) {
            return route;
        }
        let route = Self::Overview;
        platform::replace_route(route.path());
        route
    }

    fn path(self) -> &'static str {
        match self {
            Self::Overview => "/",
            Self::Files => "/files",
            Self::Storage => "/storage",
            Self::Shares => "/shares",
            Self::Network => "/network",
            Self::Tasks => "/tasks",
            Self::Account => "/account",
            Self::Users => "/users",
            Self::Audit => "/audit",
        }
    }

    fn link_id(self) -> &'static str {
        match self {
            Self::Overview => "nas-overview",
            Self::Files => "nas-files",
            Self::Storage => "nas-storage",
            Self::Shares => "nas-shares",
            Self::Network => "nas-network",
            Self::Tasks => "nas-tasks",
            Self::Account => "nas-account",
            Self::Users => "nas-users",
            Self::Audit => "nas-audit",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Overview => Icon::Overview,
            Self::Files => Icon::Files,
            Self::Storage => Icon::Storage,
            Self::Shares => Icon::Shares,
            Self::Network => Icon::Network,
            Self::Tasks => Icon::Tasks,
            Self::Account => Icon::Account,
            Self::Users => Icon::Users,
            Self::Audit => Icon::Audit,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Overview => "概览",
            Self::Files => "文件",
            Self::Storage => "存储",
            Self::Shares => "共享",
            Self::Network => "网络",
            Self::Tasks => "任务",
            Self::Account => "账户",
            Self::Users => "用户",
            Self::Audit => "审计",
        }
    }

    fn admin_only(self) -> bool {
        matches!(self, Self::Users | Self::Audit)
    }

    fn description(self, fixture: bool) -> &'static str {
        match self {
            Self::Overview if fixture => OVERVIEW_DESCRIPTION,
            Self::Overview => "CPU、内存、负载与主机信息。",
            Self::Files if fixture => FILES_DESCRIPTION,
            Self::Files => "浏览、上传与管理共享目录。",
            Self::Storage => STORAGE_DESCRIPTION,
            Self::Shares => SHARES_DESCRIPTION,
            Self::Network => NETWORK_DESCRIPTION,
            Self::Tasks => TASKS_DESCRIPTION,
            Self::Account => "修改密码并管理已登录的会话。",
            Self::Users => "管理员可以禁用账号、调整角色或删除用户。",
            Self::Audit => "按时间倒序展示操作审计记录。",
        }
    }
}

struct Prototype {
    route: Route,
    server: ServerStatus,
    auth: AuthState,
    auth_busy: bool,
    auth_error: Option<String>,
    password_visible: bool,
    field: Entity<TextField>,
    username_field: Entity<TextField>,
    password_field: Entity<TextField>,
    confirm_field: Entity<TextField>,
    current_password_field: Entity<TextField>,
    new_password_field: Entity<TextField>,
    new_confirm_field: Entity<TextField>,
    password_busy: bool,
    password_status: Option<String>,
    password_error: Option<String>,
    sessions: Vec<SessionInfo>,
    sessions_loading: bool,
    sessions_error: Option<String>,
    sessions_note: Option<String>,
    new_username_field: Entity<TextField>,
    new_user_password_field: Entity<TextField>,
    new_user_role: UserRole,
    users: Vec<UserSummary>,
    users_loading: bool,
    users_error: Option<String>,
    users_note: Option<String>,
    pending_delete: Option<String>,
    /// 居中弹窗：危险动作确认（当前用于删除用户）。
    danger_confirm: Option<DangerConfirm>,
    audit_events: Vec<AuditEventSummary>,
    audit_loading: bool,
    audit_error: Option<String>,
    audit_note: Option<String>,
    audit_next_before: Option<i64>,
    selected_file: Option<SelectedFile>,
    uploading: bool,
    file_status: Option<String>,
    download_status: Option<String>,
    jobs: Vec<JobSummary>,
    jobs_loading: bool,
    jobs_error: Option<String>,
    jobs_note: Option<String>,
    metrics: Option<SystemMetricsResponse>,
    metric_history: MetricHistory,
    files_path: String,
    files_entries: Vec<FileEntry>,
    files_total: u32,
    files_page: u32,
    files_sort: ListSort,
    files_order: ListOrder,
    files_loading: bool,
    files_error: Option<String>,
    files_note: Option<String>,
    files_selected: Option<String>,
    /// 当前展开「更多操作」的文件路径（同一时刻只展开一行）。
    files_more: Option<String>,
    /// 正在播删除动画的路径：先淡出收高，动画结束后再刷新列表。
    files_removing: Option<String>,
    files_preview: Option<PreviewResponse>,
    files_trash: Vec<TrashEntry>,
    files_trash_open: bool,
    upload: Option<UploadState>,
    new_dir_field: Entity<TextField>,
    rename_field: Entity<TextField>,
    target_field: Entity<TextField>,
    storage_disks: Vec<DiskInfo>,
    storage_loading: bool,
    storage_error: Option<String>,
    storage_note: Option<String>,
    /// 按设备名缓存的 SMART 结果，允许每块磁盘各自展示健康状态。
    storage_smart: std::collections::HashMap<String, SmartHealth>,
    storage_smart_loading: Option<String>,
    storage_mount: Option<MountDraft>,
    storage_unmount: Option<String>,
    storage_capacity: Option<Vec<MountCapacity>>,
    /// 交换空间（总量, 已用），来自同一次 metrics 查询。
    storage_swap: Option<(u64, u64)>,
    shares: Vec<ShareSpec>,
    linux_users: Vec<LinuxUserStatus>,
    samba_status: Option<SambaStatusInfo>,
    shares_loading: bool,
    shares_error: Option<String>,
    shares_note: Option<String>,
    share_read_only: bool,
    pending_share_create: Option<ShareSpec>,
    /// 创建共享表单是否展开（默认收起，点「新建共享」才展开）。
    share_form_open: bool,
    pending_share_delete: Option<String>,
    shares_revision: String,
    shares_pending: bool,
    editing_share: Option<String>,
    pending_share_edit: Option<ShareSpec>,
    acl_share: Option<String>,
    acl_entries: Option<String>,
    acl_kind_group: bool,
    acl_principal_field: Entity<TextField>,
    acl_permissions_field: Entity<TextField>,
    network: Option<NetworkOverviewResponse>,
    network_loading: bool,
    network_error: Option<String>,
    networkd: Option<NetworkdConfigsResponse>,
    networkd_loading: bool,
    networkd_error: Option<String>,
    firewall: Option<FirewallResponse>,
    firewall_loading: bool,
    firewall_error: Option<String>,
    network_services: Option<NetworkServicesResponse>,
    network_services_loading: bool,
    network_services_error: Option<String>,
    candidate_dhcp: bool,
    candidate_preview: Option<NetworkCandidatePreviewResponse>,
    candidate_loading: bool,
    candidate_error: Option<String>,
    candidate_note: Option<String>,
    network_pending: Option<NetworkConfigApplyResponse>,
    notifications: Vec<Notice>,
    unread_notices: usize,
    notifications_open: bool,
    toast: Option<Notice>,
    hovered_nav: Option<usize>,
    previous_route_index: usize,
    job_filter: JobFilter,
    audit_failed_only: bool,
    system_logs: Option<SystemLogsResponse>,
    system_logs_loading: bool,
    system_logs_error: Option<String>,
    candidate_name_field: Entity<TextField>,
    candidate_match_field: Entity<TextField>,
    candidate_address_field: Entity<TextField>,
    candidate_gateway_field: Entity<TextField>,
    candidate_dns_field: Entity<TextField>,
    groups: Vec<nas_protocol::LinuxGroup>,
    group_field: Entity<TextField>,
    pending_group_delete: Option<String>,
    pending_user_delete: Option<String>,
    pending_password_user: Option<String>,
    share_name_field: Entity<TextField>,
    share_path_field: Entity<TextField>,
    linux_user_field: Entity<TextField>,
    smb_password_field: Entity<TextField>,
    mount_filesystem: &'static str,
    mount_device_field: Entity<TextField>,
    mount_name_field: Entity<TextField>,
    metrics_loading: bool,
    metrics_request_id: u64,
    metrics_stream: Option<platform::MetricsSubscription>,
    metrics_connection: MetricsConnection,
    metrics_error: Option<String>,
}

/// 原型启动时创建的全部文本字段，集中传递以避免超长参数列表。
struct Fields {
    search: Entity<TextField>,
    username: Entity<TextField>,
    password: Entity<TextField>,
    confirm: Entity<TextField>,
    current_password: Entity<TextField>,
    new_password: Entity<TextField>,
    new_confirm: Entity<TextField>,
    new_username: Entity<TextField>,
    new_user_password: Entity<TextField>,
    mount_device: Entity<TextField>,
    mount_name: Entity<TextField>,
}

impl Prototype {
    fn new(route: Route, fields: Fields, window: &Window, cx: &mut Context<Self>) -> Self {
        theme::init();
        let Fields {
            search: field,
            username: username_field,
            password: password_field,
            confirm: confirm_field,
            current_password: current_password_field,
            new_password: new_password_field,
            new_confirm: new_confirm_field,
            new_username: new_username_field,
            new_user_password: new_user_password_field,
            mount_device: mount_device_field,
            mount_name: mount_name_field,
        } = fields;
        let candidate_name_field = cx.new(|cx| {
            TextField::with_options(
                "候选文件名，例如 20-wired.network",
                "nas-network-candidate-name",
                false,
                Some("nas-box-network-candidate-name"),
                cx,
            )
        });
        let candidate_match_field = cx.new(|cx| {
            TextField::with_options(
                "接口匹配，例如 en* 或 enp1s0",
                "nas-network-candidate-match",
                false,
                Some("nas-box-network-candidate-match"),
                cx,
            )
        });
        let candidate_address_field = cx.new(|cx| {
            TextField::with_options(
                "静态地址，例如 192.168.8.50/24（可用逗号分隔）",
                "nas-network-candidate-address",
                false,
                Some("nas-box-network-candidate-address"),
                cx,
            )
        });
        let candidate_gateway_field = cx.new(|cx| {
            TextField::with_options(
                "网关，例如 192.168.8.1（可留空）",
                "nas-network-candidate-gateway",
                false,
                Some("nas-box-network-candidate-gateway"),
                cx,
            )
        });
        let candidate_dns_field = cx.new(|cx| {
            TextField::with_options(
                "DNS，例如 1.1.1.1（可留空）",
                "nas-network-candidate-dns",
                false,
                Some("nas-box-network-candidate-dns"),
                cx,
            )
        });
        let receiver = platform::events_receiver();
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(event) = receiver.recv().await {
                let result = match event {
                    PlatformEvent::Metrics(request_id, event) => this.update(cx, |view, cx| {
                        view.update_metrics_stream(request_id, event, cx);
                    }),
                    PlatformEvent::RouteChanged => this.update_in(cx, |view, _, cx| {
                        view.set_page(Route::from_location(), cx);
                    }),
                    PlatformEvent::FocusTextField => this.update_in(cx, |view, window, cx| {
                        if view.is_fixture() && view.route == Route::Overview {
                            let focus = view.field.read(cx).focus_handle(cx);
                            if !focus.is_focused(window) {
                                window.focus(&focus, cx);
                            }
                        }
                    }),
                    PlatformEvent::BlurTextField => this.update_in(cx, |view, window, cx| {
                        if view.field.read(cx).focus_handle(cx).is_focused(window) {
                            window.blur(cx);
                        }
                    }),
                    PlatformEvent::FileNotice(message) => this.update_in(cx, |view, _, cx| {
                        if view.is_fixture() && view.route == Route::Files {
                            view.show_file_status(message.to_owned(), cx);
                        }
                    }),
                    PlatformEvent::File(file) => this.update_in(cx, |view, _, cx| {
                        if view.is_fixture() && view.route == Route::Files {
                            view.select_file(file, cx);
                        } else if view.route == Route::Files {
                            view.start_chunked_upload(file, cx);
                        }
                    }),
                    PlatformEvent::SubmitAuth => this.update(cx, |view, cx| view.submit_auth(cx)),
                    PlatformEvent::FocusNextAuthField => this.update_in(cx, |view, window, cx| {
                        view.focus_auth_field(1, window, cx);
                    }),
                    PlatformEvent::FocusPreviousAuthField => {
                        this.update_in(cx, |view, window, cx| {
                            view.focus_auth_field(-1, window, cx);
                        })
                    }
                    PlatformEvent::JobsResync => this.update(cx, |view, cx| {
                        if view.route == Route::Tasks {
                            view.refresh_jobs(cx);
                        }
                    }),
                    PlatformEvent::JobEvent(job) => {
                        this.update(cx, |view, cx| view.upsert_job(job, cx))
                    }
                    PlatformEvent::JobsOffline => this.update(cx, |view, cx| {
                        view.jobs_note = Some("任务事件连接已断开，正在自动重连并同步…".to_owned());
                        cx.notify();
                    }),
                    PlatformEvent::RowAction(action) => {
                        this.update(cx, |view, cx| view.apply_row_action(action, cx))
                    }
                    PlatformEvent::HoverNav(index) => this.update(cx, |view, cx| {
                        view.hovered_nav = index;
                        cx.notify();
                    }),
                };
                if result.is_err() {
                    break;
                }
            }
        })
        .detach();

        cx.spawn_in(window, async move |this, cx| {
            let server = platform::read_server_status().await;
            let fixture = matches!(server, ServerStatus::Fixture);
            let probe = if fixture {
                None
            } else {
                Some(platform::probe().await)
            };
            let _ = this.update_in(cx, |view, window, cx| {
                view.server = server;
                view.auth = if fixture {
                    AuthState::Fixture
                } else {
                    match probe {
                        Some(Ok(AuthProbe::Setup)) => AuthState::Setup,
                        Some(Ok(AuthProbe::Login)) => AuthState::Login,
                        Some(Ok(AuthProbe::SignedIn(user))) => AuthState::SignedIn(user),
                        Some(Err(error)) => AuthState::Error(error),
                        None => AuthState::Error("无法读取登录状态".to_owned()),
                    }
                };
                if let AuthState::Error(error) = &view.auth {
                    view.auth_error = Some(error.clone());
                }
                if matches!(view.auth, AuthState::SignedIn(_))
                    && let Err(error) = platform::subscribe_jobs(platform::events_sender())
                {
                    view.jobs_error = Some(error);
                }
                view.sync_accessible_page();
                if matches!(view.auth, AuthState::SignedIn(_)) {
                    view.refresh_current_route(cx);
                }
                if matches!(view.auth, AuthState::Setup | AuthState::Login) {
                    window.focus(&view.username_field.read(cx).focus_handle(cx), cx);
                } else if view.is_fixture() && view.route == Route::Overview {
                    window.focus(&view.field.read(cx).focus_handle(cx), cx);
                }
                platform::clear_startup_status();
                cx.notify();
            });
        })
        .detach();

        Self {
            route,
            server: ServerStatus::Checking,
            auth: AuthState::Checking,
            auth_busy: false,
            auth_error: None,
            password_visible: false,
            field,
            username_field,
            password_field,
            confirm_field,
            current_password_field,
            new_password_field,
            new_confirm_field,
            password_busy: false,
            password_status: None,
            password_error: None,
            sessions: Vec::new(),
            sessions_loading: false,
            sessions_error: None,
            sessions_note: None,
            new_username_field,
            new_user_password_field,
            new_user_role: UserRole::User,
            users: Vec::new(),
            users_loading: false,
            users_error: None,
            users_note: None,
            pending_delete: None,
            danger_confirm: None,
            audit_events: Vec::new(),
            audit_loading: false,
            audit_error: None,
            audit_note: None,
            audit_next_before: None,
            selected_file: None,
            uploading: false,
            file_status: None,
            download_status: None,
            jobs: Vec::new(),
            jobs_loading: false,
            jobs_error: None,
            jobs_note: None,
            metrics: None,
            metric_history: MetricHistory::default(),
            files_path: String::new(),
            files_entries: Vec::new(),
            files_total: 0,
            files_page: 1,
            files_sort: ListSort::Name,
            files_order: ListOrder::Ascending,
            files_loading: false,
            files_error: None,
            files_note: None,
            files_selected: None,
            files_more: None,
            files_removing: None,
            files_preview: None,
            files_trash: Vec::new(),
            files_trash_open: false,
            upload: None,
            new_dir_field: cx.new(|cx| {
                TextField::with_options(
                    "新目录名称",
                    "nas-files-dir",
                    false,
                    Some("nas-box-files-dir"),
                    cx,
                )
            }),
            rename_field: cx.new(|cx| {
                TextField::with_options(
                    "新名称",
                    "nas-files-name",
                    false,
                    Some("nas-box-files-name"),
                    cx,
                )
            }),
            target_field: cx.new(|cx| {
                TextField::with_options(
                    "目标路径",
                    "nas-files-target",
                    false,
                    Some("nas-box-files-target"),
                    cx,
                )
            }),
            storage_disks: Vec::new(),
            storage_loading: false,
            storage_error: None,
            storage_note: None,
            storage_smart: std::collections::HashMap::new(),
            storage_smart_loading: None,
            storage_mount: None,
            storage_unmount: None,
            storage_capacity: None,
            storage_swap: None,
            mount_filesystem: MOUNT_FILESYSTEMS[0],
            mount_device_field,
            mount_name_field,
            shares: Vec::new(),
            linux_users: Vec::new(),
            samba_status: None,
            shares_loading: false,
            shares_error: None,
            shares_note: None,
            share_read_only: true,
            pending_share_create: None,
            share_form_open: false,
            pending_share_delete: None,
            shares_revision: String::new(),
            shares_pending: false,
            editing_share: None,
            pending_share_edit: None,
            acl_share: None,
            acl_entries: None,
            acl_kind_group: false,
            acl_principal_field: cx.new(|cx| {
                TextField::with_options(
                    "用户或组名",
                    "nas-shares-acl-name",
                    false,
                    Some("nas-box-shares-acl-name"),
                    cx,
                )
            }),
            acl_permissions_field: cx.new(|cx| {
                TextField::with_options(
                    "权限，例如 rwx 或 r-x",
                    "nas-shares-acl-perms",
                    false,
                    Some("nas-box-shares-acl-perms"),
                    cx,
                )
            }),
            network: None,
            network_loading: false,
            network_error: None,
            networkd: None,
            networkd_loading: false,
            networkd_error: None,
            firewall: None,
            firewall_loading: false,
            firewall_error: None,
            network_services: None,
            network_services_loading: false,
            network_services_error: None,
            candidate_dhcp: false,
            candidate_preview: None,
            candidate_loading: false,
            candidate_error: None,
            candidate_note: None,
            network_pending: None,
            notifications: Vec::new(),
            unread_notices: 0,
            notifications_open: false,
            toast: None,
            hovered_nav: None,
            previous_route_index: 0,
            job_filter: JobFilter::All,
            audit_failed_only: false,
            system_logs: None,
            system_logs_loading: false,
            system_logs_error: None,
            candidate_name_field,
            candidate_match_field,
            candidate_address_field,
            candidate_gateway_field,
            candidate_dns_field,
            groups: Vec::new(),
            group_field: cx.new(|cx| {
                TextField::with_options(
                    "共享组名，例如 nas-smb-media",
                    "nas-shares-group",
                    false,
                    Some("nas-box-shares-group"),
                    cx,
                )
            }),
            pending_group_delete: None,
            pending_user_delete: None,
            pending_password_user: None,
            share_name_field: cx.new(|cx| {
                TextField::with_options(
                    "共享名，例如 media",
                    "nas-shares-name",
                    false,
                    Some("nas-box-shares-name"),
                    cx,
                )
            }),
            share_path_field: cx.new(|cx| {
                TextField::with_options(
                    "路径，例如 /data/files/media",
                    "nas-shares-path",
                    false,
                    Some("nas-box-shares-path"),
                    cx,
                )
            }),
            linux_user_field: cx.new(|cx| {
                TextField::with_options(
                    "Linux 用户名，例如 alice",
                    "nas-users-linux",
                    false,
                    Some("nas-box-users-linux"),
                    cx,
                )
            }),
            smb_password_field: cx.new(|cx| {
                TextField::with_options(
                    "SMB 密码（8-128 字符）",
                    "nas-users-smb-password",
                    true,
                    Some("nas-box-users-smb-password"),
                    cx,
                )
            }),
            metrics_loading: false,
            metrics_request_id: 0,
            metrics_stream: None,
            metrics_connection: MetricsConnection::Connecting,
            metrics_error: None,
        }
    }

    /// 登录成功或恢复会话后，按当前路由加载真实数据，避免深链接页面停在空状态。
    fn refresh_current_route(&mut self, cx: &mut Context<Self>) {
        match self.route {
            Route::Overview => self.refresh_metrics(cx),
            Route::Files => self.refresh_files(1, cx),
            Route::Storage => self.refresh_storage(cx),
            Route::Shares => self.refresh_shares(cx),
            Route::Network => self.refresh_network_page(cx),
            Route::Tasks => self.refresh_jobs(cx),
            Route::Account => self.refresh_sessions(cx),
            Route::Users if self.is_admin() => self.refresh_users(cx),
            Route::Audit if self.is_admin() => self.refresh_audit(false, cx),
            _ => {}
        }
    }

    fn set_page(&mut self, route: Route, cx: &mut Context<Self>) {
        if self.route != route {
            if self.route == Route::Overview {
                self.stop_metrics();
            }
            self.previous_route_index = Route::ALL
                .iter()
                .position(|candidate| *candidate == self.route)
                .unwrap_or(0);
            self.route = route;
            if route == Route::Tasks && matches!(self.auth, AuthState::SignedIn(_)) {
                self.refresh_jobs(cx);
            }
            if route == Route::Account && matches!(self.auth, AuthState::SignedIn(_)) {
                self.refresh_sessions(cx);
            }
            if route == Route::Users && self.is_admin() {
                self.refresh_users(cx);
            }
            if route == Route::Audit && self.is_admin() {
                self.refresh_audit(false, cx);
            }
            if route == Route::Overview && matches!(self.auth, AuthState::SignedIn(_)) {
                self.refresh_metrics(cx);
            }
            if route == Route::Files && matches!(self.auth, AuthState::SignedIn(_)) {
                self.refresh_files(1, cx);
            }
            if route == Route::Storage && matches!(self.auth, AuthState::SignedIn(_)) {
                self.refresh_storage(cx);
            }
            if route == Route::Shares && matches!(self.auth, AuthState::SignedIn(_)) {
                self.refresh_shares(cx);
            }
            if route == Route::Network && matches!(self.auth, AuthState::SignedIn(_)) {
                self.refresh_network_page(cx);
            }
            self.sync_accessible_page();
            cx.notify();
        }
    }

    fn render_notifications(&self) -> gpui::AnyElement {
        let mut list = div().w_full().flex().flex_col().gap_1();
        if self.notifications.is_empty() {
            list = list.child(shell::hint(
                "暂无通知。登录、任务、共享、存储和网络操作的结果会显示在这里。",
            ));
        }
        for notice in self.notifications.iter().take(20) {
            let (label, color) = match notice.level {
                NoticeLevel::Info => ("信息", shell::muted()),
                NoticeLevel::Success => ("成功", shell::success()),
                NoticeLevel::Error => ("失败", shell::danger()),
            };
            list = list.child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .p(px(8.))
                    .border_b_1()
                    .border_color(rgb(shell::border()))
                    .child(div().text_sm().text_color(rgb(color)).child(format!(
                        "{label} · {}",
                        platform::format_timestamp(notice.at)
                    )))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(200.))
                            .text_sm()
                            .child(notice.message.clone()),
                    ),
            );
        }
        let panel = shell::card()
            .border_color(rgb(shell::accent_soft_border()))
            .gap_2()
            .shadow_sm()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(shell::section_title("通知中心"))
                    .child(row_button(
                        "notifications-clear".to_owned(),
                        "清空通知".to_owned(),
                        RowActionKind::ClearNotifications,
                    )),
            )
            .child(list);
        if theme::reduced_motion() {
            panel.into_any_element()
        } else {
            panel
                .with_animation(
                    "nas-notifications-panel",
                    Animation::new(theme::motion_duration(180)),
                    |panel, delta| panel.opacity(delta),
                )
                .into_any_element()
        }
    }

    /// 居中危险确认弹窗：遮罩淡入 + 面板轻微放大，Esc/取消/点遮罩关闭。
    ///
    /// GPUI 没有元素级 `transform`，放大用宽度 96%→100% 近似；
    /// 遮罩与面板的点击区都落在真实 DOM 覆盖层上，不依赖 Canvas 命中。
    fn render_danger_confirm(&self, confirm: &DangerConfirm) -> impl IntoElement {
        let cancel = RowActionKind::CloseDangerConfirm;
        let body = div()
            .w_full()
            .flex()
            .flex_col()
            .gap_3()
            .p(px(20.))
            .rounded(px(12.))
            .border_1()
            .border_color(rgb(shell::border()))
            .bg(rgb(shell::panel()))
            .shadow(shell::card_shadow())
            .child(
                div()
                    .text_size(px(17.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(confirm.title.clone()),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(rgb(shell::muted()))
                    .child(confirm.detail.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap_2()
                    .child(row_button(
                        format!("{}-cancel", confirm.id),
                        "取消".to_owned(),
                        cancel,
                    ))
                    .child(danger_button(
                        format!("{}-confirm", confirm.id),
                        confirm.confirm_label.clone(),
                        confirm.action.clone(),
                    )),
            );
        let panel = motion::modal_in("nas-danger-modal", 380., body);
        let scrim = motion::scrim_in(
            "nas-danger-scrim",
            div()
                .absolute()
                .inset_0()
                .bg(rgba(0x00000066))
                .flex()
                .items_center()
                .justify_center()
                .child(panel),
        );
        div().absolute().inset_0().child(scrim).into_any_element()
    }

    fn render_toast(&self, notice: &Notice) -> impl IntoElement {
        let (label, color) = match notice.level {
            NoticeLevel::Info => ("信息", shell::accent()),
            NoticeLevel::Success => ("成功", shell::success()),
            NoticeLevel::Error => ("失败", shell::danger()),
        };
        motion::toast_in(
            div()
                .absolute()
                .top(px(12.))
                .right(px(16.))
                .w(px(360.))
                .p(px(14.))
                .rounded(px(10.))
                .border_1()
                .border_color(rgb(color))
                .bg(rgb(shell::panel()))
                .shadow_md()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .when(notice.level == NoticeLevel::Success, |row| {
                            row.child(
                                div()
                                    .relative()
                                    .w(px(28.))
                                    .h(px(28.))
                                    .flex_none()
                                    .child(motion::success_halo(28., shell::success()))
                                    .child(
                                        div()
                                            .absolute()
                                            .inset_0()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(motion::success_check(16., shell::success())),
                                    ),
                            )
                        })
                        .child(div().text_size(px(12.)).text_color(rgb(color)).child(label))
                        .child(div().text_size(px(13.)).child(notice.message.clone())),
                ),
        )
    }

    fn is_fixture(&self) -> bool {
        matches!(self.server, ServerStatus::Fixture)
    }

    fn is_admin(&self) -> bool {
        matches!(&self.auth, AuthState::SignedIn(user) if user.role == UserRole::Admin)
    }

    fn sync_accessible_page(&self) {
        match &self.auth {
            AuthState::Setup => {
                let _ = platform::set_accessible_page(
                    "",
                    "首次初始化",
                    "创建第一个管理员账号。",
                    true,
                    false,
                );
                platform::set_auth_status("首次初始化");
                platform::hide_input_outline();
                platform::set_connection_status("等待创建管理员");
                return;
            }
            AuthState::Login => {
                let _ = platform::set_accessible_page("", "登录", "登录 Rust NAS。", true, false);
                platform::set_auth_status("需要登录");
                platform::hide_input_outline();
                platform::set_connection_status("需要登录");
                return;
            }
            AuthState::Checking => {
                let _ = platform::set_accessible_page(
                    "",
                    "检查登录状态",
                    "正在检查登录状态。",
                    false,
                    false,
                );
                platform::set_auth_status("检查登录状态");
                platform::hide_input_outline();
                platform::set_connection_status("正在检查登录状态");
                return;
            }
            AuthState::Error(message) => {
                let _ = platform::set_accessible_page(
                    "",
                    "连接失败",
                    "无法读取登录状态。",
                    false,
                    false,
                );
                platform::set_auth_status(message);
                platform::set_connection_status(message);
                platform::hide_input_outline();
                return;
            }
            AuthState::SignedIn(user) => {
                sync_accessible_page(self.route, false, true);
                platform::hide_input_outline();
                platform::set_auth_status(&format!("已登录：{}", user.username));
            }
            AuthState::Fixture => sync_accessible_page(self.route, true, true),
        }
        let status = match &self.server {
            ServerStatus::Ready(health) => format!("服务就绪，版本 {}", health.version),
            ServerStatus::Unavailable => CONNECTION_FAILURE.to_owned(),
            state => state.label().to_owned(),
        };
        platform::set_connection_status(&status);
    }

    fn focus_auth_field(&mut self, direction: i32, window: &mut Window, cx: &mut Context<Self>) {
        let mut fields = vec![&self.username_field, &self.password_field];
        if matches!(self.auth, AuthState::Setup) {
            fields.push(&self.confirm_field);
        }
        let active = fields
            .iter()
            .position(|field| field.read(cx).focus_handle(cx).is_focused(window))
            .unwrap_or(0);
        let next = if direction >= 0 {
            (active + 1) % fields.len()
        } else {
            (active + fields.len() - 1) % fields.len()
        };
        window.focus(&fields[next].read(cx).focus_handle(cx), cx);
    }

    fn toggle_password(&mut self, cx: &mut Context<Self>) {
        self.password_visible = !self.password_visible;
        let masked = !self.password_visible;
        self.password_field
            .update(cx, |field, cx| field.set_masked(masked, cx));
        cx.notify();
    }

    fn stop_metrics(&mut self) {
        self.metrics_stream = None;
        self.metrics_request_id = self.metrics_request_id.wrapping_add(1);
        self.metrics_loading = false;
        self.metrics_connection = MetricsConnection::Connecting;
        platform::set_metrics_summary("");
    }

    fn update_metrics_stream(
        &mut self,
        request_id: u64,
        event: platform::MetricsEvent,
        cx: &mut Context<Self>,
    ) {
        if request_id != self.metrics_request_id || self.route != Route::Overview {
            return;
        }
        match event {
            platform::MetricsEvent::Snapshot(metrics) => {
                self.metrics_connection = MetricsConnection::Live;
                self.metrics_error = None;
                self.accept_metrics(*metrics, self.metrics.is_none());
            }
            platform::MetricsEvent::Reconnecting => {
                self.metrics_connection = MetricsConnection::Reconnecting
            }
            platform::MetricsEvent::Closed => self.metrics_connection = MetricsConnection::Closed,
            platform::MetricsEvent::SampleUnavailable(message) => {
                self.metrics_error = Some(message)
            }
        }
        cx.notify();
    }

    fn accept_metrics(&mut self, metrics: SystemMetricsResponse, announce: bool) {
        if self
            .metrics
            .as_ref()
            .is_some_and(|last| last.collected_at > metrics.collected_at)
        {
            return;
        }
        let summary = dashboard::summary(&metrics);
        platform::set_metrics_summary(&summary);
        if announce {
            platform::announce(&summary);
        }
        self.metric_history.record(&metrics);
        self.metrics = Some(metrics);
    }

    fn refresh_metrics(&mut self, cx: &mut Context<Self>) {
        if self.metrics_loading
            || self.route != Route::Overview
            || !matches!(self.auth, AuthState::SignedIn(_))
        {
            return;
        }
        let request_id = self.metrics_request_id;
        if self
            .metrics_stream
            .as_ref()
            .is_none_or(platform::MetricsSubscription::is_closed)
        {
            self.metrics_stream = platform::MetricsSubscription::new(request_id).ok();
            self.metrics_connection = if self.metrics_stream.is_some() {
                MetricsConnection::Connecting
            } else {
                MetricsConnection::Closed
            };
        }
        self.metrics_loading = true;
        self.metrics_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = platform::fetch_metrics().await;
            let _ = this.update(cx, |view, cx| {
                if request_id != view.metrics_request_id {
                    return;
                }
                view.metrics_loading = false;
                match result {
                    Ok(metrics) => view.accept_metrics(metrics, true),
                    Err(error) => {
                        let message = format!("无法刷新系统指标。{error}");
                        if view.route == Route::Overview {
                            platform::announce(&message);
                        }
                        view.metrics_error = Some(message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_logs(&mut self, unit: String, cx: &mut Context<Self>) {
        if self.system_logs_loading {
            return;
        }
        self.system_logs_loading = true;
        self.system_logs_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = logs_api::logs(&unit).await;
            let _ = this.update(cx, |view, cx| {
                view.system_logs_loading = false;
                match result {
                    Ok(logs) => {
                        view.system_logs = Some(logs);
                        view.notify(
                            NoticeLevel::Info,
                            format!("已读取 {} 的最近运行日志。", unit),
                            cx,
                        );
                    }
                    Err(error) => {
                        let message = format!("无法读取运行日志。{error}");
                        view.system_logs_error = Some(message.clone());
                        view.notify(NoticeLevel::Error, message, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn cycle_job_filter(&mut self, cx: &mut Context<Self>) {
        self.job_filter = self.job_filter.next();
        cx.notify();
    }

    fn refresh_jobs(&mut self, cx: &mut Context<Self>) {
        if self.jobs_loading {
            return;
        }
        self.jobs_loading = true;
        self.jobs_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = platform::list_jobs().await;
            let _ = this.update(cx, |view, cx| {
                view.jobs_loading = false;
                match result {
                    Ok(jobs) => view.jobs = jobs,
                    Err(error) => view.jobs_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn upsert_job(&mut self, job: JobSummary, cx: &mut Context<Self>) {
        let state = job.state;
        let job_id_for_notice = job.id.clone();
        match self.jobs.iter_mut().find(|existing| existing.id == job.id) {
            Some(existing) => *existing = job,
            None => {
                self.jobs.push(job);
                self.jobs
                    .sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.id.cmp(&a.id)));
            }
        }
        self.jobs_note = Some(
            match state {
                JobState::Queued => "任务已排队。",
                JobState::Running => "任务正在执行…",
                JobState::Succeeded => "任务已完成。",
                JobState::Failed => "任务失败，请查看错误摘要。",
                JobState::Cancelled => "任务已取消。",
            }
            .to_owned(),
        );
        if state == JobState::Failed {
            let message = self
                .jobs
                .iter()
                .find(|job| job.id == job_id_for_notice)
                .map(|job| {
                    format!(
                        "任务 {} 失败：{}",
                        job.id,
                        job.error
                            .clone()
                            .unwrap_or_else(|| "没有错误摘要".to_owned())
                    )
                })
                .unwrap_or_else(|| "任务失败，请查看任务中心。".to_owned());
            self.notify(NoticeLevel::Error, message, cx);
        } else {
            cx.notify();
        }
    }

    fn create_optimize_job(&mut self, cx: &mut Context<Self>) {
        if self.jobs_loading {
            return;
        }
        self.jobs_loading = true;
        self.jobs_error = None;
        self.jobs_note = Some("正在提交任务…".to_owned());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = platform::create_optimize_job().await;
            let _ = this.update(cx, |view, cx| {
                view.jobs_loading = false;
                match result {
                    Ok(job) => {
                        view.upsert_job(job, cx);
                        view.jobs_note = Some("任务已排队。".to_owned());
                    }
                    Err(error) => view.jobs_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn submit_auth(&mut self, cx: &mut Context<Self>) {
        if self.auth_busy {
            return;
        }
        let setup = match self.auth {
            AuthState::Setup => true,
            AuthState::Login => false,
            _ => return,
        };
        let username = self.username_field.read(cx).text().trim().to_owned();
        let password = self.password_field.read(cx).text();
        if username.is_empty() || password.is_empty() {
            self.auth_error = Some("请输入用户名和密码".to_owned());
            platform::set_auth_status("请输入用户名和密码");
            cx.notify();
            return;
        }
        if setup && password != self.confirm_field.read(cx).text() {
            self.auth_error = Some("两次输入的密码不一致".to_owned());
            platform::set_auth_status("两次输入的密码不一致");
            cx.notify();
            return;
        }
        self.auth_busy = true;
        self.auth_error = None;
        platform::set_auth_status("正在提交");
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = if setup {
                platform::bootstrap(&username, &password).await
            } else {
                platform::login(&username, &password).await
            };
            let _ = this.update_in(cx, |view, window, cx| {
                view.auth_busy = false;
                match result {
                    Ok(user) => {
                        platform::set_auth_status(&format!("已登录：{}", user.username));
                        platform::clear_text_input();
                        view.notify(
                            NoticeLevel::Success,
                            format!("已登录：{}。", user.username),
                            cx,
                        );
                        view.auth = AuthState::SignedIn(user);
                        view.auth_error = None;
                        view.password_visible = false;
                        let password = view.password_field.clone();
                        password.update(cx, |field, cx| {
                            field.set_masked(true, cx);
                            field.clear(window, cx);
                        });
                        let confirm = view.confirm_field.clone();
                        confirm.update(cx, |field, cx| field.clear(window, cx));
                        if let Err(error) = platform::subscribe_jobs(platform::events_sender()) {
                            view.jobs_error = Some(error);
                        }
                        view.refresh_current_route(cx);
                        view.sync_accessible_page();
                    }
                    Err(error) => {
                        platform::set_auth_status(&error);
                        view.auth_error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn logout(&mut self, cx: &mut Context<Self>) {
        if self.auth_busy {
            return;
        }
        self.auth_busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = platform::logout().await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.auth_busy = false;
                match result {
                    Ok(()) => {
                        view.auth = AuthState::Login;
                        view.stop_metrics();
                        view.metrics = None;
                        view.metric_history.clear();
                        view.metrics_error = None;
                        platform::set_row_actions(Vec::new());
                        platform::clear_text_input();
                        platform::unsubscribe_jobs();
                        view.jobs.clear();
                        view.jobs_error = None;
                        view.jobs_note = None;
                        view.password_visible = false;
                        let password = view.password_field.clone();
                        password.update(cx, |field, cx| {
                            field.set_masked(true, cx);
                            field.clear(window, cx);
                        });
                        view.auth_error = None;
                        view.set_page(Route::Overview, cx);
                        view.sync_accessible_page();
                        platform::set_auth_status("需要登录");
                        platform::hide_input_outline();
                    }
                    Err(error) => {
                        view.auth_error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn cancel_job(&mut self, id: String, cx: &mut Context<Self>) {
        if self.jobs_loading {
            return;
        }
        self.jobs_loading = true;
        self.jobs_error = None;
        self.jobs_note = Some("正在取消任务…".to_owned());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = platform::cancel_job(&id).await;
            let _ = this.update(cx, |view, cx| {
                view.jobs_loading = false;
                match result {
                    Ok(job) => {
                        view.upsert_job(job, cx);
                        view.jobs_note = Some("任务已取消。".to_owned());
                    }
                    Err(error) => view.jobs_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_row_action(&mut self, action: RowActionKind, cx: &mut Context<Self>) {
        match action {
            RowActionKind::CancelJob(id) => self.cancel_job(id, cx),
            RowActionKind::RevokeSession(id) => self.revoke_session(id, cx),
            RowActionKind::ToggleUser { id, disabled } => {
                self.toggle_user_disabled(id, disabled, cx)
            }
            RowActionKind::CycleRole { id, role } => self.update_user_role(id, role, cx),
            RowActionKind::AskDeleteUser(id) => self.open_delete_user_confirm(id, cx),
            RowActionKind::ConfirmDeleteUser(id) => self.delete_user(id, cx),
            RowActionKind::CancelDeleteUser => self.cancel_delete_user(cx),
            RowActionKind::CloseDangerConfirm => {
                self.danger_confirm = None;
                cx.notify();
            }
            RowActionKind::CycleNewUserRole => {
                self.new_user_role = next_role(self.new_user_role);
                cx.notify();
            }
            RowActionKind::CreateUser => self.submit_new_user(cx),
            RowActionKind::PruneAudit => self.prune_audit(cx),
            RowActionKind::RefreshMetrics => self.refresh_metrics(cx),
            RowActionKind::StorageReload => self.refresh_storage(cx),
            RowActionKind::StorageSmart(device) => self.storage_query_smart(device, cx),
            RowActionKind::StoragePrefill(device) => self.storage_prefill(device, cx),
            RowActionKind::StorageCycleFilesystem => {
                let index = MOUNT_FILESYSTEMS
                    .iter()
                    .position(|filesystem| *filesystem == self.mount_filesystem)
                    .unwrap_or(0);
                self.mount_filesystem = MOUNT_FILESYSTEMS[(index + 1) % MOUNT_FILESYSTEMS.len()];
                cx.notify();
            }
            RowActionKind::StorageMountAsk => self.storage_ask_mount(cx),
            RowActionKind::StorageMountConfirm => self.storage_confirm_mount(cx),
            RowActionKind::StorageMountCancel => self.storage_cancel_mount(cx),
            RowActionKind::StorageUnmountAsk(mount_point) => {
                self.storage_ask_unmount(mount_point, cx)
            }
            RowActionKind::StorageUnmountConfirm => self.storage_confirm_unmount(cx),
            RowActionKind::StorageUnmountCancel => self.storage_cancel_unmount(cx),
            RowActionKind::SharesReload => self.refresh_shares(cx),
            RowActionKind::SharesToggleReadOnly => {
                self.share_read_only = !self.share_read_only;
                cx.notify();
            }
            RowActionKind::SharesAskCreate => self.shares_ask_create(cx),
            RowActionKind::SharesConfirmCreate => self.shares_confirm_create(cx),
            RowActionKind::SharesCancelCreate => self.shares_cancel_create(cx),
            RowActionKind::SharesAskDelete(name) => self.shares_ask_delete(name, cx),
            RowActionKind::SharesConfirmDelete => self.shares_confirm_delete(cx),
            RowActionKind::SharesCancelDelete => self.shares_cancel_delete(cx),
            RowActionKind::SharesAskEdit(name) => self.shares_ask_edit(name, cx),
            RowActionKind::SharesConfirmEdit => self.shares_confirm_edit(cx),
            RowActionKind::SharesCancelEdit => self.shares_cancel_edit(cx),
            RowActionKind::SharesAskAcl(name) => self.shares_ask_acl(name, cx),
            RowActionKind::SharesAclToggleKind => {
                self.acl_kind_group = !self.acl_kind_group;
                cx.notify();
            }
            RowActionKind::SharesAclApply => self.shares_acl_change(true, cx),
            RowActionKind::SharesAclRemove => self.shares_acl_change(false, cx),
            RowActionKind::GroupCreate => self.group_create(cx),
            RowActionKind::GroupAskDelete(name) => {
                self.pending_group_delete = Some(name.clone());
                self.share_note(format!("准备删除共享组 {name}，请再次确认。"), cx);
            }
            RowActionKind::GroupConfirmDelete => self.group_confirm_delete(cx),
            RowActionKind::GroupCancelDelete => {
                self.pending_group_delete = None;
                cx.notify();
            }
            RowActionKind::NetworkReload => self.refresh_network_page(cx),
            RowActionKind::NetworkCandidateToggleDhcp => {
                self.candidate_dhcp = !self.candidate_dhcp;
                cx.notify();
            }
            RowActionKind::NetworkCandidatePreview => self.network_candidate_preview(cx),
            RowActionKind::NetworkCandidateApply => self.network_candidate_apply(cx),
            RowActionKind::NetworkCandidateConfirm => self.network_transaction_confirm(cx),
            RowActionKind::NetworkCandidateRollback => self.network_transaction_rollback(cx),
            RowActionKind::NetworkTransactionRefresh => self.network_transaction_refresh(cx),
            RowActionKind::CycleTheme => {
                let mode = theme::cycle_mode();
                self.notify(
                    NoticeLevel::Info,
                    format!("主题已切换为：{}。", mode.label()),
                    cx,
                );
            }
            RowActionKind::CycleMotion => {
                let motion = theme::cycle_motion();
                self.notify(
                    NoticeLevel::Info,
                    format!("动效偏好已切换为：{}。", motion.label()),
                    cx,
                );
            }
            RowActionKind::ToggleNotifications => {
                self.notifications_open = !self.notifications_open;
                if self.notifications_open {
                    self.unread_notices = 0;
                }
                cx.notify();
            }
            RowActionKind::ClearNotifications => {
                self.notifications.clear();
                self.unread_notices = 0;
                cx.notify();
            }
            RowActionKind::JobsFilterCycle => self.cycle_job_filter(cx),
            RowActionKind::AuditToggleFailed => {
                self.audit_failed_only = !self.audit_failed_only;
                cx.notify();
            }
            RowActionKind::LoadLogs(unit) => self.load_logs(unit, cx),
            RowActionKind::LinuxUserCreate => self.linux_user_create(cx),
            RowActionKind::LinuxUserToggleLock { name, locked } => {
                self.linux_user_toggle_lock(name, locked, cx)
            }
            RowActionKind::LinuxUserAskDelete(name) => self.linux_user_ask_delete(name, cx),
            RowActionKind::LinuxUserConfirmDelete => self.linux_user_confirm_delete(cx),
            RowActionKind::LinuxUserCancelDelete => self.linux_user_cancel_delete(cx),
            RowActionKind::LinuxUserAskPassword(name) => self.linux_password_ask(name, cx),
            RowActionKind::LinuxUserConfirmPassword => self.linux_password_confirm(cx),
            RowActionKind::LinuxUserCancelPassword => self.linux_password_cancel(cx),
            RowActionKind::FilesReload => self.refresh_files(1, cx),
            RowActionKind::FilesUp => {
                self.files_path = self
                    .files_path
                    .rsplit_once('/')
                    .map_or(String::new(), |(head, _)| head.to_owned());
                self.files_selected = None;
                self.files_preview = None;
                self.refresh_files(1, cx);
            }
            RowActionKind::FilesPrev => {
                self.refresh_files(self.files_page.saturating_sub(1).max(1), cx)
            }
            RowActionKind::FilesNext => self.refresh_files(self.files_page + 1, cx),
            RowActionKind::FilesToggleSort => {
                self.files_order = match self.files_order {
                    ListOrder::Ascending => ListOrder::Descending,
                    ListOrder::Descending => ListOrder::Ascending,
                };
                self.files_sort = match (self.files_sort, self.files_order) {
                    (ListSort::Name, ListOrder::Descending) => ListSort::Size,
                    (ListSort::Size, ListOrder::Descending) => ListSort::Modified,
                    (ListSort::Modified, ListOrder::Descending) => ListSort::Name,
                    (other, _) => other,
                };
                self.refresh_files(1, cx);
            }
            RowActionKind::FilesMkdir => self.files_mkdir(cx),
            RowActionKind::FilesUpload => self.files_pick(cx),
            RowActionKind::FilesOpen(path) => {
                self.files_path = path;
                self.files_selected = None;
                self.files_preview = None;
                self.refresh_files(1, cx);
            }
            RowActionKind::FilesPreview(path) => self.files_preview_file(path, cx),
            RowActionKind::FilesDownload(path) => {
                let name = path.rsplit('/').next().unwrap_or("download").to_owned();
                if let Err(error) = files_api::download(&path, &name) {
                    self.files_error = Some(error);
                    cx.notify();
                }
            }
            RowActionKind::FilesSelect(path) => {
                self.files_selected = Some(path.clone());
                self.files_preview = None;
                let name = path.rsplit('/').next().unwrap_or_default().to_owned();
                self.rename_field
                    .update(cx, |field, cx| field.set_text(name, cx));
                cx.notify();
            }
            RowActionKind::FilesDelete(path) => self.files_delete(path, cx),
            RowActionKind::FilesRename => self.files_rename(cx),
            RowActionKind::FilesMove => self.files_transfer("/move", cx),
            RowActionKind::FilesCopy => self.files_transfer("/copy", cx),
            RowActionKind::FilesTrashToggle => {
                self.files_trash_open = !self.files_trash_open;
                if self.files_trash_open {
                    self.refresh_trash(cx);
                } else {
                    cx.notify();
                }
            }
            RowActionKind::FilesRestore(id) => self.files_restore(id, cx),
            RowActionKind::FilesPurge(id) => self.files_purge(id, cx),
            RowActionKind::FilesCancelUpload => self.files_cancel_upload(cx),
        }
    }

    fn submit_new_user(&mut self, cx: &mut Context<Self>) {
        if self.users_loading {
            return;
        }
        let username = self.new_username_field.read(cx).text().trim().to_owned();
        let password = self.new_user_password_field.read(cx).text();
        if username.is_empty() || password.is_empty() {
            self.users_error = Some("请填写新用户名与密码。".to_owned());
            cx.notify();
            return;
        }
        let role = self.new_user_role;
        self.users_loading = true;
        self.users_error = None;
        self.users_note = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = platform::create_user(&username, &password, role).await;
            let _ = this.update(cx, |view, cx| {
                view.users_loading = false;
                match result {
                    Ok(user) => {
                        view.users_note = Some(format!(
                            "已创建用户 {}（{}）。",
                            user.username,
                            role_label(user.role)
                        ));
                        view.new_username_field
                            .update(cx, |field, cx| field.clear_text(cx));
                        view.new_user_password_field
                            .update(cx, |field, cx| field.clear_text(cx));
                        view.refresh_users(cx);
                    }
                    Err(error) => view.users_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn prune_audit(&mut self, cx: &mut Context<Self>) {
        if self.audit_loading {
            return;
        }
        self.audit_loading = true;
        self.audit_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = platform::prune_audit(None).await;
            let _ = this.update(cx, |view, cx| {
                view.audit_loading = false;
                match result {
                    Ok(removed) => {
                        view.audit_events.clear();
                        view.audit_next_before = None;
                        view.audit_note = Some(format!("已清理 {removed} 条审计记录。"));
                    }
                    Err(error) => view.audit_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_sessions(&mut self, cx: &mut Context<Self>) {
        if self.sessions_loading {
            return;
        }
        self.sessions_loading = true;
        self.sessions_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = platform::list_sessions().await;
            let _ = this.update(cx, |view, cx| {
                view.sessions_loading = false;
                match result {
                    Ok(sessions) => view.sessions = sessions,
                    Err(error) => view.sessions_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn revoke_session(&mut self, id: i64, cx: &mut Context<Self>) {
        if self.sessions_loading {
            return;
        }
        self.sessions_loading = true;
        self.sessions_error = None;
        self.sessions_note = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = platform::revoke_session(id).await;
            let _ = this.update(cx, |view, cx| {
                view.sessions_loading = false;
                match result {
                    Ok(()) => {
                        view.sessions_note = Some("会话已撤销。".to_owned());
                        view.refresh_sessions(cx);
                    }
                    Err(error) => view.sessions_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn revoke_other_sessions(&mut self, cx: &mut Context<Self>) {
        if self.sessions_loading {
            return;
        }
        self.sessions_loading = true;
        self.sessions_error = None;
        self.sessions_note = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = platform::revoke_other_sessions().await;
            let _ = this.update(cx, |view, cx| {
                view.sessions_loading = false;
                match result {
                    Ok(revoked) => {
                        view.sessions_note = Some(format!("已撤销 {revoked} 个其他会话。"));
                        view.refresh_sessions(cx);
                    }
                    Err(error) => view.sessions_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn submit_password_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.password_busy {
            return;
        }
        let current = self.current_password_field.read(cx).text();
        let new = self.new_password_field.read(cx).text();
        let confirm = self.new_confirm_field.read(cx).text();
        if current.is_empty() || new.is_empty() {
            self.password_error = Some("请填写当前密码与新密码。".to_owned());
            cx.notify();
            return;
        }
        if new != confirm {
            self.password_error = Some("两次输入的新密码不一致。".to_owned());
            cx.notify();
            return;
        }
        self.password_busy = true;
        self.password_error = None;
        self.password_status = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = platform::change_password(&current, &new).await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.password_busy = false;
                match result {
                    Ok(()) => {
                        view.password_status = Some("密码已更新，其他会话已撤销。".to_owned());
                        let fields = [
                            view.current_password_field.clone(),
                            view.new_password_field.clone(),
                            view.new_confirm_field.clone(),
                        ];
                        for field in fields {
                            field.update(cx, |field, cx| field.clear(window, cx));
                        }
                        view.refresh_sessions(cx);
                    }
                    Err(error) => view.password_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_users(&mut self, cx: &mut Context<Self>) {
        if self.users_loading {
            return;
        }
        self.users_loading = true;
        self.users_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = platform::list_users().await;
            let _ = this.update(cx, |view, cx| {
                view.users_loading = false;
                match result {
                    Ok(users) => view.users = users,
                    Err(error) => view.users_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn update_user_role(&mut self, id: String, role: UserRole, cx: &mut Context<Self>) {
        if self.users_loading {
            return;
        }
        let next = next_role(role);
        self.users_loading = true;
        self.users_error = None;
        self.users_note = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = platform::update_user(&id, Some(next), None).await;
            let _ = this.update(cx, |view, cx| {
                view.users_loading = false;
                match result {
                    Ok(user) => {
                        view.users_note = Some(format!(
                            "已把 {} 的角色调整为{}。",
                            user.username,
                            role_label(user.role)
                        ));
                        view.refresh_users(cx);
                    }
                    Err(error) => view.users_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_user_disabled(&mut self, id: String, disabled: bool, cx: &mut Context<Self>) {
        if self.users_loading {
            return;
        }
        self.users_loading = true;
        self.users_error = None;
        self.users_note = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = platform::update_user(&id, None, Some(!disabled)).await;
            let _ = this.update(cx, |view, cx| {
                view.users_loading = false;
                match result {
                    Ok(user) => {
                        view.users_note = Some(format!(
                            "已{}用户 {}。",
                            if user.disabled { "禁用" } else { "启用" },
                            user.username
                        ));
                        view.refresh_users(cx);
                    }
                    Err(error) => view.users_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 打开删除用户的居中确认弹窗；确认后才真正发起请求。
    fn open_delete_user_confirm(&mut self, id: String, cx: &mut Context<Self>) {
        let username = self
            .users
            .iter()
            .find(|user| user.id == id)
            .map(|user| user.username.clone())
            .unwrap_or_else(|| id.clone());
        self.danger_confirm = Some(DangerConfirm {
            id: format!("delete-user-{id}"),
            title: "删除用户".to_owned(),
            detail: format!(
                "将删除用户 {username}，并立即撤销其全部会话。此操作不可撤销；最后一名管理员受保护。"
            ),
            confirm_label: "删除用户".to_owned(),
            action: RowActionKind::ConfirmDeleteUser(id.clone()),
        });
        self.pending_delete = Some(id);
        cx.notify();
    }

    fn cancel_delete_user(&mut self, cx: &mut Context<Self>) {
        self.pending_delete = None;
        cx.notify();
    }

    fn delete_user(&mut self, id: String, cx: &mut Context<Self>) {
        if self.users_loading {
            return;
        }
        self.users_loading = true;
        self.users_error = None;
        self.users_note = None;
        self.pending_delete = None;
        self.danger_confirm = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = platform::delete_user(&id).await;
            let _ = this.update(cx, |view, cx| {
                view.users_loading = false;
                match result {
                    Ok(()) => {
                        view.notify(NoticeLevel::Success, "用户已删除。".to_owned(), cx);
                        view.refresh_users(cx);
                    }
                    Err(error) => view.users_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_audit(&mut self, append: bool, cx: &mut Context<Self>) {
        if self.audit_loading {
            return;
        }
        let before = if append {
            match self.audit_next_before {
                Some(before) => Some(before),
                None => return,
            }
        } else {
            None
        };
        self.audit_loading = true;
        self.audit_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = platform::query_audit(50, before).await;
            let _ = this.update(cx, |view, cx| {
                view.audit_loading = false;
                match result {
                    Ok(response) => {
                        if append {
                            view.audit_events.extend(response.events);
                        } else {
                            view.audit_events = response.events;
                        }
                        view.audit_next_before = response.next_before;
                    }
                    Err(error) => view.audit_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_auth(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let error = self.auth_error.clone();
        let (title, description, submit_label, show_confirm) = match &self.auth {
            AuthState::Setup => ("首次初始化", "创建第一个管理员账号。", "创建管理员", true),
            AuthState::Login => ("登录 Rust NAS", "使用已有账号登录。", "登录", false),
            AuthState::Checking => ("正在检查登录状态", "正在连接主服务。", "", false),
            AuthState::Error(message) => ("连接失败", message.as_str(), "", false),
            AuthState::SignedIn(_) | AuthState::Fixture => {
                return div().into_any_element();
            }
        };
        let p = theme::v3();
        let frame = |content: gpui::AnyElement| {
            div()
                .relative()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .p(px(theme::V3_SPACE_4))
                .bg(rgb(p.bg))
                .text_color(rgb(p.t1))
                .font(gpui::Font {
                    family: "Inter".into(),
                    fallbacks: Some(gpui::FontFallbacks::from_fonts(vec![
                        "Noto Sans SC".to_owned(),
                    ])),
                    ..Default::default()
                })
                // v3 背景层：44px 网格 + 三处柔和光晕（box-shadow 模拟）。
                .child(neon::backdrop())
                .child(
                    div()
                        .relative()
                        .flex()
                        .items_center()
                        .justify_center()
                        .w_full()
                        .child(content),
                )
                .into_any_element()
        };
        // v3 登录卡：实色底（surface_2，比面板略亮一档）+ 细边框 + 强阴影
        // + 顶部 2px 三色装饰线。标题为纯色（GPUI 无 text-clip / text-shadow）。
        let mut card = div()
            .relative()
            .overflow_hidden()
            .w(px(428.))
            .max_w_full()
            .p(px(theme::V3_SPACE_8))
            .flex()
            .flex_col()
            .gap_3()
            .border_1()
            .border_color(rgb(p.hair_2))
            .rounded(px(theme::V3_RADIUS_XL))
            .bg(rgb(p.surface_2))
            .shadow(neon::panel_shadow())
            .child(neon::tri_accent_line())
            .child(
                // 品牌行：Logo（两色渐变）+ 名称。
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .mb(px(theme::V3_SPACE_2))
                    .child(
                        div()
                            .w(px(30.))
                            .h(px(30.))
                            .rounded(px(theme::V3_RADIUS_MD))
                            .bg(neon::brand_gradient(150.))
                            .shadow(neon::button_glow()),
                    )
                    .child(
                        div()
                            .text_size(px(theme::V3_FS_14))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(p.t1))
                            .child("Rust NAS"),
                    ),
            )
            .child(
                // 标题：纯色 + 青色光晕（方案 B）。
                // GPUI 无 text-shadow，改用贴合包围盒的圆角矩形 box-shadow；
                // 8px 圆角 + 低 alpha + 大 blur，目标是「区域有光」而非「发光方框」。
                div()
                    .self_start()
                    .px(px(6.))
                    .py(px(2.))
                    .rounded(px(theme::V3_RADIUS_MD))
                    .text_size(px(theme::V3_FS_26))
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(rgb(p.t1))
                    .shadow(neon::title_glow())
                    .child(title),
            )
            .child(
                div()
                    .text_size(px(theme::V3_FS_13))
                    .text_color(rgb(p.t2))
                    .child(description.to_owned()),
            );
        if matches!(self.auth, AuthState::Setup | AuthState::Login) {
            card = card
                .child(field_label("用户名"))
                .child(self.username_field.clone())
                .child(field_label("密码"))
                .child(
                    // 密码框 + 内嵌眼睛图标（叠在输入框右侧，不额外占一行）。
                    div()
                        .relative()
                        .w_full()
                        .child(self.password_field.clone())
                        .child(
                            div()
                                .id("nas-box-password-toggle")
                                .absolute()
                                .right(px(8.))
                                .top(px(0.))
                                .bottom(px(0.))
                                .w(px(32.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(theme::V3_RADIUS_SM))
                                .cursor_pointer()
                                .text_color(rgb(p.t3))
                                .hover(|mut style| {
                                    style.text.color = Some(rgb(p.t2).into());
                                    style
                                })
                                .child(icons::nav_icon(
                                    if self.password_visible {
                                        Icon::EyeOff
                                    } else {
                                        Icon::Eye
                                    },
                                    p.t3,
                                    0.92,
                                ))
                                .on_click(cx.listener(|view, _: &ClickEvent, _, cx| {
                                    view.toggle_password(cx)
                                }))
                                .child(
                                    canvas(
                                        |_, _, _| (),
                                        |bounds, (), _, _| {
                                            platform::position_control(
                                                "nas-box-password-toggle",
                                                bounds,
                                            );
                                        },
                                    )
                                    .absolute()
                                    .inset_0(),
                                ),
                        ),
                );
            if show_confirm {
                card = card
                    .child(field_label("确认密码"))
                    .child(self.confirm_field.clone());
            }
        }
        if let Some(error) = &error {
            card = card.child(
                div()
                    .text_sm()
                    .text_color(rgb(shell::danger()))
                    .child(error.clone()),
            );
        }
        if matches!(self.auth, AuthState::Checking | AuthState::Error(_)) {
            if matches!(self.auth, AuthState::Error(_)) {
                card = card.child(
                    div()
                        .id("nas-auth-retry")
                        .flex()
                        .items_center()
                        .min_h(px(48.))
                        .px(px(12.))
                        .border_1()
                        .border_color(rgb(shell::border_strong()))
                        .bg(rgb(shell::panel()))
                        .cursor_pointer()
                        .child("刷新页面")
                        .on_click(|_, _, _| platform::reload()),
                );
            }
            return frame(card.into_any_element());
        }
        frame(
            card.child(
                div()
                    .id("nas-auth-submit")
                    .flex()
                    .items_center()
                    .justify_center()
                    .min_h(px(48.))
                    .px(px(16.))
                    .rounded(px(theme::V3_RADIUS_LG))
                    .bg(if self.auth_busy {
                        // 提交中：两色渐变淡出为低透明度，避免误以为可再次点击。
                        neon::brand_gradient(100.).opacity(0.45)
                    } else {
                        neon::brand_gradient(100.)
                    })
                    .shadow(if self.auth_busy {
                        Vec::new()
                    } else {
                        neon::button_glow()
                    })
                    .text_color(rgb(0x05121a))
                    .text_size(px(theme::V3_FS_14))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    // 悬停加深：GPUI 无元素 transform，改用更强的外发光表达。
                    .hover(|mut style| {
                        style.box_shadow = Some(vec![
                            gpui::BoxShadow::new(px(0.), px(0.), rgba(0x22d3ee8a).into())
                                .blur_radius(px(22.))
                                .spread_radius(px(0.)),
                        ]);
                        style
                    })
                    .active(|style| style.opacity(0.9))
                    .child(if self.auth_busy {
                        "请稍候…".to_owned()
                    } else {
                        submit_label.to_owned()
                    })
                    .on_click(cx.listener(|view, _, _, cx| view.submit_auth(cx)))
                    .child(
                        canvas(
                            |_, _, _| (),
                            |bounds, (), _, _| {
                                platform::position_control("nas-box-submit", bounds);
                            },
                        )
                        .absolute()
                        .inset_0(),
                    ),
            )
            // 底部状态行：呼吸点 + ONLINE + 版本，v3 稿的科技感细节。
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .mt(px(theme::V3_SPACE_2))
                    .child(neon::breath_dot(neon::Tone::Green))
                    .child(
                        div()
                            .text_size(px(theme::V3_FS_10))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgb(p.t3))
                            .child("ONLINE"),
                    )
                    .child(
                        div()
                            .text_size(px(theme::V3_FS_10))
                            .text_color(rgb(p.t3))
                            .child("·"),
                    )
                    .child(
                        div()
                            .text_size(px(theme::V3_FS_10))
                            .text_color(rgb(p.t3))
                            .child(concat!("v", env!("CARGO_PKG_VERSION"))),
                    ),
            )
            .into_any_element(),
        )
    }

    fn show_file_status(&mut self, message: String, cx: &mut Context<Self>) {
        platform::announce(&message);
        self.file_status = Some(message);
        cx.notify();
    }

    fn can_upload(&self) -> bool {
        !self.uploading && self.selected_file.is_some()
    }

    fn select_file(&mut self, file: SelectedFile, cx: &mut Context<Self>) {
        if self.uploading {
            self.show_file_status("请等待当前上传结束".to_owned(), cx);
            return;
        }
        let message = if file.within_limit() {
            let message = format!("已选择 {}（{} 字节）", file.name(), file.size());
            self.selected_file = Some(file);
            message
        } else {
            self.selected_file = None;
            "所选文件超过 1 MiB，请选择较小的测试文件".to_owned()
        };
        platform::set_upload_available(self.can_upload());
        self.show_file_status(message, cx);
    }

    fn start_pick(&mut self, cx: &mut Context<Self>) {
        if !self.is_fixture() {
            return;
        }
        if self.uploading {
            self.show_file_status("请等待当前上传结束".to_owned(), cx);
        } else if let Err(error) = platform::open_file_picker() {
            self.show_file_status(error, cx);
        }
    }

    fn start_upload(&mut self, cx: &mut Context<Self>) {
        if !self.is_fixture() || self.uploading {
            return;
        }
        let Some(file) = self.selected_file.clone() else {
            return;
        };
        self.uploading = true;
        platform::set_upload_available(false);
        self.show_file_status("正在上传测试文件…".to_owned(), cx);
        cx.spawn(async move |view, cx| {
            let result = platform::upload(&file).await;
            let _ = view.update(cx, |view, cx| {
                view.uploading = false;
                platform::set_upload_available(view.can_upload());
                view.show_file_status(
                    result.unwrap_or_else(|error| format!("上传失败：{error}")),
                    cx,
                );
            });
        })
        .detach();
    }

    fn start_download(&mut self, cx: &mut Context<Self>) {
        if !self.is_fixture() {
            return;
        }
        let message = match platform::download_sample() {
            Ok(()) => "已请求下载 rust-nas-check.txt".to_owned(),
            Err(error) => format!("下载失败：{error}"),
        };
        platform::announce(&message);
        self.download_status = Some(message);
        cx.notify();
    }

    fn auth_row(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let AuthState::SignedIn(user) = &self.auth else {
            return None;
        };
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(format!(
                    "已登录：{}（{}）",
                    user.username,
                    role_label(user.role)
                ))
                .child(
                    div()
                        .id("nas-logout")
                        .flex()
                        .items_center()
                        .min_h(px(48.))
                        .px(px(12.))
                        .border_1()
                        .border_color(rgb(shell::border_strong()))
                        .bg(rgb(shell::panel()))
                        .cursor_pointer()
                        .child("退出登录")
                        .on_click(cx.listener(|view, _, _, cx| view.logout(cx)))
                        .child(
                            canvas(
                                |_, _, _| (),
                                |bounds, (), _, _| {
                                    platform::position_control("nas-box-logout", bounds);
                                },
                            )
                            .absolute()
                            .inset_0(),
                        ),
                )
                .into_any_element(),
        )
    }

    fn render_dashboard(
        &self,
        version: &str,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        platform::set_row_actions(vec![(
            "metrics-refresh".to_owned(),
            "刷新指标".to_owned(),
            PlatformEvent::RowAction(RowActionKind::RefreshMetrics),
        )]);

        let (connection_label, color) = self.metrics_connection.description();
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_3()
            .children(self.auth_row(cx))
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(color))
                    .child(connection_label),
            )
            .when(self.metrics.is_none() && !self.metrics_loading, |page| {
                page.child(
                    div()
                        .text_sm()
                        .text_color(rgb(shell::muted()))
                        .child("尚未读取系统指标。"),
                )
            })
            .when(self.metrics_loading, |page| {
                page.child(div().text_sm().child("正在读取系统指标…"))
            })
            .children(self.metrics_error.iter().map(|error| {
                div()
                    .text_sm()
                    .text_color(rgb(shell::danger()))
                    .child(error.clone())
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .child(
                        row_button(
                            "metrics-refresh".to_owned(),
                            "刷新指标".to_owned(),
                            RowActionKind::RefreshMetrics,
                        )
                        .min_h(px(50.)),
                    )
                    .child(div().text_sm().text_color(rgb(shell::muted())).child(
                        match &self.metrics {
                            Some(metrics) => format!(
                                "采样于 {} · 主服务 {}",
                                platform::format_timestamp(metrics.collected_at),
                                version
                            ),
                            None => format!("主服务 {version}"),
                        },
                    )),
            )
            .when_some(self.metrics.as_ref(), |page, metrics| {
                page.child(dashboard::panels(metrics, &self.metric_history, compact))
            })
    }

    fn render_overview(&self, cx: &mut Context<Self>) -> impl IntoElement {
        platform::set_row_actions(Vec::new());
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_3()
            .children(self.auth_row(cx))
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(shell::muted()))
                    .child(OVERVIEW_DESCRIPTION),
            )
            .child(div().text_sm().child("中文输入测试"))
            .child(self.field.clone())
    }

    fn render_files(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().text_sm().child(FILES_DESCRIPTION))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        control(platform::FILE_PICK, "选择文件", false).on_click(
                            cx.listener(|view, _: &ClickEvent, _, cx| view.start_pick(cx)),
                        ),
                    )
                    .child(
                        control(platform::FILE_UPLOAD, "上传测试文件", false)
                            .when(!self.can_upload(), |control| {
                                control.text_color(rgb(shell::muted()))
                            })
                            .on_click(
                                cx.listener(|view, _: &ClickEvent, _, cx| view.start_upload(cx)),
                            ),
                    )
                    .child(
                        control(platform::FILE_DOWNLOAD, "下载测试文件", false).on_click(
                            cx.listener(|view, _: &ClickEvent, _, cx| view.start_download(cx)),
                        ),
                    ),
            )
            .children(
                self.file_status
                    .iter()
                    .chain(self.download_status.iter())
                    .map(|status| div().text_sm().child(status.clone())),
            )
    }

    fn render_tasks(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let admin = matches!(&self.auth, AuthState::SignedIn(user) if user.role == UserRole::Admin);
        let mut actions: Vec<(String, String, RowActionKind)> = Vec::new();
        actions.push((
            "jobs-filter".to_owned(),
            format!("筛选：{}", self.job_filter.label()),
            RowActionKind::JobsFilterCycle,
        ));
        let visible: Vec<&JobSummary> = self
            .jobs
            .iter()
            .filter(|job| self.job_filter.matches(job.state))
            .collect();
        let mut rows = div().w_full().flex().flex_col().gap_2();
        rows = rows.child(
            div()
                .text_sm()
                .text_color(rgb(shell::muted()))
                .child(format!(
                    "共 {} 个任务 · 进行中 {} · 失败 {} · 成功 {}",
                    self.jobs.len(),
                    self.jobs
                        .iter()
                        .filter(|job| matches!(job.state, JobState::Queued | JobState::Running))
                        .count(),
                    self.jobs
                        .iter()
                        .filter(|job| job.state == JobState::Failed)
                        .count(),
                    self.jobs
                        .iter()
                        .filter(|job| job.state == JobState::Succeeded)
                        .count()
                )),
        );
        if visible.is_empty() && !self.jobs_loading {
            rows = rows.child(div().text_sm().text_color(rgb(shell::muted())).child(
                shell::empty_state(
                    "暂无任务记录",
                    "管理员可以运行一次数据库维护任务，或完成一次操作后刷新。",
                ),
            ));
        }
        for job in visible {
            let cancellable = admin && job.state == JobState::Queued;
            let job_id = job.id.clone();
            let mut row = div()
                .w_full()
                .flex()
                .flex_col()
                .gap_1()
                .p(px(16.))
                .border_1()
                .border_color(rgb(shell::border()))
                .rounded(px(12.))
                .bg(rgb(shell::panel()))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(div().text_sm().child(format!(
                            "{} · {}",
                            job.kind,
                            job_state_label(job.state)
                        )))
                        .child(
                            div()
                                .text_sm()
                                .text_color(rgb(shell::muted()))
                                .child(format!("进度 {}%", job.progress)),
                        ),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(shell::muted()))
                        .child(format!(
                            "创建 {}",
                            platform::format_timestamp(job.created_at)
                        )),
                );
            if let Some(finished) = job.finished_at {
                row = row.child(
                    div()
                        .text_sm()
                        .text_color(rgb(shell::muted()))
                        .child(format!("结束 {}", platform::format_timestamp(finished))),
                );
            }
            if let Some(error) = &job.error {
                row = row.child(
                    div()
                        .text_sm()
                        .text_color(rgb(shell::danger()))
                        .child(error.clone()),
                );
            }
            if cancellable {
                let key = format!("job-cancel-{}", job.id);
                actions.push((
                    key.clone(),
                    format!("取消任务 {}", job.id),
                    RowActionKind::CancelJob(job_id.clone()),
                ));
                row = row.child(div().flex().child(row_button(
                    key,
                    "取消任务".to_owned(),
                    RowActionKind::CancelJob(job_id.clone()),
                )));
            }
            rows = rows.child(row);
        }
        let page =
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(shell::muted()))
                        .child(TASKS_DESCRIPTION),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .child(control("nas-jobs-refresh", "刷新列表", false).on_click(
                            cx.listener(|view, _: &ClickEvent, _, cx| view.refresh_jobs(cx)),
                        ))
                        .child(row_button(
                            "jobs-filter".to_owned(),
                            format!("筛选：{}", self.job_filter.label()),
                            RowActionKind::JobsFilterCycle,
                        ))
                        .when(admin, |bar| {
                            bar.child(
                                control("nas-jobs-optimize", "运行数据库维护", false).on_click(
                                    cx.listener(|view, _: &ClickEvent, _, cx| {
                                        view.create_optimize_job(cx)
                                    }),
                                ),
                            )
                        }),
                )
                .children(
                    self.jobs_note
                        .iter()
                        .map(|note| div().text_sm().child(note.clone())),
                )
                .children(self.jobs_error.iter().map(|error| {
                    div()
                        .text_sm()
                        .text_color(rgb(shell::danger()))
                        .child(error.clone())
                }))
                .when(self.jobs_loading, |page| {
                    page.child(div().text_sm().child("正在读取任务…"))
                })
                .child(rows);
        platform::set_row_actions(
            actions
                .into_iter()
                .map(|(key, label, kind)| (key, label, PlatformEvent::RowAction(kind)))
                .collect(),
        );
        page.into_any_element()
    }

    fn render_account(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut actions: Vec<(String, String, RowActionKind)> = Vec::new();
        let mut password_card = div()
            .w_full()
            .max_w(px(520.))
            .p(px(20.))
            .border_1()
            .border_color(rgb(shell::border()))
            .rounded(px(12.))
            .bg(rgb(shell::panel()))
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_size(px(18.)).child("修改密码"))
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(shell::muted()))
                    .child("更新密码后，其他登录会话会被撤销，当前会话保持登录。"),
            )
            .child(div().text_sm().child("当前密码"))
            .child(marked_field(
                "nas-box-account-current",
                self.current_password_field.clone(),
            ))
            .child(div().text_sm().child("新密码"))
            .child(marked_field(
                "nas-box-account-new",
                self.new_password_field.clone(),
            ))
            .child(div().text_sm().child("确认新密码"))
            .child(marked_field(
                "nas-box-account-confirm",
                self.new_confirm_field.clone(),
            ));
        if let Some(status) = &self.password_status {
            password_card = password_card.child(
                div()
                    .text_sm()
                    .text_color(rgb(shell::success()))
                    .child(status.clone()),
            );
        }
        if let Some(error) = &self.password_error {
            password_card = password_card.child(
                div()
                    .text_sm()
                    .text_color(rgb(shell::danger()))
                    .child(error.clone()),
            );
        }
        password_card = password_card.child(
            control(
                "nas-account-password-submit",
                if self.password_busy {
                    "提交中…"
                } else {
                    "更新密码"
                },
                false,
            )
            .on_click(cx.listener(|view, _: &ClickEvent, window, cx| {
                view.submit_password_change(window, cx)
            })),
        );

        let mut sessions_card = div()
            .w_full()
            .p(px(20.))
            .border_1()
            .border_color(rgb(shell::border()))
            .rounded(px(12.))
            .bg(rgb(shell::panel()))
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(div().text_size(px(18.)).child("登录会话"))
                    .child(
                        control("nas-account-revoke-others", "撤销其他会话", false).on_click(
                            cx.listener(|view, _: &ClickEvent, _, cx| {
                                view.revoke_other_sessions(cx)
                            }),
                        ),
                    ),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(shell::muted()))
                    .child("来源与最近活动时间用于识别异常登录。"),
            );
        if let Some(note) = &self.sessions_note {
            sessions_card = sessions_card.child(div().text_sm().child(note.clone()));
        }
        if let Some(error) = &self.sessions_error {
            sessions_card = sessions_card.child(
                div()
                    .text_sm()
                    .text_color(rgb(shell::danger()))
                    .child(error.clone()),
            );
        }
        if self.sessions_loading {
            sessions_card = sessions_card.child(div().text_sm().child("正在读取会话…"));
        }
        if self.sessions.is_empty() && !self.sessions_loading {
            sessions_card = sessions_card.child(
                div()
                    .text_sm()
                    .text_color(rgb(shell::muted()))
                    .child("暂无会话记录。进入本页会自动读取。"),
            );
        }
        for session in &self.sessions {
            let mut row = div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .py(px(8.))
                .border_b_1()
                .border_color(rgb(shell::border()))
                .child(div().text_sm().child(if session.current {
                    "当前会话"
                } else {
                    "其他会话"
                }))
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(shell::muted()))
                        .child(format!(
                            "来源 {}",
                            session.source_ip.as_deref().unwrap_or("未知")
                        )),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(shell::muted()))
                        .child(format!(
                            "最近活动 {}",
                            platform::format_timestamp(session.last_seen_at)
                        )),
                );
            if !session.current {
                let key = format!("session-revoke-{}", session.id);
                actions.push((
                    key.clone(),
                    format!("撤销会话 {}", session.id),
                    RowActionKind::RevokeSession(session.id),
                ));
                row = row.child(row_button(
                    key,
                    "撤销".to_owned(),
                    RowActionKind::RevokeSession(session.id),
                ));
            }
            sessions_card = sessions_card.child(row);
        }

        platform::set_row_actions(
            actions
                .into_iter()
                .map(|(key, label, kind)| (key, label, PlatformEvent::RowAction(kind)))
                .collect(),
        );
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_3()
            .children(self.auth_row(cx))
            .child(password_card)
            .child(sessions_card)
    }

    fn render_users(&self, _cx: &mut Context<Self>) -> impl IntoElement {
        let mut actions: Vec<(String, String, RowActionKind)> = Vec::new();
        let role_label_new = role_label(self.new_user_role);
        let role_key = "users-new-role".to_owned();
        actions.push((
            role_key.clone(),
            format!("新用户角色 {role_label_new}"),
            RowActionKind::CycleNewUserRole,
        ));
        actions.push((
            "users-create".to_owned(),
            "创建用户".to_owned(),
            RowActionKind::CreateUser,
        ));
        let page = div()
            .w_full()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().text_size(px(18.)).child("创建用户"))
            .child(div().text_sm().child("用户名"))
            .child(marked_field(
                "nas-box-users-username",
                self.new_username_field.clone(),
            ))
            .child(div().text_sm().child("密码"))
            .child(marked_field(
                "nas-box-users-password",
                self.new_user_password_field.clone(),
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(row_button(
                        role_key,
                        format!("角色：{role_label_new}"),
                        RowActionKind::CycleNewUserRole,
                    ))
                    .child(primary_button(
                        "users-create".to_owned(),
                        "创建用户".to_owned(),
                        RowActionKind::CreateUser,
                    )),
            )
            .child(div().text_size(px(18.)).child("已有用户"));
        if !self.is_admin() {
            platform::set_row_actions(
                actions
                    .into_iter()
                    .map(|(key, label, kind)| (key, label, PlatformEvent::RowAction(kind)))
                    .collect(),
            );
            return page.child(div().child("需要管理员权限。"));
        }
        let mut list = div().w_full().flex().flex_col().gap_2();
        if self.users.is_empty() && !self.users_loading {
            list = list.child(
                div()
                    .text_sm()
                    .text_color(rgb(shell::muted()))
                    .child("暂无用户记录。"),
            );
        }
        for user in &self.users {
            let id = user.id.clone();
            let role = user.role;
            let disabled = user.disabled;
            let pending = self.pending_delete.as_deref() == Some(user.id.as_str());
            let mut row =
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .p(px(10.))
                    .border_b_1()
                    .border_color(rgb(shell::border()))
                    .child(div().text_sm().child(format!(
                        "{}（{}）",
                        user.username,
                        role_label(user.role)
                    )))
                    .child(div().text_sm().text_color(rgb(shell::muted())).child(
                        if user.disabled {
                            "已禁用"
                        } else {
                            "已启用"
                        },
                    ));
            let who = user.username.clone();
            if pending {
                let confirm_key = format!("user-confirm-{who}");
                actions.push((
                    confirm_key.clone(),
                    format!("确认删除用户 {who}"),
                    RowActionKind::ConfirmDeleteUser(id.clone()),
                ));
                let cancel_key = format!("user-cancel-{who}");
                actions.push((
                    cancel_key.clone(),
                    format!("取消删除用户 {who}"),
                    RowActionKind::CancelDeleteUser,
                ));
                row = row
                    .child(
                        row_button(
                            confirm_key,
                            "确认删除".to_owned(),
                            RowActionKind::ConfirmDeleteUser(id.clone()),
                        )
                        .bg(rgb(shell::danger_soft())),
                    )
                    .child(row_button(
                        cancel_key,
                        "取消".to_owned(),
                        RowActionKind::CancelDeleteUser,
                    ));
            } else {
                let toggle_key = format!("user-toggle-{who}");
                actions.push((
                    toggle_key.clone(),
                    format!("{}用户 {who}", if disabled { "启用" } else { "禁用" }),
                    RowActionKind::ToggleUser {
                        id: id.clone(),
                        disabled,
                    },
                ));
                let role_key = format!("user-role-{who}");
                actions.push((
                    role_key.clone(),
                    format!("把用户 {who} 的角色改为{}", role_label(next_role(role))),
                    RowActionKind::CycleRole {
                        id: id.clone(),
                        role,
                    },
                ));
                let delete_key = format!("user-delete-{who}");
                actions.push((
                    delete_key.clone(),
                    format!("删除用户 {who}"),
                    RowActionKind::AskDeleteUser(id.clone()),
                ));
                row = row
                    .child(row_button(
                        toggle_key,
                        if disabled { "启用" } else { "禁用" }.to_owned(),
                        RowActionKind::ToggleUser {
                            id: id.clone(),
                            disabled,
                        },
                    ))
                    .child(row_button(
                        role_key,
                        format!("角色 → {}", role_label(next_role(role))),
                        RowActionKind::CycleRole {
                            id: id.clone(),
                            role,
                        },
                    ))
                    .child(row_button(
                        delete_key,
                        "删除".to_owned(),
                        RowActionKind::AskDeleteUser(id.clone()),
                    ));
            }
            list = list.child(row);
        }
        platform::set_row_actions(
            actions
                .into_iter()
                .map(|(key, label, kind)| (key, label, PlatformEvent::RowAction(kind)))
                .collect(),
        );
        page.child(
            div()
                .text_sm()
                .text_color(rgb(shell::muted()))
                .child("禁用会立即撤销该用户的全部会话；删除与降级受最后管理员保护。"),
        )
        .children(
            self.users_note
                .iter()
                .map(|note| div().text_sm().child(note.clone())),
        )
        .children(self.users_error.iter().map(|error| {
            div()
                .text_sm()
                .text_color(rgb(shell::danger()))
                .child(error.clone())
        }))
        .when(self.users_loading, |page| {
            page.child(div().text_sm().child("正在读取用户…"))
        })
        .child(list)
    }

    fn render_audit(&self, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.is_admin() {
            platform::set_row_actions(Vec::new());
            return div().child("需要管理员权限。");
        }
        platform::set_row_actions(vec![
            (
                "audit-prune".to_owned(),
                "清理全部审计记录".to_owned(),
                PlatformEvent::RowAction(RowActionKind::PruneAudit),
            ),
            (
                "audit-failed-toggle".to_owned(),
                if self.audit_failed_only {
                    "显示全部审计".to_owned()
                } else {
                    "只看失败审计".to_owned()
                },
                PlatformEvent::RowAction(RowActionKind::AuditToggleFailed),
            ),
            (
                "audit-logs-nasd".to_owned(),
                "读取 nasd 运行日志".to_owned(),
                PlatformEvent::RowAction(RowActionKind::LoadLogs("nasd.service".to_owned())),
            ),
            (
                "audit-logs-privd".to_owned(),
                "读取 nas-privd 运行日志".to_owned(),
                PlatformEvent::RowAction(RowActionKind::LoadLogs("nas-privd.service".to_owned())),
            ),
        ]);
        let visible: Vec<&AuditEventSummary> = self
            .audit_events
            .iter()
            .filter(|event| !self.audit_failed_only || event.outcome == AuditOutcome::Failure)
            .collect();
        let mut list = div().w_full().flex().flex_col().gap_2();
        if visible.is_empty() && !self.audit_loading {
            list = list.child(div().text_sm().text_color(rgb(shell::muted())).child(
                shell::empty_state("暂无审计记录", "完成登录或管理操作后，这里会出现审计事件。"),
            ));
        }
        for event in visible {
            let mut row = div()
                .w_full()
                .flex()
                .flex_col()
                .gap_1()
                .p(px(10.))
                .border_b_1()
                .border_color(rgb(shell::border()))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(div().text_sm().child(format!(
                            "{} · {}",
                            platform::format_timestamp(event.occurred_at),
                            event.action
                        )))
                        .child(
                            div()
                                .text_sm()
                                .text_color(rgb(match event.outcome {
                                    AuditOutcome::Success => shell::success(),
                                    AuditOutcome::Failure => shell::danger(),
                                }))
                                .child(outcome_label(event.outcome)),
                        ),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(shell::muted()))
                        .child(format!("操作者 {}", event.actor_name)),
                );
            if let Some(target) = &event.target {
                row = row.child(
                    div()
                        .text_sm()
                        .text_color(rgb(shell::muted()))
                        .child(format!("目标 {target}")),
                );
            }
            if let Some(detail) = &event.detail {
                row = row.child(div().text_sm().child(detail.clone()));
            }
            if let Some(source) = &event.source_ip {
                row = row.child(
                    div()
                        .text_sm()
                        .text_color(rgb(shell::muted()))
                        .child(format!("来源 {source}")),
                );
            }
            list = list.child(row);
        }
        let can_load_more = self.audit_next_before.is_some();
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(shell::muted()))
                    .child("审计记录按时间倒序展示，超过保留期的记录会自动清理。"),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(control("nas-audit-refresh", "刷新", false).on_click(
                        cx.listener(|view, _: &ClickEvent, _, cx| view.refresh_audit(false, cx)),
                    ))
                    .when(can_load_more, |bar| {
                        bar.child(control("nas-audit-more", "加载更多", false).on_click(
                            cx.listener(|view, _: &ClickEvent, _, cx| view.refresh_audit(true, cx)),
                        ))
                    })
                    .child(row_button(
                        "audit-failed-toggle".to_owned(),
                        if self.audit_failed_only {
                            "显示全部审计".to_owned()
                        } else {
                            "只看失败审计".to_owned()
                        },
                        RowActionKind::AuditToggleFailed,
                    ))
                    .child(row_button(
                        "audit-logs-nasd".to_owned(),
                        "nasd 日志".to_owned(),
                        RowActionKind::LoadLogs("nasd.service".to_owned()),
                    ))
                    .child(row_button(
                        "audit-logs-privd".to_owned(),
                        "nas-privd 日志".to_owned(),
                        RowActionKind::LoadLogs("nas-privd.service".to_owned()),
                    ))
                    .child(danger_button(
                        "audit-prune".to_owned(),
                        "清理全部审计记录".to_owned(),
                        RowActionKind::PruneAudit,
                    )),
            )
            .child(self.render_system_logs())
            .children(
                self.audit_note
                    .iter()
                    .map(|note| div().text_sm().child(note.clone())),
            )
            .children(self.audit_error.iter().map(|error| {
                div()
                    .text_sm()
                    .text_color(rgb(shell::danger()))
                    .child(error.clone())
            }))
            .when(self.audit_loading, |page| {
                page.child(div().text_sm().child("正在读取审计记录…"))
            })
            .child(list)
    }
}

impl Prototype {
    fn render_system_logs(&self) -> impl IntoElement {
        let mut block = div()
            .w_full()
            .flex()
            .flex_col()
            .gap_2()
            .p(px(16.))
            .border_1()
            .border_color(rgb(shell::border()))
            .rounded(px(12.))
            .bg(rgb(shell::panel()))
            .child(
                div()
                    .text_size(px(14.))
                    .child("运行日志（journal，最近 200 行，最新在前）"),
            );
        if let Some(logs) = &self.system_logs {
            block = block
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(shell::muted()))
                        .child(format!(
                            "{} · 采集 {} · {} 行{}",
                            logs.unit,
                            platform::format_timestamp(logs.collected_at),
                            logs.lines.len(),
                            if logs.truncated { " · 已裁剪" } else { "" }
                        )),
                )
                .child(code_lines(&logs.lines.join("\n"), 200));
        } else if !self.system_logs_loading {
            block = block.child(
                div()
                    .text_sm()
                    .text_color(rgb(shell::muted()))
                    .child("选择上方按钮读取 nasd 或 nas-privd 的最近运行日志。"),
            );
        }
        if let Some(error) = &self.system_logs_error {
            block = block.child(
                div()
                    .text_sm()
                    .text_color(rgb(shell::danger()))
                    .child(error.clone()),
            );
        }
        if self.system_logs_loading {
            block = block.child(div().text_sm().child("正在读取运行日志…"));
        }
        block
    }
}

/// 逗号、空格或换行分隔的列表，忽略空项并去重。
fn split_network_list(value: &str) -> Vec<String> {
    let mut items = Vec::new();
    for item in value.split([',', '，', ' ', '\n', '\t']) {
        let item = item.trim();
        if !item.is_empty() && !items.iter().any(|existing: &String| existing == item) {
            items.push(item.to_owned());
        }
    }
    items
}

/// 以等宽小字号展示多行文本；只渲染前 `limit` 行。
fn code_lines(text: &str, limit: usize) -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .flex_col()
        .p(px(8.))
        .bg(rgb(shell::subtle()))
        .children(text.lines().take(limit).map(|line| {
            div().text_sm().child(if line.is_empty() {
                "\u{00a0}".to_owned()
            } else {
                line.to_owned()
            })
        }))
}

fn network_service_card(service: &NetworkServiceState) -> impl IntoElement {
    div()
        .min_w(px(220.))
        .flex()
        .flex_col()
        .gap_1()
        .p(px(16.))
        .border_1()
        .border_color(rgb(shell::border()))
        .rounded(px(12.))
        .bg(rgb(shell::panel()))
        .child(div().text_size(px(13.)).child(service.unit.clone()))
        .child(
            div()
                .text_sm()
                .text_color(rgb(shell::muted()))
                .child(if service.installed {
                    format!(
                        "{} / {}",
                        service
                            .active_state
                            .clone()
                            .unwrap_or_else(|| "未知".to_owned()),
                        service
                            .sub_state
                            .clone()
                            .unwrap_or_else(|| "未知".to_owned())
                    )
                } else {
                    "未安装".to_owned()
                }),
        )
}

fn marked_field(id: &'static str, field: Entity<TextField>) -> impl IntoElement {
    div()
        .relative()
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, (), _, _| platform::position_control(id, bounds),
            )
            .absolute()
            .inset_0(),
        )
        .child(field)
}

/// 行内按钮：Canvas 负责绘制，原生按钮负责键盘/读屏可达与点击回传。
fn row_button(key: String, label: String, event: RowActionKind) -> gpui::Stateful<gpui::Div> {
    let marker = key.clone();
    // v3 ghost 次按钮：透明底 + 细边框，悬停才浮现底色与边框高亮。
    let p = theme::v3();
    div()
        .id(gpui::ElementId::Name(key.into()))
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .min_h(px(36.))
        .min_w(px(44.))
        .px(px(12.))
        .rounded(px(theme::V3_RADIUS_MD))
        .border_1()
        .border_color(rgb(p.hair))
        .bg(rgba(0x00000000))
        .text_color(rgb(p.t2))
        .text_size(px(theme::V3_FS_12))
        .font_weight(gpui::FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(|mut style| {
            style.background = Some(rgb(p.sunken).into());
            style.border_color = Some(rgb(p.hair_2).into());
            style.text.color = Some(rgb(p.t1).into());
            style
        })
        .active(|style| style.opacity(0.85))
        .child(label)
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, (), _, _| platform::position_row_action(&marker, bounds),
            )
            .absolute()
            .inset_0(),
        )
        .on_click(move |_, _, _| {
            let _ = platform::events_sender().try_send(PlatformEvent::RowAction(event.clone()));
        })
}

/// 主按钮：同屏最多一个，强调当前页面唯一主动作。
fn primary_button(key: String, label: String, event: RowActionKind) -> gpui::Stateful<gpui::Div> {
    let marker = key.clone();
    div()
        .id(gpui::ElementId::Name(key.into()))
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .min_h(px(44.))
        .min_w(px(44.))
        .px(px(18.))
        .rounded(px(10.))
        .bg(rgb(shell::accent()))
        .text_color(rgb(shell::accent_text()))
        .text_size(px(13.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(|style| style.bg(rgb(shell::accent_hover())))
        .active(|style| style.bg(rgb(shell::accent_hover())).opacity(0.9))
        .child(label)
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, (), _, _| platform::position_row_action(&marker, bounds),
            )
            .absolute()
            .inset_0(),
        )
        .on_click(move |_, _, _| {
            let _ = platform::events_sender().try_send(PlatformEvent::RowAction(event.clone()));
        })
}

/// 危险按钮：删除、清空、回滚等不可逆或高风险动作。
fn danger_button(key: String, label: String, event: RowActionKind) -> gpui::Stateful<gpui::Div> {
    let marker = key.clone();
    div()
        .id(gpui::ElementId::Name(key.into()))
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .min_h(px(44.))
        .min_w(px(44.))
        .px(px(14.))
        .rounded(px(10.))
        .bg(rgb(shell::danger_soft()))
        .text_color(rgb(shell::danger()))
        .cursor_pointer()
        .hover(|style| style.bg(rgb(shell::panel())))
        .child(label)
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, (), _, _| platform::position_row_action(&marker, bounds),
            )
            .absolute()
            .inset_0(),
        )
        .on_click(move |_, _, _| {
            let _ = platform::events_sender().try_send(PlatformEvent::RowAction(event.clone()));
        })
}

/// 侧栏导航项：图标 + 文字，选中为强调色胶囊，悬停为浅灰。
fn nav_control(
    id: &'static str,
    label: &'static str,
    icon: Icon,
    current: bool,
    compact: bool,
    hovered: bool,
) -> gpui::Stateful<gpui::Div> {
    let p = theme::v3();
    // 选中态分两层，确保内容永不被背景盖住：
    //   底层 absolute inset_0 = 半透明青底 + 左侧发光竖条
    //   上层 relative         = 图标 + 文字
    // 底色用 8% 青（0x22d3ee14），比 10% 更淡，避免整块感。
    let mut item = div()
        .id(id)
        .relative()
        .flex()
        .items_center()
        .gap_2()
        .when(!compact, |item| item.w_full())
        .min_w(px(48.))
        .min_h(px(40.))
        .px(px(12.))
        .rounded(px(theme::V3_RADIUS_MD))
        .cursor_pointer()
        .when(!current, |item| {
            item.hover(|mut style| {
                style.background = Some(neon::row_hover_bg().into());
                style
            })
        });

    // 底层：选中背景 + 左侧竖条（absolute，永远在内容之下）。
    if current {
        item = item.child(
            div()
                .absolute()
                .inset_0()
                .rounded(px(theme::V3_RADIUS_MD))
                .bg(rgba(0x22d3ee14))
                .child(
                    div()
                        .absolute()
                        .left(px(0.))
                        .top(px(8.))
                        .bottom(px(8.))
                        .w(px(3.))
                        .rounded(px(2.))
                        .bg(rgb(theme::NEON_CYAN))
                        .shadow(vec![
                            gpui::BoxShadow::new(px(0.), px(0.), rgba(0xaa22d3ee).into())
                                .blur_radius(px(8.))
                                .spread_radius(px(0.)),
                        ]),
                ),
        );
    }

    // 上层：内容用 relative，保证绘制在背景之上。
    item.child(
        div()
            .relative()
            .flex()
            .items_center()
            .gap_2()
            .text_color(rgb(if current { theme::NEON_CYAN } else { p.t2 }))
            .child(icons::nav_icon(
                icon,
                if current { theme::NEON_CYAN } else { p.t3 },
                if hovered { 1.06 } else { 1.0 },
            ))
            .child(div().text_size(px(theme::V3_FS_13)).child(label)),
    )
    .child(
        canvas(
            |_, _, _| (),
            move |bounds, (), _, _| platform::position_row_action(id, bounds),
        )
        .absolute()
        .inset_0(),
    )
}

/// v3 字段标签：小号、次级色、中等字重。
fn field_label(label: &'static str) -> gpui::Div {
    let p = theme::v3();
    div()
        .text_size(px(theme::V3_FS_12))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(rgb(p.t2))
        .child(label)
}

fn control(id: &'static str, label: &'static str, current: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .relative()
        .flex()
        .items_center()
        .min_w(px(48.))
        .min_h(px(48.))
        .px(px(14.))
        .border_1()
        .border_color(rgb(if current {
            shell::accent()
        } else {
            shell::border()
        }))
        .rounded_md()
        .bg(if current {
            rgb(shell::accent_soft())
        } else {
            rgb(shell::panel())
        })
        .text_color(rgb(if current {
            shell::accent()
        } else {
            shell::text()
        }))
        .cursor_pointer()
        .hover(|style| style.bg(rgb(shell::subtle())))
        .child(label)
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, (), _, _| {
                    platform::position_control(id, bounds.dilate(px(1.)));
                },
            )
            .absolute()
            .inset_0(),
        )
}

impl Render for Prototype {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !matches!(self.auth, AuthState::SignedIn(_) | AuthState::Fixture) {
            return self.render_auth(cx).into_any_element();
        }
        if matches!(self.route, Route::Files | Route::Storage) {
            platform::set_row_actions(Vec::new());
        }
        let page = match (self.route, &self.server) {
            (Route::Overview, ServerStatus::Fixture) => self.render_overview(cx).into_any_element(),
            (Route::Overview, ServerStatus::Ready(health)) => self
                .render_dashboard(&health.version, window.viewport_size().width < px(560.), cx)
                .into_any_element(),
            (Route::Overview, ServerStatus::Unavailable) => {
                div().child(CONNECTION_FAILURE).into_any_element()
            }
            (Route::Overview, ServerStatus::Checking) => div().into_any_element(),
            (Route::Files, ServerStatus::Fixture) => self.render_files(cx).into_any_element(),
            (Route::Files, _) => self.render_files_live(cx).into_any_element(),
            (Route::Storage, _) => self.render_storage_live(cx).into_any_element(),
            (Route::Shares, _) => self.render_shares_live(cx).into_any_element(),
            (Route::Network, _) => self.render_network_live(cx).into_any_element(),
            (Route::Tasks, ServerStatus::Fixture) => div()
                .child("任务功能需要连接真实主服务。")
                .into_any_element(),
            (Route::Tasks, _) => self.render_tasks(cx).into_any_element(),
            (Route::Account, ServerStatus::Fixture) => div()
                .child("账户功能需要连接真实主服务。")
                .into_any_element(),
            (Route::Account, _) => self.render_account(cx).into_any_element(),
            (Route::Users, ServerStatus::Fixture) => div()
                .child("用户管理需要连接真实主服务。")
                .into_any_element(),
            (Route::Users, _) => self.render_users(cx).into_any_element(),
            (Route::Audit, ServerStatus::Fixture) => div()
                .child("审计记录需要连接真实主服务。")
                .into_any_element(),
            (Route::Audit, _) => self.render_audit(cx).into_any_element(),
        };
        let compact = shell::compact(window);
        let admin = self.is_admin();
        let navigation = div()
            .relative()
            .flex()
            .gap_2()
            .when(compact, |nav| nav.flex_wrap())
            .when(!compact, |nav| nav.flex_col())
            // 旧的滑动高亮条已移除：它用高饱和青色实心块 + 硬编码行高计算位置，
            // 与新选中态（半透明青底 + 左侧发光竖条）叠加会形成错位亮块。
            .children(
                Route::ALL
                    .into_iter()
                    .enumerate()
                    .filter(move |(_, route)| !route.admin_only() || admin)
                    .map(|(index, route)| {
                        let hovered = self.hovered_nav == Some(index);
                        nav_control(
                            route.link_id(),
                            route.title(),
                            route.icon(),
                            route == self.route,
                            compact,
                            hovered,
                        )
                        .on_hover(move |hovered: &bool, _, _| {
                            let _ = platform::events_sender()
                                .try_send(PlatformEvent::HoverNav(hovered.then_some(index)));
                        })
                        .on_click(move |_, _, _| platform::navigate(route.path()))
                    }),
            )
            // 侧栏底部设置入口：轻量文字项，与导航项样式区分开。
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .mt(px(theme::V3_SPACE_4))
                    .pt(px(theme::V3_SPACE_3))
                    .border_t_1()
                    .border_color(rgb(theme::v3().hair))
                    .child(
                        neon::tool_item(
                            "theme-cycle",
                            format!("主题 · {}", theme::mode().label()),
                            Some("theme-cycle"),
                        )
                        .on_click(|_, _, _| {
                            let _ = platform::events_sender()
                                .try_send(PlatformEvent::RowAction(RowActionKind::CycleTheme));
                        }),
                    )
                    .child(
                        neon::tool_item(
                            "motion-cycle",
                            format!("动效 · {}", theme::motion().label()),
                            Some("motion-cycle"),
                        )
                        .on_click(|_, _, _| {
                            let _ = platform::events_sender()
                                .try_send(PlatformEvent::RowAction(RowActionKind::CycleMotion));
                        }),
                    )
                    .child(
                        neon::tool_item(
                            "notifications-toggle",
                            if self.notifications_open {
                                "收起通知".to_owned()
                            } else if self.unread_notices > 0 {
                                format!("通知 · {}", self.unread_notices)
                            } else {
                                "通知".to_owned()
                            },
                            Some("notifications-toggle"),
                        )
                        .on_click(|_, _, _| {
                            let _ = platform::events_sender().try_send(PlatformEvent::RowAction(
                                RowActionKind::ToggleNotifications,
                            ));
                        }),
                    ),
            );
        let page = div()
            .w_full()
            .flex()
            .flex_col()
            .gap_3()
            .when(self.notifications_open, |wrapper| {
                wrapper.child(self.render_notifications())
            })
            .child(page);
        let page = div()
            .w_full()
            .relative()
            .child(motion::page_in(page))
            .children(self.toast.as_ref().map(|toast| self.render_toast(toast)))
            .children(
                self.danger_confirm
                    .as_ref()
                    .map(|confirm| self.render_danger_confirm(confirm)),
            );
        // 各页的右上角主动作：目前只有存储页有「刷新」。
        let header_action = match self.route {
            Route::Storage => Some(
                row_button(
                    "storage-reload".to_owned(),
                    "刷新".to_owned(),
                    RowActionKind::StorageReload,
                )
                .child(icons::nav_icon(Icon::Storage, theme::v3().t2, 0.78))
                .into_any_element(),
            ),
            Route::Files => Some(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        row_button(
                            "files-reload".to_owned(),
                            "刷新".to_owned(),
                            RowActionKind::FilesReload,
                        )
                        .child(icons::nav_icon(
                            Icon::Files,
                            theme::v3().t2,
                            0.78,
                        )),
                    )
                    .child(primary_button(
                        "files-upload".to_owned(),
                        "上传".to_owned(),
                        RowActionKind::FilesUpload,
                    ))
                    .into_any_element(),
            ),
            Route::Shares => Some(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        row_button(
                            "shares-reload".to_owned(),
                            "刷新".to_owned(),
                            RowActionKind::SharesReload,
                        )
                        .child(icons::nav_icon(
                            Icon::Shares,
                            theme::v3().t2,
                            0.78,
                        )),
                    )
                    // 同一时刻只显示一个「新建共享」：
                    // 空状态已带按钮时，右上角不再重复；表单展开后也不再显示。
                    .when(
                        self.is_admin() && !self.share_form_open && !self.shares.is_empty(),
                        |row| {
                            row.child(primary_button(
                                "shares-create-ask".to_owned(),
                                "新建共享".to_owned(),
                                RowActionKind::SharesAskCreate,
                            ))
                        },
                    )
                    .into_any_element(),
            ),
            _ => None,
        };
        shell::layout(
            window,
            self.route.title(),
            &self.server,
            header_action,
            navigation,
            page,
        )
        .into_any_element()
    }
}

fn role_label(role: UserRole) -> &'static str {
    match role {
        UserRole::Admin => "管理员",
        UserRole::User => "普通用户",
        UserRole::Readonly => "只读用户",
    }
}

fn next_role(role: UserRole) -> UserRole {
    match role {
        UserRole::Admin => UserRole::User,
        UserRole::User => UserRole::Readonly,
        UserRole::Readonly => UserRole::Admin,
    }
}

fn outcome_label(outcome: AuditOutcome) -> &'static str {
    match outcome {
        AuditOutcome::Success => "成功",
        AuditOutcome::Failure => "失败",
    }
}

fn job_state_label(state: JobState) -> &'static str {
    match state {
        JobState::Queued => "排队中",
        JobState::Running => "运行中",
        JobState::Succeeded => "已完成",
        JobState::Failed => "失败",
        JobState::Cancelled => "已取消",
    }
}

/// 同步无障碍页面信息。`announce` 为 false 时只更新页面结构，不播报路由，
/// 用于启动时尚未确定登录状态、或登录页等不应宣称“已进入某页”的场景。
fn sync_accessible_page(route: Route, fixture: bool, announce: bool) {
    let has_text_field =
        (fixture && route == Route::Overview) || matches!(route, Route::Account | Route::Users);
    if let Err(error) = platform::set_accessible_page(
        route.link_id(),
        route.title(),
        route.description(fixture),
        has_text_field,
        fixture && route == Route::Files,
    ) {
        platform::log_error(&format!("无法同步无障碍页面：{error:?}"));
    }
    if announce {
        platform::announce(&format!("已进入{}页", route.title()));
    }
}

#[wasm_bindgen(start)]
pub fn start() {
    gpui_platform::web_init();
    platform::watch_graphics_startup();
    gpui_platform::single_threaded_web().run(|cx: &mut App| {
        let regular = include_bytes!("../assets/fonts/Inter-Regular.ttf").as_slice();
        let medium = include_bytes!("../assets/fonts/Inter-Medium.ttf").as_slice();
        let semibold = include_bytes!("../assets/fonts/Inter-SemiBold.ttf").as_slice();
        let chinese = include_bytes!("../assets/fonts/NotoSansSC-Regular.ttf").as_slice();
        // 数值、IP、序列号用 IBM Plex Sans：字面比 Inter 更规整，数字等宽感更好。
        let mono = include_bytes!("../assets/fonts/IBMPlexSans-Regular.ttf").as_slice();
        if let Err(error) = cx.text_system().add_fonts(vec![
            Cow::Borrowed(regular),
            Cow::Borrowed(medium),
            Cow::Borrowed(semibold),
            Cow::Borrowed(chinese),
            Cow::Borrowed(mono),
        ]) {
            platform::show_startup_error(
                "无法加载原型字体。请重新加载页面。",
                &format!("{error:#}"),
            );
            return;
        }

        platform::install_event_listeners(platform::events_sender());
        cx.bind_keys([
            KeyBinding::new("backspace", Backspace, Some(TEXT_FIELD_CONTEXT)),
            KeyBinding::new("delete", Delete, Some(TEXT_FIELD_CONTEXT)),
            KeyBinding::new("left", Left, Some(TEXT_FIELD_CONTEXT)),
            KeyBinding::new("right", Right, Some(TEXT_FIELD_CONTEXT)),
            KeyBinding::new("home", Home, Some(TEXT_FIELD_CONTEXT)),
            KeyBinding::new("end", End, Some(TEXT_FIELD_CONTEXT)),
            KeyBinding::new("ctrl-a", SelectAll, Some(TEXT_FIELD_CONTEXT)),
            KeyBinding::new("cmd-a", SelectAll, Some(TEXT_FIELD_CONTEXT)),
            KeyBinding::new("ctrl-v", Paste, Some(TEXT_FIELD_CONTEXT)),
            KeyBinding::new("cmd-v", Paste, Some(TEXT_FIELD_CONTEXT)),
            KeyBinding::new("ctrl-c", Copy, Some(TEXT_FIELD_CONTEXT)),
            KeyBinding::new("cmd-c", Copy, Some(TEXT_FIELD_CONTEXT)),
            KeyBinding::new("ctrl-x", Cut, Some(TEXT_FIELD_CONTEXT)),
            KeyBinding::new("cmd-x", Cut, Some(TEXT_FIELD_CONTEXT)),
            KeyBinding::new("enter", Submit, Some(TEXT_FIELD_CONTEXT)),
            KeyBinding::new("tab", NextField, Some(TEXT_FIELD_CONTEXT)),
            KeyBinding::new("shift-tab", PreviousField, Some(TEXT_FIELD_CONTEXT)),
        ]);

        let route = Route::from_location();
        let field = cx.new(|cx| TextField::new("输入中文…", cx));
        let username_field = cx.new(|cx| {
            TextField::with_options(
                "用户名",
                "nas-auth-username",
                false,
                Some("nas-box-username"),
                cx,
            )
        });
        let password_field = cx.new(|cx| {
            TextField::with_options(
                "密码",
                "nas-auth-password",
                true,
                Some("nas-box-password"),
                cx,
            )
        });
        let confirm_field = cx.new(|cx| {
            TextField::with_options(
                "确认密码",
                "nas-auth-confirm",
                true,
                Some("nas-box-confirm"),
                cx,
            )
        });
        let current_password_field = cx.new(|cx| {
            TextField::with_options(
                "当前密码",
                "nas-account-current",
                true,
                Some("nas-box-account-current"),
                cx,
            )
        });
        let new_password_field = cx.new(|cx| {
            TextField::with_options(
                "新密码",
                "nas-account-new",
                true,
                Some("nas-box-account-new"),
                cx,
            )
        });
        let new_confirm_field = cx.new(|cx| {
            TextField::with_options(
                "确认新密码",
                "nas-account-confirm",
                true,
                Some("nas-box-account-confirm"),
                cx,
            )
        });
        let new_username_field = cx.new(|cx| {
            TextField::with_options(
                "新用户名",
                "nas-users-new-username",
                false,
                Some("nas-box-users-username"),
                cx,
            )
        });
        let new_user_password_field = cx.new(|cx| {
            TextField::with_options(
                "新用户密码",
                "nas-users-new-password",
                true,
                Some("nas-box-users-password"),
                cx,
            )
        });
        let mount_device_field = cx.new(|cx| {
            TextField::with_options(
                "设备名，例如 sdb1",
                "nas-storage-device",
                false,
                Some("nas-box-storage-device"),
                cx,
            )
        });
        let mount_name_field = cx.new(|cx| {
            TextField::with_options(
                "挂载点名，例如 data2",
                "nas-storage-mount",
                false,
                Some("nas-box-storage-mount"),
                cx,
            )
        });
        let opened = cx.open_window(WindowOptions::default(), move |window, cx| {
            cx.new(|cx| {
                Prototype::new(
                    route,
                    Fields {
                        search: field,
                        username: username_field,
                        password: password_field,
                        confirm: confirm_field,
                        current_password: current_password_field,
                        new_password: new_password_field,
                        new_confirm: new_confirm_field,
                        new_username: new_username_field,
                        new_user_password: new_user_password_field,
                        mount_device: mount_device_field,
                        mount_name: mount_name_field,
                    },
                    window,
                    cx,
                )
            })
        });
        match opened {
            Ok(window) => {
                let mut picker_cx = cx.to_async();
                let mut upload_cx = cx.to_async();
                let mut download_cx = cx.to_async();
                let routes = Route::ALL.map(|route| (route.link_id(), route.path(), route.title()));
                if let Err(error) = platform::install_accessibility(
                    &routes,
                    platform::events_sender(),
                    move || {
                        if let Err(error) =
                            window.update(&mut picker_cx, |view, _, cx| view.start_pick(cx))
                        {
                            platform::log_error(&format!("文件选择入口不可用：{error:#}"));
                        }
                    },
                    move || {
                        if let Err(error) =
                            window.update(&mut upload_cx, |view, _, cx| view.start_upload(cx))
                        {
                            platform::log_error(&format!("上传入口不可用：{error:#}"));
                        }
                    },
                    move || {
                        if let Err(error) =
                            window.update(&mut download_cx, |view, _, cx| view.start_download(cx))
                        {
                            platform::log_error(&format!("下载入口不可用：{error:#}"));
                        }
                    },
                ) {
                    platform::log_error(&format!("无法安装无障碍控件：{error:?}"));
                }
                // 启动时登录状态未知：只建立页面结构，不播报“已进入某页”。
                sync_accessible_page(route, false, false);
                platform::set_connection_status(ServerStatus::Checking.label());
            }
            Err(error) => platform::show_startup_error(
                "无法打开 Rust NAS 原型窗口。请检查浏览器的图形支持后重试。",
                &format!("{error:#}"),
            ),
        }
    });
}

fn files_join(base: &str, name: &str) -> String {
    if base.is_empty() {
        name.to_owned()
    } else {
        format!("{base}/{name}")
    }
}

struct UploadState {
    name: String,
    sent: u64,
    total: u64,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Prototype {
    fn format_size(bytes: u64) -> String {
        let mut value = bytes as f64;
        for unit in ["B", "KiB", "MiB", "GiB"] {
            if value < 1024.0 {
                return format!("{value:.1} {unit}");
            }
            value /= 1024.0;
        }
        format!("{value:.1} TiB")
    }

    fn render_files_live(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::v3();
        let mut actions: Vec<(String, String, RowActionKind)> = vec![
            (
                "files-reload".to_owned(),
                "刷新目录".to_owned(),
                RowActionKind::FilesReload,
            ),
            (
                "files-up".to_owned(),
                "返回上级".to_owned(),
                RowActionKind::FilesUp,
            ),
            (
                "files-mkdir".to_owned(),
                "新建目录".to_owned(),
                RowActionKind::FilesMkdir,
            ),
            (
                "files-upload".to_owned(),
                "上传文件".to_owned(),
                RowActionKind::FilesUpload,
            ),
            (
                "files-sort".to_owned(),
                format!(
                    "排序：{} {}",
                    match self.files_sort {
                        ListSort::Name => "名称",
                        ListSort::Size => "大小",
                        ListSort::Modified => "时间",
                    },
                    match self.files_order {
                        ListOrder::Ascending => "升序",
                        ListOrder::Descending => "降序",
                    }
                ),
                RowActionKind::FilesToggleSort,
            ),
            (
                "files-trash".to_owned(),
                "回收站".to_owned(),
                RowActionKind::FilesTrashToggle,
            ),
        ];
        if self.files_page > 1 {
            actions.push((
                "files-prev".to_owned(),
                "上一页".to_owned(),
                RowActionKind::FilesPrev,
            ));
        }
        if (self.files_page as u64) * 100 < u64::from(self.files_total) {
            actions.push((
                "files-next".to_owned(),
                "下一页".to_owned(),
                RowActionKind::FilesNext,
            ));
        }
        if let Some(selected) = &self.files_selected {
            actions.push((
                "files-rename".to_owned(),
                "重命名选中条目".to_owned(),
                RowActionKind::FilesRename,
            ));
            actions.push((
                "files-move".to_owned(),
                "移动选中条目".to_owned(),
                RowActionKind::FilesMove,
            ));
            actions.push((
                "files-copy".to_owned(),
                "复制选中条目".to_owned(),
                RowActionKind::FilesCopy,
            ));
            actions.push((
                "files-delete".to_owned(),
                format!("删除 {selected} 到回收站"),
                RowActionKind::FilesDelete(selected.clone()),
            ));
        }
        if self.upload.is_some() {
            actions.push((
                "files-cancel-upload".to_owned(),
                "取消上传".to_owned(),
                RowActionKind::FilesCancelUpload,
            ));
        }
        for (index, entry) in self.files_entries.iter().enumerate() {
            let open = if entry.kind == FileKind::Directory {
                RowActionKind::FilesOpen(entry.path.clone())
            } else {
                RowActionKind::FilesPreview(entry.path.clone())
            };
            actions.push((
                format!("files-{index}-open"),
                format!("打开 {}", entry.name),
                open,
            ));
            if entry.kind == FileKind::File {
                actions.push((
                    format!("files-{index}-download"),
                    format!("下载 {}", entry.name),
                    RowActionKind::FilesDownload(entry.path.clone()),
                ));
            }
            actions.push((
                format!("files-{index}-select"),
                format!("选择 {}", entry.name),
                RowActionKind::FilesSelect(entry.path.clone()),
            ));
            actions.push((
                format!("files-{index}-delete"),
                format!("删除 {}", entry.name),
                RowActionKind::FilesDelete(entry.path.clone()),
            ));
        }
        if self.files_trash_open {
            for (index, entry) in self.files_trash.iter().enumerate() {
                actions.push((
                    format!("files-trash-{index}-restore"),
                    format!("恢复 {}", entry.name),
                    RowActionKind::FilesRestore(entry.id.clone()),
                ));
                actions.push((
                    format!("files-trash-{index}-purge"),
                    format!("彻底删除 {}", entry.name),
                    RowActionKind::FilesPurge(entry.id.clone()),
                ));
            }
        }
        platform::set_row_actions(
            actions
                .into_iter()
                .map(|(key, label, kind)| (key, label, PlatformEvent::RowAction(kind)))
                .collect(),
        );

        // 空状态与列表互斥：目录为空时只渲染空状态卡，不渲染表格。
        let mut rows = div().w_full().flex().flex_col().gap_2();
        if self.files_entries.is_empty() && !self.files_loading {
            let action = primary_button(
                "files-upload".to_owned(),
                "上传文件".to_owned(),
                RowActionKind::FilesUpload,
            )
            .into_any_element();
            rows = rows.child(neon::empty_state(
                icons::nav_icon(Icon::Files, theme::v3().t3, 1.4).into_any_element(),
                "此目录为空",
                "把文件拖到这里，或点「上传文件」从本机选择。当前目录：/",
                Some(action),
            ));
        }
        for (index, entry) in self.files_entries.iter().enumerate() {
            let selected = self.files_selected.as_deref() == Some(entry.path.as_str());
            let now = (js_sys::Date::now() / 1000.0) as i64;
            // 大小列：目录显示「—」，文件用自适应单位（1.2 KB 而非 1234 B）。
            let size_text = if entry.kind == FileKind::File {
                neon::format_size(entry.size)
            } else {
                "—".to_owned()
            };
            // 时间列：相对时间（刚刚/N 分钟前/N 小时前/昨天/N 天前），超一周显示日期。
            let time_text = neon::format_relative_time(entry.modified, now);
            let removing = self.files_removing.as_deref() == Some(entry.path.as_str());
            let is_dir = entry.kind == FileKind::Directory;
            // 文件按扩展名分色：文本青、图片紫、压缩包琥珀、其他灰。
            let (kind_label, kind_tone) = if is_dir {
                ("目录", neon::Tone::Cyan)
            } else {
                match entry
                    .name
                    .rsplit_once('.')
                    .map(|(_, ext)| ext.to_ascii_lowercase())
                    .as_deref()
                {
                    Some("txt" | "md" | "log" | "json" | "toml" | "yaml" | "yml" | "rs")
                    | Some("sh" | "conf" | "ini" | "csv") => ("文本", neon::Tone::Cyan),
                    Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp") => {
                        ("图片", neon::Tone::Violet)
                    }
                    Some("zip" | "tar" | "gz" | "xz" | "7z" | "bz2" | "rar") => {
                        ("压缩", neon::Tone::Amber)
                    }
                    _ => ("文件", neon::Tone::Muted),
                }
            };
            let row_element = div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .p(px(theme::V3_SPACE_3))
                .rounded(px(theme::V3_RADIUS_LG))
                .bg(if selected {
                    rgba(0x22d3ee14)
                } else {
                    rgb(theme::v3().surface)
                })
                .border_1()
                .border_color(rgb(theme::v3().hair))
                .hover(|mut style| {
                    style.background = Some(neon::row_hover_bg().into());
                    style
                })
                // 图标：目录用文件夹图标，文件用通用图标。
                .child(icons::nav_icon(
                    if is_dir { Icon::Files } else { Icon::Storage },
                    if is_dir {
                        theme::NEON_CYAN
                    } else {
                        theme::v3().t3
                    },
                    0.95,
                ))
                .child(neon::pill(kind_label, kind_tone))
                .child(
                    div()
                        .min_w(px(160.))
                        .flex_1()
                        .text_size(px(theme::V3_FS_13))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgb(theme::v3().t1))
                        .overflow_hidden()
                        // 中段省略：保留文件名前缀与扩展名（GPUI TruncateMiddle）。
                        .text_ellipsis_middle()
                        .child(entry.name.clone()),
                )
                // 大小列：固定宽度右对齐，保证同列数字对齐。
                .child(
                    div()
                        .w(px(88.))
                        .flex_none()
                        .flex()
                        .justify_end()
                        .child(neon::mono(size_text, theme::V3_FS_12, theme::v3().t3)),
                )
                // 时间列：固定宽度，相对时间。
                .child(div().w(px(96.)).flex_none().child(neon::mono(
                    time_text,
                    theme::V3_FS_12,
                    theme::v3().t3,
                )))
                // 主操作 + 「⋯」更多菜单：避免每行 4 个按钮造成拥挤。
                .child(row_button(
                    format!("files-{index}-open"),
                    if entry.kind == FileKind::Directory {
                        "打开"
                    } else {
                        "预览"
                    }
                    .to_owned(),
                    if entry.kind == FileKind::Directory {
                        RowActionKind::FilesOpen(entry.path.clone())
                    } else {
                        RowActionKind::FilesPreview(entry.path.clone())
                    },
                ))
                .child(
                    div()
                        .id(gpui::ElementId::Name(format!("files-{index}-more").into()))
                        .relative()
                        .flex()
                        .items_center()
                        .justify_center()
                        .min_h(px(36.))
                        .min_w(px(36.))
                        .rounded(px(theme::V3_RADIUS_MD))
                        .border_1()
                        .border_color(rgb(theme::v3().hair))
                        .cursor_pointer()
                        .text_size(px(theme::V3_FS_13))
                        .text_color(rgb(theme::v3().t2))
                        .hover(|mut style| {
                            style.background = Some(neon::row_hover_bg().into());
                            style
                        })
                        .child("⋯")
                        // 点击「⋯」展开该行的更多操作（选择/下载/删除）。
                        .on_click(cx.listener({
                            let path = entry.path.clone();
                            move |view, _, _, cx| view.files_toggle_more(path.clone(), cx)
                        }))
                        .child(
                            canvas(|_, _, _| (), {
                                let key: &'static str = match index {
                                    0 => "files-0-more",
                                    1 => "files-1-more",
                                    2 => "files-2-more",
                                    3 => "files-3-more",
                                    4 => "files-4-more",
                                    5 => "files-5-more",
                                    6 => "files-6-more",
                                    7 => "files-7-more",
                                    8 => "files-8-more",
                                    _ => "files-n-more",
                                };
                                move |bounds, (), _, _| platform::position_row_action(key, bounds)
                            })
                            .absolute()
                            .inset_0(),
                        ),
                )
                // 展开态：在行下方显示更多操作。
                .when(self.files_more == Some(entry.path.clone()), |row| {
                    row.child(
                        div()
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .pt(px(theme::V3_SPACE_2))
                            .child(row_button(
                                format!("files-{index}-select"),
                                "选择".to_owned(),
                                RowActionKind::FilesSelect(entry.path.clone()),
                            ))
                            .when(entry.kind == FileKind::File, |inner| {
                                inner.child(row_button(
                                    format!("files-{index}-download"),
                                    "下载".to_owned(),
                                    RowActionKind::FilesDownload(entry.path.clone()),
                                ))
                            })
                            .child(row_button(
                                format!("files-{index}-delete"),
                                "删除".to_owned(),
                                RowActionKind::FilesDelete(entry.path.clone()),
                            )),
                    )
                });
            rows = rows.child(if removing {
                motion::row_remove_out(format!("file-remove-{}", entry.path), row_element)
            } else {
                motion::row_scan_in(format!("file-{}", entry.path), index, row_element)
            });
        }

        let mut selected_panel = div().w_full().flex().flex_col().gap_2();
        if let Some(entry) = self.files_selected_entry() {
            selected_panel = selected_panel
                .child(
                    div()
                        .text_size(px(13.))
                        .child(format!("已选择 {}", entry.path)),
                )
                .child(div().text_sm().child("新名称"))
                .child(self.rename_field.clone())
                .child(div().text_sm().child("目标路径（相对共享根目录）"))
                .child(self.target_field.clone());
        }

        let mut preview_panel = div().w_full().flex().flex_col().gap_2();
        if let Some(preview) = &self.files_preview {
            let body = match preview.kind {
                PreviewKind::Text => {
                    let mut text = preview.text.clone().unwrap_or_default();
                    if preview.truncated {
                        text.push_str("\n…（仅显示前 64 KiB）");
                    }
                    text
                }
                PreviewKind::Binary => "二进制文件不提供文本预览，可下载后查看。".to_owned(),
                PreviewKind::Unsupported => "该类型暂不支持预览。".to_owned(),
            };
            preview_panel = preview_panel
                .child(div().text_size(px(13.)).child(format!(
                    "预览 {} · {}",
                    preview.entry.name,
                    Self::format_size(preview.entry.size)
                )))
                .child(
                    div()
                        .w_full()
                        .p(px(12.))
                        .bg(rgb(shell::panel()))
                        .border_1()
                        .border_color(rgb(shell::border()))
                        .rounded_md()
                        .text_size(px(12.))
                        .child(body),
                );
        }

        let mut trash_panel = div().w_full().flex().flex_col().gap_2();
        if self.files_trash_open {
            trash_panel = trash_panel.child(
                div()
                    .text_size(px(14.))
                    .child(format!("回收站（{} 项，可恢复）", self.files_trash.len())),
            );
            if self.files_trash.is_empty() {
                trash_panel = trash_panel.child(
                    div()
                        .text_sm()
                        .text_color(rgb(shell::muted()))
                        .child("回收站为空。"),
                );
            }
            for (index, entry) in self.files_trash.iter().enumerate() {
                trash_panel =
                    trash_panel.child(
                        div()
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .p(px(8.))
                            .border_b_1()
                            .border_color(rgb(shell::border()))
                            .child(div().min_w(px(160.)).flex_1().text_size(px(13.)).child(
                                format!(
                                    "{} · {}",
                                    entry.original_path,
                                    Self::format_size(entry.size)
                                ),
                            ))
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(rgb(shell::muted()))
                                    .child(platform::format_timestamp(entry.deleted_at)),
                            )
                            .child(row_button(
                                format!("files-trash-{index}-restore"),
                                "恢复".to_owned(),
                                RowActionKind::FilesRestore(entry.id.clone()),
                            ))
                            .child(row_button(
                                format!("files-trash-{index}-purge"),
                                "彻底删除".to_owned(),
                                RowActionKind::FilesPurge(entry.id.clone()),
                            )),
                    );
            }
        }

        let upload_panel = self.upload.as_ref().map(|state| {
            let percent = if state.total == 0 {
                100.0
            } else {
                state.sent as f64 * 100.0 / state.total as f64
            };
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_sm().child(format!(
                    "正在上传 {}：{:.0}%（{} / {}）",
                    state.name,
                    percent,
                    Self::format_size(state.sent),
                    Self::format_size(state.total)
                )))
                .child(
                    div().w_full().h(px(8.)).bg(rgb(shell::border())).child(
                        div()
                            .h(px(8.))
                            .w(gpui::relative((percent / 100.0) as f32))
                            .bg(rgb(shell::accent())),
                    ),
                )
        });

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_3()
            // 面包屑：每段可点击。根目录为「/」，其余按路径分段累积。
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(4.))
                    .child({
                        let mut crumb = div()
                            .id("files-crumb-root")
                            .relative()
                            .flex()
                            .items_center()
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(theme::V3_RADIUS_SM))
                            .cursor_pointer()
                            .text_size(px(theme::V3_FS_13))
                            .text_color(rgb(p.t1))
                            .child("/")
                            .on_click(
                                cx.listener(|view, _, _, cx| {
                                    view.files_open_path(String::new(), cx)
                                }),
                            )
                            .child(
                                canvas(
                                    |_, _, _| (),
                                    |bounds, (), _, _| {
                                        platform::position_row_action("files-crumb-root", bounds)
                                    },
                                )
                                .absolute()
                                .inset_0(),
                            );
                        for (i, segment) in self
                            .files_path
                            .split('/')
                            .filter(|s| !s.is_empty())
                            .enumerate()
                        {
                            let accumulated: String = self
                                .files_path
                                .split('/')
                                .filter(|s| !s.is_empty())
                                .take(i + 1)
                                .collect::<Vec<_>>()
                                .join("/");
                            let key: &'static str = match i {
                                0 => "files-crumb-0",
                                1 => "files-crumb-1",
                                2 => "files-crumb-2",
                                _ => "files-crumb-n",
                            };
                            crumb = crumb
                                .child(
                                    div()
                                        .text_size(px(theme::V3_FS_13))
                                        .text_color(rgb(p.t3))
                                        .child("/"),
                                )
                                .child({
                                    let target = accumulated.clone();
                                    div()
                                        .id(key)
                                        .relative()
                                        .flex()
                                        .items_center()
                                        .px(px(6.))
                                        .py(px(2.))
                                        .rounded(px(theme::V3_RADIUS_SM))
                                        .cursor_pointer()
                                        .text_size(px(theme::V3_FS_13))
                                        .text_color(rgb(p.t2))
                                        .child(segment.to_owned())
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            view.files_open_path(target.clone(), cx)
                                        }))
                                        .child(
                                            canvas(
                                                |_, _, _| (),
                                                move |bounds, (), _, _| {
                                                    platform::position_row_action(key, bounds)
                                                },
                                            )
                                            .absolute()
                                            .inset_0(),
                                        )
                                });
                        }
                        crumb
                    })
                    .child(
                        div()
                            .text_size(px(theme::V3_FS_12))
                            .text_color(rgb(p.t3))
                            .child(format!(
                                "· 共 {} 项 · 第 {} 页",
                                self.files_total, self.files_page
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(row_button(
                        "files-reload".to_owned(),
                        "刷新".to_owned(),
                        RowActionKind::FilesReload,
                    ))
                    .child(row_button(
                        "files-up".to_owned(),
                        "上级".to_owned(),
                        RowActionKind::FilesUp,
                    ))
                    // 空状态下隐藏工具栏上传按钮：空状态卡内已有「上传文件」，
                    // 避免同一动作出现两处（与共享页「新建共享」同一逻辑）。
                    .when(
                        !self.files_entries.is_empty() || self.files_loading,
                        |bar| {
                            bar.child(primary_button(
                                "files-upload".to_owned(),
                                "上传".to_owned(),
                                RowActionKind::FilesUpload,
                            ))
                        },
                    )
                    .child(row_button(
                        "files-sort".to_owned(),
                        "切换排序".to_owned(),
                        RowActionKind::FilesToggleSort,
                    ))
                    .child(row_button(
                        "files-trash".to_owned(),
                        "回收站".to_owned(),
                        RowActionKind::FilesTrashToggle,
                    ))
                    .when(self.files_page > 1, |bar| {
                        bar.child(row_button(
                            "files-prev".to_owned(),
                            "上一页".to_owned(),
                            RowActionKind::FilesPrev,
                        ))
                    })
                    .when(
                        (self.files_page as u64) * 100 < u64::from(self.files_total),
                        |bar| {
                            bar.child(row_button(
                                "files-next".to_owned(),
                                "下一页".to_owned(),
                                RowActionKind::FilesNext,
                            ))
                        },
                    ),
            )
            .children(upload_panel)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(self.new_dir_field.clone())
                    .child(row_button(
                        "files-mkdir".to_owned(),
                        "新建目录".to_owned(),
                        RowActionKind::FilesMkdir,
                    )),
            )
            .children(
                self.files_note
                    .iter()
                    .chain(self.files_error.iter())
                    .map(|message| div().text_sm().child(message.clone())),
            )
            .when(self.files_loading, |page| {
                page.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(motion::skeleton(420., 14.))
                        .child(motion::skeleton(260., 14.)),
                )
            })
            .child(rows)
            .when(self.files_selected.is_some(), |page| {
                page.child(selected_panel)
            })
            .when(self.files_preview.is_some(), |page| {
                page.child(preview_panel)
            })
            .when(self.files_trash_open, |page| page.child(trash_panel))
    }

    fn refresh_storage(&mut self, cx: &mut Context<Self>) {
        if self.storage_loading || !matches!(self.auth, AuthState::SignedIn(_)) {
            return;
        }
        self.storage_loading = true;
        self.storage_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = storage_api::disks().await;
            let capacity = storage_api::capacity().await;
            let _ = this.update(cx, |view, cx| {
                view.storage_loading = false;
                match result {
                    Ok(body) => view.storage_disks = body.disks,
                    Err(error) => {
                        let message = format!("无法读取存储信息。{error}");
                        platform::announce(&message);
                        view.storage_error = Some(message);
                    }
                }
                view.storage_capacity = capacity
                    .as_ref()
                    .ok()
                    .and_then(|metrics| metrics.mounts.clone());
                view.storage_swap = capacity.ok().and_then(|metrics| {
                    (metrics.swap_total_bytes > 0)
                        .then_some((metrics.swap_total_bytes, metrics.swap_used_bytes))
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// 该磁盘上已挂载分区里最大的使用率（0–100）。
    ///
    /// 通过 `MountCapacity.source`（分区设备名，如 `/dev/sda2` 或 `sda2`）
    /// 与该盘的分区名匹配；无匹配返回 `None`，调用方据此不显示进度条。
    fn disk_usage_percent(&self, disk: &DiskInfo) -> Option<f64> {
        let mounts = self.storage_capacity.as_ref()?;
        let mut best: Option<f64> = None;
        for part in &disk.partitions {
            let Some(percent) = mounts
                .iter()
                .filter(|m| {
                    m.source == part.name
                        || m.source == format!("/dev/{}", part.name)
                        || m.mount_point == part.mount_point.clone().unwrap_or_default()
                })
                .filter(|m| m.total_bytes > 0)
                .map(|m| m.used_bytes as f64 * 100.0 / m.total_bytes as f64)
                .reduce(f64::max)
            else {
                continue;
            };
            best = Some(best.map_or(percent, |b: f64| b.max(percent)));
        }
        best
    }

    /// 该磁盘已挂载分区的（已用, 总量）合计，用于使用率行右侧的绝对值。
    fn disk_used_total(&self, disk: &DiskInfo) -> Option<(u64, u64)> {
        let mounts = self.storage_capacity.as_ref()?;
        let matched = mounts.iter().filter(|m| {
            disk.partitions.iter().any(|part| {
                m.source == part.name
                    || m.source == format!("/dev/{}", part.name)
                    || m.mount_point == part.mount_point.clone().unwrap_or_default()
            })
        });
        let mut used = 0u64;
        let mut total = 0u64;
        let mut any = false;
        for mount in matched {
            any = true;
            used = used.saturating_add(mount.used_bytes);
            total = total.saturating_add(mount.total_bytes);
        }
        any.then_some((used, total))
    }

    fn storage_query_smart(&mut self, device: String, cx: &mut Context<Self>) {
        if self.storage_smart_loading.is_some() {
            return;
        }
        self.storage_smart_loading = Some(device.clone());
        self.storage_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = storage_api::smart(&device).await;
            let _ = this.update(cx, |view, cx| {
                view.storage_smart_loading = None;
                match result {
                    Ok(health) => {
                        platform::announce(&format!("已读取 {} 的健康信息", health.device));
                        view.storage_smart.insert(health.device.clone(), health);
                    }
                    Err(error) => view.storage_error = Some(format!("SMART 查询失败。{error}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn storage_prefill(&mut self, device: String, cx: &mut Context<Self>) {
        let name: String = device
            .chars()
            .filter(|character| character.is_ascii_lowercase() || character.is_ascii_digit())
            .collect();
        self.mount_device_field
            .update(cx, |field, cx| field.set_text(device, cx));
        self.mount_name_field
            .update(cx, |field, cx| field.set_text(name, cx));
        self.storage_mount = None;
        self.storage_error = None;
        self.storage_note =
            Some("已填入挂载表单。选择文件系统后点击「挂载」，再点击一次确认。".to_owned());
        cx.notify();
    }

    fn storage_ask_mount(&mut self, cx: &mut Context<Self>) {
        let device = self.mount_device_field.read(cx).text().trim().to_owned();
        let name = self.mount_name_field.read(cx).text().trim().to_owned();
        if !nas_protocol::privd::valid_device_name(&device) {
            self.storage_error = Some("设备名只允许小写字母和数字，例如 sdb1。".to_owned());
            cx.notify();
            return;
        }
        if !nas_protocol::privd::valid_mount_name(&name) {
            self.storage_error = Some("挂载点名只允许小写字母、数字、连字符和下划线。".to_owned());
            cx.notify();
            return;
        }
        let mount_point = format!("{}/{name}", nas_protocol::privd::MOUNT_ROOT);
        self.storage_mount = Some(MountDraft {
            device,
            mount_point: mount_point.clone(),
            filesystem: self.mount_filesystem.to_owned(),
        });
        self.storage_unmount = None;
        self.storage_error = None;
        let message = match &self.storage_mount {
            Some(draft) => format!(
                "确认把 {} 挂载到 {}（{}）。请再次点击「确认挂载」。",
                draft.device, draft.mount_point, draft.filesystem
            ),
            None => String::new(),
        };
        platform::announce(&message);
        self.storage_note = Some(message);
        cx.notify();
    }

    fn storage_confirm_mount(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.storage_mount.clone() else {
            return;
        };
        self.storage_mount = None;
        self.storage_error = None;
        self.storage_note = Some(format!(
            "正在挂载 {} 到 {}…",
            draft.device, draft.mount_point
        ));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = storage_api::mount(&MountRequest {
                device: draft.device.clone(),
                mount_point: draft.mount_point.clone(),
                filesystem: draft.filesystem.clone(),
                confirm: draft.mount_point.clone(),
            })
            .await;
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(mounted) => {
                        let message =
                            format!("已挂载 {} 到 {}", mounted.device, mounted.mount_point);
                        platform::announce(&message);
                        view.storage_note = Some(message);
                        view.refresh_storage(cx);
                    }
                    Err(error) => view.storage_error = Some(format!("挂载失败。{error}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn storage_cancel_mount(&mut self, cx: &mut Context<Self>) {
        self.storage_mount = None;
        self.storage_note = Some("已取消挂载。".to_owned());
        cx.notify();
    }

    fn storage_ask_unmount(&mut self, mount_point: String, cx: &mut Context<Self>) {
        self.storage_mount = None;
        self.storage_unmount = Some(mount_point.clone());
        self.storage_error = None;
        let message = format!("确认卸载 {mount_point}？请再次点击「确认卸载」。");
        platform::announce(&message);
        self.storage_note = Some(message);
        cx.notify();
    }

    fn storage_confirm_unmount(&mut self, cx: &mut Context<Self>) {
        let Some(mount_point) = self.storage_unmount.clone() else {
            return;
        };
        self.storage_unmount = None;
        self.storage_error = None;
        self.storage_note = Some(format!("正在卸载 {mount_point}…"));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = storage_api::unmount(&mount_point).await;
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(()) => {
                        let message = format!("已卸载 {mount_point}");
                        platform::announce(&message);
                        view.storage_note = Some(message);
                        view.refresh_storage(cx);
                    }
                    Err(error) => view.storage_error = Some(format!("卸载失败。{error}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn storage_cancel_unmount(&mut self, cx: &mut Context<Self>) {
        self.storage_unmount = None;
        self.storage_note = Some("已取消卸载。".to_owned());
        cx.notify();
    }

    fn render_storage_live(&self, _cx: &mut Context<Self>) -> impl IntoElement {
        let admin = self.is_admin();
        let p = theme::v3();
        let mut actions: Vec<(String, String, RowActionKind)> = vec![(
            "storage-reload".to_owned(),
            "刷新存储".to_owned(),
            RowActionKind::StorageReload,
        )];
        if admin {
            actions.push((
                "storage-mount-ask".to_owned(),
                "挂载".to_owned(),
                RowActionKind::StorageMountAsk,
            ));
            actions.push((
                "storage-fs".to_owned(),
                format!("文件系统：{}", self.mount_filesystem),
                RowActionKind::StorageCycleFilesystem,
            ));
        }
        if let Some(draft) = &self.storage_mount {
            actions.push((
                "storage-mount-confirm".to_owned(),
                format!("确认挂载 {} 到 {}", draft.device, draft.mount_point),
                RowActionKind::StorageMountConfirm,
            ));
            actions.push((
                "storage-mount-cancel".to_owned(),
                "取消挂载".to_owned(),
                RowActionKind::StorageMountCancel,
            ));
        }
        if self.storage_unmount.is_some() {
            actions.push((
                "storage-unmount-confirm".to_owned(),
                "确认卸载".to_owned(),
                RowActionKind::StorageUnmountConfirm,
            ));
            actions.push((
                "storage-unmount-cancel".to_owned(),
                "取消卸载".to_owned(),
                RowActionKind::StorageUnmountCancel,
            ));
        }
        for (index, disk) in self.storage_disks.iter().enumerate() {
            actions.push((
                format!("storage-{index}-smart"),
                format!("查询 {} 的 SMART", disk.name),
                RowActionKind::StorageSmart(disk.name.clone()),
            ));
            for (part_index, part) in disk.partitions.iter().enumerate() {
                match &part.mount_point {
                    Some(mounted) if mounted.starts_with(nas_protocol::privd::MOUNT_ROOT) => {
                        actions.push((
                            format!("storage-{index}-{part_index}-unmount"),
                            format!("卸载 {}", mounted),
                            RowActionKind::StorageUnmountAsk(mounted.clone()),
                        ));
                    }
                    Some(_) => {}
                    None => {
                        actions.push((
                            format!("storage-{index}-{part_index}-prefill"),
                            format!("把 {} 填入挂载表单", part.name),
                            RowActionKind::StoragePrefill(part.name.clone()),
                        ));
                    }
                }
            }
        }
        platform::set_row_actions(
            actions
                .into_iter()
                .map(|(key, label, kind)| (key, label, PlatformEvent::RowAction(kind)))
                .collect(),
        );

        let mut rows = div().w_full().flex().flex_col().gap(px(20.));
        if self.storage_disks.is_empty() && !self.storage_loading {
            rows = rows.child(
                neon::panel()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p(px(theme::V3_SPACE_6))
                    .child(
                        div()
                            .text_size(px(theme::V3_FS_14))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(p.t1))
                            .child("未读取到块设备"),
                    )
                    .child(
                        div()
                            .text_size(px(theme::V3_FS_12))
                            .text_color(rgb(p.t2))
                            .child("检查权限或连接磁盘后刷新；SMART 需要特权助手可用。"),
                    ),
            );
        }
        for (index, disk) in self.storage_disks.iter().enumerate() {
            let mut card = neon::panel()
                .flex()
                .flex_col()
                .gap_3()
                .p(px(theme::V3_SPACE_5))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(theme::V3_FS_17))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(rgb(p.t1))
                                .child(format!(
                                    "{} · {}",
                                    disk.name,
                                    disk.model.clone().unwrap_or_else(|| "未知型号".to_owned())
                                )),
                        )
                        .child(neon::pill(
                            if disk.rotational {
                                "机械硬盘"
                            } else {
                                "固态硬盘"
                            },
                            if disk.rotational {
                                neon::Tone::Violet
                            } else {
                                neon::Tone::Cyan
                            },
                        ))
                        .when(disk.removable, |row| {
                            row.child(neon::pill("可移动", neon::Tone::Amber))
                        })
                        .child(
                            row_button(
                                format!("storage-{index}-smart"),
                                "SMART".to_owned(),
                                RowActionKind::StorageSmart(disk.name.clone()),
                            )
                            .child(icons::nav_icon(
                                Icon::Activity,
                                p.t2,
                                0.78,
                            )),
                        )
                        .when(
                            self.storage_smart_loading.as_deref() == Some(disk.name.as_str()),
                            |row| {
                                row.child(
                                    div()
                                        .text_size(px(theme::V3_FS_12))
                                        .text_color(rgb(p.t3))
                                        .child("查询中…"),
                                )
                            },
                        ),
                )
                .child(
                    // 硬件标识行：序列号 · 容量 · 接口，用等宽字体。
                    div()
                        .w_full()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(theme::V3_FS_12))
                        .text_color(rgb(p.ident))
                        .child(neon::mono(
                            format!(
                                "序列号 {}",
                                disk.serial.clone().unwrap_or_else(|| "未知".to_owned())
                            ),
                            theme::V3_FS_12,
                            p.ident,
                        ))
                        .child("·")
                        .child(
                            div()
                                .font(gpui::Font {
                                    family: "IBM Plex Sans".into(),
                                    ..Default::default()
                                })
                                .text_size(px(theme::V3_FS_12))
                                .text_color(rgb(p.t3))
                                .child(motion::animated_bytes(
                                    &format!("disk-size-{}", disk.name),
                                    disk.size_bytes,
                                )),
                        )
                        .when(disk.bus.is_some(), |row| {
                            row.child("·").child(
                                div()
                                    .text_size(px(theme::V3_FS_12))
                                    .text_color(rgb(p.t3))
                                    .child(format!(
                                        "接口 {}",
                                        disk.bus.clone().unwrap_or_default().to_uppercase()
                                    )),
                            )
                        }),
                )
                // 内嵌 SMART 健康（有缓存才显示；未查询时只留按钮）。
                .when_some(self.storage_smart.get(&disk.name), |card, health| {
                    let (verdict, tone) = match health.passed {
                        Some(true) => ("健康".to_owned(), neon::Tone::Green),
                        Some(false) => ("异常".to_owned(), neon::Tone::Red),
                        None => (
                            health
                                .message
                                .clone()
                                .unwrap_or_else(|| "SMART 结论未知".to_owned()),
                            neon::Tone::Muted,
                        ),
                    };
                    let details = [
                        health
                            .temperature_celsius
                            .map(|v| format!("温度 {v:.0} °C")),
                        health.power_on_hours.map(|v| format!("通电 {v} 小时")),
                        health
                            .reallocated_sectors
                            .map(|v| format!("重映射扇区 {v}")),
                        health.percentage_used.map(|v| format!("寿命已用 {v:.0}%")),
                    ]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" · ");
                    card.child(
                        div()
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            // 健康状态用带呼吸点的胶囊（用户指定 status_pill）。
                            .child(neon::status_pill(verdict, tone))
                            .when(!details.is_empty(), |row| {
                                row.child(
                                    div()
                                        .text_size(px(theme::V3_FS_12))
                                        .text_color(rgb(p.t2))
                                        .child(details),
                                )
                            }),
                    )
                })
                // 使用率（用户指定结构）：
                //   使用率                    7%   31.8 / 447.1 GiB
                //   [████░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░]
                //
                // 用绝对定位把左右两组分别钉在容器两端：
                // GPUI 的 justify_between / ml_auto 在该 flex_col 子项里都不生效
                // （实测右组始终紧贴左组），绝对定位是确定性做法。
                .when_some(self.disk_usage_percent(disk), |card, percent| {
                    let used_total = self
                        .disk_used_total(disk)
                        .map(|(used, total)| {
                            format!("{} / {}", Self::format_size(used), Self::format_size(total))
                        })
                        .unwrap_or_default();
                    let tone = neon::capacity_tone(percent);
                    let mut right = div()
                        .absolute()
                        .right(px(0.))
                        .top(px(0.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(neon::pill(format!("{percent:.0}%"), tone));
                    if !used_total.is_empty() {
                        right = right.child(neon::mono(used_total, theme::V3_FS_12, p.t3));
                    }
                    card.child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .relative()
                                    .w_full()
                                    .h(px(22.))
                                    .child(
                                        div()
                                            .absolute()
                                            .left(px(0.))
                                            .top(px(0.))
                                            .h(px(22.))
                                            .flex()
                                            .items_center()
                                            .text_size(px(theme::V3_FS_12))
                                            .text_color(rgb(p.t3))
                                            .child("使用率"),
                                    )
                                    .child(right),
                            )
                            .child(neon::capacity_bar(percent, tone)),
                    )
                })
                // 分区区与上方信息用一条细分隔线隔开（用户结构里的 ────）。
                .child(
                    div()
                        .w_full()
                        .h(px(1.))
                        .bg(rgb(p.hair))
                        .my(px(theme::V3_SPACE_2)),
                );
            if disk.partitions.is_empty() {
                card = card.child(
                    div()
                        .text_sm()
                        .text_color(rgb(shell::muted()))
                        .child("没有可展示的分区。"),
                );
            }
            for (part_index, part) in disk.partitions.iter().enumerate() {
                let filesystem = part
                    .filesystem
                    .clone()
                    .unwrap_or_else(|| "未识别文件系统".to_owned());
                let uuid = part.uuid.clone().unwrap_or_else(|| "无 UUID".to_owned());
                // 严格两行（用户指定结构）：
                //   分区 sda1                      <- 第一行，主色
                //   48.0 MiB · vfat · UUID · /     <- 第二行，小字次要色
                let mount_label = part
                    .mount_point
                    .clone()
                    .unwrap_or_else(|| "未挂载".to_owned());
                let status_label = match &part.mount_point {
                    Some(mounted) if mounted.starts_with(nas_protocol::privd::MOUNT_ROOT) => {
                        "受控挂载"
                    }
                    Some(_) => "系统挂载",
                    None => "未挂载",
                };
                let mut row = div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .py(px(theme::V3_SPACE_2))
                    .child(div().flex().items_center().gap_2().child(neon::mono(
                        format!("分区 {}", part.name),
                        theme::V3_FS_13,
                        p.t1,
                    )))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(theme::V3_FS_11))
                            .text_color(rgb(p.ident))
                            .child(Self::format_size(part.size_bytes))
                            .child("·")
                            .child(filesystem.clone())
                            .child("·")
                            .child(uuid.clone())
                            .child("·")
                            .child(mount_label)
                            .child("·")
                            .child(status_label),
                    );
                match &part.mount_point {
                    Some(mounted) if mounted.starts_with(nas_protocol::privd::MOUNT_ROOT) => {
                        row = row.child(row_button(
                            format!("storage-{index}-{part_index}-unmount"),
                            "卸载".to_owned(),
                            RowActionKind::StorageUnmountAsk(mounted.clone()),
                        ));
                    }
                    // 状态已在第二行文字里，这里不再重复。
                    Some(_) => {}
                    None => {
                        if admin {
                            row = row.child(row_button(
                                format!("storage-{index}-{part_index}-prefill"),
                                "填入挂载".to_owned(),
                                RowActionKind::StoragePrefill(part.name.clone()),
                            ));
                        }
                    }
                }
                card = card.child(row);
            }
            rows = rows.child(motion::card_in(
                format!("disk-{}", disk.name),
                index,
                card.hover(|mut style| {
                    style.box_shadow = Some(neon::panel_hover_shadow());
                    style
                }),
            ));
        }

        // 交换空间面板：真实 swap 总量/已用（本机为 zram0 8G + swapfile 16G）。
        let swap_panel = self.storage_swap.map(|(total, used)| {
            let percent = if total == 0 {
                0.0
            } else {
                used as f64 * 100.0 / total as f64
            };
            let tone = neon::capacity_tone(percent);
            neon::panel()
                .flex()
                .flex_col()
                .gap_3()
                .p(px(theme::V3_SPACE_5))
                // 标题行：标题在左，百分比贴右（与磁盘卡使用率行同一节奏）。
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(theme::V3_FS_17))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(rgb(p.t1))
                                .child("交换空间"),
                        )
                        .child(div().flex_1())
                        .child(neon::pill(format!("{percent:.0}%"), tone)),
                )
                .child(neon::capacity_bar(percent, tone))
                // 分项说明填满空间，避免「已用/剩余」孤零零贴底。
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(theme::V3_FS_12))
                        .text_color(rgb(p.ident))
                        .child(format!("已用 {}", Self::format_size(used)))
                        .child("·")
                        .child(format!(
                            "剩余 {}",
                            Self::format_size(total.saturating_sub(used))
                        ))
                        .child("·")
                        .child(format!("总量 {}", Self::format_size(total))),
                )
                // 分项说明（用户指定结构）：
                //   Swap 23.0 GiB · zram0 8.0 GiB + swapfile 15.0 GiB
                //   已用 0.0 B · 剩余 24.0 GiB
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .pt(px(theme::V3_SPACE_2))
                        .border_t_1()
                        .border_color(rgb(p.hair))
                        .child(
                            div()
                                .text_size(px(theme::V3_FS_12))
                                .text_color(rgb(p.ident))
                                .child(format!(
                                    "Swap {} · zram0 + swapfile",
                                    Self::format_size(total)
                                )),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.))
                                .text_size(px(theme::V3_FS_12))
                                .text_color(rgb(p.ident))
                                .child(format!("已用 {}", Self::format_size(used)))
                                .child("·")
                                .child(format!(
                                    "剩余 {}",
                                    Self::format_size(total.saturating_sub(used))
                                )),
                        )
                        .child(
                            div()
                                .text_size(px(theme::V3_FS_11))
                                .text_color(rgb(p.t3))
                                .child("swap 用尽会导致内存分配失败，进而触发 OOM。"),
                        ),
                )
        });

        // SMART 已内嵌到各磁盘卡片，不再单独渲染面板。

        // 容量总览摘要条：一行极简汇总（总容量 / 已用 / 占比），
        // 各磁盘的细分占用已内嵌在磁盘卡片里，避免重复展示。
        let capacity_summary = self.storage_capacity.as_ref().map(|mounts| {
            let total: u64 = mounts.iter().map(|m| m.total_bytes).sum();
            let used: u64 = mounts.iter().map(|m| m.used_bytes).sum();
            let percent = if total == 0 {
                0.0
            } else {
                used as f64 * 100.0 / total as f64
            };
            let tone = neon::capacity_tone(percent);
            neon::panel()
                .flex()
                .flex_col()
                .gap_3()
                .p(px(theme::V3_SPACE_4))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_3()
                        .child(
                            div()
                                .text_size(px(theme::V3_FS_12))
                                .text_color(rgb(p.t3))
                                .child("总容量"),
                        )
                        .child(neon::mono(Self::format_size(total), theme::V3_FS_17, p.t1))
                        .child(
                            div()
                                .text_size(px(theme::V3_FS_12))
                                .text_color(rgb(p.t3))
                                .child("已用"),
                        )
                        .child(neon::mono(Self::format_size(used), theme::V3_FS_13, p.t2))
                        .child(neon::pill(format!("{percent:.0}%"), tone))
                        .child(
                            div()
                                .text_size(px(theme::V3_FS_12))
                                .text_color(rgb(p.t3))
                                .child(format!("{} 个挂载点", mounts.len())),
                        ),
                )
                .child(neon::capacity_bar(percent, tone))
        });

        let mut mount_panel = neon::panel()
            .flex()
            .flex_col()
            .gap_3()
            .p(px(theme::V3_SPACE_5));
        if admin {
            mount_panel = mount_panel
                .child(
                    div()
                        .text_size(px(theme::V3_FS_17))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(p.t1))
                        .child("受控挂载"),
                )
                .child(
                    div()
                        .text_size(px(theme::V3_FS_12))
                        .text_color(rgb(p.t2))
                        .child("目标固定为 /data/mnt/<挂载点名>，使用 nosuid,nodev；挂载点必须为空，失败会自动回滚。"),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(self.mount_device_field.clone())
                        .child(self.mount_name_field.clone())
                        .child(row_button(
                            "storage-fs".to_owned(),
                            format!("文件系统 {}", self.mount_filesystem),
                            RowActionKind::StorageCycleFilesystem,
                        ))
                        .child(primary_button(
                            "storage-mount-ask".to_owned(),
                            "挂载".to_owned(),
                            RowActionKind::StorageMountAsk,
                        )),
                );
        }
        if let Some(draft) = &self.storage_mount {
            mount_panel = mount_panel.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().text_sm().child(format!(
                        "确认：{} → {}（{}）",
                        draft.device, draft.mount_point, draft.filesystem
                    )))
                    .child(primary_button(
                        "storage-mount-confirm".to_owned(),
                        "确认挂载".to_owned(),
                        RowActionKind::StorageMountConfirm,
                    ))
                    .child(row_button(
                        "storage-mount-cancel".to_owned(),
                        "取消".to_owned(),
                        RowActionKind::StorageMountCancel,
                    )),
            );
        }
        if let Some(mount_point) = &self.storage_unmount {
            mount_panel = mount_panel.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().text_sm().child(format!(
                        "确认卸载 {mount_point}？卸载前请确认没有服务正在使用该目录。"
                    )))
                    .child(danger_button(
                        "storage-unmount-confirm".to_owned(),
                        "确认卸载".to_owned(),
                        RowActionKind::StorageUnmountConfirm,
                    ))
                    .child(row_button(
                        "storage-unmount-cancel".to_owned(),
                        "取消".to_owned(),
                        RowActionKind::StorageUnmountCancel,
                    )),
            );
        }

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(20.))
            // 说明文字（刷新按钮已移到标题行右上角）。
            .child(
                div()
                    .w_full()
                    .text_size(px(theme::V3_FS_13))
                    .text_color(rgb(p.t2))
                    .child(STORAGE_DESCRIPTION),
            )
            .children(
                self.storage_note
                    .iter()
                    .map(|note| div().text_sm().child(note.clone())),
            )
            .children(self.storage_error.iter().map(|error| {
                div()
                    .text_size(px(theme::V3_FS_12))
                    .text_color(rgb(p.red))
                    .child(error.clone())
            }))
            .when(self.storage_loading, |page| {
                page.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(motion::skeleton(420., 14.))
                        .child(motion::skeleton(260., 14.)),
                )
            })
            .children(capacity_summary)
            .children(swap_panel)
            .child(rows)
            .children(
                (admin || self.storage_mount.is_some() || self.storage_unmount.is_some())
                    .then_some(mount_panel),
            )
    }

    fn refresh_shares(&mut self, cx: &mut Context<Self>) {
        if self.shares_loading || !matches!(self.auth, AuthState::SignedIn(_)) {
            return;
        }
        self.shares_loading = true;
        self.shares_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let shares = shares_api::shares().await;
            let users = shares_api::linux_users().await;
            let _ = this.update(cx, |view, cx| {
                view.shares_loading = false;
                match shares {
                    Ok(body) => {
                        view.shares = body.shares;
                        view.samba_status = Some(body.samba);
                        view.shares_revision = body.revision;
                        view.shares_pending = body.pending;
                    }
                    Err(error) => {
                        let message = format!("无法读取共享配置。{error}");
                        platform::announce(&message);
                        view.shares_error = Some(message);
                    }
                }
                match users {
                    Ok(body) => {
                        view.linux_users = body.users;
                        view.groups = body.groups;
                        view.samba_status = Some(body.samba);
                    }
                    Err(error) => {
                        if view.shares_error.is_none() {
                            view.shares_error = Some(format!("无法读取 Linux 用户。{error}"));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 应用内通知中心：保留最近 50 条，未读计数在导航中展示。
    fn notify(&mut self, level: NoticeLevel, message: String, cx: &mut Context<Self>) {
        platform::announce(&message);
        let notice = Notice {
            at: platform::unix_now(),
            level,
            message,
        };
        self.notifications.insert(0, notice.clone());
        self.notifications.truncate(50);
        self.toast = Some(notice.clone());
        let toast_at = notice.at;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = this.update(cx, |view, cx| {
                if view.toast.as_ref().map(|toast| toast.at) == Some(toast_at) {
                    view.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
        if !self.notifications_open {
            self.unread_notices = self.unread_notices.saturating_add(1).min(99);
        }
        cx.notify();
    }

    fn share_note(&mut self, message: String, cx: &mut Context<Self>) {
        self.shares_note = Some(message.clone());
        self.shares_error = None;
        self.notify(NoticeLevel::Success, message, cx);
    }

    fn share_error(&mut self, message: String, cx: &mut Context<Self>) {
        self.shares_error = Some(message.clone());
        self.notify(NoticeLevel::Error, message, cx);
    }

    fn shares_ask_create(&mut self, cx: &mut Context<Self>) {
        // 表单还没展开时，第一次点「新建共享」只负责展开表单，
        // 不立即校验（字段此时必然为空，报错反而干扰）。
        if !self.share_form_open {
            self.share_form_open = true;
            cx.notify();
            return;
        }
        let spec = ShareSpec {
            name: self.share_name_field.read(cx).text().trim().to_owned(),
            path: self.share_path_field.read(cx).text().trim().to_owned(),
            read_only: self.share_read_only,
            valid_users: Vec::new(),
            valid_groups: Vec::new(),
            create_mask: "0664".to_owned(),
            browseable: true,
        };
        if let Err(message) = nas_shares::validate(&spec) {
            self.share_error(message.to_owned(), cx);
            return;
        }
        self.pending_share_create = Some(spec.clone());
        self.pending_share_delete = None;
        self.share_note(
            format!(
                "准备创建共享 {} → {}。请再次点击「确认创建」。",
                spec.name, spec.path
            ),
            cx,
        );
    }

    fn shares_confirm_create(&mut self, cx: &mut Context<Self>) {
        let Some(spec) = self.pending_share_create.clone() else {
            return;
        };
        self.pending_share_create = None;
        cx.spawn(async move |this, cx| {
            let result = shares_api::create_share(&spec).await;
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(created) => {
                        view.share_name_field
                            .update(cx, |field, cx| field.set_text(String::new(), cx));
                        view.share_path_field
                            .update(cx, |field, cx| field.set_text(String::new(), cx));
                        view.share_note(format!("已创建共享 {}。", created.name), cx);
                        view.refresh_shares(cx);
                    }
                    Err(error) => view.share_error(format!("创建共享失败。{error}"), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn shares_cancel_create(&mut self, cx: &mut Context<Self>) {
        self.pending_share_create = None;
        // 取消即收起表单，回到空状态或表格。
        self.share_form_open = false;
        self.share_note("已取消创建共享。".to_owned(), cx);
    }

    fn shares_ask_delete(&mut self, name: String, cx: &mut Context<Self>) {
        self.pending_share_create = None;
        self.pending_share_delete = Some(name.clone());
        self.share_note(
            format!("准备删除共享 {name}（只删除配置，不删除目录内容）。请再次点击「确认删除」。"),
            cx,
        );
    }

    fn shares_confirm_delete(&mut self, cx: &mut Context<Self>) {
        let Some(name) = self.pending_share_delete.clone() else {
            return;
        };
        self.pending_share_delete = None;
        let revision = self.shares_revision.clone();
        cx.spawn(async move |this, cx| {
            let result = shares_api::delete_share(&name, &revision).await;
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(()) => {
                        view.share_note(format!("已删除共享 {name}。"), cx);
                        view.refresh_shares(cx);
                    }
                    Err(error) => view.share_error(format!("删除共享失败。{error}"), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn shares_ask_edit(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(share) = self.shares.iter().find(|share| share.name == name).cloned() else {
            self.share_error("共享不存在，请刷新。".to_owned(), cx);
            return;
        };
        self.pending_share_create = None;
        self.pending_share_delete = None;
        self.pending_share_edit = Some(share.clone());
        self.editing_share = Some(share.name.clone());
        self.share_read_only = share.read_only;
        self.share_name_field
            .update(cx, |field, cx| field.set_text(share.name.clone(), cx));
        self.share_path_field
            .update(cx, |field, cx| field.set_text(share.path.clone(), cx));
        self.share_note(
            format!(
                "正在编辑 {}。修改字段后点击「保存修改」，会再次确认。",
                share.name
            ),
            cx,
        );
    }

    fn shares_confirm_edit(&mut self, cx: &mut Context<Self>) {
        let Some(name) = self.editing_share.clone() else {
            return;
        };
        let Some(previous) = self.pending_share_edit.clone() else {
            self.share_note("请先修改字段并点击「保存修改」。".to_owned(), cx);
            return;
        };
        let spec = ShareSpec {
            name: name.clone(),
            path: self.share_path_field.read(cx).text().trim().to_owned(),
            read_only: self.share_read_only,
            valid_users: previous.valid_users.clone(),
            valid_groups: previous.valid_groups.clone(),
            create_mask: previous.create_mask.clone(),
            browseable: previous.browseable,
        };
        if let Err(message) = nas_shares::validate(&spec) {
            self.share_error(message.to_owned(), cx);
            return;
        }
        let revision = self.shares_revision.clone();
        self.pending_share_edit = None;
        cx.spawn(async move |this, cx| {
            let result = shares_api::update_share(&name, &spec, &revision).await;
            let _ = this.update(cx, |view, cx| match result {
                Ok(updated) => {
                    view.editing_share = None;
                    view.share_name_field
                        .update(cx, |field, cx| field.set_text(String::new(), cx));
                    view.share_path_field
                        .update(cx, |field, cx| field.set_text(String::new(), cx));
                    view.share_note(format!("已更新共享 {}。", updated.name), cx);
                    view.refresh_shares(cx);
                }
                Err(error) => view.share_error(format!("更新共享失败。{error}"), cx),
            });
        })
        .detach();
    }

    fn shares_cancel_edit(&mut self, cx: &mut Context<Self>) {
        self.editing_share = None;
        self.pending_share_edit = None;
        self.share_name_field
            .update(cx, |field, cx| field.set_text(String::new(), cx));
        self.share_path_field
            .update(cx, |field, cx| field.set_text(String::new(), cx));
        self.share_note("已取消编辑。".to_owned(), cx);
    }

    fn shares_ask_acl(&mut self, name: String, cx: &mut Context<Self>) {
        self.acl_share = Some(name.clone());
        self.acl_entries = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = shares_api::share_acl(&name).await;
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(acl) => {
                        view.acl_entries = Some(acl.entries);
                        view.share_note(format!("已读取 {name} 的目录 ACL。"), cx);
                    }
                    Err(error) => view.share_error(format!("读取 ACL 失败。{error}"), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn shares_acl_change(&mut self, apply: bool, cx: &mut Context<Self>) {
        let Some(name) = self.acl_share.clone() else {
            return;
        };
        let principal = self.acl_principal_field.read(cx).text().trim().to_owned();
        let permissions = self.acl_permissions_field.read(cx).text().trim().to_owned();
        if principal.is_empty() {
            self.share_error("请填写 ACL 用户或组名。".to_owned(), cx);
            return;
        }
        let request = SetShareAclRequest {
            kind: if self.acl_kind_group {
                AclPrincipal::Group
            } else {
                AclPrincipal::User
            },
            name: principal,
            permissions: if apply { Some(permissions) } else { None },
        };
        cx.spawn(async move |this, cx| {
            let result = shares_api::set_share_acl(&name, &request).await;
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(acl) => {
                        view.acl_entries = Some(acl.entries);
                        view.share_note(
                            format!(
                                "已更新 {name} 的目录 ACL（{}）。",
                                if apply { "设置" } else { "移除" }
                            ),
                            cx,
                        );
                    }
                    Err(error) => view.share_error(format!("更新 ACL 失败。{error}"), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn group_create(&mut self, cx: &mut Context<Self>) {
        let name = self.group_field.read(cx).text().trim().to_owned();
        if !nas_users::valid_managed_group_name(&name) {
            self.share_error(
                "共享组名必须以 nas-smb- 开头，后接小写字母或数字。".to_owned(),
                cx,
            );
            return;
        }
        cx.spawn(async move |this, cx| {
            let result = shares_api::create_group(&name).await;
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(()) => {
                        view.group_field
                            .update(cx, |field, cx| field.set_text(String::new(), cx));
                        view.share_note(format!("已创建共享组 {name}。"), cx);
                        view.refresh_shares(cx);
                    }
                    Err(error) => view.share_error(format!("创建共享组失败。{error}"), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn group_confirm_delete(&mut self, cx: &mut Context<Self>) {
        let Some(name) = self.pending_group_delete.clone() else {
            return;
        };
        self.pending_group_delete = None;
        cx.spawn(async move |this, cx| {
            let result = shares_api::delete_group(&name).await;
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(()) => {
                        view.share_note(format!("已删除共享组 {name}。"), cx);
                        view.refresh_shares(cx);
                    }
                    Err(error) => view.share_error(format!("删除共享组失败。{error}"), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn shares_cancel_delete(&mut self, cx: &mut Context<Self>) {
        self.pending_share_delete = None;
        self.share_note("已取消删除共享。".to_owned(), cx);
    }

    fn linux_user_create(&mut self, cx: &mut Context<Self>) {
        let name = self.linux_user_field.read(cx).text().trim().to_owned();
        if !nas_users::valid_user_name(&name) {
            self.share_error(
                "Linux 用户名只允许小写字母、数字、下划线和连字符，且不能使用保留账号。".to_owned(),
                cx,
            );
            return;
        }
        cx.spawn(async move |this, cx| {
            let result = shares_api::create_linux_user(&name).await;
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(()) => {
                        view.linux_user_field
                            .update(cx, |field, cx| field.set_text(String::new(), cx));
                        view.share_note(format!("已创建 Linux 用户 {name}。"), cx);
                        view.refresh_shares(cx);
                    }
                    Err(error) => view.share_error(format!("创建用户失败。{error}"), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn linux_user_toggle_lock(&mut self, name: String, locked: bool, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let result = shares_api::set_linux_user_locked(&name, locked).await;
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(()) => {
                        let action = if locked { "锁定" } else { "解锁" };
                        view.share_note(format!("已{action}用户 {name}。"), cx);
                        view.refresh_shares(cx);
                    }
                    Err(error) => view.share_error(format!("修改用户状态失败。{error}"), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn linux_user_ask_delete(&mut self, name: String, cx: &mut Context<Self>) {
        self.pending_password_user = None;
        self.pending_user_delete = Some(name.clone());
        self.share_note(
            format!("准备删除 Linux 用户 {name}（不删除家目录）。请再次点击「确认删除用户」。"),
            cx,
        );
    }

    fn linux_user_confirm_delete(&mut self, cx: &mut Context<Self>) {
        let Some(name) = self.pending_user_delete.clone() else {
            return;
        };
        self.pending_user_delete = None;
        cx.spawn(async move |this, cx| {
            let result = shares_api::delete_linux_user(&name).await;
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(()) => {
                        view.share_note(format!("已删除 Linux 用户 {name}。"), cx);
                        view.refresh_shares(cx);
                    }
                    Err(error) => view.share_error(format!("删除用户失败。{error}"), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn linux_user_cancel_delete(&mut self, cx: &mut Context<Self>) {
        self.pending_user_delete = None;
        self.share_note("已取消删除用户。".to_owned(), cx);
    }

    fn linux_password_ask(&mut self, name: String, cx: &mut Context<Self>) {
        self.pending_user_delete = None;
        self.pending_password_user = Some(name.clone());
        self.share_note(
            format!("准备为 {name} 设置 SMB 密码。输入密码后请再次点击「确认设置密码」。"),
            cx,
        );
    }

    fn linux_password_confirm(&mut self, cx: &mut Context<Self>) {
        let Some(name) = self.pending_password_user.clone() else {
            return;
        };
        let password = self.smb_password_field.read(cx).text().to_owned();
        if !nas_users::valid_password(&password) {
            self.share_error("SMB 密码需为 8-128 个字符，且不能包含换行。".to_owned(), cx);
            return;
        }
        self.pending_password_user = None;
        cx.spawn(async move |this, cx| {
            let result = shares_api::set_samba_password(&name, &password).await;
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(()) => {
                        view.smb_password_field
                            .update(cx, |field, cx| field.set_text(String::new(), cx));
                        view.share_note(format!("已更新 {name} 的 SMB 密码。"), cx);
                    }
                    Err(error) => view.share_error(format!("设置 SMB 密码失败。{error}"), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn linux_password_cancel(&mut self, cx: &mut Context<Self>) {
        self.pending_password_user = None;
        self.smb_password_field
            .update(cx, |field, cx| field.set_text(String::new(), cx));
        self.share_note("已取消设置 SMB 密码。".to_owned(), cx);
    }

    fn render_shares_live(&self, _cx: &mut Context<Self>) -> impl IntoElement {
        let admin = self.is_admin();
        let mut actions: Vec<(String, String, RowActionKind)> = vec![(
            "shares-reload".to_owned(),
            "刷新共享".to_owned(),
            RowActionKind::SharesReload,
        )];
        if admin {
            actions.push((
                "shares-create-ask".to_owned(),
                "新建共享".to_owned(),
                RowActionKind::SharesAskCreate,
            ));
            actions.push((
                "shares-readonly".to_owned(),
                format!("只读：{}", if self.share_read_only { "是" } else { "否" }),
                RowActionKind::SharesToggleReadOnly,
            ));
        }
        if let Some(spec) = &self.pending_share_create {
            actions.push((
                "shares-create-confirm".to_owned(),
                format!("确认创建 {}", spec.name),
                RowActionKind::SharesConfirmCreate,
            ));
            actions.push((
                "shares-create-cancel".to_owned(),
                "取消创建".to_owned(),
                RowActionKind::SharesCancelCreate,
            ));
        }
        if self.pending_share_delete.is_some() {
            actions.push((
                "shares-delete-confirm".to_owned(),
                "确认删除共享".to_owned(),
                RowActionKind::SharesConfirmDelete,
            ));
            actions.push((
                "shares-delete-cancel".to_owned(),
                "取消删除共享".to_owned(),
                RowActionKind::SharesCancelDelete,
            ));
        }
        if self.editing_share.is_some() {
            actions.push((
                "shares-edit-save".to_owned(),
                "保存修改".to_owned(),
                RowActionKind::SharesConfirmEdit,
            ));
            actions.push((
                "shares-edit-cancel".to_owned(),
                "取消编辑".to_owned(),
                RowActionKind::SharesCancelEdit,
            ));
        }
        if self.acl_share.is_some() {
            actions.push((
                "shares-acl-kind".to_owned(),
                if self.acl_kind_group {
                    "主体：组"
                } else {
                    "主体：用户"
                }
                .to_owned(),
                RowActionKind::SharesAclToggleKind,
            ));
            actions.push((
                "shares-acl-apply".to_owned(),
                "设置权限".to_owned(),
                RowActionKind::SharesAclApply,
            ));
            actions.push((
                "shares-acl-remove".to_owned(),
                "移除条目".to_owned(),
                RowActionKind::SharesAclRemove,
            ));
        }
        if admin {
            actions.push((
                "shares-group-create".to_owned(),
                "创建共享组".to_owned(),
                RowActionKind::GroupCreate,
            ));
            for (index, group) in self.groups.iter().enumerate() {
                actions.push((
                    format!("shares-group-{index}-delete"),
                    format!("删除共享组 {}", group.name),
                    RowActionKind::GroupAskDelete(group.name.clone()),
                ));
            }
            if self.pending_group_delete.is_some() {
                actions.push((
                    "shares-group-confirm".to_owned(),
                    "确认删除组".to_owned(),
                    RowActionKind::GroupConfirmDelete,
                ));
                actions.push((
                    "shares-group-cancel".to_owned(),
                    "取消删除组".to_owned(),
                    RowActionKind::GroupCancelDelete,
                ));
            }
        }
        for (index, share) in self.shares.iter().enumerate() {
            if admin {
                actions.push((
                    format!("shares-{index}-edit"),
                    format!("编辑共享 {}", share.name),
                    RowActionKind::SharesAskEdit(share.name.clone()),
                ));
                actions.push((
                    format!("shares-{index}-acl"),
                    format!("管理 {} 的权限", share.name),
                    RowActionKind::SharesAskAcl(share.name.clone()),
                ));
                actions.push((
                    format!("shares-{index}-delete"),
                    format!("删除共享 {}", share.name),
                    RowActionKind::SharesAskDelete(share.name.clone()),
                ));
            }
        }
        if admin {
            actions.push((
                "linux-user-create".to_owned(),
                "创建 Linux 用户".to_owned(),
                RowActionKind::LinuxUserCreate,
            ));
        }
        for (index, user) in self.linux_users.iter().enumerate() {
            if !admin {
                continue;
            }
            let locked = user.locked == Some(true);
            actions.push((
                format!("linux-{index}-lock"),
                format!("{}用户 {}", if locked { "解锁" } else { "锁定" }, user.name),
                RowActionKind::LinuxUserToggleLock {
                    name: user.name.clone(),
                    locked: !locked,
                },
            ));
            actions.push((
                format!("linux-{index}-password"),
                format!("设置 {} 的 SMB 密码", user.name),
                RowActionKind::LinuxUserAskPassword(user.name.clone()),
            ));
            actions.push((
                format!("linux-{index}-delete"),
                format!("删除用户 {}", user.name),
                RowActionKind::LinuxUserAskDelete(user.name.clone()),
            ));
        }
        if self.pending_user_delete.is_some() {
            actions.push((
                "linux-delete-confirm".to_owned(),
                "确认删除用户".to_owned(),
                RowActionKind::LinuxUserConfirmDelete,
            ));
            actions.push((
                "linux-delete-cancel".to_owned(),
                "取消删除用户".to_owned(),
                RowActionKind::LinuxUserCancelDelete,
            ));
        }
        if self.pending_password_user.is_some() {
            actions.push((
                "linux-password-confirm".to_owned(),
                "确认设置密码".to_owned(),
                RowActionKind::LinuxUserConfirmPassword,
            ));
            actions.push((
                "linux-password-cancel".to_owned(),
                "取消设置密码".to_owned(),
                RowActionKind::LinuxUserCancelPassword,
            ));
        }
        platform::set_row_actions(
            actions
                .into_iter()
                .map(|(key, label, kind)| (key, label, PlatformEvent::RowAction(kind)))
                .collect(),
        );

        let mut share_rows = div().w_full().flex().flex_col().gap_2();
        // 空状态与创建表单互斥：表单展开时不显示空状态。
        if self.shares.is_empty() && !self.shares_loading && !self.share_form_open {
            // 空状态：图标 + 标题 + 说明 + 主按钮（不是「暂无数据」一句话）。
            let action = admin.then(|| {
                primary_button(
                    "shares-create-ask".to_owned(),
                    "新建共享".to_owned(),
                    RowActionKind::SharesAskCreate,
                )
                .into_any_element()
            });
            share_rows = share_rows.child(neon::empty_state(
                icons::nav_icon(Icon::Shares, theme::v3().t3, 1.4).into_any_element(),
                "还没有共享目录",
                "共享会把 NAS 上的一个目录通过 SMB 暴露给局域网。创建一个共享并指定访问组后，Windows / macOS 即可在「网络」中看到它。",
                action,
            ));
        }
        for (index, share) in self.shares.iter().enumerate() {
            let p = theme::v3();
            let mut row = div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .p(px(theme::V3_SPACE_4))
                .border_1()
                .border_color(rgb(p.hair))
                .rounded(px(theme::V3_RADIUS_LG))
                .bg(rgb(p.surface))
                // 悬停底色：白色 4%（sunken 在深色下太暗，看不出悬停）。
                .hover(|mut style| {
                    style.background = Some(neon::row_hover_bg().into());
                    style
                })
                .child(
                    div()
                        .min_w(px(180.))
                        .flex_1()
                        .text_size(px(13.))
                        .child(format!("{} · {}", share.name, share.path)),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(shell::muted()))
                        .child(if share.read_only { "只读" } else { "读写" }),
                )
                .child(div().text_sm().text_color(rgb(shell::muted())).child(
                    if share.valid_users.is_empty() {
                        "所有 SMB 用户".to_owned()
                    } else {
                        format!("用户 {}", share.valid_users.join(", "))
                    },
                ));
            if admin {
                row = row
                    .child(row_button(
                        format!("shares-{index}-edit"),
                        "编辑".to_owned(),
                        RowActionKind::SharesAskEdit(share.name.clone()),
                    ))
                    .child(row_button(
                        format!("shares-{index}-acl"),
                        "权限".to_owned(),
                        RowActionKind::SharesAskAcl(share.name.clone()),
                    ))
                    .child(row_button(
                        format!("shares-{index}-delete"),
                        "删除".to_owned(),
                        RowActionKind::SharesAskDelete(share.name.clone()),
                    ));
            }
            share_rows = share_rows.child(motion::row_scan_in(
                format!("share-{}", share.name),
                index,
                row,
            ));
        }

        let mut user_rows = div().w_full().flex().flex_col().gap_2();
        if self.linux_users.is_empty() && !self.shares_loading {
            user_rows = user_rows.child(div().text_sm().text_color(rgb(shell::muted())).child(
                shell::empty_state("暂无 Linux 普通用户", "创建受管账号后可用于 SMB 登录。"),
            ));
        }
        for (index, user) in self.linux_users.iter().enumerate() {
            let locked = user.locked == Some(true);
            let mut row = div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .p(px(16.))
                .border_1()
                .border_color(rgb(shell::border()))
                .rounded(px(12.))
                .bg(rgb(shell::panel()))
                .child(
                    div()
                        .min_w(px(160.))
                        .flex_1()
                        .text_size(px(13.))
                        .child(format!("{} · UID {}", user.name, user.uid)),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(shell::muted()))
                        .child(if locked { "已锁定" } else { "未锁定" }),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(shell::muted()))
                        .child(if user.samba {
                            "SMB 账号"
                        } else {
                            "无 SMB 账号"
                        }),
                );
            if admin {
                row = row
                    .child(row_button(
                        format!("linux-{index}-lock"),
                        (if locked { "解锁" } else { "锁定" }).to_owned(),
                        RowActionKind::LinuxUserToggleLock {
                            name: user.name.clone(),
                            locked: !locked,
                        },
                    ))
                    .child(row_button(
                        format!("linux-{index}-password"),
                        "设置 SMB 密码".to_owned(),
                        RowActionKind::LinuxUserAskPassword(user.name.clone()),
                    ))
                    .child(row_button(
                        format!("linux-{index}-delete"),
                        "删除".to_owned(),
                        RowActionKind::LinuxUserAskDelete(user.name.clone()),
                    ));
            }
            user_rows = user_rows.child(row);
        }

        // 创建表单：默认收起，点「新建共享」才展开（与空状态互斥）。
        let mut share_form = div().w_full().flex().flex_col().gap_2();
        if admin && self.share_form_open {
            let p = theme::v3();
            share_form = share_form.child(
                neon::panel()
                    .flex()
                    .flex_col()
                    .gap(px(theme::V3_SPACE_4))
                    .p(px(theme::V3_SPACE_5))
                    .child(
                        div().flex().items_center().gap_2().child(
                            div()
                                .text_size(px(theme::V3_FS_17))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(rgb(p.t1))
                                .child("新建共享"),
                        ),
                    )
                    // 字段：限宽 520，避免光标走太远。
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .max_w(px(520.))
                            .child(
                                div()
                                    .text_size(px(theme::V3_FS_12))
                                    .text_color(rgb(p.t2))
                                    .child("名称"),
                            )
                            .child(self.share_name_field.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .max_w(px(520.))
                            .child(
                                div()
                                    .text_size(px(theme::V3_FS_12))
                                    .text_color(rgb(p.t2))
                                    .child("路径"),
                            )
                            .child(self.share_path_field.clone())
                            // 约束提示紧贴路径输入框下方（即时可见）。
                            .child(
                                div()
                                    .text_size(px(theme::V3_FS_11))
                                    .text_color(rgb(p.t3))
                                    .child("必须位于 /data/files 或 /data/shares 之下"),
                            ),
                    )
                    // 访问组：从底部独立区块移入表单，与说明文案一致。
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .max_w(px(520.))
                            .child(
                                div()
                                    .text_size(px(theme::V3_FS_12))
                                    .text_color(rgb(p.t2))
                                    .child("访问组（可选，留空表示所有 SMB 用户）"),
                            )
                            .child(self.group_field.clone()),
                    )
                    // 只读开关：做成可点击胶囊，独立成行，不与提交按钮挤一起。
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .text_size(px(theme::V3_FS_12))
                                    .text_color(rgb(p.t2))
                                    .child("访问方式"),
                            )
                            .child(
                                div()
                                    .id("shares-readonly")
                                    .relative()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .px(px(10.))
                                    .py(px(5.))
                                    .rounded(px(999.))
                                    .bg(if self.share_read_only {
                                        rgba(0xfbbf2424)
                                    } else {
                                        rgba(0x34d39924)
                                    })
                                    .border_1()
                                    .border_color(if self.share_read_only {
                                        rgba(theme::NEON_AMBER).opacity(0.45)
                                    } else {
                                        rgba(theme::NEON_GREEN).opacity(0.45)
                                    })
                                    .cursor_pointer()
                                    .text_size(px(theme::V3_FS_12))
                                    .text_color(rgb(if self.share_read_only {
                                        theme::NEON_AMBER
                                    } else {
                                        theme::NEON_GREEN
                                    }))
                                    .child(if self.share_read_only {
                                        "只读"
                                    } else {
                                        "读写"
                                    })
                                    .on_click(|_, _, _| {
                                        let _ = platform::events_sender().try_send(
                                            PlatformEvent::RowAction(
                                                RowActionKind::SharesToggleReadOnly,
                                            ),
                                        );
                                    })
                                    .child(
                                        canvas(
                                            |_, _, _| (),
                                            |bounds, (), _, _| {
                                                platform::position_row_action(
                                                    "shares-readonly",
                                                    bounds,
                                                );
                                            },
                                        )
                                        .absolute()
                                        .inset_0(),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(primary_button(
                                "shares-create-ask".to_owned(),
                                "创建共享".to_owned(),
                                RowActionKind::SharesAskCreate,
                            ))
                            .child(row_button(
                                "shares-create-cancel".to_owned(),
                                "取消".to_owned(),
                                RowActionKind::SharesCancelCreate,
                            )),
                    ),
            );
        }
        if let Some(spec) = &self.pending_share_create {
            share_form = share_form.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().text_sm().child(format!(
                        "确认创建 {} → {}（{}）",
                        spec.name,
                        spec.path,
                        if spec.read_only { "只读" } else { "读写" }
                    )))
                    .child(primary_button(
                        "shares-create-confirm".to_owned(),
                        "确认创建".to_owned(),
                        RowActionKind::SharesConfirmCreate,
                    ))
                    .child(row_button(
                        "shares-create-cancel".to_owned(),
                        "取消".to_owned(),
                        RowActionKind::SharesCancelCreate,
                    )),
            );
        }
        // 删除确认改为居中弹窗（见 render_shares_delete_dialog），此处不再渲染行内确认。

        let mut share_admin = div().w_full().flex().flex_col().gap_2();
        if self.shares_pending {
            share_admin =
                share_admin.child(div().text_sm().text_color(rgb(shell::danger())).child(
                    "上一次共享变更结果未确认：列表是最后一次成功应用的状态，可重试原操作。",
                ));
        }
        if let Some(name) = &self.editing_share {
            share_admin = share_admin
                .child(div().text_size(px(13.)).child(format!("编辑共享 {name}")))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(self.share_name_field.clone())
                        .child(self.share_path_field.clone())
                        .child(row_button(
                            "shares-readonly".to_owned(),
                            format!("只读：{}", if self.share_read_only { "是" } else { "否" }),
                            RowActionKind::SharesToggleReadOnly,
                        ))
                        .child(row_button(
                            "shares-edit-save".to_owned(),
                            "保存修改".to_owned(),
                            RowActionKind::SharesConfirmEdit,
                        ))
                        .child(row_button(
                            "shares-edit-cancel".to_owned(),
                            "取消编辑".to_owned(),
                            RowActionKind::SharesCancelEdit,
                        )),
                );
        }
        if let Some(name) = &self.acl_share {
            share_admin = share_admin
                .child(
                    div()
                        .text_size(px(13.))
                        .child(format!("共享根目录 ACL · {name}")),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(shell::muted()))
                        .child("非递归，仅共享根目录；共享根必须由 root 拥有且其他用户不可写。"),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(row_button(
                            "shares-acl-kind".to_owned(),
                            if self.acl_kind_group {
                                "主体：组".to_owned()
                            } else {
                                "主体：用户".to_owned()
                            },
                            RowActionKind::SharesAclToggleKind,
                        ))
                        .child(self.acl_principal_field.clone())
                        .child(self.acl_permissions_field.clone())
                        .child(row_button(
                            "shares-acl-apply".to_owned(),
                            "设置权限".to_owned(),
                            RowActionKind::SharesAclApply,
                        ))
                        .child(row_button(
                            "shares-acl-remove".to_owned(),
                            "移除条目".to_owned(),
                            RowActionKind::SharesAclRemove,
                        )),
                )
                .child(
                    div()
                        .w_full()
                        .p(px(12.))
                        .bg(rgb(shell::panel()))
                        .border_1()
                        .border_color(rgb(shell::border()))
                        .rounded_md()
                        .text_size(px(12.))
                        .child(
                            self.acl_entries
                                .clone()
                                .unwrap_or_else(|| "正在读取 ACL…".to_owned()),
                        ),
                );
        }

        let mut group_section = div().w_full().flex().flex_col().gap_2();
        if admin {
            group_section = group_section.child(shell::section_title("共享组")).child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(self.group_field.clone())
                    .child(row_button(
                        "shares-group-create".to_owned(),
                        "创建共享组".to_owned(),
                        RowActionKind::GroupCreate,
                    )),
            );
            for (index, group) in self.groups.iter().enumerate() {
                let row = div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .p(px(10.))
                    .border_1()
                    .border_color(rgb(shell::border()))
                    .rounded(px(12.))
                    .bg(rgb(shell::panel()))
                    .child(
                        div()
                            .min_w(px(160.))
                            .flex_1()
                            .text_size(px(13.))
                            .child(format!(
                                "{} · GID {} · {} 名成员",
                                group.name,
                                group.gid,
                                group.members.len()
                            )),
                    )
                    .child(row_button(
                        format!("shares-group-{index}-delete"),
                        "删除组".to_owned(),
                        RowActionKind::GroupAskDelete(group.name.clone()),
                    ));
                group_section = group_section.child(row);
            }
            if let Some(name) = &self.pending_group_delete {
                group_section = group_section.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(div().text_sm().child(format!("确认删除共享组 {name}？")))
                        .child(row_button(
                            "shares-group-confirm".to_owned(),
                            "确认删除组".to_owned(),
                            RowActionKind::GroupConfirmDelete,
                        ))
                        .child(row_button(
                            "shares-group-cancel".to_owned(),
                            "取消".to_owned(),
                            RowActionKind::GroupCancelDelete,
                        )),
                );
            }
        }

        let mut user_form = div().w_full().flex().flex_col().gap_2();
        if admin {
            user_form = user_form
                .child(div().text_size(px(13.)).child("新建 Linux 用户"))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(self.linux_user_field.clone())
                        .child(primary_button(
                            "linux-user-create".to_owned(),
                            "创建用户".to_owned(),
                            RowActionKind::LinuxUserCreate,
                        )),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(shell::muted()))
                        .child("用户使用 nologin shell、无家目录；删除用户不会删除家目录。"),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(self.smb_password_field.clone())
                        .child(row_button(
                            "linux-password-confirm".to_owned(),
                            "确认设置密码".to_owned(),
                            RowActionKind::LinuxUserConfirmPassword,
                        )),
                );
        }
        if let Some(name) = &self.pending_user_delete {
            user_form = user_form.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .child(format!("确认删除 Linux 用户 {name}？不会删除家目录。")),
                    )
                    .child(row_button(
                        "linux-delete-confirm".to_owned(),
                        "确认删除用户".to_owned(),
                        RowActionKind::LinuxUserConfirmDelete,
                    ))
                    .child(row_button(
                        "linux-delete-cancel".to_owned(),
                        "取消".to_owned(),
                        RowActionKind::LinuxUserCancelDelete,
                    )),
            );
        }
        if let Some(name) = &self.pending_password_user {
            user_form = user_form.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().text_sm().child(format!(
                        "正在为 {name} 设置 SMB 密码；确认后密码只发送一次。"
                    )))
                    .child(row_button(
                        "linux-password-confirm".to_owned(),
                        "确认设置密码".to_owned(),
                        RowActionKind::LinuxUserConfirmPassword,
                    ))
                    .child(row_button(
                        "linux-password-cancel".to_owned(),
                        "取消".to_owned(),
                        RowActionKind::LinuxUserCancelPassword,
                    )),
            );
        }

        let p = theme::v3();
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(20.))
            .child(
                div()
                    .text_size(px(theme::V3_FS_13))
                    .text_color(rgb(p.t2))
                    .child(SHARES_DESCRIPTION),
            )
            // 状态提示只保留这一处（中文、带信息量）：
            // 「● Samba 运行中 · 已加载 N 个共享」
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(neon::status_pill(
                        match &self.samba_status {
                            Some(status) if status.installed && status.active_state == "active" => {
                                format!("Samba 运行中 · 已加载 {} 个共享", self.shares.len())
                            }
                            Some(status) if status.installed => {
                                format!("Samba {} · 共享无法访问", status.active_state)
                            }
                            Some(_) => "Samba 未安装".to_owned(),
                            None => "Samba 状态未知".to_owned(),
                        },
                        match &self.samba_status {
                            Some(status) if status.installed && status.active_state == "active" => {
                                neon::Tone::Green
                            }
                            Some(_) => neon::Tone::Amber,
                            None => neon::Tone::Muted,
                        },
                    )),
            )
            // Samba 未运行时的警告条：共享配置存在但客户端无法访问。
            .when(
                self.samba_status
                    .as_ref()
                    .is_some_and(|s| !s.installed || s.active_state != "active"),
                |page| {
                    page.child(neon::warning_bar(
                        "Samba 服务未运行，共享无法访问。",
                        Some(
                            row_button(
                                "shares-reload".to_owned(),
                                "重新检查".to_owned(),
                                RowActionKind::SharesReload,
                            )
                            .into_any_element(),
                        ),
                    ))
                },
            )
            .children(
                self.shares_note
                    .iter()
                    .map(|note| div().text_sm().child(note.clone())),
            )
            .children(self.shares_error.iter().map(|error| {
                div()
                    .text_sm()
                    .text_color(rgb(shell::danger()))
                    .child(error.clone())
            }))
            .when(self.shares_loading, |page| {
                page.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(motion::skeleton(420., 14.))
                        .child(motion::skeleton(260., 14.)),
                )
            })
            .child(shell::section_title("Samba 共享"))
            .child(share_rows)
            .child(share_form)
            .child(share_admin)
            // 共享组管理（创建/删除组）——与表单里的「访问组」字段是两件事：
            // 表单字段用于给共享授权，这里管理组本身。
            .child(group_section)
            .child(shell::section_title("Linux 用户与 SMB 密码"))
            .child(user_rows)
            .child(user_form)
            // 删除共享的二次确认弹窗（危险操作，居中 scrim + 面板）。
            .children(
                self.pending_share_delete
                    .as_ref()
                    .map(|name| self.render_shares_delete_dialog(name)),
            )
    }

    /// 删除共享的二次确认弹窗：说明后果 + 取消 / 删除（danger 红）。
    fn render_shares_delete_dialog(&self, name: &str) -> gpui::AnyElement {
        let p = theme::v3();
        let body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_size(px(theme::V3_FS_17))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(p.t1))
                    .child(format!("删除共享 {name}？")),
            )
            .child(
                div()
                    .text_size(px(theme::V3_FS_13))
                    .text_color(rgb(p.t2))
                    .child(
                        "共享配置会被移除，但该共享目录及其中的文件会保留。此操作会写入审计日志。"
                            .to_owned(),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap_2()
                    .child(row_button(
                        "shares-delete-cancel".to_owned(),
                        "取消".to_owned(),
                        RowActionKind::SharesCancelDelete,
                    ))
                    .child(danger_button(
                        "shares-delete-confirm".to_owned(),
                        "删除共享".to_owned(),
                        RowActionKind::SharesConfirmDelete,
                    )),
            );
        neon::dialog_scrim("shares-delete", 440., body)
    }

    fn refresh_network(&mut self, cx: &mut Context<Self>) {
        if self.network_loading || !matches!(self.auth, AuthState::SignedIn(_)) {
            return;
        }
        self.network_loading = true;
        self.network_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = network_api::overview().await;
            let _ = this.update(cx, |view, cx| {
                view.network_loading = false;
                match result {
                    Ok(overview) => view.network = Some(overview),
                    Err(error) => {
                        let message = format!("无法读取网络信息。{error}");
                        platform::announce(&message);
                        view.network_error = Some(message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_network_live(&self, _cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::v3();
        let mut page_actions = vec![(
            "network-reload".to_owned(),
            "刷新网络".to_owned(),
            PlatformEvent::RowAction(RowActionKind::NetworkReload),
        )];
        if self.is_admin() {
            page_actions.push((
                "network-candidate-dhcp".to_owned(),
                format!("DHCP：{}", if self.candidate_dhcp { "开" } else { "关" }),
                PlatformEvent::RowAction(RowActionKind::NetworkCandidateToggleDhcp),
            ));
            page_actions.push((
                "network-candidate-preview".to_owned(),
                "预览候选".to_owned(),
                PlatformEvent::RowAction(RowActionKind::NetworkCandidatePreview),
            ));
            if let Some(preview) = &self.candidate_preview
                && preview.blocked_reason.is_none()
            {
                page_actions.push((
                    "network-candidate-apply".to_owned(),
                    format!("确认应用 {}", preview.name),
                    PlatformEvent::RowAction(RowActionKind::NetworkCandidateApply),
                ));
            }
            if self.network_pending.is_some() {
                for (key, label, action) in [
                    (
                        "network-candidate-confirm",
                        "确认连接正常",
                        RowActionKind::NetworkCandidateConfirm,
                    ),
                    (
                        "network-candidate-rollback",
                        "立即回滚",
                        RowActionKind::NetworkCandidateRollback,
                    ),
                    (
                        "network-transaction-refresh",
                        "刷新事务状态",
                        RowActionKind::NetworkTransactionRefresh,
                    ),
                ] {
                    page_actions.push((
                        key.to_owned(),
                        label.to_owned(),
                        PlatformEvent::RowAction(action),
                    ));
                }
            }
        }
        platform::set_row_actions(page_actions);

        let mut interfaces = div().w_full().flex().flex_col().gap_2();
        if let Some(overview) = &self.network {
            if overview.interfaces.is_empty() {
                interfaces =
                    interfaces.child(div().text_sm().text_color(rgb(shell::muted())).child(
                        shell::empty_state(
                            "未读取到网卡",
                            "检查 /sys/class/net 是否可读，或稍后刷新。",
                        ),
                    ));
            }
            for (index, interface) in overview.interfaces.iter().enumerate() {
                let addresses: Vec<String> = overview
                    .addresses
                    .iter()
                    .filter(|address| address.interface == interface.name)
                    .map(|address| format!("{}/{}", address.address, address.prefix_len))
                    .collect();
                let state = interface
                    .operstate
                    .clone()
                    .unwrap_or_else(|| "未知".to_owned());
                let is_up =
                    state == "up" || (state == "unknown" && interface.carrier == Some(true));
                let tone = if is_up {
                    neon::Tone::Green
                } else if state == "down" || state == "lowerlayerdown" || state == "notpresent" {
                    // 低饱和红：DOWN 不应比 UP 的绿色更抢眼。
                    neon::Tone::Down
                } else {
                    neon::Tone::Muted
                };
                let io = self
                    .metrics
                    .as_ref()
                    .and_then(|m| m.network.as_ref())
                    .and_then(|nets| nets.iter().find(|n| n.name == interface.name));
                let card = neon::panel()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p(px(theme::V3_SPACE_5))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_3()
                            .child(neon::status_dot(tone, is_up))
                            .child(
                                div()
                                    .text_size(px(theme::V3_FS_17))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(p.t1))
                                    .child(interface.name.clone()),
                            )
                            .when(interface.name == "lo", |row| {
                                row.child(neon::pill("环回", neon::Tone::Muted))
                            })
                            .child(neon::pill(
                                if is_up {
                                    "UP".to_owned()
                                } else if state == "down" {
                                    "DOWN".to_owned()
                                } else {
                                    state.to_uppercase()
                                },
                                tone,
                            ))
                            .when_some(interface.speed_mbps, |row, mbps| {
                                row.child(neon::mono(
                                    if mbps >= 1000 {
                                        format!("{:.1} Gbps", mbps as f64 / 1000.0)
                                    } else {
                                        format!("{mbps} Mbps")
                                    },
                                    theme::V3_FS_13,
                                    p.t2,
                                ))
                            })
                            .when(interface.carrier == Some(false), |row| {
                                row.child(neon::pill("无载波", neon::Tone::Down))
                            }),
                    )
                    // 地址：IPv4 全部显示；IPv6 只显示前 1 条，其余折叠为「+N 更多」。
                    .when(!addresses.is_empty(), |card| {
                        let (v4, v6): (Vec<&String>, Vec<&String>) =
                            addresses.iter().partition(|addr| !addr.contains(':'));
                        let mut addr_row = div().w_full().flex().flex_wrap().items_center().gap_2();
                        for (i, addr) in v4.iter().enumerate() {
                            addr_row = addr_row.child(neon::mono(
                                (*addr).clone(),
                                if i == 0 {
                                    theme::V3_FS_14
                                } else {
                                    theme::V3_FS_12
                                },
                                if i == 0 { p.t1 } else { p.t2 },
                            ));
                        }
                        if let Some(first) = v6.first() {
                            addr_row =
                                addr_row.child(neon::mono((*first).clone(), theme::V3_FS_12, p.t3));
                            if v6.len() > 1 {
                                addr_row = addr_row.child(neon::pill(
                                    format!("+{} 更多", v6.len() - 1),
                                    neon::Tone::Muted,
                                ));
                            }
                        }
                        card.child(addr_row)
                    })
                    .when_some(io, |card, io| {
                        card.child(
                            div()
                                .w_full()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_3()
                                .child(neon::mono(
                                    format!("↓ {}", neon::format_rate(io.receive_bytes_per_second)),
                                    theme::V3_FS_13,
                                    p.t2,
                                ))
                                .child(neon::mono(
                                    format!(
                                        "↑ {}",
                                        neon::format_rate(io.transmit_bytes_per_second)
                                    ),
                                    theme::V3_FS_13,
                                    p.t2,
                                )),
                        )
                    })
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .text_size(px(theme::V3_FS_11))
                            .text_color(rgb(p.ident))
                            .child(format!(
                                "MAC {}",
                                interface.mac.clone().unwrap_or_else(|| "未知".to_owned())
                            ))
                            .child("·")
                            .child(format!(
                                "MTU {}",
                                interface
                                    .mtu
                                    .map(|v| v.to_string())
                                    .unwrap_or_else(|| "未知".to_owned())
                            ))
                            .when(interface.duplex.is_some(), |row| {
                                row.child("·").child(format!(
                                    "双工 {}",
                                    interface.duplex.clone().unwrap_or_default()
                                ))
                            }),
                    );
                interfaces = interfaces.child(motion::card_in(
                    format!("network-{}", interface.name),
                    index,
                    card.hover(|mut style| {
                        style.box_shadow = Some(neon::panel_hover_shadow());
                        style
                    }),
                ));
            }
        }

        let mut routes = neon::panel()
            .flex()
            .flex_col()
            .gap_2()
            .p(px(theme::V3_SPACE_5))
            .child(
                div()
                    .text_size(px(theme::V3_FS_17))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(p.t1))
                    .child("路由表"),
            );
        if let Some(overview) = &self.network {
            if overview.routes.is_empty() {
                routes = routes.child(
                    div()
                        .text_sm()
                        .text_color(rgb(shell::muted()))
                        .child("未读取到路由。"),
                );
            }
            for route in &overview.routes {
                routes = routes.child(
                    div()
                        .w_full()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .py(px(theme::V3_SPACE_2))
                        .border_b_1()
                        .border_color(rgb(p.hair))
                        .child(neon::mono(
                            format!("{} {}", route.family, route.destination),
                            theme::V3_FS_12,
                            p.t1,
                        ))
                        .when(route.default, |row| {
                            row.child(neon::pill("默认", neon::Tone::Green))
                        })
                        .child(
                            div()
                                .text_size(px(theme::V3_FS_11))
                                .text_color(rgb(p.ident))
                                .child(format!(
                                    "via {} · {}",
                                    route.gateway.clone().unwrap_or_else(|| "-".to_owned()),
                                    route.device.clone().unwrap_or_else(|| "-".to_owned())
                                )),
                        ),
                );
            }
        }

        let dns = self.network.as_ref().map(|overview| {
            div()
                .flex_1()
                .min_w(px(260.))
                .flex()
                .flex_col()
                .gap_2()
                .p(px(theme::V3_SPACE_5))
                .rounded(px(theme::V3_RADIUS_XL))
                .border_1()
                .border_color(rgb(p.hair))
                .bg(rgb(p.surface))
                .child(
                    div()
                        .text_size(px(theme::V3_FS_17))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(rgb(p.t1))
                        .child("DNS"),
                )
                .child(div().flex().flex_col().gap_1().children(
                    if overview.dns.nameservers.is_empty() {
                        vec![neon::mono("未配置".to_owned(), theme::V3_FS_13, p.t3)]
                    } else {
                        overview
                            .dns
                            .nameservers
                            .iter()
                            .map(|ns| neon::mono(ns.clone(), theme::V3_FS_13, p.t1))
                            .collect()
                    },
                ))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .text_size(px(theme::V3_FS_11))
                        .text_color(rgb(p.ident))
                        .child(format!(
                            "解析方式 {}",
                            // 来源路径能直接反映是 systemd-resolved 还是 resolv.conf。
                            if overview.dns.source.contains("systemd") {
                                "systemd-resolved".to_owned()
                            } else if overview.dns.source.contains("resolv.conf") {
                                "resolv.conf".to_owned()
                            } else {
                                overview.dns.source.clone()
                            }
                        ))
                        .child(format!(
                            "搜索域 {}",
                            if overview.dns.search.is_empty() {
                                "未配置".to_owned()
                            } else {
                                overview.dns.search.join(", ")
                            }
                        ))
                        .child(format!("来源 {}", overview.dns.source)),
                )
        });

        // 防火墙面板：nftables 规则数或「未启用」，不显示错误堆栈。
        let firewall_panel = {
            let (label, tone, detail) = match (&self.firewall, &self.firewall_error) {
                (Some(fw), _) if fw.rule_count > 0 => (
                    format!("{} 条规则", fw.rule_count),
                    neon::Tone::Green,
                    if fw.truncated {
                        "规则集超过解析上限，结果已裁剪".to_owned()
                    } else {
                        format!("{} 张表", fw.tables.len())
                    },
                ),
                (Some(_), _) => (
                    "未启用".to_owned(),
                    neon::Tone::Muted,
                    "当前主机没有 nftables 规则".to_owned(),
                ),
                (None, Some(_)) => (
                    "读取失败".to_owned(),
                    neon::Tone::Amber,
                    "无法读取 nftables 状态，可稍后刷新".to_owned(),
                ),
                (None, None) => (
                    "读取中".to_owned(),
                    neon::Tone::Muted,
                    "正在读取 nftables 状态".to_owned(),
                ),
            };
            neon::panel()
                .w_full()
                .flex()
                .flex_col()
                .gap_2()
                .p(px(theme::V3_SPACE_5))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(theme::V3_FS_17))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(rgb(p.t1))
                                .child("防火墙"),
                        )
                        .child(div().flex_1())
                        .child(neon::tone_label(label, tone)),
                )
                .child(
                    div()
                        .text_size(px(theme::V3_FS_12))
                        .text_color(rgb(p.t2))
                        .child(detail),
                )
        };

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(shell::muted()))
                    .child(NETWORK_DESCRIPTION),
            )
            .child(div().flex().flex_wrap().gap_2().child(row_button(
                "network-reload".to_owned(),
                "刷新".to_owned(),
                RowActionKind::NetworkReload,
            )))
            .children(self.network_error.iter().map(|error| {
                div()
                    .text_sm()
                    .text_color(rgb(shell::danger()))
                    .child(error.clone())
            }))
            .when(self.network_loading, |page| {
                page.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(motion::skeleton(420., 14.))
                        .child(motion::skeleton(260., 14.)),
                )
            })
            .child(
                div()
                    .text_size(px(theme::V3_FS_17))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(p.t1))
                    .mt(px(theme::V3_SPACE_2))
                    .child("接口"),
            )
            .child(interfaces)
            // 路由表与 DNS 并排两栏（窄屏自动换行）。
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    // items_start：两栏各自高度独立，DNS 不被路由表拉高。
                    .items_start()
                    .gap_3()
                    .child(routes.flex_1().min_w(px(320.)))
                    .children(dns),
            )
            .child(firewall_panel)
            .child(shell::section_title("连接计数"))
            .child(match &self.network {
                Some(overview) => div()
                    .text_sm()
                    .text_color(rgb(shell::muted()))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child("TCP 监听")
                            .child(motion::animated_number(
                                "tcp_listen",
                                u64::from(overview.connections.tcp_listen),
                            ))
                            .child("· 已建立")
                            .child(motion::animated_number(
                                "tcp_established",
                                u64::from(overview.connections.tcp_established),
                            ))
                            .child("· 总连接")
                            .child(motion::animated_number(
                                "tcp_total",
                                u64::from(overview.connections.tcp_total),
                            ))
                            .child("/ UDP 绑定")
                            .child(motion::animated_number(
                                "udp_bound",
                                u64::from(overview.connections.udp_bound),
                            ))
                            .child("· 总条目")
                            .child(motion::animated_number(
                                "udp_total",
                                u64::from(overview.connections.udp_total),
                            )),
                    )
                    .into_any_element(),
                None => div()
                    .text_sm()
                    .text_color(rgb(shell::muted()))
                    .child("尚未读取连接计数。")
                    .into_any_element(),
            })
            .child(shell::section_title("networkd 配置"))
            .child(self.render_networkd_section())
            .child(shell::section_title("网络服务"))
            .child(self.render_network_services_section())
            .children(
                self.is_admin()
                    .then(|| self.render_network_candidate_section()),
            )
    }

    fn refresh_network_page(&mut self, cx: &mut Context<Self>) {
        self.refresh_network(cx);
        self.refresh_networkd(cx);
        self.refresh_firewall(cx);
        self.refresh_network_services(cx);
    }

    fn refresh_networkd(&mut self, cx: &mut Context<Self>) {
        if self.networkd_loading || !matches!(self.auth, AuthState::SignedIn(_)) || !self.is_admin()
        {
            return;
        }
        self.networkd_loading = true;
        self.networkd_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = network_api::networkd().await;
            let _ = this.update(cx, |view, cx| {
                view.networkd_loading = false;
                match result {
                    Ok(body) => view.networkd = Some(body),
                    Err(error) => {
                        let message = format!("无法读取 networkd 配置。{error}");
                        platform::announce(&message);
                        view.networkd_error = Some(message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_firewall(&mut self, cx: &mut Context<Self>) {
        if self.firewall_loading || !matches!(self.auth, AuthState::SignedIn(_)) || !self.is_admin()
        {
            return;
        }
        self.firewall_loading = true;
        self.firewall_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = network_api::firewall().await;
            let _ = this.update(cx, |view, cx| {
                view.firewall_loading = false;
                match result {
                    Ok(body) => view.firewall = Some(body),
                    Err(error) => {
                        let message = format!("无法读取防火墙规则。{error}");
                        platform::announce(&message);
                        view.firewall_error = Some(message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_network_services(&mut self, cx: &mut Context<Self>) {
        if self.network_services_loading || !matches!(self.auth, AuthState::SignedIn(_)) {
            return;
        }
        self.network_services_loading = true;
        self.network_services_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = network_api::services().await;
            let _ = this.update(cx, |view, cx| {
                view.network_services_loading = false;
                match result {
                    Ok(body) => view.network_services = Some(body),
                    Err(error) => {
                        let message = format!("无法读取网络服务状态。{error}");
                        view.network_services_error = Some(message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn candidate_spec(&self, cx: &Context<Self>) -> NetworkCandidateSpec {
        let text = |field: &Entity<TextField>| field.read(cx).text().trim().to_owned();
        let name = text(&self.candidate_name_field);
        let match_names = split_network_list(&text(&self.candidate_match_field));
        let addresses = split_network_list(&text(&self.candidate_address_field));
        let dns = split_network_list(&text(&self.candidate_dns_field));
        let gateway = text(&self.candidate_gateway_field);
        NetworkCandidateSpec {
            name,
            match_names,
            dhcp: self.candidate_dhcp,
            addresses,
            gateway: (!gateway.is_empty()).then_some(gateway),
            dns,
        }
    }

    fn network_candidate_preview(&mut self, cx: &mut Context<Self>) {
        if self.candidate_loading || !self.is_admin() {
            return;
        }
        let spec = self.candidate_spec(cx);
        self.candidate_loading = true;
        self.candidate_error = None;
        self.candidate_note = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = network_api::preview(&spec).await;
            let _ = this.update(cx, |view, cx| {
                view.candidate_loading = false;
                match result {
                    Ok(preview) => {
                        if let Some(reason) = &preview.blocked_reason {
                            let message = format!("安全策略拒绝：{reason}");
                            platform::announce(&message);
                            view.candidate_error = Some(message);
                        } else {
                            platform::announce("候选预览已生成，请核对后确认应用。");
                        }
                        view.candidate_preview = Some(preview);
                    }
                    Err(error) => {
                        let message = format!("候选预览失败。{error}");
                        platform::announce(&message);
                        view.candidate_preview = None;
                        view.candidate_error = Some(message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn network_candidate_apply(&mut self, cx: &mut Context<Self>) {
        if self.candidate_loading {
            return;
        }
        let Some(preview) = self.candidate_preview.clone() else {
            return;
        };
        if preview.blocked_reason.is_some() {
            return;
        }
        self.candidate_loading = true;
        self.candidate_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = network_api::apply(&preview.name, &preview.content).await;
            let _ = this.update(cx, |view, cx| {
                view.candidate_loading = false;
                match result {
                    Ok(applied) => {
                        let message = format!(
                            "候选 {} 已应用（事务 {}），请在倒计时结束前确认连接正常。",
                            applied.name, applied.transaction_id
                        );
                        view.candidate_note = Some(message.clone());
                        view.notify(NoticeLevel::Success, message, cx);
                        view.network_pending = Some(applied);
                        view.refresh_network_page(cx);
                    }
                    Err(error) => {
                        let message = format!("应用候选失败。{error}");
                        view.candidate_error = Some(message.clone());
                        view.notify(NoticeLevel::Error, message, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn network_transaction_confirm(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.network_pending.clone() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = network_api::confirm(&pending.transaction_id).await;
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(body) => {
                        platform::announce(&body.note);
                        view.candidate_note = Some(body.note);
                        view.network_pending = None;
                    }
                    Err(error) => {
                        view.candidate_error =
                            Some(format!("确认失败：{error}。若已超时，旧配置应已自动恢复。"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn network_transaction_rollback(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.network_pending.clone() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = network_api::rollback(&pending.transaction_id).await;
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(body) => {
                        platform::announce(&body.note);
                        view.candidate_note = Some(body.note);
                        view.network_pending = None;
                        view.refresh_network_page(cx);
                    }
                    Err(error) => {
                        view.candidate_error = Some(format!("回滚失败：{error}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn network_transaction_refresh(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.network_pending.clone() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = network_api::transaction(&pending.transaction_id).await;
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(status) => {
                        let phase = match status.phase {
                            nas_protocol::NetworkTransactionPhase::Pending => "等待确认",
                            nas_protocol::NetworkTransactionPhase::Confirmed => "已确认",
                            nas_protocol::NetworkTransactionPhase::RolledBack => "已回滚",
                            nas_protocol::NetworkTransactionPhase::Failed => "失败，需要人工检查",
                            nas_protocol::NetworkTransactionPhase::Unknown => "未知",
                        };
                        view.candidate_note = Some(format!(
                            "事务 {} 当前状态：{}。{}",
                            status.transaction_id,
                            phase,
                            status.detail.unwrap_or_default()
                        ));
                        if !matches!(status.phase, nas_protocol::NetworkTransactionPhase::Pending) {
                            view.network_pending = None;
                            view.refresh_network_page(cx);
                        }
                    }
                    Err(error) => view.candidate_error = Some(format!("读取事务状态失败：{error}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_networkd_section(&self) -> impl IntoElement {
        let mut rows = div().w_full().flex().flex_col().gap_2();
        if let Some(body) = &self.networkd {
            if body.files.is_empty() {
                rows = rows.child(div().text_sm().text_color(rgb(shell::muted())).child(
                    shell::empty_state(
                        "配置目录中没有网络配置文件",
                        "可在 /etc/systemd/network 添加 .network 文件后刷新。",
                    ),
                ));
            }
            for file in &body.files {
                let sha: String = file.sha256.chars().take(12).collect();
                rows = rows.child(
                    div()
                        .w_full()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .p(px(16.))
                        .border_1()
                        .border_color(rgb(shell::border()))
                        .rounded(px(12.))
                        .bg(rgb(shell::panel()))
                        .child(
                            div()
                                .min_w(px(200.))
                                .flex_1()
                                .text_size(px(13.))
                                .child(format!("{} · {}", file.name, file.source)),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(rgb(shell::muted()))
                                .child(format!(
                                    "{} · {} 字节 · sha256 {}",
                                    file.kind, file.size_bytes, sha
                                )),
                        )
                        .child(div().text_sm().text_color(rgb(shell::muted())).child(
                            if file.sections.is_empty() {
                                "无段落信息".to_owned()
                            } else {
                                file.sections.join(" · ")
                            },
                        ))
                        .when(!file.applyable, |row| {
                            row.child(
                                div()
                                    .text_sm()
                                    .text_color(rgb(shell::danger()))
                                    .child("不可应用"),
                            )
                        }),
                );
            }
        }
        if let Some(error) = &self.networkd_error {
            rows = rows.child(
                div()
                    .text_sm()
                    .text_color(rgb(shell::danger()))
                    .child(error.clone()),
            );
        }
        if self.networkd_loading {
            rows = rows.child(div().text_sm().child("正在读取 networkd 配置…"));
        }
        rows
    }

    /// 防火墙规则详情（表格级）。当前网络页用摘要面板，此函数保留给后续详情视图。
    #[allow(dead_code)]
    fn render_firewall_section(&self) -> impl IntoElement {
        let mut rows = div().w_full().flex().flex_col().gap_2();
        if let Some(body) = &self.firewall {
            if body.tables.is_empty() {
                rows = rows.child(div().text_sm().text_color(rgb(shell::muted())).child(
                    shell::empty_state("nftables 规则集为空", "当前主机尚未配置 nftables 规则。"),
                ));
            }
            if body.truncated {
                rows = rows.child(
                    div()
                        .text_sm()
                        .text_color(rgb(shell::danger()))
                        .child("规则集超过展示上限，结果已裁剪。"),
                );
            }
            for table in &body.tables {
                let mut card = div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p(px(16.))
                    .border_1()
                    .border_color(rgb(shell::border()))
                    .rounded(px(12.))
                    .bg(rgb(shell::panel()))
                    .child(
                        div()
                            .text_size(px(13.))
                            .child(format!("{} {}", table.family, table.name)),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(shell::muted()))
                            .child(format!(
                                "链 {} · 规则 {} · 集合 {} · 映射 {}",
                                table.chains.len(),
                                table.rule_count,
                                table.set_count,
                                table.map_count
                            )),
                    );
                for chain in table.chains.iter().take(8) {
                    card = card.child(div().text_sm().text_color(rgb(shell::muted())).child(
                        format!(
                            "{}：规则 {}{}{}",
                            chain.name,
                            chain.rule_count,
                            chain
                                .policy
                                .as_ref()
                                .map(|policy| format!(" · 策略 {policy}"))
                                .unwrap_or_default(),
                            chain
                                .hook
                                .as_ref()
                                .map(|hook| format!(" · 钩子 {hook}"))
                                .unwrap_or_default()
                        ),
                    ));
                }
                rows = rows.child(card);
            }
        }
        if let Some(error) = &self.firewall_error {
            rows = rows.child(
                div()
                    .text_sm()
                    .text_color(rgb(shell::danger()))
                    .child(error.clone()),
            );
        }
        if self.firewall_loading {
            rows = rows.child(div().text_sm().child("正在读取防火墙规则…"));
        }
        rows
    }

    fn render_network_services_section(&self) -> impl IntoElement {
        let mut rows = div().w_full().flex().flex_wrap().gap_2();
        if let Some(body) = &self.network_services {
            for service in &body.services {
                rows = rows.child(network_service_card(service));
            }
        }
        if let Some(error) = &self.network_services_error {
            rows = rows.child(
                div()
                    .text_sm()
                    .text_color(rgb(shell::danger()))
                    .child(error.clone()),
            );
        }
        if self.network_services_loading {
            rows = rows.child(div().text_sm().child("正在读取网络服务…"));
        }
        rows
    }

    fn render_network_candidate_section(&self) -> impl IntoElement {
        let mut panel = div()
            .w_full()
            .flex()
            .flex_col()
            .gap_2()
            .p(px(16.))
            .border_1()
            .border_color(rgb(shell::border()))
            .rounded(px(12.))
            .bg(rgb(shell::panel()))
            .child(div().text_sm().text_color(rgb(shell::muted())).child(
                "候选配置只允许 .network 文件；应用后必须在 120 秒内确认，否则系统自动恢复旧配置。\
                         承载管理会话、默认路由或 loopback 的接口会被拒绝。",
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(self.candidate_name_field.clone())
                    .child(self.candidate_match_field.clone())
                    .child(row_button(
                        "network-candidate-dhcp".to_owned(),
                        format!("DHCP：{}", if self.candidate_dhcp { "开" } else { "关" }),
                        RowActionKind::NetworkCandidateToggleDhcp,
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(self.candidate_address_field.clone())
                    .child(self.candidate_gateway_field.clone())
                    .child(self.candidate_dns_field.clone()),
            )
            .child(div().flex().flex_wrap().gap_2().child(primary_button(
                "network-candidate-preview".to_owned(),
                "预览候选".to_owned(),
                RowActionKind::NetworkCandidatePreview,
            )));
        if let Some(note) = &self.candidate_note {
            panel = panel.child(
                div()
                    .text_sm()
                    .text_color(rgb(shell::success()))
                    .child(note.clone()),
            );
        }
        if let Some(error) = &self.candidate_error {
            panel = panel.child(
                div()
                    .text_sm()
                    .text_color(rgb(shell::danger()))
                    .child(error.clone()),
            );
        }
        if self.candidate_loading {
            panel = panel.child(motion::working("正在处理候选配置…"));
        }
        if let Some(preview) = &self.candidate_preview {
            let mut card = div()
                .w_full()
                .flex()
                .flex_col()
                .gap_1()
                .p(px(16.))
                .border_1()
                .border_color(rgb(shell::border()))
                .rounded(px(12.))
                .bg(rgb(shell::panel()))
                .child(
                    div()
                        .text_size(px(13.))
                        .child(format!("预览：{}", preview.name)),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(shell::muted()))
                        .child(format!(
                            "接口 {} · 地址 {} · DHCP {}",
                            preview.match_names.join(", "),
                            if preview.addresses.is_empty() {
                                "无".to_owned()
                            } else {
                                preview.addresses.join(", ")
                            },
                            if preview.dhcp { "开" } else { "关" }
                        )),
                );
            if let Some(reason) = &preview.blocked_reason {
                card = card.child(
                    div()
                        .text_sm()
                        .text_color(rgb(shell::danger()))
                        .child(format!("禁止应用：{reason}")),
                );
            }
            for warning in &preview.warnings {
                card = card.child(
                    div()
                        .text_sm()
                        .text_color(rgb(shell::warning()))
                        .child(warning.clone()),
                );
            }
            card = card.child(code_lines(&preview.content, 24));
            if preview.blocked_reason.is_none() {
                card = card.child(primary_button(
                    "network-candidate-apply".to_owned(),
                    format!("确认应用 {}", preview.name),
                    RowActionKind::NetworkCandidateApply,
                ));
            }
            panel = panel.child(card);
        }
        if let Some(pending) = &self.network_pending {
            let remaining = (pending.rollback_at - platform::unix_now()).max(0);
            panel = panel.child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p(px(16.))
                    .border_1()
                    .border_color(rgb(shell::warning()))
                    .bg(rgb(shell::warning_soft()))
                    .child(div().text_size(px(13.)).child(format!(
                        "事务 {} · {} · 自动回滚剩余约 {} 秒",
                        pending.transaction_id, pending.name, remaining
                    )))
                    .child(
                        div()
                            .text_sm()
                            .child("确认前请用另一个浏览器标签或 SSH 验证网络仍然可用。"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(primary_button(
                                "network-candidate-confirm".to_owned(),
                                "确认连接正常".to_owned(),
                                RowActionKind::NetworkCandidateConfirm,
                            ))
                            .child(danger_button(
                                "network-candidate-rollback".to_owned(),
                                "立即回滚".to_owned(),
                                RowActionKind::NetworkCandidateRollback,
                            ))
                            .child(row_button(
                                "network-transaction-refresh".to_owned(),
                                "刷新事务状态".to_owned(),
                                RowActionKind::NetworkTransactionRefresh,
                            )),
                    ),
            );
        }
        panel
    }

    fn files_selected_entry(&self) -> Option<&FileEntry> {
        let path = self.files_selected.as_deref()?;
        self.files_entries.iter().find(|entry| entry.path == path)
    }

    fn refresh_files(&mut self, page: u32, cx: &mut Context<Self>) {
        if self.files_loading || !matches!(self.auth, AuthState::SignedIn(_)) {
            return;
        }
        self.files_loading = true;
        self.files_error = None;
        self.files_page = page.max(1);
        let path = self.files_path.clone();
        let sort = self.files_sort;
        let order = self.files_order;
        let page = self.files_page;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = files_api::list(&path, sort, order, page, 100).await;
            let _ = this.update(cx, |view, cx| {
                view.files_loading = false;
                match result {
                    Ok(body) => {
                        view.files_entries = body.entries;
                        view.files_total = body.total;
                        view.files_page = body.page;
                        if let Some(selected) = &view.files_selected
                            && !view
                                .files_entries
                                .iter()
                                .any(|entry| &entry.path == selected)
                        {
                            view.files_selected = None;
                            view.files_preview = None;
                        }
                    }
                    Err(error) => {
                        view.files_entries.clear();
                        let message = format!("无法读取目录。{error}");
                        platform::announce(&message);
                        view.files_error = Some(message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_trash(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let result = files_api::trash().await;
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(entries) => view.files_trash = entries,
                    Err(error) => view.files_error = Some(format!("无法读取回收站。{error}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn files_note(&mut self, message: String, cx: &mut Context<Self>) {
        platform::announce(&message);
        self.files_note = Some(message);
        self.files_error = None;
        cx.notify();
    }

    /// 展开/收起某一行的「更多操作」；同一时刻只展开一行。
    fn files_toggle_more(&mut self, path: String, cx: &mut Context<Self>) {
        self.files_more = if self.files_more.as_deref() == Some(path.as_str()) {
            None
        } else {
            Some(path)
        };
        cx.notify();
    }

    /// 面包屑跳转：切到指定路径并刷新。
    fn files_open_path(&mut self, path: String, cx: &mut Context<Self>) {
        self.files_path = path;
        self.files_selected = None;
        self.files_preview = None;
        self.refresh_files(1, cx);
    }

    fn files_mkdir(&mut self, cx: &mut Context<Self>) {
        let name = self.new_dir_field.read(cx).text().trim().to_owned();
        if name.is_empty() {
            self.files_error = Some("请先输入新目录名称。".to_owned());
            cx.notify();
            return;
        }
        let path = files_join(&self.files_path, &name);
        cx.spawn(async move |this, cx| {
            let result = files_api::mkdir(&path).await;
            let _ = this.update(cx, |view, cx| match result {
                Ok(entry) => {
                    view.files_note(format!("已创建目录 {}", entry.path), cx);
                    view.new_dir_field
                        .update(cx, |field, cx| field.set_text(String::new(), cx));
                    let page = view.files_page;
                    view.refresh_files(page, cx);
                }
                Err(error) => {
                    view.files_error = Some(format!("新建目录失败。{error}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn files_pick(&mut self, cx: &mut Context<Self>) {
        if let Err(error) = platform::open_file_picker() {
            self.files_error = Some(error);
            cx.notify();
        }
    }

    fn files_preview_file(&mut self, path: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let result = files_api::preview(&path).await;
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(preview) => {
                        platform::announce(&format!("正在预览 {}", preview.entry.name));
                        view.files_preview = Some(preview);
                    }
                    Err(error) => view.files_error = Some(format!("预览失败。{error}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn files_delete(&mut self, path: String, cx: &mut Context<Self>) {
        // 先播删除动画（淡出 + 收高），动画结束后再刷新列表，
        // 避免行「瞬间消失」造成视觉跳变。
        self.files_removing = Some(path.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = files_api::remove(&path).await;
            cx.background_executor()
                .timer(Duration::from_millis(motion::ROW_REMOVE_MS))
                .await;
            let _ = this.update(cx, |view, cx| {
                view.files_removing = None;
                match result {
                    Ok(entry) => {
                        view.files_selected = None;
                        view.files_preview = None;
                        view.notify(
                            NoticeLevel::Success,
                            format!("已移入回收站：{}", entry.original_path),
                            cx,
                        );
                        let page = view.files_page;
                        view.refresh_files(page, cx);
                    }
                    Err(error) => {
                        view.files_error = Some(format!("删除失败。{error}"));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn files_rename(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.files_selected.clone() else {
            self.files_error = Some("请先选择一个条目。".to_owned());
            cx.notify();
            return;
        };
        let name = self.rename_field.read(cx).text().trim().to_owned();
        if name.is_empty() {
            self.files_error = Some("请先输入新名称。".to_owned());
            cx.notify();
            return;
        }
        cx.spawn(async move |this, cx| {
            let result = files_api::rename(&path, &name).await;
            let _ = this.update(cx, |view, cx| match result {
                Ok(entry) => {
                    view.files_selected = Some(entry.path.clone());
                    view.files_note(format!("已重命名为 {}", entry.name), cx);
                    let page = view.files_page;
                    view.refresh_files(page, cx);
                }
                Err(error) => {
                    view.files_error = Some(format!("重命名失败。{error}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn files_transfer(&mut self, kind: &'static str, cx: &mut Context<Self>) {
        let Some(from) = self.files_selected.clone() else {
            self.files_error = Some("请先选择一个条目。".to_owned());
            cx.notify();
            return;
        };
        let to = self.target_field.read(cx).text().trim().to_owned();
        if to.is_empty() {
            self.files_error = Some("请先输入目标路径。".to_owned());
            cx.notify();
            return;
        }
        cx.spawn(async move |this, cx| {
            let result = files_api::transfer(kind, &from, &to).await;
            let _ = this.update(cx, |view, cx| match result {
                Ok(entry) => {
                    view.files_note(format!("已生成 {}", entry.path), cx);
                    let page = view.files_page;
                    view.refresh_files(page, cx);
                }
                Err(error) => {
                    view.files_error = Some(format!("操作失败。{error}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn files_restore(&mut self, id: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let result = files_api::restore(&id).await;
            let _ = this.update(cx, |view, cx| match result {
                Ok(entry) => {
                    view.files_note(format!("已恢复 {}", entry.path), cx);
                    view.refresh_trash(cx);
                    let page = view.files_page;
                    view.refresh_files(page, cx);
                }
                Err(error) => {
                    view.files_error = Some(format!("恢复失败。{error}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn files_purge(&mut self, id: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let result = files_api::purge(&id).await;
            let _ = this.update(cx, |view, cx| match result {
                Ok(()) => {
                    view.files_note("已彻底删除回收站条目。".to_owned(), cx);
                    view.refresh_trash(cx);
                }
                Err(error) => {
                    view.files_error = Some(format!("彻底删除失败。{error}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn start_chunked_upload(&mut self, file: SelectedFile, cx: &mut Context<Self>) {
        if self.upload.is_some() {
            self.files_note("已有上传进行中，请等待或取消。".to_owned(), cx);
            return;
        }
        let name = file.name();
        let target = files_join(&self.files_path, &name);
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.upload = Some(UploadState {
            name: name.clone(),
            sent: 0,
            total: file.size(),
            cancel: cancel.clone(),
        });
        self.files_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let mut upload = match files_api::Upload::start(&target, file.raw()).await {
                Ok(upload) => upload,
                Err(error) => {
                    let _ = this.update(cx, |view, cx| {
                        view.upload = None;
                        view.files_error = Some(format!("无法开始上传。{error}"));
                        cx.notify();
                    });
                    return;
                }
            };
            loop {
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    upload.cancel().await;
                    let _ = this.update(cx, |view, cx| {
                        view.upload = None;
                        view.files_note("已取消上传，临时文件已删除。".to_owned(), cx);
                    });
                    return;
                }
                match upload.step().await {
                    Ok(true) => break,
                    Ok(false) => {
                        let sent = upload.offset;
                        let _ = this.update(cx, |view, cx| {
                            if let Some(state) = &mut view.upload {
                                state.sent = sent;
                            }
                            cx.notify();
                        });
                    }
                    Err(error) => {
                        upload.cancel().await;
                        let _ = this.update(cx, |view, cx| {
                            view.upload = None;
                            view.files_error = Some(format!("上传失败，已清理临时文件。{error}"));
                            cx.notify();
                        });
                        return;
                    }
                }
            }
            let result = upload.commit().await;
            let _ = this.update(cx, |view, cx| {
                view.upload = None;
                match result {
                    Ok(entry) => {
                        view.files_note(format!("已上传 {}", entry.path), cx);
                        let page = view.files_page;
                        view.refresh_files(page, cx);
                    }
                    Err(error) => {
                        view.files_error = Some(format!("提交上传失败。{error}"));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn files_cancel_upload(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = &self.upload {
            state
                .cancel
                .store(true, std::sync::atomic::Ordering::Relaxed);
            platform::announce("正在取消上传");
            cx.notify();
        }
    }
}
