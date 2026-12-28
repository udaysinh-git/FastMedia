//! Transfers with servers that are not at their end, in `transfers.toml`, so that they can go on
//! after the program was closed. An address in it never has a password.

use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::Paths;
use crate::file::{name, read, write};

const FILE: &str = "transfers.toml";

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Transfers {
    #[serde(rename = "transfer")]
    pub list: Vec<KeptTransfer>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct KeptTransfer {
    pub is_move: bool,
    pub to: KeptPlace,
    pub items: Vec<KeptPlace>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum KeptPlace {
    Path(PathBuf),
    Url(String),
}

impl Transfers {
    /// The error is a line for the log.
    pub fn load(paths: &Paths) -> Result<Self, String> {
        let path = paths.config.join(FILE);
        match read(&path)? {
            Some(text) => {
                toml::from_str(&text).map_err(|error| format!("{}: {error}", name(&path)))
            }
            None => Ok(Self::default()),
        }
    }

    pub fn save(&self, paths: &Paths) -> io::Result<()> {
        let text = toml::to_string(self).map_err(io::Error::other)?;
        write(&paths.config.join(FILE), &text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_transfer_is_read_as_it_was_written() {
        let folder = tempfile::tempdir().unwrap();
        let paths = Paths::resolve(Some(folder.path().to_owned()));
        assert_eq!(Transfers::load(&paths), Ok(Transfers::default()));
        let transfers = Transfers {
            list: vec![KeptTransfer {
                is_move: true,
                to: KeptPlace::Path("local folder".into()),
                items: vec![KeptPlace::Url("copyparty://nas/a%20b.jpg".into())],
            }],
        };
        transfers.save(&paths).unwrap();
        assert_eq!(Transfers::load(&paths), Ok(transfers));
    }
}
