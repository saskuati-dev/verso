//! Compila o ajudante do Wine (`win/keys.rs`), que vai embutido no programa.

use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=win/keys.rs");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("keys.exe");
    let ok = Command::new(env::var_os("RUSTC").unwrap())
        .args(["win/keys.rs", "--edition=2024", "--crate-type=bin", "--target=x86_64-pc-windows-msvc"])
        .args(["-Copt-level=s", "-Cpanic=abort", "-Clinker=rust-lld"])
        .args(["-Clink-args=/subsystem:console /entry:mainCRTStartup /nodefaultlib", "-o"])
        .arg(&out)
        .status()
        .is_ok_and(|s| s.success());
    assert!(ok, "o ajudante do Wine não compilou. Se faltar o alvo: rustup target add x86_64-pc-windows-msvc");
}
