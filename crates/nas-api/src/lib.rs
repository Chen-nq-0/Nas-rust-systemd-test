//! NAS 主服务的 HTTP 路由、响应和 OpenAPI 契约。

mod access;
mod audit;
mod auth;
mod error;
mod files;
mod jobs;
mod metrics;
mod network;
mod shares;
mod storage;
mod system;
mod users;

use std::{
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderMap, Method, header::HOST, header::ORIGIN},
    middleware::{self, Next},
    response::Response,
    routing::{delete, get, patch, post},
};
use nas_files::Root;
use nas_protocol::{
    AUDIT_PATH, AuditEventSummary, AuditOutcome, AuditResponse, AuthStatusResponse,
    BootstrapRequest, ChangePasswordRequest, CreateJobRequest, CreateUserRequest, ErrorCode,
    ErrorDetail, ErrorResponse, FileEntry, FileKind, FilesResponse, HEALTH_PATH, HealthResponse,
    HealthStatus, JobState, JobSummary, JobsResponse, ListOrder, ListSort, LoginRequest,
    PathRequest, PreviewKind, PreviewResponse, PruneAuditRequest, PruneAuditResponse,
    RenameRequest, RevokedSessionsResponse, SessionInfo, SessionResponse, SessionsResponse,
    SystemMetricsResponse, TransferRequest, TrashEntry, TrashResponse, USERS_PATH,
    UpdateUserRequest, UploadChunkResponse, UploadStartRequest, UploadStartResponse,
    UploadStatusResponse, UserRole, UserSummary, UsersResponse,
};
use sqlx::SqlitePool;
use tokio_util::sync::CancellationToken;
use utoipa::{
    Modify, OpenApi,
    openapi::{
        OpenApi as OpenApiSchema,
        security::{ApiKey, ApiKeyValue, SecurityScheme},
    },
};

use self::error::ApiError;

pub use self::audit::prune_audit_events;
pub use self::jobs::recover_interrupted_jobs;

const API_PREFIX: &str = "/api/v1";
pub const OPENAPI_PATH: &str = "/api/v1/openapi.json";

#[derive(Clone)]
struct ApiState {
    version: &'static str,
    database: SqlitePool,
    events: tokio::sync::broadcast::Sender<JobSummary>,
    privd_socket: Option<PathBuf>,
    trusted_proxies: Vec<ipnet::IpNet>,
    files: files::FileService,
    storage: Arc<nas_storage::Sysfs>,
    share_changes: Arc<tokio::sync::Mutex<()>>,
    smartctl: Arc<nas_storage::Smartctl>,
    metrics: Arc<metrics::MetricsSource>,
    service_monitor: Arc<system::ServiceMonitor>,
    monitoring: MonitoringOptions,
}

impl ApiState {
    /// 解析请求来源：直连对端可信时，按 `X-Forwarded-For` 从右向左
    /// 找到第一个非可信地址，作为真实客户端。
    fn client_ip(&self, peer: SocketAddr, headers: &HeaderMap) -> IpAddr {
        resolve_client_ip(peer, headers, &self.trusted_proxies)
    }
}

fn resolve_client_ip(peer: SocketAddr, headers: &HeaderMap, trusted: &[ipnet::IpNet]) -> IpAddr {
    let peer_ip = peer.ip();
    if !trusted.iter().any(|net| net.contains(&peer_ip)) {
        return peer_ip;
    }
    let Some(value) = headers.get("x-forwarded-for") else {
        return peer_ip;
    };
    let Ok(text) = value.to_str() else {
        return peer_ip;
    };
    let mut current = peer_ip;
    for entry in text.rsplit(',').map(str::trim) {
        let Ok(ip) = entry.parse::<IpAddr>() else {
            break;
        };
        if !trusted.iter().any(|net| net.contains(&current)) {
            break;
        }
        current = ip;
    }
    current
}

pub fn router(version: &'static str, database: SqlitePool) -> Router {
    router_with_privd(version, database, None, Vec::new(), None)
}

pub fn router_with_privd(
    version: &'static str,
    database: SqlitePool,
    privd_socket: Option<PathBuf>,
    trusted_proxies: Vec<ipnet::IpNet>,
    files_root: Option<Root>,
) -> Router {
    router_with_monitoring(
        version,
        database,
        privd_socket,
        trusted_proxies,
        MonitoringOptions::default(),
        files_root,
    )
}

#[derive(Clone)]
pub struct MonitoringOptions {
    pub interval: Duration,
    pub shutdown: CancellationToken,
}

impl Default for MonitoringOptions {
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(5),
            shutdown: CancellationToken::new(),
        }
    }
}

/// 存储相关的可注入依赖；默认指向本机 sysfs 与固定 smartctl 路径。
#[derive(Clone, Debug, Default)]
pub struct StorageOptions {
    pub sysfs: nas_storage::Sysfs,
    pub smartctl: nas_storage::Smartctl,
}

pub fn router_with_monitoring(
    version: &'static str,
    database: SqlitePool,
    privd_socket: Option<PathBuf>,
    trusted_proxies: Vec<ipnet::IpNet>,
    monitoring: MonitoringOptions,
    files_root: Option<Root>,
) -> Router {
    router_with_options(
        version,
        database,
        privd_socket,
        trusted_proxies,
        monitoring,
        files_root,
        StorageOptions::default(),
    )
}

pub fn router_with_options(
    version: &'static str,
    database: SqlitePool,
    privd_socket: Option<PathBuf>,
    trusted_proxies: Vec<ipnet::IpNet>,
    mut monitoring: MonitoringOptions,
    files_root: Option<Root>,
    storage: StorageOptions,
) -> Router {
    monitoring.interval = monitoring
        .interval
        .clamp(Duration::from_secs(2), Duration::from_secs(60));
    let (events, _) = tokio::sync::broadcast::channel(64);
    let state = ApiState {
        version,
        database,
        events,
        privd_socket,
        trusted_proxies,
        files: files::FileService::new(files_root),
        storage: Arc::new(storage.sysfs),
        share_changes: Arc::new(tokio::sync::Mutex::new(())),
        smartctl: Arc::new(storage.smartctl),
        metrics: Arc::new(metrics::MetricsSource::default()),
        service_monitor: Arc::new(system::ServiceMonitor::default()),
        monitoring,
    };
    let protected = Router::new()
        .route(
            USERS_PATH.trim_start_matches(API_PREFIX),
            get(users::list).post(users::create),
        )
        .route(AUDIT_PATH.trim_start_matches(API_PREFIX), get(audit::list))
        .route("/audit/prune", post(audit::prune))
        .route("/jobs", get(jobs::list).post(jobs::create))
        .route("/jobs/{id}", get(jobs::get))
        .route("/jobs/{id}/cancel", post(jobs::cancel))
        .route("/events", get(jobs::events))
        .route(
            "/files",
            get(files::list).post(files::mkdir).delete(files::delete),
        )
        .route("/files/preview", get(files::preview))
        .route("/files/download", get(files::download))
        .route("/files/rename", post(files::rename))
        .route("/files/move", post(files::move_to))
        .route("/files/copy", post(files::copy))
        .route("/files/trash", get(files::trash))
        .route("/files/trash/restore", post(files::restore))
        .route("/files/trash/{id}", delete(files::purge))
        .route("/files/uploads", post(files::upload_start))
        .route(
            "/files/uploads/{id}",
            get(files::upload_status)
                .put(files::upload_chunk)
                .delete(files::upload_cancel),
        )
        .route("/files/uploads/{id}/commit", post(files::upload_commit))
        .layer(DefaultBodyLimit::max(8 * 1024 * 1024))
        .route(
            "/auth/sessions",
            get(auth::sessions).delete(auth::revoke_other_sessions),
        )
        .route("/auth/sessions/{id}", delete(auth::revoke_session))
        .route("/auth/password", post(auth::change_password))
        .route("/users/{id}", patch(users::update).delete(users::delete))
        .route("/storage/disks", get(storage::disks))
        .route("/storage/disks/{name}/smart", get(storage::smart))
        .route(
            "/storage/mounts",
            post(storage::mount).delete(storage::unmount),
        )
        .route("/network/overview", get(network::overview))
        .route("/network/networkd", get(network::networkd))
        .route("/network/networkd/preview", post(network::preview))
        .route("/network/networkd/apply", post(network::apply))
        .route("/network/networkd/confirm", post(network::confirm))
        .route("/network/networkd/rollback", post(network::rollback))
        .route(
            "/network/networkd/transactions/{id}",
            get(network::transaction),
        )
        .route("/network/firewall", get(network::firewall))
        .route("/network/services", get(network::services))
        .route("/shares", get(shares::list).post(shares::create))
        .route(
            "/shares/{name}",
            patch(shares::update).delete(shares::delete),
        )
        .route(
            "/linux-users",
            get(shares::linux_users).post(shares::create_linux_user),
        )
        .route(
            "/shares/{name}/acl",
            get(shares::get_acl).put(shares::set_acl),
        )
        .route("/shares/samba/logs", get(shares::logs))
        .route("/linux-groups", post(shares::create_linux_group))
        .route("/linux-groups/{name}", delete(shares::delete_linux_group))
        .route("/linux-users/{name}", delete(shares::delete_linux_user))
        .route(
            "/linux-users/{name}/groups",
            axum::routing::put(shares::set_linux_groups),
        )
        .route(
            "/linux-users/{name}/lock",
            post(shares::set_linux_user_locked),
        )
        .route(
            "/linux-users/{name}/smb-password",
            post(shares::set_samba_password),
        )
        .route("/system/metrics", get(metrics::current))
        .route("/system/metrics/events", get(metrics::events))
        .route("/system/services/{unit}", get(system::service_status))
        .route("/system/logs", get(system::logs))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            access::require_session,
        ));
    let api = Router::new()
        .route("/health", get(health))
        .route("/openapi.json", get(openapi))
        .route("/auth/status", get(auth::status))
        .route("/auth/bootstrap", post(auth::bootstrap))
        .route("/auth/login", post(auth::login))
        .route("/auth/logout", post(auth::logout))
        .route("/auth/me", get(auth::me))
        .merge(protected)
        .fallback(|| async { ApiError::NotFound })
        .method_not_allowed_fallback(|| async { ApiError::MethodNotAllowed })
        .layer(middleware::from_fn(same_origin_guard))
        .with_state(state);
    Router::new().nest(API_PREFIX, api)
}

/// 浏览器发起的写请求必须与 Host 同源，兜住 Cookie 会话的 CSRF 风险。
async fn same_origin_guard(request: Request, next: Next) -> Result<Response, ApiError> {
    let unsafe_method = matches!(
        *request.method(),
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    );
    if unsafe_method && let Some(origin) = request.headers().get(ORIGIN) {
        let origin = origin
            .to_str()
            .map_err(|_| ApiError::Forbidden("无法识别的请求来源"))?;
        let origin_host = origin_host(origin).ok_or(ApiError::Forbidden("无法识别的请求来源"))?;
        let host = request
            .headers()
            .get(HOST)
            .and_then(|value| value.to_str().ok())
            .ok_or(ApiError::Forbidden("请求缺少主机信息"))?;
        if !origin_host.eq_ignore_ascii_case(host) {
            return Err(ApiError::Forbidden("跨源请求被拒绝"));
        }
    }
    Ok(next.run(request).await)
}

fn origin_host(origin: &str) -> Option<&str> {
    let rest = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))?;
    let host = rest.split('/').next()?;
    (!host.is_empty()).then_some(host)
}

#[utoipa::path(
    get,
    path = HEALTH_PATH,
    responses(
        (status = 200, description = "主服务已就绪", body = HealthResponse),
        (status = 503, description = "SQLite 暂不可用", body = ErrorResponse),
    )
)]
async fn health(State(state): State<ApiState>) -> Result<Json<HealthResponse>, ApiError> {
    match tokio::time::timeout(
        Duration::from_secs(2),
        sqlx::query("SELECT 1").execute(&state.database),
    )
    .await
    {
        Ok(Ok(_)) => {
            return Ok(Json(HealthResponse {
                status: HealthStatus::Ok,
                version: state.version.to_owned(),
            }));
        }
        Ok(Err(error)) => tracing::warn!(error = %error, "SQLite 健康检查失败"),
        Err(_) => tracing::warn!("SQLite 健康检查超时"),
    }
    Err(ApiError::DatabaseUnavailable)
}

#[derive(OpenApi)]
#[openapi(
    info(title = "Rust NAS API"),
    paths(
        health,
        auth::status,
        auth::bootstrap,
        auth::login,
        auth::logout,
        auth::me,
        auth::sessions,
        auth::revoke_session,
        auth::revoke_other_sessions,
        auth::change_password,
        users::list,
        users::create,
        users::update,
        users::delete,
        audit::list,
        audit::prune,
        jobs::list,
        jobs::create,
        jobs::get,
        jobs::cancel,
        jobs::events,
        files::list,
        files::preview,
        files::download,
        files::mkdir,
        files::rename,
        files::move_to,
        files::copy,
        files::delete,
        files::trash,
        files::restore,
        files::purge,
        files::upload_start,
        files::upload_chunk,
        files::upload_status,
        files::upload_commit,
        files::upload_cancel,
        metrics::current,
        storage::disks,
        storage::smart,
        storage::mount,
        storage::unmount,
        network::overview,
        network::networkd,
        network::firewall,
        network::services,
        network::preview,
        network::apply,
        network::confirm,
        network::rollback,
        network::transaction,
        shares::list,
        shares::create,
        shares::update,
        shares::delete,
        shares::linux_users,
        shares::create_linux_user,
        shares::set_linux_user_locked,
        shares::delete_linux_user,
        shares::set_samba_password,
        shares::create_linux_group,
        shares::delete_linux_group,
        shares::set_linux_groups,
        shares::get_acl,
        shares::set_acl,
        shares::logs,
        metrics::events,
        system::service_status,
        system::logs,
    ),
    components(
        schemas(
            HealthResponse,
            HealthStatus,
            AuthStatusResponse,
            BootstrapRequest,
            LoginRequest,
            SessionResponse,
            CreateUserRequest,
            UsersResponse,
            UpdateUserRequest,
            SessionInfo,
            SessionsResponse,
            RevokedSessionsResponse,
            ChangePasswordRequest,
            AuditEventSummary,
            AuditResponse,
            PruneAuditRequest,
            PruneAuditResponse,
            AuditOutcome,
            CreateJobRequest,
            JobsResponse,
            JobSummary,
            JobState,
            SystemMetricsResponse,
            nas_protocol::DiskInfo,
            nas_protocol::PartitionInfo,
            nas_protocol::DisksResponse,
            nas_protocol::SmartHealth,
            nas_protocol::MountRequest,
            nas_protocol::MountResponse,
            nas_protocol::ShareSpec,
            nas_protocol::NetworkOverviewResponse,
            nas_protocol::NetworkInterface,
            nas_protocol::NetworkAddress,
            nas_protocol::NetworkRoute,
            nas_protocol::DnsConfig,
            nas_protocol::NetworkConnectionCounts,
            nas_protocol::NetworkdConfigsResponse,
            nas_protocol::NetworkdConfigFile,
            nas_protocol::FirewallResponse,
            nas_protocol::FirewallTable,
            nas_protocol::FirewallChain,
            nas_protocol::NetworkServicesResponse,
            nas_protocol::NetworkServiceState,
            nas_protocol::NetworkCandidateSpec,
            nas_protocol::NetworkCandidatePreviewRequest,
            nas_protocol::NetworkCandidatePreviewResponse,
            nas_protocol::NetworkConfigApplyRequest,
            nas_protocol::NetworkConfigApplyResponse,
            nas_protocol::NetworkConfigConfirmRequest,
            nas_protocol::NetworkConfigConfirmResponse,
            nas_protocol::NetworkConfigRollbackRequest,
            nas_protocol::NetworkConfigRollbackResponse,
            nas_protocol::NetworkTransactionResponse,
            nas_protocol::NetworkTransactionPhase,
            nas_protocol::SystemLogsResponse,
            nas_protocol::SharesResponse,
            nas_protocol::LinuxUserStatus,
            nas_protocol::LinuxUsersResponse,
            nas_protocol::SambaStatusInfo,
            nas_protocol::CreateLinuxUserRequest,
            nas_protocol::SetLinuxUserLockedRequest,
            nas_protocol::SetSambaPasswordRequest,
            nas_protocol::LinuxGroup,
            nas_protocol::SetLinuxGroupsRequest,
            nas_protocol::SambaLogs,
            nas_protocol::ShareAcl,
            nas_protocol::AclPrincipal,
            nas_protocol::SetShareAclRequest,
            FileEntry,
            FilesResponse,
            FileKind,
            ListSort,
            ListOrder,
            PreviewResponse,
            PreviewKind,
            TrashEntry,
            TrashResponse,
            PathRequest,
            RenameRequest,
            TransferRequest,
            UploadStartRequest,
            UploadStartResponse,
            UploadStatusResponse,
            UploadChunkResponse,
            UserSummary,
            UserRole,
            ErrorResponse,
            ErrorDetail,
            ErrorCode,
        )
    ),
    modifiers(&CookieSecurityScheme)
)]
struct ApiDoc;

/// 声明 Cookie 会话的安全方案，供 OpenAPI 客户端了解鉴权方式。
struct CookieSecurityScheme;

impl Modify for CookieSecurityScheme {
    fn modify(&self, openapi: &mut OpenApiSchema) {
        let components = openapi.components.get_or_insert_with(Default::default);
        components.add_security_scheme(
            "cookieAuth",
            SecurityScheme::ApiKey(ApiKey::Cookie(ApiKeyValue::new("nas_session"))),
        );
    }
}

async fn openapi() -> Json<utoipa::openapi::OpenApi> {
    Json(ApiDoc::openapi())
}

#[cfg(test)]
mod tests {
    use axum::{
        body::{Body, to_bytes},
        http::{HeaderValue, Request, StatusCode, header},
    };
    use std::net::SocketAddr;

    use axum::extract::connect_info::MockConnectInfo;
    use nas_protocol::{
        AUTH_BOOTSTRAP_PATH, AUTH_LOGIN_PATH, AUTH_LOGOUT_PATH, AUTH_ME_PATH, AUTH_PASSWORD_PATH,
        AUTH_SESSIONS_PATH, AUTH_STATUS_PATH, EVENTS_PATH, FILE_TRASH_PATH, FILE_UPLOADS_PATH,
        FILES_PATH, FilesResponse, JOB_KIND_DATABASE_OPTIMIZE, JOBS_PATH, SYSTEM_METRICS_PATH,
        SessionsResponse, SystemMetricsResponse, TrashResponse, UploadChunkResponse,
        UploadStartResponse,
    };
    use serde_json::json;
    use sqlx::sqlite::SqlitePoolOptions;
    use tower::ServiceExt;

    use super::*;

    const ADMIN_PASSWORD: &str = "correct-horse-battery";

    async fn app() -> Result<(Router, SqlitePool), Box<dyn std::error::Error>> {
        let database = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await?;
        sqlx::migrate!("../../migrations").run(&database).await?;
        let app = router("0.1.0", database.clone())
            .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
        Ok((app, database))
    }

    async fn app_with_smartctl(
        smartctl: nas_storage::Smartctl,
    ) -> Result<Router, Box<dyn std::error::Error>> {
        let database = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await?;
        sqlx::migrate!("../../migrations").run(&database).await?;
        Ok(router_with_options(
            "0.1.0",
            database,
            None,
            Vec::new(),
            MonitoringOptions::default(),
            None,
            StorageOptions {
                sysfs: nas_storage::Sysfs::default(),
                smartctl,
            },
        )
        .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000)))))
    }

    fn json_request(method: Method, path: &str, body: serde_json::Value) -> Request<Body> {
        Request::builder()
            .method(method)
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .expect("测试请求应可构造")
    }

    fn bootstrap_request(username: &str, password: &str) -> Request<Body> {
        json_request(
            Method::POST,
            AUTH_BOOTSTRAP_PATH,
            json!({ "username": username, "password": password }),
        )
    }

    fn login_request(username: &str, password: &str) -> Request<Body> {
        json_request(
            Method::POST,
            AUTH_LOGIN_PATH,
            json!({ "username": username, "password": password }),
        )
    }

    fn session_cookie(response: &axum::http::Response<Body>) -> String {
        response.headers()[header::SET_COOKIE]
            .to_str()
            .expect("Cookie 应为可见字符")
            .split(';')
            .next()
            .expect("Cookie 应包含键值")
            .to_owned()
    }

    async fn send(app: &Router, request: Request<Body>) -> axum::http::Response<Body> {
        app.clone().oneshot(request).await.expect("请求应完成")
    }

    async fn error_code(response: axum::http::Response<Body>) -> ErrorCode {
        let bytes = to_bytes(response.into_body(), 4096)
            .await
            .expect("错误响应应可读取");
        serde_json::from_slice::<ErrorResponse>(&bytes)
            .expect("错误响应应为 JSON")
            .error
            .code
    }

    #[test]
    fn forwarded_for_uses_only_trusted_proxies() {
        let trusted: Vec<ipnet::IpNet> = vec![
            "127.0.0.1/32".parse().expect("测试地址应有效"),
            "10.0.0.0/24".parse().expect("测试网段应有效"),
        ];
        let local = SocketAddr::from(([127, 0, 0, 1], 40000));
        let mut headers = HeaderMap::new();
        assert_eq!(resolve_client_ip(local, &headers, &trusted), local.ip());

        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("203.0.113.7, 10.0.0.5"),
        );
        assert_eq!(
            resolve_client_ip(local, &headers, &trusted),
            IpAddr::from([203, 0, 113, 7])
        );

        headers.insert("x-forwarded-for", HeaderValue::from_static("not-an-ip"));
        assert_eq!(resolve_client_ip(local, &headers, &trusted), local.ip());

        headers.insert("x-forwarded-for", HeaderValue::from_static("203.0.113.7"));
        let untrusted = SocketAddr::from(([192, 168, 1, 10], 1234));
        assert_eq!(
            resolve_client_ip(untrusted, &headers, &trusted),
            untrusted.ip(),
            "非可信直连必须忽略 X-Forwarded-For"
        );
    }

    #[tokio::test]
    async fn forwarded_for_applies_to_sessions_and_audit() -> Result<(), Box<dyn std::error::Error>>
    {
        let database = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await?;
        sqlx::migrate!("../../migrations").run(&database).await?;
        let app = router_with_privd(
            "0.1.0",
            database.clone(),
            None,
            vec!["127.0.0.1/32".parse()?],
            None,
        )
        .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));

        let mut request = bootstrap_request("admin", ADMIN_PASSWORD);
        request
            .headers_mut()
            .insert("x-forwarded-for", HeaderValue::from_static("203.0.113.7"));
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let cookie = session_cookie(&response);

        let request = Request::get(AUTH_SESSIONS_PATH)
            .header(header::COOKIE, &cookie)
            .body(Body::empty())?;
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let sessions: SessionsResponse =
            serde_json::from_slice(&to_bytes(response.into_body(), 16384).await?)?;
        assert!(
            sessions
                .sessions
                .iter()
                .any(|session| session.source_ip.as_deref() == Some("203.0.113.7"))
        );

        let audit: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM audit_events \
             WHERE action = 'auth.bootstrap' AND source_ip = '203.0.113.7'",
        )
        .fetch_one(&database)
        .await?;
        assert_eq!(audit.0, 1);
        Ok(())
    }

    #[tokio::test]
    async fn health_and_openapi_expose_auth_contract() -> Result<(), Box<dyn std::error::Error>> {
        let database = SqlitePool::connect("sqlite::memory:").await?;
        let app = router("0.1.0", database);
        let response = app
            .clone()
            .oneshot(Request::get(HEALTH_PATH).body(Body::empty())?)
            .await?;
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = to_bytes(response.into_body(), 4096).await?;
        assert_eq!(
            serde_json::from_slice::<HealthResponse>(&bytes)?,
            HealthResponse {
                status: HealthStatus::Ok,
                version: "0.1.0".to_owned(),
            }
        );

        let response = app
            .oneshot(Request::get(OPENAPI_PATH).body(Body::empty())?)
            .await?;
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = to_bytes(response.into_body(), 131072).await?;
        let schema: serde_json::Value = serde_json::from_slice(&bytes)?;
        assert!(schema["paths"][HEALTH_PATH]["get"]["responses"]["200"].is_object());
        assert!(schema["paths"][AUTH_BOOTSTRAP_PATH]["post"].is_object());
        assert!(schema["paths"][AUTH_ME_PATH]["get"]["security"].is_array());
        assert!(schema["components"]["securitySchemes"]["cookieAuth"].is_object());
        assert!(schema["components"]["schemas"]["SessionResponse"].is_object());
        Ok(())
    }

    #[tokio::test]
    async fn bootstrap_creates_admin_and_session_lifecycle_works()
    -> Result<(), Box<dyn std::error::Error>> {
        let (app, database) = app().await?;

        let response = send(&app, Request::get(AUTH_STATUS_PATH).body(Body::empty())?).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(
            !serde_json::from_slice::<AuthStatusResponse>(
                &to_bytes(response.into_body(), 4096).await?
            )?
            .initialized
        );

        let response = send(&app, bootstrap_request("admin", ADMIN_PASSWORD)).await;
        assert_eq!(response.status(), StatusCode::OK);
        let cookie_header = response.headers()[header::SET_COOKIE].to_str()?.to_owned();
        assert!(cookie_header.contains("HttpOnly"));
        assert!(cookie_header.contains("SameSite=Strict"));
        assert!(!cookie_header.contains("Secure"));
        let cookie = session_cookie(&response);
        let body: SessionResponse =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await?)?;
        assert_eq!(body.user.username, "admin");
        assert_eq!(body.user.role, UserRole::Admin);
        assert!(body.expires_at > 0);

        let response = send(&app, Request::get(AUTH_STATUS_PATH).body(Body::empty())?).await;
        assert!(
            serde_json::from_slice::<AuthStatusResponse>(
                &to_bytes(response.into_body(), 4096).await?
            )?
            .initialized
        );

        let response = send(&app, bootstrap_request("second", ADMIN_PASSWORD)).await;
        assert_eq!(response.status(), StatusCode::CONFLICT);
        assert_eq!(error_code(response).await, ErrorCode::Conflict);

        let response = send(&app, Request::get(AUTH_ME_PATH).body(Body::empty())?).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(error_code(response).await, ErrorCode::Unauthorized);

        let request = Request::get(AUTH_ME_PATH)
            .header(header::COOKIE, &cookie)
            .body(Body::empty())?;
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body: SessionResponse =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await?)?;
        assert_eq!(body.user.username, "admin");

        let request = Request::post(AUTH_LOGOUT_PATH)
            .header(header::COOKIE, &cookie)
            .body(Body::empty())?;
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert!(
            response.headers()[header::SET_COOKIE]
                .to_str()?
                .contains("Max-Age=0")
        );

        let request = Request::get(AUTH_ME_PATH)
            .header(header::COOKIE, &cookie)
            .body(Body::empty())?;
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

        let (password_hash,): (String,) =
            sqlx::query_as("SELECT password_hash FROM users WHERE username = 'admin'")
                .fetch_one(&database)
                .await?;
        assert!(password_hash.starts_with("$argon2id$"));
        assert!(!password_hash.contains(ADMIN_PASSWORD));
        Ok(())
    }

    #[tokio::test]
    async fn login_verifies_password_and_rate_limits_repeated_failures()
    -> Result<(), Box<dyn std::error::Error>> {
        let (app, _database) = app().await?;
        let response = send(&app, login_request("admin", ADMIN_PASSWORD)).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

        let response = send(&app, bootstrap_request("admin", ADMIN_PASSWORD)).await;
        assert_eq!(response.status(), StatusCode::OK);

        let response = send(&app, login_request("admin", "wrong-password-1")).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(error_code(response).await, ErrorCode::Unauthorized);

        let response = send(&app, login_request("ADMIN", ADMIN_PASSWORD)).await;
        assert_eq!(response.status(), StatusCode::OK);
        let cookie = session_cookie(&response);

        let request = Request::get(AUTH_ME_PATH)
            .header(header::COOKIE, &cookie)
            .body(Body::empty())?;
        assert_eq!(send(&app, request).await.status(), StatusCode::OK);

        for _ in 0..5 {
            let response = send(&app, login_request("admin", "wrong-password-1")).await;
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        }
        let response = send(&app, login_request("admin", ADMIN_PASSWORD)).await;
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(response.headers().contains_key(header::RETRY_AFTER));
        assert_eq!(error_code(response).await, ErrorCode::RateLimited);
        Ok(())
    }

    #[tokio::test]
    async fn expired_session_requires_a_new_login() -> Result<(), Box<dyn std::error::Error>> {
        let (app, database) = app().await?;
        let response = send(&app, bootstrap_request("admin", ADMIN_PASSWORD)).await;
        let cookie = session_cookie(&response);
        sqlx::query("UPDATE sessions SET expires_at = 0")
            .execute(&database)
            .await?;
        let request = Request::get(AUTH_ME_PATH)
            .header(header::COOKIE, &cookie)
            .body(Body::empty())?;
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let remaining: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sessions")
            .fetch_one(&database)
            .await?;
        assert_eq!(remaining, 0);
        Ok(())
    }

    #[tokio::test]
    async fn cross_origin_writes_are_rejected() -> Result<(), Box<dyn std::error::Error>> {
        let (app, _database) = app().await?;
        let request = Request::post(AUTH_LOGIN_PATH)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::HOST, "nas.local:8080")
            .header(header::ORIGIN, "http://evil.example")
            .body(Body::from(
                json!({ "username": "admin", "password": "whatever-long" }).to_string(),
            ))?;
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert_eq!(error_code(response).await, ErrorCode::Forbidden);

        let request = Request::post(AUTH_LOGIN_PATH)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::HOST, "nas.local:8080")
            .header(header::ORIGIN, "null")
            .body(Body::from(
                json!({ "username": "admin", "password": "whatever-long" }).to_string(),
            ))?;
        assert_eq!(send(&app, request).await.status(), StatusCode::FORBIDDEN);

        let request = Request::post(AUTH_LOGIN_PATH)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::HOST, "nas.local:8080")
            .header(header::ORIGIN, "http://nas.local:8080")
            .body(Body::from(
                json!({ "username": "admin", "password": "whatever-long" }).to_string(),
            ))?;
        assert_eq!(send(&app, request).await.status(), StatusCode::UNAUTHORIZED);

        let request = Request::get(AUTH_STATUS_PATH)
            .header(header::ORIGIN, "http://evil.example")
            .body(Body::empty())?;
        assert_eq!(send(&app, request).await.status(), StatusCode::OK);
        Ok(())
    }

    #[tokio::test]
    async fn bootstrap_validates_username_and_password() -> Result<(), Box<dyn std::error::Error>> {
        let (app, _database) = app().await?;
        let long_username = "汉".repeat(33);
        for (username, password) in [
            ("ab", ADMIN_PASSWORD),
            ("李", ADMIN_PASSWORD),
            ("_管理员", ADMIN_PASSWORD),
            ("张 三", ADMIN_PASSWORD),
            ("张\u{200b}三", ADMIN_PASSWORD),
            ("管理员🙂", ADMIN_PASSWORD),
            ("李/小龙", ADMIN_PASSWORD),
            (long_username.as_str(), ADMIN_PASSWORD),
            ("admin", ""),
            ("admin", "          "),
        ] {
            let response = send(&app, bootstrap_request(username, password)).await;
            assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
            assert_eq!(error_code(response).await, ErrorCode::Validation);
        }
        let response = send(&app, bootstrap_request("nas-admin", "字")).await;
        assert_eq!(response.status(), StatusCode::OK);
        let response = send(&app, login_request("nas-admin", "字")).await;
        assert_eq!(response.status(), StatusCode::OK);
        Ok(())
    }

    #[tokio::test]
    async fn unavailable_database_returns_503() -> Result<(), Box<dyn std::error::Error>> {
        let database = SqlitePool::connect("sqlite::memory:").await?;
        let app = router("0.1.0", database.clone());
        database.close().await;
        let response = app
            .oneshot(Request::get(HEALTH_PATH).body(Body::empty())?)
            .await?;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let bytes = to_bytes(response.into_body(), 4096).await?;
        let error: ErrorResponse = serde_json::from_slice(&bytes)?;
        assert_eq!(error.error.code, ErrorCode::ServiceUnavailable);
        Ok(())
    }

    #[tokio::test]
    async fn unknown_api_and_wrong_method_return_json() -> Result<(), Box<dyn std::error::Error>> {
        let database = SqlitePool::connect("sqlite::memory:").await?;
        let app = router("0.1.0", database);
        let cases = [
            (
                Request::get("/api/v1/unknown"),
                StatusCode::NOT_FOUND,
                ErrorCode::NotFound,
            ),
            (
                Request::post(HEALTH_PATH),
                StatusCode::METHOD_NOT_ALLOWED,
                ErrorCode::MethodNotAllowed,
            ),
        ];
        for (request, status, code) in cases {
            let response = app.clone().oneshot(request.body(Body::empty())?).await?;
            assert_eq!(response.status(), status);
            let bytes = to_bytes(response.into_body(), 4096).await?;
            assert_eq!(
                serde_json::from_slice::<ErrorResponse>(&bytes)?.error.code,
                code
            );
        }
        Ok(())
    }

    fn authed_json_request(
        method: Method,
        path: &str,
        cookie: &str,
        body: serde_json::Value,
    ) -> Request<Body> {
        Request::builder()
            .method(method)
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::COOKIE, cookie)
            .body(Body::from(body.to_string()))
            .expect("测试请求应可构造")
    }

    #[tokio::test]
    async fn chinese_usernames_work_for_web_accounts() -> Result<(), Box<dyn std::error::Error>> {
        let (app, _database) = app().await?;
        let response = send(&app, bootstrap_request(" 张三 ", ADMIN_PASSWORD)).await;
        assert_eq!(response.status(), StatusCode::OK);

        let response = send(&app, login_request("张三", ADMIN_PASSWORD)).await;
        assert_eq!(response.status(), StatusCode::OK);
        let admin_cookie = session_cookie(&response);
        let admin: SessionResponse =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await?)?;
        assert_eq!(admin.user.username, "张三");
        assert_eq!(admin.user.role, UserRole::Admin);

        let request = authed_json_request(
            Method::POST,
            USERS_PATH,
            &admin_cookie,
            json!({"username": "李四", "password": ADMIN_PASSWORD, "role": "user"}),
        );
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let user: UserSummary =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await?)?;
        assert_eq!(user.username, "李四");
        assert_eq!(user.role, UserRole::User);

        let response = send(&app, login_request("李四", ADMIN_PASSWORD)).await;
        assert_eq!(response.status(), StatusCode::OK);
        let session: SessionResponse =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await?)?;
        assert_eq!(session.user, user);
        Ok(())
    }

    #[tokio::test]
    async fn role_based_access_is_enforced() -> Result<(), Box<dyn std::error::Error>> {
        let (app, _database) = app().await?;
        let anonymous_create = json_request(
            Method::POST,
            USERS_PATH,
            json!({ "username": "reader", "password": "readonly-pass-123", "role": "readonly" }),
        );
        assert_eq!(
            send(&app, anonymous_create).await.status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            send(&app, Request::get(USERS_PATH).body(Body::empty())?)
                .await
                .status(),
            StatusCode::UNAUTHORIZED
        );

        let response = send(&app, bootstrap_request("admin", ADMIN_PASSWORD)).await;
        let admin_cookie = session_cookie(&response);

        let request = authed_json_request(
            Method::POST,
            USERS_PATH,
            &admin_cookie,
            json!({ "username": "reader", "password": "readonly-pass-123", "role": "readonly" }),
        );
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let created: UserSummary =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await?)?;
        assert_eq!(created.role, UserRole::Readonly);

        let request = authed_json_request(
            Method::POST,
            USERS_PATH,
            &admin_cookie,
            json!({ "username": "reader", "password": "readonly-pass-123", "role": "readonly" }),
        );
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::CONFLICT);

        let request = authed_json_request(
            Method::POST,
            USERS_PATH,
            &admin_cookie,
            json!({ "username": "operator", "password": "operator-pass-123", "role": "user" }),
        );
        assert_eq!(send(&app, request).await.status(), StatusCode::OK);

        let request = Request::get(USERS_PATH)
            .header(header::COOKIE, &admin_cookie)
            .body(Body::empty())?;
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let users: UsersResponse =
            serde_json::from_slice(&to_bytes(response.into_body(), 8192).await?)?;
        assert_eq!(users.users.len(), 3);

        let response = send(&app, login_request("reader", "readonly-pass-123")).await;
        assert_eq!(response.status(), StatusCode::OK);
        let reader_cookie = session_cookie(&response);
        let request = Request::get(USERS_PATH)
            .header(header::COOKIE, &reader_cookie)
            .body(Body::empty())?;
        assert_eq!(send(&app, request).await.status(), StatusCode::FORBIDDEN);
        let request = authed_json_request(
            Method::POST,
            USERS_PATH,
            &reader_cookie,
            json!({ "username": "intruder", "password": "intruder-pass-123", "role": "admin" }),
        );
        assert_eq!(send(&app, request).await.status(), StatusCode::FORBIDDEN);

        let response = send(&app, login_request("operator", "operator-pass-123")).await;
        assert_eq!(response.status(), StatusCode::OK);
        let operator_cookie = session_cookie(&response);
        let request = authed_json_request(
            Method::POST,
            USERS_PATH,
            &operator_cookie,
            json!({ "username": "intruder", "password": "intruder-pass-123", "role": "admin" }),
        );
        assert_eq!(send(&app, request).await.status(), StatusCode::FORBIDDEN);
        Ok(())
    }

    #[tokio::test]
    async fn audit_records_track_operations_and_stay_admin_only()
    -> Result<(), Box<dyn std::error::Error>> {
        let (app, _database) = app().await?;
        let response = send(&app, bootstrap_request("admin", ADMIN_PASSWORD)).await;
        let admin_cookie = session_cookie(&response);

        let request = authed_json_request(
            Method::POST,
            USERS_PATH,
            &admin_cookie,
            json!({ "username": "reader", "password": "readonly-pass-123", "role": "readonly" }),
        );
        assert_eq!(send(&app, request).await.status(), StatusCode::OK);

        let response = send(&app, login_request("admin", "wrong-password-1")).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

        let response = send(&app, login_request("admin", ADMIN_PASSWORD)).await;
        assert_eq!(response.status(), StatusCode::OK);
        let login_cookie = session_cookie(&response);
        let request = Request::post(AUTH_LOGOUT_PATH)
            .header(header::COOKIE, &login_cookie)
            .body(Body::empty())?;
        assert_eq!(send(&app, request).await.status(), StatusCode::NO_CONTENT);

        let request = Request::get(AUDIT_PATH)
            .header(header::COOKIE, &admin_cookie)
            .body(Body::empty())?;
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), 32768).await?;
        let text = String::from_utf8(body.to_vec())?;
        assert!(!text.contains(ADMIN_PASSWORD));
        assert!(!text.contains("wrong-password"));
        let audit: AuditResponse = serde_json::from_slice(&body)?;
        let actions: Vec<&str> = audit
            .events
            .iter()
            .map(|event| event.action.as_str())
            .collect();
        for expected in ["auth.bootstrap", "user.create", "auth.login", "auth.logout"] {
            assert!(actions.contains(&expected), "缺少 {expected}");
        }
        assert!(
            audit
                .events
                .iter()
                .any(|event| event.action == "auth.login" && event.outcome == AuditOutcome::Failure)
        );
        assert!(
            audit
                .events
                .iter()
                .any(|event| event.action == "auth.logout")
        );

        let request = Request::get(format!("{AUDIT_PATH}?limit=2"))
            .header(header::COOKIE, &admin_cookie)
            .body(Body::empty())?;
        let response = send(&app, request).await;
        let page: AuditResponse =
            serde_json::from_slice(&to_bytes(response.into_body(), 8192).await?)?;
        assert_eq!(page.events.len(), 2);
        assert!(page.next_before.is_some());

        let response = send(&app, login_request("reader", "readonly-pass-123")).await;
        let reader_cookie = session_cookie(&response);
        let request = Request::get(AUDIT_PATH)
            .header(header::COOKIE, &reader_cookie)
            .body(Body::empty())?;
        assert_eq!(send(&app, request).await.status(), StatusCode::FORBIDDEN);
        Ok(())
    }

    #[tokio::test]
    async fn jobs_run_real_maintenance_and_stream_events() -> Result<(), Box<dyn std::error::Error>>
    {
        use tokio_stream::StreamExt;

        let (app, _database) = app().await?;
        assert_eq!(
            send(&app, Request::get(JOBS_PATH).body(Body::empty())?)
                .await
                .status(),
            StatusCode::UNAUTHORIZED
        );
        let response = send(&app, bootstrap_request("admin", ADMIN_PASSWORD)).await;
        let admin_cookie = session_cookie(&response);

        let request = authed_json_request(
            Method::POST,
            JOBS_PATH,
            &admin_cookie,
            json!({ "kind": "shell.exec" }),
        );
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(error_code(response).await, ErrorCode::Validation);

        let sse_request = Request::get(EVENTS_PATH)
            .header(header::COOKIE, &admin_cookie)
            .body(Body::empty())?;
        let sse_response = send(&app, sse_request).await;
        assert_eq!(sse_response.status(), StatusCode::OK);
        assert!(
            sse_response.headers()[header::CONTENT_TYPE]
                .to_str()?
                .starts_with("text/event-stream")
        );
        let mut stream = sse_response.into_body().into_data_stream();

        let request = authed_json_request(
            Method::POST,
            JOBS_PATH,
            &admin_cookie,
            json!({ "kind": JOB_KIND_DATABASE_OPTIMIZE }),
        );
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let created: JobSummary =
            serde_json::from_slice(&to_bytes(response.into_body(), 8192).await?)?;
        assert_eq!(created.state, JobState::Queued);

        let chunk = tokio::time::timeout(Duration::from_secs(3), stream.next())
            .await?
            .expect("应收到 SSE 数据块")?;
        let text = String::from_utf8_lossy(&chunk);
        assert!(text.contains("event: job"), "实际事件：{text}");
        assert!(text.contains("database.optimize"));

        let mut job = created;
        for _ in 0..200 {
            if matches!(
                job.state,
                JobState::Succeeded | JobState::Failed | JobState::Cancelled
            ) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
            let request = Request::get(format!("{JOBS_PATH}/{}", job.id))
                .header(header::COOKIE, &admin_cookie)
                .body(Body::empty())?;
            let response = send(&app, request).await;
            assert_eq!(response.status(), StatusCode::OK);
            job = serde_json::from_slice(&to_bytes(response.into_body(), 8192).await?)?;
        }
        assert_eq!(job.state, JobState::Succeeded);
        assert_eq!(job.progress, 100);
        assert!(job.finished_at.is_some());

        let request = Request::post(format!("{JOBS_PATH}/{}/cancel", job.id))
            .header(header::COOKIE, &admin_cookie)
            .body(Body::empty())?;
        assert_eq!(send(&app, request).await.status(), StatusCode::CONFLICT);

        let request = Request::get(JOBS_PATH)
            .header(header::COOKIE, &admin_cookie)
            .body(Body::empty())?;
        let response = send(&app, request).await;
        let jobs: JobsResponse =
            serde_json::from_slice(&to_bytes(response.into_body(), 16384).await?)?;
        assert!(jobs.jobs.iter().any(|item| item.id == job.id));
        Ok(())
    }

    #[tokio::test]
    async fn audit_retention_prunes_only_old_events() -> Result<(), Box<dyn std::error::Error>> {
        let (_app, database) = app().await?;
        let now = crate::auth::session::unix_now();
        for occurred_at in [now - 100 * 86_400, now - 10 * 86_400] {
            sqlx::query(
                "INSERT INTO audit_events (occurred_at, actor_name, action, outcome) \
                 VALUES (?1, 'system', 'test.retention', 'success')",
            )
            .bind(occurred_at)
            .execute(&database)
            .await?;
        }
        assert_eq!(prune_audit_events(&database, 90).await?, 1);
        let remaining: (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM audit_events WHERE action = 'test.retention'")
                .fetch_one(&database)
                .await?;
        assert_eq!(remaining.0, 1);
        let fresh: (i64,) =
            sqlx::query_as("SELECT occurred_at FROM audit_events WHERE action = 'test.retention'")
                .fetch_one(&database)
                .await?;
        assert_eq!(fresh.0, now - 10 * 86_400);
        Ok(())
    }

    #[tokio::test]
    async fn startup_marks_interrupted_jobs_as_failed() -> Result<(), Box<dyn std::error::Error>> {
        let (_app, database) = app().await?;
        for (id, state, progress) in [
            ("job-running", "running", 40),
            ("job-queued", "queued", 0),
            ("job-done", "succeeded", 100),
        ] {
            sqlx::query(
                "INSERT INTO jobs (id, kind, state, progress, created_at) \
                 VALUES (?1, ?2, ?3, ?4, 1700000000)",
            )
            .bind(id)
            .bind(JOB_KIND_DATABASE_OPTIMIZE)
            .bind(state)
            .bind(progress)
            .execute(&database)
            .await?;
        }
        assert_eq!(recover_interrupted_jobs(&database).await?, 2);

        let rows: Vec<(String, String, Option<String>, Option<i64>)> = sqlx::query_as(
            "SELECT id, state, error, finished_at FROM jobs \
             WHERE id IN ('job-running', 'job-queued') ORDER BY id",
        )
        .fetch_all(&database)
        .await?;
        assert_eq!(rows.len(), 2);
        for (id, state, error, finished_at) in rows {
            assert_eq!(state, "failed", "{id} 应标记为失败");
            assert!(error.unwrap_or_default().contains("服务重启"));
            assert!(finished_at.is_some());
        }

        let done: (String, Option<String>) =
            sqlx::query_as("SELECT state, error FROM jobs WHERE id = 'job-done'")
                .fetch_one(&database)
                .await?;
        assert_eq!(done.0, "succeeded");
        assert!(done.1.is_none());

        let audit: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM audit_events WHERE action = 'job.recover' AND actor_name = 'system'",
        )
        .fetch_one(&database)
        .await?;
        assert_eq!(audit.0, 1);

        assert_eq!(recover_interrupted_jobs(&database).await?, 0);
        Ok(())
    }

    #[tokio::test]
    async fn metrics_require_session_and_report_real_proc_values()
    -> Result<(), Box<dyn std::error::Error>> {
        let (app, _database) = app().await?;
        assert_eq!(
            send(&app, Request::get(SYSTEM_METRICS_PATH).body(Body::empty())?)
                .await
                .status(),
            StatusCode::UNAUTHORIZED
        );
        let response = send(&app, bootstrap_request("admin", ADMIN_PASSWORD)).await;
        let admin_cookie = session_cookie(&response);

        let fetch = |cookie: &str| -> Result<Request<Body>, axum::http::Error> {
            Request::get(SYSTEM_METRICS_PATH)
                .header(header::COOKIE, cookie)
                .body(Body::empty())
        };
        let response = send(&app, fetch(&admin_cookie)?).await;
        assert_eq!(response.status(), StatusCode::OK);
        let first: SystemMetricsResponse =
            serde_json::from_slice(&to_bytes(response.into_body(), 8192).await?)?;
        assert!(!first.host_name.is_empty());
        assert!(!first.kernel_version.is_empty());
        assert!(first.cpu_cores >= 1);
        assert!(first.memory_total_bytes > 0);
        assert!(first.memory_used_bytes <= first.memory_total_bytes);
        assert!(first.swap_used_bytes <= first.swap_total_bytes);
        assert!(first.load_one >= 0.0 && first.load_five >= 0.0 && first.load_fifteen >= 0.0);
        assert!(first.collected_at > 0);
        assert!(
            first
                .cpu_usage_percent
                .is_some_and(|usage| (0.0..=100.0).contains(&usage))
        );

        let response = send(&app, fetch(&admin_cookie)?).await;
        assert_eq!(response.status(), StatusCode::OK);
        let second: SystemMetricsResponse =
            serde_json::from_slice(&to_bytes(response.into_body(), 8192).await?)?;
        assert_eq!(second, first, "短时间内应返回同一份缓存");
        Ok(())
    }

    async fn app_with_root(
        directory: &std::path::Path,
    ) -> Result<Router, Box<dyn std::error::Error>> {
        let database = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await?;
        sqlx::migrate!("../../migrations").run(&database).await?;
        Ok(router_with_monitoring(
            "0.1.0",
            database,
            None,
            Vec::new(),
            MonitoringOptions::default(),
            Some(Root::new(directory)?),
        )
        .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 0)))))
    }

    fn put_chunk(cookie: &str, id: &str, offset: u64, body: &'static str) -> Request<Body> {
        Request::builder()
            .method(Method::PUT)
            .uri(format!("{FILE_UPLOADS_PATH}/{id}?offset={offset}"))
            .header(header::COOKIE, cookie)
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .body(Body::from(body))
            .expect("构造上传请求")
    }

    #[tokio::test]
    async fn files_require_session_and_block_traversal_and_readonly_writes()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        std::fs::write(directory.path().join("notes.txt"), b"hello")?;
        let app = app_with_root(directory.path()).await?;

        assert_eq!(
            send(&app, Request::get(FILES_PATH).body(Body::empty())?)
                .await
                .status(),
            StatusCode::UNAUTHORIZED
        );
        let response = send(&app, bootstrap_request("admin", ADMIN_PASSWORD)).await;
        let admin_cookie = session_cookie(&response);
        let request = Request::get(FILES_PATH)
            .header(header::COOKIE, &admin_cookie)
            .body(Body::empty())?;
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let listing: FilesResponse =
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await?)?;
        assert!(
            listing
                .entries
                .iter()
                .any(|entry| entry.name == "notes.txt")
        );

        let request = Request::get("/api/v1/files?path=..")
            .header(header::COOKIE, &admin_cookie)
            .body(Body::empty())?;
        assert_eq!(
            send(&app, request).await.status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );

        let request = authed_json_request(
            Method::POST,
            USERS_PATH,
            &admin_cookie,
            json!({"username": "reader", "password": "r", "role": "readonly"}),
        );
        assert_eq!(send(&app, request).await.status(), StatusCode::OK);
        let response = send(&app, login_request("reader", "r")).await;
        let reader_cookie = session_cookie(&response);
        let request = authed_json_request(
            Method::POST,
            FILES_PATH,
            &reader_cookie,
            json!({"path": "dir"}),
        );
        assert_eq!(send(&app, request).await.status(), StatusCode::FORBIDDEN);
        let request = Request::get(FILES_PATH)
            .header(header::COOKIE, &reader_cookie)
            .body(Body::empty())?;
        assert_eq!(send(&app, request).await.status(), StatusCode::OK);
        Ok(())
    }

    #[tokio::test]
    async fn chunked_upload_is_atomic_and_cancel_cleans_the_temp_file()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let app = app_with_root(directory.path()).await?;
        let response = send(&app, bootstrap_request("admin", ADMIN_PASSWORD)).await;
        let cookie = session_cookie(&response);

        let request = authed_json_request(
            Method::POST,
            FILE_UPLOADS_PATH,
            &cookie,
            json!({"path": "plan.txt"}),
        );
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let started: UploadStartResponse =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await?)?;
        assert_eq!(started.received, 0);
        assert!(!directory.path().join("plan.txt").exists());

        let response = send(&app, put_chunk(&cookie, &started.id, 0, "hello ")).await;
        assert_eq!(response.status(), StatusCode::OK);
        let response = send(&app, put_chunk(&cookie, &started.id, 6, "world")).await;
        let chunk: UploadChunkResponse =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await?)?;
        assert_eq!(chunk.received, 11);
        // 偏移不连续时拒绝，避免内容错位。
        assert_eq!(
            send(&app, put_chunk(&cookie, &started.id, 3, "x"))
                .await
                .status(),
            StatusCode::CONFLICT
        );
        assert!(
            !directory.path().join("plan.txt").exists(),
            "提交前不能出现目标文件"
        );

        let request = Request::post(format!("{FILE_UPLOADS_PATH}/{}/commit", started.id))
            .header(header::COOKIE, &cookie)
            .body(Body::empty())?;
        assert_eq!(send(&app, request).await.status(), StatusCode::OK);
        assert_eq!(
            std::fs::read(directory.path().join("plan.txt"))?,
            b"hello world"
        );
        let uploads = directory.path().join(".nas-uploads");
        assert_eq!(
            std::fs::read_dir(&uploads)?.count(),
            0,
            "提交后临时文件应被移走"
        );

        let request = authed_json_request(
            Method::POST,
            FILE_UPLOADS_PATH,
            &cookie,
            json!({"path": "cancel.bin"}),
        );
        let response = send(&app, request).await;
        let started: UploadStartResponse =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await?)?;
        send(&app, put_chunk(&cookie, &started.id, 0, "partial")).await;
        let request = Request::delete(format!("{FILE_UPLOADS_PATH}/{}", started.id))
            .header(header::COOKIE, &cookie)
            .body(Body::empty())?;
        assert_eq!(send(&app, request).await.status(), StatusCode::NO_CONTENT);
        assert!(!directory.path().join("cancel.bin").exists());
        assert_eq!(
            std::fs::read_dir(&uploads)?.count(),
            0,
            "取消后临时文件应删除"
        );
        Ok(())
    }

    #[tokio::test]
    async fn delete_moves_to_trash_and_download_streams_the_file()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        std::fs::write(directory.path().join("report.md"), b"# report")?;
        let app = app_with_root(directory.path()).await?;
        let response = send(&app, bootstrap_request("admin", ADMIN_PASSWORD)).await;
        let cookie = session_cookie(&response);

        let request = Request::get("/api/v1/files/download?path=report.md")
            .header(header::COOKIE, &cookie)
            .body(Body::empty())?;
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(
            response.headers()[header::CONTENT_DISPOSITION]
                .to_str()?
                .contains("report.md")
        );
        assert_eq!(
            &to_bytes(response.into_body(), 4096).await?[..],
            b"# report"
        );

        let request = Request::delete("/api/v1/files?path=report.md")
            .header(header::COOKIE, &cookie)
            .body(Body::empty())?;
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let trashed: nas_protocol::TrashEntry =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await?)?;
        assert!(!directory.path().join("report.md").exists());

        let request = Request::get(FILE_TRASH_PATH)
            .header(header::COOKIE, &cookie)
            .body(Body::empty())?;
        let response = send(&app, request).await;
        let trash: TrashResponse =
            serde_json::from_slice(&to_bytes(response.into_body(), 8192).await?)?;
        assert_eq!(trash.entries.len(), 1);
        assert_eq!(trash.entries[0].id, trashed.id);

        let request = authed_json_request(
            Method::POST,
            "/api/v1/files/trash/restore",
            &cookie,
            json!({"path": trashed.id}),
        );
        assert_eq!(send(&app, request).await.status(), StatusCode::OK);
        assert_eq!(
            std::fs::read(directory.path().join("report.md"))?,
            b"# report"
        );
        Ok(())
    }

    #[tokio::test]
    async fn storage_disks_require_session_and_reject_invalid_device_names()
    -> Result<(), Box<dyn std::error::Error>> {
        let (app, _database) = app().await?;
        assert_eq!(
            send(
                &app,
                Request::get(nas_protocol::STORAGE_DISKS_PATH).body(Body::empty())?
            )
            .await
            .status(),
            StatusCode::UNAUTHORIZED
        );
        let response = send(&app, bootstrap_request("admin", ADMIN_PASSWORD)).await;
        let cookie = session_cookie(&response);
        let request = Request::get(nas_protocol::STORAGE_DISKS_PATH)
            .header(header::COOKIE, &cookie)
            .body(Body::empty())?;
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let listing: nas_protocol::DisksResponse =
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await?)?;
        assert!(!listing.disks.is_empty(), "本机应至少有一个块设备");
        assert!(listing.disks.iter().all(|disk| disk.size_bytes > 0));
        assert!(
            listing.disks.iter().any(|disk| disk
                .partitions
                .iter()
                .any(|part| part.mount_point.is_some())),
            "应有已挂载的分区"
        );

        for name in ["SDA", "../etc", "sda;reboot"] {
            let request = Request::get(format!("/api/v1/storage/disks/{name}/smart"))
                .header(header::COOKIE, &cookie)
                .body(Body::empty())?;
            let status = send(&app, request).await.status();
            assert!(
                status == StatusCode::UNPROCESSABLE_ENTITY || status == StatusCode::NOT_FOUND,
                "{name} -> {status}"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn storage_smart_uses_real_device_when_available()
    -> Result<(), Box<dyn std::error::Error>> {
        // 真实设备只在 NAS 上存在；其他环境跳过并说明，不伪造健康数据。
        if !std::path::Path::new("/usr/bin/smartctl").exists()
            || !std::path::Path::new("/dev/sda").exists()
        {
            eprintln!("跳过：本机缺少 /usr/bin/smartctl 或 /dev/sda");
            return Ok(());
        }
        let (app, _database) = app().await?;
        let response = send(&app, bootstrap_request("admin", ADMIN_PASSWORD)).await;
        let cookie = session_cookie(&response);
        let request = Request::get("/api/v1/storage/disks/sda/smart")
            .header(header::COOKIE, &cookie)
            .body(Body::empty())?;
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let health: nas_protocol::SmartHealth =
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await?)?;
        assert_eq!(health.device, "sda");
        assert!(
            health.passed.is_some() || health.message.is_some(),
            "应给出健康结论或权限说明：{health:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn storage_smart_timeout_maps_to_503() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let script = directory.path().join("slow-smartctl");
        std::fs::write(&script, "#!/bin/sh\nsleep 30\n")?;
        let mut permissions = std::fs::metadata(&script)?.permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o700);
        std::fs::set_permissions(&script, permissions)?;
        let app = app_with_smartctl(nas_storage::Smartctl::new(
            &script,
            Duration::from_millis(200),
        ))
        .await?;
        let response = send(&app, bootstrap_request("admin", ADMIN_PASSWORD)).await;
        let cookie = session_cookie(&response);
        let started = std::time::Instant::now();
        let request = Request::get("/api/v1/storage/disks/sda/smart")
            .header(header::COOKIE, &cookie)
            .body(Body::empty())?;
        assert_eq!(
            send(&app, request).await.status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert!(started.elapsed() < Duration::from_secs(5));
        Ok(())
    }

    #[tokio::test]
    async fn storage_mount_requires_admin_confirmation_and_privd()
    -> Result<(), Box<dyn std::error::Error>> {
        let (app, _database) = app().await?;
        let response = send(&app, bootstrap_request("admin", ADMIN_PASSWORD)).await;
        let admin_cookie = session_cookie(&response);
        let request = authed_json_request(
            Method::POST,
            USERS_PATH,
            &admin_cookie,
            json!({ "username": "reader", "password": "readonly-pass-123", "role": "readonly" }),
        );
        assert_eq!(send(&app, request).await.status(), StatusCode::OK);
        let response = send(&app, login_request("reader", "readonly-pass-123")).await;
        let reader_cookie = session_cookie(&response);

        let body = json!({
            "device": "sdb1",
            "mount_point": "/data/mnt/data2",
            "filesystem": "xfs",
            "confirm": "/data/mnt/data2",
        });
        let request = authed_json_request(
            Method::POST,
            nas_protocol::STORAGE_MOUNTS_PATH,
            &reader_cookie,
            body.clone(),
        );
        assert_eq!(send(&app, request).await.status(), StatusCode::FORBIDDEN);

        let mut wrong = body.clone();
        wrong["confirm"] = json!("/data/mnt/other");
        let request = authed_json_request(
            Method::POST,
            nas_protocol::STORAGE_MOUNTS_PATH,
            &admin_cookie,
            wrong,
        );
        assert_eq!(
            send(&app, request).await.status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );

        let mut outside = body.clone();
        outside["mount_point"] = json!("/etc");
        outside["confirm"] = json!("/etc");
        let request = authed_json_request(
            Method::POST,
            nas_protocol::STORAGE_MOUNTS_PATH,
            &admin_cookie,
            outside,
        );
        assert_eq!(
            send(&app, request).await.status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );

        let request = authed_json_request(
            Method::POST,
            nas_protocol::STORAGE_MOUNTS_PATH,
            &admin_cookie,
            body,
        );
        assert_eq!(
            send(&app, request).await.status(),
            StatusCode::SERVICE_UNAVAILABLE
        );

        let request = Request::delete(format!(
            "{}?mount_point=/data/mnt/data2&confirm=/data/mnt/data2",
            nas_protocol::STORAGE_MOUNTS_PATH
        ))
        .header(header::COOKIE, &reader_cookie)
        .body(Body::empty())?;
        assert_eq!(send(&app, request).await.status(), StatusCode::FORBIDDEN);
        Ok(())
    }

    #[tokio::test]
    async fn shares_require_admin_validate_and_roll_back_without_privd()
    -> Result<(), Box<dyn std::error::Error>> {
        let (app, database) = app().await?;
        assert_eq!(
            send(
                &app,
                Request::get(nas_protocol::SHARES_PATH).body(Body::empty())?
            )
            .await
            .status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            send(
                &app,
                Request::get(nas_protocol::LINUX_USERS_PATH).body(Body::empty())?
            )
            .await
            .status(),
            StatusCode::UNAUTHORIZED
        );

        let response = send(&app, bootstrap_request("admin", ADMIN_PASSWORD)).await;
        let admin_cookie = session_cookie(&response);

        let invalid = json!({
            "name": "global",
            "path": "/data/files/media",
            "read_only": true,
            "valid_users": [],
            "valid_groups": [],
            "create_mask": "0664",
            "browseable": true,
        });
        let request = authed_json_request(
            Method::POST,
            nas_protocol::SHARES_PATH,
            &admin_cookie,
            invalid,
        );
        assert_eq!(
            send(&app, request).await.status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );

        let valid = json!({
            "name": "media",
            "path": "/data/files/media",
            "read_only": false,
            "valid_users": ["alice"],
            "valid_groups": [],
            "create_mask": "0664",
            "browseable": true,
        });
        let mut request = authed_json_request(
            Method::POST,
            nas_protocol::SHARES_PATH,
            &admin_cookie,
            valid.clone(),
        );
        request
            .headers_mut()
            .insert(nas_protocol::SHARE_CONFIRM_HEADER, "media".parse()?);
        assert_eq!(
            send(&app, request).await.status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        let request = Request::get(nas_protocol::SHARES_PATH)
            .header(header::COOKIE, &admin_cookie)
            .body(Body::empty())?;
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let listing: nas_protocol::SharesResponse =
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await?)?;
        assert!(listing.shares.is_empty(), "写入失败必须回滚数据库");

        // 直接写入一行，验证同名共享返回 409。
        sqlx::query(
            "INSERT INTO shares (name, path, read_only, valid_users, valid_groups, create_mask, browseable, created_at, updated_at)              VALUES ('media', '/data/files/media', 0, '', '', '0664', 1, 1, 1)",
        )
        .execute(&database)
        .await?;
        let mut request = authed_json_request(
            Method::POST,
            nas_protocol::SHARES_PATH,
            &admin_cookie,
            valid,
        );
        request
            .headers_mut()
            .insert(nas_protocol::SHARE_CONFIRM_HEADER, "media".parse()?);
        assert_eq!(send(&app, request).await.status(), StatusCode::CONFLICT);

        let request = authed_json_request(
            Method::POST,
            USERS_PATH,
            &admin_cookie,
            json!({ "username": "reader", "password": "readonly-pass-123", "role": "readonly" }),
        );
        assert_eq!(send(&app, request).await.status(), StatusCode::OK);
        let response = send(&app, login_request("reader", "readonly-pass-123")).await;
        let reader_cookie = session_cookie(&response);
        let request = authed_json_request(
            Method::POST,
            nas_protocol::SHARES_PATH,
            &reader_cookie,
            json!({
                "name": "docs",
                "path": "/data/shares/docs",
                "read_only": true,
                "valid_users": [],
                "valid_groups": [],
                "create_mask": "0644",
                "browseable": true,
            }),
        );
        assert_eq!(send(&app, request).await.status(), StatusCode::FORBIDDEN);
        let request = Request::get(nas_protocol::SHARES_PATH)
            .header(header::COOKIE, &reader_cookie)
            .body(Body::empty())?;
        assert_eq!(send(&app, request).await.status(), StatusCode::OK);

        // 失败审计可查询。
        let request = Request::get(format!("{AUDIT_PATH}?limit=20"))
            .header(header::COOKIE, &admin_cookie)
            .body(Body::empty())?;
        let response = send(&app, request).await;
        let audit: AuditResponse =
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await?)?;
        assert!(
            audit
                .events
                .iter()
                .any(|event| event.action == "share.create"
                    && event.outcome == AuditOutcome::Failure),
            "应记录共享创建失败"
        );
        Ok(())
    }

    #[tokio::test]
    async fn linux_user_endpoints_validate_and_require_privd()
    -> Result<(), Box<dyn std::error::Error>> {
        let (app, _database) = app().await?;
        let response = send(&app, bootstrap_request("admin", ADMIN_PASSWORD)).await;
        let cookie = session_cookie(&response);

        let request = Request::get(nas_protocol::LINUX_USERS_PATH)
            .header(header::COOKIE, &cookie)
            .body(Body::empty())?;
        assert_eq!(
            send(&app, request).await.status(),
            StatusCode::SERVICE_UNAVAILABLE
        );

        let request = authed_json_request(
            Method::POST,
            nas_protocol::LINUX_USERS_PATH,
            &cookie,
            json!({ "name": "root" }),
        );
        assert_eq!(
            send(&app, request).await.status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );

        let mut request = authed_json_request(
            Method::POST,
            nas_protocol::LINUX_USERS_PATH,
            &cookie,
            json!({ "name": "alice" }),
        );
        request
            .headers_mut()
            .insert(nas_protocol::SHARE_CONFIRM_HEADER, "alice".parse()?);
        assert_eq!(
            send(&app, request).await.status(),
            StatusCode::SERVICE_UNAVAILABLE
        );

        let mut request = authed_json_request(
            Method::POST,
            "/api/v1/linux-users/alice/smb-password",
            &cookie,
            json!({ "password": "short" }),
        );
        request
            .headers_mut()
            .insert(nas_protocol::SHARE_CONFIRM_HEADER, "alice".parse()?);
        assert_eq!(
            send(&app, request).await.status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );

        let mut request = authed_json_request(
            Method::POST,
            "/api/v1/linux-users/alice/lock",
            &cookie,
            json!({ "locked": true }),
        );
        request
            .headers_mut()
            .insert(nas_protocol::SHARE_CONFIRM_HEADER, "alice".parse()?);
        assert_eq!(
            send(&app, request).await.status(),
            StatusCode::SERVICE_UNAVAILABLE
        );

        let request = Request::delete("/api/v1/linux-users/alice")
            .header(header::COOKIE, &cookie)
            .header(nas_protocol::SHARE_CONFIRM_HEADER, "alice")
            .body(Body::empty())?;
        assert_eq!(
            send(&app, request).await.status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        Ok(())
    }

    #[tokio::test]
    async fn shares_retry_unacknowledged_change_and_reject_stale_version()
    -> Result<(), Box<dyn std::error::Error>> {
        use nas_protocol::privd::{PrivdRequest, PrivdResponse, decode_frame, encode_frame};
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::UnixListener,
        };

        let (_, database) = app().await?;
        let directory = tempfile::tempdir()?;
        let socket = directory.path().join("privd.sock");
        let listener = UnixListener::bind(&socket)?;
        let server = tokio::spawn(async move {
            let mut first_write = true;
            while let Ok((mut stream, _)) = listener.accept().await {
                let length = stream.read_u32().await.expect("请求帧");
                let mut data = vec![0; length as usize];
                stream.read_exact(&mut data).await.expect("请求内容");
                let response = match decode_frame(&data).expect("解码请求") {
                    PrivdRequest::WriteShares { .. } if first_write => {
                        first_write = false;
                        continue;
                    }
                    PrivdRequest::WriteShares { shares } => PrivdResponse::SharesWritten {
                        count: shares.len() as u32,
                    },
                    PrivdRequest::SambaStatus => PrivdResponse::SambaStatus {
                        installed: true,
                        active_state: "active".to_owned(),
                        sub_state: "running".to_owned(),
                    },
                    _ => panic!("不应请求其他特权操作"),
                };
                stream
                    .write_all(&encode_frame(&response).expect("编码响应"))
                    .await
                    .expect("响应帧");
            }
        });
        let app = router_with_privd("test", database, Some(socket), Vec::new(), None)
            .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
        let response = send(&app, bootstrap_request("admin", ADMIN_PASSWORD)).await;
        let cookie = session_cookie(&response);
        let spec = json!({
            "name": "media", "path": "/data/shares/media", "read_only": true, "valid_users": ["alice"],
            "valid_groups": [], "create_mask": "0664", "browseable": true,
        });
        let create_request = || {
            let mut request = authed_json_request(
                Method::POST,
                nas_protocol::SHARES_PATH,
                &cookie,
                spec.clone(),
            );
            request.headers_mut().insert(
                nas_protocol::SHARE_CONFIRM_HEADER,
                "media".parse().expect("确认头"),
            );
            request
        };
        let list_request = || {
            Request::get(nas_protocol::SHARES_PATH)
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
        };
        assert_eq!(
            send(&app, create_request()).await.status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        let response = send(&app, list_request()?).await;
        let before: nas_protocol::SharesResponse =
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await?)?;
        assert!(before.pending);
        assert!(before.shares.is_empty());
        assert_eq!(send(&app, create_request()).await.status(), StatusCode::OK);
        assert_eq!(send(&app, create_request()).await.status(), StatusCode::OK);
        let response = send(&app, list_request()?).await;
        let after: nas_protocol::SharesResponse =
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await?)?;
        assert!(!after.pending);
        assert_eq!(after.shares.len(), 1);
        assert_ne!(before.revision, after.revision);
        let request = Request::delete("/api/v1/shares/media")
            .header(header::COOKIE, &cookie)
            .header(nas_protocol::SHARE_CONFIRM_HEADER, "media")
            .header(header::IF_MATCH, format!("\"{}\"", before.revision))
            .body(Body::empty())?;
        assert_eq!(send(&app, request).await.status(), StatusCode::CONFLICT);
        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn network_overview_requires_session_and_returns_host_data()
    -> Result<(), Box<dyn std::error::Error>> {
        let (app, _database) = app().await?;
        assert_eq!(
            send(
                &app,
                Request::get(nas_protocol::NETWORK_OVERVIEW_PATH).body(Body::empty())?
            )
            .await
            .status(),
            StatusCode::UNAUTHORIZED
        );
        let response = send(&app, bootstrap_request("admin", ADMIN_PASSWORD)).await;
        let cookie = session_cookie(&response);
        let request = Request::get(nas_protocol::NETWORK_OVERVIEW_PATH)
            .header(header::COOKIE, &cookie)
            .body(Body::empty())?;
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let overview: nas_protocol::NetworkOverviewResponse =
            serde_json::from_slice(&to_bytes(response.into_body(), 262_144).await?)?;
        assert!(!overview.interfaces.is_empty(), "应至少有一个网卡");
        assert!(!overview.routes.is_empty(), "应至少有一条路由");
        assert!(!overview.dns.source.is_empty(), "应标明 DNS 来源");
        Ok(())
    }

    #[tokio::test]
    async fn network_admin_endpoints_require_admin_and_confirmations()
    -> Result<(), Box<dyn std::error::Error>> {
        let (app, _database) = app().await?;
        for path in [
            nas_protocol::NETWORK_NETWORKD_PATH,
            nas_protocol::NETWORK_FIREWALL_PATH,
            nas_protocol::NETWORK_SERVICES_PATH,
        ] {
            assert_eq!(
                send(&app, Request::get(path).body(Body::empty())?)
                    .await
                    .status(),
                StatusCode::UNAUTHORIZED,
                "{path}"
            );
        }
        let cookie = session_cookie(&send(&app, bootstrap_request("admin", ADMIN_PASSWORD)).await);

        // 预览先做本地校验；没有特权助手时返回 503 而不是伪造“安全”。
        let spec = json!({
            "spec": {
                "name": "20-wired.network",
                "match_names": ["en*"],
                "dhcp": false,
                "addresses": ["192.168.8.50/24"],
                "gateway": "192.168.8.1",
                "dns": ["1.1.1.1"]
            }
        });
        let preview = |body: serde_json::Value| {
            authed_json_request(
                Method::POST,
                nas_protocol::NETWORK_NETWORKD_PREVIEW_PATH,
                &cookie,
                body,
            )
        };
        assert_eq!(
            send(&app, preview(spec.clone())).await.status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        let mut bad = spec.clone();
        bad["spec"]["name"] = json!("../20-wired.network");
        assert_eq!(
            send(&app, preview(bad)).await.status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        let mut no_address = spec;
        no_address["spec"]["dhcp"] = json!(false);
        no_address["spec"]["addresses"] = json!([]);
        assert_eq!(
            send(&app, preview(no_address)).await.status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );

        // 应用必须带 x-nas-confirm=文件名；确认后因无特权助手返回 503。
        let body = json!({
            "name": "20-wired.network",
            "content": "[Match]\nName=en*\n\n[Network]\nDHCP=yes\n"
        });
        assert_eq!(
            send(
                &app,
                authed_json_request(
                    Method::POST,
                    nas_protocol::NETWORK_NETWORKD_APPLY_PATH,
                    &cookie,
                    body.clone(),
                )
            )
            .await
            .status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        let mut request = authed_json_request(
            Method::POST,
            nas_protocol::NETWORK_NETWORKD_APPLY_PATH,
            &cookie,
            body,
        );
        request.headers_mut().insert(
            nas_protocol::SHARE_CONFIRM_HEADER,
            "20-wired.network".parse()?,
        );
        assert_eq!(
            send(&app, request).await.status(),
            StatusCode::SERVICE_UNAVAILABLE
        );

        // 只读用户不能读取 networkd 文件与防火墙，但可以看白名单服务（无助手时 503）。
        let create = authed_json_request(
            Method::POST,
            USERS_PATH,
            &cookie,
            json!({"username": "viewer", "password": "viewer-password-123", "role": "readonly"}),
        );
        assert_eq!(send(&app, create).await.status(), StatusCode::OK);
        let viewer =
            session_cookie(&send(&app, login_request("viewer", "viewer-password-123")).await);
        for path in [
            nas_protocol::NETWORK_NETWORKD_PATH,
            nas_protocol::NETWORK_FIREWALL_PATH,
        ] {
            let request = Request::get(path)
                .header(header::COOKIE, &viewer)
                .body(Body::empty())?;
            assert_eq!(
                send(&app, request).await.status(),
                StatusCode::FORBIDDEN,
                "{path}"
            );
        }
        let request = Request::get(nas_protocol::NETWORK_SERVICES_PATH)
            .header(header::COOKIE, &viewer)
            .body(Body::empty())?;
        assert_eq!(
            send(&app, request).await.status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        Ok(())
    }

    #[tokio::test]
    async fn system_logs_require_admin_and_whitelisted_unit()
    -> Result<(), Box<dyn std::error::Error>> {
        let (app, _database) = app().await?;
        assert_eq!(
            send(
                &app,
                Request::get(nas_protocol::SYSTEM_LOGS_PATH).body(Body::empty())?
            )
            .await
            .status(),
            StatusCode::UNAUTHORIZED
        );
        let cookie = session_cookie(&send(&app, bootstrap_request("admin", ADMIN_PASSWORD)).await);
        let request = Request::get(format!(
            "{}?unit=nasd.service",
            nas_protocol::SYSTEM_LOGS_PATH
        ))
        .header(header::COOKIE, &cookie)
        .body(Body::empty())?;
        assert_eq!(
            send(&app, request).await.status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        let request = Request::get(format!(
            "{}?unit=sshd.service",
            nas_protocol::SYSTEM_LOGS_PATH
        ))
        .header(header::COOKIE, &cookie)
        .body(Body::empty())?;
        assert_eq!(
            send(&app, request).await.status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        Ok(())
    }

    #[tokio::test]
    async fn metrics_stream_is_authenticated_and_stops_on_shutdown()
    -> Result<(), Box<dyn std::error::Error>> {
        use futures_util::StreamExt;
        use nas_protocol::SYSTEM_METRICS_EVENTS_PATH;

        let (_, database) = app().await?;
        let shutdown = CancellationToken::new();
        let app = router_with_monitoring(
            "test",
            database,
            None,
            Vec::new(),
            MonitoringOptions {
                interval: Duration::from_secs(2),
                shutdown: shutdown.clone(),
            },
            None,
        )
        .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 0))));
        let unauthed = Request::get(SYSTEM_METRICS_EVENTS_PATH).body(Body::empty())?;
        assert_eq!(
            send(&app, unauthed).await.status(),
            StatusCode::UNAUTHORIZED
        );
        let response = send(&app, bootstrap_request("admin", ADMIN_PASSWORD)).await;
        let cookie = session_cookie(&response);
        let request = Request::get(SYSTEM_METRICS_EVENTS_PATH)
            .header(header::COOKIE, cookie)
            .body(Body::empty())?;
        let response = send(&app, request).await;
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "text/event-stream"
        );
        let mut stream = response.into_body().into_data_stream();
        let raw = tokio::time::timeout(Duration::from_secs(3), stream.next())
            .await?
            .ok_or("收不到初始指标事件")??;
        let event = std::str::from_utf8(&raw)?;
        assert!(event.lines().any(|line| line == "event: metrics"));
        let json = event
            .lines()
            .find_map(|line| line.strip_prefix("data: "))
            .ok_or("缺少 SSE 快照")?;
        let sample: SystemMetricsResponse = serde_json::from_str(json)?;
        assert!(sample.memory_total_bytes > 0);
        assert!(sample.cpu_usage_percent.is_some());
        assert!(!sample.services.is_empty());
        assert!(
            sample
                .services
                .iter()
                .all(|service| service.state == nas_protocol::KeyServiceState::Unavailable)
        );
        shutdown.cancel();
        assert!(
            tokio::time::timeout(Duration::from_secs(1), stream.next())
                .await?
                .is_none()
        );
        Ok(())
    }

    #[tokio::test]
    async fn privileged_service_status_requires_privd_and_valid_units()
    -> Result<(), Box<dyn std::error::Error>> {
        let (app, _database) = app().await?;
        assert_eq!(
            send(
                &app,
                Request::get("/api/v1/system/services/ssh.service").body(Body::empty())?,
            )
            .await
            .status(),
            StatusCode::UNAUTHORIZED
        );
        let response = send(&app, bootstrap_request("admin", ADMIN_PASSWORD)).await;
        let admin_cookie = session_cookie(&response);

        let request = Request::get("/api/v1/system/services/-bad")
            .header(header::COOKIE, &admin_cookie)
            .body(Body::empty())?;
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(error_code(response).await, ErrorCode::Validation);

        let request = Request::get("/api/v1/system/services/ssh.service")
            .header(header::COOKIE, &admin_cookie)
            .body(Body::empty())?;
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        Ok(())
    }

    #[tokio::test]
    async fn sessions_and_password_changes_revoke_old_credentials()
    -> Result<(), Box<dyn std::error::Error>> {
        let (app, _database) = app().await?;
        let response = send(&app, bootstrap_request("admin", ADMIN_PASSWORD)).await;
        let first_cookie = session_cookie(&response);
        let response = send(&app, login_request("admin", ADMIN_PASSWORD)).await;
        let second_cookie = session_cookie(&response);

        let request = Request::get(AUTH_SESSIONS_PATH)
            .header(header::COOKIE, &first_cookie)
            .body(Body::empty())?;
        let response = send(&app, request).await;
        let sessions: SessionsResponse =
            serde_json::from_slice(&to_bytes(response.into_body(), 8192).await?)?;
        assert_eq!(sessions.sessions.len(), 2);
        assert_eq!(
            sessions.sessions.iter().filter(|item| item.current).count(),
            1
        );
        assert!(
            sessions
                .sessions
                .iter()
                .all(|item| item.source_ip.as_deref() == Some("127.0.0.1"))
        );

        let request = Request::delete(AUTH_SESSIONS_PATH)
            .header(header::COOKIE, &first_cookie)
            .body(Body::empty())?;
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let revoked: RevokedSessionsResponse =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await?)?;
        assert_eq!(revoked.revoked, 1);
        let request = Request::get(AUTH_ME_PATH)
            .header(header::COOKIE, &second_cookie)
            .body(Body::empty())?;
        assert_eq!(send(&app, request).await.status(), StatusCode::UNAUTHORIZED);

        let request = authed_json_request(
            Method::POST,
            AUTH_PASSWORD_PATH,
            &first_cookie,
            json!({ "current_password": "wrong-password-1", "new_password": "new-admin-pass-456" }),
        );
        assert_eq!(send(&app, request).await.status(), StatusCode::FORBIDDEN);

        let new_password = "密".repeat(129);
        let request = authed_json_request(
            Method::POST,
            AUTH_PASSWORD_PATH,
            &first_cookie,
            json!({ "current_password": ADMIN_PASSWORD, "new_password": new_password }),
        );
        assert_eq!(send(&app, request).await.status(), StatusCode::NO_CONTENT);
        let response = send(&app, login_request("admin", ADMIN_PASSWORD)).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let response = send(&app, login_request("admin", &new_password)).await;
        assert_eq!(response.status(), StatusCode::OK);
        let request = Request::get(AUTH_ME_PATH)
            .header(header::COOKIE, &first_cookie)
            .body(Body::empty())?;
        assert_eq!(send(&app, request).await.status(), StatusCode::OK);
        Ok(())
    }

    #[tokio::test]
    async fn admins_can_disable_update_and_delete_users() -> Result<(), Box<dyn std::error::Error>>
    {
        let (app, _database) = app().await?;
        let response = send(&app, bootstrap_request("admin", ADMIN_PASSWORD)).await;
        let admin_cookie = session_cookie(&response);

        let request = authed_json_request(
            Method::POST,
            USERS_PATH,
            &admin_cookie,
            json!({ "username": "reader", "password": "r", "role": "readonly" }),
        );
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let reader: UserSummary =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await?)?;

        let response = send(&app, login_request("reader", "r")).await;
        assert_eq!(response.status(), StatusCode::OK);
        let reader_cookie = session_cookie(&response);

        let request = authed_json_request(
            Method::PATCH,
            &format!("{USERS_PATH}/{}", reader.id),
            &admin_cookie,
            json!({ "disabled": true }),
        );
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let updated: UserSummary =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await?)?;
        assert!(updated.disabled);
        let request = Request::get(AUTH_ME_PATH)
            .header(header::COOKIE, &reader_cookie)
            .body(Body::empty())?;
        assert_eq!(send(&app, request).await.status(), StatusCode::UNAUTHORIZED);
        let response = send(&app, login_request("reader", "r")).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);

        let request = authed_json_request(
            Method::PATCH,
            &format!("{USERS_PATH}/{}", reader.id),
            &admin_cookie,
            json!({ "disabled": false, "role": "user" }),
        );
        assert_eq!(send(&app, request).await.status(), StatusCode::OK);
        let response = send(&app, login_request("reader", "r")).await;
        assert_eq!(response.status(), StatusCode::OK);

        let request = authed_json_request(
            Method::PATCH,
            &format!("{USERS_PATH}/{}", reader.id),
            &admin_cookie,
            json!({ "role": "user" }),
        );
        assert_eq!(send(&app, request).await.status(), StatusCode::OK);

        let request = Request::delete(format!("{USERS_PATH}/{}", reader.id))
            .header(header::COOKIE, &admin_cookie)
            .body(Body::empty())?;
        assert_eq!(send(&app, request).await.status(), StatusCode::NO_CONTENT);
        let response = send(&app, login_request("reader", "r")).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

        let request = authed_json_request(
            Method::PATCH,
            &format!("{USERS_PATH}/{}", reader.id),
            &admin_cookie,
            json!({ "disabled": true }),
        );
        assert_eq!(send(&app, request).await.status(), StatusCode::NOT_FOUND);

        let request = Request::delete(format!("{USERS_PATH}/{}", "missing"))
            .header(header::COOKIE, &admin_cookie)
            .body(Body::empty())?;
        assert_eq!(send(&app, request).await.status(), StatusCode::NOT_FOUND);
        Ok(())
    }

    #[tokio::test]
    async fn last_admin_and_self_protections_are_enforced() -> Result<(), Box<dyn std::error::Error>>
    {
        let (app, _database) = app().await?;
        let response = send(&app, bootstrap_request("admin", ADMIN_PASSWORD)).await;
        let admin_cookie = session_cookie(&response);
        let me: SessionResponse =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await?)?;

        let request = authed_json_request(
            Method::PATCH,
            &format!("{USERS_PATH}/{}", me.user.id),
            &admin_cookie,
            json!({ "role": "user" }),
        );
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::CONFLICT);

        let request = authed_json_request(
            Method::PATCH,
            &format!("{USERS_PATH}/{}", me.user.id),
            &admin_cookie,
            json!({ "disabled": true }),
        );
        assert_eq!(send(&app, request).await.status(), StatusCode::FORBIDDEN);

        let request = Request::delete(format!("{USERS_PATH}/{}", me.user.id))
            .header(header::COOKIE, &admin_cookie)
            .body(Body::empty())?;
        assert_eq!(send(&app, request).await.status(), StatusCode::CONFLICT);
        Ok(())
    }

    #[tokio::test]
    async fn login_throttle_survives_router_restart() -> Result<(), Box<dyn std::error::Error>> {
        let (app, database) = app().await?;
        let response = send(&app, bootstrap_request("admin", ADMIN_PASSWORD)).await;
        assert_eq!(response.status(), StatusCode::OK);
        for _ in 0..5 {
            let response = send(&app, login_request("admin", "wrong-password-1")).await;
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        }
        let restarted = router("0.1.0", database)
            .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
        let response = send(&restarted, login_request("admin", ADMIN_PASSWORD)).await;
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(response.headers().contains_key(header::RETRY_AFTER));
        Ok(())
    }

    #[tokio::test]
    async fn admin_can_prune_audit_with_audit_record() -> Result<(), Box<dyn std::error::Error>> {
        let (app, database) = app().await?;
        let response = send(&app, bootstrap_request("admin", ADMIN_PASSWORD)).await;
        let admin_cookie = session_cookie(&response);
        let now = crate::auth::session::unix_now();
        for occurred_at in [now - 500_000, now - 100] {
            sqlx::query(
                "INSERT INTO audit_events (occurred_at, actor_name, action, outcome) \
                 VALUES (?1, 'system', 'test.keep', 'success')",
            )
            .bind(occurred_at)
            .execute(&database)
            .await?;
        }

        let request = authed_json_request(
            Method::POST,
            "/api/v1/audit/prune",
            &admin_cookie,
            json!({ "before": now - 1000 }),
        );
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body: PruneAuditResponse =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await?)?;
        assert_eq!(body.removed, 1);

        let left: (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM audit_events WHERE action = 'test.keep'")
                .fetch_one(&database)
                .await?;
        assert_eq!(left.0, 1);
        let audit: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM audit_events WHERE action = 'audit.prune' AND actor_name = 'admin'",
        )
        .fetch_one(&database)
        .await?;
        assert_eq!(audit.0, 1);

        let response = send(&app, login_request("reader", "readonly-pass-123")).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let request = authed_json_request(
            Method::POST,
            "/api/v1/audit/prune",
            &admin_cookie,
            json!({}),
        );
        let response = send(&app, request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body: PruneAuditResponse =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await?)?;
        assert!(body.removed >= 1);
        Ok(())
    }
}
