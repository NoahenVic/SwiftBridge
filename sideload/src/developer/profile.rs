//! Check the profile against the app, phone and signing identity before
//! signing. iOS makes the final trust and revocation checks on installation.
use apple_codesign_quick::{
    sign_bundle, BundleSigningSettings, ProvisioningProfile, RustCryptoCmsSigner,
};
use p12_keystore::{KeyStore, KeyStoreEntry, Pkcs12ImportPolicy};
use plist::{Dictionary, Value};
use rsa::pkcs1::DecodeRsaPublicKey;
use rsa::pkcs8::DecodePrivateKey;
use rsa::{RsaPrivateKey, RsaPublicKey};
use std::path::Path;
use std::time::SystemTime;

pub(super) struct Profile {
    bytes: Vec<u8>,
    data: ProvisioningProfile,
    entitlements: Dictionary,
    pub expires: plist::Date,
}

impl Profile {
    pub fn read(bytes: Vec<u8>, id: &str, udid: &str, now: SystemTime) -> Result<Self, String> {
        let data = ProvisioningProfile::parse(&bytes).map_err(|_| {
            "cannot read the profile. Choose the .mobileprovision file downloaded from Apple."
        })?;
        let info = data.plist();
        let team = data.team_id();
        if team.is_empty()
            || !team.bytes().all(|c| c.is_ascii_alphanumeric())
            || !values(info, "TeamIdentifier")
                .iter()
                .any(|v| v.as_string() == Some(team))
        {
            return Err("the profile has no valid team identifier".into());
        }
        if !values(info, "Platform")
            .iter()
            .any(|v| v.as_string() == Some("iOS"))
            || info.get("LocalProvision").and_then(Value::as_boolean) == Some(true)
            || data
                .entitlements()
                .get("get-task-allow")
                .and_then(Value::as_boolean)
                != Some(true)
        {
            return Err(
                "choose an iOS development profile from your Apple Developer Program team".into(),
            );
        }
        let expires = info
            .get("ExpirationDate")
            .and_then(Value::as_date)
            .ok_or("the profile has no expiration date")?;
        if SystemTime::from(expires) <= now {
            return Err(format!(
                "the profile expired on {}. Get a new one from your team.",
                expires.to_xml_format()
            ));
        }
        if info
            .get("CreationDate")
            .and_then(Value::as_date)
            .is_some_and(|d| SystemTime::from(d) > now)
        {
            return Err("the profile is not yet valid. Check the date on this PC.".into());
        }
        if !values(info, "ProvisionedDevices")
            .iter()
            .filter_map(Value::as_string)
            .any(|v| v.eq_ignore_ascii_case(udid))
        {
            return Err("the profile does not include this iPhone. Register its UDID on your team and regenerate the profile.".into());
        }
        let entitlements = for_app(info, data.entitlements(), team, id)?;
        Ok(Self {
            bytes,
            data,
            entitlements,
            expires,
        })
    }

    pub fn team(&self) -> String {
        let name = self
            .data
            .plist()
            .get("TeamName")
            .and_then(Value::as_string)
            .unwrap_or("Apple Developer Program");
        let name: String = name.chars().filter(|c| !c.is_control()).collect();
        format!("{name} ({})", self.data.team_id())
    }

    pub fn signer(
        &self,
        p12: &[u8],
        password: &str,
        now: SystemTime,
    ) -> Result<RustCryptoCmsSigner, String> {
        let store = KeyStore::from_pkcs12(p12, password, Pkcs12ImportPolicy::Strict)
            .map_err(|_| "cannot open the .p12. Check the file and its export password.")?;
        let allowed = values(self.data.plist(), "DeveloperCertificates");
        let mut matches = store.entries().filter_map(|(_, entry)| {
            let KeyStoreEntry::PrivateKeyChain(chain) = entry else {
                return None;
            };
            let leaf = chain.certs().first()?.as_der();
            allowed
                .iter()
                .any(|v| v.as_data() == Some(leaf))
                .then_some((chain, leaf))
        });
        let Some((chain, leaf)) = matches.next() else {
            return Err("the .p12 needs the private key and a certificate listed in this profile. Choose a matching pair.".into());
        };
        if matches.next().is_some() {
            return Err(
                "several identities match. Export just your own Apple Development certificate and key."
                    .into(),
            );
        }
        let issuers = chain
            .certs()
            .iter()
            .skip(1)
            .map(|cert| cert.as_der())
            .chain(self.data.certificate_chain_der().iter().map(Vec::as_slice));
        let key = chain.key().as_der();
        let signer = RustCryptoCmsSigner::from_der(key, leaf, issuers)
            .map_err(|_| "cannot load the signing identity. Use an RSA Apple Development certificate with its issuer chain.")?;
        let cert = &signer.signer_certificate().tbs_certificate;
        // Apple places the signing team ID in the organizational unit.
        if !cert
            .subject
            .0
            .iter()
            .flat_map(|rdn| rdn.0.iter())
            .any(|field| {
                field.oid.to_string() == "2.5.4.11"
                    && field.value.value() == self.data.team_id().as_bytes()
            })
        {
            return Err("the certificate belongs to a different team than the profile".into());
        }
        if now < cert.validity.not_before.to_system_time()
            || now >= cert.validity.not_after.to_system_time()
        {
            return Err(
                "the signing certificate is not valid today. Check its dates and the date on this PC.".into(),
            );
        }
        // PKCS#12 associates keys and certificates by an ID. Check that the
        // actual public key matches too, before using it to sign anything.
        let public = cert
            .subject_public_key_info
            .subject_public_key
            .as_bytes()
            .and_then(|bytes| RsaPublicKey::from_pkcs1_der(bytes).ok())
            .ok_or("cannot read the certificate's RSA public key")?;
        if RsaPrivateKey::from_pkcs8_der(key)
            .map(|k| k.to_public_key())
            .ok()
            .as_ref()
            != Some(&public)
        {
            return Err("the private key does not match the signing certificate".into());
        }
        Ok(signer)
    }

    pub fn sign(&self, app: &Path, signer: &RustCryptoCmsSigner) -> Result<(), String> {
        let mut settings = BundleSigningSettings::new(
            self.data.team_id(),
            self.entitlements.clone(),
            Some(signer),
        );
        settings.embedded_mobileprovision = Some(&self.bytes);
        sign_bundle(app, &settings).map_err(|e| format!("could not sign this app on the PC: {e}"))
    }
}

fn values<'a>(info: &'a Dictionary, key: &str) -> &'a [Value] {
    info.get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn allows(pattern: &str, id: &str) -> bool {
    pattern == id
        || pattern
            .strip_suffix('*')
            .is_some_and(|prefix| id.starts_with(prefix))
}

// A provisioning profile lists what is allowed. A SwiftBridge app only
// needs its own concrete identifiers and the development entitlement.
// The App ID prefix on older teams can differ from the team ID.
fn for_app(
    info: &Dictionary,
    allowed: &Dictionary,
    team: &str,
    id: &str,
) -> Result<Dictionary, String> {
    let pattern = allowed
        .get("application-identifier")
        .and_then(Value::as_string)
        .ok_or("the profile is missing its App ID")?;
    let (prefix, _) = pattern
        .split_once('.')
        .ok_or("the profile has an invalid App ID")?;
    let app_id = format!("{prefix}.{id}");
    if !values(info, "ApplicationIdentifierPrefix")
        .iter()
        .any(|v| v.as_string() == Some(prefix))
        || !allows(pattern, &app_id)
    {
        return Err(format!(
            "the profile is for {pattern}. Choose a profile for {id}."
        ));
    }
    let team_key = "com.apple.developer.team-identifier";
    if allowed.get(team_key).and_then(Value::as_string) != Some(team) {
        return Err("the team on the profile does not match the team in its entitlements".into());
    }
    let mut result = Dictionary::new();
    result.insert("application-identifier".into(), app_id.clone().into());
    result.insert(team_key.into(), team.into());
    result.insert("get-task-allow".into(), true.into());
    let groups = "keychain-access-groups";
    if allowed.contains_key(groups) {
        if !values(allowed, groups)
            .iter()
            .filter_map(Value::as_string)
            .any(|p| allows(p, &app_id))
        {
            return Err(format!(
                "the profile does not allow the keychain group for {id}"
            ));
        }
        result.insert(groups.into(), Value::Array(vec![app_id.into()]));
    }
    Ok(result)
}
