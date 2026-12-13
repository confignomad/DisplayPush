// Real readings from this PC, refreshed once a second in the background.
//
// CPU %, RAM and the graphics card come from Windows. Windows has no dependable CPU temperature,
// so that comes from our own service (cputemp.rs), or else from HWiNFO, if it's running with "Report value in Gadget" on
// for the CPU temperature. HWiNFO then writes it to the registry under
// HKCU\Software\HWiNFO64\VSB as Label0/Value0, Label1/Value1 and so on.
//
// A reading we don't have is `None` and shows as "--". Nothing is made up.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sysinfo::System;

#[cfg(windows)]
use crate::gpu::{Gpu, GpuReadings};

const INTERVAL: Duration = Duration::from_secs(1);
/// HWiNFO leaves its last values behind when it closes. Older than this is stale.
#[cfg(windows)]
const TEMP_MAX_AGE: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Readings {
    /// 0 to 100.
    pub cpu: Option<f32>,
    /// 0 to 100.
    pub ram: Option<f32>,
    pub cpu_temp_c: Option<f32>,
    pub gpu: GpuReadings,
}

/// The graphics card may not be there yet, or restart after a driver update.
const GPU_RETRY: Duration = Duration::from_secs(30);

#[derive(Default)]
struct Shared {
    readings: Readings,
    gpu_name: Option<String>,
}

#[derive(Clone)]
pub struct Sensors(Arc<Mutex<Shared>>);

impl Sensors {
    pub fn start() -> Self {
        let sensors = Self(Arc::default());
        let out = sensors.clone();
        std::thread::spawn(move || {
            // If Windows won't give us CPU and RAM, they stay "--".
            let mut sys = System::new().ok();
            // CPU usage is the change between two samples, so this one only
            // sets the starting point.
            if let Some(sys) = &mut sys {
                sys.refresh_cpu_usage();
            }
            let mut gpu = Gpu::open();
            let mut gpu_worked = Instant::now();
            loop {
                std::thread::sleep(INTERVAL);
                let card = gpu.as_mut().map(Gpu::read).unwrap_or_default();
                if card.usage.is_some() {
                    gpu_worked = Instant::now();
                } else if gpu_worked.elapsed() > GPU_RETRY {
                    gpu = Gpu::open();
                    gpu_worked = Instant::now();
                }
                let mut readings = Readings {
                    cpu_temp_c: cpu_temp(),
                    gpu: card,
                    ..Default::default()
                };
                if let Some(sys) = &mut sys {
                    sys.refresh_cpu_usage();
                    sys.refresh_memory();
                    readings.cpu = Some(sys.global_cpu_usage().clamp(0.0, 100.0));
                    readings.ram = percent(sys.used_memory(), sys.total_memory());
                }
                let gpu_name = gpu.as_ref().map(|g| g.name.clone());
                *out.0.lock().unwrap() = Shared { readings, gpu_name };
            }
        });
        sensors
    }

    pub fn read(&self) -> Readings {
        self.0.lock().unwrap().readings
    }

    pub fn gpu_name(&self) -> Option<String> {
        self.0.lock().unwrap().gpu_name.clone()
    }
}

fn percent(used: u64, total: u64) -> Option<f32> {
    (total > 0).then(|| (used as f64 / total as f64 * 100.0) as f32)
}

#[cfg(windows)]
const GADGET: &str = r"Software\HWiNFO64\VSB";

/// From our own service, or else from HWiNFO.
#[cfg(windows)]
fn cpu_temp() -> Option<f32> {
    crate::cputemp::read(TEMP_MAX_AGE).or_else(hwinfo_cpu_temp)
}

#[cfg(windows)]
fn hwinfo_cpu_temp() -> Option<f32> {
    gadget_cpu_temp(GADGET, TEMP_MAX_AGE)
}

/// Why HWiNFO gives no CPU temperature, and which step fixes it.
#[cfg(windows)]
pub fn what_is_missing() -> &'static str {
    missing_from(GADGET, TEMP_MAX_AGE)
}

#[cfg(windows)]
fn missing_from(path: &str, max_age: Duration) -> &'static str {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    let Ok(key) = RegKey::predef(HKEY_CURRENT_USER).open_subkey(path) else {
        return "HWiNFO isn't sharing anything yet. Having it open isn't enough: do steps 3 to 6.";
    };
    let age = key.query_info().ok().map(|i| {
        let age = chrono::Utc::now().naive_utc() - i.get_last_write_time_chrono();
        age.to_std().unwrap_or_default()
    });
    if age.is_none_or(|a| a > max_age) {
        return "HWiNFO has stopped sharing. Start it again, with its sensors window open.";
    }
    "HWiNFO is sharing, but not a CPU temperature. Do steps 5 and 6."
}

#[cfg(windows)]
fn gadget_cpu_temp(path: &str, max_age: Duration) -> Option<f32> {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};

    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(path)
        .ok()?;
    let written = key.query_info().ok()?.get_last_write_time_chrono(); // UTC
    let age = chrono::Utc::now().naive_utc() - written;
    if age.to_std().unwrap_or_default() > max_age {
        return None;
    }
    // The numbers can have gaps, so go by the names that exist.
    let entries: Vec<(String, String)> = key
        .enum_values()
        .filter_map(|v| {
            let (name, _) = v.ok()?;
            let n = name.strip_prefix("Label")?;
            Some((
                key.get_value(&name).ok()?,
                key.get_value(format!("Value{n}")).ok()?,
            ))
        })
        .collect();
    pick_cpu_temp(&entries)
}

#[cfg(not(windows))]
fn cpu_temp() -> Option<f32> {
    None
}

/// Best CPU temperature among HWiNFO's (label, value) pairs, in °C.
fn pick_cpu_temp(entries: &[(String, String)]) -> Option<f32> {
    entries
        .iter()
        .filter_map(|(label, value)| {
            let label = label.to_lowercase();
            let rank = if label.contains("tctl") {
                0 // AMD's main CPU temperature
            } else if label.contains("cpu package") {
                1 // Intel's
            } else if label.starts_with("cpu") {
                2
            } else {
                return None;
            };
            Some((rank, parse_temp(value)?))
        })
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, t)| t)
}

/// "58.3 °C" or "136,9 °F" to °C. Other units (W, MHz, %) give `None`.
fn parse_temp(text: &str) -> Option<f32> {
    let text = text.trim();
    let end = text
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | ',' | '-')))?;
    let number: f32 = text[..end].replace(',', ".").parse().ok()?;
    let celsius = match text[end..].trim().trim_start_matches(|c: char| !c.is_ascii()) {
        "C" => number,
        "F" => (number - 32.0) / 1.8,
        _ => return None,
    };
    (1.0..150.0).contains(&celsius).then_some(celsius)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter().map(|(l, v)| (l.to_string(), v.to_string())).collect()
    }

    #[test]
    fn reads_both_units_and_rejects_others() {
        assert_eq!(parse_temp("58.3 °C"), Some(58.3));
        assert_eq!(parse_temp("58,3 °C"), Some(58.3));
        assert!((parse_temp("136.4 °F").unwrap() - 58.0).abs() < 0.01);
        for bad in ["88.1 W", "5,700.0 MHz", "12 %", "0.0 °C", "", "°C"] {
            assert_eq!(parse_temp(bad), None, "{bad}");
        }
    }

    #[test]
    fn picks_the_cpu_not_the_gpu_or_the_power() {
        let list = entries(&[
            ("GPU Temperature", "41.0 °C"),
            ("CPU Package Power", "88.1 W"),
            ("CPU Die (average)", "52.0 °C"),
            ("CPU (Tctl/Tdie)", "61.5 °C"),
        ]);
        assert_eq!(pick_cpu_temp(&list), Some(61.5));
        assert_eq!(pick_cpu_temp(&list[..3]), Some(52.0));
        assert_eq!(pick_cpu_temp(&list[..2]), None);
    }

    #[test]
    #[cfg(windows)]
    fn reads_gadget_values_and_ignores_stale_ones() {
        use winreg::{enums::HKEY_CURRENT_USER, RegKey};
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let path = r"Software\DisplayPush-unit-test";
        let (key, _) = hkcu.create_subkey(path).unwrap();
        // Numbered from 3, because HWiNFO's numbering can have gaps.
        key.set_value("Label3", &"CPU (Tctl/Tdie)").unwrap();
        key.set_value("Value3", &"61.5 °C").unwrap();
        let fresh = gadget_cpu_temp(path, Duration::from_secs(15));
        std::thread::sleep(Duration::from_millis(1200));
        let stale = gadget_cpu_temp(path, Duration::from_millis(100));
        assert!(missing_from(path, Duration::from_millis(100)).contains("stopped"));
        assert!(missing_from(path, Duration::from_secs(15)).contains("not a CPU"));
        hkcu.delete_subkey_all(path).unwrap();
        assert_eq!(fresh, Some(61.5));
        assert_eq!(stale, None);
        assert_eq!(gadget_cpu_temp(path, Duration::from_secs(15)), None);
        assert!(missing_from(path, Duration::from_secs(15)).contains("steps 3 to 6"));
    }

    #[test]
    fn reads_this_pc() {
        let sensors = Sensors::start();
        std::thread::sleep(INTERVAL * 2 + Duration::from_millis(500));
        let r = sensors.read();
        println!("{r:?}");
        assert!((0.0..=100.0).contains(&r.cpu.unwrap()));
        assert!((1.0..=100.0).contains(&r.ram.unwrap()));
    }
}

/// Graphics card readings need Windows for now.
#[cfg(not(windows))]
mod no_gpu {
    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub struct GpuReadings {
        pub usage: Option<f32>,
        pub memory: Option<f32>,
        pub temp_c: Option<f32>,
    }

    pub struct Gpu {
        pub name: String,
    }

    impl Gpu {
        pub fn open() -> Option<Self> {
            None
        }
        pub fn read(&mut self) -> GpuReadings {
            GpuReadings::default()
        }
    }
}
#[cfg(not(windows))]
use no_gpu::{Gpu, GpuReadings};
