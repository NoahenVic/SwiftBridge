//! Neither signing method may run with redirected input and output.
use std::process::Command;

#[test]
fn both_install_methods_require_a_terminal_before_doing_anything() {
    for method in ["automatic", "manual", "auto", "developer", "personal"] {
        let output = Command::new(env!("CARGO_BIN_EXE_swiftbridge"))
            .args(["install", "--method", method, "missing.ipa"])
            .env("SWIFTBRIDGE_SIDELOAD", "missing-helper")
            .env(
                "SWIFTBRIDGE_HOME",
                std::env::temp_dir().join("sb-no-terminal"),
            )
            .output()
            .unwrap();
        assert!(!output.status.success());
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(said.contains("in a terminal"), "{said}");
        assert!(!said.contains("missing-helper"));
    }
}
