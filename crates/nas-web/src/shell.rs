//! 单 Canvas 的应用壳、导航排版与连接状态。

use gpui::{Font, FontFallbacks, Window, div, prelude::*, px, rgb};

use crate::platform::ServerStatus;

pub(super) const PANEL: u32 = 0xffffff;
pub(super) const BORDER: u32 = 0xdce3ed;
pub(super) const MUTED: u32 = 0x4f5f75;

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
        ServerStatus::Ready(_) => 0x216047,
        ServerStatus::Unavailable => 0x8d3b29,
        _ => MUTED,
    };
    let sidebar = div()
        .flex()
        .flex_col()
        .flex_none()
        .gap_4()
        .p(px(16.))
        .bg(rgb(PANEL))
        .border_color(rgb(BORDER))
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
                .border_color(rgb(BORDER))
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
        .bg(rgb(0xf5f7fa))
        .text_color(rgb(0x192230))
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
