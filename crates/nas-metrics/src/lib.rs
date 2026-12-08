//! 从 /proc 采集主机与资源指标。
//!
//! 只读取内核导出的文本文件，不调用外部命令，也不依赖任何系统库。
//! 解析函数是纯函数，便于用固定样例做单元测试。

mod network;
mod storage;
mod temperature;

use std::{fs, io, path::PathBuf};

use nas_protocol::{DiskIo, MountCapacity, NetworkInterfaceMetrics, TemperatureReading};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum MetricsError {
    #[error("无法读取 {path}")]
    Read {
        path: String,
        #[source]
        source: io::Error,
    },
    #[error("{0} 的内容无法解析")]
    Parse(&'static str),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CpuTimes {
    /// 除 guest 外各时间字段之和，单位与内核一致（jiffies）。
    pub total: u64,
    /// 空闲时间，包含 iowait。
    pub idle: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Memory {
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub used_bytes: u64,
    pub swap_total_bytes: u64,
    pub swap_used_bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Load {
    pub one: f64,
    pub five: f64,
    pub fifteen: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub host_name: String,
    pub kernel_version: String,
    pub uptime_seconds: u64,
    pub cpu_cores: u32,
    /// 两次相邻采集之间的整机使用率；首次采集没有基线，返回 `None`。
    pub cpu_usage_percent: Option<f64>,
    pub memory: Memory,
    pub load: Load,
    pub mounts: Option<Vec<MountCapacity>>,
    pub disk_io: Option<Vec<DiskIo>>,
    pub network: Option<Vec<NetworkInterfaceMetrics>>,
    pub temperatures: Option<Vec<TemperatureReading>>,
}

/// 串行采集器：保存上一次 CPU 累计值用于计算使用率。
#[derive(Debug)]
pub struct Collector {
    proc_root: PathBuf,
    previous: Option<CpuTimes>,
    disk: storage::DiskSampler,
    network: network::NetworkSampler,
}

impl Collector {
    fn new(proc_root: impl Into<PathBuf>) -> Self {
        Self {
            proc_root: proc_root.into(),
            previous: None,
            disk: storage::DiskSampler::default(),
            network: network::NetworkSampler::default(),
        }
    }

    pub fn system() -> Self {
        Self::new("/proc")
    }

    /// 采样窗口开始时只读取累积计数，挂载容量和传感器留到窗口结束后读取。
    pub fn prime(&mut self) -> Result<(), MetricsError> {
        self.previous = Some(parse_cpu_times(&self.read("stat")?)?.0);
        optional("磁盘读写基线", self.disk.sample(&self.proc_root));
        optional("网卡基线", self.network.sample(&self.proc_root));
        Ok(())
    }

    pub fn collect(&mut self) -> Result<Snapshot, MetricsError> {
        let stat = self.read("stat")?;
        let (cpu, cores) = parse_cpu_times(&stat)?;
        let previous = self.previous.replace(cpu);
        let usage = previous.and_then(|previous| cpu_usage_percent(previous, cpu));

        Ok(Snapshot {
            host_name: self.read("sys/kernel/hostname")?.trim().to_owned(),
            kernel_version: self.read("sys/kernel/osrelease")?.trim().to_owned(),
            uptime_seconds: parse_uptime(&self.read("uptime")?)?,
            cpu_cores: u32::try_from(cores).unwrap_or(u32::MAX),
            cpu_usage_percent: usage,
            memory: parse_meminfo(&self.read("meminfo")?)?,
            load: parse_loadavg(&self.read("loadavg")?)?,
            mounts: optional("挂载容量", storage::mounts(&self.proc_root)),
            disk_io: optional("磁盘读写", self.disk.sample(&self.proc_root)),
            network: optional("网卡", self.network.sample(&self.proc_root)),
            temperatures: optional("温度", temperature::read()),
        })
    }

    fn read(&self, relative: &str) -> Result<String, MetricsError> {
        let path = self.proc_root.join(relative);
        fs::read_to_string(&path).map_err(|source| MetricsError::Read {
            path: path.display().to_string(),
            source,
        })
    }
}

fn optional<T>(label: &str, result: io::Result<T>) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(error) => {
            tracing::debug!(%error, label, "部分系统指标不可用");
            None
        }
    }
}

/// 解析 `/proc/stat`：返回整机累计时间与 CPU 核心数。
fn parse_cpu_times(stat: &str) -> Result<(CpuTimes, usize), MetricsError> {
    let mut aggregate = None;
    let mut cores = 0usize;
    for line in stat.lines() {
        let mut fields = line.split_whitespace();
        let Some(label) = fields.next() else {
            continue;
        };
        if label == "cpu" {
            let values = fields
                .map(|value| value.parse::<u64>())
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| MetricsError::Parse("CPU 时间字段"))?;
            if values.len() < 4 {
                return Err(MetricsError::Parse("CPU 时间字段"));
            }
            // 只累计 user..steal 这 8 个字段，guest 已包含在 user 中。
            let total = values.iter().take(8).sum();
            let idle = values.get(3).copied().unwrap_or(0) + values.get(4).copied().unwrap_or(0);
            aggregate = Some(CpuTimes { total, idle });
        } else if label
            .strip_prefix("cpu")
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
        {
            cores += 1;
        }
    }
    let cpu = aggregate.ok_or(MetricsError::Parse("缺少整机 CPU 统计"))?;
    if cores == 0 {
        return Err(MetricsError::Parse("缺少 CPU 核心统计"));
    }
    Ok((cpu, cores))
}

/// 由两次累计值计算使用率。
///
/// 内核按固定节拍累加时间，两次请求可能落在同一节拍内；此时没有可用的
/// 增量，返回 `None`，而不是把一次正常请求当成错误。
fn cpu_usage_percent(previous: CpuTimes, current: CpuTimes) -> Option<f64> {
    let total = current.total.checked_sub(previous.total)?;
    let idle = current.idle.saturating_sub(previous.idle);
    if total == 0 {
        return None;
    }
    let busy = total.saturating_sub(idle);
    Some(busy as f64 * 100.0 / total as f64)
}

/// 解析 `/proc/meminfo`，单位统一换算为字节。
fn parse_meminfo(meminfo: &str) -> Result<Memory, MetricsError> {
    let mut mem_total = None;
    let mut mem_available = None;
    let mut swap_total = 0u64;
    let mut swap_free = 0u64;
    for line in meminfo.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        if !matches!(key, "MemTotal" | "MemAvailable" | "SwapTotal" | "SwapFree") {
            continue;
        }
        let mut parts = rest.split_whitespace();
        let value = parts.next().ok_or(MetricsError::Parse("内存容量字段"))?;
        let value: u64 = value
            .parse()
            .map_err(|_| MetricsError::Parse("内存容量字段"))?;
        let bytes = match parts.next() {
            Some("kB") => value
                .checked_mul(1024)
                .ok_or(MetricsError::Parse("内存容量字段"))?,
            _ => return Err(MetricsError::Parse("内存单位")),
        };
        match key {
            "MemTotal" => mem_total = Some(bytes),
            "MemAvailable" => mem_available = Some(bytes),
            "SwapTotal" => swap_total = bytes,
            "SwapFree" => swap_free = bytes,
            _ => {}
        }
    }
    let total_bytes = mem_total.ok_or(MetricsError::Parse("缺少 MemTotal"))?;
    let available_bytes = mem_available.ok_or(MetricsError::Parse("缺少 MemAvailable"))?;
    if total_bytes == 0 || available_bytes > total_bytes || swap_free > swap_total {
        return Err(MetricsError::Parse("内存容量字段"));
    }
    Ok(Memory {
        total_bytes,
        available_bytes,
        used_bytes: total_bytes.saturating_sub(available_bytes),
        swap_total_bytes: swap_total,
        swap_used_bytes: swap_total.saturating_sub(swap_free),
    })
}

/// 解析 `/proc/loadavg` 的前三个值。
fn parse_loadavg(loadavg: &str) -> Result<Load, MetricsError> {
    let mut fields = loadavg.split_whitespace();
    let mut next = || -> Result<f64, MetricsError> {
        let value: f64 = fields
            .next()
            .ok_or(MetricsError::Parse("缺少负载字段"))?
            .parse()
            .map_err(|_| MetricsError::Parse("负载字段"))?;
        if !value.is_finite() || value < 0.0 {
            return Err(MetricsError::Parse("负载字段"));
        }
        Ok(value)
    };
    Ok(Load {
        one: next()?,
        five: next()?,
        fifteen: next()?,
    })
}

/// 解析 `/proc/uptime` 的第一个字段（秒，向下取整）。
fn parse_uptime(uptime: &str) -> Result<u64, MetricsError> {
    let seconds: f64 = uptime
        .split_whitespace()
        .next()
        .ok_or(MetricsError::Parse("缺少运行时间"))?
        .parse()
        .map_err(|_| MetricsError::Parse("运行时间字段"))?;
    if !seconds.is_finite() || seconds < 0.0 {
        return Err(MetricsError::Parse("运行时间字段"));
    }
    Ok(seconds.floor() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAT: &str = "cpu  100 20 30 400 50 5 5 0 0 0\n\
cpu0 50 10 15 200 25 2 3 0 0 0\n\
cpu1 50 10 15 200 25 3 2 0 0 0\n\
intr 1 2 3\nctxt 4\n";

    #[test]
    fn cpu_stat_totals_exclude_guest_and_count_cores() {
        let (times, cores) = parse_cpu_times(STAT).expect("样例应可解析");
        assert_eq!(cores, 2);
        assert_eq!(times.total, 100 + 20 + 30 + 400 + 50 + 5 + 5);
        assert_eq!(times.idle, 450);
    }

    #[test]
    fn cpu_usage_is_busy_share_of_the_delta() {
        let previous = CpuTimes {
            total: 1000,
            idle: 800,
        };
        let current = CpuTimes {
            total: 1200,
            idle: 900,
        };
        let usage = cpu_usage_percent(previous, current).expect("应有使用率");
        assert!((usage - 50.0).abs() < f64::EPSILON);
        assert_eq!(cpu_usage_percent(current, current), None);
        assert!(cpu_usage_percent(current, previous).is_none());
    }

    #[test]
    fn meminfo_converts_kilobytes_and_derives_used() {
        let meminfo = "MemTotal: 16384000 kB\nMemFree: 1000 kB\nMemAvailable: 4096000 kB\n\
SwapTotal: 2048000 kB\nSwapFree: 1024000 kB\n";
        let memory = parse_meminfo(meminfo).expect("样例应可解析");
        assert_eq!(memory.total_bytes, 16_384_000 * 1024);
        assert_eq!(memory.available_bytes, 4_096_000 * 1024);
        assert_eq!(memory.used_bytes, 12_288_000 * 1024);
        assert_eq!(memory.swap_used_bytes, 1_024_000 * 1024);
    }

    #[test]
    fn load_and_uptime_parse_documented_fields() {
        let load = parse_loadavg("0.42 0.31 0.28 2/512 12345\n").expect("样例应可解析");
        assert!((load.one - 0.42).abs() < f64::EPSILON);
        assert!((load.fifteen - 0.28).abs() < f64::EPSILON);
        assert_eq!(
            parse_uptime("9876.54 54321.00\n").expect("样例应可解析"),
            9876
        );
    }

    #[test]
    fn malformed_input_is_reported_not_defaulted() {
        assert!(parse_cpu_times("cpu0 1 2 3 4 5\n").is_err());
        assert!(parse_cpu_times("intr 1\n").is_err());
        assert!(parse_meminfo("MemFree: 1 kB\n").is_err());
        assert!(parse_loadavg("0.1 0.2\n").is_err());
        assert!(parse_uptime("soon\n").is_err());
    }

    #[test]
    fn collector_reads_the_live_proc_tree() {
        let mut collector = Collector::system();
        let first = collector.collect().expect("应能读取本机 /proc");
        assert!(!first.host_name.is_empty());
        assert!(first.memory.total_bytes > 0);
        let second = collector.collect().expect("应能再次读取本机 /proc");
        if let Some(usage) = second.cpu_usage_percent {
            assert!((0.0..=100.0).contains(&usage), "使用率越界：{usage}");
        }
    }

    #[test]
    fn collector_reads_a_synthetic_proc_tree() {
        let root = std::env::temp_dir().join(format!("nas-metrics-{}", std::process::id()));
        let kernel = root.join("sys/kernel");
        std::fs::create_dir_all(&kernel).expect("应能创建临时目录");
        std::fs::write(root.join("stat"), STAT).expect("应能写入 stat");
        std::fs::write(
            root.join("meminfo"),
            "MemTotal: 1024 kB\nMemAvailable: 512 kB\n",
        )
        .expect("应能写入 meminfo");
        std::fs::write(root.join("loadavg"), "0.10 0.20 0.30 1/1 1\n").expect("应能写入 loadavg");
        std::fs::write(root.join("uptime"), "61.00 120.00\n").expect("应能写入 uptime");
        std::fs::write(kernel.join("hostname"), "nas-test\n").expect("应能写入 hostname");
        std::fs::write(kernel.join("osrelease"), "6.0.0-test\n").expect("应能写入 osrelease");

        let mut collector = Collector::new(&root);
        let first = collector.collect().expect("首次采集应成功");
        assert_eq!(first.host_name, "nas-test");
        assert_eq!(first.kernel_version, "6.0.0-test");
        assert_eq!(first.uptime_seconds, 61);
        assert_eq!(first.cpu_cores, 2);
        assert!(first.cpu_usage_percent.is_none());
        assert_eq!(first.memory.used_bytes, 512 * 1024);

        std::fs::write(
            root.join("stat"),
            "cpu  200 40 60 1000 100 10 10 0 0 0\ncpu0 1\ncpu1 1\n",
        )
        .expect("应能更新 stat");
        let second = collector.collect().expect("再次采集应成功");
        // 增量：总 810，空闲 650，忙碌 160。
        let usage = second.cpu_usage_percent.expect("应能计算使用率");
        assert!((usage - 160.0 * 100.0 / 810.0).abs() < 1e-9);

        std::fs::remove_dir_all(&root).expect("应能清理临时目录");
    }
}
