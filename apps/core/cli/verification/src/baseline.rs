//! Reviewed qualification inputs. Release reports bind to these exact bytes.
use crate::{digest, hex, root};
use anyhow::ensure;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
};

const APPROVED: &str = include_str!("../BASELINE.json");

#[derive(Deserialize)]
pub(crate) struct Baseline {
    pub id: String,
    pub target: String,
    pub reference_sha256: String,
    pub upstream_revision: String,
    pub upstream_sha256: String,
    pub upstream_overlap_sha256: String,
    pub tools_sha256: String,
    pub reviewed_commands: BTreeSet<String>,
    pub upstream_only_commands: BTreeSet<String>,
    pub skaf_author_defaults: BTreeSet<String>,
}

impl Baseline {
    pub fn load() -> anyhow::Result<Self> {
        Ok(serde_json::from_str(APPROVED)?)
    }

    pub fn tools(&self) -> anyhow::Result<BTreeMap<String, Value>> {
        let path = root().join("tests/automation/session/tools.json");
        ensure!(
            digest(&path)? == self.tools_sha256,
            "Reviewed tool snapshot changed"
        );
        Ok(serde_json::from_slice(&fs::read(path)?)?)
    }

    pub fn identity(&self) -> Value {
        json!({"id": self.id, "sha256": hex(&Sha256::digest(APPROVED))})
    }

    pub fn provenance(&self) -> Value {
        json!({
            "revision": self.upstream_revision,
            "binary_sha256": self.upstream_sha256,
            "overlap_sha256": self.upstream_overlap_sha256,
        })
    }
}
