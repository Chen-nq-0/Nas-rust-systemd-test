//! 共享与 Linux 用户 API：列表、创建、编辑、ACL、锁定与 SMB 密码。

use nas_protocol::{
    CreateLinuxUserRequest, LINUX_GROUPS_PATH, LINUX_USERS_PATH, LinuxUsersResponse, SHARES_PATH,
    SetLinuxUserLockedRequest, SetSambaPasswordRequest, SetShareAclRequest, ShareAcl, ShareSpec,
    SharesResponse,
};

use super::http::{get_json, parse_json, response_error, send_with_headers};

const CONFIRM: &str = "x-nas-confirm";

pub(crate) async fn shares() -> Result<SharesResponse, String> {
    get_json(SHARES_PATH).await
}

pub(crate) async fn linux_users() -> Result<LinuxUsersResponse, String> {
    get_json(LINUX_USERS_PATH).await
}

pub(crate) async fn create_share(spec: &ShareSpec) -> Result<ShareSpec, String> {
    let body = serde_json::to_string(spec).map_err(|error| format!("无法编码请求：{error}"))?;
    let response = send_with_headers(
        "POST",
        SHARES_PATH,
        Some(body),
        vec![(CONFIRM, spec.name.clone())],
    )
    .await?;
    if !response.ok() {
        let status = response.status();
        return Err(response_error(response, status).await);
    }
    parse_json(response).await
}

pub(crate) async fn update_share(
    name: &str,
    spec: &ShareSpec,
    revision: &str,
) -> Result<ShareSpec, String> {
    let body = serde_json::to_string(spec).map_err(|error| format!("无法编码请求：{error}"))?;
    let response = send_with_headers(
        "PATCH",
        &format!("{SHARES_PATH}/{}", encode(name)),
        Some(body),
        vec![
            (CONFIRM, name.to_owned()),
            ("If-Match", format!("\"{revision}\"")),
        ],
    )
    .await?;
    if !response.ok() {
        let status = response.status();
        return Err(response_error(response, status).await);
    }
    parse_json(response).await
}

pub(crate) async fn delete_share(name: &str, revision: &str) -> Result<(), String> {
    let response = send_with_headers(
        "DELETE",
        &format!("{SHARES_PATH}/{}", encode(name)),
        None,
        vec![
            (CONFIRM, name.to_owned()),
            ("If-Match", format!("\"{revision}\"")),
        ],
    )
    .await?;
    if response.ok() {
        return Ok(());
    }
    let status = response.status();
    Err(response_error(response, status).await)
}

pub(crate) async fn share_acl(name: &str) -> Result<ShareAcl, String> {
    get_json(&format!("{SHARES_PATH}/{}/acl", encode(name))).await
}

pub(crate) async fn set_share_acl(
    name: &str,
    request: &SetShareAclRequest,
) -> Result<ShareAcl, String> {
    let body = serde_json::to_string(request).map_err(|error| format!("无法编码请求：{error}"))?;
    let response = send_with_headers(
        "PUT",
        &format!("{SHARES_PATH}/{}/acl", encode(name)),
        Some(body),
        vec![(CONFIRM, name.to_owned())],
    )
    .await?;
    if !response.ok() {
        let status = response.status();
        return Err(response_error(response, status).await);
    }
    parse_json(response).await
}

pub(crate) async fn create_group(name: &str) -> Result<(), String> {
    let body = serde_json::to_string(&CreateLinuxUserRequest {
        name: name.to_owned(),
    })
    .map_err(|error| format!("无法编码请求：{error}"))?;
    let response = send_with_headers(
        "POST",
        LINUX_GROUPS_PATH,
        Some(body),
        vec![(CONFIRM, name.to_owned())],
    )
    .await?;
    if response.ok() {
        return Ok(());
    }
    let status = response.status();
    Err(response_error(response, status).await)
}

pub(crate) async fn delete_group(name: &str) -> Result<(), String> {
    let response = send_with_headers(
        "DELETE",
        &format!("{LINUX_GROUPS_PATH}/{}", encode(name)),
        None,
        vec![(CONFIRM, name.to_owned())],
    )
    .await?;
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
    post_empty(LINUX_USERS_PATH, body, name).await
}

pub(crate) async fn set_linux_user_locked(name: &str, locked: bool) -> Result<(), String> {
    let body = serde_json::to_string(&SetLinuxUserLockedRequest { locked })
        .map_err(|error| format!("无法编码请求：{error}"))?;
    post_empty(
        &format!("{LINUX_USERS_PATH}/{}/lock", encode(name)),
        body,
        name,
    )
    .await
}

pub(crate) async fn delete_linux_user(name: &str) -> Result<(), String> {
    let response = send_with_headers(
        "DELETE",
        &format!("{LINUX_USERS_PATH}/{}", encode(name)),
        None,
        vec![(CONFIRM, name.to_owned())],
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
        name,
    )
    .await
}

async fn post_empty(path: &str, body: String, confirm: &str) -> Result<(), String> {
    let response = send_with_headers(
        "POST",
        path,
        Some(body),
        vec![(CONFIRM, confirm.to_owned())],
    )
    .await?;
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
