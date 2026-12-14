//! Runs the check of the Mac's agent, `templates/sim_agent.py`, that needs no
//! Mac. The agent is Python, so the check is too: `tests/sim_agent_check.py`.

use std::path::Path;
use std::process::Command;

/// The first of the usual names under which Python 3 starts here.
fn python() -> Option<&'static str> {
    ["python", "python3", "py"].into_iter().find(|name| {
        Command::new(name)
            .arg("--version")
            .output()
            .is_ok_and(|out| {
                out.status.success() && String::from_utf8_lossy(&out.stdout).starts_with("Python 3")
            })
    })
}

#[test]
fn the_macs_agent_passes_its_check() {
    let Some(python) = python() else {
        // On GitHub there is always a Python, so a missing one is a mistake
        // in the workflow and not a reason to skip.
        assert!(
            std::env::var_os("GITHUB_ACTIONS").is_none(),
            "Python 3 was not found, so the Mac's agent was not checked"
        );
        eprintln!("skipped: Python 3 was not found, so the Mac's agent was not checked");
        return;
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let runtime = Command::new(python)
        .arg(root.join("tests").join("sim_runtime_check.py"))
        .output()
        .unwrap();
    assert!(
        runtime.status.success(),
        "simulator runtime checks failed:\n{}",
        String::from_utf8_lossy(&runtime.stderr)
    );
    let out = Command::new(python)
        .arg(root.join("tests").join("sim_agent_check.py"))
        .arg(root.join("templates").join("sim_agent.py"))
        // The agent refuses to start without a token; any will do here.
        .env("SESSION_TOKEN", "x")
        .output()
        .unwrap();
    let (said, complained) = (
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert!(
        out.status.success() && said.trim_end().ends_with("ok"),
        "the agent's check failed:\n{said}\n{complained}"
    );
}
