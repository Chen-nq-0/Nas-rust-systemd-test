//! 自绘线性图标：统一 18×18 视觉盒、1.5px 线宽、圆角端点。
//!
//! 不使用 SF Symbols 或任何 Apple 图标文件；所有路径都在这里用 GPUI 矢量路径绘制。

use gpui::{
    Bounds, IntoElement, LineCap, LineJoin, Path, PathBuilder, PathStyle, Pixels, Window, canvas,
    div, point, prelude::*, px, rgb,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Icon {
    Overview,
    Files,
    Storage,
    Shares,
    Network,
    Tasks,
    Account,
    Users,
    Audit,
    Eye,
    EyeOff,
    Activity,
}

pub(crate) fn nav_icon(icon: Icon, color: u32, scale: f32) -> impl IntoElement {
    div().w(px(18.)).h(px(18.)).flex_none().child(
        canvas(
            move |bounds, _, _| {
                let size = f32::from(bounds.size.width.min(bounds.size.height));
                let inset = (size - size * scale) / 2.0;
                let grown = Bounds {
                    origin: point(bounds.origin.x + px(inset), bounds.origin.y + px(inset)),
                    size: gpui::size(px(size * scale), px(size * scale)),
                };
                build(icon, grown)
            },
            move |_, path, window: &mut Window, _| {
                if let Some(path) = path {
                    window.paint_path(path, rgb(color));
                }
            },
        )
        .absolute()
        .inset_0(),
    )
}

fn build(icon: Icon, bounds: Bounds<Pixels>) -> Option<Path> {
    let size = f32::from(bounds.size.width.min(bounds.size.height));
    let origin_x = f32::from(bounds.origin.x);
    let origin_y = f32::from(bounds.origin.y);
    let p = |x: f32, y: f32| point(px(origin_x + size * x), px(origin_y + size * y));
    let mut builder = PathBuilder::stroke(px(1.5));
    if let PathStyle::Stroke(options) = &mut builder.style {
        options.line_cap = LineCap::Round;
        options.line_join = LineJoin::Round;
    }
    match icon {
        Icon::Overview => {
            for (x, y) in [(0.18, 0.18), (0.56, 0.18), (0.18, 0.56), (0.56, 0.56)] {
                builder.move_to(p(x, y));
                builder.line_to(p(x + 0.26, y));
                builder.line_to(p(x + 0.26, y + 0.26));
                builder.line_to(p(x, y + 0.26));
                builder.close();
            }
        }
        Icon::Files => {
            builder.move_to(p(0.16, 0.30));
            builder.line_to(p(0.42, 0.30));
            builder.line_to(p(0.50, 0.22));
            builder.line_to(p(0.82, 0.22));
            builder.line_to(p(0.82, 0.78));
            builder.line_to(p(0.16, 0.78));
            builder.close();
            builder.move_to(p(0.16, 0.42));
            builder.line_to(p(0.82, 0.42));
        }
        Icon::Storage => {
            builder.move_to(p(0.18, 0.32));
            builder.line_to(p(0.82, 0.32));
            builder.line_to(p(0.82, 0.68));
            builder.line_to(p(0.18, 0.68));
            builder.close();
            builder.move_to(p(0.18, 0.50));
            builder.line_to(p(0.82, 0.50));
            builder.move_to(p(0.66, 0.59));
            builder.line_to(p(0.72, 0.59));
        }
        Icon::Shares => {
            builder.move_to(p(0.30, 0.26));
            builder.line_to(p(0.30, 0.50));
            builder.line_to(p(0.70, 0.50));
            builder.line_to(p(0.70, 0.74));
            builder.move_to(p(0.30, 0.74));
            builder.line_to(p(0.70, 0.74));
            for (x, y) in [(0.30, 0.22), (0.70, 0.78), (0.30, 0.78)] {
                builder.move_to(p(x + 0.08, y));
                builder.curve_to(p(x, y), p(x + 0.04, y - 0.04));
                builder.curve_to(p(x - 0.08, y), p(x - 0.04, y - 0.04));
                builder.curve_to(p(x, y + 0.08), p(x - 0.04, y + 0.04));
                builder.curve_to(p(x + 0.08, y), p(x + 0.04, y + 0.04));
            }
        }
        Icon::Network => {
            builder.move_to(p(0.18, 0.50));
            builder.curve_to(p(0.50, 0.82), p(0.18, 0.68));
            builder.curve_to(p(0.82, 0.50), p(0.68, 0.82));
            builder.curve_to(p(0.50, 0.18), p(0.82, 0.32));
            builder.curve_to(p(0.18, 0.50), p(0.32, 0.18));
            builder.move_to(p(0.18, 0.50));
            builder.line_to(p(0.82, 0.50));
            builder.move_to(p(0.50, 0.18));
            builder.curve_to(p(0.50, 0.82), p(0.36, 0.34));
            builder.move_to(p(0.50, 0.18));
            builder.curve_to(p(0.50, 0.82), p(0.64, 0.34));
        }
        Icon::Tasks => {
            builder.move_to(p(0.24, 0.22));
            builder.line_to(p(0.76, 0.22));
            builder.line_to(p(0.76, 0.78));
            builder.line_to(p(0.24, 0.78));
            builder.close();
            builder.move_to(p(0.36, 0.46));
            builder.line_to(p(0.46, 0.56));
            builder.line_to(p(0.66, 0.36));
            builder.move_to(p(0.36, 0.66));
            builder.line_to(p(0.64, 0.66));
        }
        Icon::Account => {
            builder.move_to(p(0.50, 0.42));
            builder.curve_to(p(0.62, 0.42), p(0.62, 0.22));
            builder.curve_to(p(0.50, 0.22), p(0.38, 0.22));
            builder.curve_to(p(0.38, 0.42), p(0.38, 0.42));
            builder.move_to(p(0.24, 0.78));
            builder.curve_to(p(0.30, 0.58), p(0.26, 0.66));
            builder.curve_to(p(0.50, 0.52), p(0.38, 0.54));
            builder.curve_to(p(0.70, 0.58), p(0.62, 0.54));
            builder.curve_to(p(0.76, 0.78), p(0.74, 0.66));
        }
        Icon::Users => {
            builder.move_to(p(0.42, 0.40));
            builder.curve_to(p(0.54, 0.40), p(0.54, 0.20));
            builder.curve_to(p(0.42, 0.20), p(0.30, 0.20));
            builder.curve_to(p(0.30, 0.40), p(0.30, 0.40));
            builder.move_to(p(0.18, 0.76));
            builder.curve_to(p(0.24, 0.56), p(0.20, 0.64));
            builder.curve_to(p(0.42, 0.50), p(0.32, 0.52));
            builder.curve_to(p(0.60, 0.56), p(0.52, 0.52));
            builder.curve_to(p(0.66, 0.76), p(0.64, 0.64));
            builder.move_to(p(0.62, 0.42));
            builder.curve_to(p(0.72, 0.42), p(0.72, 0.24));
            builder.curve_to(p(0.62, 0.24), p(0.52, 0.24));
            builder.move_to(p(0.70, 0.72));
            builder.curve_to(p(0.76, 0.58), p(0.74, 0.64));
        }
        Icon::Audit => {
            builder.move_to(p(0.26, 0.16));
            builder.line_to(p(0.68, 0.16));
            builder.line_to(p(0.78, 0.26));
            builder.line_to(p(0.78, 0.84));
            builder.line_to(p(0.26, 0.84));
            builder.close();
            builder.move_to(p(0.68, 0.16));
            builder.line_to(p(0.68, 0.28));
            builder.line_to(p(0.78, 0.28));
            for y in [0.42, 0.54, 0.66] {
                builder.move_to(p(0.36, y));
                builder.line_to(p(0.64, y));
            }
        }
        Icon::Eye => {
            // 眼睛轮廓：两段弧用直线近似 + 瞳孔。
            builder.move_to(p(0.12, 0.50));
            builder.curve_to(p(0.88, 0.50), p(0.50, 0.20));
            builder.curve_to(p(0.12, 0.50), p(0.50, 0.80));
            builder.close();
            builder.move_to(p(0.62, 0.50));
            builder.curve_to(p(0.50, 0.62), p(0.62, 0.62));
            builder.curve_to(p(0.38, 0.50), p(0.50, 0.62));
            builder.curve_to(p(0.50, 0.38), p(0.38, 0.50));
            builder.curve_to(p(0.62, 0.50), p(0.50, 0.38));
            builder.close();
        }
        Icon::EyeOff => {
            builder.move_to(p(0.12, 0.50));
            builder.curve_to(p(0.88, 0.50), p(0.50, 0.20));
            builder.curve_to(p(0.12, 0.50), p(0.50, 0.80));
            builder.close();
            builder.move_to(p(0.20, 0.80));
            builder.line_to(p(0.80, 0.20));
        }
        Icon::Activity => {
            // 心电波形：代表健康状态。
            builder.move_to(p(0.10, 0.52));
            builder.line_to(p(0.30, 0.52));
            builder.line_to(p(0.42, 0.24));
            builder.line_to(p(0.58, 0.78));
            builder.line_to(p(0.70, 0.52));
            builder.line_to(p(0.90, 0.52));
        }
    }
    builder.build().ok()
}
