use dekopon_provider_sdk::SecretDrn;
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpSettings {
    #[serde(default)]
    pub servers: BTreeMap<String, Service>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Service {
    pub url: String,
    pub about: String,
    pub protocol_version: Option<Protocol>,
    pub secret: Option<SecretDrn>,
}

impl Service {
    pub fn command(&self, name: &str) -> String {
        match &self.secret {
            Some(secret) => format!("mcp --secret {secret} {name}"),
            None => format!("mcp {name}"),
        }
    }
}

#[derive(Clone, Copy, Deserialize)]
pub enum Protocol {
    #[serde(rename = "2026-07-28")]
    Modern,
    #[serde(rename = "2025-11-25")]
    Legacy,
}
