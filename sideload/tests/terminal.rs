use std::process::Command;

#[test]
fn advertises_the_signing_protocol_without_a_terminal_or_phone() {
    let output = Command::new(env!("CARGO_BIN_EXE_swiftbridge-sideload"))
        .arg("--signing-protocol")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        format!(
            "swiftbridge-sideload signing-v1 {}",
            env!("CARGO_PKG_VERSION")
        )
    );
}

#[test]
fn running_the_helper_directly_still_needs_a_terminal() {
    for method in ["--automatic", "--manual", "--developer", "--personal"] {
        let output = Command::new(env!("CARGO_BIN_EXE_swiftbridge-sideload"))
            .args(["install", "missing.ipa", method])
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(error.contains("in a terminal"), "{error}");
        assert!(!error.contains("missing.ipa"));
    }
}
