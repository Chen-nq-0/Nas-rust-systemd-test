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

use crate::{shell, theme};

const MAX_STAGGER: usize = 8;
const PAGE_MS: u64 = 420;
const CARD_MS: u64 = 320;
const STAGGER_MS: u64 = 45;
const NUMBER_MS: u64 = 520;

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

/// 侧栏选中指示条：从旧项弹性滑到新项（高度 44、间距 8）。
pub(crate) fn nav_indicator(from: usize, to: usize) -> AnyElement {
    let row = 44.0;
    let gap = 8.0;
    let from_y = from as f32 * (row + gap);
    let to_y = to as f32 * (row + gap);
    let base = div()
        .absolute()
        .left_0()
        .right_0()
        .top(px(if theme::reduced_motion() {
            to_y
        } else {
            from_y
        }))
        .h(px(row))
        .rounded_lg()
        .bg(rgb(shell::accent()));
    if theme::reduced_motion() || from == to {
        return base.into_any_element();
    }
    base.with_animation(
        ("nas-nav-indicator", to),
        Animation::new(Duration::from_millis(280)),
        move |bar, delta| {
            let progress = ease_standard(delta);
            bar.top(px(from_y + (to_y - from_y) * progress))
        },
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
        .rounded_md()
        .bg(rgb(shell::subtle()))
        .overflow_hidden()
        .relative();
    if theme::reduced_motion() {
        return base.into_any_element();
    }
    base.child(
        div()
            .absolute()
            .top(px(0.))
            .bottom(px(0.))
            .w(px(width * 0.34))
            .bg(rgba(0xffffffaa))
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
        .bg(rgb(shell::subtle()))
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
                    .bg(rgb(shell::accent())),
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
                .bg(rgb(shell::accent()))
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
                .child(pulse_dot(shell::accent()))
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

/// 图表柱状生长：首次渲染从底部长出。
pub(crate) fn grow_bar(index: usize, target_height: f32, bar: Div) -> AnyElement {
    if theme::reduced_motion() {
        return bar.h(px(target_height)).into_any_element();
    }
    bar.with_animation(
        ("nas-chart-bar", index),
        Animation::new(Duration::from_millis(520)),
        move |bar, delta| bar.h(px(target_height * ease_out(delta) + 1.0)),
    )
    .into_any_element()
}
