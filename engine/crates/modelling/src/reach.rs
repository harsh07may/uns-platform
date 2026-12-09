//! Will this model receive anything, and may the engine publish it?
//!
//! `validate` answers whether a model is coherent in itself. This answers
//! whether it is coherent with the rest of the stack, which is the question a
//! person authoring a line in a UI cannot answer by reading their own form.
//! Three ways an attribute silently receives nothing, all of them invisible
//! until someone notices a tile that never updates:
//!
//! - the gateway it names has no configuration, or that configuration has no
//!   such source;
//! - the source exists but does not collect that tag, so the raw topic the
//!   router waits for is never published;
//! - the model's root is outside what the broker's ACL lets the engine publish
//!   to, so the values are computed and then refused.
//!
//! **These warn.** Authoring a line before its gateway is configured is
//! ordinary, and the engine marks an attribute with no readings stale rather
//! than failing. The shipped `water-treatment` fixture names a gateway that
//! exists nowhere in the stack, and refusing it would make it undeployable.
//! The one finding that refuses is a topic collision with another line's
//! active model, because two models publishing to one topic corrupts data
//! rather than merely producing none: each keeps its own `seq`, the
//! historian's dedup index drops whichever lands second, and the retained
//! state topic flaps between two models' values.
//!
//! It lives here rather than in the control API so that "the API accepted it"
//! and "the engine will run it" are answered by one piece of code, the same
//! reason `validate` is called and never reimplemented.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::model::{published_paths, Model};

/// Gateway configurations as the broker retains them, keyed by gateway id.
///
/// Untyped on purpose, the same as `control::cache`: a protocol this build has
/// never heard of must not make a configuration unreadable. Only the handful
/// of fields this check needs are looked up by name, and an unrecognised
/// protocol produces [`Finding::ProtocolUnknown`] rather than a false claim
/// that the tag is not collected.
pub type Configs = BTreeMap<String, Value>;

/// Something worth telling the person who is writing this model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Finding {
    /// No gateway of that id has published a desired configuration.
    GatewayNotConfigured { attr: u32, gateway: String },
    /// A configuration is retained for that gateway, but declares a different
    /// `gateway_id`, and `config::Validate` refuses the whole document on that
    /// ground -- so the gateway is running nothing, not merely missing a tag.
    GatewayIdMismatch {
        attr: u32,
        gateway: String,
        declared: String,
    },
    /// The gateway is configured, but collects from no such source.
    SourceNotConfigured {
        attr: u32,
        gateway: String,
        source: String,
    },
    /// The source exists and does not collect this tag, so the attribute's
    /// `raw_topic` will never be published.
    TagNotCollected {
        attr: u32,
        gateway: String,
        source: String,
        raw_topic: String,
    },
    /// The source's protocol is not one this build knows, so whether the tag
    /// is collected cannot be judged here. Said out loud rather than passed
    /// over: silence would read as "reachable".
    ProtocolUnknown {
        attr: u32,
        gateway: String,
        source: String,
        protocol: String,
    },
    /// The root is outside every prefix the engine may publish to. The model
    /// would run, compute, and have every publish refused by the broker.
    RootNotWritable { root: String, writable: Vec<String> },
    /// Another line's active model already publishes this topic. The only
    /// finding that refuses.
    TopicCollision {
        path: String,
        revision: String,
        root: String,
    },
}

impl Finding {
    /// Whether this finding must block the write rather than warn.
    pub fn refuses(&self) -> bool {
        matches!(self, Finding::TopicCollision { .. })
    }
}

/// Checks one model against the stack it would run in.
///
/// `active` is every other active model — the collision check skips the
/// candidate's own root, because activating a draft retires that root's
/// current revision in the same transaction, so the two never run together.
/// `writable` is the list of topic prefixes the broker's ACL grants the
/// engine; an empty list disables that check rather than condemning every
/// root, since "no prefixes configured" means unknown, not forbidden.
pub fn check(
    model: &Model,
    active: &[Model],
    configs: &Configs,
    writable: &[String],
) -> Vec<Finding> {
    let mut findings = Vec::new();

    for a in &model.attributes {
        let Some(config) = configs.get(&a.gateway) else {
            findings.push(Finding::GatewayNotConfigured {
                attr: a.id.0,
                gateway: a.gateway.clone(),
            });
            continue;
        };
        // The gateway refuses a document that is not addressed to it
        // (`gateway/internal/config.Validate`), so a mismatch here means it
        // is collecting nothing at all.
        let declared = config
            .get("gateway_id")
            .and_then(Value::as_str)
            .unwrap_or("");
        if declared != a.gateway {
            findings.push(Finding::GatewayIdMismatch {
                attr: a.id.0,
                gateway: a.gateway.clone(),
                declared: declared.to_string(),
            });
            continue;
        }
        let Some(source) = source_of(config, &a.source) else {
            findings.push(Finding::SourceNotConfigured {
                attr: a.id.0,
                gateway: a.gateway.clone(),
                source: a.source.clone(),
            });
            continue;
        };
        match collects(source, &a.gateway, &a.source, &a.raw_topic) {
            Collects::Yes => {}
            Collects::No => findings.push(Finding::TagNotCollected {
                attr: a.id.0,
                gateway: a.gateway.clone(),
                source: a.source.clone(),
                raw_topic: a.raw_topic.clone(),
            }),
            Collects::CannotTell { protocol } => findings.push(Finding::ProtocolUnknown {
                attr: a.id.0,
                gateway: a.gateway.clone(),
                source: a.source.clone(),
                protocol,
            }),
        }
    }

    if !writable.is_empty() && !writable.iter().any(|p| under(&model.root, p)) {
        findings.push(Finding::RootNotWritable {
            root: model.root.clone(),
            writable: writable.to_vec(),
        });
    }

    let mine = published_paths(model);
    for other in active {
        if other.root == model.root {
            continue;
        }
        for path in published_paths(other) {
            if mine.contains(&path) {
                findings.push(Finding::TopicCollision {
                    path,
                    revision: other.revision.clone(),
                    root: other.root.clone(),
                });
            }
        }
    }

    findings
}

/// Is `path` at or under the topic prefix `prefix`?
///
/// Level by level, not by string: `demo` must not cover `demonstration`, which
/// a bare `starts_with` would allow and the broker would not.
fn under(path: &str, prefix: &str) -> bool {
    let prefix = prefix.trim_end_matches('/');
    path == prefix || path.starts_with(&format!("{prefix}/"))
}

fn source_of<'a>(config: &'a Value, source_id: &str) -> Option<&'a Value> {
    config
        .get("sources")?
        .as_array()?
        .iter()
        .find(|s| s.get("source_id").and_then(Value::as_str) == Some(source_id))
}

enum Collects {
    Yes,
    No,
    CannotTell { protocol: String },
}

/// Does this source publish `raw_topic`?
///
/// Each protocol names its points differently and the gateway puts whichever
/// it is through the same encoder, so the comparison is made on the finished
/// topic: that way it also catches an attribute whose `raw_topic` is escaped
/// by hand and escaped wrongly, which is the failure this whole check exists
/// for.
fn collects(source: &Value, gateway: &str, source_id: &str, raw_topic: &str) -> Collects {
    let protocol = source.get("protocol").and_then(Value::as_str).unwrap_or("");
    let built = |node: &str| topic::raw_topic(gateway, source_id, node);
    match protocol {
        "opcua" => {
            let tags = source
                .get("opcua")
                .and_then(|s| s.get("tags"))
                .and_then(Value::as_array);
            let Some(tags) = tags else {
                return Collects::No;
            };
            if tags
                .iter()
                .filter_map(Value::as_str)
                .any(|node| built(node) == raw_topic)
            {
                Collects::Yes
            } else {
                Collects::No
            }
        }
        "modbus_tcp" => {
            // The Modbus driver names a point by its tag's `name`, not by its
            // register address, so that a register that moves keeps its topic.
            let tags = source
                .get("modbus_tcp")
                .and_then(|s| s.get("tags"))
                .and_then(Value::as_array);
            let Some(tags) = tags else {
                return Collects::No;
            };
            if tags
                .iter()
                .filter_map(|t| t.get("name").and_then(Value::as_str))
                .any(|name| built(name) == raw_topic)
            {
                Collects::Yes
            } else {
                Collects::No
            }
        }
        "mqtt" => {
            // An ingest source has no tag list: it names a filter, and the
            // topic it republishes under is the foreign topic it observed. So
            // the most that can be said in advance is whether the filter could
            // ever deliver this one. A tag inside the filter is reported as
            // reachable even though nothing may ever publish it -- a false
            // "unreachable" would be worse, because it would warn about every
            // correctly configured ingest attribute.
            let Some(filter) = source
                .get("mqtt")
                .and_then(|s| s.get("topic_filter"))
                .and_then(Value::as_str)
            else {
                return Collects::No;
            };
            let Some(level) = raw_topic.strip_prefix(&format!("raw/{gateway}/{source_id}/")) else {
                return Collects::No;
            };
            match topic::decode_node_id(level) {
                // A level that does not decode was not written by the gateway,
                // so no observed topic can equal it.
                Err(_) => Collects::No,
                Ok(observed) if topic::filter_matches(filter, &observed) => Collects::Yes,
                Ok(_) => Collects::No,
            }
        }
        other => Collects::CannotTell {
            protocol: other.to_string(),
        },
    }
}
