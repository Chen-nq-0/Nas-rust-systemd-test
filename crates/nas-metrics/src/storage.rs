//! 本地块设备挂载容量和逐设备 I/O。

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs, io,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::Path,
    time::Instant,
};

use nas_protocol::{DiskIo, MountCapacity};

pub(super) fn mounts(proc_root: &Path) -> io::Result<Vec<MountCapacity>> {
    let data = fs::read(proc_root.join("self/mountinfo"))?;
    let mut mounts = BTreeMap::new();
    for line in data.split(|byte| *byte == b'\n') {
        let Some((target, fstype, source)) = mount_fields(line) else {
            continue;
        };
        if !source.as_os_str().as_bytes().starts_with(b"/dev/") {
            continue;
        }
        let stat = match rustix::fs::statvfs(Path::new(&target)) {
            Ok(stat) => stat,
            Err(error) => {
                tracing::debug!(path = %target.to_string_lossy(), %error, "无法读取挂载容量");
                continue;
            }
        };
        if stat.f_blocks == 0 {
            continue;
        }
        mounts.insert(
            target.clone(),
            MountCapacity {
                mount_point: target.to_string_lossy().into_owned(),
                filesystem: String::from_utf8_lossy(fstype).into_owned(),
                source: source.to_string_lossy().into_owned(),
                total_bytes: stat.f_blocks.saturating_mul(stat.f_frsize),
                used_bytes: stat
                    .f_blocks
                    .saturating_sub(stat.f_bfree)
                    .saturating_mul(stat.f_frsize),
                available_bytes: stat
                    .f_bavail
                    .min(stat.f_bfree)
                    .saturating_mul(stat.f_frsize),
            },
        );
    }
    Ok(mounts.into_values().collect())
}

fn mount_fields(line: &[u8]) -> Option<(OsString, &[u8], OsString)> {
    let mut fields = line.split(|byte| *byte == b' ');
    let target = fields.nth(4)?;
    fields.find(|field| *field == b"-")?;
    Some((unescape(target), fields.next()?, unescape(fields.next()?)))
}

fn unescape(mut value: &[u8]) -> OsString {
    let mut decoded = Vec::with_capacity(value.len());
    while let Some((&byte, rest)) = value.split_first() {
        if byte == b'\\'
            && let Some(prefix) = rest.get(..3)
        {
            let byte = match prefix {
                b"040" => Some(b' '),
                b"011" => Some(b'\t'),
                b"012" => Some(b'\n'),
                b"134" => Some(b'\\'),
                _ => None,
            };
            if let Some(byte) = byte {
                decoded.push(byte);
                value = &rest[3..];
                continue;
            }
        }
        decoded.push(byte);
        value = rest;
    }
    OsString::from_vec(decoded)
}

#[derive(Default, Debug)]
pub(super) struct DiskSampler {
    previous: Option<DiskCounters>,
}

type DeviceKey = (String, u32, u32);
type SectorCounts = (u64, u64);

#[derive(Debug)]
struct DiskCounters {
    at: Instant,
    sectors: BTreeMap<DeviceKey, SectorCounts>,
}

impl DiskSampler {
    pub(super) fn sample(&mut self, proc_root: &Path) -> io::Result<Vec<DiskIo>> {
        let devices = fs::read_dir("/sys/block")?
            .map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().into_owned()))
            .collect::<io::Result<BTreeSet<_>>>()?;
        let sectors = fs::read_to_string(proc_root.join("diskstats"))?
            .lines()
            .filter_map(parse_diskstats)
            .filter(|((name, _, _), _)| {
                devices.contains(name)
                    && !["loop", "ram", "zram"]
                        .iter()
                        .any(|prefix| name.starts_with(prefix))
            })
            .collect();
        let current = DiskCounters {
            at: Instant::now(),
            sectors,
        };
        let result = current
            .sectors
            .iter()
            .map(|(key, (reads, writes))| {
                let rates = self
                    .previous
                    .as_ref()
                    .and_then(|previous| {
                        let (prior_reads, prior_writes) = previous.sectors.get(key)?;
                        let elapsed = current.at.duration_since(previous.at).as_secs_f64();
                        Some((
                            rate(*reads, *prior_reads, elapsed, 512),
                            rate(*writes, *prior_writes, elapsed, 512),
                        ))
                    })
                    .unwrap_or_default();
                DiskIo {
                    device: key.0.clone(),
                    read_bytes_per_second: rates.0,
                    write_bytes_per_second: rates.1,
                }
            })
            .collect();
        self.previous = Some(current);
        Ok(result)
    }
}

fn parse_diskstats(line: &str) -> Option<(DeviceKey, SectorCounts)> {
    let mut fields = line.split_whitespace();
    let major = fields.next()?.parse().ok()?;
    let minor = fields.next()?.parse().ok()?;
    let name = fields.next()?.to_owned();
    let read = fields.nth(2)?.parse().ok()?;
    let written = fields.nth(3)?.parse().ok()?;
    Some(((name, major, minor), (read, written)))
}

pub(super) fn rate(current: u64, previous: u64, seconds: f64, unit: u64) -> Option<f64> {
    (seconds > 0.0).then_some(())?;
    Some(current.checked_sub(previous)? as f64 * unit as f64 / seconds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mountinfo_decodes_escaped_fields_and_optional_columns() {
        let line = br"54 1 8:1 / /data\040pool rw shared:2 - xfs /dev/data\134name rw";
        assert_eq!(
            mount_fields(line),
            Some((
                "/data pool".into(),
                b"xfs".as_slice(),
                "/dev/data\\name".into()
            ))
        );
    }

    #[test]
    fn disk_io_uses_kernel_512_byte_sectors_and_handles_reset() {
        let line = "8 16 sdb 157 0 22 979 3 0 42 357 0 1221 1629";
        assert_eq!(
            parse_diskstats(line),
            Some((("sdb".into(), 8, 16), (22, 42)))
        );
        assert_eq!(rate(22, 2, 0.5, 512), Some(20_480.0));
        assert_eq!(rate(1, 2, 1.0, 512), None);
    }
}
