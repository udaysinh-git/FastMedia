use std::ffi::OsString;
use std::path::PathBuf;

/// The command line of the viewer. `fastmedia-cli` has the scripting options.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Args {
    pub files: Vec<PathBuf>,
    pub exit_after_first_frame: bool,
    pub timing_json: Option<PathBuf>,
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
            } else if arg == "--timing-json" {
                let file = args
                    .next()
                    .ok_or(ArgsError::MissingValue("--timing-json"))?;
                parsed.timing_json = Some(file.into());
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
            "b.png",
        ]);
        let expected = Args {
            files: vec!["a.jpg".into(), "b.png".into()],
            exit_after_first_frame: true,
            timing_json: Some("t.json".into()),
            script: None,
        };
        assert_eq!(args, Ok(expected));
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
