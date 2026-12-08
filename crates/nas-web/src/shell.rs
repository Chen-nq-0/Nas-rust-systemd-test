//! 单 Canvas 的应用壳、导航排版与连接状态。

use gpui::{Font, FontFallbacks, Window, div, prelude::*, px, rgb};

use crate::{platform::ServerStatus, theme};

pub(super) fn panel() -> u32 {
    theme::palette().panel
}
pub(super) fn border() -> u32 {
    theme::palette().border
}
pub(super) fn muted() -> u32 {
    theme::palette().muted
}
pub(super) fn text() -> u32 {
    theme::palette().text
}
pub(super) fn bg() -> u32 {
    theme::palette().bg
}
pub(super) fn success() -> u32 {
    theme::palette().success
}
pub(super) fn danger() -> u32 {
    theme::palette().danger
}
pub(super) fn warning() -> u32 {
    theme::palette().warning
}
pub(super) fn accent() -> u32 {
    theme::palette().accent
}
pub(super) fn subtle() -> u32 {
    theme::palette().subtle
}
pub(super) fn border_strong() -> u32 {
    theme::palette().border_strong
}
pub(super) fn accent_soft() -> u32 {
    theme::palette().accent_soft
}
pub(super) fn accent_soft_border() -> u32 {
    theme::palette().accent_soft_border
}
pub(super) fn warning_soft() -> u32 {
    theme::palette().warning_soft
}
pub(super) fn danger_soft() -> u32 {
    theme::palette().danger_soft
}

pub(super) fn compact(window: &Window) -> bool {
    window.viewport_size().width < px(720.)
}

pub(super) fn layout(
    window: &Window,
    title: &'static str,
    status: &ServerStatus,
    navigation: impl IntoElement,
    page: impl IntoElement,
) -> impl IntoElement {
    let compact = compact(window);
    let status_color = match status {
        ServerStatus::Ready(_) => success(),
        ServerStatus::Unavailable => danger(),
        _ => muted(),
    };
    let sidebar = div()
        .flex()
        .flex_col()
        .flex_none()
        .gap_4()
        .p(px(16.))
        .bg(rgb(panel()))
        .border_color(rgb(border()))
        .when(compact, |sidebar| sidebar.w_full().border_b_1())
        .when(!compact, |sidebar| sidebar.w(px(192.)).border_r_1())
        .child(div().text_size(px(22.)).child("Rust NAS"))
        .child(navigation);
    let content = div()
        .flex_1()
        .min_w(px(0.))
        .p(px(if compact { 16. } else { 32. }))
        .flex()
        .flex_col()
        .gap_4()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .pb(px(16.))
                .border_b_1()
                .border_color(rgb(border()))
                .child(div().text_size(px(28.)).child(title))
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(status_color))
                        .child(status.label()),
                ),
        )
        .child(div().w_full().max_w(px(720.)).child(page));
    div()
        .id("prototype")
        .size_full()
        .overflow_y_scroll()
        .bg(rgb(bg()))
        .text_color(rgb(text()))
        .font(Font {
            family: "IBM Plex Sans".into(),
            fallbacks: Some(FontFallbacks::from_fonts(vec!["Noto Sans SC".to_owned()])),
            ..Default::default()
        })
        .child(
            div()
                .w_full()
                .min_h(window.viewport_size().height)
                .flex()
                .when(compact, |shell| shell.flex_col())
                .child(sidebar)
                .child(content),
        )
}
