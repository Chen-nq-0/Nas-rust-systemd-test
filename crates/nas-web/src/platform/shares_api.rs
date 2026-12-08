//! 共享与 Linux 用户 API：列表、创建、锁定与 SMB 密码。

use nas_protocol::{
    CreateLinuxUserRequest, LINUX_USERS_PATH, LinuxUsersResponse, SHARES_PATH,
    SetLinuxUserLockedRequest, SetSambaPasswordRequest, ShareSpec, SharesResponse,
};

use super::http::{get_json, parse_json, response_error, send};

pub(crate) async fn shares() -> Result<SharesResponse, String> {
    get_json(SHARES_PATH).await
}

pub(crate) async fn linux_users() -> Result<LinuxUsersResponse, String> {
    get_json(LINUX_USERS_PATH).await
}

pub(crate) async fn create_share(spec: &ShareSpec) -> Result<ShareSpec, String> {
    let body = serde_json::to_string(spec).map_err(|error| format!("无法编码请求：{error}"))?;
    let response = send("POST", SHARES_PATH, Some(body)).await?;
    if !response.ok() {
        let status = response.status();
        return Err(response_error(response, status).await);
    }
    parse_json(response).await
}

pub(crate) async fn delete_share(name: &str) -> Result<(), String> {
    let response = send("DELETE", &format!("{SHARES_PATH}/{}", encode(name)), None).await?;
    if response.ok() {
        return Ok(());
    }
    let status = response.status();
    Err(response_error(response, status).await)
}

pub(crate) async fn create_linux_user(name: &str) -> Result<(), String> {
    let body = serde_json::to_string(&CreateLinuxUserRequest {
        name: name.to_owned(),
    })
    .map_err(|error| format!("无法编码请求：{error}"))?;
    post_empty(LINUX_USERS_PATH, body).await
}

pub(crate) async fn set_linux_user_locked(name: &str, locked: bool) -> Result<(), String> {
    let body = serde_json::to_string(&SetLinuxUserLockedRequest { locked })
        .map_err(|error| format!("无法编码请求：{error}"))?;
    post_empty(&format!("{LINUX_USERS_PATH}/{}/lock", encode(name)), body).await
}

pub(crate) async fn delete_linux_user(name: &str) -> Result<(), String> {
    let response = send(
        "DELETE",
        &format!("{LINUX_USERS_PATH}/{}", encode(name)),
        None,
    )
    .await?;
    if response.ok() {
        return Ok(());
    }
    let status = response.status();
    Err(response_error(response, status).await)
}

pub(crate) async fn set_samba_password(name: &str, password: &str) -> Result<(), String> {
    let body = serde_json::to_string(&SetSambaPasswordRequest {
        password: password.to_owned(),
    })
    .map_err(|error| format!("无法编码请求：{error}"))?;
    post_empty(
        &format!("{LINUX_USERS_PATH}/{}/smb-password", encode(name)),
        body,
    )
    .await
}

async fn post_empty(path: &str, body: String) -> Result<(), String> {
    let response = send("POST", path, Some(body)).await?;
    if response.ok() {
        return Ok(());
    }
    let status = response.status();
    Err(response_error(response, status).await)
}

fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}
