//! System info for the stats panel, read only from `/sys` and `/proc`.
//! No injection, and no FPS counter: that would need the game's pipeline.
//! Every read is size-capped and failure-tolerant — a missing sensor or file
//! just omits its row.

use std::path::Path;

/// Never read more than this from a sysfs/procfs file.
const MAX_BYTES: u64 = 256 * 1024;

/// hwmon device names treated as CPU temperature sensors.
const CPU_HWMON: &[&str] = &["k10temp", "zenpower", "coretemp", "cpu_thermal", "acpitz"];
/// CPU sensor labels preferred over the hottest reading, in order (the
/// package/SoC reading rather than one core or the ACPI zone).
const CPU_LABELS: &[&str] = &["Package id 0", "Tctl", "Tdie", "CPU"];
/// hwmon device names treated as GPU temperature sensors.
const GPU_HWMON: &[&str] = &["amdgpu", "nouveau", "radeon", "i915", "xe"];
/// GPU sensor labels preferred over the hottest reading, in order.
const GPU_LABELS: &[&str] = &["edge", "junction", "mem"];

/// The system rows for the stats panel, from the default kernel paths.
pub fn collect() -> Vec<(String, String)> {
    collect_from(
        Path::new("/sys/class/hwmon"),
        Path::new("/proc/loadavg"),
        Path::new("/proc/meminfo"),
        Path::new("/proc/uptime"),
    )
}

/// `collect` with the kernel paths as parameters, so tests can point them at
/// fixtures. The wall clock is not a row here; the stats page shows it in its
/// header.
pub fn collect_from(
    hwmon_root: &Path,
    loadavg: &Path,
    meminfo: &Path,
    uptime: &Path,
) -> Vec<(String, String)> {
    let mut rows = Vec::new();
    if let Some(secs) = read_small(uptime).and_then(|t| parse_uptime_secs(&t)) {
        rows.push(("Uptime".to_string(), crate::game::format_elapsed(secs)));
    }
    if let Some(load) = read_small(loadavg).and_then(|t| parse_loadavg(&t)) {
        rows.push(("Load".to_string(), load));
    }
    if let Some((total_kb, avail_kb)) = read_small(meminfo).and_then(|t| parse_meminfo(&t)) {
        rows.push((
            "Memory".to_string(),
            format!(
                "{} / {}",
                format_gib(total_kb.saturating_sub(avail_kb)),
                format_gib(total_kb)
            ),
        ));
    }
    if let Some(milli) = cpu_temp(hwmon_root) {
        rows.push(("CPU temp".to_string(), format_temp(milli)));
    }
    if let Some(milli) = gpu_temp(hwmon_root) {
        rows.push(("GPU temp".to_string(), format_temp(milli)));
    }
    rows
}

/// Millidegrees Celsius as "61 °C".
fn format_temp(milli: i64) -> String {
    format!("{:.0} °C", milli as f64 / 1000.0)
}

/// First field of /proc/uptime (seconds of uptime) as whole seconds.
pub fn parse_uptime_secs(text: &str) -> Option<u64> {
    text.split_whitespace()
        .next()?
        .parse::<f64>()
        .ok()
        .map(|f| f.max(0.0) as u64)
}

/// The 1/5/15-minute load averages of /proc/loadavg as "0.52 0.58 0.59".
pub fn parse_loadavg(text: &str) -> Option<String> {
    let mut fields = text.split_whitespace();
    let mut next = || fields.next()?.parse::<f64>().ok();
    let (a, b, c) = (next()?, next()?, next()?);
    Some(format!("{a:.2} {b:.2} {c:.2}"))
}

/// (MemTotal, MemAvailable) in kB from /proc/meminfo; `None` if either is
/// missing or unparsable.
pub fn parse_meminfo(text: &str) -> Option<(u64, u64)> {
    let mut total = None;
    let mut avail = None;
    for line in text.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let kb = rest
            .split_whitespace()
            .next()
            .and_then(|v| v.parse::<u64>().ok());
        match key.trim() {
            "MemTotal" => total = kb,
            "MemAvailable" => avail = kb,
            _ => {}
        }
    }
    Some((total?, avail?))
}

/// kB as "16 GiB" / "1.5 GiB" (one decimal below 10 GiB).
pub fn format_gib(kb: u64) -> String {
    let gib = kb as f64 / 1024.0 / 1024.0;
    if gib >= 10.0 {
        format!("{gib:.0} GiB")
    } else {
        format!("{gib:.1} GiB")
    }
}

/// CPU temperature in millidegrees from the hwmon tree at `hwmon_root`.
pub fn cpu_temp(hwmon_root: &Path) -> Option<i64> {
    pick_temp(&hwmon_temps(hwmon_root), CPU_HWMON, CPU_LABELS)
}

/// One temp sensor reading: (hwmonN dir, device name, label, millidegrees).
type TempReading = (String, String, String, i64);

/// GPU temperature in millidegrees from the hwmon tree at `hwmon_root`.
/// Several GPU hwmon devices can exist (an amdgpu dGPU plus a Raphael iGPU):
/// the discrete card exposes more temp sensors (edge, junction, mem, ...)
/// than the iGPU (edge only), so the device with the most sensors wins instead
/// of the hottest reading across all of them. Two cards can share one device
/// name ("amdgpu"), so devices are told apart by their hwmonN dir.
pub fn gpu_temp(hwmon_root: &Path) -> Option<i64> {
    let temps = hwmon_temps(hwmon_root);
    let gpu: Vec<&TempReading> = temps
        .iter()
        .filter(|(_, device, _, _)| GPU_HWMON.contains(&device.as_str()))
        .collect();
    let best = gpu
        .iter()
        .map(|(hwmon, _, _, _)| hwmon.as_str())
        .max_by_key(|hwmon| {
            gpu.iter()
                .filter(|(h, _, _, _)| h.as_str() == *hwmon)
                .count()
        })
        .map(str::to_string)?;
    let rows: Vec<TempReading> = gpu
        .into_iter()
        .filter(|(h, _, _, _)| h.as_str() == best)
        .cloned()
        .collect();
    pick_temp(&rows, GPU_HWMON, GPU_LABELS)
}

/// All (hwmonN dir, device, label, millidegrees) temp sensors under
/// `hwmon_root`: each hwmonN directory's `name`, and every `tempN_input` with
/// its `tempN_label` ("tempN" when the label file is missing). The dir is
/// kept because two cards can share one device name (two "amdgpu").
fn hwmon_temps(hwmon_root: &Path) -> Vec<TempReading> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(hwmon_root) else {
        return out;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        let hwmon = entry.file_name().to_string_lossy().into_owned();
        let Some(device) = read_small(&dir.join("name")).map(|s| s.trim().to_string()) else {
            continue;
        };
        // Only CPU/GPU sensors are ever used; skip the rest (nvme, spd5118,
        // NIC, ...) before reading any of their temp files.
        if !CPU_HWMON.contains(&device.as_str()) && !GPU_HWMON.contains(&device.as_str()) {
            continue;
        }
        let Ok(files) = std::fs::read_dir(&dir) else {
            continue;
        };
        for file in files.flatten() {
            let fname = file.file_name().to_string_lossy().into_owned();
            let Some(n) = fname
                .strip_prefix("temp")
                .and_then(|rest| rest.strip_suffix("_input"))
            else {
                continue;
            };
            let Some(milli) = read_small(&file.path()).and_then(|t| t.trim().parse::<i64>().ok())
            else {
                continue;
            };
            let label = read_small(&dir.join(format!("temp{n}_label")))
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|| format!("temp{n}"));
            out.push((hwmon.clone(), device.clone(), label, milli));
        }
    }
    out
}

/// Picks a temperature among `temps` from the given hwmon devices: the
/// hottest reading among the preferred labels when any matches, else the
/// hottest reading overall.
fn pick_temp(temps: &[TempReading], devices: &[&str], preferred: &[&str]) -> Option<i64> {
    let candidates: Vec<i64> = temps
        .iter()
        .filter(|(_, device, _, _)| devices.contains(&device.as_str()))
        .map(|(_, _, _, milli)| *milli)
        .collect();
    if candidates.is_empty() {
        return None;
    }
    for label in preferred {
        let matching: Vec<i64> = temps
            .iter()
            .filter(|(_, device, l, _)| devices.contains(&device.as_str()) && l == label)
            .map(|(_, _, _, milli)| *milli)
            .collect();
        if let Some(max) = matching.into_iter().max() {
            return Some(max);
        }
    }
    candidates.into_iter().max()
}

/// Reads a small regular file, capped at MAX_BYTES (the read is capped too,
/// the file could grow between the metadata check and here).
fn read_small(path: &Path) -> Option<String> {
    use std::io::Read;
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return None;
    }
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_BYTES + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() <= MAX_BYTES as usize).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("glasspane-test-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Writes a fake hwmon device: `<root>/hwmon<i>/name` plus tempN_input/label files.
    fn hwmon_device(root: &Path, i: usize, name: &str, temps: &[(&str, i64)]) {
        let dir = root.join(format!("hwmon{i}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("name"), format!("{name}\n")).unwrap();
        for (n, (label, milli)) in temps.iter().enumerate() {
            let n = n + 1;
            std::fs::write(dir.join(format!("temp{n}_input")), format!("{milli}\n")).unwrap();
            if !label.is_empty() {
                std::fs::write(dir.join(format!("temp{n}_label")), format!("{label}\n")).unwrap();
            }
        }
    }

    #[test]
    fn parse_uptime_secs_reads_first_field() {
        assert_eq!(parse_uptime_secs("123456.78 999999.99\n"), Some(123456));
        assert_eq!(parse_uptime_secs("0.5 1.0"), Some(0));
        assert_eq!(parse_uptime_secs("garbage"), None);
        assert_eq!(parse_uptime_secs(""), None);
    }

    #[test]
    fn parse_loadavg_formats_three_values() {
        assert_eq!(
            parse_loadavg("0.52 0.58 0.59 1/234 5678\n"),
            Some("0.52 0.58 0.59".to_string())
        );
        assert_eq!(parse_loadavg("1.5 2.5"), None, "needs all three");
        assert_eq!(parse_loadavg(""), None);
    }

    #[test]
    fn parse_meminfo_reads_total_and_available() {
        let text = "MemTotal:       16384000 kB\nMemFree:         1000000 kB\nMemAvailable:   12288000 kB\nBuffers:          500000 kB\n";
        assert_eq!(parse_meminfo(text), Some((16384000, 12288000)));
        assert_eq!(
            parse_meminfo("MemTotal: 100 kB\n"),
            None,
            "missing MemAvailable"
        );
        assert_eq!(
            parse_meminfo("MemTotal: abc kB\nMemAvailable: 1 kB\n"),
            None
        );
        assert_eq!(parse_meminfo(""), None);
    }

    #[test]
    fn format_gib_examples() {
        assert_eq!(format_gib(16 * 1024 * 1024), "16 GiB");
        assert_eq!(format_gib(1536 * 1024), "1.5 GiB");
        assert_eq!(format_gib(0), "0.0 GiB");
        assert_eq!(format_gib(10 * 1024 * 1024), "10 GiB");
    }

    #[test]
    fn cpu_temp_prefers_package_label_over_cores() {
        let dir = temp_dir("hwmon-cpu");
        hwmon_device(
            &dir,
            0,
            "coretemp",
            &[
                ("Package id 0", 45000),
                ("Core 0", 62000),
                ("Core 1", 58000),
            ],
        );
        hwmon_device(&dir, 1, "acpitz", &[("", 40000)]);
        assert_eq!(
            cpu_temp(&dir),
            Some(45000),
            "Package id 0 wins over hotter cores"
        );
        assert_eq!(gpu_temp(&dir), None, "no GPU device");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn cpu_temp_falls_back_to_tctl_then_hottest() {
        let dir = temp_dir("hwmon-k10");
        hwmon_device(
            &dir,
            0,
            "k10temp",
            &[("Tctl", 55000), ("Tdie", 51000), ("Tccd1", 60000)],
        );
        assert_eq!(cpu_temp(&dir), Some(55000), "Tctl preferred");
        // No preferred label: the hottest reading.
        let dir2 = temp_dir("hwmon-generic");
        hwmon_device(&dir2, 0, "cpu_thermal", &[("", 47000), ("", 52000)]);
        assert_eq!(cpu_temp(&dir2), Some(52000));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&dir2).ok();
    }

    #[test]
    fn gpu_temp_prefers_edge_label() {
        let dir = temp_dir("hwmon-gpu");
        hwmon_device(
            &dir,
            0,
            "amdgpu",
            &[("edge", 55000), ("junction", 71000), ("mem", 60000)],
        );
        hwmon_device(&dir, 1, "nvme", &[("Composite", 40000)]);
        assert_eq!(
            gpu_temp(&dir),
            Some(55000),
            "edge wins over hotter junction"
        );
        assert_eq!(cpu_temp(&dir), None, "nvme is not a CPU sensor");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn gpu_temp_prefers_the_discrete_gpu_over_the_igpu() {
        let dir = temp_dir("hwmon-two-amdgpu");
        // dGPU: edge + junction + mem, cooler at idle. iGPU (Raphael): edge
        // only, but hotter — the hottest-reading rule would pick the iGPU.
        hwmon_device(
            &dir,
            2,
            "amdgpu",
            &[("edge", 40000), ("junction", 50000), ("mem", 45000)],
        );
        hwmon_device(&dir, 3, "amdgpu", &[("edge", 55000)]);
        assert_eq!(
            gpu_temp(&dir),
            Some(40000),
            "the dGPU (most sensors) wins over the hotter iGPU edge"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn hwmon_temps_skips_devices_that_are_neither_cpu_nor_gpu() {
        let dir = temp_dir("hwmon-skip");
        hwmon_device(&dir, 0, "k10temp", &[("Tctl", 55000)]);
        // An unrelated device whose temp input is garbled must not matter:
        // its files are never read.
        let nvme = dir.join("hwmon1");
        std::fs::create_dir_all(&nvme).unwrap();
        std::fs::write(nvme.join("name"), "nvme\n").unwrap();
        std::fs::write(nvme.join("temp1_input"), "not-a-number\n").unwrap();
        assert_eq!(cpu_temp(&dir), Some(55000));
        assert_eq!(gpu_temp(&dir), None);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn temps_ignore_missing_or_garbled_files() {
        let dir = temp_dir("hwmon-bad");
        let hw = dir.join("hwmon0");
        std::fs::create_dir_all(&hw).unwrap();
        std::fs::write(hw.join("name"), "k10temp\n").unwrap();
        std::fs::write(hw.join("temp1_input"), "not-a-number\n").unwrap();
        // No name file at all for hwmon1.
        let hw1 = dir.join("hwmon1");
        std::fs::create_dir_all(&hw1).unwrap();
        std::fs::write(hw1.join("temp1_input"), "50000\n").unwrap();
        assert_eq!(cpu_temp(&dir), None);
        assert_eq!(cpu_temp(&dir.join("missing")), None);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn collect_from_builds_rows_from_fixtures() {
        let dir = temp_dir("collect");
        let hwmon = dir.join("hwmon");
        hwmon_device(&hwmon, 0, "coretemp", &[("Package id 0", 61000)]);
        hwmon_device(&hwmon, 1, "amdgpu", &[("edge", 55000)]);
        let loadavg = dir.join("loadavg");
        std::fs::write(&loadavg, "0.52 0.58 0.59 1/234 5678\n").unwrap();
        let meminfo = dir.join("meminfo");
        // 16 GiB total, 12 GiB available: 4 GiB used.
        std::fs::write(
            &meminfo,
            "MemTotal:       16777216 kB\nMemAvailable:   12582912 kB\n",
        )
        .unwrap();
        let uptime = dir.join("uptime");
        std::fs::write(&uptime, "7980.5 99999.0\n").unwrap();
        let rows = collect_from(&hwmon, &loadavg, &meminfo, &uptime);
        assert_eq!(
            rows,
            vec![
                ("Uptime".to_string(), "2h 13m".to_string()),
                ("Load".to_string(), "0.52 0.58 0.59".to_string()),
                ("Memory".to_string(), "4.0 GiB / 16 GiB".to_string()),
                ("CPU temp".to_string(), "61 °C".to_string()),
                ("GPU temp".to_string(), "55 °C".to_string()),
            ]
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn collect_from_omits_missing_files() {
        let dir = temp_dir("collect-missing");
        let rows = collect_from(
            &dir.join("no-hwmon"),
            &dir.join("no-loadavg"),
            &dir.join("no-meminfo"),
            &dir.join("no-uptime"),
        );
        assert!(rows.is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }
}
