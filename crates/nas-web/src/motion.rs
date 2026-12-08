//! 统一动效：补间、缓动、页面/卡片入场、侧栏指示条、数值滚动、骨架与脉冲。
//!
//! 所有动画都走 GPUI 的 `with_animation` 元素级调度，只重绘动画元素本身；
//! 同屏并行动画条目由 `MAX_STAGGER` 限制。开启「减少动态效果」时，
//! 位移/缩放/循环动画降级为直接切换，功能性进度指示保留。

use std::{cell::RefCell, collections::HashMap, time::Duration};

use gpui::{
    Animation, AnimationExt, AnyElement, Bounds, Div, ElementId, IntoElement, LineCap, LineJoin,
    Path, PathBuilder, PathStyle, Window, canvas, div, point, prelude::*, px, rgb, rgba,
};

use crate::theme;

const MAX_STAGGER: usize = 8;
const PAGE_MS: u64 = 420;
const CARD_MS: u64 = 320;
const STAGGER_MS: u64 = 45;
const NUMBER_MS: u64 = 520;
const ROW_SCAN_MS: u64 = 320;
pub(crate) const ROW_REMOVE_MS: u64 = 260;
const ROW_HEIGHT: f32 = 52.;
const MODAL_MS: u64 = 280;
const HALO_MS: u64 = 900;
const LINE_MS: u64 = 640;
const LINE_HEIGHT: f32 = 56.;

/// cubic-bezier(0.22, 1, 0.36, 1) 的近似：快出慢收。
pub(crate) fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// cubic-bezier(0.4, 0, 0.2, 1) 的近似：标准位移。
pub(crate) fn ease_standard(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// 页面级转场：淡入 + 上移 14px，360–480ms。
pub(crate) fn page_in(page: Div) -> AnyElement {
    if theme::reduced_motion() {
        return page.into_any_element();
    }
    page.with_animation(
        "nas-page-transition",
        Animation::new(Duration::from_millis(PAGE_MS)),
        |page, delta| {
            let progress = ease_out(delta);
            page.opacity(progress).mt(px((1.0 - progress) * 14.0))
        },
    )
    .into_any_element()
}

/// 卡片/列表项入场：40–60ms stagger 依次淡入上浮，最多 8 项并行。
pub(crate) fn card_in(id: impl Into<ElementId>, index: usize, card: Div) -> AnyElement {
    if theme::reduced_motion() {
        return card.into_any_element();
    }
    let delay = (index.min(MAX_STAGGER) as u64) * STAGGER_MS;
    let total = CARD_MS + delay;
    card.with_animation(
        id,
        Animation::new(Duration::from_millis(total)),
        move |card, delta| {
            let local = ((delta * total as f32 - delay as f32) / CARD_MS as f32).clamp(0.0, 1.0);
            let progress = ease_out(local);
            card.opacity(progress).mt(px((1.0 - progress) * 12.0))
        },
    )
    .into_any_element()
}

/// 侧栏选中指示器：从 `from` 行滑到 `to` 行。
///
/// 整个指示器（半透明青底 + 左侧发光竖条）作为一个 absolute 层，
/// 用 `with_animation` 对 y 偏移做插值，因此滑动过程是连续的，
/// 不会出现「两个高亮叠加」。
///
/// `row` 与 `gap` 必须与导航项的实际尺寸一致（见 `nav_control` 的 min_h 与容器 gap）。
/// 减少动效时直接落在目标位置，不做插值。
pub(crate) fn nav_indicator(from: usize, to: usize) -> AnyElement {
    const ROW: f32 = 40.;
    const GAP: f32 = 8.;
    let from_y = from as f32 * (ROW + GAP);
    let to_y = to as f32 * (ROW + GAP);

    let indicator = |y: f32| {
        div()
            .absolute()
            .left(px(0.))
            .right(px(0.))
            .top(px(y))
            .h(px(ROW))
            .rounded(px(theme::V3_RADIUS_MD))
            // 半透明青底（与 nav_control 选中态一致）
            .bg(rgba(0x22d3ee14))
            .child(
                // 左侧 3px 发光竖条，跟随指示器一起滑动。
                div()
                    .absolute()
                    .left(px(0.))
                    .top(px(8.))
                    .bottom(px(8.))
                    .w(px(3.))
                    .rounded(px(2.))
                    .bg(rgb(theme::NEON_CYAN))
                    .shadow(vec![
                        gpui::BoxShadow::new(px(0.), px(0.), rgba(0xaa22d3ee).into())
                            .blur_radius(px(8.))
                            .spread_radius(px(0.)),
                    ]),
            )
    };

    if theme::reduced_motion() || from == to {
        return indicator(to_y).into_any_element();
    }

    indicator(from_y)
        .with_animation(
            ("nas-nav-indicator", to),
            Animation::new(Duration::from_millis(280)).with_easing(ease_out),
            move |bar, delta| bar.top(px(from_y + (to_y - from_y) * delta)),
        )
        .into_any_element()
}

thread_local! {
    static LAST_VALUES: RefCell<HashMap<String, f64>> = RefCell::new(HashMap::new());
}

/// 数字滚动：容量、速率、连接数变化时 400–600ms 滚动。
pub(crate) fn animated_number(key: &str, value: u64) -> AnyElement {
    animate_value(key, value as f64, |value| format!("{value:.0}"))
}

pub(crate) fn animated_bytes(key: &str, bytes: u64) -> AnyElement {
    animate_value(key, bytes as f64, |value| {
        let value = value.max(0.0);
        const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
        let mut amount = value;
        let mut unit = 0;
        while amount >= 1024.0 && unit + 1 < UNITS.len() {
            amount /= 1024.0;
            unit += 1;
        }
        if unit == 0 {
            format!("{amount:.0} {}", UNITS[unit])
        } else {
            format!("{amount:.1} {}", UNITS[unit])
        }
    })
}

fn animate_value(
    key: &str,
    to: f64,
    format: impl Fn(f64) -> String + Clone + 'static,
) -> AnyElement {
    let key = key.to_owned();
    let from = LAST_VALUES.with(|values| {
        let mut values = values.borrow_mut();
        let from = values.get(&key).copied().unwrap_or(0.0);
        values.insert(key.clone(), to);
        from
    });
    if theme::reduced_motion() || (from - to).abs() < 0.5 {
        return div()
            .text_size(px(13.))
            .child(format(to))
            .into_any_element();
    }
    let animate_format = format.clone();
    div()
        .text_size(px(13.))
        .with_animation(
            ElementId::Name(format!("{key}-{to}").into()),
            Animation::new(Duration::from_millis(NUMBER_MS)),
            move |element, delta| {
                let value = from + (to - from) * f64::from(ease_out(delta));
                element.child(animate_format(value))
            },
        )
        .into_any_element()
}

/// 骨架屏：渐变高光扫过，而不是死板灰块。
pub(crate) fn skeleton(width: f32, height: f32) -> AnyElement {
    let base = div()
        .w(px(width))
        .h(px(height))
        .rounded(px(theme::V3_RADIUS_XS))
        // 骨架屏是「细元素」，用 track 而不是 sunken（后者比面板还暗）。
        .bg(rgb(theme::v3().track))
        .overflow_hidden()
        .relative();
    if theme::reduced_motion() {
        return base.into_any_element();
    }
    // 高光在深色底上要很淡（6%），浅色底上稍强（35%），否则深色下像白条。
    let shimmer = if theme::dark() {
        rgba(0xffffff10)
    } else {
        rgba(0xffffff59)
    };
    base.child(
        div()
            .absolute()
            .top(px(0.))
            .bottom(px(0.))
            .w(px(width * 0.34))
            .bg(shimmer)
            .with_animation(
                "nas-skeleton-shimmer",
                Animation::new(Duration::from_millis(1100)).repeat(),
                move |highlight, delta| highlight.ml(px(delta * (width * 1.25) - width * 0.34)),
            ),
    )
    .into_any_element()
}

/// 脉冲状态点：执行中循环呼吸，完成后调用方换成稳定色。
pub(crate) fn pulse_dot(color: u32) -> AnyElement {
    let dot = div().w(px(8.)).h(px(8.)).rounded_full().bg(rgb(color));
    if theme::reduced_motion() {
        return dot.into_any_element();
    }
    dot.with_animation(
        "nas-pulse-dot",
        Animation::new(Duration::from_millis(900)).repeat(),
        |dot, delta| {
            let wave = 0.5 + 0.5 * (delta * std::f32::consts::TAU).cos();
            dot.opacity(0.45 + 0.55 * wave)
        },
    )
    .into_any_element()
}

/// 不确定进度条：执行中的功能指示；减少动效时保留静态进度条。
pub(crate) fn progress_bar() -> AnyElement {
    let track = div()
        .w_full()
        .h(px(4.))
        .rounded_full()
        // 进度条轨道是「细元素」，用 track（与面板差 ≥15）。
        .bg(rgb(theme::v3().track))
        .overflow_hidden()
        .relative();
    if theme::reduced_motion() {
        return track
            .child(
                div()
                    .absolute()
                    .left(px(0.))
                    .top(px(0.))
                    .bottom(px(0.))
                    .w(px(160.))
                    .rounded_full()
                    .bg(rgb(theme::v3().accent)),
            )
            .into_any_element();
    }
    track
        .child(
            div()
                .absolute()
                .top(px(0.))
                .bottom(px(0.))
                .w(px(140.))
                .rounded_full()
                .bg(rgb(theme::v3().accent))
                .with_animation(
                    "nas-progress-indeterminate",
                    Animation::new(Duration::from_millis(1200)).repeat(),
                    |bar, delta| bar.ml(px(delta * 760.0 - 140.0)),
                ),
        )
        .into_any_element()
}

/// 执行中状态：脉冲点 + 文案 + 不确定进度条；减少动效时保留静态指示。
pub(crate) fn working(label: &str) -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(pulse_dot(theme::v3().accent))
                .child(div().text_sm().child(label.to_owned())),
        )
        .child(progress_bar())
}

/// 成功打勾：650ms 路径绘制；减少动效时直接画完。
pub(crate) fn success_check(size: f32, color: u32) -> AnyElement {
    let base = div().w(px(size)).h(px(size)).flex_none();
    if theme::reduced_motion() {
        return base
            .child(
                canvas(
                    move |bounds, _, _| check_path(bounds, 1.0),
                    move |_, path, window: &mut Window, _| {
                        if let Some(path) = path {
                            window.paint_path(path, rgb(color));
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .into_any_element();
    }
    base.child(
        div().absolute().inset_0().child(
            canvas(
                move |bounds, _, _| check_path(bounds, 0.0),
                move |_, _, _, _| (),
            )
            .absolute()
            .inset_0()
            .with_animation(
                "nas-success-check",
                Animation::new(Duration::from_millis(650)),
                move |_, delta| {
                    canvas(
                        move |bounds, _, _| check_path(bounds, ease_out(delta)),
                        move |_, path, window: &mut Window, _| {
                            if let Some(path) = path {
                                window.paint_path(path, rgb(color));
                            }
                        },
                    )
                    .absolute()
                    .inset_0()
                },
            ),
        ),
    )
    .into_any_element()
}

fn check_path(bounds: Bounds<gpui::Pixels>, progress: f32) -> Option<Path> {
    let size = f32::from(bounds.size.width.min(bounds.size.height));
    let x0 = f32::from(bounds.origin.x);
    let y0 = f32::from(bounds.origin.y);
    let p = |x: f32, y: f32| point(px(x0 + size * x), px(y0 + size * y));
    let a = (0.22, 0.55);
    let b = (0.42, 0.74);
    let c = (0.78, 0.30);
    let lerp = |start: (f32, f32), end: (f32, f32), t: f32| {
        (
            start.0 + (end.0 - start.0) * t,
            start.1 + (end.1 - start.1) * t,
        )
    };
    let mut builder = PathBuilder::stroke(px(2.2));
    if let PathStyle::Stroke(options) = &mut builder.style {
        options.line_cap = LineCap::Round;
        options.line_join = LineJoin::Round;
    }
    builder.move_to(p(a.0, a.1));
    if progress <= 0.45 {
        let end = lerp(a, b, (progress / 0.45).clamp(0.0, 1.0));
        builder.line_to(p(end.0, end.1));
    } else {
        builder.line_to(p(b.0, b.1));
        let end = lerp(b, c, ((progress - 0.45) / 0.55).clamp(0.0, 1.0));
        builder.line_to(p(end.0, end.1));
    }
    builder.build().ok()
}

/// Toast 入场：从右上滑入并淡入；减少动效时直接出现。
pub(crate) fn toast_in(toast: Div) -> AnyElement {
    if theme::reduced_motion() {
        return toast.into_any_element();
    }
    toast
        .with_animation(
            "nas-toast",
            Animation::new(Duration::from_millis(320)),
            |toast, delta| {
                let progress = ease_out(delta);
                toast.opacity(progress).mt(px(-10.0 * (1.0 - progress)))
            },
        )
        .into_any_element()
}

// ---------------------------------------------------------------------------
// 以下为第二批动效：列表行进出、居中弹窗、成功光晕、折线生长。
// 全部走 `with_animation` 元素级调度，`reduced_motion()` 时直接落终态。
// ---------------------------------------------------------------------------

/// 列表行入场：淡入上浮 + 一条高光从左扫到右。
///
/// GPUI 没有元素级 `transform`，扫光用「绝对定位窄条 + `ml` 位移」实现，
/// 只影响自身，不改变行布局；入场与扫光共用同一个 `delta`，避免多层嵌套动画。
pub(crate) fn row_scan_in(id: impl Into<ElementId>, index: usize, row: Div) -> AnyElement {
    if theme::reduced_motion() {
        return row.into_any_element();
    }
    let delay = (index.min(MAX_STAGGER) as u64) * 30;
    let total = ROW_SCAN_MS + delay;
    let enter = CARD_MS as f32;
    row.relative()
        .overflow_hidden()
        .with_animation(
            id,
            Animation::new(Duration::from_millis(total)),
            move |row, delta| {
                let elapsed = delta * total as f32;
                let enter_local = (elapsed / enter).clamp(0.0, 1.0);
                let enter_progress = ease_out(enter_local);
                let sheen_local = ((elapsed - delay as f32) / ROW_SCAN_MS as f32).clamp(0.0, 1.0);
                // 扫过时先亮起再淡出，避免结束时突然消失。
                let alpha = (1.0 - sheen_local).min(sheen_local * 6.0).max(0.0);
                row.opacity(enter_progress)
                    .mt(px((1.0 - enter_progress) * 10.0))
                    .child(
                        div()
                            .absolute()
                            .top(px(0.))
                            .bottom(px(0.))
                            .w(px(96.))
                            .bg(rgba(0xffffff55))
                            .ml(px(-96.0 + ease_out(sheen_local) * 720.0))
                            .opacity(alpha),
                    )
            },
        )
        .into_any_element()
}

/// 列表行删除：淡出并收高到 0，然后由调用方在动画结束后移除数据。
///
/// 收高靠 `max_h` 从 `ROW_HEIGHT` 收到 0（GPUI 无 transform，只能改布局高度）。
pub(crate) fn row_remove_out(id: impl Into<ElementId>, row: Div) -> AnyElement {
    if theme::reduced_motion() {
        return row.max_h(px(0.)).opacity(0.0).into_any_element();
    }
    row.overflow_hidden()
        .with_animation(
            id,
            Animation::new(Duration::from_millis(ROW_REMOVE_MS)),
            move |row, delta| {
                let progress = ease_standard(delta);
                row.opacity(1.0 - progress)
                    .max_h(px(ROW_HEIGHT * (1.0 - progress)))
            },
        )
        .into_any_element()
}

/// 居中弹窗：遮罩淡入 + 面板由 0.96 放大到 1。
///
/// 没有元素级 `transform`，缩放用「内边距/尺寸补偿」近似：
/// 面板宽度从 96% 过渡到目标宽度，同时字号与内边距不动，
/// 视觉上等价于轻微放大，且不改变点击命中区域。
pub(crate) fn modal_in(id: impl Into<ElementId>, width: f32, panel: Div) -> AnyElement {
    if theme::reduced_motion() {
        return panel.w(px(width)).into_any_element();
    }
    panel
        .w(px(width * 0.96))
        .with_animation(
            id,
            Animation::new(Duration::from_millis(MODAL_MS)),
            move |panel, delta| {
                let progress = ease_out(delta);
                panel
                    .w(px(width * (0.96 + 0.04 * progress)))
                    .opacity(progress)
            },
        )
        .into_any_element()
}

/// 弹窗遮罩：从透明淡到目标不透明度。
pub(crate) fn scrim_in(id: impl Into<ElementId>, scrim: Div) -> AnyElement {
    if theme::reduced_motion() {
        return scrim.into_any_element();
    }
    scrim
        .with_animation(
            id,
            Animation::new(Duration::from_millis(MODAL_MS)),
            |scrim, delta| scrim.opacity(ease_standard(delta)),
        )
        .into_any_element()
}

/// 成功打勾的光晕：打勾路径画完后，一圈圆环从中心向外扩散并淡出。
///
/// 圆环必须画在容器内（超出元素边界的绘制会被祖先遮罩裁掉），
/// 所以调用方给的 `size` 是「光晕容器」尺寸，打勾本身由调用方居中放入。
/// GPUI 没有元素级 transform，扩散靠半径增长实现。
///
/// 实现要点：动画作用在 `canvas` 外层，每帧用当前进度重建一个 canvas，
/// 把半径写进 prepaint 闭包（不能只更新外层元素，否则路径不会重算）。
pub(crate) fn success_halo(size: f32, color: u32) -> AnyElement {
    let base = div().w(px(size)).h(px(size)).flex_none();
    if theme::reduced_motion() {
        return base.into_any_element();
    }
    let render = move |progress: f32| {
        canvas(
            move |bounds, _, _| halo_ring(bounds, progress),
            move |_, path, window: &mut Window, _| {
                if let Some(path) = path {
                    window.paint_path(path, rgb(color));
                }
            },
        )
        .absolute()
        .inset_0()
    };
    base.child(
        div().absolute().inset_0().child(
            canvas(move |bounds, _, _| halo_ring(bounds, 0.0), |_, _, _, _| ())
                .absolute()
                .inset_0()
                .with_animation(
                    "nas-success-halo",
                    Animation::new(Duration::from_millis(HALO_MS)),
                    move |_, delta| {
                        // 打勾在 0–45% 画完；光晕与之重叠起跑，避免出现空窗。
                        let local = (delta / 0.85).clamp(0.0, 1.0);
                        render(local)
                    },
                ),
        ),
    )
    .into_any_element()
}

fn halo_ring(bounds: Bounds<gpui::Pixels>, progress: f32) -> Option<Path> {
    if progress >= 1.0 {
        return None;
    }
    let size = f32::from(bounds.size.width.min(bounds.size.height));
    let center = point(
        px(f32::from(bounds.origin.x) + size / 2.0),
        px(f32::from(bounds.origin.y) + size / 2.0),
    );
    // 0.26 → 0.47 个容器宽度：从贴着打勾扩到接近容器边缘，不越界。
    let radius = size * (0.22 + 0.26 * ease_out(progress));
    let mut builder = PathBuilder::stroke(px(1.8 * (1.0 - progress) + 0.4));
    if let PathStyle::Stroke(options) = &mut builder.style {
        options.line_cap = LineCap::Round;
        options.line_join = LineJoin::Round;
    }
    let start = point(px(f32::from(center.x) + radius), center.y);
    builder.move_to(start);
    builder.arc_to(
        point(px(radius), px(radius)),
        px(0.),
        true,
        true,
        point(px(f32::from(center.x) - radius), center.y),
    );
    builder.arc_to(point(px(radius), px(radius)), px(0.), true, true, start);
    builder.build().ok()
}

/// 折线从左向右生长：`points` 为 0–1 归一化坐标（x 递增、y 从顶向下）。
///
/// 用 canvas 逐段绘制，进度控制已画出的段数与末段插值，实现「笔尖」向右推进。
pub(crate) fn line_grow(
    id: impl Into<ElementId>,
    points: Vec<(f32, f32)>,
    color: u32,
) -> AnyElement {
    let base = div().w_full().h(px(LINE_HEIGHT)).relative();
    let draw = move |progress: f32| {
        let points = points.clone();
        canvas(
            move |bounds, _, _| line_path(bounds, &points, progress),
            move |_, path, window: &mut Window, _| {
                if let Some(path) = path {
                    window.paint_path(path, rgb(color));
                }
            },
        )
        .absolute()
        .inset_0()
    };
    if theme::reduced_motion() {
        return base.child(draw(1.0)).into_any_element();
    }
    base.child(
        div().absolute().inset_0().child(
            canvas(
                move |bounds, _, _| line_path(bounds, &[], 0.0),
                |_, _, _, _| (),
            )
            .absolute()
            .inset_0()
            .with_animation(id, Animation::new(Duration::from_millis(LINE_MS)), {
                move |_, delta| draw(ease_out(delta))
            }),
        ),
    )
    .into_any_element()
}

fn line_path(bounds: Bounds<gpui::Pixels>, points: &[(f32, f32)], progress: f32) -> Option<Path> {
    if points.len() < 2 || progress <= 0.0 {
        return None;
    }
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    let x0 = f32::from(bounds.origin.x);
    let y0 = f32::from(bounds.origin.y);
    let at = |index: usize| {
        let (x, y) = points[index];
        point(px(x0 + width * x), px(y0 + height * y))
    };
    let segments = (points.len() - 1) as f32;
    let drawn = segments * progress.clamp(0.0, 1.0);
    let mut builder = PathBuilder::stroke(px(1.8));
    if let PathStyle::Stroke(options) = &mut builder.style {
        options.line_cap = LineCap::Round;
        options.line_join = LineJoin::Round;
    }
    builder.move_to(at(0));
    let whole = drawn.floor() as usize;
    for index in 1..=whole.min(points.len() - 1) {
        builder.line_to(at(index));
    }
    let fraction = drawn - whole as f32;
    if fraction > 0.0 && whole + 1 < points.len() {
        let from = points[whole];
        let to = points[whole + 1];
        builder.line_to(point(
            px(x0 + width * (from.0 + (to.0 - from.0) * fraction)),
            px(y0 + height * (from.1 + (to.1 - from.1) * fraction)),
        ));
    }
    builder.build().ok()
}
