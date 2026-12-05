use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InitSystem {
    Systemd,
    Dinit,
    S6,
    OpenRc,
    Runit,
    SysVInit,
    Unknown,
}

impl InitSystem {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Systemd => "systemd",
            Self::Dinit => "dinit",
            Self::S6 => "s6",
            Self::OpenRc => "openrc",
            Self::Runit => "runit",
            Self::SysVInit => "sysvinit",
            Self::Unknown => "unknown",
        }
    }
}

pub fn detect_init_system() -> InitSystem {
    if Path::new("/run/systemd/system").is_dir() {
        return InitSystem::Systemd;
    }
    if Path::new("/run/dinitctl").exists() || Path::new("/etc/dinit.d").is_dir() {
        return InitSystem::Dinit;
    }
    if Path::new("/run/s6-rc").exists()
        || Path::new("/run/service").is_dir() && Path::new("/etc/s6").is_dir()
    {
        return InitSystem::S6;
    }
    if Path::new("/run/openrc").is_dir() || Path::new("/etc/init.d/rc").exists() {
        return InitSystem::OpenRc;
    }
    if Path::new("/run/runit").is_dir() || Path::new("/etc/runit").is_dir() {
        return InitSystem::Runit;
    }
    if let Ok(comm) = fs::read_to_string("/proc/1/comm") {
        let c = comm.trim();
        return match c {
            "systemd" => InitSystem::Systemd,
            "dinit" => InitSystem::Dinit,
            "s6-svscan" => InitSystem::S6,
            "openrc-init" => InitSystem::OpenRc,
            "runit" | "runit-init" => InitSystem::Runit,
            "init" => InitSystem::SysVInit,
            _ => InitSystem::Unknown,
        };
    }
    InitSystem::Unknown
}
