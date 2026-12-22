use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(has_precompiled_liquid_glass)");
    println!("cargo:rerun-if-changed=assets/chalzdock.ico");
    println!("cargo:rerun-if-changed=assets/chalzdock.rc");
    println!("cargo:rerun-if-changed=src/gfx/shaders/liquid_glass.hlsl");
    println!("cargo:rerun-if-changed=.env.local");
    println!("cargo:rerun-if-env-changed=ANTIGRAVITY_CLIENT_SECRET");

    if let Some(secret) = load_build_env("ANTIGRAVITY_CLIENT_SECRET") {
        println!("cargo:rustc-env=ANTIGRAVITY_CLIENT_SECRET={secret}");
    }

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let res_path = out_dir.join("chalzdock.res");

    if let Some(rc) = find_rc_exe() {
        let status = Command::new(rc)
            .args([
                "/nologo",
                "/fo",
                res_path.to_str().unwrap(),
                "assets/chalzdock.rc",
            ])
            .status();
        if matches!(status, Ok(s) if s.success()) && res_path.exists() {
            println!("cargo:rustc-link-arg-bin=ChalzDock={}", res_path.display());
        }
    }

    if let Some(fxc) = find_fxc_exe() {
        let vs_out = out_dir.join("liquid_glass_vs.cso");
        let ps_out = out_dir.join("liquid_glass_ps.cso");
        let vs_status = Command::new(&fxc)
            .args([
                "/nologo",
                "/T",
                "vs_5_0",
                "/E",
                "VSMain",
                "/O3",
                "/Fo",
                vs_out.to_str().unwrap(),
                "src/gfx/shaders/liquid_glass.hlsl",
            ])
            .status();
        let ps_status = Command::new(&fxc)
            .args([
                "/nologo",
                "/T",
                "ps_5_0",
                "/E",
                "PSMain",
                "/O3",
                "/Fo",
                ps_out.to_str().unwrap(),
                "src/gfx/shaders/liquid_glass.hlsl",
            ])
            .status();
        if matches!(vs_status, Ok(s) if s.success())
            && matches!(ps_status, Ok(s) if s.success())
            && vs_out.exists()
            && ps_out.exists()
        {
            println!("cargo:rustc-cfg=has_precompiled_liquid_glass");
        }
    }
}

fn find_rc_exe() -> Option<PathBuf> {
    find_sdk_tool("rc.exe")
}

fn find_fxc_exe() -> Option<PathBuf> {
    find_sdk_tool("fxc.exe")
}

fn find_sdk_tool(exe_name: &str) -> Option<PathBuf> {
    if let Ok(path) = env::var("PATH") {
        for dir in env::split_paths(&path) {
            let cand = dir.join(exe_name);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    let kits = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(entries) = std::fs::read_dir(&kits) {
        let mut versions: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path().join("x64").join(exe_name))
            .filter(|p| p.is_file())
            .collect();
        versions.sort();
        if let Some(latest) = versions.pop() {
            return Some(latest);
        }
    }
    None
}

fn load_build_env(key: &str) -> Option<String> {
    if let Ok(val) = env::var(key) {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    let contents = std::fs::read_to_string(".env.local").ok()?;
    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            if k.trim() == key {
                let val = v.trim().trim_matches('"').trim_matches('\'');
                if !val.is_empty() {
                    return Some(val.to_string());
                }
            }
        }
    }
    None
}
