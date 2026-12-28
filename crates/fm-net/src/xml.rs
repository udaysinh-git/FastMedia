//! As much XML as the answers of WebDAV and S3 servers have: elements with text. Attributes,
//! namespaces and document types are read over, and nothing is ever loaded from elsewhere.

/// Elements inside each other. An answer needs six.
const DEPTH: usize = 64;

#[derive(Debug, Default)]
pub(crate) struct Node {
    /// Without the prefix of its namespace.
    pub name: String,
    pub text: String,
    pub children: Vec<Node>,
}

impl Node {
    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> {
        self.children.iter().filter(move |child| child.name == name)
    }

    pub fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|child| child.name == name)
    }

    pub fn text_of(&self, name: &str) -> Option<&str> {
        self.child(name).map(|child| child.text.trim())
    }
}

/// The outermost element. `None` when the text is something else.
pub(crate) fn parse(text: &str) -> Option<Node> {
    let mut open: Vec<Node> = Vec::new();
    let mut rest = text.trim_start_matches('\u{feff}');
    loop {
        let at = rest.find('<')?;
        if let Some(node) = open.last_mut() {
            node.text.push_str(&unescape(&rest[..at]));
        }
        rest = &rest[at + 1..];
        if let Some(inside) = rest.strip_prefix("![CDATA[") {
            let (text, after) = inside.split_once("]]>")?;
            open.last_mut()?.text.push_str(text);
            rest = after;
        } else if let Some(inside) = rest.strip_prefix("!--") {
            rest = inside.split_once("-->")?.1;
        } else if rest.starts_with(['?', '!']) {
            rest = rest.split_once('>')?.1;
        } else {
            let end = end_of_tag(rest)?;
            let (tag, after) = (&rest[..end], &rest[end + 1..]);
            rest = after;
            if let Some(name) = tag.strip_prefix('/') {
                let node = open.pop()?;
                if node.name != local(name.trim()) {
                    return None;
                }
                match open.last_mut() {
                    Some(parent) => parent.children.push(node),
                    None => return Some(node),
                }
                continue;
            }
            let (tag, is_empty) = match tag.strip_suffix('/') {
                Some(tag) => (tag, true),
                None => (tag, false),
            };
            let name = tag.split_whitespace().next()?;
            let node = Node {
                name: local(name).to_owned(),
                ..Node::default()
            };
            if !is_empty {
                if open.len() == DEPTH {
                    return None;
                }
                open.push(node);
            } else if let Some(parent) = open.last_mut() {
                parent.children.push(node);
            } else {
                return Some(node);
            }
        }
    }
}

fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

/// A `>` in a value between quotes does not end it.
fn end_of_tag(text: &str) -> Option<usize> {
    let mut quote = None;
    for (at, byte) in text.bytes().enumerate() {
        match (quote, byte) {
            (None, b'>') => return Some(at),
            (None, b'"' | b'\'') => quote = Some(byte),
            (Some(open), byte) if byte == open => quote = None,
            _ => {}
        }
    }
    None
}

fn unescape(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        plain.push_str(&rest[..at]);
        rest = &rest[at..];
        let found = rest.find(';').filter(|end| *end <= 10).and_then(|end| {
            let name = &rest[1..end];
            let c = match name {
                "lt" => '<',
                "gt" => '>',
                "amp" => '&',
                "quot" => '"',
                "apos" => '\'',
                name => {
                    let number = name.strip_prefix('#')?;
                    let code = match number.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => number.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            };
            Some((c, end))
        });
        match found {
            Some((c, end)) => {
                plain.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                plain.push('&');
                rest = &rest[1..];
            }
        }
    }
    plain.push_str(rest);
    plain
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elements_have_text_and_children() {
        let text = "<?xml version=\"1.0\"?>\n<!-- a > b -->\n<D:multistatus xmlns:D=\"DAV:\">\
            <D:response a='x>y'><D:href>/a%20b/&amp;&#x41;&#66;&foo;</D:href><D:collection/>\
            </D:response><response><![CDATA[<raw>]]></response></D:multistatus>";
        let root = parse(text).unwrap();
        assert_eq!(root.name, "multistatus");
        let first = root.child("response").unwrap();
        assert_eq!(first.text_of("href"), Some("/a%20b/&AB&foo;"));
        assert!(first.child("collection").is_some());
        assert_eq!(root.all("response").nth(1).unwrap().text, "<raw>");
    }

    #[test]
    fn broken_text_is_refused() {
        for text in ["", "no", "<a>", "<a></b>", "</a>", "<a", "<a><b></a></b>"] {
            assert!(parse(text).is_none(), "{text}");
        }
        assert!(parse(&"<a>".repeat(100_000)).is_none());
    }
}
