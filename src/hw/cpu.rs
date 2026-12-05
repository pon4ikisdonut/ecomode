use crate::config::{ApplyPayload, Config, RyzenAdjCmd, SysWrite};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

pub fn read_sys(path: impl AsRef<Path>) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

pub fn command_exists(name: &str) -> bool {
    Command::new("which")
        .arg(name)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[derive(Debug, Clone)]
pub struct PolicyInfo {
    pub path: PathBuf,
    pub name: String,
    pub min_mhz: u64,
    pub max_mhz: u64,
    pub cur_max_mhz: u64,
    pub cur_avg_mhz: Option<u64>,
    pub cur_governor: Option<String>,
    pub governors: Vec<String>,
    pub epp: Option<String>,
    pub epp_available: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum CpuPower {
    Watts(f64),
    NeedsRoot,
    Unavailable,
}

#[derive(Debug, Clone)]
pub struct CpuInfo {
    pub arch: String,
    pub cores: usize,
    pub driver: Option<String>,
    pub policies: Vec<PolicyInfo>,
    pub has_intel_pstate: bool,
    pub max_perf_pct: Option<String>,
    pub no_turbo: Option<String>,
    pub has_cpufreq_boost: bool,
    pub boost_enabled: Option<bool>,
    pub rapl_dir: Option<PathBuf>,
    pub rapl_enabled: bool,
    pub rapl_limit_w: Option<f64>,
    pub has_ryzenadj: bool,
    pub temp_c: Option<f64>,
    pub power: CpuPower,
}

fn find_cpufreq_dirs() -> Vec<PathBuf> {
    let mut policies: Vec<PathBuf> = fs::read_dir("/sys/devices/system/cpu/cpufreq")
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with("policy"))
                .unwrap_or(false)
                && p.is_dir()
        })
        .collect();
    policies.sort();
    if !policies.is_empty() {
        return policies;
    }

    let mut cpus: Vec<PathBuf> = fs::read_dir("/sys/devices/system/cpu")
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok().map(|x| x.path().join("cpufreq")))
        .filter(|p| p.is_dir())
        .collect();
    cpus.sort();
    cpus
}

fn count_online_cores() -> usize {
    fs::read_dir("/sys/devices/system/cpu")
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_name()
                .to_str()
                .map(|n| n.starts_with("cpu") && n[3..].chars().all(|c| c.is_ascii_digit()))
                .unwrap_or(false)
        })
        .count()
}

pub fn get_cpu_info() -> CpuInfo {
    let dirs = find_cpufreq_dirs();
    let mut policies = Vec::new();
    let mut driver = None;

    for dir in dirs {
        if driver.is_none() {
            driver = read_sys(dir.join("scaling_driver"));
        }
        let min_khz = read_sys(dir.join("cpuinfo_min_freq"))
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let max_khz = read_sys(dir.join("cpuinfo_max_freq"))
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let cur_max_khz = read_sys(dir.join("scaling_max_freq"))
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(max_khz);
        let cur_khz = read_sys(dir.join("scaling_cur_freq"))
            .and_then(|s| s.parse::<u64>().ok());
        let governors = read_sys(dir.join("scaling_available_governors"))
            .map(|s| s.split_whitespace().map(str::to_string).collect())
            .unwrap_or_default();
        let epp_available = read_sys(dir.join("energy_performance_available_preferences"))
            .map(|s| s.split_whitespace().map(str::to_string).collect())
            .unwrap_or_default();
        let name = dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("cpu")
            .to_string();

        policies.push(PolicyInfo {
            cur_governor: read_sys(dir.join("scaling_governor")),
            epp: read_sys(dir.join("energy_performance_preference")),
            epp_available,
            min_mhz: min_khz / 1000,
            max_mhz: max_khz / 1000,
            cur_max_mhz: cur_max_khz / 1000,
            cur_avg_mhz: cur_khz.map(|k| k / 1000),
            governors,
            name,
            path: dir,
        });
    }

    let pstate_dir = Path::new("/sys/devices/system/cpu/intel_pstate");
    let has_intel_pstate = pstate_dir.is_dir();
    let boost_path = Path::new("/sys/devices/system/cpu/cpufreq/boost");
    let has_cpufreq_boost = boost_path.exists();
    let boost_enabled = read_sys(boost_path).map(|v| v == "1");

    let rapl_dir = PathBuf::from("/sys/class/powercap/intel-rapl:0");
    let has_rapl = rapl_dir.join("constraint_0_power_limit_uw").exists();
    let rapl_enabled = has_rapl && read_sys(rapl_dir.join("enabled")).as_deref() == Some("1");
    let rapl_limit_w = if has_rapl {
        read_sys(rapl_dir.join("constraint_0_power_limit_uw"))
            .and_then(|s| s.parse::<u64>().ok())
            .map(|uw| (uw as f64 / 1_000_000.0 * 10.0).round() / 10.0)
    } else {
        None
    };

    let temp_c = find_cpu_temp_c();
    let power = find_cpu_power(has_rapl.then_some(&rapl_dir));

    CpuInfo {
        arch: std::env::consts::ARCH.to_string(),
        cores: count_online_cores(),
        driver,
        policies,
        has_intel_pstate,
        max_perf_pct: has_intel_pstate
            .then(|| read_sys(pstate_dir.join("max_perf_pct")))
            .flatten(),
        no_turbo: has_intel_pstate
            .then(|| read_sys(pstate_dir.join("no_turbo")))
            .flatten(),
        has_cpufreq_boost,
        boost_enabled,
        rapl_dir: has_rapl.then_some(rapl_dir),
        rapl_enabled,
        rapl_limit_w,
        has_ryzenadj: command_exists("ryzenadj"),
        temp_c,
        power,
    }
}

fn find_cpu_temp_c() -> Option<f64> {
    let preferred = [
        "coretemp",
        "k10temp",
        "zenpower",
        "cpu_thermal",
        "soc_thermal",
        "bcm2835_thermal",
        "acpitz",
    ];
    let mut best_rank = usize::MAX;
    let mut best_temp: Option<f64> = None;

    if let Ok(entries) = fs::read_dir("/sys/class/hwmon") {
        for entry in entries.filter_map(|e| e.ok()) {
            let dir = entry.path();
            let Some(name) = read_sys(dir.join("name")) else {
                continue;
            };
            if let Some(rank) = preferred.iter().position(|&p| p == name) {
                if rank < best_rank {
                    if let Some(mc) = read_sys(dir.join("temp1_input"))
                        .and_then(|s| s.parse::<i64>().ok())
                    {
                        best_rank = rank;
                        best_temp = Some((mc as f64 / 1000.0 * 10.0).round() / 10.0);
                    }
                }
            }
        }
    }
    if best_temp.is_some() {
        return best_temp;
    }

    // Fallback for ARM SBCs exposing only thermal_zone0
    read_sys("/sys/class/thermal/thermal_zone0/temp")
        .and_then(|s| s.parse::<i64>().ok())
        .map(|mc| (mc as f64 / 1000.0 * 10.0).round() / 10.0)
}

fn find_cpu_power(rapl_dir: Option<&PathBuf>) -> CpuPower {
    // 1. Check world-readable hwmon power sensors (AMD amd_energy / zenergy / zenpower)
    if let Ok(entries) = fs::read_dir("/sys/class/hwmon") {
        for entry in entries.filter_map(|e| e.ok()) {
            let dir = entry.path();
            let Some(name) = read_sys(dir.join("name")) else {
                continue;
            };
            if matches!(name.as_str(), "amd_energy" | "zenergy" | "zenpower" | "coretemp") {
                if let Some(uw) = read_sys(dir.join("power1_input"))
                    .and_then(|s| s.parse::<u64>().ok())
                {
                    return CpuPower::Watts((uw as f64 / 1_000_000.0 * 10.0).round() / 10.0);
                }
            }
        }
    }

    // 2. Fallback to intel-rapl energy_uj (requires root on kernels >= 5.10 due to PLATYPUS)
    if let Some(rapl) = rapl_dir {
        let energy_path = rapl.join("energy_uj");
        if energy_path.exists() {
            match fs::read_to_string(&energy_path) {
                Ok(s1) => {
                    if let Ok(e1) = s1.trim().parse::<u64>() {
                        let t1 = Instant::now();
                        thread::sleep(Duration::from_millis(150));
                        if let Ok(s2) = fs::read_to_string(&energy_path) {
                            let elapsed = t1.elapsed().as_secs_f64();
                            if let Ok(e2) = s2.trim().parse::<u64>() {
                                let delta = if e2 >= e1 {
                                    e2 - e1
                                } else {
                                    let max_e = read_sys(rapl.join("max_energy_range_uj"))
                                        .and_then(|s| s.parse::<u64>().ok())
                                        .unwrap_or(0);
                                    max_e.saturating_sub(e1) + e2
                                };
                                if elapsed > 0.0 {
                                    let w = (delta as f64) / (elapsed * 1_000_000.0);
                                    return CpuPower::Watts((w * 10.0).round() / 10.0);
                                }
                            }
                        }
                    }
                }
                Err(e) if e.kind() == ErrorKind::PermissionDenied => {
                    return CpuPower::NeedsRoot;
                }
                Err(_) => {}
            }
        }
    }

    CpuPower::Unavailable
}

pub fn capture_cpu_snapshot(info: &CpuInfo, payload: &mut ApplyPayload) {
    for pol in &info.policies {
        for fname in [
            "scaling_governor",
            "scaling_max_freq",
            "energy_performance_preference",
        ] {
            let p = pol.path.join(fname);
            if let Some(val) = read_sys(&p) {
                payload.writes.push(SysWrite {
                    path: p.to_string_lossy().into_owned(),
                    value: val,
                    optional: fname == "energy_performance_preference",
                });
            }
        }
    }

    if info.has_intel_pstate {
        for fname in ["max_perf_pct", "no_turbo"] {
            let p = Path::new("/sys/devices/system/cpu/intel_pstate").join(fname);
            if let Some(val) = read_sys(&p) {
                payload.writes.push(SysWrite {
                    path: p.to_string_lossy().into_owned(),
                    value: val,
                    optional: false,
                });
            }
        }
    } else if info.has_cpufreq_boost {
        let p = Path::new("/sys/devices/system/cpu/cpufreq/boost");
        if let Some(val) = read_sys(p) {
            payload.writes.push(SysWrite {
                path: p.to_string_lossy().into_owned(),
                value: val,
                optional: false,
            });
        }
    }

    if let Some(rapl) = &info.rapl_dir {
        if info.rapl_enabled {
            let lim = rapl.join("constraint_0_power_limit_uw");
            if let Some(val) = read_sys(&lim) {
                payload.writes.push(SysWrite {
                    path: lim.to_string_lossy().into_owned(),
                    value: val,
                    optional: true,
                });
            }
        }
    }
}

pub fn build_cpu_eco_payload(cfg: &Config, info: &CpuInfo, payload: &mut ApplyPayload) {
    for pol in &info.policies {
        if let Some(gov) = &cfg.cpu.governor {
            if pol.governors.is_empty() || pol.governors.contains(gov) {
                payload.writes.push(SysWrite {
                    path: pol.path.join("scaling_governor").to_string_lossy().into_owned(),
                    value: gov.clone(),
                    optional: false,
                });
            }
        }

        if let Some(max_mhz) = cfg.cpu.max_freq_mhz {
            if pol.max_mhz > 0 {
                // Clamp per-policy so heterogeneous ARM big.LITTLE clusters work cleanly
                let clamped = max_mhz.clamp(pol.min_mhz.max(100), pol.max_mhz);
                payload.writes.push(SysWrite {
                    path: pol.path.join("scaling_max_freq").to_string_lossy().into_owned(),
                    value: (clamped * 1000).to_string(),
                    optional: false,
                });
            }
        }

        // AMD pstate / Intel pstate EPP: prefer "power" when powersave/eco is active
        if pol.epp_available.iter().any(|e| e == "power") {
            payload.writes.push(SysWrite {
                path: pol
                    .path
                    .join("energy_performance_preference")
                    .to_string_lossy()
                    .into_owned(),
                value: "power".to_string(),
                optional: true,
            });
        }
    }

    if info.has_intel_pstate {
        if let Some(pct) = cfg.cpu.max_perf_pct {
            payload.writes.push(SysWrite {
                path: "/sys/devices/system/cpu/intel_pstate/max_perf_pct".to_string(),
                value: pct.clamp(1, 100).to_string(),
                optional: false,
            });
        }
        if let Some(no_turbo) = cfg.cpu.no_turbo {
            payload.writes.push(SysWrite {
                path: "/sys/devices/system/cpu/intel_pstate/no_turbo".to_string(),
                value: if no_turbo { "1" } else { "0" }.to_string(),
                optional: false,
            });
        }
    } else if info.has_cpufreq_boost {
        if let Some(no_turbo) = cfg.cpu.no_turbo {
            payload.writes.push(SysWrite {
                path: "/sys/devices/system/cpu/cpufreq/boost".to_string(),
                value: if no_turbo { "0" } else { "1" }.to_string(),
                optional: false,
            });
        }
    }

    if let Some(watts) = cfg.cpu.power_limit_w {
        if let Some(rapl) = &info.rapl_dir {
            let uw = (watts * 1_000_000.0).round() as u64;
            payload.writes.push(SysWrite {
                path: rapl.join("enabled").to_string_lossy().into_owned(),
                value: "1".to_string(),
                optional: true,
            });
            payload.writes.push(SysWrite {
                path: rapl
                    .join("constraint_0_power_limit_uw")
                    .to_string_lossy()
                    .into_owned(),
                value: uw.to_string(),
                optional: true,
            });
        } else if info.has_ryzenadj {
            payload.ryzenadj = Some(RyzenAdjCmd { watts });
        }
    }
}

pub fn build_cpu_default_restore(info: &CpuInfo, payload: &mut ApplyPayload) {
    for pol in &info.policies {
        let default_gov = ["schedutil", "ondemand", "performance"]
            .into_iter()
            .find(|g| pol.governors.iter().any(|av| av == g));
        if let Some(gov) = default_gov {
            payload.writes.push(SysWrite {
                path: pol.path.join("scaling_governor").to_string_lossy().into_owned(),
                value: gov.to_string(),
                optional: false,
            });
        }
        if pol.max_mhz > 0 {
            payload.writes.push(SysWrite {
                path: pol.path.join("scaling_max_freq").to_string_lossy().into_owned(),
                value: (pol.max_mhz * 1000).to_string(),
                optional: false,
            });
        }
        if pol.epp_available.iter().any(|e| e == "balance_performance") {
            payload.writes.push(SysWrite {
                path: pol
                    .path
                    .join("energy_performance_preference")
                    .to_string_lossy()
                    .into_owned(),
                value: "balance_performance".to_string(),
                optional: true,
            });
        }
    }

    if info.has_intel_pstate {
        payload.writes.push(SysWrite {
            path: "/sys/devices/system/cpu/intel_pstate/max_perf_pct".to_string(),
            value: "100".to_string(),
            optional: false,
        });
        payload.writes.push(SysWrite {
            path: "/sys/devices/system/cpu/intel_pstate/no_turbo".to_string(),
            value: "0".to_string(),
            optional: false,
        });
    } else if info.has_cpufreq_boost {
        payload.writes.push(SysWrite {
            path: "/sys/devices/system/cpu/cpufreq/boost".to_string(),
            value: "1".to_string(),
            optional: false,
        });
    }
}
