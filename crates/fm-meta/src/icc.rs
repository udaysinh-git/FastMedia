/// The name of an ICC profile, such as `Display P3`.
pub fn profile_name(profile: &[u8]) -> Option<String> {
    let long = |bytes: &[u8], at: usize| {
        let bytes = bytes.get(at..at + 4)?.try_into().ok()?;
        Some(u32::from_be_bytes(bytes) as usize)
    };
    let count = long(profile, 128)?.min(200);
    let entry = (0..count)
        .filter_map(|index| profile.get(132 + index * 12..144 + index * 12))
        .find(|entry| entry.starts_with(b"desc"))?;
    let start = long(entry, 4)?;
    let tag = profile.get(start..start.checked_add(long(entry, 8)?)?)?;
    let name = match tag.get(..4)? {
        // Version 2: a length and plain text.
        b"desc" => {
            let text = tag.get(12..12 + long(tag, 8)?.min(256))?;
            String::from_utf8_lossy(text).into_owned()
        }
        // Version 4: a list of languages. The first one is mostly English.
        b"mluc" => {
            let (len, at) = (long(tag, 20)?.min(512), long(tag, 24)?);
            let text = tag.get(at..at.checked_add(len)?)?;
            let (units, _) = text.as_chunks::<2>();
            let units = units.iter().map(|unit| u16::from_be_bytes(*unit));
            char::decode_utf16(units).filter_map(Result::ok).collect()
        }
        _ => return None,
    };
    let name = name.trim_matches(|c: char| c.is_control() || c.is_whitespace());
    (!name.is_empty()).then(|| name.to_owned())
}
