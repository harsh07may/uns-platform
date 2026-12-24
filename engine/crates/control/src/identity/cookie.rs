//! The session cookie: finding it in a request, and setting or clearing it.
//!
//! `HttpOnly` so no script on the page can read it, `SameSite=Strict` so no
//! other site can make the browser send it, `Secure` when the install is
//! served over TLS. Twelve hours, absolute.

pub const NAME: &str = "uns_session";
pub const LIFETIME_HOURS: i64 = 12;

use axum::http::{header, HeaderMap, HeaderValue};

/// The session secret from the `Cookie` header, if there is one. Matched by
/// exact name, so `uns_sessionX` is not mistaken for it.
pub fn session_from(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, value)| *name == NAME && !value.is_empty())
        .map(|(_, value)| value.to_string())
}

fn attributes(secure: bool) -> &'static str {
    if secure {
        "; HttpOnly; SameSite=Strict; Path=/; Secure"
    } else {
        "; HttpOnly; SameSite=Strict; Path=/"
    }
}

pub fn set(secret: &str, secure: bool) -> HeaderValue {
    let max_age = LIFETIME_HOURS * 3600;
    HeaderValue::from_str(&format!(
        "{NAME}={secret}; Max-Age={max_age}{}",
        attributes(secure)
    ))
    .expect("a base64url secret is a valid header value")
}

pub fn clear(secure: bool) -> HeaderValue {
    HeaderValue::from_str(&format!("{NAME}=; Max-Age=0{}", attributes(secure)))
        .expect("a valid header value")
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{header, HeaderMap, HeaderValue};

    fn with_cookie(v: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(header::COOKIE, HeaderValue::from_str(v).unwrap());
        h
    }

    #[test]
    fn the_session_is_found_among_other_cookies() {
        assert_eq!(
            session_from(&with_cookie("a=1; uns_session=abc; b=2")).as_deref(),
            Some("abc")
        );
        assert_eq!(
            session_from(&with_cookie("uns_session=abc")).as_deref(),
            Some("abc")
        );
        assert_eq!(session_from(&with_cookie("uns_sessionX=abc")), None);
        assert_eq!(session_from(&with_cookie("xuns_session=abc")), None);
        assert_eq!(session_from(&with_cookie("uns_session=")), None);
        assert_eq!(session_from(&HeaderMap::new()), None);
    }

    #[test]
    fn the_cookie_is_httponly_strict_and_secure_only_when_asked() {
        let plain = set("s3cret", false);
        let plain = plain.to_str().unwrap();
        assert!(plain.starts_with("uns_session=s3cret;"), "{plain}");
        for part in ["HttpOnly", "SameSite=Strict", "Path=/", "Max-Age=43200"] {
            assert!(plain.contains(part), "{part} missing from {plain}");
        }
        assert!(!plain.contains("Secure"), "{plain}");
        assert!(set("s3cret", true).to_str().unwrap().contains("; Secure"));
    }

    #[test]
    fn clearing_expires_the_cookie_with_the_same_attributes() {
        let c = clear(false);
        let c = c.to_str().unwrap();
        assert!(c.starts_with("uns_session=;"), "{c}");
        assert!(
            c.contains("Max-Age=0") && c.contains("HttpOnly") && c.contains("Path=/"),
            "{c}"
        );
    }
}
