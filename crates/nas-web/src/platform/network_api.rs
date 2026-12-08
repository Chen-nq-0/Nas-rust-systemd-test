//! 网络中心 API：概览、networkd、防火墙、网络服务与候选配置事务。

use nas_protocol::{
    FirewallResponse, NETWORK_FIREWALL_PATH, NETWORK_NETWORKD_APPLY_PATH,
    NETWORK_NETWORKD_CONFIRM_PATH, NETWORK_NETWORKD_PATH, NETWORK_NETWORKD_PREVIEW_PATH,
    NETWORK_NETWORKD_ROLLBACK_PATH, NETWORK_NETWORKD_TRANSACTION_PATH, NETWORK_OVERVIEW_PATH,
    NETWORK_SERVICES_PATH, NetworkCandidatePreviewRequest, NetworkCandidatePreviewResponse,
    NetworkCandidateSpec, NetworkConfigApplyRequest, NetworkConfigApplyResponse,
    NetworkConfigConfirmRequest, NetworkConfigConfirmResponse, NetworkConfigRollbackRequest,
    NetworkConfigRollbackResponse, NetworkOverviewResponse, NetworkServicesResponse,
    NetworkTransactionResponse, NetworkdConfigsResponse,
};

use super::http::{get_json, parse_json, response_error, send, send_with_headers};

const CONFIRM: &str = "x-nas-confirm";

pub(crate) async fn overview() -> Result<NetworkOverviewResponse, String> {
    get_json(NETWORK_OVERVIEW_PATH).await
}

pub(crate) async fn networkd() -> Result<NetworkdConfigsResponse, String> {
    get_json(NETWORK_NETWORKD_PATH).await
}

pub(crate) async fn firewall() -> Result<FirewallResponse, String> {
    get_json(NETWORK_FIREWALL_PATH).await
}

pub(crate) async fn services() -> Result<NetworkServicesResponse, String> {
    get_json(NETWORK_SERVICES_PATH).await
}

pub(crate) async fn preview(
    spec: &NetworkCandidateSpec,
) -> Result<NetworkCandidatePreviewResponse, String> {
    let body = serde_json::to_string(&NetworkCandidatePreviewRequest { spec: spec.clone() })
        .map_err(|error| format!("无法编码请求：{error}"))?;
    let response = send("POST", NETWORK_NETWORKD_PREVIEW_PATH, Some(body)).await?;
    if !response.ok() {
        let status = response.status();
        return Err(response_error(response, status).await);
    }
    parse_json(response).await
}

pub(crate) async fn apply(name: &str, content: &str) -> Result<NetworkConfigApplyResponse, String> {
    let body = serde_json::to_string(&NetworkConfigApplyRequest {
        name: name.to_owned(),
        content: content.to_owned(),
    })
    .map_err(|error| format!("无法编码请求：{error}"))?;
    let response = send_with_headers(
        "POST",
        NETWORK_NETWORKD_APPLY_PATH,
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

pub(crate) async fn confirm(transaction_id: &str) -> Result<NetworkConfigConfirmResponse, String> {
    let body = serde_json::to_string(&NetworkConfigConfirmRequest {
        transaction_id: transaction_id.to_owned(),
    })
    .map_err(|error| format!("无法编码请求：{error}"))?;
    let response = send("POST", NETWORK_NETWORKD_CONFIRM_PATH, Some(body)).await?;
    if !response.ok() {
        let status = response.status();
        return Err(response_error(response, status).await);
    }
    parse_json(response).await
}

pub(crate) async fn rollback(
    transaction_id: &str,
) -> Result<NetworkConfigRollbackResponse, String> {
    let body = serde_json::to_string(&NetworkConfigRollbackRequest {
        transaction_id: transaction_id.to_owned(),
    })
    .map_err(|error| format!("无法编码请求：{error}"))?;
    let response = send("POST", NETWORK_NETWORKD_ROLLBACK_PATH, Some(body)).await?;
    if !response.ok() {
        let status = response.status();
        return Err(response_error(response, status).await);
    }
    parse_json(response).await
}

pub(crate) async fn transaction(
    transaction_id: &str,
) -> Result<NetworkTransactionResponse, String> {
    let path = NETWORK_NETWORKD_TRANSACTION_PATH.replace("{id}", &encode(transaction_id));
    get_json(&path).await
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
