//! App Store Connect. Sign API requests locally with short-lived bearer tokens.
//! Production requests always go directly to Apple, even when a response redirects.
use super::Account;
use anyhow::{bail, ensure, Context, Result};
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use ring::{
    rand::SystemRandom,
    signature::{EcdsaKeyPair, ECDSA_P256_SHA256_FIXED_SIGNING},
};
use serde_json::{json, Value};
use std::io::Read;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use zeroize::Zeroizing;

// A team key can have access to apps but lack provisioning permissions.
// Only this specific error permits setup to fall back to existing apps.
#[derive(Debug)]
pub(super) struct RegistryDenied;

impl std::fmt::Display for RegistryDenied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The key cannot read the team's registered bundle IDs.")
    }
}

pub(super) struct Apple {
    client: ureq::Agent,
    key: EcdsaKeyPair,
    issuer: String,
    kid: String,
    #[cfg(test)]
    pub(super) server: String,
}

impl Apple {
    pub(super) fn new(account: &Account, pem: &str) -> Result<Self> {
        let body = pem
            .trim()
            .strip_prefix("-----BEGIN PRIVATE KEY-----")
            .and_then(|s| s.strip_suffix("-----END PRIVATE KEY-----"))
            .context("Choose the original App Store Connect AuthKey_….p8 file.")?;
        let body = Zeroizing::new(body.split_ascii_whitespace().collect::<String>());
        let der = Zeroizing::new(
            STANDARD
                .decode(body.as_bytes())
                .context("Invalid .p8 file")?,
        );
        let key =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &der, &SystemRandom::new())
                .map_err(|_| anyhow::anyhow!("Expected an App Store Connect P-256 private key."))?;
        Ok(Self {
            client: ureq::AgentBuilder::new()
                .redirects(0)
                .timeout(Duration::from_secs(30))
                .build(),
            key,
            kid: account.key_id.clone(),
            issuer: account.issuer.clone(),
            #[cfg(test)]
            server: String::new(),
        })
    }

    // Make a fresh ten-minute team token for each request. A Mac build can
    // outlast Apple's twenty-minute limit. ES256 uses fixed-width R || S.
    fn token(&self, now: u64) -> Result<Zeroizing<String>> {
        let encode = |v: Value| URL_SAFE_NO_PAD.encode(v.to_string());
        let header = encode(json!({"alg":"ES256", "kid":self.kid, "typ":"JWT"}));
        let claims = encode(
            json!({"iss":self.issuer, "iat":now, "exp":now+600, "aud":"appstoreconnect-v1"}),
        );
        let data = format!("{header}.{claims}");
        let signature = self
            .key
            .sign(&SystemRandom::new(), data.as_bytes())
            .map_err(|_| anyhow::anyhow!("Could not sign an App Store Connect request."))?;
        Ok(Zeroizing::new(format!(
            "{data}.{}",
            URL_SAFE_NO_PAD.encode(signature.as_ref())
        )))
    }

    fn request(
        &self,
        method: &str,
        path: &str,
        query: &[(&str, &str)],
        body: Option<Value>,
    ) -> Result<Value> {
        #[cfg(not(test))]
        let server = "https://api.appstoreconnect.apple.com";
        #[cfg(test)]
        let server = &self.server;
        let token = self.token(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())?;
        let mut req = self
            .client
            .request(method, &format!("{server}/v1/{path}"))
            .set("Authorization", &format!("Bearer {}", token.as_str()))
            .set("Accept", "application/json");
        for (name, value) in query {
            req = req.query(name, value);
        }
        let result = match body {
            Some(data) => req
                .set("Content-Type", "application/json")
                .send_string(&data.to_string()),
            None => req.call(),
        };
        let response = match result {
            Ok(response) | Err(ureq::Error::Status(_, response)) => response,
            Err(ureq::Error::Transport(_)) => {
                bail!("Lost contact with App Store Connect. Check the app there before retrying.")
            }
        };
        let status = response.status();
        if status == 204 {
            return Ok(Value::Null);
        }
        let reader = response.into_reader().take(4 * 1024 * 1024);
        if !(200..300).contains(&status) {
            let error: Value = serde_json::from_reader(reader).unwrap_or_default();
            let hint = match status {
                401 => "Check the team key, Key ID, Issuer ID and the clock on this PC.",
                403 => "Check your key's role and the team's agreements in App Store Connect.",
                429 => "Wait a few minutes before trying again.",
                400 | 409 | 422 if rating_issue(&error) =>
                    "In App Information → Age Ratings, answer “Shared Location” and “Dating and Relationships” before submitting.",
                _ => "Review the app in App Store Connect before retrying.",
            };
            let details = error["errors"]
                .as_array()
                .into_iter()
                .flatten()
                .take(3)
                .filter_map(|e| e["detail"].as_str().or_else(|| e["title"].as_str()))
                .map(plain)
                .collect::<Vec<_>>()
                .join("\n");
            let details = details.replace(token.as_str(), "[redacted]");
            let error = crate::ui::hinted(
                format!("App Store Connect returned {status}. {details}"),
                hint,
            );
            if status == 403 && method == "GET" && path == "bundleIds" {
                return Err(error.context(RegistryDenied));
            }
            return Err(error);
        }
        serde_json::from_reader(reader).context(
            "Apple returned an unreadable response. Check App Store Connect before retrying.",
        )
    }

    pub(super) fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        self.request("GET", path, query, None)
    }

    pub(super) fn write(&self, method: &str, path: &str, data: Value) -> Result<Value> {
        self.request(method, path, &[], Some(json!({"data":data})))
    }

    pub(super) fn find_app(&self, bundle: &str) -> Result<Option<(String, String)>> {
        let response = self.get("apps", &[("filter[bundleId]", bundle), ("limit", "2")])?;
        let list = rows(&response)?;
        if list.is_empty() && complete(&response) {
            return Ok(None);
        }
        ensure!(
            list.len() == 1 && complete(&response)
                && list[0]["attributes"]["bundleId"] == bundle,
            "Apple did not return one exact match for {bundle}. Check the app and team in App Store Connect."
        );
        let app = &list[0];
        let id = id(app, "apps")?;
        ensure!(
            id.bytes().all(|c| c.is_ascii_digit()),
            "Unexpected Apple app ID."
        );
        Ok(Some((
            id.to_owned(),
            plain(app["attributes"]["name"].as_str().unwrap_or(bundle)),
        )))
    }

    pub(super) fn app(&self, bundle: &str) -> Result<(String, String)> {
        self.find_app(bundle)?.with_context(|| {
            format!("No App Store Connect app matches {bundle}. Check your team's access or run `sb publish setup`.")
        })
    }
}

fn rating_issue(error: &Value) -> bool {
    let text: String = error["errors"]
        .to_string()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    ["agerating", "sharedlocation", "datingandrelationships"]
        .iter()
        .any(|key| text.contains(key))
}

pub(super) fn plain(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(480).collect()
}

pub(super) fn rows(v: &Value) -> Result<&[Value]> {
    Ok(v["data"]
        .as_array()
        .context("Expected an App Store Connect list")?
        .as_slice())
}

// A filtered list is used as evidence that an item is unique or absent
// before a write. If the response includes a total, it must agree with
// the rows even when the next-page link was omitted.
pub(super) fn complete(v: &Value) -> bool {
    v["links"]["next"].is_null()
        && v["data"].as_array().is_some_and(|items| {
            v.pointer("/meta/paging/total")
                .is_none_or(|total| total.as_u64() == Some(items.len() as u64))
        })
}

// Only resource IDs, never a link supplied by a response, enter a request path.
pub(super) fn id<'a>(resource: &'a Value, kind: &str) -> Result<&'a str> {
    let id = resource["id"].as_str().unwrap_or_default();
    ensure!(
        resource["type"] == kind
            && !id.is_empty()
            && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'),
        "Apple returned an unexpected {kind} identifier."
    );
    Ok(id)
}
