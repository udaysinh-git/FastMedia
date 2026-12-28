//! Servers, what is kept of them, and copies to and from them, from section 5 of
//! docs/research/11-remote-and-wharf-parity.md. The values wait for the features that read them.
//! The space for thumbnails is `storage.thumbnails_mb`.

use std::path::PathBuf;

use toml_edit::{Item, Value};

use super::media::{Stops, Whole};
use super::{Field, Settings};

/// The sections of this file, called by [`Settings::fields`].
pub(super) fn fields(settings: &mut Settings, see: &mut dyn FnMut(&str, &str, &mut dyn Field)) {
    let Settings {
        cache,
        remote,
        video,
        transfers,
        files,
        ..
    } = settings;

    let limit = &mut Whole(&mut cache.originals_limit_mb, 0, 10_000_000);
    see("cache", "originals_limit_mb", limit);
    see("cache", "keep_listings", &mut cache.keep_listings);

    let one = remote;
    see("remote", "reconnect", &mut one.reconnect);
    let idle = &mut Stops(&mut one.idle_disconnect_minutes, &[0, 1, 5, 15]);
    see("remote", "idle_disconnect_minutes", idle);
    see("remote", "find_servers", &mut one.find_servers);
    see("remote", "warn_plain_http", &mut one.warn_plain_http);
    see("remote", "server_previews", &mut one.server_previews);
    let without = &mut one.thumbs_without_server;
    see("remote", "thumbs_without_server", without);
    see("remote", "video_thumbs", &mut one.video_thumbs);
    let ahead = &mut Whole(&mut one.read_ahead_pictures, 0, 10);
    see("remote", "read_ahead_pictures", ahead);
    see("remote", "use_ssh_agent", &mut one.use_ssh_agent);
    see("remote", "use_ssh_config", &mut one.use_ssh_config);
    see("remote", "rclone_path", &mut one.rclone_path);

    let cache = &mut Stops(&mut video.network_cache_mb, &[64, 150, 300, 500]);
    see("video", "network_cache_mb", cache);
    let back = &mut Stops(&mut video.network_back_mb, &[0, 50, 120]);
    see("video", "network_back_mb", back);
    let retry = &mut Stops(&mut video.network_retry_minutes, &[0, 2, 10]);
    see("video", "network_retry_minutes", retry);

    let one = transfers;
    let most = &mut Whole(&mut one.max_concurrent, 1, 4);
    see("transfers", "max_concurrent", most);
    see("transfers", "conflict", &mut one.conflict);
    see("transfers", "folder", &mut one.folder);
    see("transfers", "keep_finished", &mut one.keep_finished);
    see("transfers", "notify", &mut one.notify);

    let delete = &mut files.confirm_remote_delete;
    see("files", "confirm_remote_delete", delete);
}

/// What stays on this computer.
#[derive(Clone, Debug, PartialEq)]
pub struct CacheSettings {
    /// For whole files from servers. 0 keeps none.
    pub originals_limit_mb: u32,
    /// Folders open at once with what was in them, also when the server is away.
    pub keep_listings: bool,
}

impl Default for CacheSettings {
    fn default() -> Self {
        Self {
            originals_limit_mb: 5120,
            keep_listings: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RemoteSettings {
    pub reconnect: bool,
    /// 0 never ends a connection.
    pub idle_disconnect_minutes: u32,
    pub find_servers: bool,
    /// Before a password goes out unencrypted.
    pub warn_plain_http: bool,
    /// Small pictures that the server makes.
    pub server_previews: bool,
    pub thumbs_without_server: ThumbsWithoutServer,
    pub video_thumbs: VideoThumbs,
    pub read_ahead_pictures: u32,
    pub use_ssh_agent: bool,
    pub use_ssh_config: bool,
    /// `None` looks in `PATH`.
    pub rclone_path: Option<PathBuf>,
}

impl Default for RemoteSettings {
    fn default() -> Self {
        Self {
            reconnect: true,
            idle_disconnect_minutes: 5,
            find_servers: true,
            warn_plain_http: true,
            server_previews: true,
            thumbs_without_server: ThumbsWithoutServer::default(),
            video_thumbs: VideoThumbs::default(),
            read_ahead_pictures: 2,
            use_ssh_agent: true,
            use_ssh_config: true,
            rclone_path: None,
        }
    }
}

/// Thumbnails of pictures on a server that makes none.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ThumbsWithoutServer {
    /// The small picture that cameras put into a file.
    Embedded,
    /// Small files are read whole too.
    #[default]
    EmbeddedAndSmall,
    All,
    Off,
}

choice!(ThumbsWithoutServer {
    Embedded = "embedded",
    EmbeddedAndSmall = "embedded_and_small",
    All = "all",
    Off = "off",
});

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum VideoThumbs {
    /// Only those that the server makes.
    #[default]
    Server,
    Always,
    Off,
}

choice!(VideoThumbs {
    Server = "server",
    Always = "always",
    Off = "off",
});

/// Films that come from a server.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoSettings {
    pub network_cache_mb: u32,
    /// Of the part that was played already.
    pub network_back_mb: u32,
    /// How long a film waits for the network to come back.
    pub network_retry_minutes: u32,
}

impl Default for VideoSettings {
    fn default() -> Self {
        Self {
            network_cache_mb: 150,
            network_back_mb: 50,
            network_retry_minutes: 2,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TransferSettings {
    pub max_concurrent: u32,
    pub conflict: Conflict,
    /// `None` is the folder for downloads.
    pub folder: Option<PathBuf>,
    pub keep_finished: bool,
    pub notify: bool,
}

impl Default for TransferSettings {
    fn default() -> Self {
        Self {
            max_concurrent: 2,
            conflict: Conflict::default(),
            folder: None,
            keep_finished: true,
            notify: true,
        }
    }
}

/// When a file with the same name is there already.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Conflict {
    #[default]
    Ask,
    Skip,
    Replace,
    KeepBoth,
}

choice!(Conflict {
    Ask = "ask",
    Skip = "skip",
    Replace = "replace",
    KeepBoth = "keep_both",
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_of_servers_are_read() {
        let text = "[cache]\noriginals_limit_mb = 0\n[remote]\nidle_disconnect_minutes = 3\n\
                    rclone_path = \"/opt/rclone\"\nvideo_thumbs = \"off\"\n\
                    [transfers]\nconflict = \"keep_both\"\nmax_concurrent = 9\n";
        let (settings, messages) = Settings::parse(text);
        assert_eq!(settings.cache.originals_limit_mb, 0);
        assert_eq!(settings.remote.rclone_path, Some("/opt/rclone".into()));
        assert_eq!(settings.remote.video_thumbs, VideoThumbs::Off);
        assert_eq!(settings.transfers.conflict, Conflict::KeepBoth);
        // These two do not fit.
        assert_eq!(settings.remote.idle_disconnect_minutes, 5);
        assert_eq!(settings.transfers.max_concurrent, 2);
        assert_eq!(messages.len(), 2);
    }
}
