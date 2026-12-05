mod config;
mod hw;

use config::{
    clear_state, config_file, is_valid_key, load_config, load_state, save_config, save_state,
    set_config_key, ApplyPayload, Config, SavedState, SHORT_KEYS,
};
use hw::cpu::{
    build_cpu_default_restore, build_cpu_eco_payload, capture_cpu_snapshot, get_cpu_info, CpuInfo,
    CpuPower,
};
use hw::gpu::{
    build_gpu_default_restore, build_gpu_eco_payload, capture_gpu_snapshot, discover_gpus,
    GpuInventory,
};
use hw::init_sys::detect_init_system;

use std::env;
use std::fs;
use std::io::{self, IsTerminal, Read, Write};
use std::process::{Command, ExitCode, Stdio};

fn use_color() -> bool {
    io::stdout().is_terminal() && env::var_os("NO_COLOR").is_none()
}

fn c(text: &str, code: &str) -> String {
    if use_color() {
        format!("\x1b[{code}m{text}\x1b[0m")
    } else {
        text.to_string()
    }
}

fn green(t: &str) -> String {
    c(t, "32")
}
fn yellow(t: &str) -> String {
    c(t, "33")
}
fn red(t: &str) -> String {
    c(t, "31")
}
fn cyan(t: &str) -> String {
    c(t, "36")
}
fn bold(t: &str) -> String {
    c(t, "1")
}
fn dim(t: &str) -> String {
    c(t, "2")
}

fn is_root() -> bool {
    if let Ok(status) = fs::read_to_string("/proc/self/status") {
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("Uid:") {
                if let Some(euid) = rest.split_whitespace().nth(1) {
                    return euid == "0";
                }
            }
        }
    }
    false
}

fn apply_payload_root(payload: &ApplyPayload) -> bool {
    let mut errors = 0usize;
    let mut rapl_warned = false;

    for item in &payload.writes {
        match fs::write(&item.path, format!("{}\n", item.value)) {
            Ok(()) => {}
            Err(e) => {
                let code = e.raw_os_error();
                // ENODATA (61), EPERM (1), EACCES (13), ENOSYS (38), EOPNOTSUPP (95) on optional sysfs
                if item.optional && matches!(code, Some(61) | Some(1) | Some(13) | Some(38) | Some(95)) {
                    if !rapl_warned && item.path.contains("intel-rapl") {
                        eprintln!(
                            "{}",
                            dim("  (i) CPU Power Limit (RAPL) заблокирован BIOS или отключён — пропущен.")
                        );
                        rapl_warned = true;
                    }
                    continue;
                }
                eprintln!(
                    "{}",
                    yellow(&format!(
                        "Не удалось записать {} -> {}: {e}",
                        item.value, item.path
                    ))
                );
                errors += 1;
            }
        }
    }

    for ncmd in &payload.nvidia {
        let watts_str = format!("{}", ncmd.watts.round() as u64);
        match Command::new("nvidia-smi")
            .args(["-i", &ncmd.index, "-pl", &watts_str])
            .output()
        {
            Ok(out) if out.status.success() => {}
            Ok(out) => {
                eprintln!(
                    "{}",
                    yellow(&format!(
                        "Не удалось применить лимит NVIDIA GPU {}: {}",
                        ncmd.index,
                        String::from_utf8_lossy(&out.stderr).trim()
                    ))
                );
                errors += 1;
            }
            Err(e) => {
                eprintln!(
                    "{}",
                    yellow(&format!("Ошибка запуска nvidia-smi: {e}"))
                );
                errors += 1;
            }
        }
    }

    if let Some(ryz) = &payload.ryzenadj {
        let mw = (ryz.watts * 1000.0).round() as u64;
        let mw_str = mw.to_string();
        match Command::new("ryzenadj")
            .args([
                &format!("--stapm-limit={mw_str}"),
                &format!("--fast-limit={mw_str}"),
                &format!("--slow-limit={mw_str}"),
            ])
            .output()
        {
            Ok(out) if out.status.success() => {}
            Ok(out) => {
                eprintln!(
                    "{}",
                    yellow(&format!(
                        "ryzenadj не смог применить лимит: {}",
                        String::from_utf8_lossy(&out.stderr).trim()
                    ))
                );
                errors += 1;
            }
            Err(e) => {
                eprintln!("{}", yellow(&format!("Ошибка запуска ryzenadj: {e}")));
                errors += 1;
            }
        }
    }

    errors == 0
}

fn apply_payload_with_elevation(payload: &ApplyPayload) -> bool {
    if is_root() {
        return apply_payload_root(payload);
    }

    let exe = match env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{}", red(&format!("Не удалось определить путь к бинарнику: {e}")));
            return false;
        }
    };
    let json = match serde_json::to_string(payload) {
        Ok(j) => j,
        Err(e) => {
            eprintln!("{}", red(&format!("Ошибка сериализации: {e}")));
            return false;
        }
    };

    let mut child = match Command::new("sudo")
        .arg(exe)
        .arg("--internal-apply")
        .stdin(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{}", red(&format!("Не удалось запустить sudo: {e}")));
            return false;
        }
    };

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(json.as_bytes());
    }

    match child.wait() {
        Ok(status) => status.success(),
        Err(e) => {
            eprintln!("{}", red(&format!("Ошибка ожидания sudo: {e}")));
            false
        }
    }
}

fn print_summary_line(cfg: &Config) {
    let mut parts = Vec::new();
    if let Some(g) = &cfg.cpu.governor {
        parts.push(format!("cpu_gov={g}"));
    }
    if let Some(f) = cfg.cpu.max_freq_mhz {
        parts.push(format!("cpu_freq={f}MHz"));
    }
    if let Some(p) = cfg.cpu.max_perf_pct {
        parts.push(format!("cpu_perf={p}%"));
    }
    if let Some(nt) = cfg.cpu.no_turbo {
        parts.push(format!("cpu_turbo={}", if nt { "off" } else { "on" }));
    }
    if let Some(w) = cfg.cpu.power_limit_w {
        parts.push(format!("cpu_pl={w}W"));
    }
    if let Some(dpm) = &cfg.gpu.dpm_level {
        parts.push(format!("gpu_dpm={dpm}"));
    }
    if let Some(w) = cfg.gpu.power_limit_w {
        parts.push(format!("gpu_pl={w}W"));
    }
    if let Some(f) = cfg.gpu.max_freq_mhz {
        parts.push(format!("gpu_freq={f}MHz"));
    }
    println!("{}", dim(&format!("  {}", parts.join(" | "))));
}

fn cmd_on() -> ExitCode {
    let cfg = match load_config() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{}", red(&e));
            return ExitCode::FAILURE;
        }
    };
    let cpu_info = get_cpu_info();
    let gpu_inv = discover_gpus();

    if let Some(state) = load_state() {
        if state.active {
            println!("{}", dim("Обновляю параметры активного EcoMode..."));
        }
    } else {
        let mut restore = ApplyPayload::default();
        capture_cpu_snapshot(&cpu_info, &mut restore);
        capture_gpu_snapshot(&gpu_inv, &mut restore);
        if let Err(e) = save_state(&SavedState {
            active: true,
            restore,
        }) {
            eprintln!("{}", red(&e));
            return ExitCode::FAILURE;
        }
    }

    let mut payload = ApplyPayload::default();
    build_cpu_eco_payload(&cfg, &cpu_info, &mut payload);
    build_gpu_eco_payload(&cfg, &gpu_inv, &mut payload);

    if apply_payload_with_elevation(&payload) {
        println!("{}", green("✓ EcoMode включён."));
    } else {
        println!(
            "{}",
            yellow("! EcoMode включён частично (некоторые параметры не удалось применить).")
        );
    }
    print_summary_line(&cfg);
    ExitCode::SUCCESS
}

fn cmd_off() -> ExitCode {
    let payload = if let Some(state) = load_state() {
        state.restore
    } else {
        println!(
            "{}",
            dim("Сохранённое состояние не найдено, восстанавливаю стандартные значения...")
        );
        let cpu_info = get_cpu_info();
        let gpu_inv = discover_gpus();
        let mut p = ApplyPayload::default();
        build_cpu_default_restore(&cpu_info, &mut p);
        build_gpu_default_restore(&gpu_inv, &mut p);
        p
    };

    let ok = apply_payload_with_elevation(&payload);
    clear_state();
    if ok {
        println!(
            "{}",
            green("✓ EcoMode выключен, стандартные настройки восстановлены.")
        );
    } else {
        println!(
            "{}",
            yellow("! EcoMode выключен, но часть параметров не удалось восстановить.")
        );
    }
    ExitCode::SUCCESS
}

fn cmd_toggle() -> ExitCode {
    if let Some(state) = load_state() {
        if state.active {
            return cmd_off();
        }
    }
    cmd_on()
}

fn cmd_status() -> ExitCode {
    let active = load_state().map(|s| s.active).unwrap_or(false);
    let badge = if active {
        green("ВКЛЮЧЁН")
    } else {
        dim("выключен")
    };
    let init_sys = detect_init_system();
    let cpu: CpuInfo = get_cpu_info();
    let gpus: GpuInventory = discover_gpus();

    println!("{}: {badge}", bold("EcoMode"));
    println!(
        "{}",
        dim(&format!(
            "  Система: {} | Init: {} | Драйвер CPU: {}",
            cpu.arch,
            init_sys.as_str(),
            cpu.driver.as_deref().unwrap_or("?")
        ))
    );

    println!("\n{} ({} потоков):", bold(&cyan("CPU")), cpu.cores);
    if cpu.policies.len() == 1 {
        let p = &cpu.policies[0];
        println!(
            "  Governor (cpu_gov):   {}",
            p.cur_governor.as_deref().unwrap_or("?")
        );
        println!(
            "  Частота (cpu_freq):   ~{} MHz (лимит: {} MHz, макс. CPU: {} MHz)",
            p.cur_avg_mhz.map(|v| v.to_string()).unwrap_or_else(|| "?".into()),
            p.cur_max_mhz,
            p.max_mhz
        );
        if let Some(epp) = &p.epp {
            println!("  EPP:                  {epp}");
        }
    } else {
        for p in &cpu.policies {
            println!(
                "  [{}] gov={} | ~{} MHz (лимит: {} MHz, макс: {} MHz){}",
                p.name,
                p.cur_governor.as_deref().unwrap_or("?"),
                p.cur_avg_mhz.map(|v| v.to_string()).unwrap_or_else(|| "?".into()),
                p.cur_max_mhz,
                p.max_mhz,
                p.epp.as_deref().map(|e| format!(" | epp={e}")).unwrap_or_default()
            );
        }
    }

    if cpu.has_intel_pstate {
        let turbo_str = if cpu.no_turbo.as_deref() == Some("1") {
            red("off")
        } else {
            green("on")
        };
        println!(
            "  P-State (cpu_perf):   {}% | Turbo (cpu_turbo): {turbo_str}",
            cpu.max_perf_pct.as_deref().unwrap_or("?")
        );
    } else if cpu.has_cpufreq_boost {
        let turbo_str = if cpu.boost_enabled == Some(true) {
            green("on")
        } else {
            red("off")
        };
        println!("  Boost (cpu_turbo):    {turbo_str}");
    }

    if let Some(w) = cpu.rapl_limit_w {
        let note = if cpu.rapl_enabled {
            String::new()
        } else {
            dim(" [заблокирован/выкл в BIOS]")
        };
        println!("  Power Limit (cpu_pl): {w} W{note}");
    } else if cpu.has_ryzenadj {
        println!("  Power Limit (cpu_pl): через ryzenadj");
    }

    let power_str = match cpu.power {
        CpuPower::Watts(w) => format!("{w} W"),
        CpuPower::NeedsRoot => dim("нужен sudo (RAPL)").to_string(),
        CpuPower::Unavailable => "?".to_string(),
    };
    let temp_str = cpu
        .temp_c
        .map(|t| format!("{t}°C"))
        .unwrap_or_else(|| "?".to_string());
    println!("  Потребление / Temp:   {power_str} | {temp_str}");

    if matches!(cpu.driver.as_deref(), Some("intel_cpufreq" | "acpi-cpufreq"))
        && cpu
            .policies
            .first()
            .and_then(|p| p.cur_governor.as_deref())
            == Some("powersave")
    {
        println!(
            "{}",
            yellow("  (!) На драйвере intel_cpufreq/acpi-cpufreq governor 'powersave' фиксирует минимальную частоту (800 MHz).\n      Чтобы CPU разгонялся до лимита cpu_freq, выполни: ecomode cpu_gov schedutil")
        );
    }

    if !gpus.is_empty() {
        println!("\n{}:", bold(&cyan("GPU")));
    }
    for gpu in &gpus.amd {
        let cap = gpu
            .power_cap_w
            .map(|v| format!("{v} W"))
            .unwrap_or_else(|| "?".into());
        let pin = gpu
            .power_input_w
            .map(|v| format!("{v} W"))
            .unwrap_or_else(|| "?".into());
        let temp = gpu
            .temp_c
            .map(|v| format!("{v}°C"))
            .unwrap_or_else(|| "?".into());
        println!(
            "  [{}] AMD: dpm={} | Потребление: {pin} / Лимит (gpu_pl): {cap} | Temp: {temp}",
            gpu.card,
            gpu.dpm_level.as_deref().unwrap_or("?")
        );
    }
    for ngpu in &gpus.nvidia {
        println!(
            "  [nvidia:{}] {}: Потребление: {} W / Лимит (gpu_pl): {} W | Temp: {}°C",
            ngpu.index,
            ngpu.name,
            ngpu.power_input_w.map(|v| v.to_string()).unwrap_or_else(|| "?".into()),
            ngpu.power_cap_w.map(|v| v.to_string()).unwrap_or_else(|| "?".into()),
            ngpu.temp_c.map(|v| v.to_string()).unwrap_or_else(|| "?".into()),
        );
    }
    for igpu in &gpus.intel {
        println!(
            "  [{}] Intel iGPU: лимит (gpu_freq)={} MHz (диапазон {}..{} MHz)",
            igpu.card,
            igpu.cur_max_mhz.map(|v| v.to_string()).unwrap_or_else(|| "?".into()),
            igpu.min_mhz.map(|v| v.to_string()).unwrap_or_else(|| "?".into()),
            igpu.max_mhz.map(|v| v.to_string()).unwrap_or_else(|| "?".into()),
        );
    }
    for dgpu in &gpus.devfreq {
        println!(
            "  [devfreq:{}] ARM GPU: gov={} | лимит (gpu_freq)={} MHz ({}..{} MHz)",
            dgpu.name,
            dgpu.governor.as_deref().unwrap_or("?"),
            dgpu.cur_max_mhz.map(|v| v.to_string()).unwrap_or_else(|| "?".into()),
            dgpu.min_mhz.map(|v| v.to_string()).unwrap_or_else(|| "?".into()),
            dgpu.max_mhz.map(|v| v.to_string()).unwrap_or_else(|| "?".into()),
        );
    }

    ExitCode::SUCCESS
}

fn fmt_opt<T: std::fmt::Display>(v: Option<T>, suffix: &str) -> String {
    match v {
        Some(x) => format!("{x}{suffix}"),
        None => "null".to_string(),
    }
}

fn cmd_config_show() -> ExitCode {
    let cfg = match load_config() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{}", red(&e));
            return ExitCode::FAILURE;
        }
    };
    let cpu = get_cpu_info();
    let gpus = discover_gpus();

    println!("{}: {}\n", bold("Конфиг"), config_file().display());
    println!("  {}  (max_freq_mhz):  {}", cyan("cpu_freq"), fmt_opt(cfg.cpu.max_freq_mhz, " MHz"));
    println!("  {}    (power_limit_w): {}", cyan("cpu_pl"), fmt_opt(cfg.cpu.power_limit_w, " W"));
    println!("  {}   (governor):      {}", cyan("cpu_gov"), fmt_opt(cfg.cpu.governor, ""));
    println!("  {}  (max_perf_pct):  {}", cyan("cpu_perf"), fmt_opt(cfg.cpu.max_perf_pct, "%"));
    let turbo = match cfg.cpu.no_turbo {
        Some(true) => "off",
        Some(false) => "on",
        None => "null",
    };
    println!("  {} (turbo):         {turbo}", cyan("cpu_turbo"));
    println!("  {}    (power_limit_w): {}", cyan("gpu_pl"), fmt_opt(cfg.gpu.power_limit_w, " W"));
    println!("  {}   (dpm_level):     {}", cyan("gpu_dpm"), fmt_opt(cfg.gpu.dpm_level, ""));
    println!("  {}  (max_freq_mhz):  {}", cyan("gpu_freq"), fmt_opt(cfg.gpu.max_freq_mhz, " MHz"));

    println!("\n{}:", bold("Пределы железа"));
    if let Some(p) = cpu.policies.first() {
        let min_m = cpu.policies.iter().map(|x| x.min_mhz).min().unwrap_or(p.min_mhz);
        let max_m = cpu.policies.iter().map(|x| x.max_mhz).max().unwrap_or(p.max_mhz);
        println!("  cpu_freq:  {min_m} .. {max_m} MHz");
        if !p.governors.is_empty() {
            println!("  cpu_gov:   {}", p.governors.join(", "));
        }
    }
    if cpu.has_intel_pstate {
        println!("  cpu_perf:  1 .. 100 %");
    }
    if cpu.has_intel_pstate || cpu.has_cpufreq_boost {
        println!("  cpu_turbo: on / off");
    }
    if cpu.rapl_dir.is_some() {
        let note = if cpu.rapl_enabled {
            ""
        } else {
            " (отключён/заблокирован BIOS)"
        };
        println!("  cpu_pl:    Ватты{}", dim(note));
    } else if cpu.has_ryzenadj {
        println!("  cpu_pl:    Ватты (ryzenadj)");
    }

    for gpu in &gpus.amd {
        println!("  gpu_dpm:   auto / low / high ({})", gpu.card);
        if let (Some(min_w), Some(max_w), Some(def_w)) =
            (gpu.power_cap_min_w, gpu.power_cap_max_w, gpu.power_cap_default_w)
        {
            println!("  gpu_pl:    {min_w} .. {max_w} W (по умолч. {def_w} W)");
        }
    }
    for ngpu in &gpus.nvidia {
        if let (Some(min_w), Some(max_w), Some(def_w)) =
            (ngpu.power_cap_min_w, ngpu.power_cap_max_w, ngpu.power_cap_default_w)
        {
            println!("  gpu_pl:    {min_w} .. {max_w} W (по умолч. {def_w} W, {})", ngpu.name);
        }
    }
    for igpu in &gpus.intel {
        if let (Some(min_m), Some(max_m)) = (igpu.min_mhz, igpu.max_mhz) {
            println!("  gpu_freq:  {min_m} .. {max_m} MHz ({})", igpu.card);
        }
    }
    for dgpu in &gpus.devfreq {
        if let (Some(min_m), Some(max_m)) = (dgpu.min_mhz, dgpu.max_mhz) {
            println!("  gpu_freq:  {min_m} .. {max_m} MHz ({})", dgpu.name);
        }
    }
    ExitCode::SUCCESS
}

fn set_param(key: &str, val: &str) -> ExitCode {
    let mut cfg = match load_config() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{}", red(&e));
            return ExitCode::FAILURE;
        }
    };
    let disp = match set_config_key(&mut cfg, key, val) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{}", red(&format!("Ошибка: {e}")));
            return ExitCode::FAILURE;
        }
    };
    if let Err(e) = save_config(&cfg) {
        eprintln!("{}", red(&e));
        return ExitCode::FAILURE;
    }
    println!("{}", green(&format!("✓ {key} = {disp}")));

    if let Some(state) = load_state() {
        if state.active {
            let cpu_info = get_cpu_info();
            let gpu_inv = discover_gpus();
            let mut payload = ApplyPayload::default();
            build_cpu_eco_payload(&cfg, &cpu_info, &mut payload);
            build_gpu_eco_payload(&cfg, &gpu_inv, &mut payload);
            if apply_payload_with_elevation(&payload) {
                println!("{}", green("✓ Применено к активному EcoMode."));
            }
        }
    }
    ExitCode::SUCCESS
}

fn cmd_config(args: &[String]) -> ExitCode {
    if args.is_empty() || args[0] == "show" {
        return cmd_config_show();
    }
    match args[0].as_str() {
        "reset" => {
            if let Err(e) = save_config(&Config::default()) {
                eprintln!("{}", red(&e));
                return ExitCode::FAILURE;
            }
            println!(
                "{}",
                green(&format!(
                    "✓ Конфиг сброшен к значениям по умолчанию ({}).",
                    config_file().display()
                ))
            );
            ExitCode::SUCCESS
        }
        "edit" => {
            let _ = load_config();
            let editor = env::var("EDITOR")
                .ok()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "nano".to_string());
            let _ = Command::new(editor).arg(config_file()).status();
            ExitCode::SUCCESS
        }
        "set" => {
            if args.len() != 3 {
                eprintln!("{}", red("Использование: ecomode config set <параметр> <значение>"));
                return ExitCode::FAILURE;
            }
            set_param(&args[1], &args[2])
        }
        _ if args.len() == 2 => set_param(&args[0], &args[1]),
        _ => {
            eprintln!(
                "{}",
                red("Использование:\n  ecomode config\n  ecomode config <параметр> <значение>\n  ecomode config reset | edit")
            );
            ExitCode::FAILURE
        }
    }
}

fn print_help() {
    println!(
        "{} — управление режимом экономии энергии (Intel, AMD, NVIDIA, ARM)\n",
        bold("ecomode")
    );
    println!("{}", bold("Основные команды:"));
    println!("  ecomode on                 Включить режим экономии");
    println!("  ecomode off                Выключить и вернуть обычные настройки");
    println!("  ecomode toggle             Переключить (вкл/выкл)");
    println!("  ecomode status             Показать текущее состояние CPU и GPU");
    println!("\n{}", bold("Быстрая настройка (или через ecomode config <параметр> <значение>):"));
    println!("  ecomode cpu_freq <МГц>     Макс. частота CPU (напр. 2200)");
    println!("  ecomode cpu_pl <Ватт>      Лимит мощности CPU (RAPL / ryzenadj)");
    println!("  ecomode cpu_gov <режим>    Governor CPU (powersave, schedutil...)");
    println!("  ecomode cpu_perf <%>       Макс. производительность Intel P-State (1..100)");
    println!("  ecomode cpu_turbo <on|off> Включить/выключить Turbo Boost");
    println!("  ecomode gpu_pl <Ватт>      Лимит мощности GPU (AMD / NVIDIA)");
    println!("  ecomode gpu_dpm <режим>    Профиль GPU AMD (low, auto, high)");
    println!("  ecomode gpu_freq <МГц>     Макс. частота GPU (Intel iGPU / ARM devfreq)");
    println!("\n{}", bold("Конфиг:"));
    println!("  ecomode config             Показать текущие настройки и пределы железа");
    println!("  ecomode config reset       Сбросить настройки по умолчанию");
    println!("  ecomode config edit        Открыть конфиг в редакторе ($EDITOR)");
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();

    if args.as_slice() == ["--internal-apply"] {
        if !is_root() {
            eprintln!("{}", red("Ошибка: --internal-apply требует root."));
            return ExitCode::FAILURE;
        }
        let mut buf = String::new();
        if let Err(e) = io::stdin().read_to_string(&mut buf) {
            eprintln!("{}", red(&format!("Ошибка чтения stdin: {e}")));
            return ExitCode::FAILURE;
        }
        let payload: ApplyPayload = match serde_json::from_str(&buf) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("{}", red(&format!("Ошибка JSON: {e}")));
                return ExitCode::FAILURE;
            }
        };
        return if apply_payload_root(&payload) {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }

    if args.is_empty() {
        let code = cmd_status();
        println!(
            "\n{}",
            dim("Подсказка: ecomode --help | ecomode on | ecomode off | ecomode config")
        );
        return code;
    }

    match args[0].as_str() {
        "-h" | "--help" | "help" => {
            print_help();
            ExitCode::SUCCESS
        }
        "on" => cmd_on(),
        "off" => cmd_off(),
        "toggle" => cmd_toggle(),
        "status" | "stats" => cmd_status(),
        "config" => cmd_config(&args[1..]),
        key if is_valid_key(key) => {
            if args.len() != 2 {
                eprintln!("{}", red(&format!("Использование: ecomode {key} <значение>")));
                return ExitCode::FAILURE;
            }
            set_param(key, &args[1])
        }
        other => {
            eprintln!(
                "{}",
                red(&format!(
                    "Неизвестная команда '{other}'. Запусти: ecomode --help\nДоступные параметры: {}",
                    SHORT_KEYS.join(", ")
                ))
            );
            ExitCode::FAILURE
        }
    }
}
