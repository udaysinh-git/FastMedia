//! What the engine has to know about thumbnails that are made before anybody asks for them.

use std::path::Path;

use fm_config::Settings;
use fm_engine::{IndexHost, IndexPower, IndexRules, IndexScope, is_remote_url};
use fm_platform::PowerStatus;

use crate::keep;

/// The usual size of the store takes no more than this part of the free space.
const PART: u64 = 20;
/// A full disk leaves the thumbnails this many bytes.
const LEAST: u64 = 100 << 20;

pub(crate) const HOST: IndexHost = IndexHost {
    power,
    background: fm_platform::background_thread,
    may_read: fm_platform::is_fixed_disk,
};

fn power() -> IndexPower {
    match fm_platform::power_status() {
        PowerStatus::Mains => IndexPower::Mains,
        PowerStatus::Battery(charge) => IndexPower::Battery(charge),
    }
}

pub(crate) fn rules(settings: &Settings) -> IndexRules {
    let scope = match &*settings.text("browser.thumbs_ahead") {
        "off" => IndexScope::Folder,
        "places" => IndexScope::Places,
        _ => IndexScope::Near,
    };
    let places = keep::read(|state| {
        let lists = [&state.pins.0, &state.recent.0].into_iter().flatten();
        let places = lists.flatten().filter(|place| !is_remote_url(place));
        places.cloned().collect()
    });
    IndexRules {
        scope,
        places,
        folders: settings.list("browser.thumbs_ahead_folders"),
        private: settings.list("privacy.private_folders"),
        on_battery: settings.text("performance.thumbs_ahead_power") == "battery"
            && !settings.is_on("performance.battery"),
    }
}

/// Bytes for the store in this folder, which may not be there yet.
pub(crate) fn limit(settings: &Settings, cache: &Path) -> u64 {
    let megabytes = settings.storage.thumbnails_mb;
    let limit = match megabytes {
        0 => return u64::MAX,
        megabytes => u64::from(megabytes) << 20,
    };
    if megabytes != Settings::default().storage.thumbnails_mb {
        // Somebody has chosen it.
        return limit;
    }
    let folder = cache.ancestors().find(|folder| folder.is_dir());
    let free = folder.and_then(fm_platform::free_space);
    free.map_or(limit, |free| limit.min((free / PART).max(LEAST)))
}

#[cfg(test)]
mod tests {
    use fm_config::SettingValue;
    use fm_config::schema::find;

    use super::*;

    fn set(settings: &mut Settings, key: &str, value: SettingValue) {
        assert!(settings.set(find(key).unwrap(), &value), "{key}");
    }

    #[test]
    fn a_battery_is_left_alone_until_both_settings_allow_it() {
        let text = |text: &str| SettingValue::Text(text.into());
        let mut settings = Settings::default();
        assert_eq!(rules(&settings).scope, IndexScope::Near);
        assert!(!rules(&settings).on_battery);
        set(
            &mut settings,
            "performance.thumbs_ahead_power",
            text("battery"),
        );
        assert!(!rules(&settings).on_battery);
        set(
            &mut settings,
            "performance.battery",
            SettingValue::On(false),
        );
        assert!(rules(&settings).on_battery);
        set(&mut settings, "browser.thumbs_ahead", text("off"));
        assert_eq!(rules(&settings).scope, IndexScope::Folder);
    }

    #[test]
    fn only_the_usual_limit_looks_at_the_free_space() {
        let folder = std::env::temp_dir();
        let mut settings = Settings::default();
        let usual = limit(&settings, &folder.join("not/there/yet"));
        assert!((LEAST..=4096 << 20).contains(&usual), "{usual}");
        settings.storage.thumbnails_mb = 51_200;
        assert_eq!(limit(&settings, &folder), 51_200 << 20);
        settings.storage.thumbnails_mb = 0;
        assert_eq!(limit(&settings, &folder), u64::MAX);
    }
}
