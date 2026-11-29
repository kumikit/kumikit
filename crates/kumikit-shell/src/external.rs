//! Links a UI plugin opens outside the app (`ctx.ui.openExternal`, ADR 0039). The UI kernel
//! checks them and asks the user first; the shell checks them again, because the webview
//! is not trusted with what reaches the system's opener.

use tauri::Url;

/// Why a link is refused.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum LinkError {
    #[error("not a link: {0}")]
    Invalid(String),
    #[error("only https links, or http on this computer, can be opened")]
    Scheme,
    #[error("links with a user name or password are not opened")]
    Credentials,
}

/// Longest link opened, as in the UI kernel.
const MAX_LEN: usize = 8192;

/// The link to hand to the system's opener: `https` with a host, or `http` on `localhost`,
/// `127.0.0.1` or `[::1]`; never with credentials. Returned in its parsed, normalized form.
pub fn check(raw: &str) -> Result<String, LinkError> {
    if raw.len() > MAX_LEN {
        return Err(LinkError::Invalid("too long".to_owned()));
    }
    let url = Url::parse(raw).map_err(|e| LinkError::Invalid(e.to_string()))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(LinkError::Credentials);
    }
    let host = url.host_str().unwrap_or_default();
    let ok = match url.scheme() {
        "https" => !host.is_empty(),
        "http" => matches!(host, "localhost" | "127.0.0.1" | "[::1]"),
        _ => false,
    };
    if ok {
        Ok(url.into())
    } else {
        Err(LinkError::Scheme)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_https_and_loopback_http_only() {
        assert_eq!(
            check("https://github.com/a/b/pull/1").as_deref(),
            Ok("https://github.com/a/b/pull/1")
        );
        for ok in [
            "http://localhost:5173/",
            "http://127.0.0.1:8080/x",
            "http://[::1]:3000/",
        ] {
            assert!(check(ok).is_ok(), "{ok}");
        }
        for bad in [
            "http://github.com/",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "kumikit-plugin://x/y",
            "data:text/html,hi",
            "mailto:a@b.c",
            "ssh://host",
        ] {
            assert_eq!(check(bad), Err(LinkError::Scheme), "{bad}");
        }
        assert_eq!(
            check("https://user:pw@github.com/"),
            Err(LinkError::Credentials)
        );
        assert!(matches!(check("not a url"), Err(LinkError::Invalid(_))));
        let long = format!("https://e.com/{}", "a".repeat(MAX_LEN));
        assert!(matches!(check(&long), Err(LinkError::Invalid(_))));
    }
}
