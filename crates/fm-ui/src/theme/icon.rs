//! The icons in use, from `assets/phosphor/icons.txt`. Written by `cargo xtask gen-icons`.

use super::Icon;

pub const ARROW_CLOCKWISE: Icon = Icon::new('\u{e036}');
pub const ARROW_COUNTER_CLOCKWISE: Icon = Icon::new('\u{e038}');
pub const ARROW_LEFT: Icon = Icon::new('\u{e058}');
pub const ARROW_LINE_UP: Icon = Icon::new('\u{e066}');
pub const ARROW_RIGHT: Icon = Icon::new('\u{e06c}');
pub const ARROW_SQUARE_OUT: Icon = Icon::new('\u{e5de}');
pub const ARROW_U_UP_LEFT: Icon = Icon::new('\u{e08a}');
pub const ARROW_UP: Icon = Icon::new('\u{e08e}');
pub const CAMERA: Icon = Icon::new('\u{e10e}');
pub const CARET_DOWN: Icon = Icon::new('\u{e136}');
pub const CARET_LEFT: Icon = Icon::new('\u{e138}');
pub const CARET_RIGHT: Icon = Icon::new('\u{e13a}');
pub const CARET_UP: Icon = Icon::new('\u{e13c}');
pub const CHECK: Icon = Icon::new('\u{e182}');
pub const CHECK_CIRCLE: Icon = Icon::new('\u{e184}');
pub const CLOUD: Icon = Icon::new('\u{e1aa}');
pub const CLOUD_CHECK: Icon = Icon::new('\u{e1b0}');
pub const CLOUD_CHECK_FILL: Icon = Icon::filled('\u{e1b0}');
pub const COPY: Icon = Icon::new('\u{e1ca}');
pub const COPY_SIMPLE: Icon = Icon::new('\u{e1cc}');
pub const CORNERS_IN: Icon = Icon::new('\u{e1ce}');
pub const CORNERS_OUT: Icon = Icon::new('\u{e1d0}');
pub const CROP: Icon = Icon::new('\u{e1d4}');
pub const CUBE: Icon = Icon::new('\u{e1da}');
pub const DOTS_THREE: Icon = Icon::new('\u{e1fe}');
pub const EYE: Icon = Icon::new('\u{e220}');
pub const FILE: Icon = Icon::new('\u{e230}');
pub const FILE_X: Icon = Icon::new('\u{e23c}');
pub const FILM_STRIP: Icon = Icon::new('\u{e792}');
pub const FLIP_HORIZONTAL: Icon = Icon::new('\u{ed6a}');
pub const FLIP_VERTICAL: Icon = Icon::new('\u{ed6c}');
pub const FLOPPY_DISK: Icon = Icon::new('\u{e248}');
pub const FOLDER: Icon = Icon::new('\u{e24a}');
pub const FOLDER_OPEN: Icon = Icon::new('\u{e256}');
pub const FRAME_CORNERS: Icon = Icon::new('\u{e626}');
pub const GEAR: Icon = Icon::new('\u{e270}');
pub const GRID_FOUR: Icon = Icon::new('\u{e296}');
pub const GRID_NINE: Icon = Icon::new('\u{ec8c}');
pub const HARD_DRIVE: Icon = Icon::new('\u{e29e}');
pub const IMAGE: Icon = Icon::new('\u{e2ca}');
pub const INFO: Icon = Icon::new('\u{e2ce}');
pub const KEYBOARD: Icon = Icon::new('\u{e2d8}');
pub const LIST: Icon = Icon::new('\u{e2f0}');
pub const LOCK: Icon = Icon::new('\u{e2fa}');
pub const MAGNIFYING_GLASS: Icon = Icon::new('\u{e30c}');
pub const MAGNIFYING_GLASS_MINUS: Icon = Icon::new('\u{e30e}');
pub const MAGNIFYING_GLASS_PLUS: Icon = Icon::new('\u{e310}');
pub const MINUS: Icon = Icon::new('\u{e32a}');
pub const MUSIC_NOTE: Icon = Icon::new('\u{e33c}');
pub const PAUSE: Icon = Icon::new('\u{e39e}');
pub const PAUSE_FILL: Icon = Icon::filled('\u{e39e}');
pub const PLAY: Icon = Icon::new('\u{e3d0}');
pub const PLAY_FILL: Icon = Icon::filled('\u{e3d0}');
pub const PLUGS: Icon = Icon::new('\u{eb56}');
pub const PLUS: Icon = Icon::new('\u{e3d4}');
pub const POLYGON: Icon = Icon::new('\u{e6d0}');
pub const PUSH_PIN: Icon = Icon::new('\u{e3e2}');
pub const PUSH_PIN_FILL: Icon = Icon::filled('\u{e3e2}');
pub const REPEAT: Icon = Icon::new('\u{e3f6}');
pub const RESIZE: Icon = Icon::new('\u{ed6e}');
pub const RULER: Icon = Icon::new('\u{e6b8}');
pub const SKIP_BACK: Icon = Icon::new('\u{e5a4}');
pub const SKIP_FORWARD: Icon = Icon::new('\u{e5a6}');
pub const SLIDERS_HORIZONTAL: Icon = Icon::new('\u{e434}');
pub const SLIDESHOW: Icon = Icon::new('\u{ed32}');
pub const SPEAKER_HIGH: Icon = Icon::new('\u{e44a}');
pub const SPEAKER_SLASH: Icon = Icon::new('\u{e45a}');
pub const SQUARE: Icon = Icon::new('\u{e45e}');
pub const SQUARE_SPLIT_HORIZONTAL: Icon = Icon::new('\u{e870}');
pub const STAR: Icon = Icon::new('\u{e46a}');
pub const STAR_FILL: Icon = Icon::filled('\u{e46a}');
pub const SUBTITLES: Icon = Icon::new('\u{e1a8}');
pub const SUN: Icon = Icon::new('\u{e472}');
pub const TAG: Icon = Icon::new('\u{e478}');
pub const TRASH: Icon = Icon::new('\u{e4a6}');
pub const WARNING: Icon = Icon::new('\u{e4e0}');
pub const WIFI_SLASH: Icon = Icon::new('\u{e4f2}');
pub const X: Icon = Icon::new('\u{e4f6}');
pub const X_CIRCLE: Icon = Icon::new('\u{e4f8}');

/// Every constant with its name in the set.
pub const ALL: &[(&str, Icon)] = &[
    ("arrow-clockwise", ARROW_CLOCKWISE),
    ("arrow-counter-clockwise", ARROW_COUNTER_CLOCKWISE),
    ("arrow-left", ARROW_LEFT),
    ("arrow-line-up", ARROW_LINE_UP),
    ("arrow-right", ARROW_RIGHT),
    ("arrow-square-out", ARROW_SQUARE_OUT),
    ("arrow-u-up-left", ARROW_U_UP_LEFT),
    ("arrow-up", ARROW_UP),
    ("camera", CAMERA),
    ("caret-down", CARET_DOWN),
    ("caret-left", CARET_LEFT),
    ("caret-right", CARET_RIGHT),
    ("caret-up", CARET_UP),
    ("check", CHECK),
    ("check-circle", CHECK_CIRCLE),
    ("cloud", CLOUD),
    ("cloud-check", CLOUD_CHECK),
    ("cloud-check fill", CLOUD_CHECK_FILL),
    ("copy", COPY),
    ("copy-simple", COPY_SIMPLE),
    ("corners-in", CORNERS_IN),
    ("corners-out", CORNERS_OUT),
    ("crop", CROP),
    ("cube", CUBE),
    ("dots-three", DOTS_THREE),
    ("eye", EYE),
    ("file", FILE),
    ("file-x", FILE_X),
    ("film-strip", FILM_STRIP),
    ("flip-horizontal", FLIP_HORIZONTAL),
    ("flip-vertical", FLIP_VERTICAL),
    ("floppy-disk", FLOPPY_DISK),
    ("folder", FOLDER),
    ("folder-open", FOLDER_OPEN),
    ("frame-corners", FRAME_CORNERS),
    ("gear", GEAR),
    ("grid-four", GRID_FOUR),
    ("grid-nine", GRID_NINE),
    ("hard-drive", HARD_DRIVE),
    ("image", IMAGE),
    ("info", INFO),
    ("keyboard", KEYBOARD),
    ("list", LIST),
    ("lock", LOCK),
    ("magnifying-glass", MAGNIFYING_GLASS),
    ("magnifying-glass-minus", MAGNIFYING_GLASS_MINUS),
    ("magnifying-glass-plus", MAGNIFYING_GLASS_PLUS),
    ("minus", MINUS),
    ("music-note", MUSIC_NOTE),
    ("pause", PAUSE),
    ("pause fill", PAUSE_FILL),
    ("play", PLAY),
    ("play fill", PLAY_FILL),
    ("plugs", PLUGS),
    ("plus", PLUS),
    ("polygon", POLYGON),
    ("push-pin", PUSH_PIN),
    ("push-pin fill", PUSH_PIN_FILL),
    ("repeat", REPEAT),
    ("resize", RESIZE),
    ("ruler", RULER),
    ("skip-back", SKIP_BACK),
    ("skip-forward", SKIP_FORWARD),
    ("sliders-horizontal", SLIDERS_HORIZONTAL),
    ("slideshow", SLIDESHOW),
    ("speaker-high", SPEAKER_HIGH),
    ("speaker-slash", SPEAKER_SLASH),
    ("square", SQUARE),
    ("square-split-horizontal", SQUARE_SPLIT_HORIZONTAL),
    ("star", STAR),
    ("star fill", STAR_FILL),
    ("subtitles", SUBTITLES),
    ("sun", SUN),
    ("tag", TAG),
    ("trash", TRASH),
    ("warning", WARNING),
    ("wifi-slash", WIFI_SLASH),
    ("x", X),
    ("x-circle", X_CIRCLE),
];
