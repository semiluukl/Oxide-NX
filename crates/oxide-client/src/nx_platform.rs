//! Horizon-only startup, user settings and launch arguments.
use anyhow::{Context, Result};
use std::{path::PathBuf, io::Write};
pub const ROOT: &str = "sdmc:/switch/Oxide-NX";

pub fn init() -> Result<()> {
    for sub in ["", "config", "assets", "saves", "texturepacks", "screenshots", "logs", "cache"] {
        std::fs::create_dir_all(PathBuf::from(ROOT).join(sub))
            .with_context(|| format!("Creating {sub} in {ROOT}"))?;
    }
    std::env::set_current_dir(ROOT).context("Entering Oxide-NX SD directory")?;
    let (total, used) = horizon_nx::memory::usage();
    let mut log = std::fs::File::create(PathBuf::from(ROOT).join("logs/startup.txt"))?;
    writeln!(log, "Oxide-NX: process memory {used} / {total} bytes")?;
    if !horizon_nx::net_init() {
        writeln!(log, "Network initialization failed; online features may be unavailable")?;
        eprintln!("Oxide-NX: network initialization failed");
    }
    Ok(())
}

/// One argument per line. This avoids dependence on shell quoting on Horizon.
pub fn launch_args() -> Result<Vec<String>> {
    let mut args = vec!["oxide-client".into()];
    let path = PathBuf::from(ROOT).join("config/launch-args.txt");
    match std::fs::read_to_string(path) {
        Ok(contents) => args.extend(contents.lines().map(str::trim)
            .filter(|s| !s.is_empty() && !s.starts_with('#')).map(str::to_owned)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {},
        Err(e) => return Err(e.into()),
    }
    Ok(args)
}
