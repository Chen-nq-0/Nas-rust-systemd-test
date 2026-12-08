//! Linux 温度传感器读数，优先使用带标签的 hwmon。

use std::{fs, io, path::Path};

use nas_protocol::TemperatureReading;

pub(super) fn read() -> io::Result<Vec<TemperatureReading>> {
    let hwmon = hwmon_readings(Path::new("/sys/class/hwmon"));
    if hwmon.as_ref().is_ok_and(|readings| !readings.is_empty()) {
        return hwmon;
    }
    let thermal = list(Path::new("/sys/class/thermal"), "thermal_zone").map(|zones| {
        zones
            .into_iter()
            .filter_map(|zone| {
                let label = label(&zone.join("type")).unwrap_or_else(|| {
                    zone.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                });
                read_celsius(&zone.join("temp")).map(|celsius| TemperatureReading {
                    sensor: label,
                    celsius,
                })
            })
            .collect::<Vec<_>>()
    });
    match (hwmon, thermal) {
        (_, Ok(readings)) if !readings.is_empty() => Ok(readings),
        (Err(error), _) | (_, Err(error)) => Err(error),
        (_, Ok(readings)) => Ok(readings),
    }
}

fn hwmon_readings(root: &Path) -> io::Result<Vec<TemperatureReading>> {
    let mut readings = Vec::new();
    for device in list(root, "hwmon")? {
        let name = label(&device.join("name")).unwrap_or_else(|| {
            device
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        });
        for input in list(&device, "temp")? {
            let Some(index) = input
                .file_name()
                .and_then(|value| value.to_str())
                .and_then(sensor_index)
            else {
                continue;
            };
            let Some(celsius) = read_celsius(&input) else {
                continue;
            };
            let description = label(&device.join(format!("temp{index}_label")));
            let sensor = match description {
                Some(description) => format!("{name} · {description}"),
                None => format!("{name} · temp{index}"),
            };
            readings.push(TemperatureReading { sensor, celsius });
        }
    }
    Ok(readings)
}

fn list(root: &Path, prefix: &str) -> io::Result<Vec<std::path::PathBuf>> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry?;
        if entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(prefix))
        {
            paths.push(entry.path());
        }
    }
    paths.sort_unstable();
    Ok(paths)
}

fn label(path: &Path) -> Option<String> {
    let value = fs::read_to_string(path).ok()?;
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn sensor_index(name: &str) -> Option<&str> {
    let index = name.strip_prefix("temp")?.strip_suffix("_input")?;
    (!index.is_empty() && index.bytes().all(|byte| byte.is_ascii_digit())).then_some(index)
}

fn read_celsius(path: &Path) -> Option<f64> {
    millidegrees(&fs::read_to_string(path).ok()?)
}

fn millidegrees(text: &str) -> Option<f64> {
    let milli = text.trim().parse::<i32>().ok()?;
    // 拒绝常见的故障哨兵及零开尔文以下的数值。
    (-273_150..=300_000)
        .contains(&milli)
        .then(|| f64::from(milli) / 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensors_decode_millidegrees_without_fabricating_missing_values() {
        assert_eq!(sensor_index("temp12_input"), Some("12"));
        assert_eq!(sensor_index("temp2_max"), None);
        assert_eq!(millidegrees("42000\n"), Some(42.0));
        assert_eq!(millidegrees("-500"), Some(-0.5));
        assert_eq!(millidegrees("-274000"), None);
        assert_eq!(millidegrees("fault"), None);
    }
}
