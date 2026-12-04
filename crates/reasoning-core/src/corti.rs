//! Corti Models keys are scoped to one region. Speech OAuth client secrets
//! live in the separate legacy `corti` slot and are never read here.

use kw_security::{CredentialStore, KeyRef, Secret};
use serde::Deserialize;

pub const MODELS_SLOT: &str = "corti-models";

#[derive(Debug)]
pub struct ModelsKey {
    pub base: &'static str,
    pub key: Secret,
}

impl ModelsKey {
    pub fn load(credentials: &dyn CredentialStore) -> Result<Self, &'static str> {
        let slot = KeyRef::new(MODELS_SLOT).ok_or("Invalid Corti Models slot.")?;
        let record = credentials
            .get(&slot)
            .map_err(|_| "Save a Corti Models API key and its region under Providers.")?;
        Self::decode(&record)
    }

    pub fn decode(record: &Secret) -> Result<Self, &'static str> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Stored<'a> {
            region: &'a str,
            key: String,
        }

        let stored: Stored<'_> = serde_json::from_str(record.expose())
            .map_err(|_| "Enter a Corti Models API key and select its region.")?;
        let base = match stored.region {
            "eu" => "https://ai.eu.corti.app/v1",
            "us" => "https://ai.us.corti.app/v1",
            _ => return Err("Choose the EU or US region for the Corti Models API key."),
        };
        if stored.key.trim().is_empty() || !stored.key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err("Enter a valid Corti Models API key.");
        }
        Ok(Self {
            base,
            key: Secret::new(stored.key),
        })
    }
}
