use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=src/dictate_macos.m");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let obj = out_dir.join("dictate_macos.o");
    let lib = out_dir.join("libgannin_dictate.a");

    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_else(|_| "aarch64".into());
    let arch = match target_arch.as_str() {
        "aarch64" => "arm64",
        "x86_64" => "x86_64",
        other => other,
    };

    let sdk = env::var("SDKROOT").ok().filter(|s| !s.is_empty()).or_else(|| {
        Command::new("xcrun")
            .args(["--show-sdk-path"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
    });

    let mut clang = Command::new("clang");
    clang.args(["-c", "-fobjc-arc", "-O2", "-arch", arch, "-mmacosx-version-min=14.0"]);
    if let Some(sdk) = sdk {
        clang.args(["-isysroot", &sdk]);
    }
    clang.args(["src/dictate_macos.m", "-o"]).arg(&obj);

    let status = clang.status().expect("failed to invoke clang for dictate_macos.m");
    assert!(status.success(), "clang failed compiling src/dictate_macos.m");

    let ar_status = Command::new("ar")
        .args(["rcs"])
        .arg(&lib)
        .arg(&obj)
        .status()
        .expect("failed to invoke ar for libgannin_dictate.a");
    assert!(ar_status.success(), "ar failed building libgannin_dictate.a");

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=gannin_dictate");
    println!("cargo:rustc-link-lib=framework=Speech");
    println!("cargo:rustc-link-lib=framework=AVFoundation");
    println!("cargo:rustc-link-lib=framework=Foundation");
}
