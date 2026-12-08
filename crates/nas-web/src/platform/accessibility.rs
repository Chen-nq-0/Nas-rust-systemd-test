//! 为 Canvas 控件提供可聚焦的原生链接、按钮和文本输入语义。

use std::cell::RefCell;

use gpui::{Bounds, Pixels};
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Element, HtmlElement};

use super::{PlatformEvent, RowActionKind, document, listen};

thread_local! {
    static TEXT_INPUT_LABEL: RefCell<Option<String>> = const { RefCell::new(None) };
    /// 当前页面需要暴露的原生行内按钮：key、label、事件。
    static ROW_ACTIONS: RefCell<Vec<RowAction>> = const { RefCell::new(Vec::new()) };
    static ROW_CONTAINER: RefCell<Option<Element>> = const { RefCell::new(None) };
}

struct RowAction {
    key: String,
    label: String,
}

pub(crate) const INPUT_OUTLINE: &str = "nas-input-outline";
pub(crate) const FILE_PICK: &str = "nas-file-pick";
pub(crate) const FILE_UPLOAD: &str = "nas-file-upload";
pub(crate) const FILE_DOWNLOAD: &str = "nas-file-download";

fn element(tag: &str, id: &str) -> Result<Element, JsValue> {
    let node = document()
        .ok_or_else(|| JsValue::from_str("页面文档不可用"))?
        .create_element(tag)?;
    node.set_id(id);
    Ok(node)
}

pub(crate) fn install_accessibility(
    routes: &[(&str, &str, &str)],
    sender: async_channel::Sender<PlatformEvent>,
    mut pick_file: impl FnMut() + 'static,
    mut upload_file: impl FnMut() + 'static,
    mut download_file: impl FnMut() + 'static,
) -> Result<(), JsValue> {
    let document = document().ok_or_else(|| JsValue::from_str("页面文档不可用"))?;
    let body = document
        .body()
        .ok_or_else(|| JsValue::from_str("页面正文不可用"))?;
    let canvas = document
        .query_selector("body > canvas")?
        .ok_or_else(|| JsValue::from_str("绘图区域不可用"))?;
    let input = document
        .query_selector("body > textarea")?
        .ok_or_else(|| JsValue::from_str("文本输入区域不可用"))?;
    canvas.set_attribute("aria-hidden", "true")?;
    input.set_id("nas-ime");
    input.set_attribute("aria-label", "中文输入测试")?;
    let shell_sender = sender.clone();
    let input_sender = sender.clone();
    listen(input.as_ref(), "focus", move |_| {
        if let Err(error) = input_sender.try_send(PlatformEvent::FocusTextField) {
            super::log_error(&format!("无法同步文本焦点：{error}"));
        }
    })?;

    let nav = element("nav", "nas-nav")?;
    nav.set_attribute("aria-label", "页面导航")?;
    listen(nav.as_ref(), "focusin", move |_| {
        if let Err(error) = sender.try_send(PlatformEvent::BlurTextField) {
            super::log_error(&format!("无法同步导航焦点：{error}"));
        }
    })?;
    for &(id, path, label) in routes {
        let link = element("a", id)?;
        link.set_attribute("href", &format!("#{path}"))?;
        add_control_label(&link, label)?;
        nav.append_child(&link)?;
    }

    for (id, label, event) in [
        (
            "nas-shell-theme",
            "切换主题",
            PlatformEvent::RowAction(RowActionKind::CycleTheme),
        ),
        (
            "nas-shell-motion",
            "切换动效偏好",
            PlatformEvent::RowAction(RowActionKind::CycleMotion),
        ),
        (
            "nas-shell-notifications",
            "打开通知中心",
            PlatformEvent::RowAction(RowActionKind::ToggleNotifications),
        ),
    ] {
        let button = element("button", id)?;
        button.set_attribute("type", "button")?;
        button.set_attribute("class", "nas-visually-hidden")?;
        add_control_label(&button, label)?;
        let sender = shell_sender.clone();
        listen(button.as_ref(), "click", move |_| {
            let _ = sender.try_send(event.clone());
        })?;
        nav.append_child(&button)?;
    }

    let row_container = element("div", "nas-row-actions")?;
    row_container.set_attribute("class", "nas-row-actions")?;
    body.append_child(&row_container)?;
    ROW_CONTAINER.with(|slot| *slot.borrow_mut() = Some(row_container));

    let main = element("main", "nas-a11y-main")?;
    main.set_attribute("aria-labelledby", "nas-heading")?;
    let heading = element("h1", "nas-heading")?;
    let description = element("p", "nas-description")?;
    for text in [&heading, &description] {
        text.set_attribute("class", "nas-visually-hidden")?;
        main.append_child(text)?;
    }

    for id in [
        "nas-box-username",
        "nas-box-password",
        "nas-box-password-toggle",
        "nas-box-confirm",
        "nas-box-account-current",
        "nas-box-account-new",
        "nas-box-account-confirm",
        "nas-box-users-username",
        "nas-box-users-password",
        "nas-box-files-dir",
        "nas-box-files-name",
        "nas-box-files-target",
        "nas-box-network-candidate-name",
        "nas-box-network-candidate-match",
        "nas-box-network-candidate-address",
        "nas-box-network-candidate-gateway",
        "nas-box-network-candidate-dns",
        "nas-account-password-submit",
        "nas-account-revoke-others",
        "nas-jobs-refresh",
        "nas-jobs-optimize",
        "nas-audit-refresh",
        "nas-audit-more",
        "nas-box-submit",
        "nas-box-logout",
    ] {
        let marker = element("div", id)?;
        marker.set_attribute("class", "nas-canvas-control")?;
        main.append_child(&marker)?;
    }

    let outline = element("div", INPUT_OUTLINE)?;
    outline.set_attribute("aria-hidden", "true")?;
    main.append_child(&outline)?;

    let file_actions = element("div", "nas-file-actions")?;
    let pick = element("button", FILE_PICK)?;
    pick.set_attribute("type", "button")?;
    add_control_label(&pick, "选择文件")?;
    listen(pick.as_ref(), "click", move |_| pick_file())?;
    file_actions.append_child(&pick)?;
    let upload = element("button", FILE_UPLOAD)?;
    upload.set_attribute("type", "button")?;
    upload.set_attribute("aria-disabled", "true")?;
    add_control_label(&upload, "上传测试文件")?;
    listen(upload.as_ref(), "click", move |_| upload_file())?;
    file_actions.append_child(&upload)?;
    let download = element("button", FILE_DOWNLOAD)?;
    download.set_attribute("type", "button")?;
    add_control_label(&download, "下载测试文件")?;
    listen(download.as_ref(), "click", move |_| download_file())?;
    file_actions.append_child(&download)?;
    main.append_child(&file_actions)?;

    let status = element("p", "nas-status")?;
    status.set_attribute("class", "nas-visually-hidden")?;
    status.set_attribute("role", "status")?;
    main.append_child(&status)?;

    let connection = element("p", "nas-connection-status")?;
    connection.set_attribute("class", "nas-visually-hidden")?;
    connection.set_attribute("role", "status")?;
    main.append_child(&connection)?;
    let metrics = element("p", "nas-metrics-summary")?;
    metrics.set_attribute("class", "nas-visually-hidden")?;
    main.append_child(&metrics)?;

    body.insert_before(&nav, Some(&canvas))?;
    body.insert_before(&main, Some(&canvas))?;
    Ok(())
}

fn add_control_label(control: &Element, label: &str) -> Result<(), JsValue> {
    control.set_attribute("class", "nas-canvas-control")?;
    control.set_attribute("aria-label", label)?;
    Ok(())
}

pub(crate) fn set_accessible_page(
    current_link: &str,
    title: &str,
    description: &str,
    has_text_field: bool,
    has_file_actions: bool,
) -> Result<(), JsValue> {
    let Some(document) = document() else {
        return Ok(());
    };
    if let Some(nav) = document.get_element_by_id("nas-nav") {
        let mut child = nav.first_element_child();
        while let Some(link) = child {
            if link.id() == current_link {
                link.set_attribute("aria-current", "page")?;
            } else {
                link.remove_attribute("aria-current")?;
            }
            child = link.next_element_sibling();
        }
    }
    document.set_title(&format!("Rust NAS · {title}"));
    let active = document.active_element();
    let file_actions = document.get_element_by_id("nas-file-actions");
    let focus_leaves_page = active.as_ref().is_some_and(|element| {
        (!has_text_field && element.id() == "nas-ime")
            || (!has_file_actions
                && file_actions
                    .as_ref()
                    .is_some_and(|actions| actions.contains(Some(element))))
    });
    if focus_leaves_page && let Some(link) = document.get_element_by_id(current_link) {
        link.dyn_into::<HtmlElement>()?.focus()?;
    }

    for (id, text) in [("nas-heading", title), ("nas-description", description)] {
        if let Some(node) = document.get_element_by_id(id) {
            node.set_text_content(Some(text));
        }
    }
    for (id, hidden) in [
        (INPUT_OUTLINE, !has_text_field),
        ("nas-file-actions", !has_file_actions),
    ] {
        if let Some(node) = document.get_element_by_id(id) {
            node.toggle_attribute_with_force("hidden", hidden)?;
        }
    }
    if let Some(input) = document.get_element_by_id("nas-ime") {
        input.toggle_attribute_with_force("hidden", !has_text_field)?;
    }
    Ok(())
}

/// 输入框获得焦点时，把独立语义标签同步到隐藏的 IME textarea。
pub(crate) fn set_text_input_label(label: &str) {
    TEXT_INPUT_LABEL.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.as_deref() == Some(label) {
            return;
        }
        if let Some(input) = document().and_then(|document| document.get_element_by_id("nas-ime"))
            && let Err(error) = input.set_attribute("aria-label", label)
        {
            super::log_error(&format!("无法同步输入框标签：{error:?}"));
            return;
        }
        *slot = Some(label.to_owned());
    });
}

pub(crate) fn set_auth_status(message: &str) {
    let Some(document) = document() else {
        return;
    };
    if let Some(status) = document.get_element_by_id("nas-auth-status") {
        status.set_text_content(Some(message));
        return;
    }
    let Some(body) = document.body() else {
        return;
    };
    let Ok(status) = document.create_element("p") else {
        return;
    };
    status.set_id("nas-auth-status");
    let _ = status.set_attribute("class", "nas-visually-hidden");
    let _ = status.set_attribute("role", "status");
    status.set_text_content(Some(message));
    let _ = body.append_child(&status);
}

pub(crate) fn set_connection_status(message: &str) {
    if let Some(status) =
        document().and_then(|document| document.get_element_by_id("nas-connection-status"))
    {
        status.set_text_content(Some(message));
    }
}

pub(crate) fn announce(message: &str) {
    if let Some(status) = document().and_then(|document| document.get_element_by_id("nas-status")) {
        status.set_text_content(Some(message));
    }
}

/// GPUI 的绘制坐标与固定定位元素都以页面视口为基准。
pub(crate) fn position_control(id: &str, bounds: Bounds<Pixels>) {
    if let Some(control) = document().and_then(|document| document.get_element_by_id(id)) {
        let style = format!(
            "left:{}px;top:{}px;width:{}px;height:{}px",
            f32::from(bounds.origin.x),
            f32::from(bounds.origin.y),
            f32::from(bounds.size.width),
            f32::from(bounds.size.height),
        );
        if control.get_attribute("style").as_deref() != Some(&style)
            && let Err(error) = control.set_attribute("style", &style)
        {
            super::log_error(&format!("无法同步控件位置：{error:?}"));
        }
    }
}

pub(crate) fn set_upload_available(available: bool) {
    if let Some(button) = document().and_then(|document| document.get_element_by_id(FILE_UPLOAD))
        && let Err(error) =
            button.set_attribute("aria-disabled", if available { "false" } else { "true" })
    {
        super::log_error(&format!("无法同步上传按钮状态：{error:?}"));
    }
}

/// 声明当前页面的行内操作：每个操作生成一个可聚焦的原生按钮，绘制时同步位置。
/// 页面切换时传入空列表即可清空。
pub(crate) fn set_row_actions(actions: Vec<(String, String, PlatformEvent)>) {
    let Some(document) = document() else {
        return;
    };
    let Some(container) = ROW_CONTAINER.with(|slot| slot.borrow().clone()) else {
        return;
    };
    let same = ROW_ACTIONS.with(|slot| {
        let slot = slot.borrow();
        slot.len() == actions.len()
            && slot
                .iter()
                .zip(actions.iter())
                .all(|(existing, next)| existing.key == next.0 && existing.label == next.1)
    });
    if same {
        return;
    }
    while let Some(child) = container.first_child() {
        let _ = container.remove_child(&child);
    }
    let mut built = Vec::with_capacity(actions.len());
    for (key, label, event) in actions {
        let Ok(button) = document.create_element("button") else {
            continue;
        };
        button.set_id(&format!("nas-row-{key}"));
        let _ = button.set_attribute("type", "button");
        let _ = button.set_attribute("class", "nas-row-action");
        let _ = button.set_attribute("aria-label", &label);
        button.set_text_content(Some(&label));
        let sender = super::events_sender();
        let click_event = event.clone();
        if listen(button.as_ref(), "click", move |_| {
            let _ = sender.try_send(click_event.clone());
        })
        .is_err()
        {
            continue;
        }
        let _ = container.append_child(&button);
        built.push(RowAction { key, label });
    }
    ROW_ACTIONS.with(|slot| *slot.borrow_mut() = built);
}

/// 把行内操作的可见按钮同步到 Canvas 中对应按钮的位置；未绘制的行保持隐藏。
pub(crate) fn position_row_action(key: &str, bounds: Bounds<Pixels>) {
    let style = format!(
        "left:{}px;top:{}px;width:{}px;height:{}px",
        f32::from(bounds.origin.x),
        f32::from(bounds.origin.y),
        f32::from(bounds.size.width),
        f32::from(bounds.size.height),
    );
    ROW_ACTIONS.with(|slot| {
        let slot = slot.borrow();
        if !slot.iter().any(|action| action.key == key) {
            return;
        }
        if let Some(button) =
            document().and_then(|d| d.get_element_by_id(&format!("nas-row-{key}")))
        {
            let _ = button.set_attribute("style", &style);
            let _ = button.remove_attribute("hidden");
        }
    });
}
