use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/litecleaner.ico");
    println!("cargo:rerun-if-changed=assets/litecleaner.manifest");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let res_obj = out_dir.join("litecleaner_res.o");
    let windres = env::var("WINDRES").unwrap_or_else(|_| "windres.exe".to_string());

    // Only embed the requireAdministrator manifest in release builds so `cargo test` can run unelevated.
    let rc_file = if env::var("PROFILE").as_deref() == Ok("release") {
        PathBuf::from("assets/app.rc")
    } else {
        let debug_rc = out_dir.join("app_debug.rc");
        let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
        let ico_path = manifest_dir.join("assets").join("litecleaner.ico");
        let escaped_ico = ico_path.to_string_lossy().replace('\\', "/");
        fs::write(&debug_rc, format!("1 ICON \"{escaped_ico}\"\n")).expect("write debug rc");
        debug_rc
    };

    let status = Command::new(&windres)
        .arg(&rc_file)
        .args(["-O", "coff", "-o"])
        .arg(&res_obj)
        .status()
        .expect("failed to invoke windres.exe");

    assert!(status.success(), "windres.exe failed to compile resource script");
    println!("cargo:rustc-link-arg={}", res_obj.display());
}
