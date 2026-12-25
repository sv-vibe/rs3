//! Links the static library that `update.sh` built for the target.
use std::{env, path::PathBuf};

fn main() {
    let (os, arch) = (env::var("CARGO_CFG_TARGET_OS").unwrap(), env::var("CARGO_CFG_TARGET_ARCH").unwrap());
    let folder = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("lib").join(format!("{arch}-{os}"));
    assert!(folder.is_dir(), "libghostty-vt has not been built for {arch}-{os}: see ghostty/update.sh");
    println!("cargo:rerun-if-changed={}", folder.display());
    println!("cargo:rustc-link-search=native={}", folder.display());
    println!("cargo:rustc-link-lib=static=ghostty-vt");
    if os == "windows" {
        println!("cargo:rustc-link-lib=ntdll");
        println!("cargo:rustc-link-lib=kernel32");
    }
}
