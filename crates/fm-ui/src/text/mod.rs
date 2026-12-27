//! Texts of the interface from `locales/<language>/<area>.ftl`.
//!
//! M1.7 adds the lookup, the macro `t!` that checks ids while compiling, and the middle truncation
//! that keeps the extension of a file name.

/// The id of a message in the language files, such as `viewer-last-item`. Not a text to show.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct TextId(pub &'static str);
