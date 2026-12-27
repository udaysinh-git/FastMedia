//! The side of the strip that the desktop puts the window buttons on.
//!
//! GNOME keeps it in its settings and tells it to programs over D-Bus only. The program `gsettings`
//! is part of the library that GNOME is built on, so asking it needs no D-Bus here.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::{env, fs, thread};

use winit::window::WindowId;

use crate::{EventSink, PlatformEvent};

static ASKED: AtomicBool = AtomicBool::new(false);
static ON_LEFT: AtomicBool = AtomicBool::new(false);

pub fn on_left() -> bool {
    ON_LEFT.load(Ordering::Relaxed)
}

/// Reads the setting once, on a thread, since the window must not wait for it.
pub fn ask(window: WindowId, sink: &EventSink) {
    if ASKED.swap(true, Ordering::Relaxed) {
        return;
    }
    let sink = sink.clone();
    let asked = thread::Builder::new()
        .name("buttons".into())
        .spawn(move || {
            if gnome().or_else(gtk).is_some_and(|layout| is_left(&layout)) {
                ON_LEFT.store(true, Ordering::Relaxed);
                // The strip is drawn again.
                sink(PlatformEvent::StripHover(window, None));
            }
        });
    if let Err(error) = asked {
        tracing::debug!(%error, "the window buttons stay on the right");
    }
}

fn gnome() -> Option<String> {
    let output = Command::new("gsettings")
        .args(["get", "org.gnome.desktop.wm.preferences", "button-layout"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    output.status.success().then_some(text)
}

/// Other desktops write the setting for GTK programs into files.
fn gtk() -> Option<String> {
    let config = env::var_os("XDG_CONFIG_HOME").filter(|folder| Path::new(folder).is_absolute());
    let config = config
        .map(Into::into)
        .or_else(|| Some(env::home_dir()?.join(".config")))?;
    ["gtk-4.0", "gtk-3.0"].iter().find_map(|version| {
        let text = fs::read_to_string(config.join(version).join("settings.ini")).ok()?;
        layout_of(&text).map(str::to_owned)
    })
}

fn layout_of(settings: &str) -> Option<&str> {
    settings.lines().find_map(|line| {
        let (name, value) = line.split_once('=')?;
        (name.trim() == "gtk-decoration-layout").then(|| value.trim())
    })
}

/// A layout such as `close,minimize,maximize:appmenu`, with a colon between the two ends.
fn is_left(layout: &str) -> bool {
    let left = layout.split(':').next().unwrap_or_default();
    layout.contains(':')
        && left
            .split(',')
            .any(|name| name.trim_matches(['\'', '"', ' ']) == "close")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_layout_tells_the_side_of_close() {
        assert!(is_left("'close,minimize,maximize:appmenu'\n"));
        assert!(is_left("close:"));
        assert!(!is_left("'appmenu:minimize,maximize,close'\n"));
        assert!(!is_left("'appmenu:close'"));
        assert!(!is_left("close"));
        assert!(!is_left(""));
    }

    #[test]
    fn the_layout_is_found_in_a_settings_file() {
        let text = "[Settings]\ngtk-theme-name=Breeze\ngtk-decoration-layout = close:icon\n";
        assert_eq!(layout_of(text), Some("close:icon"));
        assert_eq!(layout_of("[Settings]"), None);
    }
}
