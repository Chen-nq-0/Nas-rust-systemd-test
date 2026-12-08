//! 同源 JSON 请求的共用实现：认证、任务与账户页面都经由这里访问 API。

use nas_protocol::ErrorResponse;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{AbortSignal, Headers, RequestCredentials, RequestInit, RequestMode, Response};

pub(crate) async fn get_json<T>(path: &str) -> Result<T, String>
where
    T: serde::de::DeserializeOwned,
{
    let response = send("GET", path, None).await?;
    if !response.ok() {
        let status = response.status();
        return Err(response_error(response, status).await);
    }
    parse_json(response).await
}

pub(crate) async fn parse_json<T>(response: Response) -> Result<T, String>
where
    T: serde::de::DeserializeOwned,
{
    let text = read_text(response).await?;
    serde_json::from_str(&text).map_err(|error| format!("响应格式错误：{error}"))
}

pub(crate) async fn response_error(response: Response, status: u16) -> String {
    match read_text(response).await {
        Ok(text) => serde_json::from_str::<ErrorResponse>(&text)
            .map(|error| error.error.message)
            .unwrap_or_else(|_| format!("请求失败：HTTP {status}")),
        Err(_) => format!("请求失败：HTTP {status}"),
    }
}

async fn read_text(response: Response) -> Result<String, String> {
    let text = response.text().map_err(|_| "无法读取响应".to_owned())?;
    JsFuture::from(text)
        .await
        .map_err(|_| "无法读取响应文本".to_owned())?
        .as_string()
        .ok_or_else(|| "响应文本类型无效".to_owned())
}

pub(crate) async fn send(
    method: &str,
    path: &str,
    body: Option<String>,
) -> Result<Response, String> {
    send_with_headers(method, path, body, Vec::new()).await
}

/// 需要确认头或 If-Match 的请求。
pub(crate) async fn send_with_headers(
    method: &str,
    path: &str,
    body: Option<String>,
    headers: Vec<(&str, String)>,
) -> Result<Response, String> {
    let window = web_sys::window().ok_or_else(|| "浏览器窗口不可用".to_owned())?;
    let init = RequestInit::new();
    init.set_method(method);
    init.set_mode(RequestMode::SameOrigin);
    init.set_credentials(RequestCredentials::SameOrigin);
    init.set_signal(Some(&AbortSignal::timeout_with_u32(8000)));
    if let Some(body) = body {
        let values = Headers::new().map_err(|_| "无法创建请求头".to_owned())?;
        values
            .set("Content-Type", "application/json")
            .map_err(|_| "无法设置请求头".to_owned())?;
        for (name, value) in &headers {
            values
                .set(name, value)
                .map_err(|_| "无法设置请求头".to_owned())?;
        }
        init.set_headers(&values);
        init.set_body(&JsValue::from_str(&body));
    } else if !headers.is_empty() {
        let values = Headers::new().map_err(|_| "无法创建请求头".to_owned())?;
        for (name, value) in &headers {
            values
                .set(name, value)
                .map_err(|_| "无法设置请求头".to_owned())?;
        }
        init.set_headers(&values);
    }
    let value = JsFuture::from(window.fetch_with_str_and_init(path, &init))
        .await
        .map_err(|_| "无法连接主服务".to_owned())?;
    value
        .dyn_into::<Response>()
        .map_err(|_| "响应类型无效".to_owned())
}

/// 发送原始字节体，用于分片上传。
pub(crate) async fn send_bytes(
    method: &str,
    path: &str,
    body: Vec<u8>,
) -> Result<Response, String> {
    let window = web_sys::window().ok_or_else(|| "浏览器窗口不可用".to_owned())?;
    let init = RequestInit::new();
    init.set_method(method);
    init.set_mode(RequestMode::SameOrigin);
    init.set_credentials(RequestCredentials::SameOrigin);
    init.set_signal(Some(&AbortSignal::timeout_with_u32(120_000)));
    let headers = Headers::new().map_err(|_| "无法创建请求头".to_owned())?;
    headers
        .set("Content-Type", "application/octet-stream")
        .map_err(|_| "无法设置请求头".to_owned())?;
    init.set_headers(&headers);
    init.set_body(&js_sys::Uint8Array::from(body.as_slice()));
    let value = JsFuture::from(window.fetch_with_str_and_init(path, &init))
        .await
        .map_err(|_| "无法连接主服务".to_owned())?;
    value
        .dyn_into::<Response>()
        .map_err(|_| "响应类型无效".to_owned())
}
