//! Settings of `state.toml`: the view that a folder without one of its own gets. The grid changes
//! them too, so the page shows what the user did last.

use std::collections::HashMap;

use fm_config::schema::{self, Store};
use fm_config::{BrowserView, SettingValue};

use super::Change;
use crate::keep;

type Values = HashMap<&'static str, SettingValue>;

/// Everything outside of `settings.toml`.
pub(super) fn values() -> Values {
    let others = schema::all().filter(|setting| setting.store != Store::Settings);
    let mut values: Values = others
        .map(|setting| (setting.key, setting.default.value()))
        .collect();
    if let Some(view) = keep::read(|state| state.view.clone()) {
        values.extend([
            ("browser.size", SettingValue::Number(f64::from(view.size))),
            ("browser.sort", SettingValue::Text(view.sort)),
            ("browser.descending", SettingValue::On(view.descending)),
            (
                "browser.folders_first",
                SettingValue::On(view.folders_first),
            ),
            ("browser.hidden", SettingValue::On(view.hidden)),
        ]);
    }
    values
}

pub(crate) fn keep(change: &Change) {
    let mut values = values();
    if values
        .insert(change.setting.key, change.value.clone())
        .is_none()
    {
        return;
    }
    let is_on = |key| values.get(key) == Some(&SettingValue::On(true));
    let view = BrowserView {
        size: match values.get("browser.size") {
            Some(SettingValue::Number(size)) => *size as u32,
            _ => return,
        },
        sort: match values.get("browser.sort") {
            Some(SettingValue::Text(sort)) => sort.clone(),
            _ => return,
        },
        descending: is_on("browser.descending"),
        folders_first: is_on("browser.folders_first"),
        hidden: is_on("browser.hidden"),
    };
    keep::change(|state| state.view = Some(view));
}
