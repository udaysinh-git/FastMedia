//! The addresses of the services that speak S3.

use std::collections::BTreeMap;

/// What the user has to enter for the address of a service.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Missing(pub &'static str);

/// The region of a service where the user has entered none.
pub const USUAL_REGION: &str = "us-east-1";

/// The host of a service, or `None` for one with an address that the user types.
pub fn s3_host(
    provider: &str,
    options: &BTreeMap<String, String>,
) -> Result<Option<String>, Missing> {
    let given = |name: &'static str| {
        let value = options.get(name).map(|value| value.trim());
        value.filter(|value| !value.is_empty())
    };
    let region = given("region");
    let usual = region.unwrap_or(USUAL_REGION);
    let host = match provider {
        "r2" => {
            let account = given("account").ok_or(Missing("account"))?;
            format!("{account}.r2.cloudflarestorage.com")
        }
        "aws" => format!("s3.{usual}.amazonaws.com"),
        "b2" => format!("s3.{}.backblazeb2.com", region.ok_or(Missing("region"))?),
        "wasabi" => format!("s3.{usual}.wasabisys.com"),
        _ => return Ok(None),
    };
    Ok(Some(host.to_ascii_lowercase()))
}

/// The region that every request has to name.
pub fn s3_region(options: &BTreeMap<String, String>) -> &str {
    if options.get("provider").is_some_and(|name| name == "r2") {
        return "auto";
    }
    let region = options.get("region").map(|region| region.trim());
    region
        .filter(|region| !region.is_empty())
        .unwrap_or(USUAL_REGION)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_service_has_its_address() {
        let host = |provider: &str, options: &[(&str, &str)]| {
            let options = options.iter();
            let options = options.map(|(name, value)| ((*name).into(), (*value).into()));
            s3_host(provider, &options.collect())
        };
        let some = |host: &str| Ok(Some(host.to_owned()));
        assert_eq!(
            host("r2", &[("account", "ab12")]),
            some("ab12.r2.cloudflarestorage.com")
        );
        assert_eq!(host("r2", &[]), Err(Missing("account")));
        assert_eq!(host("aws", &[]), some("s3.us-east-1.amazonaws.com"));
        assert_eq!(
            host("aws", &[("region", " eu-west-1 ")]),
            some("s3.eu-west-1.amazonaws.com")
        );
        assert_eq!(host("b2", &[("region", "")]), Err(Missing("region")));
        assert_eq!(
            host("b2", &[("region", "us-west-004")]),
            some("s3.us-west-004.backblazeb2.com")
        );
        assert_eq!(host("wasabi", &[]), some("s3.us-east-1.wasabisys.com"));
        assert_eq!(host("", &[]), Ok(None));
    }

    #[test]
    fn a_region_is_always_known() {
        let region = |name: &str, value: &str| {
            let options = [(name.to_owned(), value.to_owned())].into();
            s3_region(&options).to_owned()
        };
        assert_eq!(region("provider", "r2"), "auto");
        assert_eq!(region("provider", "aws"), "us-east-1");
        assert_eq!(region("region", "eu-west-1"), "eu-west-1");
    }
}
