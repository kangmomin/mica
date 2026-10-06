//! Links O2: `.oracles/build/libsqlite3.a`, which `scripts/build-oracle.sh` builds from the pinned
//! amalgamation (gcc -O2, no -D flags). Without it the crate builds as a stub (`cfg(o2_missing)`), so
//! that a checkout without the oracles still builds the workspace.
use std::path::PathBuf;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(o2_missing)");
    let dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
        .join("../../.oracles/build");
    let lib = dir.join("libsqlite3.a");
    println!("cargo::rerun-if-changed={}", lib.display());
    if !lib.exists() {
        println!(
            "cargo::warning=O2 is not built ({} missing): run scripts/fetch-oracles.sh and scripts/build-oracle.sh",
            lib.display()
        );
        println!("cargo::rustc-cfg=o2_missing");
        return;
    }
    println!("cargo::rustc-link-search=native={}", dir.display());
    println!("cargo::rustc-link-lib=static=sqlite3");
    for l in ["pthread", "dl", "m"] {
        println!("cargo::rustc-link-lib=dylib={l}");
    }
}
