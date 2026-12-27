//! Writes the constants of the icons in use from the list of the Phosphor font.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::fs;

use crate::gen_text::root;

const LIST: &str = "crates/fm-ui/assets/phosphor/icons.txt";
const FONT_LIST: &str = "crates/fm-ui/assets/phosphor/style.css";
const OUTPUT: &str = "crates/fm-ui/src/theme/icon.rs";

pub fn run() -> Result<(), String> {
    let root = root()?;
    let read = |path: &str| {
        fs::read_to_string(root.join(path)).map_err(|error| format!("cannot read {path}: {error}"))
    };
    let code = constants(&read(LIST)?, &code_points(&read(FONT_LIST)?))?;
    fs::write(root.join(OUTPUT), code)
        .map_err(|error| format!("cannot write {OUTPUT}: {error}"))?;
    println!("gen-icons: wrote {OUTPUT}");
    Ok(())
}

/// Names and code points of rules such as `.ph.ph-acorn:before { content: "\eb9a"; }`.
fn code_points(css: &str) -> BTreeMap<&str, &str> {
    css.split(".ph.ph-")
        .skip(1)
        .filter_map(|rule| {
            let (name, rest) = rule.split_once(":before")?;
            let (_, code) = rest.split_once("\"\\")?;
            let (code, _) = code.split_once('"')?;
            Some((name, code))
        })
        .collect()
}

fn constants(list: &str, codes: &BTreeMap<&str, &str>) -> Result<String, String> {
    let mut code = String::from(
        "//! The icons in use, from `assets/phosphor/icons.txt`. Written by `cargo xtask gen-icons`.\n\
         \nuse super::Icon;\n\n",
    );
    let mut names = Vec::new();
    for line in list.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (icon, fill) = match line.split_once(' ') {
            None => (line, false),
            Some((icon, "fill")) => (icon, true),
            Some((_, other)) => return Err(format!("{LIST}: unknown word {other} in {line}")),
        };
        let glyph = codes
            .get(icon)
            .ok_or_else(|| format!("{LIST}: the font has no icon {icon}"))?;
        let name = icon.replace('-', "_").to_uppercase();
        names.push((icon.to_owned(), name.clone()));
        let _ = writeln!(
            code,
            "pub const {name}: Icon = Icon::new('\\u{{{glyph}}}');"
        );
        if fill {
            names.push((format!("{icon} fill"), format!("{name}_FILL")));
            let _ = writeln!(
                code,
                "pub const {name}_FILL: Icon = Icon::filled('\\u{{{glyph}}}');"
            );
        }
    }
    code.push_str("\n/// Every constant with its name in the set.\n");
    code.push_str("pub const ALL: &[(&str, Icon)] = &[\n");
    for (icon, name) in names {
        let _ = writeln!(code, "    (\"{icon}\", {name}),");
    }
    code.push_str("];\n");
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CSS: &str = ".ph { font-family: \"Phosphor\"; }\n\
        .ph.ph-play:before {\n  content: \"\\e3d0\";\n}\n\
        .ph.ph-skip-back:before {\n  content: \"\\e5a4\";\n}\n";

    #[test]
    fn a_name_becomes_a_constant() {
        let codes = code_points(CSS);
        assert_eq!(codes.get("skip-back"), Some(&"e5a4"));
        let code = constants("# on states\nplay fill\nskip-back\n", &codes);
        let code = code.expect("both names are in the font");
        assert!(code.contains("pub const PLAY_FILL: Icon = Icon::filled('\\u{e3d0}');"));
        assert!(code.contains("pub const SKIP_BACK: Icon = Icon::new('\\u{e5a4}');"));
        assert!(!code.contains("SKIP_BACK_FILL"));
    }

    #[test]
    fn an_unknown_name_is_an_error() {
        assert!(constants("pley", &code_points(CSS)).is_err());
        assert!(constants("play bold", &code_points(CSS)).is_err());
    }
}
