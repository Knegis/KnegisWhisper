//! A Speech OAuth client belongs to one Corti identity realm and region.
use crate::{KeyRef, Secret};
use serde::Deserialize;

/// Earlier releases stored bare, unbound client secrets in the `corti` slot.
/// A fresh entry is required to authorize the complete tuple.
pub const VAULT_SLOT: &str = "corti-speech-oauth-v1";

pub fn provider_key(slot: &str) -> Option<KeyRef> {
    KeyRef::new(if slot == "corti" { VAULT_SLOT } else { slot })
}

pub struct SpeechClient {
    region: String,
    tenant: String,
    client_id: String,
    secret: Secret,
}

impl std::fmt::Debug for SpeechClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpeechClient")
            .field("region", &self.region)
            .finish_non_exhaustive()
    }
}

impl SpeechClient {
    pub fn decode(record: &Secret) -> Result<Self, &'static str> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields, rename_all = "camelCase")]
        struct Entry {
            region: String,
            tenant: String,
            client_id: String,
            secret: String,
        }
        let entry: Entry = serde_json::from_str(record.expose()).map_err(|_| {
            "Enter the Speech region, tenant, OAuth client ID and client secret together."
        })?;
        if !matches!(entry.region.as_str(), "eu" | "us" | "fr") {
            return Err("Choose the Speech region where Corti issued this client.");
        }
        if entry.tenant.is_empty()
            || entry.tenant.len() > 128
            || !entry
                .tenant
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err("Enter the Corti tenant name, usually base.");
        }
        if entry.client_id.trim().is_empty()
            || entry.client_id.trim() != entry.client_id
            || entry.client_id.chars().any(char::is_control)
            || entry.client_id.len() > 1024
            || entry.secret.trim().is_empty()
        {
            return Err("Enter the OAuth client ID and secret supplied by Corti.");
        }
        Ok(Self {
            region: entry.region,
            tenant: entry.tenant,
            client_id: entry.client_id,
            secret: Secret::new(entry.secret),
        })
    }

    pub fn token_endpoint(&self) -> String {
        format!(
            "https://auth.{}.corti.app/realms/{}/protocol/openid-connect/token",
            self.region, self.tenant
        )
    }

    pub fn token_form(&self) -> Secret {
        Secret::new(
            url::form_urlencoded::Serializer::new(String::new())
                .append_pair("grant_type", "client_credentials")
                .append_pair("scope", "openid")
                .append_pair("client_id", &self.client_id)
                .append_pair("client_secret", self.secret.expose())
                .finish(),
        )
    }
}
