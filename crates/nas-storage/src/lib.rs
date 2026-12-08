//! 只读存储清单：块设备、分区、文件系统、UUID、挂载点与 SMART。

mod smart;

use std::{collections::BTreeMap, fs, io, path::Path};

use nas_protocol::{DiskInfo, PartitionInfo, SmartHealth};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("无法读取块设备信息")]
    Directory(#[source] io::Error),
}

/// 块设备的 sysfs 根与挂载信息来源，测试可注入。
#[derive(Clone, Debug)]
pub struct Sysfs {
    block: std::path::PathBuf,
    mountinfo: std::path::PathBuf,
    by_uuid: std::path::PathBuf,
    udev_data: std::path::PathBuf,
}

impl Default for Sysfs {
    fn default() -> Self {
        Self {
            block: "/sys/block".into(),
            mountinfo: "/proc/self/mountinfo".into(),
            by_uuid: "/dev/disk/by-uuid".into(),
            udev_data: "/run/udev/data".into(),
        }
    }
}

impl Sysfs {
    pub fn new(
        block: impl Into<std::path::PathBuf>,
        mountinfo: impl Into<std::path::PathBuf>,
        by_uuid: impl Into<std::path::PathBuf>,
    ) -> Self {
        Self {
            block: block.into(),
            mountinfo: mountinfo.into(),
            by_uuid: by_uuid.into(),
            udev_data: "/run/udev/data".into(),
        }
    }

    /// 指定 udev 数据库目录，测试与容器环境可以替换。
    pub fn with_udev_data(mut self, path: impl Into<std::path::PathBuf>) -> Self {
        self.udev_data = path.into();
        self
    }
}

pub fn disks(sysfs: &Sysfs) -> Result<Vec<DiskInfo>, StorageError> {
    let mounts = read_mounts(&sysfs.mountinfo);
    let uuids = read_uuids(&sysfs.by_uuid);
    let entries = fs::read_dir(&sysfs.block).map_err(StorageError::Directory)?;
    let mut disks = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if skip(&name) {
            continue;
        }
        let root = entry.path();
        let Ok(size) = read_u64(&root.join("size")) else {
            continue;
        };
        let mut partitions = Vec::new();
        if let Ok(children) = fs::read_dir(&root) {
            for child in children.flatten() {
                let part = child.file_name().to_string_lossy().into_owned();
                if !part.starts_with(&name) || part == name {
                    continue;
                }
                let is_partition = child.path().join("partition").is_file();
                let size = read_u64(&child.path().join("size"));
                let (true, Ok(part_size)) = (is_partition, size) else {
                    continue;
                };
                let key = format!("/dev/{part}");
                // 生产部署中 nasd 使用 PrivateDevices=yes，看不到 /dev/disk/by-uuid，
                // 因此优先从 udev 数据库读取文件系统与 UUID，再用挂载表和符号链接兜底。
                let (udev_uuid, udev_filesystem) =
                    udev_properties(sysfs, &child.path().join("dev"));
                partitions.push(PartitionInfo {
                    name: part,
                    size_bytes: part_size.saturating_mul(512),
                    filesystem: mounts
                        .get(&key)
                        .and_then(|(_, fs)| fs.clone())
                        .or(udev_filesystem),
                    uuid: udev_uuid.or_else(|| uuids.get(&key).cloned()),
                    mount_point: mounts.get(&key).and_then(|(mount, _)| mount.clone()),
                });
            }
        }
        partitions.sort_by(|a, b| a.name.cmp(&b.name));
        disks.push(DiskInfo {
            name: name.clone(),
            // sysfs 的 ATA model 会被截断到 16 个字符，优先使用 udev 的完整型号。
            model: udev_model(sysfs, &root.join("dev"))
                .or_else(|| read_trim(&root.join("device/model"))),
            serial: read_trim(&root.join("device/serial")),
            bus: udev_property(sysfs, &root.join("dev"), "ID_BUS"),
            size_bytes: size.saturating_mul(512),
            rotational: read_u64(&root.join("queue/rotational")).unwrap_or(0) == 1,
            removable: read_u64(&root.join("removable")).unwrap_or(0) == 1,
            partitions,
        });
    }
    disks.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(disks)
}

/// 校验设备名只含小写字母与数字，避免把用户输入拼成其他路径。
pub fn valid_device(name: &str) -> bool {
    nas_protocol::privd::valid_device_name(name)
}

fn skip(name: &str) -> bool {
    ["loop", "ram", "zram", "dm-", "md"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

fn read_u64(path: &Path) -> io::Result<u64> {
    fs::read_to_string(path)?
        .trim()
        .parse()
        .map_err(|_| io::Error::other("字段不是数字"))
}

/// 读取 udev 记录并返回其中的属性值。
fn udev_property(sysfs: &Sysfs, dev_file: &Path, key: &str) -> Option<String> {
    let id = read_trim(dev_file)?;
    let data = fs::read_to_string(sysfs.udev_data.join(format!("b{id}"))).ok()?;
    let prefix = format!("E:{key}=");
    data.lines()
        .find_map(|line| line.strip_prefix(&prefix).map(str::to_owned))
}

/// 解码 udev 的 `\xNN` 转义，并去掉尾部填充空格。
fn decode_udev_escaped(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\\'
            && index + 3 < bytes.len()
            && bytes[index + 1] == b'x'
            && let (Ok(high), Ok(low)) = (
                u8::from_str_radix(&value[index + 2..index + 3], 16),
                u8::from_str_radix(&value[index + 3..index + 4], 16),
            )
        {
            decoded.push(high * 16 + low);
            index += 4;
            continue;
        }
        decoded.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&decoded).trim().to_owned()
}

/// 优先使用 udev 记录的完整磁盘型号。
fn udev_model(sysfs: &Sysfs, dev_file: &Path) -> Option<String> {
    let value = udev_property(sysfs, dev_file, "ID_MODEL_ENC")
        .or_else(|| udev_property(sysfs, dev_file, "ID_MODEL"))?;
    let decoded = decode_udev_escaped(&value);
    (!decoded.is_empty()).then_some(decoded)
}

/// 从 udev 数据库（`/run/udev/data/b<major>:<minor>`）读取 UUID 与文件系统。
fn udev_properties(sysfs: &Sysfs, dev_file: &Path) -> (Option<String>, Option<String>) {
    (
        udev_property(sysfs, dev_file, "ID_FS_UUID"),
        udev_property(sysfs, dev_file, "ID_FS_TYPE"),
    )
}

fn read_trim(path: &Path) -> Option<String> {
    let value = fs::read_to_string(path).ok()?;
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn read_mounts(path: &Path) -> BTreeMap<String, (Option<String>, Option<String>)> {
    let mut mounts = BTreeMap::new();
    let Ok(data) = fs::read_to_string(path) else {
        return mounts;
    };
    for line in data.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let Some(separator) = fields.iter().position(|field| *field == "-") else {
            continue;
        };
        let (Some(mount_point), Some(filesystem), Some(source)) = (
            fields.get(4),
            fields.get(separator + 1),
            fields.get(separator + 2),
        ) else {
            continue;
        };
        if !source.starts_with("/dev/") {
            continue;
        }
        mounts.insert(
            (*source).to_owned(),
            (
                Some((*mount_point).to_owned()),
                Some((*filesystem).to_owned()),
            ),
        );
    }
    mounts
}

fn read_uuids(path: &Path) -> BTreeMap<String, String> {
    let mut uuids = BTreeMap::new();
    let Ok(entries) = fs::read_dir(path) else {
        return uuids;
    };
    for entry in entries.flatten() {
        let uuid = entry.file_name().to_string_lossy().into_owned();
        if let Ok(target) = fs::read_link(entry.path()) {
            let resolved = target.to_string_lossy().into_owned();
            let device = resolved.rsplit('/').next().unwrap_or_default().to_owned();
            uuids.insert(format!("/dev/{device}"), uuid);
        }
    }
    uuids
}

pub use smart::parse as parse_smart;
/// 读取单块设备的 SMART 健康摘要；`smartctl` 不存在或设备不支持时返回错误。
pub use smart::{SmartError, Smartctl};

pub async fn smart(device: &str) -> Result<SmartHealth, smart::SmartError> {
    Smartctl::default().read(device).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mountinfo_and_uuid_links_are_mapped_to_device_paths() {
        let dir = std::env::temp_dir().join(format!("nas-storage-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("目录");
        let proc_dir = dir.join("proc");
        std::fs::create_dir_all(&proc_dir).expect("目录");
        std::fs::write(
            proc_dir.join("mountinfo"),
            "36 25 8:2 / / rw,relatime shared:1 - btrfs /dev/sda2 rw\n40 25 8:17 / /data rw shared:5 - xfs /dev/sdb1 rw\n",
        )
        .expect("写文件");
        let by_uuid = dir.join("by-uuid");
        std::fs::create_dir_all(&by_uuid).expect("目录");
        std::os::unix::fs::symlink("../../sdb1", by_uuid.join("5f4b-4276")).expect("链接");

        let mounts = read_mounts(&proc_dir.join("mountinfo"));
        assert_eq!(mounts["/dev/sda2"].0.as_deref(), Some("/"));
        assert_eq!(mounts["/dev/sda2"].1.as_deref(), Some("btrfs"));
        let uuids = read_uuids(&by_uuid);
        assert_eq!(uuids["/dev/sdb1"], "5f4b-4276");
        std::fs::remove_dir_all(&dir).expect("清理");
    }

    #[test]
    fn device_names_skip_virtual_block_devices() {
        for name in ["loop0", "ram0", "zram0", "dm-0", "md0"] {
            assert!(skip(name), "{name}");
        }
        for name in ["sda", "nvme0n1"] {
            assert!(!skip(name), "{name}");
        }
    }

    #[test]
    fn udev_database_supplies_uuid_and_filesystem_for_unmounted_partitions() {
        let dir = std::env::temp_dir().join(format!("nas-storage-udev-{}", std::process::id()));
        let udev = dir.join("udev");
        std::fs::create_dir_all(&udev).expect("目录");
        std::fs::write(
            udev.join("b8:17"),
            "E:ID_FS_UUID=5f4b-4276\nE:ID_FS_TYPE=xfs\n",
        )
        .expect("写文件");
        let sysfs = Sysfs::new(
            dir.join("block"),
            dir.join("mountinfo"),
            dir.join("by-uuid"),
        )
        .with_udev_data(&udev);
        let dev_file = dir.join("dev");
        std::fs::write(&dev_file, "8:17\n").expect("写文件");
        assert_eq!(
            udev_properties(&sysfs, &dev_file),
            (Some("5f4b-4276".to_owned()), Some("xfs".to_owned()))
        );
        std::fs::remove_dir_all(&dir).expect("清理");
    }

    #[test]
    fn udev_model_escapes_are_decoded_and_padding_trimmed() {
        assert_eq!(
            decode_udev_escaped("WDC\\x20WD5000BPVT-75HXZT3\\x20\\x20"),
            "WDC WD5000BPVT-75HXZT3"
        );
        assert_eq!(decode_udev_escaped("tigo_SSD_480GB"), "tigo_SSD_480GB");
    }
}
