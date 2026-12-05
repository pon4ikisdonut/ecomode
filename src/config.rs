use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CpuConfig {
    pub governor: Option<String>,
    pub max_freq_mhz: Option<u64>,
    pub max_perf_pct: Option<u8>,
    pub no_turbo: Option<bool>,
    pub power_limit_w: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GpuConfig {
    pub dpm_level: Option<String>,
    pub power_limit_w: Option<f64>,
    pub max_freq_mhz: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub cpu: CpuConfig,
    pub gpu: GpuConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            cpu: CpuConfig {
                governor: Some("schedutil".to_string()),
                max_freq_mhz: Some(2400),
                max_perf_pct: Some(65),
                no_turbo: Some(true),
                power_limit_w: Some(45.0),
            },
            gpu: GpuConfig {
                dpm_level: Some("low".to_string()),
                power_limit_w: Some(75.0),
                max_freq_mhz: None,
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SysWrite {
    pub path: String,
    pub value: String,
    #[serde(default)]
    pub optional: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NvidiaCmd {
    pub index: String,
    pub watts: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RyzenAdjCmd {
    pub watts: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ApplyPayload {
    #[serde(default)]
    pub writes: Vec<SysWrite>,
    #[serde(default)]
    pub nvidia: Vec<NvidiaCmd>,
    #[serde(default)]
    pub ryzenadj: Option<RyzenAdjCmd>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedState {
    pub active: bool,
    pub restore: ApplyPayload,
}

pub fn home_dir() -> PathBuf {
    env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

pub fn config_file() -> PathBuf {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".config"));
    base.join("ecomode").join("config.json")
}

pub fn state_file() -> PathBuf {
    let base = env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".local/state"));
    base.join("ecomode").join("state.json")
}

pub fn load_config() -> Result<Config, String> {
    let path = config_file();
    if !path.exists() {
        let def = Config::default();
        save_config(&def)?;
        return Ok(def);
    }
    let raw = fs::read_to_string(&path)
        .map_err(|e| format!("Не удалось прочитать {}: {e}", path.display()))?;
    serde_json::from_str(&raw)
        .map_err(|e| format!("Ошибка в конфиге {}: {e}", path.display()))
}

pub fn save_config(cfg: &Config) -> Result<(), String> {
    let path = config_file();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Не удалось создать {}: {e}", parent.display()))?;
    }
    let json = serde_json::to_string_pretty(cfg)
        .map_err(|e| format!("Ошибка сериализации конфига: {e}"))?;
    fs::write(&path, format!("{json}\n"))
        .map_err(|e| format!("Не удалось записать {}: {e}", path.display()))
}

pub fn load_state() -> Option<SavedState> {
    let path = state_file();
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn save_state(state: &SavedState) -> Result<(), String> {
    let path = state_file();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Не удалось создать {}: {e}", parent.display()))?;
    }
    let json = serde_json::to_string_pretty(state)
        .map_err(|e| format!("Ошибка сериализации состояния: {e}"))?;
    fs::write(&path, format!("{json}\n"))
        .map_err(|e| format!("Не удалось записать {}: {e}", path.display()))
}

pub fn clear_state() {
    let _ = fs::remove_file(state_file());
}

pub const SHORT_KEYS: &[&str] = &[
    "cpu_freq",
    "cpu_pl",
    "cpu_gov",
    "cpu_perf",
    "cpu_turbo",
    "gpu_pl",
    "gpu_dpm",
    "gpu_freq",
];

pub fn is_valid_key(key: &str) -> bool {
    SHORT_KEYS.contains(&key)
        || matches!(
            key,
            "cpu.governor"
                | "cpu.max_freq_mhz"
                | "cpu.max_perf_pct"
                | "cpu.no_turbo"
                | "cpu.power_limit_w"
                | "gpu.dpm_level"
                | "gpu.power_limit_w"
                | "gpu.max_freq_mhz"
        )
}

pub fn set_config_key(cfg: &mut Config, key: &str, raw_val: &str) -> Result<String, String> {
    let low = raw_val.to_ascii_lowercase();
    let is_null = matches!(low.as_str(), "null" | "none" | "unset")
        || (low == "off" && !matches!(key, "cpu_turbo" | "cpu.no_turbo"));

    match key {
        "cpu_freq" | "cpu.max_freq_mhz" => {
            cfg.cpu.max_freq_mhz = if is_null {
                None
            } else {
                let v: u64 = raw_val
                    .parse()
                    .map_err(|_| "cpu_freq должен быть числом в МГц (например 2200) или null")?;
                if v == 0 {
                    return Err("cpu_freq должен быть > 0 (или null чтобы не менять)".to_string());
                }
                Some(v)
            };
            Ok(cfg
                .cpu
                .max_freq_mhz
                .map(|v| format!("{v} MHz"))
                .unwrap_or_else(|| "null".to_string()))
        }
        "cpu_pl" | "cpu.power_limit_w" => {
            cfg.cpu.power_limit_w = if is_null {
                None
            } else {
                let v: f64 = raw_val
                    .parse()
                    .map_err(|_| "cpu_pl должен быть числом в Ваттах (например 45) или null")?;
                if v <= 0.0 {
                    return Err("cpu_pl должен быть > 0 (или null)".to_string());
                }
                Some(v)
            };
            Ok(cfg
                .cpu
                .power_limit_w
                .map(|v| format!("{v} W"))
                .unwrap_or_else(|| "null".to_string()))
        }
        "cpu_gov" | "cpu.governor" => {
            cfg.cpu.governor = if is_null {
                None
            } else {
                Some(raw_val.to_string())
            };
            Ok(cfg
                .cpu
                .governor
                .clone()
                .unwrap_or_else(|| "null".to_string()))
        }
        "cpu_perf" | "cpu.max_perf_pct" => {
            cfg.cpu.max_perf_pct = if is_null {
                None
            } else {
                let v: u8 = raw_val
                    .parse()
                    .map_err(|_| "cpu_perf должен быть числом от 1 до 100 или null")?;
                if v == 0 || v > 100 {
                    return Err("cpu_perf должен быть от 1 до 100".to_string());
                }
                Some(v)
            };
            Ok(cfg
                .cpu
                .max_perf_pct
                .map(|v| format!("{v}%"))
                .unwrap_or_else(|| "null".to_string()))
        }
        "cpu_turbo" => {
            cfg.cpu.no_turbo = if is_null {
                None
            } else {
                match low.as_str() {
                    "off" | "0" | "false" | "no" => Some(true),
                    "on" | "1" | "true" | "yes" => Some(false),
                    _ => return Err("Для cpu_turbo укажи: on или off".to_string()),
                }
            };
            Ok(match cfg.cpu.no_turbo {
                Some(true) => "off".to_string(),
                Some(false) => "on".to_string(),
                None => "null".to_string(),
            })
        }
        "cpu.no_turbo" => {
            cfg.cpu.no_turbo = if is_null {
                None
            } else {
                match low.as_str() {
                    "true" | "1" | "yes" | "on" => Some(true),
                    "false" | "0" | "no" | "off" => Some(false),
                    _ => return Err("Для cpu.no_turbo укажи: true или false".to_string()),
                }
            };
            Ok(cfg
                .cpu
                .no_turbo
                .map(|v| v.to_string())
                .unwrap_or_else(|| "null".to_string()))
        }
        "gpu_pl" | "gpu.power_limit_w" => {
            cfg.gpu.power_limit_w = if is_null {
                None
            } else {
                let v: f64 = raw_val
                    .parse()
                    .map_err(|_| "gpu_pl должен быть числом в Ваттах (например 65) или null")?;
                if v <= 0.0 {
                    return Err("gpu_pl должен быть > 0 (или null)".to_string());
                }
                Some(v)
            };
            Ok(cfg
                .gpu
                .power_limit_w
                .map(|v| format!("{v} W"))
                .unwrap_or_else(|| "null".to_string()))
        }
        "gpu_dpm" | "gpu.dpm_level" => {
            cfg.gpu.dpm_level = if is_null {
                None
            } else {
                Some(raw_val.to_string())
            };
            Ok(cfg
                .gpu
                .dpm_level
                .clone()
                .unwrap_or_else(|| "null".to_string()))
        }
        "gpu_freq" | "gpu.max_freq_mhz" => {
            cfg.gpu.max_freq_mhz = if is_null {
                None
            } else {
                let v: u64 = raw_val
                    .parse()
                    .map_err(|_| "gpu_freq должен быть числом в МГц или null")?;
                if v == 0 {
                    return Err("gpu_freq должен быть > 0 (или null)".to_string());
                }
                Some(v)
            };
            Ok(cfg
                .gpu
                .max_freq_mhz
                .map(|v| format!("{v} MHz"))
                .unwrap_or_else(|| "null".to_string()))
        }
        _ => Err(format!(
            "Неизвестный параметр '{key}'. Доступные: {}",
            SHORT_KEYS.join(", ")
        )),
    }
}
