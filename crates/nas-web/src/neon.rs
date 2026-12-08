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
    /// 断开/禁用：低饱和红，不与 UP 的绿色争视觉重量。
    Down,
    Muted,
}

impl Tone {
    /// 前景色（文字与边框用）。
    pub(crate) fn fg(self) -> u32 {
        let p = theme::v3();
        match self {
            Self::Green => p.green,
            Self::Cyan => p.accent,
            Self::Violet => p.violet,
            Self::Amber => p.amber,
            Self::Red => p.red,
            Self::Down => theme::NEON_RED_DIM,
            Self::Muted => p.t2,
        }
    }

    /// 低透明度底色（`0xAARRGGBB`）。
    pub(crate) fn dim(self) -> u32 {
        let p = theme::v3();
        match self {
            Self::Green => p.green_dim,
            Self::Cyan => p.cyan_dim,
            Self::Violet => p.violet_dim,
            Self::Amber => p.amber_dim,
            Self::Red => p.red_dim,
            Self::Down => p.red_dim,
            // Muted 胶囊底：用 track(#263041) 而不是 sunken(#0B0E15)。
            // sunken 与面板 #0F121B 只差 4 个色阶，胶囊会「看不见」。
            Self::Muted => p.track,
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

/// 背景层：仅 44px 网格。
///
/// 曾用「大 blur + 低 alpha 的彩色 `BoxShadow`」模拟 v3 稿的径向光晕，
/// 但 GPUI 的 box-shadow 在低透明度大尺寸下仍会显出可见轮廓，
/// 在深色背景上形成「色纸」观感。用户明确要求**删掉大块光晕**：
/// 深色 + 网格 + 面板边缘微光已经是克制的科技感，比色斑更好。
///
/// 若要重新引入氛围光，应先确认 `BoxShadow` 能否做出足够柔和的效果，
/// 否则只保留局部发光（按钮、输入框聚焦、标题区域光）。
pub(crate) fn backdrop() -> Div {
    let dark = theme::dark();
    div()
        .absolute()
        .inset_0()
        .overflow_hidden()
        // 网格在最底层，无任何遮挡。
        .child(grid_lines(if dark { 0xffffff08 } else { 0x0f172a08 }))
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
            let base = rgba(color).opacity(0.85);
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
                // 越靠下越淡：顶部 100%，底部约 12%——卡片区几乎不再被网格穿透，
                // 减少细线与卡片边缘的摩尔纹。
                let fade = 1.0 - 0.88 * (index as f32 / horizontals.max(1) as f32);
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

/// 状态点：`active` 为真时用脉冲呼吸点，否则用静态实心点。
///
/// DOWN / 未知状态必须用静态点——脉冲本身表达「活跃」，用在断开接口上会误导。
pub(crate) fn status_dot(tone: Tone, active: bool) -> gpui::AnyElement {
    if active {
        return crate::motion::pulse_dot(tone.fg());
    }
    div()
        .w(px(8.))
        .h(px(8.))
        .rounded_full()
        .bg(rgb(tone.fg()))
        .into_any_element()
}

/// 速率自适应单位：B/s → KiB/s → MiB/s → GiB/s。
///
/// 超过 1 GiB/s 用 GB/s（十进制）更符合网络设备标注习惯。
pub(crate) fn format_rate(rate: Option<f64>) -> String {
    let Some(value) = rate else {
        return "待采样".to_owned();
    };
    if value >= 1e9 {
        return format!("{:.1} GB/s", value / 1e9);
    }
    if value >= 1e6 {
        return format!("{:.1} MB/s", value / 1e6);
    }
    if value >= 1e3 {
        return format!("{:.1} KB/s", value / 1e3);
    }
    format!("{value:.0} B/s")
}

/// 文件大小：B / KB / MB / GB（十进制，与资源管理器一致）。
pub(crate) fn format_size(bytes: u64) -> String {
    let value = bytes as f64;
    if value >= 1e9 {
        format!("{:.1} GB", value / 1e9)
    } else if value >= 1e6 {
        format!("{:.1} MB", value / 1e6)
    } else if value >= 1e3 {
        format!("{:.1} KB", value / 1e3)
    } else {
        format!("{bytes} B")
    }
}

/// 相对时间：刚刚 / N 分钟前 / N 小时前 / 昨天 / N 天前；超过一周显示日期。
///
/// `modified` 与 `now` 都是 Unix 秒。无法读取时间（0）时返回「—」。
pub(crate) fn format_relative_time(modified: i64, now: i64) -> String {
    if modified <= 0 {
        return "—".to_owned();
    }
    let delta = now.saturating_sub(modified);
    if delta < 60 {
        return "刚刚".to_owned();
    }
    if delta < 3_600 {
        return format!("{} 分钟前", delta / 60);
    }
    if delta < 86_400 {
        return format!("{} 小时前", delta / 3_600);
    }
    let days = delta / 86_400;
    if days == 1 {
        return "昨天".to_owned();
    }
    if days < 7 {
        return format!("{days} 天前");
    }
    // 超过一周：显示日期（由调用方传入格式化后的日期字符串更合适，
    // 这里用 Unix 秒换算成 YYYY-MM-DD）。
    let days_since_epoch = modified / 86_400;
    let (year, month, day) = civil_from_days(days_since_epoch);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Unix 天数 → (年, 月, 日)。Howard Hinnant 的 civil_from_days 算法。
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// 字节量自适应单位（GiB/MiB/KiB），用于累计收发量。
/// 字节量格式化。协议目前只提供速率不提供累计量，保留备用。
#[allow(dead_code)]
pub(crate) fn format_bytes(bytes: u64) -> String {
    let value = bytes as f64;
    if value >= 1024.0 * 1024.0 * 1024.0 {
        format!("{:.1} GiB", value / (1024.0 * 1024.0 * 1024.0))
    } else if value >= 1024.0 * 1024.0 {
        format!("{:.1} MiB", value / (1024.0 * 1024.0))
    } else if value >= 1024.0 {
        format!("{:.1} KiB", value / 1024.0)
    } else {
        format!("{bytes} B")
    }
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

/// 容量进度条：轨道 + 填充 + 发光，按占比着色。
///
/// `tone` 由占比决定（<70% 青、<90% 琥珀、否则红），`percent` 取值 0..=100。
pub(crate) fn capacity_bar(percent: f64, tone: Tone) -> Div {
    // 正确性要求（用户明确）：
    //   - 轨道始终绘制，占满宽度，颜色必须与面板有明显区分（否则「看不见」）。
    //   - percent == 0 时**完全不画填充，也不加发光**——
    //     0 宽元素上的 box_shadow 仍会渲染出模糊光斑，造成「0% 却有青色」的误导。
    let raw = (percent / 100.0).clamp(0.0, 1.0) as f32;
    let ratio = if raw <= 0.0 {
        0.0
    } else {
        // 非零占比至少 2% 宽，避免极低占用缩成一个像素看不见。
        raw.max(0.02)
    };
    let p = theme::v3();
    // 填充用两色渐变（深色版本 -> 亮色版本），并按语义色发同色光。
    let (from, to, glow) = match tone {
        // 低饱和青：与导航选中态的高饱和青区分开（收窄语义）。
        Tone::Cyan => (0x0e7490_u32, 0x22d3ee, 0x6622d3ee_u32),
        Tone::Green => (0x059669_u32, theme::NEON_GREEN, 0x6634d399_u32),
        Tone::Amber => (0xd97706_u32, theme::NEON_AMBER, 0x66fbbf24_u32),
        Tone::Red => (0xdc2626_u32, theme::NEON_RED, 0x66f87171_u32),
        Tone::Down => (0x7f3a3a_u32, theme::NEON_RED_DIM, 0x44b45454_u32),
        Tone::Violet => (0x7c3aed_u32, theme::NEON_VIOLET, 0x66a78bfa_u32),
        Tone::Muted => (p.t3, p.t2, 0x334a5568_u32),
    };

    // 轨道：始终绘制，用 p.track(#263041)。
    // 判据：与面板 #0F121B 每通道差 ≥ 15（30-15=15 / 48-27=21），
    // 人眼可辨识。sunken(#0B0E15) 比面板还暗，绝对不能用。
    let track = div()
        .relative()
        .w_full()
        .h(px(6.))
        .rounded(px(3.))
        .bg(rgb(p.track))
        .overflow_hidden();

    if ratio <= 0.0 {
        // 0%：只有空轨道，没有填充、没有发光。
        return track;
    }

    track.child(
        div()
            .absolute()
            .left(px(0.))
            .top(px(0.))
            .bottom(px(0.))
            .w(gpui::relative(ratio))
            .rounded(px(3.))
            .bg(linear_gradient(
                90.,
                linear_color_stop(rgb(from), 0.0),
                linear_color_stop(rgb(to), 1.0),
            ))
            .shadow(vec![
                BoxShadow::new(px(0.), px(0.), rgba(glow).into())
                    .blur_radius(px(10.))
                    .spread_radius(px(0.)),
            ]),
    )
}

/// 按占用百分比选语义色。
pub(crate) fn capacity_tone(percent: f64) -> Tone {
    if percent <= 0.0 {
        // 0% 用中性灰：青色在深色主题里表示「活跃/正常」，
        // 用在 0% 上会误导用户以为有占用。
        Tone::Muted
    } else if percent >= 90.0 {
        Tone::Red
    } else if percent >= 70.0 {
        Tone::Amber
    } else {
        Tone::Cyan
    }
}

/// 空状态：图标 + 标题 + 说明 + 可选主按钮。
///
/// 空状态是必须交付的形态，不是「暂无数据」一句话。
/// 说明要讲清「为什么为空」和「下一步做什么」。
pub(crate) fn empty_state(
    icon: gpui::AnyElement,
    title: impl Into<String>,
    hint: impl Into<String>,
    action: Option<gpui::AnyElement>,
) -> Div {
    let p = theme::v3();
    // 目标高度 ≤220px：py 24 + 图标 52 + 标题 + 说明(行高1.45) + 按钮，
    // 元素间距 gap 2(8px)，按钮与说明之间用 12px。
    let mut panel = div()
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .gap_2()
        // 实测 240px -> 目标 ≤220：再收 py 到 18、图标 48。
        .py(px(18.))
        .px(px(theme::V3_SPACE_6))
        .rounded(px(theme::V3_RADIUS_XL))
        .bg(rgb(p.surface))
        .border_1()
        .border_color(rgb(p.hair))
        .child(
            div()
                .w(px(48.))
                .h(px(48.))
                .rounded(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x22d3ee14))
                .child(icon),
        )
        .child(
            div()
                .text_size(px(theme::V3_FS_17))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(p.t1))
                .child(title.into()),
        )
        .child(
            div()
                .max_w(px(420.))
                .text_size(px(theme::V3_FS_13))
                .line_height(gpui::relative(1.45))
                .text_color(rgb(p.t2))
                .child(hint.into()),
        );
    if let Some(action) = action {
        // 按钮与说明之间 12px（比默认 gap 8 稍宽，视觉不挤）。
        panel = panel.child(div().mt(px(4.)).child(action));
    }
    panel
}

/// 警告条：琥珀语义色，用于「服务未运行」这类需要行动提示的场景。
///
/// 左图标 + 文案 + 可选操作按钮。整条用低透明度琥珀底 + 同色边框，
/// 与面板明显区分（色差 ≥ 15）。
pub(crate) fn warning_bar(message: impl Into<String>, action: Option<gpui::AnyElement>) -> Div {
    let amber = theme::NEON_AMBER;
    let mut bar = div()
        .w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_3()
        .px(px(theme::V3_SPACE_4))
        .py(px(theme::V3_SPACE_3))
        .rounded(px(theme::V3_RADIUS_LG))
        // 琥珀 10% 底 + 35% 边框，在 #0F121B 面板上清晰可辨。
        .bg(rgba(0xfbbf241a))
        .border_1()
        .border_color(rgba(amber).opacity(0.35))
        .child(
            div()
                .flex_none()
                .w(px(16.))
                .h(px(16.))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(theme::V3_FS_12))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(amber))
                .child("!"),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(200.))
                .text_size(px(theme::V3_FS_13))
                .text_color(rgb(amber))
                .child(message.into()),
        );
    if let Some(action) = action {
        bar = bar.child(action);
    }
    bar
}

/// 居中弹窗：scrim 遮罩 + 面板。
///
/// 用于危险操作二次确认。遮罩用纯半透明黑（GPUI 无 backdrop-filter），
/// 面板用实色 + 强阴影，与背景明确分层。
pub(crate) fn dialog_scrim(id: &'static str, width: f32, panel: Div) -> gpui::AnyElement {
    let p = theme::v3();
    let body = div()
        .w(px(width))
        .max_w(gpui::relative(0.92))
        .flex()
        .flex_col()
        .gap_3()
        .p(px(theme::V3_SPACE_6))
        .rounded(px(theme::V3_RADIUS_XL))
        .border_1()
        .border_color(rgb(p.hair_2))
        .bg(rgb(p.surface_2))
        .shadow(vec![
            BoxShadow::new(px(0.), px(24.), gpui::hsla(0., 0., 0., 0.85)).blur_radius(px(80.)),
        ])
        .child(panel);
    let modal = crate::motion::modal_in(format!("{id}-modal"), width, body);
    let scrim = crate::motion::scrim_in(
        format!("{id}-scrim"),
        div()
            .absolute()
            .inset_0()
            .bg(rgba(p.scrim))
            .flex()
            .items_center()
            .justify_center()
            .child(modal),
    );
    div().absolute().inset_0().child(scrim).into_any_element()
}

/// 状态标签：track 底 + 语义色文字与边框。
///
/// 与 `pill` 的区别：`pill` 用低透明度语义色底，在深色面板上可能过淡；
/// 本函数用 `track`(#263041) 作底，保证任何语义色都清晰可辨。
pub(crate) fn tone_label(label: impl Into<String>, tone: Tone) -> Div {
    let fg = tone.fg();
    div()
        .flex()
        .items_center()
        .px(px(8.))
        .py(px(3.))
        .rounded(px(theme::V3_RADIUS_SM))
        .bg(rgb(theme::v3().track))
        .border_1()
        .border_color(rgba(fg).opacity(0.5))
        .text_size(px(theme::V3_FS_11))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(fg))
        .child(label.into())
}

/// 表格行悬停底色。
///
/// 必须**预混**成不透明色：直接返回 `rgba(0xffffff0a)` 会被当作「替换背景」，
/// 而 alpha 叠加后反而比面板更暗（实测 #0F121B → #0F1014），悬停看不出来。
/// 这里按 surface(#0F121B) 与白色 4% 预混得到 #16191F 附近，确保比常态更亮。
pub(crate) fn row_hover_bg() -> gpui::Rgba {
    let p = theme::v3();
    if theme::dark() {
        // surface #0F121B 与白色 4% 预混
        rgb(0x161a22)
    } else {
        // 浅色：surface #FFFFFF 与黑色 4% 预混
        rgb(p.sunken)
    }
}

/// 侧栏底部的轻量工具项：无边框、小字号、悬停才浮现底色。
///
/// 与导航项区分开——导航是主菜单，这些是「主题/动效/通知」等设置入口，
/// 样式更轻，避免被误认为同一组导航。
pub(crate) fn tool_item(
    id: &'static str,
    label: String,
    marker: Option<&'static str>,
) -> gpui::Stateful<Div> {
    let p = theme::v3();
    let mut item = div()
        .id(id)
        .relative()
        .flex()
        .items_center()
        .gap(px(6.))
        .min_h(px(28.))
        .px(px(8.))
        .rounded(px(theme::V3_RADIUS_SM))
        .text_size(px(theme::V3_FS_11))
        .text_color(rgb(p.t3))
        .cursor_pointer()
        .hover(|mut style| {
            style.background = Some(rgb(p.sunken).into());
            style.text.color = Some(rgb(p.t2).into());
            style
        })
        .child(label);
    if let Some(marker) = marker {
        item = item.child(
            canvas(
                |_, _, _| (),
                move |bounds, (), _, _| crate::platform::position_row_action(marker, bounds),
            )
            .absolute()
            .inset_0(),
        );
    }
    item
}

/// 数值/标识用等宽风格文本（IBM Plex Sans）。
///
/// 用于容量、百分比、序列号、IP、速率等，避免数字宽度跳动。
pub(crate) fn mono(text: impl Into<gpui::SharedString>, size: f32, color: u32) -> Div {
    div()
        .font(gpui::Font {
            family: "IBM Plex Sans".into(),
            ..Default::default()
        })
        .text_size(px(size))
        .text_color(rgb(color))
        .child(text.into())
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
