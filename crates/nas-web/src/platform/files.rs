//! 通过浏览器 File 和 Fetch API 验证小文件的同源传输。

use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    DragEvent, File, HtmlAnchorElement, HtmlInputElement, RequestInit, RequestMode, Response,
};

use super::{PlatformEvent, document, listen, log_error};

const PICKER_ID: &str = "nas-file-input";
const MAX_UPLOAD_BYTES: u64 = 1024 * 1024;
const UPLOAD_PATH: &str = "/m0-transfer/upload";
pub(super) const DOWNLOAD_PATH: &str = "/m0-transfer/download";

#[derive(Clone)]
pub(crate) struct SelectedFile(File);

impl SelectedFile {
    pub(crate) fn raw(&self) -> &File {
        &self.0
    }

    pub(crate) fn name(&self) -> String {
        self.0.name()
    }

    pub(crate) fn size(&self) -> u64 {
        self.0.size() as u64
    }

    pub(crate) fn within_limit(&self) -> bool {
        self.size() <= MAX_UPLOAD_BYTES
    }
}

pub(crate) fn install_file_inputs(
    sender: async_channel::Sender<PlatformEvent>,
) -> Result<(), JsValue> {
    let document = document().ok_or_else(|| JsValue::from_str("页面文档不可用"))?;
    let body = document
        .body()
        .ok_or_else(|| JsValue::from_str("页面正文不可用"))?;
    let input = document
        .create_element("input")?
        .dyn_into::<HtmlInputElement>()?;
    input.set_type("file");
    input.set_id(PICKER_ID);
    input.set_hidden(true);

    let change_input = input.clone();
    let picker_sender = sender.clone();
    listen(input.as_ref(), "change", move |_| {
        if let Some(file) = change_input.files().and_then(|files| files.get(0)) {
            send(&picker_sender, PlatformEvent::File(SelectedFile(file)));
        }
        // 清除输入元素的值，允许下次再次选中同一个文件。
        change_input.set_value("");
    })?;
    let cancel_sender = sender.clone();
    listen(input.as_ref(), "cancel", move |_| {
        send(&cancel_sender, PlatformEvent::FileNotice("已取消选择文件"));
    })?;
    body.append_child(&input)?;

    listen(document.as_ref(), "dragover", move |event| {
        if event
            .dyn_ref::<DragEvent>()
            .and_then(DragEvent::data_transfer)
            .is_some_and(|transfer| {
                transfer
                    .types()
                    .iter()
                    .any(|kind| kind.as_string().as_deref() == Some("Files"))
            })
        {
            event.prevent_default();
        }
    })?;
    listen(document.as_ref(), "drop", move |event| {
        let Some(files) = event
            .dyn_ref::<DragEvent>()
            .and_then(DragEvent::data_transfer)
            .and_then(|transfer| transfer.files())
        else {
            return;
        };
        if files.length() > 0 {
            event.prevent_default();
        }
        if files.length() > 1 {
            send(&sender, PlatformEvent::FileNotice("请一次拖放一个文件"));
        } else if let Some(file) = files.get(0) {
            send(&sender, PlatformEvent::File(SelectedFile(file)));
        }
    })?;
    Ok(())
}

fn send(sender: &async_channel::Sender<PlatformEvent>, event: PlatformEvent) {
    if let Err(error) = sender.try_send(event) {
        log_error(&format!("无法处理文件操作：{error}"));
        super::announce("文件操作繁忙，请重试");
    }
}

pub(crate) fn open_file_picker() -> Result<(), String> {
    let input = document()
        .and_then(|document| document.get_element_by_id(PICKER_ID))
        .and_then(|element| element.dyn_into::<HtmlInputElement>().ok())
        .ok_or_else(|| "找不到文件选择入口".to_owned())?;
    input
        .show_picker()
        .map_err(|error| format!("浏览器拒绝打开文件选择框：{error:?}"))
}

pub(crate) async fn upload(file: &SelectedFile) -> Result<String, String> {
    let window = web_sys::window().ok_or_else(|| "缺少浏览器窗口".to_owned())?;
    let request = RequestInit::new();
    request.set_method("POST");
    request.set_mode(RequestMode::SameOrigin);
    request.set_body(file.0.as_ref());
    let response = JsFuture::from(window.fetch_with_str_and_init(UPLOAD_PATH, &request))
        .await
        .and_then(JsCast::dyn_into::<Response>)
        .map_err(|error| format!("无法连接文件测试服务：{error:?}"))?;
    if !response.ok() {
        return Err(format!("文件测试服务返回 HTTP {}", response.status()));
    }
    let body = response
        .text()
        .map_err(|error| format!("无法读取上传结果：{error:?}"))?;
    let body = JsFuture::from(body)
        .await
        .map_err(|error| format!("无法读取上传结果：{error:?}"))?
        .as_string()
        .ok_or_else(|| "上传回执无效".to_owned())?;
    let (size, digest) = body
        .trim_end()
        .split_once(' ')
        .ok_or_else(|| "上传回执格式无效".to_owned())?;
    if size.parse::<u64>() != Ok(file.size())
        || digest.len() != 16
        || !digest.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err("上传回执与所选文件不匹配".to_owned());
    }
    Ok(format!("已上传 {size} 字节，FNV-1a {digest}"))
}

pub(crate) fn download_sample() -> Result<(), String> {
    let document = document().ok_or_else(|| "页面文档不可用".to_owned())?;
    let anchor = document
        .create_element("a")
        .and_then(|element| element.dyn_into::<HtmlAnchorElement>().map_err(Into::into))
        .map_err(|error| format!("无法创建下载入口：{error:?}"))?;
    anchor.set_href(DOWNLOAD_PATH);
    anchor.set_download("rust-nas-check.txt");
    anchor.click();
    Ok(())
}
