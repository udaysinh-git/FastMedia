//! What went wrong with a server, in the words of the user and with something to try.

use fm_core::{Cause, VfsError, VfsErrorKind};
use fm_ui::t;

/// What an error of a server means for the user.
pub(crate) fn explain(error: &VfsError) -> String {
    if let Some(cause) = Cause::of(error) {
        return match cause {
            Cause::NameNotFound => t!("places-error-name"),
            Cause::Refused => t!("places-error-refused"),
            Cause::NoAnswer => t!("places-error-no-answer"),
            Cause::NeedsHttps { .. } => t!("places-error-needs-https"),
            Cause::NoHttps => t!("places-error-no-https"),
            Cause::Tls => t!("places-error-tls"),
            Cause::Certificate => t!("places-error-certificate"),
            Cause::NotHttp => t!("places-error-not-http"),
            Cause::NotCopyparty => t!("places-error-not-copyparty"),
            Cause::NotWebdav => t!("places-error-not-webdav"),
            Cause::NotSsh => t!("places-error-not-ssh"),
            Cause::NotSmb => t!("places-error-not-smb"),
            Cause::Archive => t!("places-error-archive"),
            Cause::NoRclone => t!("places-error-no-rclone"),
            Cause::NotFtp => t!("places-error-not-ftp"),
            Cause::NoFtps => t!("places-error-no-ftps"),
            Cause::NotS3 => t!("places-error-not-s3"),
            Cause::WrongAccessKey => t!("places-error-access-key"),
            Cause::WrongSecretKey => t!("places-error-secret-key"),
            Cause::WrongRegion => t!("places-error-region"),
            Cause::WrongClock => t!("places-error-clock"),
            Cause::NoBucket => t!("places-error-no-bucket"),
            Cause::BucketNeeded => t!("places-error-bucket-needed"),
            Cause::Elsewhere(host) => t!("places-error-elsewhere", host = host.as_str()),
            Cause::Banned => t!("places-error-banned"),
            Cause::NothingToRead => t!("places-error-nothing"),
            Cause::KeyFile => t!("places-error-key-file"),
            Cause::SavedServers => t!("places-error-list"),
            Cause::Said(text) => t!("places-error-said", text = text.as_str()),
            _ => t!("places-error-offline"),
        };
    }
    match &error.kind {
        VfsErrorKind::AuthNeeded => t!("places-error-login"),
        VfsErrorKind::AuthFailed => t!("places-error-password"),
        VfsErrorKind::TrustNeeded(_) => t!("places-error-trust"),
        VfsErrorKind::TrustChanged(_) => t!("places-error-changed"),
        VfsErrorKind::Offline => t!("places-error-offline"),
        VfsErrorKind::TimedOut => t!("places-error-time"),
        VfsErrorKind::ConnectionLost => t!("places-error-lost"),
        VfsErrorKind::NotFound | VfsErrorKind::NotAFolder => t!("places-error-folder"),
        VfsErrorKind::PermissionDenied => t!("places-error-permission"),
        VfsErrorKind::Unsupported => t!("places-error-unsupported"),
        VfsErrorKind::Protocol => t!("places-error-protocol"),
        VfsErrorKind::RateLimited { .. } | VfsErrorKind::Busy => t!("places-error-busy"),
        VfsErrorKind::ServerError(status) => {
            t!("places-error-server", status = i64::from(*status))
        }
        VfsErrorKind::NameNotAllowed => t!("places-error-address"),
        VfsErrorKind::Cancelled => t!("places-error-cancelled"),
        _ => t!("places-error-other"),
    }
}

/// What the user can try, if there is anything. The words of the libraries are only in the log.
pub(crate) fn reason(error: &VfsError) -> Option<String> {
    if let Some(cause) = Cause::of(error) {
        return Some(match cause {
            Cause::Said(_) => return None,
            Cause::NameNotFound => t!("places-try-name"),
            Cause::Refused => t!("places-try-refused"),
            Cause::NeedsHttps { port } => t!("places-try-https", port = port.to_string()),
            Cause::NoHttps => t!("places-try-no-https"),
            Cause::Tls | Cause::Certificate => t!("places-try-tls"),
            Cause::NotHttp | Cause::NotCopyparty => t!("places-try-not-copyparty"),
            Cause::NotWebdav => t!("places-try-not-webdav"),
            Cause::NotSsh => t!("places-try-not-ssh"),
            Cause::NotSmb => t!("places-try-not-smb"),
            Cause::Archive => t!("places-try-archive"),
            Cause::NoRclone => t!("places-try-no-rclone"),
            Cause::NotFtp => t!("places-try-not-ftp"),
            Cause::NoFtps => t!("places-try-no-ftps"),
            Cause::NotS3 => t!("places-try-not-s3"),
            Cause::WrongAccessKey => t!("places-try-access-key"),
            Cause::WrongSecretKey => t!("places-try-secret-key"),
            Cause::WrongRegion => t!("places-try-region"),
            Cause::WrongClock => t!("places-try-clock"),
            Cause::NoBucket => t!("places-try-no-bucket"),
            Cause::BucketNeeded => t!("places-try-bucket-needed"),
            Cause::Elsewhere(_) => t!("places-try-elsewhere"),
            Cause::Banned => t!("places-try-banned"),
            Cause::NothingToRead => t!("places-try-nothing"),
            Cause::KeyFile => t!("places-try-key-file"),
            Cause::SavedServers => t!("places-try-list"),
            _ => t!("places-try-offline"),
        });
    }
    if let Some(source) = &error.source {
        tracing::info!(kind = ?error.kind, %source, "a server cannot be used");
    }
    Some(match &error.kind {
        VfsErrorKind::AuthFailed => t!("places-try-password"),
        VfsErrorKind::TrustNeeded(_) => t!("places-try-trust"),
        VfsErrorKind::TrustChanged(_) => t!("places-try-changed"),
        VfsErrorKind::Offline => t!("places-try-offline"),
        VfsErrorKind::TimedOut | VfsErrorKind::ConnectionLost => t!("places-try-again"),
        VfsErrorKind::NotFound | VfsErrorKind::NotAFolder => t!("places-try-folder"),
        VfsErrorKind::PermissionDenied => t!("places-try-permission"),
        VfsErrorKind::Protocol => t!("places-try-protocol"),
        VfsErrorKind::ServerError(_) => t!("places-try-server"),
        VfsErrorKind::RateLimited { .. } | VfsErrorKind::Busy => t!("places-try-again"),
        VfsErrorKind::NameNotAllowed => t!("places-try-address"),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_failure_has_plain_words() {
        let causes = [
            Cause::NameNotFound,
            Cause::Refused,
            Cause::Unreachable,
            Cause::NoAnswer,
            Cause::NeedsHttps { port: 443 },
            Cause::NoHttps,
            Cause::Tls,
            Cause::NotHttp,
            Cause::NotCopyparty,
            Cause::NotWebdav,
            Cause::NotSsh,
            Cause::NotSmb,
            Cause::Archive,
            Cause::NoRclone,
            Cause::NotFtp,
            Cause::NoFtps,
            Cause::NotS3,
            Cause::WrongAccessKey,
            Cause::WrongSecretKey,
            Cause::WrongRegion,
            Cause::WrongClock,
            Cause::NoBucket,
            Cause::BucketNeeded,
            Cause::Elsewhere("login.example".into()),
            Cause::Banned,
            Cause::NothingToRead,
            Cause::KeyFile,
        ];
        for cause in causes {
            let raw = cause.to_string();
            let error = cause.error(VfsErrorKind::Protocol);
            let text = explain(&error);
            assert!(!text.contains(&raw), "{text}");
            assert!(reason(&error).is_some(), "{text} says nothing to try");
        }
        // The words of a library stay out of the window.
        let error = VfsError {
            source: Some("os error 10061".into()),
            ..VfsErrorKind::ConnectionLost.into()
        };
        assert!(!explain(&error).contains("10061"));
        assert!(reason(&error).is_some_and(|text| !text.contains("10061")));
    }
}
