//! UI v3「深色霓虹科技感」的绘制基元：背景网格、光晕、高光线、三色装饰线、
//! 状态胶囊与呼吸点。
//!
//! 所有绘制都只用固定 GPUI revision 里**已确认存在**的能力：
//!
//! - `linear_gradient(angle, from, to)` —— 只有两个色标（`Background.colors`
//!   是 `[LinearColorStop; 2]`），且 `LinearColorStop` 没有 `From` 实现，
//!   必须用 `linear_color_stop(color, percentage)` 显式构造。
//! - `BoxShadow` —— 走真实高斯模糊近似（Raph Levien 的 blurred rounded rect），
//!   用来替代 v3 稿里做不到的 `radial-gradient` 光晕。
//! - `paint_quad` —— 三色装饰线用分段绘制（1px 细线，无圆角接缝问题）。
//!
//! 刻意**不使用**的四项（GPUI Web 上不存在或不可行）：
//! `backdrop-filter` 背景模糊、径向渐变、渐变文字、文字阴影。

use gpui::{
    Background, BorderStyle, Bounds, BoxShadow, Corners, Div, Edges, FontWeight, Pixels, canvas,
    div, hsla, linear_color_stop, linear_gradient, point, prelude::*, px, quad, rgb, rgba,
};

use crate::theme;

/// 网格线每次绘制的上限，避免超大视口下产生过多图元。
const MAX_GRID_LINES: usize = 64;

/// 语义色种类，决定胶囊与呼吸点的颜色。
///
/// 变体在后续页面铺开时逐步启用（存储/共享/网络等），当前只用到部分。
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tone {
    Green,
    Cyan,
    Violet,
    Amber,
    Red,
    Muted,
}

impl Tone {
    /// 前景色（文字与边框用）。
    fn fg(self) -> u32 {
        let p = theme::v3();
        match self {
            Self::Green => p.green,
            Self::Cyan => p.accent,
            Self::Violet => p.violet,
            Self::Amber => p.amber,
            Self::Red => p.red,
            Self::Muted => p.t2,
        }
    }

    /// 低透明度底色（`0xAARRGGBB`）。
    fn dim(self) -> u32 {
        let p = theme::v3();
        match self {
            Self::Green => p.green_dim,
            Self::Cyan => p.cyan_dim,
            Self::Violet => p.violet_dim,
            Self::Amber => p.amber_dim,
            Self::Red => p.red_dim,
            Self::Muted => p.sunken,
        }
    }
}

/// 两色线性渐变（青 → 蓝）。按钮与 Logo 用。
///
/// 角度语义与 CSS 一致：`0°` 自上而下，顺时针递增。
pub(crate) fn brand_gradient(angle: f32) -> Background {
    linear_gradient(
        angle,
        linear_color_stop(rgb(theme::NEON_CYAN), 0.0),
        linear_color_stop(rgb(theme::NEON_BLUE), 1.0),
    )
}

/// 面板阴影：低透明度黑 + 大模糊，让不透明面板浮在近黑底上。
pub(crate) fn panel_shadow() -> Vec<BoxShadow> {
    let alpha = if theme::dark() { 0.55 } else { 0.10 };
    vec![
        BoxShadow::new(px(0.), px(8.), hsla(0., 0., 0., alpha))
            .blur_radius(px(28.))
            .spread_radius(px(-4.)),
    ]
}

/// 面板悬停阴影：略增强，并叠一圈极淡的青色外发光。
pub(crate) fn panel_hover_shadow() -> Vec<BoxShadow> {
    let dark = theme::dark();
    let alpha = if dark { 0.70 } else { 0.16 };
    let mut shadows = vec![
        BoxShadow::new(px(0.), px(18.), hsla(0., 0., 0., alpha))
            .blur_radius(px(52.))
            .spread_radius(px(-6.)),
    ];
    if dark {
        shadows.push(
            BoxShadow::new(px(0.), px(0.), rgba(0x22d3ee0f).into())
                .blur_radius(px(32.))
                .spread_radius(px(0.)),
        );
    }
    shadows
}

/// 按钮外发光（青）。
pub(crate) fn button_glow() -> Vec<BoxShadow> {
    vec![
        BoxShadow::new(px(0.), px(0.), rgba(0x22d3ee59).into())
            .blur_radius(px(16.))
            .spread_radius(px(0.)),
    ]
}

/// 标题光晕（近似）。
///
/// GPUI 没有 `text-shadow`：`TextStyle` 无 shadow 字段，`paint_glyph` 只接单色，
/// 而 `box_shadow` 按**元素矩形轮廓**模糊、不跟随字形。因此这里给标题元素垫一层
/// 低透明度青色 `BoxShadow`，得到「标题区域泛青光」的氛围，而不是逐字发光。
///
/// 这是当前平台能做到的最接近 v3 稿「标题青色 drop-shadow」的效果；
/// 若后续需要逐字发光，只能改用 canvas 手绘字形轮廓，成本高且与无障碍文本层脱节。
pub(crate) fn title_glow() -> Vec<BoxShadow> {
    // 目标：「这片区域有光」，不是「有个发光方框」。
    // 因此 alpha 压到 0.18、blur 放到 20px，并配合标题元素的 8px 圆角。
    let alpha = if theme::dark() { 0.18 } else { 0.10 };
    vec![
        BoxShadow::new(px(0.), px(0.), rgba(0x22d3ee).opacity(alpha).into())
            .blur_radius(px(20.))
            .spread_radius(px(-2.)),
    ]
}

/// 背景层：44px 网格 + 三处柔和光晕。
///
/// 光晕用「大模糊半径 + 低透明度彩色 `BoxShadow`」的无内容圆角矩形模拟，
/// 替代 v3 稿里的 `radial-gradient`（GPUI 无径向渐变）。
pub(crate) fn backdrop() -> Div {
    let dark = theme::dark();
    // 光晕颜色：极低 alpha（0.10 / 0.08 / 0.06），越低越柔和。
    // 注意 GPUI 的 rgba() 是 0xRRGGBBAA（alpha 在末尾），不是 CSS 的 0xAARRGGBB。
    let (cyan, violet, blue) = if dark {
        (0x22d3ee1a_u32, 0xa78bfa14_u32, 0x3b82f610_u32)
    } else {
        (0x0891b214_u32, 0x7c3aed10_u32, 0x2563eb0c_u32)
    };
    // 光晕本体完全透明（alpha=0），只靠 BoxShadow 扩散；元素尺寸给足，
    // blur 远大于元素，spread 取负值让阴影从轮廓往里收缩，避免边缘外扩成硬块。
    let halo = |left: Option<f32>,
                top: Option<f32>,
                right: Option<f32>,
                bottom: Option<f32>,
                color: u32| {
        let mut el = div()
            .absolute()
            .w(px(600.))
            .h(px(600.))
            .rounded_full()
            .bg(rgba(0x00000000))
            .shadow(vec![
                BoxShadow::new(px(0.), px(0.), rgba(color).into())
                    .blur_radius(px(200.))
                    .spread_radius(px(-80.)),
            ]);
        if let Some(v) = left {
            el = el.left(px(v));
        }
        if let Some(v) = top {
            el = el.top(px(v));
        }
        if let Some(v) = right {
            el = el.right(px(v));
        }
        if let Some(v) = bottom {
            el = el.bottom(px(v));
        }
        el
    };
    div()
        .absolute()
        .inset_0()
        .overflow_hidden()
        // 网格在最底层；光晕叠在其上但透明度极低，不遮挡网格。
        .child(grid_lines(if dark { 0xffffff08 } else { 0x0f172a08 }))
        .child(halo(Some(-200.), Some(-220.), None, None, cyan))
        .child(halo(None, None, Some(-220.), Some(-240.), violet))
        .child(halo(Some(300.), Some(-120.), None, None, blue))
}

/// 44px 网格线。
///
/// 网格线本身是 1px 细线，颜色极淡（`--grid`）。v3 稿里用 `mask-image` 做
/// 顶部渐隐，GPUI 没有 mask；这里改为按行给透明度递减：越靠下越淡，
/// 形成「中心亮、边缘暗」的聚焦感。
fn grid_lines(color: u32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, (), window, _| {
            let step = theme::V3_GRID;
            let width = bounds.size.width.as_f32();
            let height = bounds.size.height.as_f32();
            if width <= 0. || height <= 0. {
                return;
            }
            let base = rgba(color);
            let verticals = ((width / step) as usize).min(MAX_GRID_LINES);
            let horizontals = ((height / step) as usize).min(MAX_GRID_LINES);

            for index in 0..=verticals {
                let x = bounds.origin.x + px(index as f32 * step);
                window.paint_quad(quad(
                    Bounds::from_corners(
                        point(x, bounds.origin.y),
                        point(x + px(1.), bounds.origin.y + bounds.size.height),
                    ),
                    Corners::default(),
                    base,
                    Edges::default(),
                    hsla(0., 0., 0., 0.),
                    BorderStyle::Solid,
                ));
            }
            for index in 0..=horizontals {
                let y = bounds.origin.y + px(index as f32 * step);
                // 越靠下越淡：顶部 100%，底部约 25%。
                let fade = 1.0 - 0.75 * (index as f32 / horizontals.max(1) as f32);
                window.paint_quad(quad(
                    Bounds::from_corners(
                        point(bounds.origin.x, y),
                        point(bounds.origin.x + bounds.size.width, y + px(1.)),
                    ),
                    Corners::default(),
                    base.opacity(fade),
                    Edges::default(),
                    hsla(0., 0., 0., 0.),
                    BorderStyle::Solid,
                ));
            }
        },
    )
    .absolute()
    .inset_0()
}

/// 面板顶部 1px 渐变高光线。
///
/// GPUI 只有两个色标，做不到 v3 稿的 `transparent → highlight → transparent`
/// 单条三段渐变。这里按决策改成**两段**：左半 `transparent → highlight`，
/// 右半 `highlight → transparent`，拼出中间亮两端淡的效果。
pub(crate) fn top_highlight() -> Div {
    // 高光线中间段的颜色：不透明，两端由渐变淡出到透明。
    let highlight = if theme::dark() {
        rgb(0x2f3646)
    } else {
        rgb(0xcbd3df)
    };
    div()
        .absolute()
        .top(px(0.))
        .left(px(0.))
        .right(px(0.))
        .h(px(1.))
        .flex()
        .child(div().flex_1().h(px(1.)).bg(linear_gradient(
            90.,
            linear_color_stop(rgba(0xffffff00), 0.0),
            linear_color_stop(highlight, 1.0),
        )))
        .child(div().flex_1().h(px(1.)).bg(linear_gradient(
            90.,
            linear_color_stop(highlight, 0.0),
            linear_color_stop(rgba(0xffffff00), 1.0),
        )))
}

/// 登录卡顶部 2px 三色装饰线（青 → 蓝 → 紫），canvas 分段绘制。
///
/// 这是全站唯一保留三色渐变的位置：细线、无圆角，分段绘制没有接缝问题。
/// 中间向两端淡出，呼应 v3 稿的装饰线。
pub(crate) fn tri_accent_line() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, (), window, _| {
            let width = bounds.size.width.as_f32();
            if width <= 0. {
                return;
            }
            let colors = [theme::NEON_CYAN, theme::NEON_BLUE, theme::NEON_VIOLET];
            let segments = 24;
            let seg_w = width / segments as f32;
            for index in 0..segments {
                let t0 = index as f32 / segments as f32;
                let t1 = (index + 1) as f32 / segments as f32;
                // 取分段中点处的颜色，做三色线性插值。
                let mid = (t0 + t1) * 0.5;
                let color = tri_color_at(mid, &colors);
                // 两端淡出：距中心越远越透明。
                let edge = (mid - 0.5).abs() * 2.0;
                let alpha = (1.0 - edge * 0.75).clamp(0.0, 1.0);
                let x = bounds.origin.x + px(index as f32 * seg_w);
                window.paint_quad(quad(
                    Bounds::from_corners(
                        point(x, bounds.origin.y),
                        point(x + px(seg_w + 0.5), bounds.origin.y + bounds.size.height),
                    ),
                    Corners::default(),
                    rgb(color).opacity(alpha),
                    Edges::default(),
                    hsla(0., 0., 0., 0.),
                    BorderStyle::Solid,
                ));
            }
        },
    )
    .absolute()
    .top(px(0.))
    .left(px(0.))
    .right(px(0.))
    .h(px(2.))
}

/// 三色插值：`t` 在 0..1，均匀穿过三个色标。
fn tri_color_at(t: f32, colors: &[u32; 3]) -> u32 {
    let t = t.clamp(0.0, 1.0) * 2.0;
    let (from, to, local) = if t <= 1.0 {
        (colors[0], colors[1], t)
    } else {
        (colors[1], colors[2], t - 1.0)
    };
    let a = rgb(from);
    let b = rgb(to);
    let mix = |x: f32, y: f32| x + (y - x) * local;
    let r = (mix(a.r, b.r) * 255.0).round() as u32;
    let g = (mix(a.g, b.g) * 255.0).round() as u32;
    let bl = (mix(a.b, b.b) * 255.0).round() as u32;
    (r << 16) | (g << 8) | bl
}

/// 状态胶囊：带边框的小标签。
pub(crate) fn pill(label: impl Into<String>, tone: Tone) -> Div {
    let fg = tone.fg();
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .px(px(8.))
        .py(px(3.))
        .rounded(px(theme::V3_RADIUS_SM))
        .bg(rgba(tone.dim()))
        .border_1()
        .border_color(rgba(fg).opacity(0.35))
        .text_size(px(theme::V3_FS_11))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(fg))
        .child(label.into())
}

/// 呼吸点：在线状态的绿色脉冲点。
///
/// 复用 `motion::pulse_dot`：用 `with_animation` 做透明度呼吸，
/// 开启「减少动效」时由它降级为静态点。
pub(crate) fn breath_dot(tone: Tone) -> gpui::AnyElement {
    crate::motion::pulse_dot(tone.fg())
}

/// 带圆点前缀的状态胶囊（在线/离线等）。
pub(crate) fn status_pill(label: impl Into<String>, tone: Tone) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .child(breath_dot(tone))
        .child(pill(label, tone))
}

/// 面板容器：实色底 + 细边框 + 圆角 + 阴影 + 顶部高光线。
///
/// 供后续页面复用；概览页当前用 `dashboard::panel` 的带标题版本。
#[allow(dead_code)]
pub(crate) fn panel() -> Div {
    let p = theme::v3();
    div()
        .relative()
        .overflow_hidden()
        .bg(rgb(p.surface))
        .border_1()
        .border_color(rgb(p.hair))
        .rounded(px(theme::V3_RADIUS_XL))
        .shadow(panel_shadow())
        .child(top_highlight())
}
