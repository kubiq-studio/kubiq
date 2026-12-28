//! What a space may reach. The manifest asks, the user grants, and the host checks each call.

use serde::{Deserialize, Serialize};

use crate::scopes::SpaceScope;

/// One permission a space asks for, as the consent card shows it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PermissionRow {
    /// Stable for the same ask: `http:api.github.com`, `proc:kubectl-get`, `fs:$project:read`.
    pub key: String,
    /// `http`, `web`, `proc`, `fs`, `kubiq`, `pick`, `connections`, `secrets`, `agents`, `shell`,
    /// `tools`, `oidc`, `channel`.
    pub namespace: String,
    /// The ask in one sentence, for a person.
    pub text: String,
    /// What the author calls it. It is not a text of Kubiq, so the card shows it as a field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub risk: Risk,
    /// The scopes that the row needs. When one of them is off in the settings, the row is off.
    #[serde(default)]
    pub scopes: Vec<SpaceScope>,
    /// The program of a `proc` row. The card puts the rows of one program under its name.
    #[serde(default)]
    pub program: Option<String>,
    /// The hash of the whole ask: what it says, the code that asks, and the project it names. An
    /// answer gives it back, so an answer never meets another ask of the same key.
    #[serde(default)]
    pub hash: String,
    /// The answer that counts now, when a person opens the card again to change it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered: Option<bool>,
    /// The person answered the asks of this space before, and exactly this one is not among them. The
    /// card starts it with a no.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub again: bool,
}

impl PermissionRow {
    /// The answer of a person to this row.
    pub fn answer(&self, allow: bool) -> Grant {
        Grant {
            key: self.key.clone(),
            hash: self.hash.clone(),
            allow,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "camelCase")]
pub enum Risk {
    Low,
    Medium,
    High,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Grant {
    pub key: String,
    /// `PermissionRow::hash` of the row that the person saw.
    pub hash: String,
    pub allow: bool,
}

/// The first 80 bits of a fingerprint in groups, for a person. Fewer bits would let somebody search
/// for another key with the same short form.
pub fn short(fingerprint: &str) -> String {
    let head: Vec<char> = fingerprint.chars().take(20).collect();
    head.chunks(4)
        .map(|c| c.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join(" ")
}
