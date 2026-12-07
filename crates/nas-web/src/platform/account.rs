//! 账户自助：登录会话列表、撤销会话与修改密码。

use nas_protocol::{
    AUTH_PASSWORD_PATH, AUTH_SESSIONS_PATH, ChangePasswordRequest, RevokedSessionsResponse,
    SessionInfo, SessionsResponse,
};

use super::http::{get_json, parse_json, response_error, send};

pub(crate) async fn sessions() -> Result<Vec<SessionInfo>, String> {
    let body: SessionsResponse = get_json(AUTH_SESSIONS_PATH).await?;
    Ok(body.sessions)
}

pub(crate) async fn revoke_session(id: i64) -> Result<(), String> {
    let path = format!("{AUTH_SESSIONS_PATH}/{id}");
    let response = send("DELETE", &path, None).await?;
    if response.ok() {
        return Ok(());
    }
    let status = response.status();
    Err(response_error(response, status).await)
}

pub(crate) async fn revoke_other_sessions() -> Result<u64, String> {
    let response = send("DELETE", AUTH_SESSIONS_PATH, None).await?;
    if !response.ok() {
        let status = response.status();
        return Err(response_error(response, status).await);
    }
    let body: RevokedSessionsResponse = parse_json(response).await?;
    Ok(body.revoked)
}

pub(crate) async fn change_password(current: &str, new: &str) -> Result<(), String> {
    let body = serde_json::to_string(&ChangePasswordRequest {
        current_password: current.to_owned(),
        new_password: new.to_owned(),
    })
    .map_err(|error| format!("无法编码请求：{error}"))?;
    let response = send("POST", AUTH_PASSWORD_PATH, Some(body)).await?;
    if response.ok() {
        return Ok(());
    }
    let status = response.status();
    Err(response_error(response, status).await)
}
