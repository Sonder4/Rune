use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    slint_build::compile("ui/rune.slint").expect("compile ui/rune.slint");
    println!("cargo:rerun-if-changed=rune.manifest");
    println!("cargo:rerun-if-changed=assets/rune.ico");
    let host = env::var("HOST").unwrap_or_default();
    if env::var_os("CARGO_CFG_WINDOWS").is_some() && host.contains("windows") {
        // Embed rune.manifest as written. Letting link.exe generate the UAC fragment from
        // `/MANIFESTUAC:level=asInvoker` writes the value unquoted, which is invalid XML,
        // and Windows then refuses to start rune.exe (side-by-side configuration error).
        let manifest =
            PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("rune.manifest");
        println!("cargo:rustc-link-arg-bin=rune=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bin=rune=/MANIFESTUAC:NO");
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
        let resource_compiler = find_resource_compiler().expect("Windows SDK rc.exe was not found");
        let status = Command::new(resource_compiler)
            .args(["/nologo", "/fo"])
            .arg(&res_path)
            .arg(&rc_path)
            .status()
            .expect("run Windows SDK rc.exe");
        assert!(status.success(), "rc.exe failed to compile the Rune icon");
        println!("cargo:rustc-link-arg-bin=rune={}", res_path.display());
    }
}

fn find_resource_compiler() -> Option<PathBuf> {
    if let Ok(output) = Command::new("where.exe").arg("rc.exe").output() {
        if output.status.success() {
            if let Some(path) = String::from_utf8_lossy(&output.stdout).lines().next() {
                let path = PathBuf::from(path.trim());
                if path.is_file() {
                    return Some(path);
                }
            }
        }
    }

    let mut roots = Vec::new();
    if let Some(path) = env::var_os("ProgramFiles(x86)") {
        roots.push(PathBuf::from(path));
    }
    if let Some(path) = env::var_os("ProgramFiles") {
        roots.push(PathBuf::from(path));
    }
    for root in roots {
        let sdk_root = root.join("Windows Kits").join("10").join("bin");
        let mut versions = fs::read_dir(sdk_root)
            .ok()?
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .collect::<Vec<_>>();
        versions.sort();
        for version in versions.into_iter().rev() {
            let candidate = version.join("x64").join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}
