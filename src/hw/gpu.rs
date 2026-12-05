use crate::config::{ApplyPayload, Config, NvidiaCmd, SysWrite};
use crate::hw::cpu::{command_exists, read_sys};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

#[derive(Debug, Clone)]
pub struct AmdGpu {
    pub card: String,
    pub dpm_file: Option<PathBuf>,
    pub dpm_level: Option<String>,
    pub power_cap_file: Option<PathBuf>,
    pub power_cap_w: Option<f64>,
    pub power_cap_default_w: Option<f64>,
    pub power_cap_min_w: Option<f64>,
    pub power_cap_max_w: Option<f64>,
    pub power_input_w: Option<f64>,
    pub temp_c: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct NvidiaGpu {
    pub index: String,
    pub name: String,
    pub power_input_w: Option<f64>,
    pub power_cap_w: Option<f64>,
    pub power_cap_default_w: Option<f64>,
    pub power_cap_min_w: Option<f64>,
    pub power_cap_max_w: Option<f64>,
    pub temp_c: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct IntelGpu {
    pub card: String,
    pub max_freq_file: PathBuf,
    pub cur_max_mhz: Option<u64>,
    pub min_mhz: Option<u64>,
    pub max_mhz: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct DevfreqGpu {
    pub name: String,
    pub dir: PathBuf,
    pub cur_max_mhz: Option<u64>,
    pub min_mhz: Option<u64>,
    pub max_mhz: Option<u64>,
    pub governor: Option<String>,
    pub available_governors: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct GpuInventory {
    pub amd: Vec<AmdGpu>,
    pub nvidia: Vec<NvidiaGpu>,
    pub intel: Vec<IntelGpu>,
    pub devfreq: Vec<DevfreqGpu>,
}

impl GpuInventory {
    pub fn is_empty(&self) -> bool {
        self.amd.is_empty()
            && self.nvidia.is_empty()
            && self.intel.is_empty()
            && self.devfreq.is_empty()
    }
}

fn uw_to_w(raw: Option<String>) -> Option<f64> {
    raw.and_then(|s| s.parse::<u64>().ok())
        .map(|uw| (uw as f64 / 1_000_000.0 * 10.0).round() / 10.0)
}

pub fn discover_gpus() -> GpuInventory {
    let mut inv = GpuInventory::default();

    // 1. DRM cards (AMD + Intel)
    if let Ok(entries) = fs::read_dir("/sys/class/drm") {
        let mut cards: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|x| x.path()))
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.starts_with("card") && !n.contains('-'))
                    .unwrap_or(false)
            })
            .collect();
        cards.sort();

        for card_path in cards {
            let card_name = card_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("card")
                .to_string();
            let dev = card_path.join("device");

            // Check AMD
            let dpm_file = dev.join("power_dpm_force_performance_level");
            let mut hwmon_amd: Option<PathBuf> = None;
            if let Ok(hwmons) = fs::read_dir(dev.join("hwmon")) {
                for h in hwmons.filter_map(|e| e.ok().map(|x| x.path())) {
                    if read_sys(h.join("name")).as_deref() == Some("amdgpu") {
                        hwmon_amd = Some(h);
                        break;
                    }
                }
            }

            if dpm_file.exists() || hwmon_amd.is_some() {
                let cap_file = hwmon_amd
                    .as_ref()
                    .map(|h| h.join("power1_cap"))
                    .filter(|p| p.exists());
                inv.amd.push(AmdGpu {
                    card: card_name.clone(),
                    dpm_level: dpm_file.exists().then(|| read_sys(&dpm_file)).flatten(),
                    dpm_file: dpm_file.exists().then_some(dpm_file),
                    power_cap_w: hwmon_amd
                        .as_ref()
                        .and_then(|h| uw_to_w(read_sys(h.join("power1_cap")))),
                    power_cap_default_w: hwmon_amd
                        .as_ref()
                        .and_then(|h| uw_to_w(read_sys(h.join("power1_cap_default")))),
                    power_cap_min_w: hwmon_amd
                        .as_ref()
                        .and_then(|h| uw_to_w(read_sys(h.join("power1_cap_min")))),
                    power_cap_max_w: hwmon_amd
                        .as_ref()
                        .and_then(|h| uw_to_w(read_sys(h.join("power1_cap_max")))),
                    power_input_w: hwmon_amd
                        .as_ref()
                        .and_then(|h| uw_to_w(read_sys(h.join("power1_input")))),
                    temp_c: hwmon_amd
                        .as_ref()
                        .and_then(|h| read_sys(h.join("temp1_input")))
                        .and_then(|s| s.parse::<u64>().ok())
                        .map(|mc| (mc as f64 / 1000.0 * 10.0).round() / 10.0),
                    power_cap_file: cap_file,
                });
            }

            // Check Intel i915/xe GPU frequency sysfs
            let gt_max = card_path.join("gt_max_freq_mhz");
            if gt_max.exists() {
                inv.intel.push(IntelGpu {
                    card: card_name,
                    cur_max_mhz: read_sys(&gt_max).and_then(|s| s.parse().ok()),
                    min_mhz: read_sys(card_path.join("gt_RPn_freq_mhz"))
                        .or_else(|| read_sys(card_path.join("gt_min_freq_mhz")))
                        .and_then(|s| s.parse().ok()),
                    max_mhz: read_sys(card_path.join("gt_RP0_freq_mhz"))
                        .and_then(|s| s.parse().ok()),
                    max_freq_file: gt_max,
                });
            }
        }
    }

    // 2. NVIDIA (nvidia-smi)
    if command_exists("nvidia-smi") {
        if let Ok(out) = Command::new("nvidia-smi")
            .args([
                "--query-gpu=index,name,power.draw,power.limit,power.default_limit,power.min_limit,power.max_limit,temperature.gpu",
                "--format=csv,noheader,nounits",
            ])
            .output()
        {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                for line in text.lines() {
                    let parts: Vec<&str> = line.split(',').map(str::trim).collect();
                    if parts.len() >= 8 {
                        inv.nvidia.push(NvidiaGpu {
                            index: parts[0].to_string(),
                            name: parts[1].to_string(),
                            power_input_w: parts[2].parse().ok(),
                            power_cap_w: parts[3].parse().ok(),
                            power_cap_default_w: parts[4].parse().ok(),
                            power_cap_min_w: parts[5].parse().ok(),
                            power_cap_max_w: parts[6].parse().ok(),
                            temp_c: parts[7].parse().ok(),
                        });
                    }
                }
            }
        }
    }

    // 3. ARM / SoC devfreq GPUs (Mali, Panfrost, Adreno, Lima, VideoCore, etc.)
    if let Ok(entries) = fs::read_dir("/sys/class/devfreq") {
        let mut devs: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|x| x.path())).collect();
        devs.sort();
        for dir in devs {
            let name = dir
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            let low = name.to_ascii_lowercase();
            let is_gpu = [
                "gpu", "mali", "panfrost", "adreno", "kgsl", "v3d", "lima", "etnaviv", "powervr",
                "tegra",
            ]
            .iter()
            .any(|kw| low.contains(kw));
            if !is_gpu {
                continue;
            }
            let freqs: Vec<u64> = read_sys(dir.join("available_frequencies"))
                .map(|s| {
                    s.split_whitespace()
                        .filter_map(|f| f.parse::<u64>().ok())
                        .collect()
                })
                .unwrap_or_default();
            let min_mhz = freqs.iter().min().map(|hz| hz / 1_000_000);
            let max_mhz = freqs.iter().max().map(|hz| hz / 1_000_000);
            let cur_max_mhz = read_sys(dir.join("max_freq"))
                .and_then(|s| s.parse::<u64>().ok())
                .map(|hz| hz / 1_000_000);
            let available_governors = read_sys(dir.join("available_governors"))
                .map(|s| s.split_whitespace().map(str::to_string).collect())
                .unwrap_or_default();

            inv.devfreq.push(DevfreqGpu {
                name,
                governor: read_sys(dir.join("governor")),
                available_governors,
                min_mhz,
                max_mhz,
                cur_max_mhz,
                dir,
            });
        }
    }

    inv
}

pub fn capture_gpu_snapshot(inv: &GpuInventory, payload: &mut ApplyPayload) {
    for gpu in &inv.amd {
        if let (Some(f), Some(val)) = (&gpu.dpm_file, &gpu.dpm_level) {
            payload.writes.push(SysWrite {
                path: f.to_string_lossy().into_owned(),
                value: val.clone(),
                optional: false,
            });
        }
        if let Some(f) = &gpu.power_cap_file {
            if let Some(raw) = read_sys(f) {
                payload.writes.push(SysWrite {
                    path: f.to_string_lossy().into_owned(),
                    value: raw,
                    optional: false,
                });
            }
        }
    }

    for ngpu in &inv.nvidia {
        if let Some(w) = ngpu.power_cap_w {
            payload.nvidia.push(NvidiaCmd {
                index: ngpu.index.clone(),
                watts: w,
            });
        }
    }

    for igpu in &inv.intel {
        if let Some(raw) = read_sys(&igpu.max_freq_file) {
            payload.writes.push(SysWrite {
                path: igpu.max_freq_file.to_string_lossy().into_owned(),
                value: raw,
                optional: false,
            });
        }
    }

    for dgpu in &inv.devfreq {
        for fname in ["governor", "max_freq"] {
            let p = dgpu.dir.join(fname);
            if let Some(raw) = read_sys(&p) {
                payload.writes.push(SysWrite {
                    path: p.to_string_lossy().into_owned(),
                    value: raw,
                    optional: true,
                });
            }
        }
    }
}

pub fn build_gpu_eco_payload(cfg: &Config, inv: &GpuInventory, payload: &mut ApplyPayload) {
    for gpu in &inv.amd {
        if let (Some(dpm), Some(f)) = (&cfg.gpu.dpm_level, &gpu.dpm_file) {
            payload.writes.push(SysWrite {
                path: f.to_string_lossy().into_owned(),
                value: dpm.clone(),
                optional: false,
            });
        }
        if let (Some(watts), Some(f)) = (cfg.gpu.power_limit_w, &gpu.power_cap_file) {
            let mut uw = (watts * 1_000_000.0).round() as u64;
            if let Some(max_w) = gpu.power_cap_max_w {
                uw = uw.min((max_w * 1_000_000.0).round() as u64);
            }
            if let Some(min_w) = gpu.power_cap_min_w {
                if min_w > 0.0 {
                    uw = uw.max((min_w * 1_000_000.0).round() as u64);
                }
            }
            payload.writes.push(SysWrite {
                path: f.to_string_lossy().into_owned(),
                value: uw.to_string(),
                optional: false,
            });
        }
    }

    if let Some(watts) = cfg.gpu.power_limit_w {
        for ngpu in &inv.nvidia {
            let mut clamped = watts;
            if let Some(min_w) = ngpu.power_cap_min_w {
                clamped = clamped.max(min_w);
            }
            if let Some(max_w) = ngpu.power_cap_max_w {
                clamped = clamped.min(max_w);
            }
            payload.nvidia.push(NvidiaCmd {
                index: ngpu.index.clone(),
                watts: clamped,
            });
        }
    }

    if let Some(freq_mhz) = cfg.gpu.max_freq_mhz {
        for igpu in &inv.intel {
            let min_m = igpu.min_mhz.unwrap_or(100);
            let max_m = igpu.max_mhz.unwrap_or(3000);
            let clamped = freq_mhz.clamp(min_m, max_m);
            payload.writes.push(SysWrite {
                path: igpu.max_freq_file.to_string_lossy().into_owned(),
                value: clamped.to_string(),
                optional: false,
            });
        }

        for dgpu in &inv.devfreq {
            let min_m = dgpu.min_mhz.unwrap_or(50);
            let max_m = dgpu.max_mhz.unwrap_or(2000);
            let clamped = freq_mhz.clamp(min_m, max_m);
            payload.writes.push(SysWrite {
                path: dgpu.dir.join("max_freq").to_string_lossy().into_owned(),
                value: (clamped * 1_000_000).to_string(),
                optional: true,
            });
        }
    }

    for dgpu in &inv.devfreq {
        if dgpu.available_governors.iter().any(|g| g == "powersave") {
            payload.writes.push(SysWrite {
                path: dgpu.dir.join("governor").to_string_lossy().into_owned(),
                value: "powersave".to_string(),
                optional: true,
            });
        }
    }
}

pub fn build_gpu_default_restore(inv: &GpuInventory, payload: &mut ApplyPayload) {
    for gpu in &inv.amd {
        if let Some(f) = &gpu.dpm_file {
            payload.writes.push(SysWrite {
                path: f.to_string_lossy().into_owned(),
                value: "auto".to_string(),
                optional: false,
            });
        }
        if let (Some(f), Some(def_w)) = (&gpu.power_cap_file, gpu.power_cap_default_w) {
            payload.writes.push(SysWrite {
                path: f.to_string_lossy().into_owned(),
                value: ((def_w * 1_000_000.0).round() as u64).to_string(),
                optional: false,
            });
        }
    }

    for ngpu in &inv.nvidia {
        if let Some(def_w) = ngpu.power_cap_default_w {
            payload.nvidia.push(NvidiaCmd {
                index: ngpu.index.clone(),
                watts: def_w,
            });
        }
    }

    for igpu in &inv.intel {
        if let Some(max_m) = igpu.max_mhz {
            payload.writes.push(SysWrite {
                path: igpu.max_freq_file.to_string_lossy().into_owned(),
                value: max_m.to_string(),
                optional: false,
            });
        }
    }

    for dgpu in &inv.devfreq {
        if let Some(max_m) = dgpu.max_mhz {
            payload.writes.push(SysWrite {
                path: dgpu.dir.join("max_freq").to_string_lossy().into_owned(),
                value: (max_m * 1_000_000).to_string(),
                optional: true,
            });
        }
        if dgpu
            .available_governors
            .iter()
            .any(|g| g == "simple_ondemand")
        {
            payload.writes.push(SysWrite {
                path: dgpu.dir.join("governor").to_string_lossy().into_owned(),
                value: "simple_ondemand".to_string(),
                optional: true,
            });
        }
    }
}
