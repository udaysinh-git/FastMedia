//! Reads the parts of a certificate that a person can compare. The checks of a certificate are the
//! work of rustls, so a mistake in here can only show a wrong text.

use fm_core::Certificate;

/// The longest text that is worth showing.
const LONGEST: usize = 200;
const COMMON_NAME: &[u8] = &[0x55, 0x04, 0x03];
const ORGANIZATION: &[u8] = &[0x55, 0x04, 0x0A];
const OTHER_NAMES: &[u8] = &[0x55, 0x1D, 0x11];

/// Values in DER, one after the other.
#[derive(Clone, Copy)]
struct Values<'a>(&'a [u8]);

struct Value<'a> {
    tag: u8,
    content: &'a [u8],
    /// With tag and length.
    whole: &'a [u8],
}

impl<'a> Value<'a> {
    fn inside(&self) -> Values<'a> {
        Values(self.content)
    }
}

impl<'a> Iterator for Values<'a> {
    type Item = Value<'a>;

    /// Ends at the first one that is broken.
    fn next(&mut self) -> Option<Value<'a>> {
        let (tag, short) = (*self.0.first()?, *self.0.get(1)?);
        let (start, len) = if short < 0x80 {
            (2, usize::from(short))
        } else {
            let count = usize::from(short & 0x7F);
            let bytes = self
                .0
                .get(2..2 + count)
                .filter(|_| (1..=4).contains(&count))?;
            let len = bytes
                .iter()
                .fold(0, |len, byte| len << 8 | usize::from(*byte));
            (2 + count, len)
        };
        let end = start.checked_add(len)?;
        let value = Value {
            tag,
            content: self.0.get(start..end)?,
            whole: self.0.get(..end)?,
        };
        self.0 = self.0.get(end..)?;
        Some(value)
    }
}

struct Parts<'a> {
    issuer: Value<'a>,
    validity: Value<'a>,
    subject: Value<'a>,
    key: Value<'a>,
    rest: Values<'a>,
}

fn parts(certificate: &[u8]) -> Option<Parts<'_>> {
    let signed = Values(certificate).next()?.inside().next()?;
    let mut fields = signed.inside();
    // The version, which old certificates leave out, and the serial number.
    if fields.next()?.tag == 0xA0 {
        fields.next()?;
    }
    let _algorithm = fields.next()?;
    Some(Parts {
        issuer: fields.next()?,
        validity: fields.next()?,
        subject: fields.next()?,
        key: fields.next()?,
        rest: fields,
    })
}

/// The public key with its algorithm, in DER.
pub(crate) fn public_key(certificate: &[u8]) -> Option<&[u8]> {
    Some(parts(certificate)?.key.whole)
}

/// `now` in seconds since 1970.
pub(crate) fn describe(certificate: &[u8], now: i64) -> Certificate {
    let Some(parts) = parts(certificate) else {
        return Certificate::default();
    };
    let mut times = parts.validity.inside().map(|value| digits(&value));
    let from = times.next().flatten().unwrap_or_default();
    let until = times.next().flatten().unwrap_or_default();
    let day = |time: &str| match time.get(..8) {
        Some(day) => format!("{}-{}-{}", &day[..4], &day[4..6], &day[6..]),
        None => String::new(),
    };
    let now = clock(now);
    Certificate {
        subject: name(&parts.subject),
        issuer: name(&parts.issuer),
        hosts: hosts(parts.rest).unwrap_or_default(),
        from: day(&from),
        until: day(&until),
        is_outdated: !from.is_empty() && now < from || !until.is_empty() && until < now,
    }
}

/// `YYYYMMDDHHMMSS`, which sorts by time.
fn digits(time: &Value<'_>) -> Option<String> {
    let text = str::from_utf8(time.content).ok()?;
    let text = text.strip_suffix('Z')?;
    let is_plain = text.bytes().all(|byte| byte.is_ascii_digit());
    match (time.tag, text.len()) {
        (0x17, 12) if is_plain => {
            let century = if text < "50" { "20" } else { "19" };
            Some(format!("{century}{text}"))
        }
        (0x18, 14) if is_plain => Some(text.to_owned()),
        _ => None,
    }
}

/// Seconds since 1970 in the same form.
fn clock(seconds: i64) -> String {
    let (days, rest) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    // Days since the 1st of March of the year 0, in eras of 400 years.
    let days = days + 719_468;
    let (era, day) = (days.div_euclid(146_097), days.rem_euclid(146_097));
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    let year = year + era * 400 + next;
    let (hour, minute, second) = (rest / 3_600, rest / 60 % 60, rest % 60);
    format!("{year:04}{month:02}{day:02}{hour:02}{minute:02}{second:02}")
}

/// `nas.local (My home)`: the common name and the organization.
fn name(name: &Value<'_>) -> String {
    let find = |wanted: &[u8]| {
        let mut all = name.inside().flat_map(|set| set.inside());
        all.find_map(|pair| {
            let mut pair = pair.inside();
            (pair.next()?.content == wanted).then(|| text(&pair.next()?))?
        })
    };
    match (find(COMMON_NAME), find(ORGANIZATION)) {
        (Some(name), Some(of)) if name != of => format!("{name} ({of})"),
        (Some(name), _) | (None, Some(name)) => name,
        (None, None) => String::new(),
    }
}

fn text(value: &Value<'_>) -> Option<String> {
    let text = if value.tag == 0x1E {
        let (units, _) = value.content.as_chunks::<2>();
        let units: Vec<u16> = units.iter().map(|pair| u16::from_be_bytes(*pair)).collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(value.content).into_owned()
    };
    // The server has written it, and it must not play with the dialog.
    let text: String = text
        .chars()
        .filter(|c| !c.is_control())
        .take(LONGEST)
        .collect();
    (!text.is_empty()).then_some(text)
}

/// The names and addresses for which it was made.
fn hosts(mut rest: Values<'_>) -> Option<Vec<String>> {
    let extensions = rest.find(|value| value.tag == 0xA3)?;
    let mut extensions = extensions.inside().next()?.inside();
    let names = extensions.find_map(|extension| {
        let mut fields = extension.inside();
        (fields.next()?.content == OTHER_NAMES).then(|| fields.last())?
    })?;
    let names = names.inside().next()?.inside();
    let host = |value: Value<'_>| match (value.tag, value.content) {
        (0x82, _) => text(&value),
        (0x87, [a, b, c, d]) => Some(format!("{a}.{b}.{c}.{d}")),
        (0x87, content) => {
            let content: [u8; 16] = content.try_into().ok()?;
            Some(std::net::Ipv6Addr::from(content).to_string())
        }
        _ => None,
    };
    Some(names.filter_map(host).take(20).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `openssl req -x509 -newkey ed25519 -days 3650 -subj "/O=Home/CN=nas.test" -addext
    /// "subjectAltName=DNS:nas.test,IP:192.0.2.5,IP:::1"`, without its key.
    const SAMPLE: &[u8] = include_bytes!("../tests/nas.der");

    #[test]
    fn a_certificate_is_described() {
        let about = describe(SAMPLE, 1_800_000_000);
        assert_eq!(about.subject, "nas.test (Home)");
        assert_eq!(about.issuer, about.subject);
        assert_eq!(about.hosts, ["nas.test", "192.0.2.5", "::1"]);
        assert!(!about.is_outdated);
        assert_eq!((about.from.len(), about.until.len()), (10, 10));
        assert!(about.from < about.until);
        assert!(describe(SAMPLE, 0).is_outdated);
        assert!(describe(SAMPLE, 4_000_000_000).is_outdated);
        // An Ed25519 key has 32 bytes behind 12 that name its kind.
        assert_eq!(public_key(SAMPLE).map(<[u8]>::len), Some(44));
    }

    #[test]
    fn a_broken_certificate_does_no_harm() {
        for len in 0..SAMPLE.len() {
            describe(&SAMPLE[..len], 0);
        }
        let mut broken = SAMPLE.to_vec();
        for at in 0..broken.len() {
            broken[at] ^= 0xFF;
            describe(&broken, 0);
            broken[at] ^= 0xFF;
        }
    }

    #[test]
    fn the_clock_knows_the_calendar() {
        assert_eq!(clock(0), "19700101000000");
        assert_eq!(clock(951_782_399), "20000228235959");
        assert_eq!(clock(951_782_400), "20000229000000");
        assert_eq!(clock(1_709_251_199), "20240229235959");
    }
}
