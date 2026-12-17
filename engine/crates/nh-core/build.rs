use std::env;
use std::path::PathBuf;
use std::process::Command;

fn find_clang() -> String {
    if let Ok(cc) = env::var("CC") {
        return cc;
    }
    let clt = "/Library/Developer/CommandLineTools/usr/bin/clang";
    if std::path::Path::new(clt).exists() {
        return clt.to_string();
    }
    "clang".to_string()
}

fn find_ar() -> String {
    let clt = "/Library/Developer/CommandLineTools/usr/bin/ar";
    if std::path::Path::new(clt).exists() {
        return clt.to_string();
    }
    "ar".to_string()
}

fn main() {
    println!("cargo:rerun-if-changed=c/macos_native.c");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let obj_path = out_dir.join("macos_native.o");
    let lib_path = out_dir.join("libmacos_native.a");

    let clang = find_clang();
    let mut cmd = Command::new(&clang);
    cmd.arg("-c")
        .arg("-O2")
        .arg("-fPIC")
        .arg("-Wall")
        .arg("-Wextra")
        .arg("-Wno-unused-parameter");

    let sdk_path = "/Library/Developer/CommandLineTools/SDKs/MacOSX.sdk";
    if std::path::Path::new(sdk_path).exists() {
        cmd.arg("-isysroot").arg(sdk_path);
    }

    let status = cmd
        .arg("c/macos_native.c")
        .arg("-o")
        .arg(&obj_path)
        .status()
        .expect("failed to invoke clang for macos_native.c");
    if !status.success() {
        panic!("clang failed to compile c/macos_native.c");
    }

    let ar = find_ar();
    let status = Command::new(&ar)
        .arg("rcs")
        .arg(&lib_path)
        .arg(&obj_path)
        .status()
        .expect("failed to invoke ar");
    if !status.success() {
        panic!("ar failed to archive libmacos_native.a");
    }

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=macos_native");
    println!("cargo:rustc-link-lib=sqlite3");
    println!("cargo:rustc-link-lib=framework=CoreServices");
    println!("cargo:rustc-link-lib=framework=CoreFoundation");
}
