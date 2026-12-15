use super::*;

fn row(name: &str, id: &str, kind: &str, plans: &[&str]) -> Dictionary {
    let mut row = Dictionary::new();
    row.insert("teamId".into(), id.into());
    row.insert("type".into(), kind.into());
    row.insert("name".into(), name.into());
    row.insert("status".into(), "active".into());
    let plans = plans.iter().map(|plan| {
        let mut membership = Dictionary::new();
        membership.insert("name".into(), (*plan).into());
        Value::Dictionary(membership)
    });
    row.insert("memberships".into(), Value::Array(plans.collect()));
    row
}

fn personal() -> Dictionary {
    row(
        "Test User",
        "FREE000001",
        "Individual",
        &["Xcode Free Provisioning Program"],
    )
}

fn company() -> Dictionary {
    row(
        "Example Company",
        "TEAM000001",
        "Company/Organization",
        &["Apple Developer Program"],
    )
}

// Only the choice and its confirmation are simulated. No Apple login or
// network connection is needed to exercise either team.
fn select(
    rows: &[Dictionary],
    method: Signing,
    answers: &[&str],
) -> Result<Option<Choice>, String> {
    let mut answers = answers.iter();
    let result = choose(rows, method, "org.example.Demo", "Test phone", |_| {
        Ok(answers.next().expect("unexpected question").to_string())
    });
    assert!(answers.next().is_none(), "skipped a question");
    result
}

#[test]
fn the_same_apple_id_can_choose_either_team_in_either_order() {
    for rows in [[personal(), company()], [company(), personal()]] {
        for (number, row) in rows.iter().enumerate() {
            let choice = select(&rows, Signing::Automatic, &[&(number + 1).to_string(), "y"])
                .unwrap()
                .unwrap();
            assert_eq!(choice.team.team_id, row["teamId"].as_string().unwrap());
            assert!(choice.label().contains(&choice.team.team_id));
            if choice.team.team_id == "TEAM000001" {
                assert!(choice.label().contains("Example Company"));
                assert!(choice.label().contains("Organization"));
                assert!(!choice.is_free());
                assert_eq!(
                    choice.installed_id("org.example.Demo"),
                    "org.example.Demo.TEAM000001"
                );
            } else {
                assert!(choice.is_free());
                assert!(choice.label().contains("Personal Team"));
                assert_eq!(
                    choice.installed_id("org.example.Demo"),
                    "org.example.Demo.FREE000001"
                );
            }
        }
    }
}

#[test]
fn no_default_team_and_no_registration_without_confirmation() {
    let rows = [company(), personal()];
    for answers in [
        &[""][..],
        &["2", ""],
        &["1", "n"],
        &["1,2", "0", "3", "no", ""],
    ] {
        assert!(select(&rows, Signing::Automatic, answers)
            .unwrap()
            .is_none());
    }
    let choice = select(&rows, Signing::Automatic, &["bad", "2", "Y"])
        .unwrap()
        .unwrap();
    assert_eq!(choice.team.team_id, "FREE000001");
    assert!(choose(
        &rows,
        Signing::Automatic,
        "org.example.Demo",
        "Phone",
        |_| Err("closed".into())
    )
    .is_err());
}

#[test]
fn automatic_signing_uses_the_selected_team_suffix_only_once() {
    let company = Choice::read(&company()).unwrap();
    let expected = "org.example.Demo.TEAM000001";
    for input in [
        "org.example.Demo",
        expected,
        "org.example.Demo.TEAM000001.TEAM000001",
    ] {
        assert_eq!(company.signing_base(input), "org.example.Demo");
        assert_eq!(company.installed_id(input), expected);
    }
    let other = "org.example.Demo.OTHER00001";
    assert_eq!(company.signing_base(other), other);
    assert_eq!(company.installed_id(other), format!("{other}.TEAM000001"));
}

#[test]
fn even_a_single_company_team_requires_approval() {
    assert!(select(&[company()], Signing::Automatic, &[""])
        .unwrap()
        .is_none());
    let selected = select(&[company()], Signing::Automatic, &["yes"])
        .unwrap()
        .unwrap();
    assert_eq!(selected.team.team_id, "TEAM000001");
    assert!(!selected.is_free());
}

#[test]
fn unknown_or_paid_individual_membership_is_selectable_but_never_treated_as_free() {
    let mut unknown = personal();
    unknown.remove("memberships");
    let paid = row(
        "Test User",
        "PAID000001",
        "Individual",
        &["Apple Developer Program"],
    );
    let mixed = row(
        "Test User",
        "BOTH000001",
        "Individual",
        &["Xcode Free Provisioning Program", "Apple Developer Program"],
    );
    for team in [unknown, paid, mixed] {
        let rows = [team];
        let selected = select(&rows, Signing::Automatic, &["y"]).unwrap().unwrap();
        assert!(!selected.is_free());
        assert!(select(&rows, Signing::Personal, &[]).is_err());
    }
}

#[test]
fn missing_inactive_and_invalid_teams_cannot_be_chosen() {
    let mut inactive = personal();
    inactive.insert("status".into(), "inactive".into());
    let mut invalid = personal();
    invalid.insert("teamId".into(), "../bad".into());
    assert!(select(&[], Signing::Automatic, &[]).is_err());
    assert!(select(
        &[Dictionary::new(), inactive.clone(), invalid],
        Signing::Automatic,
        &[]
    )
    .is_err());
    let selected = select(&[inactive, company()], Signing::Automatic, &["y"])
        .unwrap()
        .unwrap();
    assert_eq!(selected.team.team_id, "TEAM000001");
}

#[test]
fn older_personal_only_commands_cannot_select_a_company_or_an_ambiguous_team() {
    assert!(select(&[company()], Signing::Personal, &[]).is_err());
    assert!(select(&[personal(), personal()], Signing::Personal, &[]).is_err());
    assert!(select(&[company(), personal()], Signing::Personal, &["y"])
        .unwrap()
        .unwrap()
        .is_free());
}
