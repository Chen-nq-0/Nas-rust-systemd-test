//! 网卡状态和字节计数采样。

use std::{collections::BTreeMap, fs, io, path::Path, time::Instant};

use nas_protocol::NetworkInterfaceMetrics;

use super::storage::rate;

#[derive(Debug, Default)]
pub(super) struct NetworkSampler {
    previous: Option<NetworkCounters>,
}

#[derive(Debug)]
struct NetworkCounters {
    at: Instant,
    bytes_by_index: BTreeMap<u32, (u64, u64)>,
}

impl NetworkSampler {
    pub(super) fn sample(&mut self, proc_root: &Path) -> io::Result<Vec<NetworkInterfaceMetrics>> {
        let interfaces = fs::read_to_string(proc_root.join("net/dev"))?;
        let at = Instant::now();
        let mut counters = BTreeMap::new();
        let mut result = Vec::new();
        for (name, receive, transmit) in interfaces.lines().filter_map(parse_interface) {
            let path = Path::new("/sys/class/net").join(name);
            // 网卡消失或改名时不跨接口计算差值。
            let prior = fs::read_to_string(path.join("ifindex"))
                .ok()
                .and_then(|value| value.trim().parse::<u32>().ok())
                .and_then(|index| {
                    counters.insert(index, (receive, transmit));
                    let previous = self.previous.as_ref()?;
                    let (previous_rx, previous_tx) = previous.bytes_by_index.get(&index)?;
                    let seconds = at.duration_since(previous.at).as_secs_f64();
                    Some((
                        rate(receive, *previous_rx, seconds, 1),
                        rate(transmit, *previous_tx, seconds, 1),
                    ))
                });
            let (receive_bytes_per_second, transmit_bytes_per_second) = prior.unwrap_or_default();
            result.push(NetworkInterfaceMetrics {
                name: name.to_owned(),
                operstate: fs::read_to_string(path.join("operstate"))
                    .ok()
                    .map(|state| state.trim().to_owned()),
                carrier: fs::read_to_string(path.join("carrier"))
                    .ok()
                    .and_then(|carrier| match carrier.trim() {
                        "1" => Some(true),
                        "0" => Some(false),
                        _ => None,
                    }),
                receive_bytes_per_second,
                transmit_bytes_per_second,
            });
        }
        self.previous = Some(NetworkCounters {
            at,
            bytes_by_index: counters,
        });
        result.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(result)
    }
}

fn parse_interface(line: &str) -> Option<(&str, u64, u64)> {
    let (name, counts) = line.split_once(':')?;
    let name = name.trim();
    if name.is_empty() || matches!(name, "lo" | "." | "..") || name.contains('/') {
        return None;
    }
    let mut fields = counts.split_whitespace();
    let receive = fields.next()?.parse().ok()?;
    let transmit = fields.nth(7)?.parse().ok()?;
    Some((name, receive, transmit))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn net_dev_reads_rx_and_tx_byte_columns() {
        let counts = "900 30 0 0 0 0 0 0 400 20 0 0 0 0 0 0";
        assert_eq!(
            parse_interface(&format!(" enp1s0: {counts}")),
            Some(("enp1s0", 900, 400))
        );
        assert_eq!(parse_interface(&format!(" lo: {counts}")), None);
        assert_eq!(parse_interface("invalid:"), None);
        assert_eq!(rate(900, 800, 0.25, 1), Some(400.0));
        assert_eq!(rate(900, 1000, 0.25, 1), None);
    }
}
