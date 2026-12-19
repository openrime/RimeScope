//! Optional local adapter. Compile with rustc --edition 2024 docs/stella-wsl.rs
use std::{env, process::Command};
fn mount(value: &str) -> Result<String, String> {
    let s = value.strip_prefix(r"\\?\").unwrap_or(value);
    let bytes = s.as_bytes();
    if bytes.len() < 3
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || !matches!(bytes[2], b'\\' | b'/')
    {
        return Err("Expected a drive path on a default WSL mount".into());
    }
    Ok(format!(
        "/mnt/{}/{}",
        (bytes[0] as char).to_ascii_lowercase(),
        s[3..].replace('\\', "/")
    ))
}
fn main() -> Result<(), String> {
    let var = |name: &str| env::var(name).map_err(|_| format!("Set {name}"));
    let binary = var("STELLA_LINUX_EXE")?;
    if !binary.starts_with('/') {
        return Err("Expected an absolute Linux path".into());
    }
    let mut cmd =
        Command::new(std::path::PathBuf::from(var("SystemRoot")?).join("System32/wsl.exe"));
    cmd.args(["-d", &var("STELLA_DISTRO")?, "--exec", &binary]);
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        cmd.arg(&arg);
        if matches!(arg.as_str(), "-m" | "-c") {
            cmd.arg(mount(&args.next().ok_or("Missing path")?)?);
        }
    }
    let status = cmd.status().map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("WSL exited with {status}"));
    }
    Ok(())
}
#[test]
fn drive_paths() {
    assert_eq!(
        mount(r"\\?\D:\folder name\input.mp4").as_deref(),
        Ok("/mnt/d/folder name/input.mp4")
    );
    assert!(mount(r"\\server\share").is_err());
}
