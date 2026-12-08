//! 概览卡片、主机状态和真实采样趋势。

use std::collections::VecDeque;

use gpui::{Div, div, prelude::*, px, rgb};
use nas_protocol::{KeyServiceState, SystemMetricsResponse};

use crate::{motion, neon, platform, theme};

const HISTORY_LIMIT: usize = 30;

#[derive(Default)]
pub(crate) struct MetricHistory(VecDeque<(i64, Option<f64>, f64)>);

impl MetricHistory {
    pub(crate) fn record(&mut self, metrics: &SystemMetricsResponse) {
        let sample = (
            metrics.collected_at,
            metrics.cpu_usage_percent,
            memory_percent(metrics),
        );
        if let Some(latest) = self.0.back_mut()
            && latest.0 == sample.0
        {
            *latest = sample;
            return;
        }
        if self.0.len() == HISTORY_LIMIT {
            self.0.pop_front();
        }
        self.0.push_back(sample);
    }

    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }
}

pub(crate) fn panels(
    metrics: &SystemMetricsResponse,
    history: &MetricHistory,
    compact: bool,
) -> Div {
    let cpu = metrics
        .cpu_usage_percent
        .map_or_else(|| "暂不可用".to_owned(), |usage| format!("{usage:.1}%"));
    let memory = memory_percent(metrics);
    let cpu_panel = value_panel(
        "CPU 使用率",
        cpu,
        format!("{} 个逻辑核心", metrics.cpu_cores),
    )
    .child(trend(
        history.0.iter().map(|sample| sample.1),
        theme::v3().accent,
    ));
    let memory_panel = value_panel(
        "内存 (RAM)",
        format!("{memory:.1}%"),
        format!(
            "{} / {}",
            format_bytes(metrics.memory_used_bytes),
            format_bytes(metrics.memory_total_bytes)
        ),
    )
    .child(trend(
        history.0.iter().map(|sample| Some(sample.2)),
        theme::v3().green,
    ));
    let mut host = panel("主机信息")
        .child(reading("主机名", metrics.host_name.clone()))
        .child(reading("Linux 内核", metrics.kernel_version.clone()))
        .child(reading("运行时间", format_uptime(metrics.uptime_seconds)))
        .child(reading(
            "平均负载 (1 / 5 / 15 分钟)",
            format!(
                "{:.2} / {:.2} / {:.2}",
                metrics.load_one, metrics.load_five, metrics.load_fifteen
            ),
        ));
    if metrics.swap_total_bytes > 0 {
        host = host.child(reading(
            "交换空间",
            format!(
                "{} / {}",
                format_bytes(metrics.swap_used_bytes),
                format_bytes(metrics.swap_total_bytes)
            ),
        ));
    }
    let services = panel("关键服务").children(metrics.services.iter().map(|service| {
        let (text, color) = service_status(&service.state);
        reading(&service.unit, div().text_color(rgb(color)).child(text))
    }));
    let storage = panel("磁盘容量").children(match metrics.mounts.as_deref() {
        Some(mounts) if !mounts.is_empty() => mounts
            .iter()
            .map(|mount| {
                reading(
                    format!("{} · {}", mount.mount_point, mount.filesystem),
                    format!(
                        "已用 {} / {} · 可用 {}",
                        format_bytes(mount.used_bytes),
                        format_bytes(mount.total_bytes),
                        format_bytes(mount.available_bytes)
                    ),
                )
            })
            .collect(),
        Some(_) => vec![muted("未检测到本地块设备挂载")],
        None => vec![muted("暂无法读取挂载容量")],
    });
    let disk = panel("磁盘读写").children(match metrics.disk_io.as_deref() {
        Some(disks) if !disks.is_empty() => disks
            .iter()
            .map(|disk| {
                reading(
                    &disk.device,
                    format!(
                        "读 {} · 写 {}",
                        format_rate(disk.read_bytes_per_second),
                        format_rate(disk.write_bytes_per_second)
                    ),
                )
            })
            .collect(),
        Some(_) => vec![muted("未检测到块设备")],
        None => vec![muted("暂无法读取磁盘读写")],
    });
    let network = panel("网络").children(match metrics.network.as_deref() {
        Some(interfaces) if !interfaces.is_empty() => interfaces
            .iter()
            .map(|interface| {
                let state = link_status(interface.operstate.as_deref(), interface.carrier);
                reading(
                    format!("{} · {state}", interface.name),
                    format!(
                        "接收 {} · 发送 {}",
                        format_rate(interface.receive_bytes_per_second),
                        format_rate(interface.transmit_bytes_per_second)
                    ),
                )
            })
            .collect(),
        Some(_) => vec![muted("未检测到非回环网卡")],
        None => vec![muted("暂无法读取网卡状态")],
    });
    let temperatures = panel("温度").children(match metrics.temperatures.as_deref() {
        Some(sensors) if !sensors.is_empty() => sensors
            .iter()
            .map(|reading_value| {
                reading(
                    &reading_value.sensor,
                    format!("{:.1} °C", reading_value.celsius),
                )
            })
            .collect(),
        Some(_) => vec![muted("未检测到可读温度传感器")],
        None => vec![muted("暂无法读取温度传感器")],
    });
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_4()
        .child(pair(cpu_panel, memory_panel, compact))
        .child(pair(host, services, compact))
        .child(pair(storage, disk, compact))
        .child(pair(network, temperatures, compact))
}

fn pair(first: Div, second: Div, compact: bool) -> Div {
    div()
        .w_full()
        .flex()
        .gap_4()
        .when(compact, |row| row.flex_col())
        .child(first)
        .child(second)
}

/// v3 面板：实色底 + 细边框 + 圆角 + 阴影 + 顶部 1px 渐变高光线。
///
/// 悬停时阴影增强并叠一圈极淡青色外发光。GPUI 无元素 transform，
/// 因此不做悬停位移（见 docs/UI.md 的平台限制说明）。
fn panel(title: &'static str) -> Div {
    let p = theme::v3();
    div()
        .relative()
        .overflow_hidden()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap_3()
        .p(px(theme::V3_SPACE_4))
        .bg(rgb(p.surface))
        .border_1()
        .border_color(rgb(p.hair))
        .rounded(px(theme::V3_RADIUS_XL))
        .shadow(neon::panel_shadow())
        .hover(|mut style| {
            style.box_shadow = Some(neon::panel_hover_shadow());
            style
        })
        .child(neon::top_highlight())
        .child(
            div()
                .text_size(px(theme::V3_FS_17))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(p.t1))
                .child(title),
        )
}

fn value_panel(title: &'static str, value: String, detail: String) -> Div {
    panel(title)
        .child(
            div()
                .text_size(px(theme::V3_FS_26))
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(rgb(theme::v3().t1))
                .child(value),
        )
        .child(muted(detail))
}

fn reading(label: impl Into<gpui::SharedString>, value: impl IntoElement) -> Div {
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_wrap()
        .gap_2()
        .items_baseline()
        .justify_between()
        .child(muted(label))
        .child(div().min_w(px(0.)).text_size(px(13.)).child(value))
}

fn muted(text: impl Into<gpui::SharedString>) -> Div {
    div()
        .min_w(px(0.))
        .text_size(px(theme::V3_FS_12))
        .text_color(rgb(theme::v3().t2))
        .child(text.into())
}

fn trend(values: impl Iterator<Item = Option<f64>>, accent: u32) -> Div {
    let samples = values.collect::<Vec<_>>();
    let count = samples.iter().filter(|value| value.is_some()).count();
    // 折线只连有效样本，缺口处断开；归一化到 0–1，y 轴向下。
    let points = samples
        .iter()
        .enumerate()
        .filter_map(|(index, value)| {
            value.map(|value| {
                let x = if samples.len() > 1 {
                    index as f32 / (samples.len() - 1) as f32
                } else {
                    0.0
                };
                (x, 1.0 - (value.clamp(0.0, 100.0) / 100.0) as f32)
            })
        })
        .collect::<Vec<_>>();
    let body = if points.len() >= 2 {
        motion::line_grow("nas-trend-line", points, accent)
    } else {
        div()
            .h(px(56.))
            .flex()
            .items_center()
            .child(muted("采样不足，等待下一次刷新"))
            .into_any_element()
    };
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .w_full()
                .h(px(56.))
                // 折线槽是「细元素」，用 track 而不是 sunken。
                .bg(rgb(theme::v3().track))
                .rounded(px(theme::V3_RADIUS_SM))
                .overflow_hidden()
                .child(body),
        )
        .child(muted(if count < 2 {
            format!("{count} 个有效样本")
        } else {
            format!("最近 {count} 个有效样本 · 0–100%")
        }))
}

fn service_status(state: &KeyServiceState) -> (String, u32) {
    match state {
        KeyServiceState::Known {
            active_state,
            sub_state,
        } => match active_state.as_str() {
            "active" => ("运行中".to_owned(), theme::v3().green),
            "inactive" => ("已停止".to_owned(), theme::v3().t2),
            "failed" => ("失败".to_owned(), theme::v3().red),
            _ => (format!("{active_state} · {sub_state}"), theme::v3().t2),
        },
        KeyServiceState::NotFound => ("未安装".to_owned(), theme::v3().t2),
        KeyServiceState::Unavailable => ("暂不可查询".to_owned(), theme::v3().t2),
    }
}

fn link_status(operstate: Option<&str>, carrier: Option<bool>) -> &str {
    match (operstate, carrier) {
        (Some("up"), _) => "已连接",
        (Some("down" | "lowerlayerdown"), _) | (_, Some(false)) => "已断开",
        (_, Some(true)) => "链路已连接",
        (Some("dormant"), _) => "等待连接",
        _ => "状态未知",
    }
}

fn format_bytes(bytes: u64) -> String {
    units(bytes as f64)
}

fn format_rate(rate: Option<f64>) -> String {
    rate.map_or_else(|| "待采样".to_owned(), |rate| format!("{}/s", units(rate)))
}

fn units(mut bytes: f64) -> String {
    for unit in ["B", "KiB", "MiB", "GiB"] {
        if bytes < 1024.0 {
            return format!("{bytes:.1} {unit}");
        }
        bytes /= 1024.0;
    }
    format!("{bytes:.1} TiB")
}

fn format_uptime(seconds: u64) -> String {
    let days = seconds / 86_400;
    let hours = seconds % 86_400 / 3_600;
    let minutes = seconds % 3_600 / 60;
    if days > 0 {
        format!("{days} 天 {hours} 小时 {minutes} 分")
    } else if hours > 0 {
        format!("{hours} 小时 {minutes} 分")
    } else {
        format!("{minutes} 分")
    }
}

fn memory_percent(metrics: &SystemMetricsResponse) -> f64 {
    metrics.memory_used_bytes as f64 * 100.0 / metrics.memory_total_bytes.max(1) as f64
}

pub(crate) fn summary(metrics: &SystemMetricsResponse) -> String {
    use std::fmt::Write;
    let cpu = metrics
        .cpu_usage_percent
        .map_or_else(|| "暂不可用".to_owned(), |usage| format!("{usage:.1}%"));
    let mut text = format!(
        "系统指标已更新：主机 {}，内核 {}，已运行 {}。CPU {cpu}，{} 个逻辑核心。内存 {} / {}，已用 {:.1}%。1 / 5 / 15 分钟负载 {:.2} / {:.2} / {:.2}。采样于 {}。",
        metrics.host_name,
        metrics.kernel_version,
        format_uptime(metrics.uptime_seconds),
        metrics.cpu_cores,
        format_bytes(metrics.memory_used_bytes),
        format_bytes(metrics.memory_total_bytes),
        memory_percent(metrics),
        metrics.load_one,
        metrics.load_five,
        metrics.load_fifteen,
        platform::format_timestamp(metrics.collected_at)
    );
    for mount in metrics.mounts.iter().flatten() {
        let _ = write!(
            text,
            " {} 可用 {}。",
            mount.mount_point,
            format_bytes(mount.available_bytes)
        );
    }
    for disk in metrics.disk_io.iter().flatten() {
        let _ = write!(
            text,
            " {} 读 {}，写 {}。",
            disk.device,
            format_rate(disk.read_bytes_per_second),
            format_rate(disk.write_bytes_per_second)
        );
    }
    for interface in metrics.network.iter().flatten() {
        let _ = write!(
            text,
            " {} {}，接收 {}，发送 {}。",
            interface.name,
            link_status(interface.operstate.as_deref(), interface.carrier),
            format_rate(interface.receive_bytes_per_second),
            format_rate(interface.transmit_bytes_per_second)
        );
    }
    for sensor in metrics.temperatures.iter().flatten() {
        let _ = write!(text, " {} {:.1} 摄氏度。", sensor.sensor, sensor.celsius);
    }
    for service in &metrics.services {
        let _ = write!(
            text,
            " {} {}。",
            service.unit,
            service_status(&service.state).0
        );
    }
    text
}
