//! 浏览器平台适配：启动状态、图形启动检查、辅助无障碍 DOM、URL 路由与文件传输。
//!
//! 所有 `web-sys` 调用集中在这里，界面与业务代码不直接接触 DOM。

mod accessibility;
mod account;
mod admin;
mod auth;
mod files;
pub(crate) mod files_api;
mod health;
mod http;
mod jobs;
pub(crate) mod logs_api;
mod metrics;
pub(crate) mod network_api;
mod routing;
pub(crate) mod shares_api;
pub(crate) mod storage_api;

use std::cell::RefCell;

use wasm_bindgen::{JsCast, closure::Closure};
use web_sys::{Element, Event};

pub(crate) use accessibility::{
    FILE_DOWNLOAD, FILE_PICK, FILE_UPLOAD, INPUT_OUTLINE, announce, install_accessibility,
    position_control, position_row_action, set_accessible_page, set_auth_status,
    set_connection_status, set_row_actions, set_text_input_label, set_upload_available,
};
pub(crate) use account::{
    change_password, revoke_other_sessions, revoke_session, sessions as list_sessions,
};
pub(crate) use admin::{
    audit as query_audit, create_user, delete_user, prune_audit, update_user, users as list_users,
};
pub(crate) use auth::{AuthProbe, bootstrap, login, logout, probe};
pub(crate) use files::{SelectedFile, download_sample, open_file_picker, upload};
pub(crate) use health::{ServerStatus, read_server_status};
pub(crate) use jobs::{
    cancel as cancel_job, create_optimize as create_optimize_job, list as list_jobs,
    subscribe as subscribe_jobs, unsubscribe as unsubscribe_jobs,
};
pub(crate) use metrics::{
    MetricsEvent, MetricsSubscription, fetch as fetch_metrics, set_summary as set_metrics_summary,
};
pub(crate) use routing::{current_route, navigate, replace_route};

/// GPUI 的图形初始化在 WASM 启动之后才完成。初始化失败时平台不会运行应用闭包，
/// 页面上的启动提示会一直保留，因此由 Rust 在超时后给出可读的错误说明。
const GRAPHICS_STARTUP_TIMEOUT_MS: i32 = 8_000;

const GRAPHICS_UNAVAILABLE_MESSAGE: &str = "无法启动图形界面：GPUI 需要 WebGPU 或 WebGL2。请使用支持硬件加速的现代浏览器，确认未禁用 GPU 和软件光栅化后刷新页面。";

thread_local! {
    static TERMINAL_STATUS_SHOWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static LISTENERS: ListenerStore = const { RefCell::new(Vec::new()) };
    static EVENTS: RefCell<Option<EventChannel>> = const { RefCell::new(None) };
}

type ListenerStore = RefCell<Vec<Closure<dyn FnMut(Event)>>>;

type EventChannel = (
    async_channel::Sender<PlatformEvent>,
    async_channel::Receiver<PlatformEvent>,
);

/// 平台事件：来自 DOM 的路由变化和文件来源，统一交给视图任务处理。
#[derive(Clone)]
pub(crate) enum PlatformEvent {
    Metrics(u64, MetricsEvent),
    RouteChanged,
    File(SelectedFile),
    FileNotice(&'static str),
    FocusTextField,
    BlurTextField,
    SubmitAuth,
    FocusNextAuthField,
    FocusPreviousAuthField,
    /// SSE 建立或重连成功，需要重新拉取任务列表。
    JobsResync,
    /// 单个任务状态更新。
    JobEvent(nas_protocol::JobSummary),
    /// 事件订阅断开，等待浏览器自动重连。
    JobsOffline,
    /// 行内操作：由原生无障碍按钮点击后回传。
    RowAction(RowActionKind),
    HoverNav(Option<usize>),
}

/// 行内操作种类。页面渲染时声明，按钮点击后按种类分派。
#[derive(Clone)]
pub(crate) enum RowActionKind {
    CancelJob(String),
    RevokeSession(i64),
    ToggleUser {
        id: String,
        disabled: bool,
    },
    CycleRole {
        id: String,
        role: nas_protocol::UserRole,
    },
    AskDeleteUser(String),
    ConfirmDeleteUser(String),
    CancelDeleteUser,
    CloseDangerConfirm,
    CycleNewUserRole,
    CreateUser,
    PruneAudit,
    RefreshMetrics,
    FilesReload,
    FilesUp,
    FilesPrev,
    FilesNext,
    FilesToggleSort,
    FilesMkdir,
    FilesUpload,
    FilesOpen(String),
    FilesPreview(String),
    FilesDownload(String),
    FilesSelect(String),
    FilesDelete(String),
    FilesRename,
    FilesMove,
    FilesCopy,
    FilesTrashToggle,
    FilesRestore(String),
    FilesPurge(String),
    FilesCancelUpload,
    StorageReload,
    StorageSmart(String),
    StoragePrefill(String),
    StorageCycleFilesystem,
    StorageMountAsk,
    StorageMountConfirm,
    StorageMountCancel,
    StorageUnmountAsk(String),
    StorageUnmountConfirm,
    StorageUnmountCancel,
    SharesReload,
    SharesToggleReadOnly,
    SharesAskCreate,
    SharesConfirmCreate,
    SharesCancelCreate,
    SharesAskDelete(String),
    SharesConfirmDelete,
    SharesCancelDelete,
    LinuxUserCreate,
    LinuxUserToggleLock {
        name: String,
        locked: bool,
    },
    LinuxUserAskDelete(String),
    LinuxUserConfirmDelete,
    LinuxUserCancelDelete,
    LinuxUserAskPassword(String),
    LinuxUserConfirmPassword,
    LinuxUserCancelPassword,
    SharesAskEdit(String),
    SharesConfirmEdit,
    SharesCancelEdit,
    SharesAskAcl(String),
    SharesAclToggleKind,
    SharesAclApply,
    SharesAclRemove,
    GroupCreate,
    GroupAskDelete(String),
    GroupConfirmDelete,
    GroupCancelDelete,
    NetworkReload,
    NetworkCandidateToggleDhcp,
    NetworkCandidatePreview,
    NetworkCandidateApply,
    NetworkCandidateConfirm,
    NetworkCandidateRollback,
    NetworkTransactionRefresh,
    CycleTheme,
    CycleMotion,
    ToggleNotifications,
    ClearNotifications,
    JobsFilterCycle,
    AuditToggleFailed,
    LoadLogs(String),
}

pub(crate) fn events_sender() -> async_channel::Sender<PlatformEvent> {
    events().0
}

fn events() -> (
    async_channel::Sender<PlatformEvent>,
    async_channel::Receiver<PlatformEvent>,
) {
    EVENTS.with(|slot| {
        let mut slot = slot.borrow_mut();
        slot.get_or_insert_with(|| async_channel::bounded(8))
            .clone()
    })
}

pub(crate) fn events_receiver() -> async_channel::Receiver<PlatformEvent> {
    events().1
}

/// 读取 localStorage；隐私模式下不可用时返回 None。
pub(crate) fn storage_get(key: &str) -> Option<String> {
    web_sys::window()?
        .local_storage()
        .ok()??
        .get_item(key)
        .ok()?
}

/// 写入 localStorage；失败时静默（主题偏好不是关键数据）。
pub(crate) fn storage_set(key: &str, value: &str) {
    if let Some(storage) =
        web_sys::window().and_then(|window| window.local_storage().ok().flatten())
    {
        let _ = storage.set_item(key, value);
    }
}

/// 系统是否偏好深色（`prefers-color-scheme: dark`）。
///
/// v3 起默认主题固定为深色、不再跟随系统，因此当前无调用方；
/// 保留该平台能力，供将来「跟随系统」选项或首次访问引导使用。
#[allow(dead_code)]
pub(crate) fn prefers_dark() -> bool {
    web_sys::window()
        .and_then(|window| {
            window
                .match_media("(prefers-color-scheme: dark)")
                .ok()
                .flatten()
        })
        .map(|query| query.matches())
        .unwrap_or(false)
}

pub(crate) fn prefers_reduced_motion() -> bool {
    web_sys::window()
        .and_then(|window| {
            window
                .match_media("(prefers-reduced-motion: reduce)")
                .ok()
                .flatten()
        })
        .map(|query| query.matches())
        .unwrap_or(false)
}

/// 浏览器当前 Unix 秒，用于展示回滚倒计时。
pub(crate) fn unix_now() -> i64 {
    (js_sys::Date::now() / 1000.0) as i64
}

/// 把 Unix 秒格式化为浏览器本地时间。
pub(crate) fn format_timestamp(seconds: i64) -> String {
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(seconds as f64 * 1000.0));
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        date.get_full_year(),
        date.get_month() + 1,
        date.get_date(),
        date.get_hours(),
        date.get_minutes(),
        date.get_seconds()
    )
}

fn document() -> Option<web_sys::Document> {
    web_sys::window()?.document()
}

fn startup_status() -> Option<Element> {
    document()?.get_element_by_id("startup-status")
}

pub(crate) fn clear_startup_status() {
    if let Some(status) = startup_status() {
        status.remove();
    }
}

pub(crate) fn show_startup_error(message: &str, details: &str) {
    TERMINAL_STATUS_SHOWN.with(|shown| shown.set(true));
    web_sys::console::error_1(&details.into());
    if let Some(status) = startup_status() {
        let _ = status.set_attribute("role", "alert");
        status.set_text_content(Some(message));
    }
}

fn canvas_present() -> bool {
    document()
        .and_then(|document| document.query_selector("canvas").ok().flatten())
        .is_some()
}

/// 注册一次性启动检查：若超时后仍没有 Canvas，就把启动提示替换成图形不可用的说明。
pub(crate) fn watch_graphics_startup() {
    let Some(window) = web_sys::window() else {
        return;
    };

    let on_timeout = Closure::once_into_js(move || {
        if TERMINAL_STATUS_SHOWN.with(std::cell::Cell::get) || canvas_present() {
            return;
        }
        let Some(status) = startup_status() else {
            return;
        };
        let _ = status.set_attribute("role", "alert");
        status.set_text_content(Some(GRAPHICS_UNAVAILABLE_MESSAGE));
    });

    let Some(function) = on_timeout.dyn_ref::<js_sys::Function>() else {
        web_sys::console::error_1(&"无法注册图形启动检查：超时回调类型无效。".into());
        return;
    };

    if let Err(error) = window.set_timeout_with_callback_and_timeout_and_arguments_0(
        function,
        GRAPHICS_STARTUP_TIMEOUT_MS,
    ) {
        web_sys::console::error_1(&"无法注册图形启动检查。".into());
        web_sys::console::error_1(&error);
    }
}

pub(crate) fn hide_input_outline() {
    if let Some(outline) =
        document().and_then(|document| document.get_element_by_id("nas-input-outline"))
    {
        let _ = outline.set_attribute("hidden", "");
    }
}

pub(crate) fn clear_text_input() {
    if let Some(element) = document().and_then(|document| document.get_element_by_id("nas-ime"))
        && let Ok(textarea) = element.dyn_into::<web_sys::HtmlTextAreaElement>()
    {
        textarea.set_value("");
    }
}

pub(crate) fn reload() {
    if let Some(window) = web_sys::window() {
        let _ = window.location().reload();
    }
}

pub(crate) fn log_error(message: &str) {
    web_sys::console::error_1(&message.into());
}

fn listen(
    target: &web_sys::EventTarget,
    event: &str,
    handler: impl FnMut(Event) + 'static,
) -> Result<(), wasm_bindgen::JsValue> {
    let closure = Closure::<dyn FnMut(Event)>::new(handler);
    target.add_event_listener_with_callback(event, closure.as_ref().unchecked_ref())?;
    LISTENERS.with(|listeners| listeners.borrow_mut().push(closure));
    Ok(())
}

/// 注册路由与拖放事件；事件通过通道交给视图任务处理。
pub(crate) fn install_event_listeners(sender: async_channel::Sender<PlatformEvent>) {
    let route_sender = sender.clone();
    let Some(window) = web_sys::window() else {
        return;
    };
    if let Err(error) = listen(window.as_ref(), "hashchange", move |_| {
        if let Err(error) = route_sender.try_send(PlatformEvent::RouteChanged) {
            log_error(&format!("无法更新页面路由：{error}"));
        }
    }) {
        log_error(&format!("无法监听页面路由：{error:?}"));
    }

    if let Err(error) = files::install_file_inputs(sender) {
        log_error(&format!("无法安装文件入口：{error:?}"));
    }
}
