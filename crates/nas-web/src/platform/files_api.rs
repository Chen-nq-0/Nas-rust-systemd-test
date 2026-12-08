//! 文件中心 API：浏览、操作、回收站与分片上传。

use nas_protocol::{
    FILE_TRASH_PATH, FILE_UPLOADS_PATH, FILES_PATH, FileEntry, FilesResponse, ListOrder, ListSort,
    PreviewResponse, RenameRequest, TransferRequest, TrashEntry, TrashResponse,
    UploadChunkResponse, UploadStartRequest, UploadStartResponse,
};
use serde_json::json;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

use super::http::{get_json, parse_json, response_error, send};
use super::log_error;
use web_sys::HtmlAnchorElement;

const CHUNK_BYTES: f64 = 4.0 * 1024.0 * 1024.0;

pub(crate) async fn list(
    path: &str,
    sort: ListSort,
    order: ListOrder,
    page: u32,
    page_size: u32,
) -> Result<FilesResponse, String> {
    let sort = serde_json::to_value(sort)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default();
    let order = serde_json::to_value(order)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default();
    let query = format!(
        "{FILES_PATH}?path={}&sort={sort}&order={order}&page={page}&page_size={page_size}",
        encode(path)
    );
    get_json(&query).await
}

pub(crate) async fn preview(path: &str) -> Result<PreviewResponse, String> {
    get_json(&format!("{FILES_PATH}/preview?path={}", encode(path))).await
}

pub(crate) fn download_url(path: &str) -> String {
    format!("{FILES_PATH}/download?path={}", encode(path))
}

/// 通过同源下载地址触发浏览器保存。
pub(crate) fn download(path: &str, name: &str) -> Result<(), String> {
    let document = web_sys::window()
        .and_then(|window| window.document())
        .ok_or_else(|| "页面文档不可用".to_owned())?;
    let anchor = document
        .create_element("a")
        .and_then(|element| element.dyn_into::<HtmlAnchorElement>().map_err(Into::into))
        .map_err(|error| format!("无法创建下载入口：{error:?}"))?;
    anchor.set_href(&download_url(path));
    anchor.set_download(name);
    anchor.click();
    Ok(())
}

pub(crate) async fn mkdir(path: &str) -> Result<FileEntry, String> {
    let body = json!({ "path": path }).to_string();
    let response = send("POST", FILES_PATH, Some(body)).await?;
    if !response.ok() {
        let status = response.status();
        return Err(response_error(response, status).await);
    }
    parse_json(response).await
}

pub(crate) async fn remove(path: &str) -> Result<TrashEntry, String> {
    let response = send(
        "DELETE",
        &format!("{FILES_PATH}?path={}", encode(path)),
        None,
    )
    .await?;
    if !response.ok() {
        let status = response.status();
        return Err(response_error(response, status).await);
    }
    parse_json(response).await
}

pub(crate) async fn trash() -> Result<Vec<TrashEntry>, String> {
    let body: TrashResponse = get_json(FILE_TRASH_PATH).await?;
    Ok(body.entries)
}

pub(crate) async fn restore(id: &str) -> Result<FileEntry, String> {
    let body = json!({ "path": id }).to_string();
    let response = send("POST", &format!("{FILE_TRASH_PATH}/restore"), Some(body)).await?;
    if !response.ok() {
        let status = response.status();
        return Err(response_error(response, status).await);
    }
    parse_json(response).await
}

pub(crate) async fn purge(id: &str) -> Result<(), String> {
    let response = send("DELETE", &format!("{FILE_TRASH_PATH}/{}", encode(id)), None).await?;
    if response.ok() {
        return Ok(());
    }
    let status = response.status();
    Err(response_error(response, status).await)
}

pub(crate) async fn rename(path: &str, name: &str) -> Result<FileEntry, String> {
    let body = serde_json::to_string(&RenameRequest {
        path: path.to_owned(),
        name: name.to_owned(),
    })
    .map_err(|error| format!("无法编码请求：{error}"))?;
    post_entry("/rename", body).await
}

pub(crate) async fn transfer(
    kind: &'static str,
    from: &str,
    to: &str,
) -> Result<FileEntry, String> {
    let body = serde_json::to_string(&TransferRequest {
        from: from.to_owned(),
        to: to.to_owned(),
    })
    .map_err(|error| format!("无法编码请求：{error}"))?;
    post_entry(kind, body).await
}

async fn post_entry(suffix: &str, body: String) -> Result<FileEntry, String> {
    let response = send("POST", &format!("{FILES_PATH}{suffix}"), Some(body)).await?;
    if !response.ok() {
        let status = response.status();
        return Err(response_error(response, status).await);
    }
    parse_json(response).await
}

fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// 分片上传：按 4 MiB 顺序 PUT，返回已发送字节；取消时删除服务端会话。
pub(crate) struct Upload<'a> {
    pub(crate) id: String,
    pub(crate) file: &'a web_sys::File,
    pub(crate) offset: u64,
    pub(crate) canceled: bool,
}

impl<'a> Upload<'a> {
    pub(crate) async fn start(path: &str, file: &'a web_sys::File) -> Result<Self, String> {
        let body = serde_json::to_string(&UploadStartRequest {
            path: path.to_owned(),
        })
        .map_err(|error| format!("无法编码请求：{error}"))?;
        let response = send("POST", FILE_UPLOADS_PATH, Some(body)).await?;
        if !response.ok() {
            let status = response.status();
            return Err(response_error(response, status).await);
        }
        let started: UploadStartResponse = parse_json(response).await?;
        Ok(Self {
            id: started.id,
            file,
            offset: started.received,
            canceled: false,
        })
    }

    pub(crate) fn total(&self) -> u64 {
        self.file.size() as u64
    }

    /// 发送下一片；返回 true 表示全部发送完成。
    pub(crate) async fn step(&mut self) -> Result<bool, String> {
        if self.canceled {
            return Err("上传已取消".to_owned());
        }
        let total = self.total();
        if self.offset >= total {
            return Ok(true);
        }
        let end = (self.offset as f64 + CHUNK_BYTES).min(total as f64);
        let blob = self
            .file
            .slice_with_f64_and_f64(self.offset as f64, end)
            .map_err(|error| format!("无法读取文件片段：{error:?}"))?;
        let bytes = JsFuture::from(blob.array_buffer())
            .await
            .map_err(|error| format!("无法读取文件片段：{error:?}"))?;
        let array = js_sys::Uint8Array::new(&bytes);
        let response = super::http::send_bytes(
            "PUT",
            &format!("{FILE_UPLOADS_PATH}/{}?offset={}", self.id, self.offset),
            array.to_vec(),
        )
        .await?;
        if !response.ok() {
            let status = response.status();
            return Err(response_error(response, status).await);
        }
        let chunk: UploadChunkResponse = parse_json(response).await?;
        self.offset = chunk.received;
        Ok(self.offset >= total)
    }

    pub(crate) async fn commit(self) -> Result<FileEntry, String> {
        let response = send(
            "POST",
            &format!("{FILE_UPLOADS_PATH}/{}/commit", self.id),
            None,
        )
        .await?;
        if !response.ok() {
            let status = response.status();
            return Err(response_error(response, status).await);
        }
        parse_json(response).await
    }

    pub(crate) async fn cancel(self) {
        let _ = JsValue::NULL;
        if let Err(error) = send("DELETE", &format!("{FILE_UPLOADS_PATH}/{}", self.id), None).await
        {
            log_error(&format!("取消上传失败：{error}"));
        }
    }
}
