use std::process::Command;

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
