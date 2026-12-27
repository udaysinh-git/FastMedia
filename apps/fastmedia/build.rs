use embed_manifest::{embed_manifest, new_manifest};

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    // The defaults declare DPI awareness per monitor, long paths, UTF-8 and Windows 7 to 11.
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        embed_manifest(new_manifest("FastMedia")).expect("the manifest can be embedded");
    }
}
