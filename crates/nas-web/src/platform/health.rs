//! 同源健康检查与 M0 验收服务识别。

use nas_protocol::{HEALTH_PATH, HealthResponse};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use web_sys::{AbortSignal, RequestInit, RequestMode, Response};

pub(crate) enum ServerStatus {
    Checking,
    Ready(HealthResponse),
    Fixture,
    Unavailable,
}

impl ServerStatus {
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::Checking => "正在连接服务",
            Self::Ready(_) => "服务就绪",
            Self::Fixture => "M0 验收模式",
            Self::Unavailable => "服务暂不可用",
        }
    }
}

pub(crate) async fn read_server_status() -> ServerStatus {
    let Some(response) = fetch("GET", HEALTH_PATH).await else {
        return ServerStatus::Unavailable;
    };
    if response.status() == 404
        && let Some(fixture) = fetch("HEAD", super::files::DOWNLOAD_PATH).await
        && fixture.ok()
        && fixture
            .headers()
            .get("Content-Disposition")
            .ok()
            .flatten()
            .as_deref()
            == Some("attachment; filename=\"rust-nas-check.txt\"")
    {
        return ServerStatus::Fixture;
    }
    if !response.ok() {
        return ServerStatus::Unavailable;
    }
    let Ok(text) = response.text() else {
        return ServerStatus::Unavailable;
    };
    let Ok(value) = JsFuture::from(text).await else {
        return ServerStatus::Unavailable;
    };
    value
        .as_string()
        .and_then(|body| serde_json::from_str(&body).ok())
        .map_or(ServerStatus::Unavailable, ServerStatus::Ready)
}

async fn fetch(method: &str, path: &str) -> Option<Response> {
    let window = web_sys::window()?;
    let request = RequestInit::new();
    request.set_method(method);
    request.set_mode(RequestMode::SameOrigin);
    request.set_signal(Some(&AbortSignal::timeout_with_u32(3000)));
    let value = JsFuture::from(window.fetch_with_str_and_init(path, &request))
        .await
        .ok()?;
    value.dyn_into().ok()
}
