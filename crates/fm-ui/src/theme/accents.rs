//! The accents that the settings offer in place of the usual yellow.

use egui::Color32;

/// By the name in the settings file.
pub fn named_accent(name: &str) -> Option<Color32> {
    Some(match name {
        "yellow" => Color32::from_rgb(0xF0, 0xB4, 0x29),
        "blue" => Color32::from_rgb(0x5A, 0x9F, 0xE8),
        "green" => Color32::from_rgb(0x5F, 0xB3, 0x6A),
        "orange" => Color32::from_rgb(0xE8, 0x82, 0x3A),
        "grey" => Color32::from_rgb(0xB4, 0xB4, 0xB4),
        _ => return None,
    })
}
