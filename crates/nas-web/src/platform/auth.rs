//! 同源认证请求：状态探测、首次初始化、登录与登出。

use nas_protocol::{
    AUTH_BOOTSTRAP_PATH, AUTH_LOGIN_PATH, AUTH_LOGOUT_PATH, AUTH_ME_PATH, AUTH_STATUS_PATH,
    AuthStatusResponse, BootstrapRequest, LoginRequest, SessionResponse, UserSummary,
};

use super::http::{get_json, parse_json, response_error, send};

pub(crate) enum AuthProbe {
    Setup,
    Login,
    SignedIn(UserSummary),
}

pub(crate) async fn probe() -> Result<AuthProbe, String> {
    let status: AuthStatusResponse = get_json(AUTH_STATUS_PATH).await?;
    if !status.initialized {
        return Ok(AuthProbe::Setup);
    }
    match session().await? {
        Some(user) => Ok(AuthProbe::SignedIn(user)),
        None => Ok(AuthProbe::Login),
    }
}

pub(crate) async fn session() -> Result<Option<UserSummary>, String> {
    let response = send("GET", AUTH_ME_PATH, None).await?;
    match response.status() {
        200 => {
            let body: SessionResponse = parse_json(response).await?;
            Ok(Some(body.user))
        }
        401 => Ok(None),
        status => Err(response_error(response, status).await),
    }
}

pub(crate) async fn bootstrap(username: &str, password: &str) -> Result<UserSummary, String> {
    let body = serde_json::to_string(&BootstrapRequest {
        username: username.to_owned(),
        password: password.to_owned(),
    })
    .map_err(|error| format!("无法编码请求：{error}"))?;
    login_with(AUTH_BOOTSTRAP_PATH, body).await
}

pub(crate) async fn login(username: &str, password: &str) -> Result<UserSummary, String> {
    let body = serde_json::to_string(&LoginRequest {
        username: username.to_owned(),
        password: password.to_owned(),
    })
    .map_err(|error| format!("无法编码请求：{error}"))?;
    login_with(AUTH_LOGIN_PATH, body).await
}

async fn login_with(path: &str, body: String) -> Result<UserSummary, String> {
    let response = send("POST", path, Some(body)).await?;
    if !response.ok() {
        let status = response.status();
        return Err(response_error(response, status).await);
    }
    let body: SessionResponse = parse_json(response).await?;
    Ok(body.user)
}

pub(crate) async fn logout() -> Result<(), String> {
    let response = send("POST", AUTH_LOGOUT_PATH, None).await?;
    if response.ok() || response.status() == 401 {
        return Ok(());
    }
    let status = response.status();
    Err(response_error(response, status).await)
}
