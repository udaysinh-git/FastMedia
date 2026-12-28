use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::bench::start::MEASURE;

/// The command line of the viewer. `fastmedia-cli` has the scripting options.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Args {
    pub files: Vec<PathBuf>,
    /// Another window even if one could take the files.
    pub new_window: bool,
    /// For `fm_config::Paths::resolve`.
    pub data_dir: Option<PathBuf>,
    pub exit_after_first_frame: bool,
    pub timing_json: Option<PathBuf>,
    /// From `--bench-start`: receives the marks of a whole start, and then the program ends.
    pub measure: Option<PathBuf>,
    /// From `--script`, which exists only with the `automation` feature.
    pub script: Option<PathBuf>,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum ArgsError {
    #[error("unknown option {}", .0.display())]
    Unknown(OsString),
    #[error("{0} needs a value")]
    MissingValue(&'static str),
}

impl Args {
    /// Takes the arguments without the program name. After `--` everything is a file.
    pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Self, ArgsError> {
        let mut parsed = Self::default();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            if arg == "--exit-after-first-frame" {
                parsed.exit_after_first_frame = true;
            } else if arg == "--new-window" {
                parsed.new_window = true;
            } else if arg == "--data-dir" {
                let folder = args.next().ok_or(ArgsError::MissingValue("--data-dir"))?;
                parsed.data_dir = Some(folder.into());
            } else if arg == "--timing-json" {
                let file = args
                    .next()
                    .ok_or(ArgsError::MissingValue("--timing-json"))?;
                parsed.timing_json = Some(file.into());
            } else if arg == MEASURE {
                let file = args.next().ok_or(ArgsError::MissingValue(MEASURE))?;
                parsed.measure = Some(file.into());
            } else if cfg!(feature = "automation") && arg == "--script" {
                let file = args.next().ok_or(ArgsError::MissingValue("--script"))?;
                parsed.script = Some(file.into());
            } else if arg == "--" {
                parsed.files.extend(args.by_ref().map(PathBuf::from));
            } else if arg.as_encoded_bytes().starts_with(b"-") {
                return Err(ArgsError::Unknown(arg));
            } else {
                parsed.files.push(arg.into());
            }
        }
        Ok(parsed)
    }

    /// A start for a test or a measurement. It must show its own window, so it neither hands its
    /// files to a running process nor takes any from others. The same goes for an address of a
    /// server, whose password can be in the environment of this process.
    pub fn is_private(&self) -> bool {
        self.exit_after_first_frame
            || self.timing_json.is_some()
            || self.measure.is_some()
            || self.script.is_some()
            || self.files.iter().any(|file| remote_url(file).is_some())
    }
}

/// The address of a server, such as `sftp://user@host/path`, in the place of a file.
pub fn remote_url(file: &Path) -> Option<&str> {
    file.to_str().filter(|text| fm_engine::is_remote_url(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Args, ArgsError> {
        Args::parse(args.iter().map(OsString::from))
    }

    #[test]
    fn options_and_files_mix() {
        let args = parse(&[
            "a.jpg",
            "--timing-json",
            "t.json",
            "--exit-after-first-frame",
            "--new-window",
            "--data-dir",
            "data",
            "b.png",
        ]);
        let expected = Args {
            files: vec!["a.jpg".into(), "b.png".into()],
            new_window: true,
            data_dir: Some("data".into()),
            exit_after_first_frame: true,
            timing_json: Some("t.json".into()),
            measure: None,
            script: None,
        };
        assert_eq!(args, Ok(expected));
    }

    #[test]
    fn only_a_plain_start_uses_the_running_process() {
        assert!(!parse(&["a.jpg", "--new-window"]).unwrap().is_private());
        assert!(parse(&["--exit-after-first-frame"]).unwrap().is_private());
        assert!(parse(&["--timing-json", "t"]).unwrap().is_private());
        assert!(parse(&[MEASURE, "t"]).unwrap().is_private());
        assert!(parse(&["sftp://host/a.jpg"]).unwrap().is_private());
    }

    #[test]
    fn a_double_dash_ends_the_options() {
        let files = parse(&["--", "--odd name.jpg", "--"]).unwrap().files;
        assert_eq!(files, [PathBuf::from("--odd name.jpg"), "--".into()]);
    }

    #[test]
    fn mistakes_are_named() {
        assert_eq!(parse(&["--nope"]), Err(ArgsError::Unknown("--nope".into())));
        assert_eq!(
            parse(&["--timing-json"]),
            Err(ArgsError::MissingValue("--timing-json"))
        );
    }
}
