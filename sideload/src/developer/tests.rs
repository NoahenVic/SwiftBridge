//! Synthetic data only. Even the Credential Manager is an in-memory stand-in.
use super::*;
use cms::content_info::{CmsVersion, ContentInfo};
use cms::signed_data::{EncapsulatedContentInfo, SignedData, SignerInfos};
use p12_keystore::{Certificate, KeyStore, KeyStoreEntry, PrivateKey, PrivateKeyChain};
use plist::{Dictionary, Value};
use rsa::pkcs8::EncodePrivateKey;
use std::io::Write;
use x509_cert::der::{asn1::OctetString, Any, Encode};
use zip::{write::SimpleFileOptions, ZipWriter};

const BUNDLE: &str = "org.example.Demo";
const TEAM: &str = "TEAM000001";
const PHONE: &str = "TEST-DEVICE";

fn date(value: &str) -> plist::Date {
    plist::Date::from_xml_format(value).unwrap()
}

fn today() -> SystemTime {
    date("2026-03-01T10:00:00Z").into()
}

fn info(cert: &[u8]) -> Dictionary {
    let mut entitlements = Dictionary::new();
    entitlements.insert(
        "application-identifier".into(),
        "PREFIX.org.example.*".into(),
    );
    entitlements.insert("com.apple.developer.team-identifier".into(), TEAM.into());
    entitlements.insert("get-task-allow".into(), true.into());
    entitlements.insert(
        "keychain-access-groups".into(),
        Value::Array(vec!["PREFIX.*".into()]),
    );
    entitlements.insert("com.apple.developer.associated-domains".into(), "*".into());

    let mut info = Dictionary::new();
    for (name, value) in [
        ("TeamIdentifier", TEAM),
        ("ApplicationIdentifierPrefix", "PREFIX"),
        ("Platform", "iOS"),
        ("ProvisionedDevices", PHONE),
    ] {
        info.insert(name.into(), Value::Array(vec![value.into()]));
    }
    info.insert("TeamName".into(), "Test Team".into());
    info.insert("ExpirationDate".into(), date("2026-04-01T10:00:00Z").into());
    info.insert(
        "DeveloperCertificates".into(),
        Value::Array(vec![Value::Data(cert.to_vec())]),
    );
    info.insert("Entitlements".into(), entitlements.into());
    info
}

// Wrap a plist in the CMS container the profile reader expects. Only the
// phone can say whether Apple signed a real profile and still trusts it.
fn mobileprovision(info: Dictionary) -> Vec<u8> {
    let mut xml = Vec::new();
    Value::Dictionary(info).to_writer_xml(&mut xml).unwrap();
    let data = SignedData {
        version: CmsVersion::V1,
        digest_algorithms: Default::default(),
        encap_content_info: EncapsulatedContentInfo {
            econtent_type: "1.2.840.113549.1.7.1".parse().unwrap(),
            econtent: Some(Any::encode_from(&OctetString::new(xml).unwrap()).unwrap()),
        },
        certificates: None,
        crls: None,
        signer_infos: SignerInfos(Default::default()),
    };
    ContentInfo {
        content_type: "1.2.840.113549.1.7.2".parse().unwrap(),
        content: Any::encode_from(&data).unwrap(),
    }
    .to_der()
    .unwrap()
}

#[test]
fn rejects_the_wrong_app_phone_team_profile_and_dates() {
    let bytes = mobileprovision(info(&[]));
    assert!(Profile::read(bytes.clone(), "com.other.app", PHONE, today()).is_err());
    assert!(Profile::read(bytes.clone(), BUNDLE, "ANOTHER", today()).is_err());
    assert!(Profile::read(bytes, BUNDLE, PHONE, date("2026-04-01T10:00:00Z").into()).is_err());
    assert!(Profile::read(Vec::new(), BUNDLE, PHONE, today()).is_err());
    for (key, value) in [
        ("TeamIdentifier", Value::Array(vec!["OTHERTEAM".into()])),
        ("LocalProvision", true.into()),
        ("Platform", Value::Array(vec!["tvOS".into()])),
        ("CreationDate", date("2026-03-02T00:00:00Z").into()),
        ("ProvisionedDevices", Value::Array(vec![])),
    ] {
        let mut data = info(&[]);
        data.insert(key.into(), value);
        assert!(
            Profile::read(mobileprovision(data), BUNDLE, PHONE, today()).is_err(),
            "{key}"
        );
    }
    let mut data = info(&[]);
    let allowed = data
        .get_mut("Entitlements")
        .unwrap()
        .as_dictionary_mut()
        .unwrap();
    allowed.insert("get-task-allow".into(), false.into());
    assert!(Profile::read(mobileprovision(data), BUNDLE, PHONE, today()).is_err());
}

// A small unsigned arm64 Mach-O with room for a signature load command.
fn executable() -> Vec<u8> {
    let mut data = vec![0u8; 4096];
    let mut word =
        |offset: usize, n: u32| data[offset..offset + 4].copy_from_slice(&n.to_le_bytes());
    word(0, 0xfeedfacf);
    word(4, 0x0100000c);
    word(12, 2);
    word(16, 2);
    word(20, 224);
    word(32, 0x19);
    word(36, 152);
    word(32 + 32, 4096);
    word(32 + 48, 4096);
    word(32 + 64, 1);
    word(104 + 40, 4);
    word(104 + 48, 512);
    word(184, 0x19);
    word(188, 72);
    word(184 + 40, 4096);
    data[40..46].copy_from_slice(b"__TEXT");
    data[104..110].copy_from_slice(b"__text");
    data[120..126].copy_from_slice(b"__TEXT");
    data[192..202].copy_from_slice(b"__LINKEDIT");
    data
}

fn archive(path: &Path, exe: &str, extra: Option<&str>) {
    let mut zip = ZipWriter::new(fs::File::create(path).unwrap());
    let options = SimpleFileOptions::default();
    zip.start_file("Payload/Demo.app/Info.plist", options)
        .unwrap();
    let mut info = Dictionary::new();
    info.insert("CFBundleIdentifier".into(), BUNDLE.into());
    info.insert("CFBundleName".into(), "Demo".into());
    info.insert("CFBundleExecutable".into(), exe.into());
    Value::Dictionary(info).to_writer_binary(&mut zip).unwrap();
    zip.start_file("Payload/Demo.app/Demo", options).unwrap();
    zip.write_all(&executable()).unwrap();
    if let Some(extra) = extra {
        zip.start_file(extra, options).unwrap();
        zip.write_all(b"other file").unwrap();
    }
    zip.finish().unwrap();
}

#[test]
fn isideload_can_prepare_a_copy_for_each_team_without_changing_the_build() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Demo.ipa");
    archive(&path, "Demo", None);
    let original = fs::read(&path).unwrap();
    for selected in ["org.example.Demo.TEAM000001", "org.example.Demo.FREE000001"] {
        let app = App::unpack(&path).unwrap();
        let mut automatic =
            isideload::sideload::application::Application::new(app.path.clone()).unwrap();
        assert_eq!(automatic.main_app_name().unwrap(), "Demo");
        assert_eq!(automatic.main_bundle_id().unwrap(), BUNDLE);
        assert!(crate::ipa::check_installed_id(&app.path, selected).is_err());
        automatic.update_bundle_id(&app.id, selected).unwrap();
        automatic.bundle.write_info().unwrap();
        crate::ipa::check_installed_id(&app.path, selected).unwrap();
        assert!(crate::ipa::check_installed_id(&app.path, "org.example.Demo.OTHER").is_err());
    }
    assert_eq!(fs::read(path).unwrap(), original);
}

#[test]
fn an_ipa_with_the_team_suffix_is_signed_from_a_clean_temporary_id() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Demo.ipa");
    archive(&path, "Demo", None);
    let initial = App::unpack(&path).unwrap();
    let selected = format!("{BUNDLE}.{TEAM}");
    let mut exported =
        isideload::sideload::application::Application::new(initial.path.clone()).unwrap();
    exported.update_bundle_id(BUNDLE, &selected).unwrap();
    exported.bundle.write_info().unwrap();
    let bytes = initial.package().unwrap();
    let published = dir.path().join("WithSuffix.ipa");
    fs::write(&published, &bytes).unwrap();

    let app = App::unpack(&published).unwrap();
    assert_eq!(app.id, selected);
    app.prepare_for_automatic(BUNDLE).unwrap();
    let mut automatic =
        isideload::sideload::application::Application::new(app.path.clone()).unwrap();
    let base = automatic.main_bundle_id().unwrap();
    assert_eq!(base, BUNDLE);
    automatic
        .update_bundle_id(&base, &format!("{base}.{TEAM}"))
        .unwrap();
    automatic.bundle.write_info().unwrap();
    crate::ipa::check_installed_id(&app.path, &selected).unwrap();
    assert_eq!(fs::read(published).unwrap(), bytes);
}

#[test]
fn an_archive_cannot_pick_an_executable_outside_its_own_bundle() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Demo.ipa");
    archive(&path, "../Demo", None);
    assert!(App::unpack(&path).is_err());
    archive(&path, "Demo", Some("Payload/Second.app/Info.plist"));
    assert!(App::unpack(&path).is_err());
    archive(
        &path,
        "Demo",
        Some("Payload/Demo.app/PlugIns/Widget.appex/file"),
    );
    assert!(App::unpack(&path).unwrap().needs_more_profiles());
}

#[test]
fn signing_files_stay_out_of_the_project_and_settings_are_per_app() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("Example.p12");
    fs::write(&file, "fixture").unwrap();
    assert!(read_file(&file, "p12").is_ok());
    fs::write(folder.path().join("swiftbridge.toml"), "").unwrap();
    assert!(read_file(&file, "p12").is_err());
    assert_ne!(key_for(BUNDLE), key_for("org.example.Other"));

    let entry = Entry::new_with_credential(Box::<keyring::mock::MockCredential>::default());
    assert!(Settings::load(&entry).unwrap().is_none());
    let files = Settings {
        certificate: file,
        profile: "test.mobileprovision".into(),
        password: None,
    };
    files.save(&entry, Some("test export")).unwrap();
    let loaded = Settings::load(&entry).unwrap().unwrap();
    assert_eq!(loaded.certificate, files.certificate);
    assert_eq!(loaded.password.unwrap().as_str(), "test export");
    files.save(&entry, None).unwrap();
    assert!(Settings::load(&entry).unwrap().unwrap().password.is_none());
}

#[tokio::test]
async fn signs_a_copy_with_a_local_identity_and_preserves_the_bundle_identifier() {
    let key = rsa::RsaPrivateKey::new(&mut rand::rngs::OsRng, 2048).unwrap();
    let pkcs8 = key.to_pkcs8_der().unwrap();
    let pair = rcgen::KeyPair::from_pkcs8_der_and_sign_algo(
        &pkcs8.as_bytes().into(),
        &rcgen::PKCS_RSA_SHA256,
    )
    .unwrap();
    let mut params = rcgen::CertificateParams::default();
    params
        .distinguished_name
        .push(rcgen::DnType::OrganizationalUnitName, TEAM);
    let cert = params.self_signed(&pair).unwrap();
    let leaf = Certificate::from_der(cert.der()).unwrap();
    let mut store = KeyStore::new();
    let chain = PrivateKeyChain::new(
        vec![1, 2, 3],
        PrivateKey::from_der(pkcs8.as_bytes()).unwrap(),
        vec![leaf],
    );
    store.add_entry("test", KeyStoreEntry::PrivateKeyChain(chain));
    let p12 = store.writer("fixture").write().unwrap();

    let bytes = mobileprovision(info(cert.der()));
    let profile = Profile::read(bytes.clone(), BUNDLE, "test-device", today()).unwrap();
    assert!(profile.team().contains(TEAM));
    assert!(profile.signer(&p12, "wrong", today()).is_err());
    let other = Profile::read(mobileprovision(info(b"other")), BUNDLE, PHONE, today()).unwrap();
    assert!(other.signer(&p12, "fixture", today()).is_err());

    let signer = profile.signer(&p12, "fixture", today()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Demo.ipa");
    archive(&path, "Demo", None);
    let before = fs::read(&path).unwrap();
    let app = App::unpack(&path).unwrap();
    assert!(!app.needs_more_profiles());
    assert_eq!(app.id, BUNDLE);
    profile.sign(&app.path, &signer).unwrap();
    assert_eq!(
        fs::read(app.path.join("embedded.mobileprovision")).unwrap(),
        bytes
    );
    assert!(app.path.join("_CodeSignature/CodeResources").is_file());
    let signed = fs::read(app.path.join("Demo")).unwrap();
    assert!(signed.len() > 4096);
    let contains = |s: &[u8]| signed.windows(s.len()).any(|window| window == s);
    assert!(contains(b"PREFIX.org.example.Demo"));
    assert!(!contains(b"PREFIX.*"));
    assert!(!contains(b"associated-domains"));
    let bundle = apple_codesign_quick::Bundle::open(&app.path).unwrap();
    assert_eq!(bundle.bundle_identifier().unwrap(), BUNDLE);
    let changed = send_signed(
        &app,
        PHONE,
        async || Ok("another-device".into()),
        async |_| panic!("must never upload to a different device"),
    )
    .await
    .unwrap_err();
    assert!(changed.contains("iPhone changed"));
    let failed = send_signed(
        &app,
        PHONE,
        async || Ok(PHONE.into()),
        async |_| Err("cable disconnected".into()),
    )
    .await
    .unwrap_err();
    assert!(failed.contains("cable disconnected"));

    let mut package = Vec::new();
    send_signed(
        &app,
        PHONE,
        async || Ok("test-device".into()),
        async |bytes| {
            package = bytes;
            Ok(())
        },
    )
    .await
    .unwrap();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&package)).unwrap();
    let executable = archive.by_name("Payload/Demo.app/Demo").unwrap();
    assert_eq!(executable.unix_mode().unwrap() & 0o777, 0o755);
    let signed_path = dir.path().join("Signed.ipa");
    fs::write(&signed_path, &package).unwrap();
    let delivered = App::unpack(&signed_path).unwrap();
    assert_eq!(delivered.profile_expiry(), Some(profile.expires));
    assert_eq!(fs::read(delivered.path.join("Demo")).unwrap(), signed);
    assert_eq!(
        fs::read(delivered.path.join("embedded.mobileprovision")).unwrap(),
        bytes
    );
    assert_eq!(fs::read(path).unwrap(), before);
    let temp_path = app.path.clone();
    drop(app);
    assert!(!temp_path.exists());
}
