//! 基于 URL hash 的路由：支持刷新、深链接和浏览器前进/后退。

pub(crate) fn current_route() -> String {
    let Some(window) = web_sys::window() else {
        return "/".to_owned();
    };
    let hash = window.location().hash().unwrap_or_default();
    let route = hash.strip_prefix('#').unwrap_or(&hash);
    if route.is_empty() {
        "/".to_owned()
    } else {
        route.to_owned()
    }
}

pub(crate) fn navigate(route: &str) {
    let Some(window) = web_sys::window() else {
        return;
    };
    if let Err(error) = window.location().set_hash(route) {
        super::log_error(&format!("无法切换路由：{error:?}"));
    }
}

/// 将无效片段改为已知路由，保留当前的历史位置。
pub(crate) fn replace_route(route: &str) {
    if let Some(window) = web_sys::window()
        && let Err(error) = window.location().replace(&format!("#{route}"))
    {
        super::log_error(&format!("无法恢复有效路由：{error:?}"));
    }
}
