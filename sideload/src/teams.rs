//! Pick a team after sign-in but before registering anything. A name or an
//! "Individual" type alone cannot distinguish free and paid memberships.
use crate::Signing;
use isideload::dev::teams::DeveloperTeam;
use plist::{Dictionary, Value};

#[cfg(test)]
mod tests;

pub(super) struct Choice {
    pub team: DeveloperTeam,
    kind: Kind,
}

#[derive(PartialEq)]
enum Kind {
    Personal,
    Organization,
    Paid,
    Other,
}

impl Choice {
    fn read(row: &Dictionary) -> Option<Self> {
        let text = |key: &str| row.get(key).and_then(Value::as_string).map(str::trim);
        let id = text("teamId")?;
        if id.is_empty()
            || !id.bytes().all(|c| c.is_ascii_alphanumeric())
            || text("status").is_some_and(|s| !s.eq_ignore_ascii_case("active"))
        {
            return None;
        }

        // Some responses omit memberships. Still let the owner choose that
        // team by name and ID, without assuming free limits or permissions.
        let membership = match row
            .get("memberships")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
        {
            Some([m]) => m
                .as_dictionary()
                .and_then(|d| d.get("name"))
                .and_then(Value::as_string),
            _ => None,
        };
        let kind = match text("type")
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "individual"
                if membership
                    .is_some_and(|m| m.eq_ignore_ascii_case("Xcode Free Provisioning Program")) =>
            {
                Kind::Personal
            }
            "company/organization" | "company" | "organization" => Kind::Organization,
            _ if membership.is_some_and(|m| m.eq_ignore_ascii_case("Apple Developer Program")) => {
                Kind::Paid
            }
            _ => Kind::Other,
        };
        Some(Self {
            team: DeveloperTeam {
                name: text("name").map(str::to_owned),
                team_id: id.to_owned(),
                r#type: text("type").map(str::to_owned),
                status: text("status").map(str::to_owned),
            },
            kind,
        })
    }

    pub fn is_free(&self) -> bool {
        self.kind == Kind::Personal
    }

    // isideload 0.6 always appends the chosen team ID. A previously signed
    // copy or an archive made for TestFlight may already carry that suffix.
    pub fn signing_base<'a>(&self, bundle: &'a str) -> &'a str {
        let mut base = bundle;
        while let Some((rest, last)) = base.rsplit_once('.') {
            if !last.eq_ignore_ascii_case(&self.team.team_id)
                || rest.is_empty()
                || rest.ends_with('.')
            {
                break;
            }
            base = rest;
        }
        base
    }

    pub fn installed_id(&self, bundle: &str) -> String {
        format!("{}.{}", self.signing_base(bundle), self.team.team_id)
    }

    fn label(&self) -> String {
        let name = self
            .team
            .name
            .as_deref()
            .filter(|n| !n.is_empty())
            .unwrap_or("Unnamed team");
        let name: String = name.chars().filter(|c| !c.is_control()).collect();
        let kind = match self.kind {
            Kind::Personal => " · Personal Team (free)",
            Kind::Organization => " · Organization",
            Kind::Paid => " · Apple Developer Program",
            Kind::Other => "",
        };
        format!("{name} ({}){kind}", self.team.team_id)
    }
}

/// A single team needs confirmation too. Enter never chooses the first
/// team, and a previous choice is not carried over to a different install.
pub(super) fn choose(
    rows: &[Dictionary],
    method: Signing,
    bundle: &str,
    phone: &str,
    mut ask: impl FnMut(&str) -> Result<String, String>,
) -> Result<Option<Choice>, String> {
    let mut choices: Vec<_> = rows.iter().filter_map(Choice::read).collect();
    if method == Signing::Personal {
        choices.retain(Choice::is_free);
        if choices.len() != 1 {
            return Err(
                "Apple did not identify one free personal team. Use Automatic signing to choose a team."
                    .into(),
            );
        }
    }

    let index = match choices.len() {
        0 => return Err(
            "Apple returned no active teams. Check your team membership. Nothing was registered."
                .into(),
        ),
        1 => 0,
        count => {
            println!("\nWhich team should sign this app?");
            for (i, team) in choices.iter().enumerate() {
                println!("  {}  {}", i + 1, team.label());
            }
            loop {
                let answer = ask("Team number (Enter to cancel): ")?;
                if answer.trim().is_empty() {
                    return Ok(None);
                }
                if let Ok(number) = answer.trim().parse::<usize>() {
                    if (1..=count).contains(&number) {
                        break number - 1;
                    }
                }
                println!("Choose one number from 1 to {count}, or press Enter to cancel.");
            }
        }
    };
    let choice = choices.remove(index);
    println!();
    println!("Team              {}", choice.label());
    println!("iPhone            {phone}");
    println!("Installed bundle  {}", choice.installed_id(bundle));
    println!();
    println!("On this team, SwiftBridge can register the iPhone, app ID and app group,");
    println!("and request a development certificate and provisioning profile.");
    if choice.is_free() {
        println!("Free team limits apply. Renew after 7 days, with up to 3 apps on the phone");
        println!("and 10 new app IDs in 7 days.");
    } else {
        println!("Only continue if you have permission to make these changes on this team.");
    }
    let confirm = ask("Use this team to sign and install? [y/N] ")?;
    Ok(crate::confirmed(&confirm).then_some(choice))
}
