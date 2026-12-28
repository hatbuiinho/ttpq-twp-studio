use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=windows.manifest");
    println!("cargo:rerun-if-changed=windows.rc");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    // Windows resolves the TaskDialog import before the application starts.
    let link_arg = "cargo:rustc-link-arg-bin=ttpq-studio-spike";
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let manifest =
            PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("windows.manifest");
        println!("{link_arg}=/MANIFEST:EMBED");
        println!("{link_arg}=/MANIFESTINPUT:{}", manifest.display());
        return;
    }

    println!("cargo:rerun-if-env-changed=WINDRES");
    let windres = env::var_os("WINDRES").unwrap_or_else(|| "windres".into());
    let resource = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("windows-manifest.o");
    let status = Command::new(windres)
        .args(["-i", "windows.rc", "-O", "coff", "-o"])
        .arg(&resource)
        .status()
        .expect("run windres to compile the Windows manifest (set WINDRES for cross-compilation)");
    assert!(status.success(), "windres failed with {status}");
    println!("{link_arg}={}", resource.display());
}
