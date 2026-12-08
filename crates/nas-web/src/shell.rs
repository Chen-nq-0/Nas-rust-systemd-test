//! 单 Canvas 的应用壳、导航排版与连接状态。

use gpui::{Div, Font, FontFallbacks, FontWeight, Window, div, prelude::*, px, rgb};

use crate::{neon, platform::ServerStatus, theme};

#[allow(dead_code)]
pub(super) fn sidebar() -> u32 {
    theme::v3().surface
}
#[allow(dead_code)]
pub(super) fn sidebar_highlight() -> u32 {
    theme::v3().hair
}
#[allow(dead_code)]
pub(super) fn field() -> u32 {
    theme::v3().sunken
}
pub(super) fn accent_hover() -> u32 {
    theme::v3().accent
}
pub(super) fn panel() -> u32 {
    theme::v3().surface
}
pub(super) fn border() -> u32 {
    theme::v3().hair
}
pub(super) fn muted() -> u32 {
    theme::v3().t2
}
pub(super) fn text() -> u32 {
    theme::v3().t1
}
#[allow(dead_code)]
pub(super) fn bg() -> u32 {
    theme::v3().bg
}
pub(super) fn success() -> u32 {
    theme::v3().green
}
pub(super) fn danger() -> u32 {
    theme::v3().red
}
pub(super) fn warning() -> u32 {
    theme::v3().amber
}
pub(super) fn accent() -> u32 {
    theme::v3().accent
}
pub(super) fn accent_text() -> u32 {
    0x05121a
}
pub(super) fn subtle() -> u32 {
    theme::v3().sunken
}
pub(super) fn border_strong() -> u32 {
    theme::v3().hair_2
}
pub(super) fn accent_soft() -> u32 {
    theme::v3().cyan_dim
}
pub(super) fn accent_soft_border() -> u32 {
    theme::v3().hair_2
}
pub(super) fn warning_soft() -> u32 {
    theme::v3().amber_dim
}
pub(super) fn danger_soft() -> u32 {
    theme::v3().red_dim
}

/// 统一卡片：panel 背景、1px 边框、12 圆角、16 内边距、轻阴影。
pub(super) fn card() -> Div {
    // v3：实色面板 + 细边框 + 14px 圆角 + 顶部高光线 + 深阴影。
    let p = theme::v3();
    div()
        .relative()
        .overflow_hidden()
        .w_full()
        .flex()
        .flex_col()
        .gap_3()
        .p(px(theme::V3_SPACE_4))
        .border_1()
        .border_color(rgb(p.hair))
        .rounded(px(theme::V3_RADIUS_XL))
        .bg(rgb(p.surface))
        .shadow(neon::panel_shadow())
        .child(neon::top_highlight())
}

/// macOS 式卡片阴影：低透明度、大模糊半径，让内容浮在背景上。
pub(super) fn card_shadow() -> Vec<gpui::BoxShadow> {
    neon::panel_shadow()
}

#[allow(dead_code)]
pub(super) fn hover_shadow() -> Vec<gpui::BoxShadow> {
    neon::panel_hover_shadow()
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
    // v3 空状态：实色面板 + 细边框，标题主色、说明次色。
    let p = theme::v3();
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_2()
        .p(px(theme::V3_SPACE_6))
        .border_1()
        .border_color(rgb(p.hair))
        .rounded(px(theme::V3_RADIUS_LG))
        .bg(rgb(p.surface))
        .child(
            div()
                .text_size(px(theme::V3_FS_14))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(p.t1))
                .child(title.into()),
        )
        .child(
            div()
                .text_size(px(theme::V3_FS_12))
                .text_color(rgb(p.t2))
                .child(hint_text.into()),
        )
}

pub(super) fn compact(window: &Window) -> bool {
    window.viewport_size().width < px(720.)
}

pub(super) fn layout(
    window: &Window,
    title: &'static str,
    status: &ServerStatus,
    header_action: Option<gpui::AnyElement>,
    navigation: impl IntoElement,
    page: impl IntoElement,
) -> impl IntoElement {
    let compact = compact(window);
    let sidebar = div()
        .flex()
        .flex_col()
        .flex_none()
        .gap_4()
        .p(px(theme::V3_SPACE_4))
        // 侧栏比背景略亮一档（背景 #05060A / 侧栏 surface / 面板 surface），
        // 靠 1px 分隔线拉开层次，避免与内容区面板同色糊成一片。
        .bg(rgb(theme::v3().surface))
        .border_color(rgb(theme::v3().hair))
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
                .pb(px(theme::V3_SPACE_4))
                .border_b_1()
                .border_color(rgb(theme::v3().hair))
                .child(
                    // 标题光晕（方案 B）：8px 圆角矩形 + 低 alpha 青色 box-shadow。
                    div()
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(theme::V3_RADIUS_MD))
                        .text_size(px(theme::V3_FS_26))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(theme::v3().t1))
                        .shadow(neon::title_glow())
                        .child(title),
                )
                // 标题行状态胶囊：共享页自带「Samba 运行中 · 已加载 N 个共享」，
                // 这里不再重复，避免同一件事两处两种语言。
                .children((title != "共享").then(|| {
                    neon::status_pill(
                        status.label(),
                        match status {
                            ServerStatus::Ready(_) => neon::Tone::Green,
                            ServerStatus::Unavailable => neon::Tone::Red,
                            _ => neon::Tone::Muted,
                        },
                    )
                }))
                // 页面主动作贴右上角（如「刷新」），符合常规后台操作习惯。
                .children(
                    header_action
                        .map(|action| div().ml_auto().flex().items_center().gap_2().child(action)),
                ),
        )
        // 内容自适应宽度：外层占满剩余空间，内层限 1240 且 mx_auto 居中，
        // 两侧留白对称，卡片延伸到接近窗口右边。
        .child(
            div()
                .flex_grow(1.0)
                .min_w(px(0.))
                .overflow_hidden()
                .child(div().w_full().max_w(px(1240.)).mx_auto().child(page)),
        );
    let p = theme::v3();
    div()
        .id("prototype")
        .relative()
        .size_full()
        .overflow_y_scroll()
        .bg(rgb(p.bg))
        .text_color(rgb(p.t1))
        .font(Font {
            family: "Inter".into(),
            fallbacks: Some(FontFallbacks::from_fonts(vec!["Noto Sans SC".to_owned()])),
            ..Default::default()
        })
        // v3 背景层：44px 网格 + 三处柔和光晕（box-shadow 模拟 radial-gradient）。
        .child(neon::backdrop())
        .child(
            div()
                .relative()
                .w_full()
                .min_h(window.viewport_size().height)
                .flex()
                .when(compact, |shell| shell.flex_col())
                .child(sidebar)
                .child(content),
        )
}
