//! MQTT 5 §4.7 topic filter matching, including the examples the spec gives.

use topic::filter_matches;

#[test]
fn a_filter_with_no_wildcard_matches_only_itself() {
    assert!(filter_matches(
        "sport/tennis/player1",
        "sport/tennis/player1"
    ));
    assert!(!filter_matches(
        "sport/tennis/player1",
        "sport/tennis/player2"
    ));
    assert!(!filter_matches("sport/tennis", "sport/tennis/player1"));
    assert!(!filter_matches("sport/tennis/player1", "sport/tennis"));
}

/// The spec's own examples for `#`.
#[test]
fn a_multilevel_wildcard_matches_the_rest_and_the_parent() {
    for topic in [
        "sport/tennis/player1",
        "sport/tennis/player1/ranking",
        "sport/tennis/player1/score/wimbledon",
    ] {
        assert!(filter_matches("sport/tennis/player1/#", topic), "{topic}");
    }
    assert!(filter_matches("sport/#", "sport/tennis/player1"));
    // "sport/#" also matches the singular "sport", since # includes the parent.
    assert!(filter_matches("sport/#", "sport"));
    assert!(filter_matches("#", "one/two/three"));
    assert!(filter_matches("#", "one"));
    assert!(!filter_matches("sport/#", "sports/tennis"));
}

/// A `#` that is not the last level is not a filter at all, and must not be
/// treated as one: a config carrying it would otherwise look reachable.
#[test]
fn a_multilevel_wildcard_must_be_the_last_level() {
    assert!(!filter_matches("sport/#/player1", "sport/tennis/player1"));
    assert!(!filter_matches("#/player1", "sport/player1"));
}

/// The spec's own examples for `+`.
#[test]
fn a_single_level_wildcard_matches_exactly_one_level() {
    assert!(filter_matches("sport/tennis/+", "sport/tennis/player1"));
    assert!(filter_matches("sport/tennis/+", "sport/tennis/player2"));
    assert!(!filter_matches(
        "sport/tennis/+",
        "sport/tennis/player1/ranking"
    ));
    assert!(!filter_matches("sport/+", "sport"));
    assert!(filter_matches("sport/+", "sport/"));
    assert!(filter_matches("+/+", "/finance"));
    assert!(filter_matches("/+", "/finance"));
    assert!(!filter_matches("+", "/finance"));
}

/// A wildcard at the first level does not reach the broker's own topics. A
/// check that got this wrong would call an attribute fed from `$SYS`
/// reachable through a subscription that will never deliver it.
#[test]
fn a_leading_wildcard_does_not_match_a_dollar_topic() {
    assert!(!filter_matches("#", "$SYS/broker/uptime"));
    assert!(!filter_matches("+/broker/uptime", "$SYS/broker/uptime"));
    assert!(filter_matches("$SYS/#", "$SYS/broker/uptime"));
    assert!(filter_matches("$SYS/+/uptime", "$SYS/broker/uptime"));
    // Only the first level is special: a $ deeper in is an ordinary level.
    assert!(filter_matches("plant/#", "plant/$odd/tag"));
    assert!(filter_matches("plant/+/tag", "plant/$odd/tag"));
}

#[test]
fn an_empty_level_is_a_level() {
    assert!(filter_matches("a//b", "a//b"));
    assert!(filter_matches("a/+/b", "a//b"));
    assert!(!filter_matches("a/b", "a//b"));
}
