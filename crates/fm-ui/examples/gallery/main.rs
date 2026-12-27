//! Writes the pages of the kit as PNG files: `cargo run -p fm-ui --example gallery [folder]`.

mod pages;

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let folder = std::env::args_os().nth(1);
    let folder = folder.map_or_else(|| PathBuf::from("target/gallery"), PathBuf::from);
    match write(&folder) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn write(folder: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    for shot in pages::shots() {
        let file = folder.join(shot.name()).with_extension("png");
        let image = shot.harness().render()?;
        image.save(&file).map_err(|error| error.to_string())?;
    }
    Ok(())
}
