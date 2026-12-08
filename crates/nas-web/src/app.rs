use std::borrow::Cow;

use gpui::{
    App, ClickEvent, Context, Entity, Focusable, KeyBinding, Render, Window, WindowOptions, canvas,
    div, prelude::*, px, rgb,
};
use wasm_bindgen::prelude::wasm_bindgen;

use nas_protocol::{
    AuditEventSummary, AuditOutcome, JobState, JobSummary, SessionInfo, SystemMetricsResponse,
    UserRole, UserSummary,
};

use crate::input::{
    Backspace, Copy, Cut, Delete, End, Home, Left, NextField, Paste, PreviousField, Right,
    SelectAll, Submit, TEXT_FIELD_CONTEXT, TextField,
};
use crate::platform::{self, AuthProbe, PlatformEvent, RowActionKind, SelectedFile, ServerStatus};
use crate::shell;

const OVERVIEW_DESCRIPTION: &str = "中文渲染验证：你好，世界。文件、存储、共享、网络。";
const FILES_DESCRIPTION: &str = "选择或拖放一个文件，再上传到同源测试服务。上限 1 MiB。";
const FILES_PENDING: &str = "文件中心将在 M4 提供。";
const STORAGE_DESCRIPTION: &str = "存储中心将在 M5 提供。";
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Route {
    Overview,
    Files,
    Storage,
    Tasks,
    Account,
    Users,
    Audit,
}

impl Route {
    const ALL: [Self; 7] = [
        Self::Overview,
        Self::Files,
        Self::Storage,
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
            Self::Tasks => "nas-tasks",
            Self::Account => "nas-account",
            Self::Users => "nas-users",
            Self::Audit => "nas-audit",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Overview => "概览",
            Self::Files => "文件",
            Self::Storage => "存储",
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
            Self::Files => FILES_PENDING,
            Self::Storage => STORAGE_DESCRIPTION,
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
    metrics_loading: bool,
    metrics_request_id: u64,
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
}

impl Prototype {
    fn new(route: Route, fields: Fields, window: &Window, cx: &mut Context<Self>) -> Self {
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
        } = fields;
        let receiver = platform::events_receiver();
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(event) = receiver.recv().await {
                let result = match event {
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
                if matches!(view.auth, AuthState::SignedIn(_)) && view.route == Route::Overview {
                    view.refresh_metrics(cx);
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
            metrics_loading: false,
            metrics_request_id: 0,
            metrics_error: None,
        }
    }

    fn set_page(&mut self, route: Route, cx: &mut Context<Self>) {
        if self.route != route {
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
            self.sync_accessible_page();
            cx.notify();
        }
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
                sync_accessible_page(self.route, false);
                platform::hide_input_outline();
                platform::set_auth_status(&format!("已登录：{}", user.username));
            }
            AuthState::Fixture => sync_accessible_page(self.route, true),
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

    fn refresh_metrics(&mut self, cx: &mut Context<Self>) {
        if self.metrics_loading
            || self.route != Route::Overview
            || !matches!(self.auth, AuthState::SignedIn(_))
        {
            return;
        }
        let request_id = self.metrics_request_id;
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
                    Ok(metrics) => {
                        if view.route == Route::Overview {
                            platform::announce(&metrics_summary(&metrics));
                        }
                        view.metrics = Some(metrics);
                    }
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
        cx.notify();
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
                        if view.route == Route::Overview {
                            view.refresh_metrics(cx);
                        }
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
                        view.metrics_request_id = view.metrics_request_id.wrapping_add(1);
                        view.metrics = None;
                        view.metrics_error = None;
                        view.metrics_loading = false;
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
            RowActionKind::AskDeleteUser(id) => self.request_delete_user(id, cx),
            RowActionKind::ConfirmDeleteUser(id) => self.delete_user(id, cx),
            RowActionKind::CancelDeleteUser => self.cancel_delete_user(cx),
            RowActionKind::CycleNewUserRole => {
                self.new_user_role = next_role(self.new_user_role);
                cx.notify();
            }
            RowActionKind::CreateUser => self.submit_new_user(cx),
            RowActionKind::PruneAudit => self.prune_audit(cx),
            RowActionKind::RefreshMetrics => self.refresh_metrics(cx),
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

    fn request_delete_user(&mut self, id: String, cx: &mut Context<Self>) {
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
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = platform::delete_user(&id).await;
            let _ = this.update(cx, |view, cx| {
                view.users_loading = false;
                match result {
                    Ok(()) => {
                        view.users_note = Some("用户已删除。".to_owned());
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
        let frame = |content: gpui::AnyElement| {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .p(px(16.))
                .bg(rgb(0xf5f7fa))
                .text_color(rgb(0x192230))
                .font(gpui::Font {
                    family: "IBM Plex Sans".into(),
                    fallbacks: Some(gpui::FontFallbacks::from_fonts(vec![
                        "Noto Sans SC".to_owned(),
                    ])),
                    ..Default::default()
                })
                .child(content)
                .into_any_element()
        };
        let mut card = div()
            .w(px(420.))
            .max_w_full()
            .p(px(24.))
            .flex()
            .flex_col()
            .gap_3()
            .border_1()
            .border_color(rgb(shell::BORDER))
            .bg(rgb(shell::PANEL))
            .child(div().text_size(px(26.)).child(title))
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(shell::MUTED))
                    .child(description.to_owned()),
            );
        if matches!(self.auth, AuthState::Setup | AuthState::Login) {
            card = card
                .child(div().text_sm().child("用户名"))
                .child(self.username_field.clone())
                .child(div().text_sm().child("密码"))
                .child(self.password_field.clone())
                .child(
                    control(
                        "nas-box-password-toggle",
                        if self.password_visible {
                            "隐藏密码"
                        } else {
                            "显示密码"
                        },
                        false,
                    )
                    .text_sm()
                    .on_click(cx.listener(|view, _: &ClickEvent, _, cx| view.toggle_password(cx))),
                );
            if show_confirm {
                card = card
                    .child(div().text_sm().child("确认密码"))
                    .child(self.confirm_field.clone());
            }
        }
        if let Some(error) = &error {
            card = card.child(
                div()
                    .text_sm()
                    .text_color(rgb(0x8d3b29))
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
                        .border_color(rgb(0x8693a4))
                        .bg(gpui::white())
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
                    .bg(if self.auth_busy {
                        rgb(0x9eb4d8)
                    } else {
                        rgb(0x2f6fed)
                    })
                    .text_color(gpui::white())
                    .cursor_pointer()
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
                        .border_color(rgb(0x8693a4))
                        .bg(gpui::white())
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

    fn render_dashboard(&self, version: &str, cx: &mut Context<Self>) -> impl IntoElement {
        platform::set_row_actions(vec![(
            "metrics-refresh".to_owned(),
            "刷新指标".to_owned(),
            PlatformEvent::RowAction(RowActionKind::RefreshMetrics),
        )]);

        let mut cards = div().w_full().flex().flex_wrap().gap_3();
        if let Some(metrics) = &self.metrics {
            let cpu_value = metrics
                .cpu_usage_percent
                .map_or_else(|| "暂不可用".to_owned(), |usage| format!("{usage:.1}%"));
            cards = cards
                .child(metric_card(
                    "CPU 使用率",
                    cpu_value,
                    format!("{} 个逻辑核心", metrics.cpu_cores),
                ))
                .child(metric_card(
                    "内存",
                    format!(
                        "{} / {}",
                        format_bytes(metrics.memory_used_bytes),
                        format_bytes(metrics.memory_total_bytes)
                    ),
                    format!(
                        "已用 {:.1}%{}",
                        memory_used_percent(metrics),
                        swap_detail(metrics)
                    ),
                ))
                .child(metric_card(
                    "负载",
                    format!(
                        "{:.2} / {:.2} / {:.2}",
                        metrics.load_one, metrics.load_five, metrics.load_fifteen
                    ),
                    "1 / 5 / 15 分钟平均值".to_owned(),
                ))
                .child(metric_card(
                    "主机",
                    metrics.host_name.clone(),
                    format!(
                        "{}，已运行 {}",
                        metrics.kernel_version,
                        format_uptime(metrics.uptime_seconds)
                    ),
                ));
        }

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_3()
            .children(self.auth_row(cx))
            .when(self.metrics.is_none() && !self.metrics_loading, |page| {
                page.child(
                    div()
                        .text_sm()
                        .text_color(rgb(shell::MUTED))
                        .child("尚未读取系统指标。"),
                )
            })
            .when(self.metrics_loading, |page| {
                page.child(div().text_sm().child("正在读取系统指标…"))
            })
            .children(self.metrics_error.iter().map(|error| {
                div()
                    .text_sm()
                    .text_color(rgb(0x8d3b29))
                    .child(error.clone())
            }))
            .when(self.metrics.is_some(), |page| page.child(cards))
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
                    .child(div().text_sm().text_color(rgb(shell::MUTED)).child(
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
                    .text_color(rgb(0x5b6675))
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
                                control.text_color(rgb(0x657186))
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
        let mut rows = div().w_full().flex().flex_col().gap_2();
        if self.jobs.is_empty() && !self.jobs_loading {
            rows = rows.child(
                div()
                    .text_sm()
                    .text_color(rgb(shell::MUTED))
                    .child("暂无任务记录。管理员可以运行一次数据库维护任务。"),
            );
        }
        for job in &self.jobs {
            let cancellable = admin && job.state == JobState::Queued;
            let job_id = job.id.clone();
            let mut row = div()
                .w_full()
                .flex()
                .flex_col()
                .gap_1()
                .p(px(12.))
                .border_1()
                .border_color(rgb(shell::BORDER))
                .bg(rgb(shell::PANEL))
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
                                .text_color(rgb(shell::MUTED))
                                .child(format!("进度 {}%", job.progress)),
                        ),
                )
                .child(div().text_sm().text_color(rgb(shell::MUTED)).child(format!(
                    "创建 {}",
                    platform::format_timestamp(job.created_at)
                )));
            if let Some(finished) = job.finished_at {
                row = row.child(
                    div()
                        .text_sm()
                        .text_color(rgb(shell::MUTED))
                        .child(format!("结束 {}", platform::format_timestamp(finished))),
                );
            }
            if let Some(error) = &job.error {
                row = row.child(
                    div()
                        .text_sm()
                        .text_color(rgb(0x8d3b29))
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
                        .text_color(rgb(0x5b6675))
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
                        .text_color(rgb(0x8d3b29))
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
            .border_color(rgb(shell::BORDER))
            .bg(rgb(shell::PANEL))
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_size(px(18.)).child("修改密码"))
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(shell::MUTED))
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
                    .text_color(rgb(0x216047))
                    .child(status.clone()),
            );
        }
        if let Some(error) = &self.password_error {
            password_card = password_card.child(
                div()
                    .text_sm()
                    .text_color(rgb(0x8d3b29))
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
            .border_color(rgb(shell::BORDER))
            .bg(rgb(shell::PANEL))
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
                    .text_color(rgb(shell::MUTED))
                    .child("来源与最近活动时间用于识别异常登录。"),
            );
        if let Some(note) = &self.sessions_note {
            sessions_card = sessions_card.child(div().text_sm().child(note.clone()));
        }
        if let Some(error) = &self.sessions_error {
            sessions_card = sessions_card.child(
                div()
                    .text_sm()
                    .text_color(rgb(0x8d3b29))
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
                    .text_color(rgb(shell::MUTED))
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
                .border_color(rgb(shell::BORDER))
                .child(div().text_sm().child(if session.current {
                    "当前会话"
                } else {
                    "其他会话"
                }))
                .child(div().text_sm().text_color(rgb(shell::MUTED)).child(format!(
                    "来源 {}",
                    session.source_ip.as_deref().unwrap_or("未知")
                )))
                .child(div().text_sm().text_color(rgb(shell::MUTED)).child(format!(
                    "最近活动 {}",
                    platform::format_timestamp(session.last_seen_at)
                )));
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
                    .child(row_button(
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
                    .text_color(rgb(shell::MUTED))
                    .child("暂无用户记录。"),
            );
        }
        for user in &self.users {
            let id = user.id.clone();
            let role = user.role;
            let disabled = user.disabled;
            let pending = self.pending_delete.as_deref() == Some(user.id.as_str());
            let mut row = div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .p(px(10.))
                .border_b_1()
                .border_color(rgb(shell::BORDER))
                .child(div().text_sm().child(format!(
                    "{}（{}）",
                    user.username,
                    role_label(user.role)
                )))
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(shell::MUTED))
                        .child(if user.disabled {
                            "已禁用"
                        } else {
                            "已启用"
                        }),
                );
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
                        .bg(rgb(0xf6d9d3)),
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
                .text_color(rgb(0x5b6675))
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
                .text_color(rgb(0x8d3b29))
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
        platform::set_row_actions(vec![(
            "audit-prune".to_owned(),
            "清理全部审计记录".to_owned(),
            PlatformEvent::RowAction(RowActionKind::PruneAudit),
        )]);
        let mut list = div().w_full().flex().flex_col().gap_2();
        if self.audit_events.is_empty() && !self.audit_loading {
            list = list.child(
                div()
                    .text_sm()
                    .text_color(rgb(shell::MUTED))
                    .child("暂无审计记录。"),
            );
        }
        for event in &self.audit_events {
            let mut row = div()
                .w_full()
                .flex()
                .flex_col()
                .gap_1()
                .p(px(10.))
                .border_b_1()
                .border_color(rgb(shell::BORDER))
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
                                    AuditOutcome::Success => 0x216047,
                                    AuditOutcome::Failure => 0x8d3b29,
                                }))
                                .child(outcome_label(event.outcome)),
                        ),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(shell::MUTED))
                        .child(format!("操作者 {}", event.actor_name)),
                );
            if let Some(target) = &event.target {
                row = row.child(
                    div()
                        .text_sm()
                        .text_color(rgb(shell::MUTED))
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
                        .text_color(rgb(shell::MUTED))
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
                    .text_color(rgb(0x5b6675))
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
                        "audit-prune".to_owned(),
                        "清理全部审计记录".to_owned(),
                        RowActionKind::PruneAudit,
                    )),
            )
            .children(
                self.audit_note
                    .iter()
                    .map(|note| div().text_sm().child(note.clone())),
            )
            .children(self.audit_error.iter().map(|error| {
                div()
                    .text_sm()
                    .text_color(rgb(0x8d3b29))
                    .child(error.clone())
            }))
            .when(self.audit_loading, |page| {
                page.child(div().text_sm().child("正在读取审计记录…"))
            })
            .child(list)
    }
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
    div()
        .id(gpui::ElementId::Name(key.into()))
        .relative()
        .flex()
        .items_center()
        .min_h(px(36.))
        .px(px(12.))
        .border_1()
        .border_color(rgb(0x8693a4))
        .bg(gpui::white())
        .cursor_pointer()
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

fn control(id: &'static str, label: &'static str, current: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .relative()
        .flex()
        .items_center()
        .min_w(px(48.))
        .min_h(px(48.))
        .px(px(12.))
        .border_1()
        .border_color(rgb(0x8693a4))
        .bg(if current {
            rgb(0xdbe6ff)
        } else {
            rgb(0xffffff)
        })
        .cursor_pointer()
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
                .render_dashboard(&health.version, cx)
                .into_any_element(),
            (Route::Overview, ServerStatus::Unavailable) => {
                div().child(CONNECTION_FAILURE).into_any_element()
            }
            (Route::Overview, ServerStatus::Checking) => div().into_any_element(),
            (Route::Files, ServerStatus::Fixture) => self.render_files(cx).into_any_element(),
            (Route::Files, _) => div().child(FILES_PENDING).into_any_element(),
            (Route::Storage, _) => div().child(STORAGE_DESCRIPTION).into_any_element(),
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
            .flex()
            .gap_2()
            .when(compact, |nav| nav.flex_wrap())
            .when(!compact, |nav| nav.flex_col())
            .children(
                Route::ALL
                    .into_iter()
                    .filter(move |route| !route.admin_only() || admin)
                    .map(|route| {
                        control(route.link_id(), route.title(), route == self.route)
                            .on_click(move |_, _, _| platform::navigate(route.path()))
                    }),
            );
        shell::layout(window, self.route.title(), &self.server, navigation, page).into_any_element()
    }
}

fn role_label(role: UserRole) -> &'static str {
    match role {
        UserRole::Admin => "管理员",
        UserRole::User => "普通用户",
        UserRole::Readonly => "只读用户",
    }
}

fn metric_card(title: &str, value: String, detail: String) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .min_w(px(180.))
        .flex_1()
        .p(px(16.))
        .border_1()
        .border_color(rgb(shell::BORDER))
        .bg(rgb(shell::PANEL))
        .child(
            div()
                .text_sm()
                .text_color(rgb(shell::MUTED))
                .child(title.to_owned()),
        )
        .child(div().text_lg().child(value))
        .child(div().text_sm().text_color(rgb(shell::MUTED)).child(detail))
}

fn format_bytes(bytes: u64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let bytes = bytes as f64;
    if bytes >= GIB {
        format!("{:.1} GiB", bytes / GIB)
    } else {
        format!("{:.0} MiB", bytes / MIB)
    }
}

fn format_uptime(seconds: u64) -> String {
    let days = seconds / 86_400;
    let hours = seconds % 86_400 / 3_600;
    let minutes = seconds % 3_600 / 60;
    if days > 0 {
        format!("{days} 天 {hours} 小时 {minutes} 分")
    } else if hours > 0 {
        format!("{hours} 小时 {minutes} 分")
    } else {
        format!("{minutes} 分")
    }
}

fn memory_used_percent(metrics: &SystemMetricsResponse) -> f64 {
    if metrics.memory_total_bytes == 0 {
        return 0.0;
    }
    metrics.memory_used_bytes as f64 * 100.0 / metrics.memory_total_bytes as f64
}

fn swap_detail(metrics: &SystemMetricsResponse) -> String {
    if metrics.swap_total_bytes == 0 {
        return String::new();
    }
    format!(
        "，交换 {} / {}",
        format_bytes(metrics.swap_used_bytes),
        format_bytes(metrics.swap_total_bytes)
    )
}

fn metrics_summary(metrics: &SystemMetricsResponse) -> String {
    let cpu = metrics
        .cpu_usage_percent
        .map_or_else(|| "暂不可用".to_owned(), |usage| format!("{usage:.1}%"));
    format!(
        "系统指标已更新：主机 {}，内核 {}，已运行 {}。CPU {cpu}，{} 个逻辑核心。内存 {} / {}，已用 {:.1}%{}。1 / 5 / 15 分钟负载 {:.2} / {:.2} / {:.2}。采样于 {}。",
        metrics.host_name,
        metrics.kernel_version,
        format_uptime(metrics.uptime_seconds),
        metrics.cpu_cores,
        format_bytes(metrics.memory_used_bytes),
        format_bytes(metrics.memory_total_bytes),
        memory_used_percent(metrics),
        swap_detail(metrics),
        metrics.load_one,
        metrics.load_five,
        metrics.load_fifteen,
        platform::format_timestamp(metrics.collected_at)
    )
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

fn sync_accessible_page(route: Route, fixture: bool) {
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
    platform::announce(&format!("已进入{}页", route.title()));
}

#[wasm_bindgen(start)]
pub fn start() {
    gpui_platform::web_init();
    platform::watch_graphics_startup();
    gpui_platform::single_threaded_web().run(|cx: &mut App| {
        let latin = include_bytes!("../assets/fonts/IBMPlexSans-Regular.ttf").as_slice();
        let chinese = include_bytes!("../assets/fonts/NotoSansSC-Regular.ttf").as_slice();
        if let Err(error) = cx
            .text_system()
            .add_fonts(vec![Cow::Borrowed(latin), Cow::Borrowed(chinese)])
        {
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
                sync_accessible_page(route, false);
                platform::set_connection_status(ServerStatus::Checking.label());
            }
            Err(error) => platform::show_startup_error(
                "无法打开 Rust NAS 原型窗口。请检查浏览器的图形支持后重试。",
                &format!("{error:#}"),
            ),
        }
    });
}
