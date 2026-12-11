//! A probe for a possible `swiftbridge install`: can a Windows PC, with an
//! iPhone on a USB cable and a free Apple ID, sign an unsigned `.ipa` and
//! put it on the phone, using the `isideload` crate?
//!
//!   sideload-probe devices           lists the iPhones this PC can see
//!   sideload-probe install App.ipa   signs the .ipa and installs it
//!
//! `devices` needs no Apple ID. `install` asks for one at the terminal: the
//! password is read from the console with nothing shown, is handed to
//! isideload's sign-in, and is never taken from an argument, a file or the
//! environment, never written anywhere and never printed.

use idevice::lockdown::LockdownClient;
use idevice::provider::IdeviceProvider;
use idevice::usbmuxd::{Connection, UsbmuxdAddr, UsbmuxdConnection, UsbmuxdDevice};
use idevice::IdeviceService;
use isideload::anisette::remote_v3::{RemoteV3AnisetteProvider, DEFAULT_ANISETTE_V3_URL};
use isideload::auth::apple_account::{
    AppleAccount, TwoFactorCallbackParams, TwoFactorCallbackResponse,
};
use isideload::dev::certificates::DevelopmentCertificate;
use isideload::dev::developer_session::DeveloperSession;
use isideload::dev::teams::DeveloperTeam;
use isideload::sideload::builder::MaxCertsBehavior;
use isideload::sideload::{SideloaderBuilder, TeamSelection};
use isideload::util::callbacks::ExtensionsBehaviorCallbackBox;
use isideload::util::keyring_storage::KeyringStorage;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use tracing_subscriber::filter::LevelFilter;

/// The name this probe gives itself: to the iPhone, on the signing
/// certificate it asks Apple for, and in the Windows Credential Manager.
const NAME: &str = "swiftbridge-sideload-probe";

const USAGE: &str = "\
A probe for a possible `swiftbridge install`. It is not part of SwiftBridge.

  sideload-probe devices
      Lists the iPhones and iPads this PC can see. Needs no Apple ID.

  sideload-probe install <app.ipa> [--udid <UDID>] [--anisette <URL>] [--verbose]
      Signs the .ipa with your Apple ID and installs it on the iPhone on the
      USB cable. Asks for the Apple ID and its password at the terminal.

      --udid <UDID>      which device, when more than one is on a cable
      --anisette <URL>   another anisette server than the default one
      --verbose          show isideload's own progress lines";

/// What the command line asked for.
#[derive(Debug, PartialEq)]
enum Command {
    Help,
    Devices,
    Install(InstallArgs),
}

#[derive(Debug, PartialEq)]
struct InstallArgs {
    ipa: PathBuf,
    udid: Option<String>,
    anisette: Option<String>,
    verbose: bool,
}

/// Reads the command line. There is deliberately no option for the Apple ID
/// or its password.
fn parse_args(args: &[String]) -> Result<Command, String> {
    let mut rest = args.iter();
    match rest.next().map(String::as_str) {
        None | Some("help" | "--help" | "-h") => Ok(Command::Help),
        Some("devices") => match rest.next() {
            None => Ok(Command::Devices),
            Some(extra) => Err(format!("`devices` takes nothing else, but got `{extra}`")),
        },
        Some("install") => {
            let mut ipa = None;
            let mut udid = None;
            let mut anisette = None;
            let mut verbose = false;
            while let Some(arg) = rest.next() {
                match arg.as_str() {
                    "--verbose" => verbose = true,
                    "--udid" => udid = Some(value_of("--udid", rest.next())?),
                    "--anisette" => anisette = Some(value_of("--anisette", rest.next())?),
                    other if other.starts_with('-') => {
                        return Err(format!("unknown option `{other}`"));
                    }
                    other if ipa.is_none() => ipa = Some(PathBuf::from(other)),
                    other => return Err(format!("one .ipa at a time, but also got `{other}`")),
                }
            }
            let ipa = ipa.ok_or("`install` needs the path of an .ipa")?;
            Ok(Command::Install(InstallArgs {
                ipa,
                udid,
                anisette,
                verbose,
            }))
        }
        Some(other) => Err(format!("unknown command `{other}`")),
    }
}

fn value_of(option: &str, value: Option<&String>) -> Result<String, String> {
    match value {
        Some(value) if !value.starts_with('-') => Ok(value.clone()),
        _ => Err(format!("`{option}` needs a value after it")),
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    // isideload prints the raw answers from Apple inside its errors when this
    // variable is set. Those answers hold sign-in tokens, so it is ignored.
    std::env::remove_var("DEBUG_SENSITIVE");

    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match parse_args(&args) {
        Ok(Command::Help) => {
            println!("{USAGE}");
            Ok(())
        }
        Ok(Command::Devices) => devices().await,
        Ok(Command::Install(args)) => install(args).await,
        Err(problem) => Err(format!("{problem}\n\n{USAGE}")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(problem) => {
            eprintln!("error: {problem}");
            ExitCode::FAILURE
        }
    }
}

// ---------------------------------------------------------------------------
// Devices
// ---------------------------------------------------------------------------

/// What could be learned about one device without an Apple ID.
struct Phone {
    device: UsbmuxdDevice,
    name: Option<String>,
    model: Option<String>,
    ios: Option<String>,
    /// Whether the phone has been told to trust this PC. Without that,
    /// nothing can be installed on it.
    trusted: bool,
}

impl Phone {
    fn on_usb(&self) -> bool {
        self.device.connection_type == Connection::Usb
    }

    fn summary(&self) -> String {
        let name = self.name.as_deref().unwrap_or("(name not readable)");
        let mut line = format!("{name}  ·  {}", self.device.udid);
        if let Some(model) = &self.model {
            line.push_str(&format!("  ·  {model}"));
        }
        if let Some(ios) = &self.ios {
            line.push_str(&format!("  ·  iOS {ios}"));
        }
        line.push_str(match &self.device.connection_type {
            Connection::Usb => "  ·  USB",
            Connection::Network(_) => "  ·  Wi-Fi",
            Connection::Unknown(_) => "  ·  unknown connection",
        });
        if !self.trusted {
            line.push_str("  ·  does not trust this PC yet");
        }
        line
    }
}

/// Asks Apple's Windows service which devices are connected.
///
/// On Windows there is no other way in: the service is the Apple Mobile
/// Device Service, which comes with iTunes or with the "Apple Devices" app
/// from the Microsoft Store, and listens on 127.0.0.1:27015.
async fn connected_phones() -> Result<Vec<Phone>, String> {
    let mut service = UsbmuxdConnection::default().await.map_err(|e| {
        format!(
            "cannot reach Apple's device service on this PC ({e}).\n\
             It comes with iTunes or with the \"Apple Devices\" app from the Microsoft Store.\n\
             Install one of them, or open it if it is already installed, then plug the\n\
             iPhone in and try again."
        )
    })?;
    let devices = service
        .get_devices()
        .await
        .map_err(|e| format!("Apple's device service did not list its devices: {e}"))?;

    let mut phones = Vec::new();
    for device in devices {
        phones.push(describe(device).await);
    }
    Ok(phones)
}

/// Reads a device's name, model and iOS version, and finds out whether it
/// trusts this PC. A device that will not say is still listed.
async fn describe(device: UsbmuxdDevice) -> Phone {
    let provider = device.to_provider(UsbmuxdAddr::default(), NAME);
    let mut phone = Phone {
        device,
        name: None,
        model: None,
        ios: None,
        trusted: false,
    };
    let Ok(mut lockdown) = LockdownClient::connect(&provider).await else {
        return phone;
    };
    // The name is given to anyone; the rest only inside a trusted session.
    phone.name = read_text(&mut lockdown, "DeviceName").await;
    if let Ok(pairing) = provider.get_pairing_file().await {
        phone.trusted = lockdown.start_session(&pairing).await.is_ok();
    }
    phone.model = read_text(&mut lockdown, "ProductType").await;
    phone.ios = read_text(&mut lockdown, "ProductVersion").await;
    phone
}

async fn read_text(lockdown: &mut LockdownClient, key: &str) -> Option<String> {
    let value = lockdown.get_value(Some(key), None).await.ok()?;
    value.as_string().map(str::to_string)
}

async fn devices() -> Result<(), String> {
    let phones = connected_phones().await?;
    if phones.is_empty() {
        println!("Apple's device service is running, but no device is connected.");
        println!("Plug the iPhone in with a cable, unlock it, and tap Trust.");
        return Ok(());
    }
    println!(
        "{} device{} connected:",
        phones.len(),
        if phones.len() == 1 { "" } else { "s" }
    );
    for phone in &phones {
        println!("  {}", phone.summary());
    }
    Ok(())
}

/// Picks the device to install on: the one named, or the only one on a cable.
fn choose_phone(phones: Vec<Phone>, udid: Option<&str>) -> Result<Phone, String> {
    let mut on_usb: Vec<Phone> = phones.into_iter().filter(Phone::on_usb).collect();
    if let Some(udid) = udid {
        return on_usb
            .into_iter()
            .find(|phone| phone.device.udid.eq_ignore_ascii_case(udid))
            .ok_or(format!("no device with UDID {udid} is on a USB cable"));
    }
    match on_usb.len() {
        0 => Err("no iPhone is on a USB cable. Plug it in, unlock it, and tap Trust.".into()),
        1 => Ok(on_usb.remove(0)),
        _ => {
            let list: Vec<String> = on_usb
                .iter()
                .map(|p| format!("  {}", p.summary()))
                .collect();
            Err(format!(
                "more than one device is on a cable; name one with --udid:\n{}",
                list.join("\n")
            ))
        }
    }
}

// ---------------------------------------------------------------------------
// Install
// ---------------------------------------------------------------------------

async fn install(args: InstallArgs) -> Result<(), String> {
    // Everything that can be checked without an Apple ID is checked first, so
    // that nobody types a password only to hear that the cable is loose.
    if !args.ipa.is_file() {
        return Err(format!("there is no file at {}", args.ipa.display()));
    }
    if !std::io::stdin().is_terminal() {
        return Err("run this in a terminal: it asks for the Apple ID as it goes".into());
    }
    let phone = choose_phone(connected_phones().await?, args.udid.as_deref())?;
    if !phone.trusted {
        return Err(format!(
            "{} does not trust this PC yet. Unlock it, tap Trust when it asks, and try again.",
            phone.name.as_deref().unwrap_or("the device")
        ));
    }
    let anisette = args.anisette.as_deref().unwrap_or(DEFAULT_ANISETTE_V3_URL);

    println!("Device   {}", phone.summary());
    println!("App      {}", args.ipa.display());
    println!();
    println!("This signs in to Apple as Xcode would, from this PC, and then:");
    println!("  · registers this iPhone on your Apple ID as a development device");
    println!("  · asks Apple for a development certificate named \"{NAME}\"");
    println!("  · registers an app ID and an app group for the app");
    println!("A free Apple ID gets 7 days per signing, 3 such apps on a phone at a time,");
    println!("and 10 new app IDs per 7 days.");
    println!();
    println!("Your password stays on this PC. A helper server, {anisette},");
    println!("makes the \"this is a Mac\" data that Apple wants with a sign-in. It sees");
    println!("a made-up machine identifier and your IP address, not the Apple ID or password.");
    println!("The certificate's private key is kept in the Windows Credential Manager.");
    println!();
    if !ask("Continue? [y/N] ")?.eq_ignore_ascii_case("y") {
        println!("Stopped. Nothing was sent to Apple.");
        return Ok(());
    }

    let apple_id = ask("Apple ID (email): ")?;
    if apple_id.is_empty() {
        return Err("no Apple ID given".into());
    }
    // Read from the console itself, with nothing shown while typing.
    let password = rpassword::prompt_password("Password (not shown): ")
        .map_err(|e| format!("could not read the password from the console: {e}"))?;
    if password.is_empty() {
        return Err("no password given".into());
    }

    // isideload's own lines: warnings always, its progress with --verbose. It
    // shortens the Apple ID in them and never puts the password in one.
    tracing_subscriber::fmt()
        .with_max_level(if args.verbose {
            LevelFilter::INFO
        } else {
            LevelFilter::WARN
        })
        .with_writer(std::io::stderr)
        .init();
    // The iPhone and the anisette server are both spoken to with rustls, which
    // has to be told once which cryptography library to use. rustls now
    // prefers aws-lc-rs to ring, but that one needs cmake and nasm to build
    // on Windows, and ring needs nothing beyond the C compiler Rust already
    // uses.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    isideload::init().map_err(|e| format!("isideload could not start: {e}"))?;

    println!();
    println!("Signing in to Apple…");
    let anisette_provider = RemoteV3AnisetteProvider::default_provider()
        .map_err(|e| format!("could not set up the anisette helper: {e}"))?
        .set_url(anisette)
        .set_storage(Box::new(KeyringStorage::new(NAME.to_string())));
    let signed_in = AppleAccount::builder(&apple_id)
        .anisette_provider(anisette_provider)
        .login(&password, two_factor)
        .await;
    drop(password);
    let mut account = signed_in.map_err(|e| format!("Apple did not accept the sign-in.\n{e}"))?;

    let session = DeveloperSession::from_account(&mut account)
        .await
        .map_err(|e| format!("signed in, but Apple gave no developer session.\n{e}"))?;

    let mut sideloader =
        SideloaderBuilder::<_, ExtensionsBehaviorCallbackBox>::new(session, apple_id.clone())
            .team_selection(TeamSelection::PromptOnce(choose_team))
            .max_certs_behavior(MaxCertsBehavior::Prompt(choose_certificates_to_revoke))
            .storage(Box::new(KeyringStorage::new(NAME.to_string())))
            .machine_name(NAME.to_string())
            .build();

    println!("Signing and installing…");
    let provider = phone.device.to_provider(UsbmuxdAddr::default(), NAME);
    let installed = sideloader
        .install_app(
            &provider,
            args.ipa.clone(),
            // No request for the "increased memory limit" capability.
            false,
            None::<fn(f32) -> std::future::Ready<()>>,
            None,
        )
        .await;
    remove_unpacked_copy(&args.ipa);
    installed.map_err(|e| format!("the app was not installed.\n{e}"))?;

    println!();
    println!("Installed. On the iPhone, the first time:");
    println!("  · Settings › General › VPN & Device Management: trust your Apple ID");
    println!("  · Settings › Privacy & Security › Developer Mode: turn it on (iOS 16 and later)");
    println!("The app stops opening after 7 days; installing it again renews it.");
    Ok(())
}

/// isideload unpacks the .ipa into the temp folder and leaves that behind.
fn remove_unpacked_copy(ipa: &Path) {
    if let Some(name) = ipa.file_name() {
        let mut folder = name.to_os_string();
        folder.push("_extracted");
        let _ = std::fs::remove_dir_all(std::env::temp_dir().join(folder));
    }
}

/// Prints a question and reads one line typed at the terminal.
fn ask(question: &str) -> Result<String, String> {
    print!("{question}");
    std::io::stdout().flush().map_err(|e| e.to_string())?;
    let mut answer = String::new();
    std::io::stdin()
        .read_line(&mut answer)
        .map_err(|e| format!("could not read from the terminal: {e}"))?;
    Ok(answer.trim().to_string())
}

// ---------------------------------------------------------------------------
// Questions isideload asks along the way
// ---------------------------------------------------------------------------

/// Called by isideload each time Apple wants a two-factor code.
async fn two_factor(
    params: TwoFactorCallbackParams,
) -> Result<TwoFactorCallbackResponse, rootcause::Report> {
    println!();
    if let Some(problem) = &params.last_error {
        println!("Apple said: {problem}");
    }
    let sent_to = params
        .selected_number_id
        .filter(|_| params.sms)
        .and_then(|id| params.numbers.iter().find(|number| number.id == id))
        .map(|number| number.number_with_dial_code.clone());
    if params.unknown {
        println!("That way of getting a code did not work. Choose another:");
    } else if let Some(number) = &sent_to {
        println!("Apple sent a code by text message to {number}.");
    } else {
        println!("Apple sent a code to your other Apple devices.");
    }
    if !params.unknown {
        println!("  type the code, or");
        println!("  r   to have it sent again");
    }
    if params.unknown || params.sms {
        println!("  d   to have a code shown on your Apple devices");
    }
    for number in &params.numbers {
        if Some(number.id) != params.selected_number_id {
            println!(
                "  p{}  to get a text message on {}",
                number.id, number.number_with_dial_code
            );
        }
    }
    println!("  (empty to stop)");

    let typed = ask("> ").unwrap_or_default();
    Ok(two_factor_answer(&typed, params.unknown))
}

/// Turns what was typed at the two-factor question into an answer for
/// isideload. `no_code_yet` is when no code has been sent that could be typed.
fn two_factor_answer(typed: &str, no_code_yet: bool) -> TwoFactorCallbackResponse {
    let typed = typed.trim();
    if typed.is_empty() {
        return TwoFactorCallbackResponse::Abort;
    }
    if typed.eq_ignore_ascii_case("d") {
        return TwoFactorCallbackResponse::SendToDevices;
    }
    if let Some(id) = typed.strip_prefix(['p', 'P']) {
        if let Ok(id) = id.parse() {
            return TwoFactorCallbackResponse::SendSms(id);
        }
    }
    if no_code_yet {
        // There is nothing a code or a resend could apply to.
        return TwoFactorCallbackResponse::Abort;
    }
    if typed.eq_ignore_ascii_case("r") {
        return TwoFactorCallbackResponse::ResendCode;
    }
    // Codes are shown as "123 456"; Apple wants the digits alone.
    TwoFactorCallbackResponse::SubmitCode(typed.split_whitespace().collect())
}

/// A free Apple ID has one team, and isideload takes it without asking. This
/// is only called for an Apple ID that belongs to more than one. isideload
/// asks for exactly this shape of function, `&Vec` included.
#[allow(clippy::ptr_arg)]
fn choose_team(teams: &Vec<DeveloperTeam>) -> Option<String> {
    println!();
    println!("This Apple ID belongs to more than one team:");
    for (index, team) in teams.iter().enumerate() {
        println!(
            "  {}  {} ({})",
            index + 1,
            team.name.as_deref().unwrap_or("unnamed"),
            team.team_id
        );
    }
    let typed = ask("Which one? ").ok()?;
    let choice = numbers_between(&typed, teams.len()).into_iter().next()?;
    Some(teams[choice - 1].team_id.clone())
}

/// Called when Apple refuses a new certificate because the Apple ID already
/// has as many as it may. Returns the serial numbers to revoke, or `None`
/// to stop. Nothing is ever revoked without being chosen here.
async fn choose_certificates_to_revoke(
    certificates: Vec<DevelopmentCertificate>,
) -> Result<Option<Vec<String>>, rootcause::Report> {
    println!();
    println!("This Apple ID already has as many development certificates as it may.");
    println!("Revoking one stops the apps that were signed with it from opening,");
    println!("for example apps put on a phone by Sideloadly or AltStore.");
    for (index, certificate) in certificates.iter().enumerate() {
        println!(
            "  {}  {} · made by {}",
            index + 1,
            certificate.name.as_deref().unwrap_or("unnamed"),
            certificate
                .machine_name
                .as_deref()
                .unwrap_or("an unknown program"),
        );
    }
    let typed = ask("Numbers to revoke, with commas between (empty to stop): ").unwrap_or_default();
    let serials: Vec<String> = numbers_between(&typed, certificates.len())
        .into_iter()
        .filter_map(|number| certificates[number - 1].serial_number.clone())
        .collect();
    Ok(if serials.is_empty() {
        None
    } else {
        Some(serials)
    })
}

/// The numbers from 1 to `max` in a line such as "1, 3". Anything else in
/// the line is left out.
fn numbers_between(typed: &str, max: usize) -> Vec<usize> {
    typed
        .split(',')
        .filter_map(|part| part.trim().parse::<usize>().ok())
        .filter(|number| (1..=max).contains(number))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn no_arguments_shows_the_help() {
        assert_eq!(parse_args(&[]), Ok(Command::Help));
        assert_eq!(parse_args(&args("--help")), Ok(Command::Help));
    }

    #[test]
    fn devices_takes_nothing_else() {
        assert_eq!(parse_args(&args("devices")), Ok(Command::Devices));
        assert!(parse_args(&args("devices extra")).is_err());
    }

    #[test]
    fn install_reads_the_ipa_and_its_options() {
        let parsed = parse_args(&args(
            "install App.ipa --udid 0000-AB --anisette https://example.test --verbose",
        ));
        assert_eq!(
            parsed,
            Ok(Command::Install(InstallArgs {
                ipa: PathBuf::from("App.ipa"),
                udid: Some("0000-AB".to_string()),
                anisette: Some("https://example.test".to_string()),
                verbose: true,
            }))
        );
    }

    #[test]
    fn install_needs_an_ipa() {
        assert!(parse_args(&args("install")).is_err());
        assert!(parse_args(&args("install --verbose")).is_err());
        assert!(parse_args(&args("install --udid")).is_err());
        assert!(parse_args(&args("install One.ipa Two.ipa")).is_err());
    }

    /// The Apple ID and its password can only be typed at the terminal.
    #[test]
    fn there_is_no_option_for_the_apple_id_or_the_password() {
        for option in ["--apple-id", "--email", "--password", "-p"] {
            let line = format!("install App.ipa {option} something");
            assert!(parse_args(&args(&line)).is_err(), "{option} was accepted");
        }
    }

    #[test]
    fn a_code_is_sent_as_digits_alone() {
        assert!(matches!(
            two_factor_answer(" 123 456 \n", false),
            TwoFactorCallbackResponse::SubmitCode(code) if code == "123456"
        ));
    }

    #[test]
    fn letters_choose_another_way_to_get_a_code() {
        assert!(matches!(
            two_factor_answer("d", false),
            TwoFactorCallbackResponse::SendToDevices
        ));
        assert!(matches!(
            two_factor_answer("r", false),
            TwoFactorCallbackResponse::ResendCode
        ));
        assert!(matches!(
            two_factor_answer("p2", false),
            TwoFactorCallbackResponse::SendSms(2)
        ));
    }

    #[test]
    fn nothing_typed_stops_the_sign_in() {
        assert!(matches!(
            two_factor_answer("", false),
            TwoFactorCallbackResponse::Abort
        ));
    }

    /// isideload gives up with an error when it is handed a code or a resend
    /// while no code has been sent, so those stop the sign-in cleanly instead.
    #[test]
    fn with_no_code_sent_only_a_new_way_is_an_answer() {
        assert!(matches!(
            two_factor_answer("123456", true),
            TwoFactorCallbackResponse::Abort
        ));
        assert!(matches!(
            two_factor_answer("r", true),
            TwoFactorCallbackResponse::Abort
        ));
        assert!(matches!(
            two_factor_answer("d", true),
            TwoFactorCallbackResponse::SendToDevices
        ));
    }

    #[test]
    fn only_numbers_on_the_list_are_taken() {
        assert_eq!(numbers_between("1, 3", 3), vec![1, 3]);
        assert_eq!(numbers_between("0, 4, x, 2", 3), vec![2]);
        assert!(numbers_between("", 3).is_empty());
    }
}
