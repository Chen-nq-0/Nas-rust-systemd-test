//! `/proc/net` 连接计数：只做汇总，不读取连接两端之外的任何字段。
//!
//! TCP 状态 `0A` 为 LISTEN、`01` 为 ESTABLISHED；UDP 无连接状态，
//! 本地端口绑定的条目状态为 `07`。

use std::path::Path;

use nas_protocol::NetworkConnectionCounts;

pub fn read(proc_net: &Path) -> NetworkConnectionCounts {
    let mut counts = NetworkConnectionCounts::default();
    for (name, role) in [
        ("tcp", Role::Tcp),
        ("tcp6", Role::Tcp),
        ("udp", Role::Udp),
        ("udp6", Role::Udp),
    ] {
        let data = std::fs::read_to_string(proc_net.join(name)).unwrap_or_default();
        accumulate(&data, role, &mut counts);
    }
    counts
}

#[derive(Clone, Copy)]
enum Role {
    Tcp,
    Udp,
}

fn accumulate(data: &str, role: Role, counts: &mut NetworkConnectionCounts) {
    for line in data.lines().skip(1) {
        let mut fields = line.split_whitespace();
        let _slot = fields.next();
        let _local = fields.next();
        let _remote = fields.next();
        let Some(state) = fields.next() else {
            continue;
        };
        match role {
            Role::Tcp => {
                counts.tcp_total = counts.tcp_total.saturating_add(1);
                match state {
                    "0A" => counts.tcp_listen = counts.tcp_listen.saturating_add(1),
                    "01" => counts.tcp_established = counts.tcp_established.saturating_add(1),
                    _ => {}
                }
            }
            Role::Udp => {
                counts.udp_total = counts.udp_total.saturating_add(1);
                if state == "07" {
                    counts.udp_bound = counts.udp_bound.saturating_add(1);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_tcp_and_udp_states() {
        let root = std::env::temp_dir().join(format!("nas-conn-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("目录");
        std::fs::write(
            root.join("tcp"),
            "  sl  local_address rem_address   st\n   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0\n   1: 0100007F:1F90 0100007F:D431 01 00000000:00000000 00:00000000 00000000  1000        0\n   2: 0100007F:1F90 0100007F:D432 06 00000000:00000000 00:00000000 00000000  1000        0\n",
        )
        .expect("写入");
        std::fs::write(
            root.join("udp"),
            "  sl  local_address rem_address   st\n   0: 00000000:0035 00000000:0000 07 00000000:00000000 00:00000000 00000000  1000        0\n",
        )
        .expect("写入");
        std::fs::write(root.join("tcp6"), "").expect("写入");
        let counts = read(&root);
        assert_eq!(counts.tcp_listen, 1);
        assert_eq!(counts.tcp_established, 1);
        assert_eq!(counts.tcp_total, 3);
        assert_eq!(counts.udp_bound, 1);
        assert_eq!(counts.udp_total, 1);
        std::fs::remove_dir_all(&root).expect("清理");
    }

    #[test]
    fn missing_proc_files_yield_zero_counts() {
        let counts = read(Path::new("/nonexistent-proc-net"));
        assert_eq!(counts, NetworkConnectionCounts::default());
    }
}
