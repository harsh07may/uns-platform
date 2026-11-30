//! Scenario files: the tags a test server serves and how their values move.

use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use std::collections::BTreeSet;
use std::path::Path;

/// The OPC UA built-in types a scenario can declare. The names match the raw
/// envelope's `type` enum, so a drill can compare what it stored against what
/// the scenario asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum TagType {
    Boolean,
    SByte,
    Byte,
    Int16,
    UInt16,
    Int32,
    UInt32,
    Int64,
    UInt64,
    Float,
    Double,
    String,
    DateTime,
}

/// One scheduled value change, `at_ms` after the server starts.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub at_ms: u64,
    pub value: serde_json::Value,
}

/// A tag whose values follow an explicit script.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tag {
    pub node_id: String,
    #[serde(rename = "type")]
    pub tag_type: TagType,
    #[serde(default)]
    pub script: Vec<Step>,
    /// When set, the script restarts every `repeat_ms` so a drill can run for
    /// as long as it likes without the scenario running out of changes.
    pub repeat_ms: Option<u64>,
}

/// A block of `count` tags that all change at `rate_hz`, for load scenarios
/// where the individual values do not matter but the rate does.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Generator {
    pub prefix: String,
    pub count: u32,
    #[serde(rename = "type")]
    pub tag_type: TagType,
    pub rate_hz: f64,
}

impl Generator {
    /// The node id of the `index`-th generated tag, counting from zero:
    /// `<prefix>0001`, `<prefix>0002`, and so on.
    pub fn node_id(&self, index: u32) -> String {
        format!("{}{:04}", self.prefix, index + 1)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    #[serde(default)]
    pub tags: Vec<Tag>,
    #[serde(default)]
    pub generators: Vec<Generator>,
}

impl Scenario {
    pub fn load(path: &Path) -> Result<Scenario> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("read scenario {}", path.display()))?;
        let scenario: Scenario = serde_json::from_str(&raw)
            .with_context(|| format!("parse scenario {}", path.display()))?;
        scenario.validate()?;
        Ok(scenario)
    }

    fn validate(&self) -> Result<()> {
        if self.tags.is_empty() && self.generators.is_empty() {
            return Err(anyhow!("scenario declares neither tags nor generators"));
        }
        for tag in &self.tags {
            if tag.script.is_empty() {
                return Err(anyhow!("tag {} has an empty script", tag.node_id));
            }
            if let Some(repeat) = tag.repeat_ms {
                let last = tag.script.iter().map(|s| s.at_ms).max().unwrap_or(0);
                if repeat <= last {
                    return Err(anyhow!(
                        "tag {}: repeat_ms {} must be greater than its last step at {} ms, \
                         or steps would overlap the next cycle",
                        tag.node_id,
                        repeat,
                        last
                    ));
                }
            }
        }
        for g in &self.generators {
            if g.count == 0 {
                return Err(anyhow!("generator {} has count 0", g.prefix));
            }
            if g.rate_hz <= 0.0 {
                return Err(anyhow!("generator {} has rate_hz {}", g.prefix, g.rate_hz));
            }
        }
        let mut seen = BTreeSet::new();
        for id in self.node_ids() {
            if !seen.insert(id.clone()) {
                return Err(anyhow!("node id {id} appears twice"));
            }
        }
        Ok(())
    }

    /// Every node id the scenario serves: scripted tags first, then generated.
    pub fn node_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.tags.iter().map(|t| t.node_id.clone()).collect();
        for g in &self.generators {
            ids.extend((0..g.count).map(|i| g.node_id(i)));
        }
        ids
    }

    /// The namespace indices the scenario's node ids refer to. The server has
    /// to register a namespace for each of them, because a scenario names
    /// `ns=2` and `ns=3` directly and those indices must resolve.
    pub fn namespace_indices(&self) -> Result<BTreeSet<u16>> {
        let mut out = BTreeSet::new();
        for id in self.node_ids() {
            out.insert(namespace_index_of(&id)?);
        }
        Ok(out)
    }
}

/// Reads the namespace index out of a node id in `ns=<n>;...` form.
pub fn namespace_index_of(node_id: &str) -> Result<u16> {
    let rest = node_id
        .strip_prefix("ns=")
        .ok_or_else(|| anyhow!("node id {node_id} does not start with \"ns=\""))?;
    let (digits, _) = rest
        .split_once(';')
        .ok_or_else(|| anyhow!("node id {node_id} has no \";\" after its namespace"))?;
    digits
        .parse::<u16>()
        .with_context(|| format!("node id {node_id} has a non-numeric namespace"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_node_ids_are_four_digit_and_one_based() {
        let g = Generator {
            prefix: "ns=2;s=Load.Tag".into(),
            count: 1000,
            tag_type: TagType::Double,
            rate_hz: 1.0,
        };
        assert_eq!(g.node_id(0), "ns=2;s=Load.Tag0001");
        assert_eq!(g.node_id(999), "ns=2;s=Load.Tag1000");
    }

    #[test]
    fn namespace_index_is_read_from_the_node_id() {
        assert_eq!(namespace_index_of("ns=2;s=Machine.Running").unwrap(), 2);
        assert_eq!(
            namespace_index_of(r#"ns=3;s="DB_Main"."Station/1""#).unwrap(),
            3
        );
        assert!(namespace_index_of("s=NoNamespace").is_err());
    }

    #[test]
    fn repeat_shorter_than_the_script_is_rejected() {
        let s: Scenario = serde_json::from_str(
            r#"{"tags":[{"node_id":"ns=2;s=A","type":"Boolean",
                "script":[{"at_ms":0,"value":true},{"at_ms":3000,"value":false}],
                "repeat_ms":2000}]}"#,
        )
        .unwrap();
        let err = s.validate().unwrap_err().to_string();
        assert!(err.contains("repeat_ms"), "unexpected error: {err}");
    }

    #[test]
    fn duplicate_node_ids_are_rejected() {
        let s: Scenario = serde_json::from_str(
            r#"{"tags":[
                {"node_id":"ns=2;s=A","type":"Boolean","script":[{"at_ms":0,"value":true}]},
                {"node_id":"ns=2;s=A","type":"Boolean","script":[{"at_ms":0,"value":false}]}]}"#,
        )
        .unwrap();
        assert!(s.validate().unwrap_err().to_string().contains("twice"));
    }
}
