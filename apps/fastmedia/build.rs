use std::env;

use embed_manifest::{embed_manifest, new_manifest};

/// No start without a film, a server or an exotic script needs these. Windows loads them at the
/// first call, and not before `main`.
const LATER: &[&str] = &[
    "crypt32.dll",
    "d3d11.dll",
    "dwrite.dll",
    "mpr.dll",
    "oleaut32.dll",
    "propsys.dll",
    "shlwapi.dll",
    "userenv.dll",
    "ws2_32.dll",
];

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    // The defaults declare DPI awareness per monitor, long paths, UTF-8 and Windows 7 to 11.
    embed_manifest(new_manifest("FastMedia")).expect("the manifest can be embedded");
    if env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|env| env == "msvc") {
        for library in LATER {
            println!("cargo::rustc-link-arg-bins=/DELAYLOAD:{library}");
        }
        println!("cargo::rustc-link-arg-bins=delayimp.lib");
        // Which of them the program uses depends on its features.
        println!("cargo::rustc-link-arg-bins=/IGNORE:4199");
    }
}
