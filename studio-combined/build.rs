use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=windows.manifest");
    println!("cargo:rerun-if-changed=windows.rc");
    println!("cargo:rerun-if-changed=assets/ttpq-studio-logo.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    // Windows resolves the TaskDialog import before the application starts.
    let link_arg = "cargo:rustc-link-arg-bin=ttpq-studio-spike";
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let manifest =
            PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("windows.manifest");
        let resource = out_dir.join("studio-icon.res");
        let status = Command::new("rc.exe")
            .args(["/nologo", "/fo"])
            .arg(&resource)
            .arg("windows.rc")
            .status()
            .expect("run the Windows SDK resource compiler (rc.exe) to compile the Studio icon");
        assert!(status.success(), "rc.exe failed with {status}");
        println!("{link_arg}={}", resource.display());
        println!("{link_arg}=/MANIFEST:EMBED");
        println!("{link_arg}=/MANIFESTINPUT:{}", manifest.display());
        return;
    }

    println!("cargo:rerun-if-env-changed=WINDRES");
    let windres = env::var_os("WINDRES").unwrap_or_else(|| "windres".into());
    let resource = out_dir.join("studio-resources.o");
    let status = Command::new(windres)
        .args([
            "-D",
            "TTPQ_MANIFEST_RESOURCE",
            "-i",
            "windows.rc",
            "-O",
            "coff",
            "-o",
        ])
        .arg(&resource)
        .status()
        .expect("run windres to compile the Windows resources (set WINDRES for cross-compilation)");
    assert!(status.success(), "windres failed with {status}");
    println!("{link_arg}={}", resource.display());
}
