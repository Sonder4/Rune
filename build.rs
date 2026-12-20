use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=rune.manifest");
    println!("cargo:rerun-if-changed=assets/rune.ico");
    let host = env::var("HOST").unwrap_or_default();
    if env::var_os("CARGO_CFG_WINDOWS").is_some() && host.contains("windows") {
        let manifest =
            PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("rune.manifest");
        println!("cargo:rustc-link-arg-bin=rune=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=rune=/MANIFESTINPUT:{}",
            manifest.display()
        );

        let out_dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
        let rc_path = out_dir.join("rune.rc");
        let icon_path =
            PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("assets/rune.ico");
        let rc_source = format!(
            "1 ICON \"{}\"\n",
            format!("{}", icon_path.display()).replace('\\', "\\\\")
        );
        fs::write(&rc_path, rc_source).expect("write Windows icon resource");
        let res_path = out_dir.join("rune.res");
        let status = Command::new("rc.exe")
            .args(["/nologo", "/fo"])
            .arg(&res_path)
            .arg(&rc_path)
            .status()
            .expect("run rc.exe");
        assert!(status.success(), "rc.exe failed to compile the Rune icon");
        println!("cargo:rustc-link-arg-bin=rune={}", res_path.display());
    }
}
