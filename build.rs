//! Builds `hook/` (agentseat_hook.dll, its own cargo package) so `agentseat.exe` can embed it.
use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=hook/src");
    println!("cargo:rerun-if-changed=hook/Cargo.toml");
    let target = PathBuf::from(env::var("OUT_DIR").unwrap()).join("hook");
    let mut cmd = Command::new(env::var("CARGO").unwrap());
    cmd.args(["build", "--release", "--manifest-path", "hook/Cargo.toml", "--target-dir"]).arg(&target);
    // the outer build's settings are not the hook's
    for v in ["CARGO_TARGET_DIR", "CARGO_BUILD_TARGET", "CARGO_ENCODED_RUSTFLAGS", "RUSTFLAGS", "CARGO_PROFILE_RELEASE_DEBUG", "RUSTC_WORKSPACE_WRAPPER", "RUSTC_WRAPPER", "CLIPPY_ARGS", "CLIPPY_CONF_DIR"] {
        cmd.env_remove(v);
    }
    let status = cmd.status().expect("cargo for hook/");
    assert!(status.success(), "building hook/ failed");
    let dll = target.join("release").join("agentseat_hook.dll");
    println!("cargo:rustc-env=AGENTSEAT_HOOK_DLL={}", dll.display());
}
