//! 单 Canvas 的应用壳、导航排版与连接状态。

use gpui::{Div, Font, FontFallbacks, FontWeight, Window, div, prelude::*, px, rgb};

use crate::{platform::ServerStatus, theme};

pub(super) fn sidebar() -> u32 {
    theme::palette().sidebar
}
pub(super) fn sidebar_highlight() -> u32 {
    theme::palette().sidebar_highlight
}
pub(super) fn field() -> u32 {
    theme::palette().field
}
pub(super) fn accent_hover() -> u32 {
    theme::palette().accent_hover
}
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
pub(super) fn accent_text() -> u32 {
    theme::palette().accent_text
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

/// 统一卡片：panel 背景、1px 边框、12 圆角、16 内边距、轻阴影。
pub(super) fn card() -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_2()
        .p(px(16.))
        .border_1()
        .border_color(rgb(border()))
        .rounded(px(12.))
        .bg(rgb(panel()))
        .shadow(card_shadow())
}

/// macOS 式卡片阴影：低透明度、大模糊半径，让内容浮在背景上。
pub(super) fn card_shadow() -> Vec<gpui::BoxShadow> {
    vec![
        gpui::BoxShadow::new(px(0.), px(8.), gpui::hsla(0., 0., 0., 0.06))
            .blur_radius(px(24.))
            .spread_radius(px(-4.)),
    ]
}

pub(super) fn hover_shadow() -> Vec<gpui::BoxShadow> {
    vec![
        gpui::BoxShadow::new(px(0.), px(12.), gpui::hsla(0., 0., 0., 0.12))
            .blur_radius(px(28.))
            .spread_radius(px(-4.)),
    ]
}

/// 区块标题：统一 16 号与顶部留白。
pub(super) fn section_title(label: impl Into<String>) -> Div {
    div()
        .mt(px(12.))
        .text_size(px(17.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(text()))
        .child(label.into())
}

/// 辅助说明文字。
pub(super) fn hint(label: impl Into<String>) -> Div {
    div().text_sm().text_color(rgb(muted())).child(label.into())
}

/// 空状态：说明为什么为空，并给出下一步。
pub(super) fn empty_state(title: impl Into<String>, hint_text: impl Into<String>) -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_1()
        .p(px(16.))
        .border_1()
        .border_color(rgb(border()))
        .rounded_md()
        .bg(rgb(subtle()))
        .child(
            div()
                .text_size(px(14.))
                .text_color(rgb(text()))
                .child(title.into()),
        )
        .child(hint(hint_text.into()))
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
        .bg(rgb(sidebar()))
        .border_color(rgb(sidebar_highlight()))
        .when(compact, |sidebar| sidebar.w_full().border_b_1())
        .when(!compact, |sidebar| sidebar.w(px(216.)).border_r_1())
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
                .gap_3()
                .pb(px(16.))
                .border_b_1()
                .border_color(rgb(border()))
                .child(
                    div()
                        .text_size(px(24.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    div()
                        .px(px(10.))
                        .py(px(4.))
                        .rounded_md()
                        .bg(rgb(subtle()))
                        .text_sm()
                        .text_color(rgb(status_color))
                        .child(status.label()),
                ),
        )
        .child(div().w_full().max_w(px(900.)).child(page));
    div()
        .id("prototype")
        .size_full()
        .overflow_y_scroll()
        .bg(rgb(bg()))
        .text_color(rgb(text()))
        .font(Font {
            family: "Inter".into(),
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
