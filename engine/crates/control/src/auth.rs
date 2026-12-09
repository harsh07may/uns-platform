//! Bearer token checking.
//!
//! Separated from the router so the comparison itself can be tested, because
//! the comparison is the part with a way to be wrong.

/// Whether an `Authorization` header carries the expected bearer token.
///
/// The comparison is constant-time over the whole token. A `==` on a secret
/// returns at the first differing byte, and the time it takes is a
/// measurement of how many leading bytes were right -- which is a token
/// recoverable one byte at a time. The volume needed makes it impractical over
/// a network, but writing the careful version costs nothing and removes the
/// question.
pub fn bearer_ok(header: Option<&str>, expected: &str) -> bool {
    // An empty configured token means the service was started without one.
    // Refusing everything is the only safe reading: the alternative is a read
    // API that serves a plant's data to anyone who asks, to whoever finds the
    // port, because an environment variable was unset.
    if expected.is_empty() {
        return false;
    }
    let Some(h) = header else { return false };
    let Some(given) = h.strip_prefix("Bearer ") else {
        return false;
    };
    constant_time_eq(given.as_bytes(), expected.as_bytes())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_right_token_passes_and_everything_else_does_not() {
        assert!(bearer_ok(Some("Bearer s3cret"), "s3cret"));

        for wrong in [
            "Bearer s3cre",   // prefix
            "Bearer s3cret ", // trailing space
            "Bearer s3cretX", // extension
            "Bearer S3CRET",  // case
            "bearer s3cret",  // lowercase scheme
            "Basic s3cret",   // wrong scheme
            "s3cret",         // no scheme
            "Bearer ",        // empty token
            "",
        ] {
            assert!(
                !bearer_ok(Some(wrong), "s3cret"),
                "{wrong:?} was accepted as the token s3cret"
            );
        }
        assert!(!bearer_ok(None, "s3cret"), "a missing header was accepted");
    }

    /// Starting without a token must not mean starting without a lock. This
    /// is the difference between a service that refuses everyone and one that
    /// serves a plant's data to the whole network because a variable was unset.
    #[test]
    fn an_unset_token_refuses_every_request_including_an_empty_one() {
        for header in [Some("Bearer "), Some("Bearer anything"), Some(""), None] {
            assert!(
                !bearer_ok(header, ""),
                "{header:?} was accepted while no token was configured"
            );
        }
    }
}
