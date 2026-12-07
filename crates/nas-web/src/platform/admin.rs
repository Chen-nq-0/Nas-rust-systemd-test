//! 管理员操作：用户列表与更新、删除，以及审计事件查询。

use nas_protocol::{
    AUDIT_PATH, AuditResponse, CreateUserRequest, PruneAuditRequest, PruneAuditResponse,
    USERS_PATH, UpdateUserRequest, UserRole, UserSummary, UsersResponse,
};

use super::http::{get_json, parse_json, response_error, send};

pub(crate) async fn users() -> Result<Vec<UserSummary>, String> {
    let body: UsersResponse = get_json(USERS_PATH).await?;
    Ok(body.users)
}

pub(crate) async fn update_user(
    id: &str,
    role: Option<UserRole>,
    disabled: Option<bool>,
) -> Result<UserSummary, String> {
    let body = serde_json::to_string(&UpdateUserRequest { role, disabled })
        .map_err(|error| format!("无法编码请求：{error}"))?;
    let path = format!("{USERS_PATH}/{id}");
    let response = send("PATCH", &path, Some(body)).await?;
    if !response.ok() {
        let status = response.status();
        return Err(response_error(response, status).await);
    }
    parse_json(response).await
}

pub(crate) async fn delete_user(id: &str) -> Result<(), String> {
    let path = format!("{USERS_PATH}/{id}");
    let response = send("DELETE", &path, None).await?;
    if response.ok() {
        return Ok(());
    }
    let status = response.status();
    Err(response_error(response, status).await)
}

pub(crate) async fn audit(limit: i64, before: Option<i64>) -> Result<AuditResponse, String> {
    let path = match before {
        Some(before) => format!("{AUDIT_PATH}?limit={limit}&before={before}"),
        None => format!("{AUDIT_PATH}?limit={limit}"),
    };
    get_json(&path).await
}

pub(crate) async fn create_user(
    username: &str,
    password: &str,
    role: UserRole,
) -> Result<UserSummary, String> {
    let body = serde_json::to_string(&CreateUserRequest {
        username: username.to_owned(),
        password: password.to_owned(),
        role,
    })
    .map_err(|error| format!("无法编码请求：{error}"))?;
    let response = send("POST", USERS_PATH, Some(body)).await?;
    if !response.ok() {
        let status = response.status();
        return Err(response_error(response, status).await);
    }
    parse_json(response).await
}

pub(crate) async fn prune_audit(before: Option<i64>) -> Result<u64, String> {
    let body = serde_json::to_string(&PruneAuditRequest { before })
        .map_err(|error| format!("无法编码请求：{error}"))?;
    let response = send("POST", &format!("{AUDIT_PATH}/prune"), Some(body)).await?;
    if !response.ok() {
        let status = response.status();
        return Err(response_error(response, status).await);
    }
    let pruned: PruneAuditResponse = parse_json(response).await?;
    Ok(pruned.removed)
}
