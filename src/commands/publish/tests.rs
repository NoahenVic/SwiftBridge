//! Exercise the real HTTP client and request payloads with short-lived
//! generated test keys. There is no runtime switch for the Apple hostname.
use super::*;
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use ring::{
    rand::SystemRandom,
    signature::{self, EcdsaKeyPair, KeyPair},
};
use serde_json::{json, Value};
use std::time::Duration;
use tiny_http::{Response, Server};

struct Call {
    method: String,
    url: String,
    body: Value,
}

fn account() -> Account {
    Account {
        app_id: "123".into(),
        project_bundle: None,
        bundle: "be.demo.App".into(),
        team: "TEAM012345".into(),
        issuer: "12345678-4321-1234-9876-123456789012".into(),
        key_id: "KEY1234567".into(),
        key_path: PathBuf::from("AuthKey_KEY1234567.p8"),
    }
}

fn server(replies: Vec<(u16, Value)>) -> (Apple, std::thread::JoinHandle<Vec<Call>>) {
    let server = Server::http("127.0.0.1:0").unwrap();
    let rng = SystemRandom::new();
    let algorithm = &signature::ECDSA_P256_SHA256_FIXED_SIGNING;
    let der = EcdsaKeyPair::generate_pkcs8(algorithm, &rng).unwrap();
    let key = EcdsaKeyPair::from_pkcs8(algorithm, der.as_ref(), &rng).unwrap();
    let pem = format!(
        "-----BEGIN PRIVATE KEY-----\r\n{}\r\n-----END PRIVATE KEY-----\r\n",
        STANDARD.encode(der.as_ref())
    );
    let mut apple = Apple::new(&account(), &pem).unwrap();
    apple.server = format!("http://{}", server.server_addr());
    let worker = std::thread::spawn(move || {
        let mut calls = Vec::new();
        for (code, body) in replies {
            let mut r = server
                .recv_timeout(Duration::from_secs(8))
                .unwrap()
                .expect("expected an Apple API request");
            let auth = r
                .headers()
                .iter()
                .find(|h| h.field.equiv("Authorization"))
                .unwrap()
                .value
                .to_string();
            let token = auth.strip_prefix("Bearer ").unwrap();
            let (message, sig) = token.rsplit_once('.').unwrap();
            signature::UnparsedPublicKey::new(
                &signature::ECDSA_P256_SHA256_FIXED,
                key.public_key().as_ref(),
            )
            .verify(message.as_bytes(), &URL_SAFE_NO_PAD.decode(sig).unwrap())
            .unwrap();
            let decode = |s: &str| {
                serde_json::from_slice::<Value>(&URL_SAFE_NO_PAD.decode(s).unwrap()).unwrap()
            };
            let (header, claims) = message.split_once('.').unwrap();
            assert_eq!(
                decode(header),
                json!({"alg":"ES256","typ":"JWT","kid":account().key_id})
            );
            let claims = decode(claims);
            assert_eq!(claims["aud"], "appstoreconnect-v1");
            assert_eq!(claims["iss"], account().issuer);
            assert_eq!(
                claims["exp"].as_u64().unwrap() - claims["iat"].as_u64().unwrap(),
                600
            );
            let mut raw = String::new();
            r.as_reader().read_to_string(&mut raw).unwrap();
            assert!(!raw.contains("PRIVATE KEY") && !raw.contains(token));
            calls.push(Call {
                method: r.method().to_string(),
                url: r.url().to_owned(),
                body: if raw.is_empty() {
                    Value::Null
                } else {
                    serde_json::from_str(&raw).unwrap()
                },
            });
            let reply = if code == 0 {
                // The service received the write but the response was cut off.
                r.respond(Response::from_string("{").with_status_code(200))
                    .unwrap();
                continue;
            } else if code == 204 {
                String::new()
            } else {
                body.to_string()
            };
            r.respond(Response::from_string(reply).with_status_code(code))
                .unwrap();
        }
        calls
    });
    (apple, worker)
}

fn selected() -> builds::Build {
    builds::Build {
        id: "b-7".into(),
        number: "7".into(),
        processing: "VALID".into(),
        expired: Some(false),
        audience: "APP_STORE_ELIGIBLE".into(),
        beta: "READY_FOR_BETA_TESTING".into(),
    }
}

fn version(build: &str) -> Value {
    json!({"data":[{"type":"appStoreVersions","id":"v-1",
        "attributes":{"versionString":"1.0","appVersionState":"PREPARE_FOR_SUBMISSION","platform":"IOS","releaseType":"MANUAL"},
        "relationships":{"build":{"data":{"type":"builds","id":build}}}}]})
}

#[test]
fn release_requires_approval_explicit_consent_and_an_unchanged_build() {
    let project = Project {
        name: "Demo".into(),
        scheme: "Demo".into(),
        bundle: account().bundle,
        version: "1.0".into(),
        build: "1".into(),
    };
    let mut approved = version("b-7");
    approved["data"][0]["attributes"]["appVersionState"] = json!("PENDING_DEVELOPER_RELEASE");
    approved["included"] = json!([{"type":"builds","id":"b-7","attributes":{"version":"7"}}]);
    let (api, calls) = server(vec![(200, version("b-7"))]);
    assert!(review::release(&api, &account(), &project, |_| panic!("not approved")).is_err());
    assert_eq!(calls.join().unwrap().len(), 1);
    let (api, calls) = server(vec![(200, approved.clone())]);
    review::release(&api, &account(), &project, |_| Ok(false)).unwrap();
    assert_eq!(calls.join().unwrap().len(), 1);
    let (api, calls) = server(vec![(200, approved.clone()), (200, version("b-8"))]);
    assert!(review::release(&api, &account(), &project, |_| Ok(true)).is_err());
    assert!(calls.join().unwrap().iter().all(|c| c.method == "GET"));
    let (api, calls) = server(vec![
        (200, approved.clone()),
        (200, approved),
        (
            201,
            json!({"data":{"type":"appStoreVersionReleaseRequests","id":"rr-1"}}),
        ),
    ]);
    review::release(&api, &account(), &project, |phrase| {
        assert_eq!(phrase, "release be.demo.App 1.0 7");
        Ok(true)
    })
    .unwrap();
    let calls = calls.join().unwrap();
    assert_eq!(calls[2].method, "POST");
    assert_eq!(calls[2].url, "/v1/appStoreVersionReleaseRequests");
    assert_eq!(
        calls[2].body["data"]["relationships"]["appStoreVersion"]["data"]["id"],
        "v-1"
    );
}

fn draft() -> Value {
    json!({"data":[{"type":"reviewSubmissions","id":"r-1","attributes":{"platform":"IOS","state":"READY_FOR_REVIEW"}}]})
}

fn items() -> Value {
    json!({"data":[{"type":"reviewSubmissionItems","id":"i-1","attributes":{"state":"READY_FOR_REVIEW"},
        "relationships":{"appStoreVersion":{"data":{"type":"appStoreVersions","id":"v-1"}}}}]})
}

fn registration(bundle: &str) -> Value {
    json!({"type":"bundleIds", "id":"A1BCD12345",
        "attributes":{"identifier":bundle,"platform":"UNIVERSAL"}})
}

fn app_record(bundle: &str) -> Value {
    json!({"data":[{"type":"apps","id":"123","attributes":{"bundleId":bundle,"name":"Demo"}}]})
}

#[test]
fn setup_offers_the_team_id_and_connects_without_registering_it_again() {
    let usb = "be.demo.App.TEAM012345";
    let a = account();
    let (api, calls) = server(vec![
        (200, json!({"data":[registration(usb)]})),
        (200, app_record(usb)),
    ]);
    let options = identifiers::discover(&api, &a.bundle, &a.team, None).unwrap();
    assert_eq!(options.len(), 2);
    assert_eq!(options[0].bundle, usb);
    assert!(options[0].registered);
    assert_eq!(options[1].bundle, a.bundle);
    assert!(!options[1].registered);
    let record = identifiers::connect(
        &api,
        &a,
        &options[0],
        "Demo",
        |_| panic!("unexpected registration"),
        || panic!("existing app"),
    )
    .unwrap()
    .unwrap();
    assert_eq!(record, ("123".to_owned(), "Demo".to_owned()));
    let calls = calls.join().unwrap();
    assert!(calls.iter().all(|c| c.method == "GET"));
    assert!(calls[0].url.starts_with("/v1/bundleIds?") && calls[0].url.contains(usb));
    assert!(calls[1].url.starts_with("/v1/apps?") && calls[1].url.contains(usb));
}

#[test]
fn existing_project_ids_and_already_suffixed_ids_are_never_duplicated() {
    let usb = "be.demo.App.TEAM012345";
    for bundle in ["be.demo.App", usb] {
        let (api, calls) = server(vec![(200, json!({"data":[registration(bundle)]}))]);
        let options = identifiers::discover(&api, bundle, "TEAM012345", Some(bundle)).unwrap();
        assert_eq!(
            options,
            [identifiers::Choice {
                bundle: bundle.into(),
                registered: true
            }]
        );
        assert!(!calls.join().unwrap()[0]
            .url
            .contains("TEAM012345.TEAM012345"));
    }
    for bad in [
        "be.app.*",
        "not.valid\ninput",
        "be.demo.App.TEAM012345.TEAM012345",
    ] {
        assert!(identifiers::validate(bad, "TEAM012345").is_err());
    }
}

#[test]
fn setup_only_creates_the_chosen_id_once_and_waits_for_the_matching_app_record() {
    let a = account();
    let empty = json!({"data":[]});
    let (api, calls) = server(vec![
        (200, empty.clone()),
        (200, empty.clone()),
        (200, empty.clone()),
        (201, json!({"data":registration(&a.bundle)})),
        (200, empty),
        (200, app_record(&a.bundle)),
    ]);
    let options = identifiers::discover(&api, &a.bundle, &a.team, None).unwrap();
    assert_eq!(options.len(), 1);
    assert!(!options[0].registered);
    let mut retries = 0;
    let record = identifiers::connect(
        &api,
        &a,
        &options[0],
        "Demo",
        |phrase| {
            assert_eq!(phrase, "register be.demo.App");
            Ok(true)
        },
        || {
            retries += 1;
            Ok(true)
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(retries, 2);
    assert_eq!(record.0, "123");
    let calls = calls.join().unwrap();
    let writes: Vec<_> = calls.iter().filter(|c| c.method != "GET").collect();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].method, "POST");
    assert_eq!(writes[0].url, "/v1/bundleIds");
    assert_eq!(
        writes[0].body,
        json!({"data":{"type":"bundleIds",
        "attributes":{"name":"SwiftBridge Demo", "identifier":"be.demo.App", "platform":"IOS"}}})
    );
}

#[test]
fn cancelling_or_a_changed_registration_never_sends_a_write() {
    let a = account();
    let empty = json!({"data":[]});
    let choice = identifiers::Choice {
        bundle: a.bundle.clone(),
        registered: false,
    };
    let (api, calls) = server(vec![(200, empty.clone())]);
    let result =
        identifiers::connect(&api, &a, &choice, "Demo", |_| Ok(false), || panic!()).unwrap();
    assert!(result.is_none());
    assert_eq!(calls.join().unwrap()[0].method, "GET");
    let (api, calls) = server(vec![
        (200, empty.clone()),
        (200, json!({"data":[registration(&a.bundle)]})),
    ]);
    assert!(identifiers::connect(&api, &a, &choice, "Demo", |_| Ok(true), || panic!()).is_err());
    assert!(calls.join().unwrap().iter().all(|c| c.method == "GET"));
    let choice = identifiers::Choice {
        registered: true,
        ..choice
    };
    let (api, calls) = server(vec![(200, empty)]);
    let stopped =
        identifiers::connect(&api, &a, &choice, "Demo", |_| panic!(), || Ok(false)).unwrap();
    assert!(stopped.is_none());
    assert_eq!(calls.join().unwrap()[0].method, "GET");
}

#[test]
fn malformed_results_and_a_registration_conflict_do_not_connect_a_different_app() {
    let a = account();
    let mut mac = registration(&a.bundle);
    mac["attributes"]["platform"] = json!("MAC_OS");
    for registry in [
        json!({"data":[registration("be.demo.App.OTHER12345")]}),
        json!({"data":[registration(&a.bundle),registration(&a.bundle)]}),
        json!({"data":[mac]}),
        json!({"data":[],"links":{"next":"more"}}),
    ] {
        let (api, calls) = server(vec![(200, registry)]);
        assert!(identifiers::discover(&api, &a.bundle, &a.team, None).is_err());
        assert_eq!(calls.join().unwrap().len(), 1);
    }
    let choice = identifiers::Choice {
        bundle: a.bundle.clone(),
        registered: false,
    };
    for response in [
        (409, json!({"errors":[{"detail":"Unavailable"}]})),
        (201, json!({"data":registration("be.other.App")})),
    ] {
        let (api, calls) = server(vec![
            (200, json!({"data":[]})),
            (200, json!({"data":[]})),
            response,
        ]);
        assert!(
            identifiers::connect(&api, &a, &choice, "Demo", |_| Ok(true), || panic!()).is_err()
        );
        assert_eq!(
            calls
                .join()
                .unwrap()
                .iter()
                .filter(|c| c.method == "POST")
                .count(),
            1
        );
    }
}

#[test]
fn limited_keys_can_connect_an_existing_app_without_registering_anything() {
    let a = account();
    let (api, calls) = server(vec![
        (403, json!({"errors":[{"detail":"Denied"}]})),
        (200, json!({"data":[]})),
        (200, app_record(&a.bundle)),
    ]);
    let options = identifiers::discover(&api, &a.bundle, &a.team, None).unwrap();
    assert_eq!(
        options,
        [identifiers::Choice {
            bundle: a.bundle,
            registered: true
        }]
    );
    assert!(calls.join().unwrap().iter().all(|c| c.method == "GET"));
}

#[test]
fn saved_publishing_id_reaches_the_archive_and_keeps_the_project_identity_guard() {
    let mut a = account();
    let mut project = Project {
        name: "Demo".into(),
        scheme: "Demo".into(),
        bundle: a.bundle.clone(),
        version: "1.0".into(),
        build: "1".into(),
    };
    let old = serde_json::to_value(&a).unwrap();
    assert!(old.get("project_bundle").is_none());
    assert_eq!(
        Account::restore(&old, &project).unwrap().bundle,
        project.bundle
    );
    a.project_bundle = Some(project.bundle.clone());
    a.bundle = "be.demo.App.TEAM012345".into();
    let saved = serde_json::to_value(&a).unwrap();
    let restored = Account::restore(&saved, &project).unwrap();
    let inputs = github::upload_inputs(&project, &restored, "abc", "17");
    assert!(inputs.contains(&"bundle_id=be.demo.App.TEAM012345".to_string()));
    assert!(inputs.contains(&"project_bundle_id=be.demo.App".to_string()));
    assert_eq!(project.bundle, "be.demo.App");
    project.bundle = "be.other.App".into();
    assert!(Account::restore(&saved, &project).is_err());
    assert!(Account::restore(&old, &project).is_err());
}

#[test]
fn rating_checks_use_the_draft_and_accept_no_as_an_answer() {
    let response = |answer: Value| {
        json!({
            "data": [
                {"attributes":{"state":"READY_FOR_DISTRIBUTION"},"relationships":{"ageRatingDeclaration":{"data":{"type":"ageRatingDeclarations","id":"old"}}}},
                {"attributes":{"state":"PREPARE_FOR_SUBMISSION"},"relationships":{"ageRatingDeclaration":{"data":{"type":"ageRatingDeclarations","id":"draft"}}}}
            ],
            "included": [
                {"type":"ageRatingDeclarations","id":"old","attributes":{"sharedLocation":true,"datingAndRelationships":true}},
                {"type":"ageRatingDeclarations","id":"draft","attributes":{"sharedLocation":false,"datingAndRelationships":answer}}
            ]
        })
    };
    let (api, calls) = server(vec![
        (200, response(json!(false))),
        (200, response(Value::Null)),
        (
            409,
            json!({"errors":[{"source":{"pointer":"/data/attributes/sharedLocation"}}]}),
        ),
    ]);
    assert!(listing::ratings(&api, "123").unwrap());
    assert!(!listing::ratings(&api, "123").unwrap());
    let err = api
        .write("PATCH", "reviewSubmissions/draft", json!({}))
        .unwrap_err();
    assert!(ui::plain(&err).contains("Dating and Relationships"));
    let calls = calls.join().unwrap();
    assert!(calls[..2]
        .iter()
        .all(|c| c.method == "GET" && c.url.starts_with("/v1/apps/123/appInfos?")));
}

#[test]
fn duo_checks_only_count_screenshots_attached_to_the_primary_locale() {
    let placement = |image: &str, state: &str| {
        json!({
            "attributes":{"placementType":"APP_SCREENSHOT","state":state},
            "relationships":{"image":{"data":{"type":"appAssetLibraryImages","id":image}}}
        })
    };
    let mut replies = Vec::new();
    for state in ["PARENT_READY_FOR_REVIEW", "FAILED", "REJECTED", "ARCHIVED"] {
        replies.extend([
            (200,json!({"data":{"attributes":{"primaryLocale":"nl-NL"}}})),
            (200,json!({"data":[{"type":"appStoreVersionLocalizations","id":"local-1","attributes":{"locale":"nl-NL"}}]})),
            (200,json!({"data":[placement("small","PARENT_READY_FOR_REVIEW"),placement("big",state)],"included":[
                {"type":"appAssetLibraryImages","id":"small","attributes":{"imageAsset":{"width":1398,"height":2034}}},
                {"type":"appAssetLibraryImages","id":"big","attributes":{"imageAsset":{"width":2853,"height":2007}}},
                {"type":"appAssetLibraryImages","id":"other","attributes":{"imageAsset":{"width":2007,"height":2853}}}
            ]})),
        ]);
    }
    let (api, calls) = server(replies);
    for inner in [true, false, false, false] {
        assert_eq!(
            listing::screenshots(&api, "123", "version-1").unwrap(),
            ("nl-NL".into(), true, inner)
        );
    }
    let calls = calls.join().unwrap();
    assert!(calls.iter().all(|c| c.method == "GET"));
    assert!(
        calls[1].url.contains("nl-NL")
            && calls[2]
                .url
                .starts_with("/v1/appStoreVersionLocalizations/local-1/placements?")
    );
}

#[test]
fn incomplete_screenshot_pages_do_not_suggest_an_unnecessary_duo_build() {
    let (api, calls) = server(vec![
        (
            200,
            json!({"data":{"attributes":{"primaryLocale":"nl-BE"}}}),
        ),
        (
            200,
            json!({"data":[{"type":"appStoreVersionLocalizations","id":"local-1","attributes":{"locale":"nl-BE"}}]}),
        ),
        (200, json!({"data":[], "links":{"next":"more"}})),
    ]);
    let issue = listing::screenshots(&api, "123", "version-1").unwrap_err();
    assert!(issue.to_string().contains("incomplete"));
    assert!(calls
        .join()
        .unwrap()
        .iter()
        .all(|call| call.method == "GET"));
}

#[test]
fn matches_the_exact_app_and_shows_actionable_permission_errors() {
    let (api, calls) = server(vec![
        (
            200,
            json!({"data":[{"type":"apps","id":"123","attributes":{"name":"Demo","bundleId":"be.demo.App"}}]}),
        ),
        (
            200,
            json!({"data":[{"type":"apps","id":"123","attributes":{"bundleId":"be.demo.App.TEAM012345"}}]}),
        ),
        (403, json!({"errors":[{"detail":"Access denied"}]})),
    ]);
    assert_eq!(
        api.app("be.demo.App").unwrap(),
        ("123".into(), "Demo".into())
    );
    assert!(api.app("be.demo.App").is_err());
    let msg = ui::plain(&api.app("be.demo.App").unwrap_err());
    assert!(
        msg.contains("403") && msg.contains("Access denied"),
        "{msg}"
    );
    let calls = calls.join().unwrap();
    assert!(calls.iter().all(|c| c.method == "GET"
        && c.url.starts_with("/v1/apps?")
        && c.url.contains("be.demo.App")));
}

#[test]
fn filters_ios_builds_and_delivers_only_to_an_internal_group() {
    let (api, calls) = server(vec![
        (
            200,
            json!({"data":[{"type":"builds","id":"b-7","attributes":{"version":"7","expired":false,"processingState":"VALID","buildAudienceType":"APP_STORE_ELIGIBLE"},
            "relationships":{"buildBetaDetail":{"data":{"type":"buildBetaDetails","id":"d-7"}}}}],
            "included":[{"type":"buildBetaDetails","id":"d-7","attributes":{"internalBuildState":"READY_FOR_BETA_TESTING"}}]}),
        ),
        (
            200,
            json!({"data":[{"type":"betaGroups","id":"g-1","attributes":{"name":"Team","isInternalGroup":false}}]}),
        ),
        (
            200,
            json!({"data":[{"type":"betaGroups","id":"g-2","attributes":{"name":"Team","isInternalGroup":true}}]}),
        ),
        (204, Value::Null),
    ]);
    let builds = builds::list(&api, "123", "1.0", Some("7")).unwrap();
    assert!(builds[0].review_issue().is_none());
    assert!(builds::internal_group(&api, "123", "Team").is_err());
    let (group, automatic) = builds::internal_group(&api, "123", "Team").unwrap();
    assert!(!automatic);
    builds::distribute(&api, &group, &builds[0]).unwrap();
    let calls = calls.join().unwrap();
    assert!(
        calls[0].url.contains("IOS")
            && calls[0].url.contains("1.0")
            && calls[0].url.contains("123")
    );
    assert_eq!(calls[3].method, "POST");
    assert_eq!(calls[3].url, "/v1/betaGroups/g-2/relationships/builds");
    assert_eq!(
        calls[3].body,
        json!({"data":[{"type":"builds","id":"b-7"}]})
    );
}

#[test]
fn preparing_a_version_is_manual_and_separate_from_review() {
    let saved = json!({"data":{"type":"appStoreVersions","id":"v-1"}});
    let (api, calls) = server(vec![
        (200, json!({"data":[]})),
        (201, saved.clone()),
        (200, version("b-7")),
        (200, version("b-6")),
        (200, saved),
        (200, version("b-7")),
    ]);
    assert_eq!(
        review::prepare(&api, "123", "1.0", &selected(), None).unwrap(),
        "v-1"
    );
    let existing = review::version(&api, "123", "1.0").unwrap();
    review::prepare(&api, "123", "1.0", &selected(), existing.as_ref()).unwrap();
    let calls = calls.join().unwrap();
    assert!(calls[0].url.contains("appVersionState"));
    assert_eq!(calls[1].url, "/v1/appStoreVersions");
    assert_eq!(calls[1].method, "POST");
    assert_eq!(
        calls[1].body["data"]["relationships"]["app"]["data"]["id"],
        "123"
    );
    assert_eq!(calls[4].url, "/v1/appStoreVersions/v-1");
    assert_eq!(calls[4].method, "PATCH");
    for i in [1, 4] {
        let data = &calls[i].body["data"];
        assert_eq!(data["attributes"]["releaseType"], "MANUAL");
        assert_eq!(data["relationships"]["build"]["data"]["id"], "b-7");
    }
}

fn demo_project() -> Project {
    Project {
        name: "Demo".into(),
        scheme: "Demo".into(),
        bundle: account().bundle,
        version: "1.0.0".into(),
        build: "1".into(),
    }
}

fn build_reply(state: &str) -> Value {
    json!({"data":[{"type":"builds","id":"b-7","attributes":{
        "version":"7","expired":false,"processingState":"VALID","buildAudienceType":"APP_STORE_ELIGIBLE"
    },"relationships":{"buildBetaDetail":{"data":{"type":"buildBetaDetails","id":"d-7"}}}}],
    "included":[{"type":"buildBetaDetails","id":"d-7","attributes":{"internalBuildState":state}}]})
}

#[test]
fn missing_compliance_allows_draft_selection_but_blocks_review_before_any_writes() {
    for state in ["MISSING_EXPORT_COMPLIANCE", "IN_EXPORT_COMPLIANCE_REVIEW"] {
        let (api, calls) = server(vec![(200, build_reply(state))]);
        let error = review::run_with_confirmation(
            &api,
            &account(),
            &demo_project(),
            Some("7"),
            false,
            |_| panic!("must not ask to submit"),
        )
        .unwrap_err()
        .to_string();
        assert!(
            error.contains(state) && error.contains("Build 7") && error.contains("--prepare-only")
        );
        let calls = calls.join().unwrap();
        assert_eq!(calls[0].method, "GET");
        assert!(calls[0].url.contains("buildAudienceType"));
        let mut build = selected();
        build.beta = state.into();
        assert!(build.draft_issue().is_none());
        assert!(review::submit(&api, "123", "1.0", "v-1", &build)
            .unwrap_err()
            .to_string()
            .contains(state));
    }
}

#[test]
fn prepare_only_explains_which_build_it_cannot_select_without_mutating_the_draft() {
    let response = |key: &str, value: Value| {
        let mut reply = build_reply("MISSING_EXPORT_COMPLIANCE");
        reply["data"][0]["attributes"][key] = value;
        reply
    };
    for (reply, reason) in [
        (json!({"data":[]}), "no build 7"),
        (
            response("buildAudienceType", json!("INTERNAL_ONLY")),
            "internal testing only",
        ),
        (
            response("buildAudienceType", Value::Null),
            "did not confirm the build audience",
        ),
        (
            response("processingState", json!("PROCESSING")),
            "finish processing",
        ),
        (response("processingState", json!("INVALID")), "INVALID"),
        (response("expired", json!(true)), "expired"),
        (response("expired", Value::Null), "did not report"),
    ] {
        let (api, calls) = server(vec![(200, reply)]);
        let error = review::run_with_confirmation(
            &api,
            &account(),
            &demo_project(),
            Some("7"),
            true,
            |_| panic!("must not ask to save"),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains(reason) && error.contains("1.0.0"), "{error}");
        assert_eq!(calls.join().unwrap()[0].method, "GET");
    }
}

#[test]
fn prepare_only_reuses_a_shorter_draft_and_never_submits_or_releases_it() {
    let project = demo_project();
    let mut old = version("b-6");
    old["data"][0]["relationships"]["build"]["data"] = Value::Null;
    old["data"][0]["attributes"]["releaseType"] = json!("AFTER_APPROVAL");
    let mut ready = version("b-7");
    ready["data"][0]["attributes"]["versionString"] = json!("1.0.0");
    for already_prepared in [false, true] {
        let mut replies = vec![(200, build_reply("MISSING_EXPORT_COMPLIANCE"))];
        if !already_prepared {
            replies.extend([
                (200, old.clone()),
                (200, old.clone()),
                (200, json!({"data":[]})),
                (200, build_reply("MISSING_EXPORT_COMPLIANCE")),
                (200, json!({"data":{"type":"appStoreVersions","id":"v-1"}})),
            ]);
        }
        replies.extend([
            (200, ready.clone()),
            (200, json!({"data":[]})), // age ratings unavailable
            (200, json!({"data":{"attributes":{}}})), // no primary locale
        ]);
        let (api, calls) = server(replies);
        let mut prompts = Vec::new();
        review::run_with_confirmation(&api, &account(), &project, Some("7"), true, |phrase| {
            prompts.push(phrase.to_owned());
            Ok(true)
        })
        .unwrap();
        let calls = calls.join().unwrap();
        assert!(calls[1].url.replace("%2C", ",").contains("1.0,1.0.0"));
        let writes: Vec<_> = calls.iter().filter(|c| c.method != "GET").collect();
        if already_prepared {
            assert!(prompts.is_empty() && writes.is_empty());
        } else {
            assert_eq!(prompts, ["prepare 7"]);
            assert_eq!(writes.len(), 1);
            assert_eq!(writes[0].method, "PATCH");
            assert_eq!(writes[0].url, "/v1/appStoreVersions/v-1");
            let data = &writes[0].body["data"];
            assert_eq!(
                data["attributes"],
                json!({"versionString":"1.0.0","releaseType":"MANUAL"})
            );
            assert_eq!(data["relationships"]["build"]["data"]["id"], "b-7");
        }
    }
}

#[test]
fn a_different_or_ambiguous_draft_cannot_be_renamed_submitted_or_released() {
    let mut other = version("b-7");
    other["data"][0]["attributes"]["versionString"] = json!("1.0.1");
    let mut ambiguous = version("b-7");
    ambiguous["data"]
        .as_array_mut()
        .unwrap()
        .push(version("b-8")["data"][0].clone());
    let mut paginated = version("b-7");
    paginated["links"]["next"] = json!("more");
    for reply in [other.clone(), ambiguous, paginated] {
        let (api, calls) = server(vec![(200, reply)]);
        assert!(review::version(&api, "123", "1.0.0").is_err());
        assert_eq!(calls.join().unwrap()[0].method, "GET");
    }
    let (api, calls) = server(vec![(200, other)]);
    assert!(review::prepare(&api, "123", "1.0.0", &selected(), None).is_err());
    assert_eq!(calls.join().unwrap()[0].method, "GET");

    let (api, calls) = server(vec![(200, version("b-7"))]);
    assert!(review::submit(&api, "123", "1.0.0", "v-1", &selected()).is_err());
    assert_eq!(calls.join().unwrap()[0].method, "GET");
    let mut approved = version("b-7");
    approved["data"][0]["attributes"]["appVersionState"] = json!("PENDING_DEVELOPER_RELEASE");
    approved["included"] = json!([{"type":"builds","id":"b-7","attributes":{"version":"7"}}]);
    let project = Project {
        name: "Demo".into(),
        scheme: "Demo".into(),
        bundle: account().bundle,
        version: "1.0.0".into(),
        build: "1".into(),
    };
    let (api, calls) = server(vec![(200, approved)]);
    assert!(review::release(&api, &account(), &project, |_| panic!("different version")).is_err());
    assert_eq!(calls.join().unwrap()[0].method, "GET");
}

#[test]
fn a_success_response_does_not_replace_checking_the_saved_build_and_release_mode() {
    let mut automatic = version("b-7");
    automatic["data"][0]["attributes"]["releaseType"] = json!("AFTER_APPROVAL");
    for reply in [version("b-6"), automatic, json!({"data":[]})] {
        let (api, calls) = server(vec![
            (200, version("b-6")),
            (200, json!({"data":{"type":"appStoreVersions","id":"v-1"}})),
            (200, reply),
        ]);
        let existing = review::version(&api, "123", "1.0").unwrap();
        assert!(review::prepare(&api, "123", "1.0", &selected(), existing.as_ref()).is_err());
        let calls = calls.join().unwrap();
        assert_eq!(calls[1].method, "PATCH");
        assert_eq!(calls[2].method, "GET");
    }
}

#[test]
fn submits_only_the_selected_version_and_can_resume_a_matching_draft() {
    for resume in [false, true] {
        let mut replies = vec![
            (200, version("b-7")),
            (200, build_reply("READY_FOR_BETA_TESTING")),
        ];
        if resume {
            let mut existing = draft();
            existing["data"][0]["relationships"]["appStoreVersionForReview"]["data"] =
                json!({"type":"appStoreVersions","id":"v-1"});
            existing["meta"]["paging"]["total"] = json!(1);
            let mut linked = items();
            linked["data"][0]["relationships"]["appStoreVersion"]["data"]["meta"] = json!({});
            replies.extend([(200, existing), (200, linked)]);
        } else {
            replies.extend([
                (200, json!({"data":[]})),
                (201, json!({"data":{"type":"reviewSubmissions","id":"r-1"}})),
                (
                    201,
                    json!({"data":{"type":"reviewSubmissionItems","id":"i-1"}}),
                ),
            ]);
        }
        replies.extend([
            (200, version("b-7")),
            (200, draft()),
            (200, items()),
            (
                200,
                json!({"data":{
            "type":"reviewSubmissions","id":"r-1","attributes":{"state":"WAITING_FOR_REVIEW"}}}),
            ),
        ]);
        let (api, calls) = server(replies);
        assert_eq!(
            review::submit(&api, "123", "1.0", "v-1", &selected()).unwrap(),
            "WAITING_FOR_REVIEW"
        );
        let calls = calls.join().unwrap();
        if resume {
            assert!(!calls.iter().any(|c| c.method == "POST"));
        } else {
            assert_eq!(calls[3].url, "/v1/reviewSubmissions");
            assert_eq!(calls[3].body["data"]["attributes"]["platform"], "IOS");
            assert_eq!(calls[4].url, "/v1/reviewSubmissionItems");
            assert_eq!(
                calls[4].body["data"]["relationships"]["appStoreVersion"]["data"]["id"],
                "v-1"
            );
        }
        let last = calls.last().unwrap();
        assert_eq!(last.method, "PATCH");
        assert_eq!(last.url, "/v1/reviewSubmissions/r-1");
        assert_eq!(last.body["data"]["attributes"], json!({"submitted":true}));
    }
}

#[test]
fn never_submits_unrelated_items_or_a_changed_build() {
    let mut unrelated = items();
    unrelated["data"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type":"reviewSubmissionItems","id":"other"}));
    for replies in [
        vec![(200, version("other"))],
        vec![
            (200, version("b-7")),
            (200, build_reply("READY_FOR_BETA_TESTING")),
            (200, draft()),
            (200, unrelated.clone()),
        ],
        vec![
            (200, version("b-7")),
            (200, build_reply("READY_FOR_BETA_TESTING")),
            (200, draft()),
            (200, items()),
            (200, version("other")),
        ],
        vec![
            (200, version("b-7")),
            (200, build_reply("READY_FOR_BETA_TESTING")),
            (200, draft()),
            (200, items()),
            (200, version("b-7")),
            (200, draft()),
            (200, unrelated),
        ],
    ] {
        let (api, calls) = server(replies);
        assert!(review::submit(&api, "123", "1.0", "v-1", &selected()).is_err());
        assert!(calls.join().unwrap().iter().all(|c| c.method == "GET"));
    }
}

#[test]
fn a_review_that_changed_while_the_version_still_looks_ready_is_not_submitted() {
    for state in ["WAITING_FOR_REVIEW", "CANCELING", "replaced", "missing"] {
        let mut current = draft();
        match state {
            "replaced" => current["data"][0]["id"] = json!("r-2"),
            "missing" => current["data"] = json!([]),
            state => {
                current["data"][0]["attributes"]["state"] = json!(state);
                current["data"][0]["relationships"]["appStoreVersionForReview"]["data"] =
                    json!({"type":"appStoreVersions","id":"v-1"});
            }
        }
        let mut replies = vec![
            (200, version("b-7")),
            (200, build_reply("IN_BETA_TESTING")),
            (200, draft()),
            (200, items()),
            (200, version("b-7")),
            (200, current),
        ];
        if state == "replaced" {
            // Even the same version on a new review needs its own confirmation.
            replies.push((200, items()));
        }
        let (api, calls) = server(replies);
        assert!(review::submit(&api, "123", "1.0", "v-1", &selected()).is_err());
        let calls = calls.join().unwrap();
        assert!(calls.iter().all(|c| c.method == "GET"));
        assert!(calls[5].url.starts_with("/v1/apps/123/reviewSubmissions?"));
    }
}

#[test]
fn a_manual_version_stays_pending_until_a_separate_release_confirmation() {
    let mut p = demo_project();
    p.version = "1.0".into();
    let mut approved = version("b-7");
    approved["data"][0]["attributes"]["appVersionState"] = json!("PENDING_DEVELOPER_RELEASE");
    approved["included"] = json!([{"type":"builds","id":"b-7","attributes":{"version":"7"}}]);
    let mut ready = approved.clone();
    ready["data"][0]["attributes"]["appVersionState"] = json!("READY_FOR_REVIEW");
    let (api, calls) = server(vec![
        (200, build_reply("IN_BETA_TESTING")),
        (200, ready.clone()),
        (200, json!({"data":[]})),
        (200, json!({"data":{"attributes":{}}})),
        (200, ready.clone()),
        (200, build_reply("IN_BETA_TESTING")),
        (200, draft()),
        (200, items()),
        (200, ready),
        (200, draft()),
        (200, items()),
        (
            200,
            json!({"data":{"type":"reviewSubmissions","id":"r-1","attributes":{"state":"WAITING_FOR_REVIEW"}}}),
        ),
        // Status, a cancelled release, then a confirmed release with a second read.
        (200, approved.clone()),
        (200, approved.clone()),
        (200, approved.clone()),
        (200, approved),
        (
            201,
            json!({"data":{"type":"appStoreVersionReleaseRequests","id":"rr-1"}}),
        ),
    ]);
    let mut prompts = Vec::new();
    review::run_with_confirmation(&api, &account(), &p, Some("7"), false, |phrase| {
        prompts.push(phrase.to_owned());
        Ok(true)
    })
    .unwrap();
    assert_eq!(prompts, ["submit be.demo.App 7"]);
    review::status(&api, &account(), &p).unwrap();
    review::release(&api, &account(), &p, |_| Ok(false)).unwrap();
    review::release(&api, &account(), &p, |phrase| {
        assert_eq!(phrase, "release be.demo.App 1.0 7");
        Ok(true)
    })
    .unwrap();
    let calls = calls.join().unwrap();
    let writes: Vec<_> = calls
        .iter()
        .enumerate()
        .filter(|(_, c)| c.method != "GET")
        .map(|(index, c)| (index, c.method.as_str(), c.url.as_str()))
        .collect();
    assert_eq!(
        writes,
        [
            (11, "PATCH", "/v1/reviewSubmissions/r-1"),
            (16, "POST", "/v1/appStoreVersionReleaseRequests"),
        ]
    );
}

#[test]
fn cancelling_at_either_app_store_prompt_leaves_the_listing_and_review_untouched() {
    let mut p = demo_project();
    p.version = "1.0".into();
    for (build_id, phrase) in [("b-6", "prepare 7"), ("b-7", "submit be.demo.App 7")] {
        let mut replies = vec![
            (200, build_reply("READY_FOR_BETA_TESTING")),
            (200, version(build_id)),
        ];
        if build_id == "b-7" {
            replies.extend([
                (200, json!({"data":[]})),
                (200, json!({"data":{"attributes":{}}})),
            ]);
        }
        let (api, calls) = server(replies);
        let mut prompts = Vec::new();
        review::run_with_confirmation(&api, &account(), &p, Some("7"), false, |asked| {
            prompts.push(asked.to_owned());
            Ok(false)
        })
        .unwrap();
        assert_eq!(prompts, [phrase]);
        assert!(calls.join().unwrap().iter().all(|c| c.method == "GET"));
    }
}

#[test]
fn preparing_a_draft_rechecks_the_exact_build_after_consent() {
    let eligible = || build_reply("READY_FOR_BETA_TESTING");
    let mut internal = eligible();
    internal["data"][0]["attributes"]["buildAudienceType"] = json!("INTERNAL_ONLY");
    let mut expired = eligible();
    expired["data"][0]["attributes"]["expired"] = json!(true);
    let mut changed = eligible();
    changed["data"][0]["id"] = json!("b-other");
    for (prepare_only, refreshed) in [
        (true, internal),
        (true, expired),
        (false, changed),
        (false, build_reply("MISSING_EXPORT_COMPLIANCE")),
        (false, json!({"data":[]})),
    ] {
        let (api, calls) = server(vec![
            (200, eligible()),
            (200, version("b-6")),
            (200, version("b-6")),
            (200, json!({"data":[]})),
            (200, refreshed),
        ]);
        let result = review::run_with_confirmation(
            &api,
            &account(),
            &demo_project(),
            Some("7"),
            prepare_only,
            |phrase| {
                assert_eq!(phrase, "prepare 7");
                Ok(true)
            },
        );
        assert!(result.is_err());
        let calls = calls.join().unwrap();
        assert!(
            calls.iter().all(|c| c.method == "GET"),
            "a stale selection changed the draft"
        );
        assert!(calls[4].url.starts_with("/v1/builds?") && calls[4].url.contains("1.0.0"));
    }
}

#[test]
fn retrying_an_interrupted_draft_save_reuses_the_saved_manual_selection() {
    let mut project = demo_project();
    project.version = "1.0".into();
    for create in [true, false] {
        let empty = || json!({"data":[]});
        let before = if create { empty() } else { version("b-6") };
        let eligible = || build_reply("MISSING_EXPORT_COMPLIANCE");
        let mut replies = vec![
            (200, eligible()),
            (200, before.clone()),
            (200, before),
            (200, empty()), // no review in progress
            (200, eligible()),
        ];
        if create {
            replies.push((200, empty())); // no other editable version
        }
        replies.extend([
            (0, Value::Null), // saved, but the reply was interrupted
            (200, eligible()),
            (200, version("b-7")),
            (200, empty()),
            (200, json!({"data":{"attributes":{}}})),
        ]);
        let (api, calls) = server(replies);
        let problem =
            review::run_with_confirmation(&api, &account(), &project, Some("7"), true, |phrase| {
                assert_eq!(phrase, "prepare 7");
                Ok(true)
            })
            .unwrap_err();
        assert!(problem.to_string().contains("unreadable"));
        review::run_with_confirmation(&api, &account(), &project, Some("7"), true, |_| {
            panic!("the saved selection already matches")
        })
        .unwrap();
        let calls = calls.join().unwrap();
        let writes: Vec<_> = calls.iter().filter(|c| c.method != "GET").collect();
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0].method, if create { "POST" } else { "PATCH" });
        let saved = &writes[0].body["data"];
        assert_eq!(saved["type"], "appStoreVersions");
        assert_eq!(saved["attributes"]["releaseType"], "MANUAL");
        assert_eq!(saved["relationships"]["build"]["data"]["id"], "b-7");
    }
}

#[test]
fn a_build_that_loses_eligibility_during_confirmation_never_enters_review() {
    let eligible = || build_reply("READY_FOR_BETA_TESTING");
    let mut internal = eligible();
    internal["data"][0]["attributes"]["buildAudienceType"] = json!("INTERNAL_ONLY");
    let mut expired = eligible();
    expired["data"][0]["attributes"]["expired"] = json!(true);
    let mut changed = eligible();
    changed["data"][0]["id"] = json!("b-other");
    let mut more = eligible();
    more["links"]["next"] = json!("more");
    for reply in [
        internal,
        expired,
        changed,
        more,
        build_reply("MISSING_EXPORT_COMPLIANCE"),
        json!({"data":[]}),
    ] {
        let (api, calls) = server(vec![(200, version("b-7")), (200, reply)]);
        assert!(review::submit(&api, "123", "1.0", "v-1", &selected()).is_err());
        let calls = calls.join().unwrap();
        assert!(calls.iter().all(|c| c.method == "GET"));
        assert!(calls[1].url.starts_with("/v1/builds?") && calls[1].url.contains("1.0"));
    }
}

#[test]
fn interrupted_review_writes_resume_without_a_second_submission_or_release() {
    let mut replies = Vec::new();
    let mut submitted = draft();
    submitted["data"][0]["attributes"]["state"] = json!("WAITING_FOR_REVIEW");
    // Simulate four invocations. Each of the first three writes takes
    // effect at Apple, then the reply is interrupted. Even when the version
    // read still lags behind the review, the last retry must be read-only.
    for attempt in 0..4 {
        replies.extend([
            (200, version("b-7")),
            (200, build_reply("READY_FOR_BETA_TESTING")),
        ]);
        match attempt {
            0 => replies.push((200, json!({"data":[]}))),
            1 => replies.extend([(200, draft()), (200, json!({"data":[]}))]),
            2 => replies.extend([
                (200, draft()),
                (200, items()),
                (200, version("b-7")),
                (200, draft()),
                (200, items()),
            ]),
            _ => {
                replies.push((200, submitted.clone()));
                break;
            }
        }
        replies.push((0, Value::Null));
    }
    let (api, calls) = server(replies);
    for attempt in 0..4 {
        let error = review::submit(&api, "123", "1.0", "v-1", &selected())
            .unwrap_err()
            .to_string();
        assert!(
            error.contains(if attempt == 3 {
                "already active"
            } else {
                "unreadable"
            }),
            "{error}"
        );
    }
    let calls = calls.join().unwrap();
    let writes: Vec<_> = calls
        .iter()
        .filter(|c| c.method != "GET")
        .map(|c| (c.method.as_str(), c.url.as_str()))
        .collect();
    assert_eq!(
        writes,
        [
            ("POST", "/v1/reviewSubmissions"),
            ("POST", "/v1/reviewSubmissionItems"),
            ("PATCH", "/v1/reviewSubmissions/r-1"),
        ]
    );
    assert!(calls.last().unwrap().url.contains("WAITING_FOR_REVIEW"));
}

#[test]
fn contradictory_review_records_never_trigger_a_second_attachment() {
    let linked = |key: &str| {
        let mut record = draft();
        record["data"][0]["relationships"]["appStoreVersionForReview"]["data"] =
            json!({"type":"appStoreVersions","id":key});
        record
    };
    // The catalog and the item list can update at different times after a
    // lost write. An empty list alone cannot prove it is safe to attach.
    for (record, expected) in [
        (linked("v-2"), "another version"),
        (linked("v-1"), "already linked"),
    ] {
        let mut replies = vec![
            (200, version("b-7")),
            (200, build_reply("IN_BETA_TESTING")),
            (200, record),
        ];
        if expected == "already linked" {
            replies.push((200, json!({"data":[]})));
        }
        let (api, calls) = server(replies);
        let problem = review::submit(&api, "123", "1.0", "v-1", &selected())
            .unwrap_err()
            .to_string();
        assert!(problem.contains(expected), "{problem}");
        assert!(calls
            .join()
            .unwrap()
            .iter()
            .all(|call| call.method == "GET"));
    }
}

#[test]
fn interrupted_manual_release_is_checked_before_a_second_confirmation() {
    let mut p = demo_project();
    p.version = "1.0".into();
    let mut approved = version("b-7");
    approved["data"][0]["attributes"]["appVersionState"] = json!("PENDING_DEVELOPER_RELEASE");
    approved["included"] = json!([{"type":"builds","id":"b-7","attributes":{"version":"7"}}]);
    let mut processing = approved.clone();
    processing["data"][0]["attributes"]["appVersionState"] = json!("PROCESSING_FOR_DISTRIBUTION");
    let (api, calls) = server(vec![
        (200, approved.clone()),
        (200, approved),
        (0, Value::Null),
        (200, processing),
    ]);
    let problem = review::release(&api, &account(), &p, |_| Ok(true)).unwrap_err();
    assert!(problem.to_string().contains("Check App Store Connect"));
    assert!(review::release(&api, &account(), &p, |_| panic!("already requested")).is_err());
    let calls = calls.join().unwrap();
    assert_eq!(calls.iter().filter(|call| call.method != "GET").count(), 1);
    assert_eq!(calls[2].url, "/v1/appStoreVersionReleaseRequests");
    assert_eq!(calls[3].method, "GET");
}

#[test]
fn an_incomplete_review_list_or_missing_ready_item_is_not_an_empty_draft() {
    let mut ready = version("b-7");
    ready["data"][0]["attributes"]["appVersionState"] = json!("READY_FOR_REVIEW");
    for (v, reviews) in [
        (version("b-7"), json!({"data":[], "links":{"next":"more"}})),
        (
            version("b-7"),
            json!({"data":[], "meta":{"paging":{"total":1}}}),
        ),
        (ready, json!({"data":[]})),
    ] {
        let (api, calls) = server(vec![
            (200, v),
            (200, build_reply("IN_BETA_TESTING")),
            (200, reviews),
        ]);
        assert!(review::submit(&api, "123", "1.0", "v-1", &selected()).is_err());
        assert!(calls.join().unwrap().iter().all(|c| c.method == "GET"));
    }
}

#[test]
fn incomplete_results_without_a_next_link_cannot_authorize_store_changes() {
    let mut incomplete_item = items();
    incomplete_item["meta"]["paging"]["total"] = json!(2);
    let mut incomplete_build = build_reply("IN_BETA_TESTING");
    incomplete_build["meta"]["paging"]["total"] = json!(2);
    let mut incomplete_version = version("b-7");
    incomplete_version["meta"]["paging"]["total"] = json!(2);
    let empty = json!({"data":[], "meta":{"paging":{"total":1}}});
    let (api, calls) = server(vec![
        (200, empty.clone()),
        (200, empty),
        (200, incomplete_version),
        (200, version("b-7")),
        (200, incomplete_build),
        (200, version("b-7")),
        (200, build_reply("READY_FOR_BETA_TESTING")),
        (200, draft()),
        (200, incomplete_item),
    ]);
    assert!(api.find_app(&account().bundle).is_err());
    assert!(review::prepare(&api, "123", "1.0", &selected(), None).is_err());
    assert!(review::version(&api, "123", "1.0").is_err());
    for _ in 0..2 {
        assert!(review::submit(&api, "123", "1.0", "v-1", &selected()).is_err());
    }
    let calls = calls.join().unwrap();
    assert!(calls.iter().all(|call| call.method == "GET"));
    assert!(calls
        .last()
        .unwrap()
        .url
        .contains("reviewSubmissions/r-1/items"));
}

#[test]
fn malformed_or_in_project_keys_are_refused_and_settings_hold_only_the_path() {
    let dir = std::env::temp_dir().join(format!("sb-publish-key-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut account = account();
    account.key_path = dir.join("AuthKey_KEY1234567.p8");
    fs::write(&account.key_path, "dummy placeholder").unwrap();
    assert!(account.key(&dir).is_err());
    assert!(Apple::new(&account, "dummy placeholder").is_err());
    let saved = serde_json::to_string(&account).unwrap();
    assert!(!saved.contains("dummy placeholder"));
    assert!(valid_issuer(&account.issuer) && valid_id(&account.key_id));
    assert!(!valid_issuer("anything") && !valid_id("KEY1234\n67"));
    assert!(!github::workflow_ready(&dir, &account.bundle).unwrap());
    github::install_workflow(&dir, &account.bundle).unwrap();
    assert!(github::workflow_ready(&dir, &account.bundle).unwrap());
    let path = dir.join(".github/workflows/swiftbridge-publish.yml");
    let updated = "be.demo.App.TEAM012345";
    assert!(!github::workflow_ready(&dir, updated).unwrap());
    github::install_workflow(&dir, updated).unwrap();
    assert!(github::workflow_ready(&dir, updated).unwrap());
    assert!(fs::read_to_string(&path)
        .unwrap()
        .contains(&format!("EXPECTED_BUNDLE: \"{updated}\"")));
    assert!(github::install_workflow(&dir, "bad\nbundle").is_err());
    assert!(github::workflow_ready(&dir, updated).unwrap());
    fs::write(&path, "user edits").unwrap();
    assert!(github::install_workflow(&dir, &account.bundle).is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), "user edits");
    fs::remove_dir_all(dir).unwrap();
}
