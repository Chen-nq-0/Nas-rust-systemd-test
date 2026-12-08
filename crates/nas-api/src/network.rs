//! 网络中心：只读概览、networkd 配置、防火墙、网络服务与受控候选事务。

use std::{net::SocketAddr, path::Path, time::Duration};

use axum::{
    Extension, Json,
    extract::{ConnectInfo, Path as UrlPath, State},
    http::HeaderMap,
};
use nas_protocol::{
    AuditOutcome, ErrorResponse, FirewallResponse, NetworkCandidatePreviewRequest,
    NetworkCandidatePreviewResponse, NetworkConfigApplyRequest, NetworkConfigApplyResponse,
    NetworkConfigConfirmRequest, NetworkConfigConfirmResponse, NetworkConfigRollbackRequest,
    NetworkConfigRollbackResponse, NetworkOverviewResponse, NetworkServiceState,
    NetworkServicesResponse, NetworkTransactionPhase, NetworkTransactionResponse,
    NetworkdConfigsResponse, UserSummary,
    privd::{PrivdErrorCode, PrivdRequest, PrivdResponse},
};

use crate::{ApiState, access, audit, error::ApiError, system};

pub(crate) const NETWORK_SERVICE_UNITS: [&str; 3] =
    ["dae.service", "mihomo.service", "magpie.service"];

/// 正式环境网络写路径开关。release 默认关闭（返回 404），仅 netns/维护窗口显式设
/// `NASD_NETWORK_WRITE=1`；debug 构建默认开启以便测试与本地验收。
fn network_write_allowed() -> bool {
    static ALLOWED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ALLOWED.get_or_init(|| match std::env::var("NASD_NETWORK_WRITE") {
        Ok(value) => matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        Err(_) => cfg!(debug_assertions),
    })
}

fn ensure_network_write() -> Result<(), ApiError> {
    if network_write_allowed() {
        Ok(())
    } else {
        // 正式环境永久只读：不暴露入口，也不提示内部流程。
        Err(ApiError::NotFound)
    }
}

#[utoipa::path(
    get,
    path = nas_protocol::NETWORK_OVERVIEW_PATH,
    security(("cookieAuth" = [])),
    responses(
        (status = 200, description = "网络只读概览", body = NetworkOverviewResponse),
        (status = 401, description = "尚未登录", body = ErrorResponse),
        (status = 503, description = "无法读取网络信息", body = ErrorResponse),
    )
)]
pub(crate) async fn overview(
    State(_state): State<ApiState>,
    Extension(_current): Extension<UserSummary>,
) -> Result<Json<NetworkOverviewResponse>, ApiError> {
    nas_network::NetworkSource::default()
        .overview()
        .await
        .map(Json)
        .map_err(|error| {
            tracing::warn!(%error, "无法读取网络信息");
            ApiError::NetworkUnavailable
        })
}

#[utoipa::path(
    get,
    path = nas_protocol::NETWORK_NETWORKD_PATH,
    security(("cookieAuth" = [])),
    responses(
        (status = 200, description = "networkd 配置文件列表", body = NetworkdConfigsResponse),
        (status = 401, description = "尚未登录", body = ErrorResponse),
        (status = 403, description = "需要管理员权限", body = ErrorResponse),
        (status = 503, description = "无法读取配置目录", body = ErrorResponse),
    )
)]
pub(crate) async fn networkd(
    State(_state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
) -> Result<Json<NetworkdConfigsResponse>, ApiError> {
    access::require_admin(&current)?;
    let files = nas_network::NetworkSource::default()
        .networkd_configs()
        .map_err(|error| {
            tracing::warn!(%error, "无法读取 networkd 配置");
            ApiError::NetworkUnavailable
        })?;
    Ok(Json(NetworkdConfigsResponse {
        files,
        collected_at: nas_network::unix_now(),
    }))
}

#[utoipa::path(
    get,
    path = nas_protocol::NETWORK_FIREWALL_PATH,
    security(("cookieAuth" = [])),
    responses(
        (status = 200, description = "nftables 规则摘要", body = FirewallResponse),
        (status = 401, description = "尚未登录", body = ErrorResponse),
        (status = 403, description = "需要管理员权限", body = ErrorResponse),
        (status = 503, description = "特权助手或 nftables 不可用", body = ErrorResponse),
    )
)]
pub(crate) async fn firewall(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
) -> Result<Json<FirewallResponse>, ApiError> {
    access::require_admin(&current)?;
    let socket = require_privd(&state)?;
    let response = system::query(socket, &PrivdRequest::FirewallRuleset)
        .await
        .map_err(|error| {
            tracing::warn!(error, "特权助手防火墙请求失败");
            ApiError::NetworkUnavailable
        })?;
    match response {
        PrivdResponse::FirewallRuleset {
            tables,
            rule_count,
            truncated,
        } => Ok(Json(FirewallResponse {
            tables,
            rule_count,
            truncated,
            collected_at: nas_network::unix_now(),
        })),
        PrivdResponse::Error { code, message } => {
            tracing::warn!(?code, message, "nftables 读取失败");
            Err(ApiError::NetworkUnavailable)
        }
        other => {
            tracing::warn!(?other, "特权助手返回了不匹配的防火墙响应");
            Err(ApiError::NetworkUnavailable)
        }
    }
}

#[utoipa::path(
    get,
    path = nas_protocol::NETWORK_SERVICES_PATH,
    security(("cookieAuth" = [])),
    responses(
        (status = 200, description = "白名单网络服务状态", body = NetworkServicesResponse),
        (status = 401, description = "尚未登录", body = ErrorResponse),
        (status = 503, description = "特权助手不可用", body = ErrorResponse),
    )
)]
pub(crate) async fn services(
    State(state): State<ApiState>,
    Extension(_current): Extension<UserSummary>,
) -> Result<Json<NetworkServicesResponse>, ApiError> {
    let socket = require_privd(&state)?;
    let mut services = Vec::with_capacity(NETWORK_SERVICE_UNITS.len());
    for unit in NETWORK_SERVICE_UNITS {
        let state = match system::query_with_timeout(
            socket,
            &PrivdRequest::ServiceStatus {
                unit: unit.to_owned(),
            },
            Duration::from_secs(3),
        )
        .await
        {
            Ok(PrivdResponse::ServiceStatus {
                active_state,
                sub_state,
                ..
            }) => NetworkServiceState {
                unit: unit.to_owned(),
                installed: true,
                active_state: Some(active_state),
                sub_state: Some(sub_state),
            },
            Ok(PrivdResponse::Error {
                code: PrivdErrorCode::UnitNotFound,
                ..
            }) => NetworkServiceState {
                unit: unit.to_owned(),
                installed: false,
                active_state: None,
                sub_state: None,
            },
            Ok(PrivdResponse::Error { code, message }) => {
                tracing::warn!(unit, ?code, message, "网络服务状态查询失败");
                return Err(ApiError::PrivdUnavailable);
            }
            Ok(other) => {
                tracing::warn!(unit, ?other, "网络服务返回了不匹配的响应");
                return Err(ApiError::PrivdUnavailable);
            }
            Err(error) => {
                tracing::warn!(unit, error, "网络服务状态请求失败");
                return Err(ApiError::PrivdUnavailable);
            }
        };
        services.push(state);
    }
    Ok(Json(NetworkServicesResponse {
        services,
        collected_at: nas_network::unix_now(),
    }))
}

#[utoipa::path(
    post,
    path = nas_protocol::NETWORK_NETWORKD_PREVIEW_PATH,
    security(("cookieAuth" = [])),
    request_body = NetworkCandidatePreviewRequest,
    responses(
        (status = 200, description = "候选配置预览", body = NetworkCandidatePreviewResponse),
        (status = 401, description = "尚未登录", body = ErrorResponse),
        (status = 403, description = "需要管理员权限", body = ErrorResponse),
        (status = 422, description = "候选不合法或被安全策略拒绝", body = ErrorResponse),
        (status = 503, description = "特权助手不可用", body = ErrorResponse),
    )
)]
pub(crate) async fn preview(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(request): Json<NetworkCandidatePreviewRequest>,
) -> Result<Json<NetworkCandidatePreviewResponse>, ApiError> {
    ensure_network_write()?;
    access::require_admin(&current)?;
    let content =
        nas_network::networkd::render_candidate(&request.spec).map_err(ApiError::Validation)?;
    let parsed = nas_network::networkd::validate_candidate(&request.spec.name, &content)
        .map_err(ApiError::Validation)?;
    let warnings = nas_network::networkd::candidate_warnings(&parsed);
    let management_ip = state.client_ip(address, &headers).to_string();
    let socket = require_privd(&state)?;
    let (interfaces, blocked_reason) =
        check_candidate(socket, &request.spec.name, &content, &management_ip).await?;
    let blocked_reason = blocked_reason
        .or_else(|| (interfaces.is_empty()).then(|| "候选配置没有匹配到任何现有接口。".to_owned()));
    Ok(Json(NetworkCandidatePreviewResponse {
        name: request.spec.name,
        content,
        match_names: parsed.match_names,
        addresses: parsed.addresses,
        dhcp: parsed.dhcp,
        warnings,
        blocked_reason,
        management_ip: Some(management_ip),
    }))
}

async fn check_candidate(
    socket: &Path,
    name: &str,
    content: &str,
    management_ip: &str,
) -> Result<(Vec<String>, Option<String>), ApiError> {
    let response = system::query(
        socket,
        &PrivdRequest::NetworkConfigCheck {
            name: name.to_owned(),
            content: content.to_owned(),
            management_ip: Some(management_ip.to_owned()),
        },
    )
    .await
    .map_err(|error| {
        tracing::warn!(error, "特权助手候选检查失败");
        ApiError::PrivdUnavailable
    })?;
    match response {
        PrivdResponse::NetworkConfigChecked {
            interfaces,
            blocked_reason,
        } => Ok((interfaces, blocked_reason)),
        PrivdResponse::Error { code, message } => {
            tracing::warn!(?code, message, "候选检查被拒绝");
            Err(ApiError::Validation(message))
        }
        other => {
            tracing::warn!(?other, "特权助手返回了不匹配的候选检查响应");
            Err(ApiError::PrivdUnavailable)
        }
    }
}

#[utoipa::path(
    post,
    path = nas_protocol::NETWORK_NETWORKD_APPLY_PATH,
    security(("cookieAuth" = [])),
    request_body = NetworkConfigApplyRequest,
    responses(
        (status = 200, description = "候选已应用并启动回滚计时", body = NetworkConfigApplyResponse),
        (status = 401, description = "尚未登录", body = ErrorResponse),
        (status = 403, description = "需要管理员权限", body = ErrorResponse),
        (status = 409, description = "应用失败，已恢复旧配置", body = ErrorResponse),
        (status = 422, description = "候选或二次确认不合法", body = ErrorResponse),
        (status = 503, description = "结果不确定或特权助手不可用", body = ErrorResponse),
    )
)]
pub(crate) async fn apply(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(request): Json<NetworkConfigApplyRequest>,
) -> Result<Json<NetworkConfigApplyResponse>, ApiError> {
    ensure_network_write()?;
    access::require_admin(&current)?;
    let source_ip = state.client_ip(address, &headers).to_string();
    // 二次确认：请求头必须逐字等于候选文件名，避免误触。
    let confirmed = headers
        .get(nas_protocol::SHARE_CONFIRM_HEADER)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value == request.name);
    if !confirmed {
        return Err(ApiError::validation(
            "应用网络配置需要二次确认：请求头 x-nas-confirm 必须等于候选文件名。",
        ));
    }
    let socket = match require_privd(&state) {
        Ok(socket) => socket,
        Err(error) => {
            audit_network(
                &state,
                &current,
                &source_ip,
                "network.apply",
                &request.name,
                AuditOutcome::Failure,
                Some("特权助手不可用".to_owned()),
            )
            .await;
            return Err(error);
        }
    };
    let response = system::query(
        socket,
        &PrivdRequest::NetworkConfigApply {
            name: request.name.clone(),
            content: request.content,
            management_ip: Some(source_ip.clone()),
        },
    )
    .await;
    let response = match response {
        Ok(response) => response,
        Err(error) => {
            tracing::warn!(error, name = %request.name, "特权助手网络应用请求失败");
            audit_network(
                &state,
                &current,
                &source_ip,
                "network.apply",
                &request.name,
                AuditOutcome::Failure,
                Some("特权助手不可用".to_owned()),
            )
            .await;
            return Err(ApiError::PrivdUnavailable);
        }
    };
    match response {
        PrivdResponse::NetworkConfigApplied {
            transaction_id,
            name,
            rollback_at,
            interfaces,
        } => {
            audit_network(
                &state,
                &current,
                &source_ip,
                "network.apply",
                &name,
                AuditOutcome::Success,
                Some(format!(
                    "事务 {transaction_id} · 接口 {} · {} 秒后自动回滚",
                    interfaces.join(","),
                    (rollback_at - nas_network::unix_now()).max(0)
                )),
            )
            .await;
            Ok(Json(NetworkConfigApplyResponse {
                transaction_id,
                name,
                rollback_at,
                interfaces,
                note: "变更已应用。请在倒计时结束前确认网络连接正常，否则系统会自动恢复旧配置。"
                    .to_owned(),
            }))
        }
        PrivdResponse::Error { code, message } => {
            audit_network(
                &state,
                &current,
                &source_ip,
                "network.apply",
                &request.name,
                AuditOutcome::Failure,
                Some(message.clone()),
            )
            .await;
            Err(map_network_error(code, message))
        }
        other => {
            tracing::warn!(?other, "特权助手返回了不匹配的应用响应");
            audit_network(
                &state,
                &current,
                &source_ip,
                "network.apply",
                &request.name,
                AuditOutcome::Failure,
                Some("特权助手返回了不匹配的响应".to_owned()),
            )
            .await;
            Err(ApiError::PrivdUnavailable)
        }
    }
}

#[utoipa::path(
    post,
    path = nas_protocol::NETWORK_NETWORKD_CONFIRM_PATH,
    security(("cookieAuth" = [])),
    request_body = NetworkConfigConfirmRequest,
    responses(
        (status = 200, description = "变更已确认", body = NetworkConfigConfirmResponse),
        (status = 401, description = "尚未登录", body = ErrorResponse),
        (status = 403, description = "需要管理员权限", body = ErrorResponse),
        (status = 404, description = "事务不存在", body = ErrorResponse),
        (status = 409, description = "事务已回滚或失败，无法确认", body = ErrorResponse),
        (status = 503, description = "特权助手不可用", body = ErrorResponse),
    )
)]
pub(crate) async fn confirm(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(request): Json<NetworkConfigConfirmRequest>,
) -> Result<Json<NetworkConfigConfirmResponse>, ApiError> {
    ensure_network_write()?;
    access::require_admin(&current)?;
    let source_ip = state.client_ip(address, &headers).to_string();
    let socket = require_privd(&state)?;
    let response = system::query(
        socket,
        &PrivdRequest::NetworkConfigConfirm {
            transaction_id: request.transaction_id.clone(),
        },
    )
    .await
    .map_err(|error| {
        tracing::warn!(error, "特权助手确认请求失败");
        ApiError::PrivdUnavailable
    })?;
    match response {
        PrivdResponse::NetworkConfigPhase {
            transaction_id,
            name,
            phase,
            detail,
            ..
        } => {
            let outcome = if phase == NetworkTransactionPhase::Confirmed {
                AuditOutcome::Success
            } else {
                AuditOutcome::Failure
            };
            audit_network(
                &state,
                &current,
                &source_ip,
                "network.confirm",
                &name,
                outcome,
                Some(format!("事务 {transaction_id} · {}", phase.as_str())),
            )
            .await;
            match phase {
                NetworkTransactionPhase::Confirmed => Ok(Json(NetworkConfigConfirmResponse {
                    transaction_id,
                    phase,
                    note: "网络变更已提交，自动回滚定时器已取消。".to_owned(),
                })),
                _ => Err(ApiError::ConflictMessage(detail.unwrap_or_else(|| {
                    "事务已回滚或失败，无法确认；请重新预览后再应用。".to_owned()
                }))),
            }
        }
        PrivdResponse::Error { code, message } => Err(map_network_error(code, message)),
        other => {
            tracing::warn!(?other, "特权助手返回了不匹配的确认响应");
            Err(ApiError::PrivdUnavailable)
        }
    }
}

#[utoipa::path(
    post,
    path = nas_protocol::NETWORK_NETWORKD_ROLLBACK_PATH,
    security(("cookieAuth" = [])),
    request_body = NetworkConfigRollbackRequest,
    responses(
        (status = 200, description = "已恢复旧配置", body = NetworkConfigRollbackResponse),
        (status = 401, description = "尚未登录", body = ErrorResponse),
        (status = 403, description = "需要管理员权限", body = ErrorResponse),
        (status = 404, description = "事务不存在", body = ErrorResponse),
        (status = 409, description = "事务已确认或无法回滚", body = ErrorResponse),
        (status = 503, description = "回滚结果不确定", body = ErrorResponse),
    )
)]
pub(crate) async fn rollback(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(request): Json<NetworkConfigRollbackRequest>,
) -> Result<Json<NetworkConfigRollbackResponse>, ApiError> {
    ensure_network_write()?;
    access::require_admin(&current)?;
    let source_ip = state.client_ip(address, &headers).to_string();
    let socket = require_privd(&state)?;
    let response = system::query(
        socket,
        &PrivdRequest::NetworkConfigRollback {
            transaction_id: request.transaction_id.clone(),
        },
    )
    .await
    .map_err(|error| {
        tracing::warn!(error, "特权助手回滚请求失败");
        ApiError::PrivdUnavailable
    })?;
    match response {
        PrivdResponse::NetworkConfigPhase {
            transaction_id,
            name,
            phase,
            detail,
            ..
        } => {
            let outcome = if phase == NetworkTransactionPhase::RolledBack {
                AuditOutcome::Success
            } else {
                AuditOutcome::Failure
            };
            audit_network(
                &state,
                &current,
                &source_ip,
                "network.rollback",
                &name,
                outcome,
                Some(format!("事务 {transaction_id} · {}", phase.as_str())),
            )
            .await;
            if phase == NetworkTransactionPhase::RolledBack {
                Ok(Json(NetworkConfigRollbackResponse {
                    transaction_id,
                    phase,
                    note: "已恢复旧配置并重新加载。".to_owned(),
                }))
            } else {
                Err(ApiError::ConflictMessage(
                    detail.unwrap_or_else(|| "事务无法回滚。".to_owned()),
                ))
            }
        }
        PrivdResponse::Error { code, message } => Err(map_network_error(code, message)),
        other => {
            tracing::warn!(?other, "特权助手返回了不匹配的回滚响应");
            Err(ApiError::PrivdUnavailable)
        }
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/network/networkd/transactions/{id}",
    security(("cookieAuth" = [])),
    params(("id" = String, Path, description = "网络事务 ID")),
    responses(
        (status = 200, description = "事务状态", body = NetworkTransactionResponse),
        (status = 401, description = "尚未登录", body = ErrorResponse),
        (status = 403, description = "需要管理员权限", body = ErrorResponse),
        (status = 404, description = "事务不存在", body = ErrorResponse),
        (status = 503, description = "特权助手不可用", body = ErrorResponse),
    )
)]
pub(crate) async fn transaction(
    State(state): State<ApiState>,
    Extension(current): Extension<UserSummary>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<NetworkTransactionResponse>, ApiError> {
    access::require_admin(&current)?;
    let socket = require_privd(&state)?;
    let response = system::query(
        socket,
        &PrivdRequest::NetworkConfigStatus {
            transaction_id: id.clone(),
        },
    )
    .await
    .map_err(|error| {
        tracing::warn!(error, "特权助手事务状态请求失败");
        ApiError::PrivdUnavailable
    })?;
    match response {
        PrivdResponse::NetworkConfigPhase {
            transaction_id,
            name,
            phase,
            rollback_at,
            detail,
        } => Ok(Json(NetworkTransactionResponse {
            transaction_id,
            name,
            phase,
            rollback_at,
            detail,
        })),
        PrivdResponse::Error {
            code: PrivdErrorCode::TransactionNotFound,
            message,
        } => {
            tracing::info!(message, id, "网络事务不存在");
            Err(ApiError::NetworkTransactionNotFound)
        }
        PrivdResponse::Error { code, message } => Err(map_network_error(code, message)),
        other => {
            tracing::warn!(?other, "特权助手返回了不匹配的事务响应");
            Err(ApiError::PrivdUnavailable)
        }
    }
}

fn require_privd(state: &ApiState) -> Result<&Path, ApiError> {
    state
        .privd_socket
        .as_deref()
        .ok_or(ApiError::PrivdUnavailable)
}

fn map_network_error(code: PrivdErrorCode, message: String) -> ApiError {
    match code {
        PrivdErrorCode::InvalidRequest | PrivdErrorCode::ConfigInvalid => {
            ApiError::Validation(message)
        }
        PrivdErrorCode::TransactionNotFound => ApiError::NetworkTransactionNotFound,
        PrivdErrorCode::OperationFailed => ApiError::ConflictMessage(message),
        PrivdErrorCode::ApplyUncertain => ApiError::NetworkApplyUncertain,
        _ => ApiError::PrivdUnavailable,
    }
}

async fn audit_network(
    state: &ApiState,
    current: &UserSummary,
    source_ip: &str,
    action: &str,
    target: &str,
    outcome: AuditOutcome,
    detail: Option<String>,
) {
    audit::record(
        &state.database,
        audit::AuditRecord {
            actor_id: Some(&current.id),
            actor_name: &current.username,
            action,
            target: Some(target),
            outcome,
            detail,
            source_ip: Some(source_ip.to_owned()),
        },
    )
    .await;
}
