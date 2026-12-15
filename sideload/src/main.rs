//! The sideload helper: the optional part of SwiftBridge that signs an
//! unsigned `.ipa` on Windows and puts it on an iPhone on a USB cable.
//! Automatic signing uses isideload for personal and paid teams. Manual
//! signing uses local files and never asks Apple for a team or certificate.
//!
//! `swiftbridge install` downloads this program when the user asks for it
//! and has agreed to its warnings, and then runs it with the terminal
//! attached. It is a program of its own and can be run by hand as well:
//!
//!   swiftbridge-sideload install App.ipa   signs the .ipa and installs it
//!   swiftbridge-sideload devices           lists the iPhones this PC can see
//!   swiftbridge-sideload check             says whether Apple's device service answers
//!   swiftbridge-sideload helper            checks that the helper server answers
//!   swiftbridge-sideload forget            removes what it kept on this PC
//!   swiftbridge-sideload licenses          shows the licences of what it is built from
//!
//! Only automatic signing needs an Apple ID, and it asks at the terminal: the
//! password is read from the console with nothing shown, is handed to
//! isideload's sign-in, and is never taken from an argument, a file or the
//! environment, never written anywhere and never printed. SwiftBridge itself
//! never sees it: all it passes on is the app and the options below.

mod developer;
mod ipa;
mod teams;

use idevice::lockdown::LockdownClient;
use idevice::provider::IdeviceProvider;
use idevice::usbmuxd::{Connection, UsbmuxdAddr, UsbmuxdConnection, UsbmuxdDevice};
use idevice::IdeviceService;
use isideload::anisette::remote_v3::{
    RemoteV3AnisetteProvider, ANISETTE_STATE_KEY, DEFAULT_ANISETTE_V3_URL,
};
use isideload::anisette::AnisetteDataGenerator;
use isideload::auth::apple_account::{
    AppleAccount, TwoFactorCallbackParams, TwoFactorCallbackResponse,
};
use isideload::auth::grandslam::GrandSlam;
use isideload::dev::certificates::DevelopmentCertificate;
use isideload::dev::developer_session::DeveloperSession;
use isideload::dev::device_type::{dev_url, DeveloperDeviceType};
use isideload::dev::devices::DevicesApi;
use isideload::sideload::builder::MaxCertsBehavior;
use isideload::sideload::SideloaderBuilder;
use isideload::util::callbacks::ExtensionsBehaviorCallbackBox;
use isideload::util::device::IdeviceInfo;
use isideload::util::keyring_storage::KeyringStorage;
use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::RwLock;
use tracing_subscriber::filter::LevelFilter;

/// The name this program gives itself: to the iPhone, on the signing
/// certificate it asks Apple for, and in the Windows Credential Manager.
const NAME: &str = "swiftbridge-sideload";

/// The name it had while it was still a probe. What was kept under that name
/// is cleared by `forget` as well.
const EARLIER_NAME: &str = "swiftbridge-sideload-probe";

/// The licences of everything this program is built from, and where the
/// source of its LGPL component is. Travels inside the program, so that it
/// is there wherever the program goes.
const NOTICES: &str = include_str!("../NOTICES.md");

const USAGE: &str = "\
The sideload helper of SwiftBridge: puts an app on your own iPhone. It is an
optional part, and `swiftbridge install` runs it for you.

  swiftbridge-sideload install <app.ipa> [--automatic | --manual] [--udid <UDID>] [--verbose]
      Signs the app on this PC and installs it on the iPhone on the USB cable.

      --automatic        sign in and choose a personal or paid team (default)
      --manual           local .p12 and .mobileprovision, no Apple ID sign-in
      --udid <UDID>      which device, when more than one is on a cable
      --anisette <URL>   another anisette server (automatic signing only)
      --verbose          show progress

  swiftbridge-sideload devices
      Lists the iPhones and iPads this PC can see. Needs no Apple ID.

  swiftbridge-sideload check
      Says in one line whether Apple's device service answers on this PC.

  swiftbridge-sideload helper [--anisette <URL>] [--verbose]
      Checks that the helper (anisette) server answers, the step a sign-in
      starts with. Needs no Apple ID and sends nothing about you.

  swiftbridge-sideload forget [--yes]
      Removes what this program kept in the Windows Credential Manager: the
      signing keys, \"this is a Mac\" data and saved manual signing settings. Asks
      first, unless --yes is given. Changes nothing on your Apple ID.

  swiftbridge-sideload licenses
      Shows the licences of everything this program is built from.

  swiftbridge-sideload --version";

/// What the command line asked for.
#[derive(Debug, PartialEq)]
enum Command {
    Help,
    Version,
    SigningProtocol,
    Devices,
    Check,
    Forget {
        yes: bool,
    },
    Licenses,
    Helper {
        anisette: Option<String>,
        verbose: bool,
    },
    Install(InstallArgs),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Signing {
    Automatic,
    Manual,
    // Keep --personal from the earlier local build limited to free teams.
    Personal,
}

#[derive(Debug, PartialEq)]
struct InstallArgs {
    ipa: PathBuf,
    signing: Signing,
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
        Some("--version" | "-V") => Ok(Command::Version),
        Some("--signing-protocol") if rest.next().is_none() => Ok(Command::SigningProtocol),
        Some(alone @ ("devices" | "check" | "licenses")) => match rest.next() {
            None => Ok(match alone {
                "devices" => Command::Devices,
                "check" => Command::Check,
                _ => Command::Licenses,
            }),
            Some(extra) => Err(format!("`{alone}` takes nothing else, but got `{extra}`")),
        },
        Some("forget") => match (rest.next().map(String::as_str), rest.next()) {
            (None, _) => Ok(Command::Forget { yes: false }),
            (Some("--yes"), None) => Ok(Command::Forget { yes: true }),
            (Some(other), _) => Err(format!("`forget` takes only `--yes`, but got `{other}`")),
        },
        Some("helper") => {
            let mut anisette = None;
            let mut verbose = false;
            while let Some(arg) = rest.next() {
                match arg.as_str() {
                    "--verbose" => verbose = true,
                    "--anisette" => anisette = Some(value_of("--anisette", rest.next())?),
                    other => return Err(format!("`helper` does not take `{other}`")),
                }
            }
            Ok(Command::Helper { anisette, verbose })
        }
        Some("install") => {
            let mut ipa = None;
            let mut signing = None;
            let mut udid = None;
            let mut anisette = None;
            let mut verbose = false;
            while let Some(arg) = rest.next() {
                match arg.as_str() {
                    "--automatic" | "--manual" | "--personal" | "--developer" => {
                        let method = match arg.as_str() {
                            "--manual" | "--developer" => Signing::Manual,
                            "--personal" => Signing::Personal,
                            _ => Signing::Automatic,
                        };
                        if signing.replace(method).is_some() {
                            return Err(
                                "choose a single signing method, --automatic or --manual".into()
                            );
                        }
                    }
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
            let signing = signing.unwrap_or(Signing::Automatic);
            if signing == Signing::Manual && anisette.is_some() {
                return Err("--anisette is only for automatic signing".into());
            }
            Ok(Command::Install(InstallArgs {
                ipa,
                signing,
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
        Ok(Command::Version) => {
            // The form SwiftBridge reads, to see that the helper is at its
            // own version.
            println!("{NAME} {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Ok(Command::SigningProtocol) => {
            // Version 1 accepts explicit --automatic and --manual requests.
            println!("{NAME} signing-v1 {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Ok(Command::Licenses) => {
            // It is long, and whoever reads it may stop early (`| more`):
            // a closed pipe is no error.
            let _ = std::io::stdout().write_all(NOTICES.as_bytes());
            Ok(())
        }
        Ok(Command::Devices) => devices().await,
        Ok(Command::Check) => check().await,
        Ok(Command::Forget { yes }) => forget(yes),
        Ok(Command::Helper { anisette, verbose }) => helper(anisette, verbose).await,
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

/// `swiftbridge-sideload check`: whether Apple's device service answers, in
/// one line. This is what `swiftbridge doctor` asks. It only counts the
/// devices and does not talk to any of them, so it is quick whatever state
/// a phone is in.
async fn check() -> Result<(), String> {
    let unreachable = |e| format!("cannot reach Apple's device service on this PC ({e})");
    let mut service = UsbmuxdConnection::default().await.map_err(unreachable)?;
    let devices = service
        .get_devices()
        .await
        .map_err(|e| format!("Apple's device service did not list its devices: {e}"))?;
    println!("{}", service_summary(devices.len()));
    Ok(())
}

fn service_summary(devices: usize) -> String {
    let connected = match devices {
        0 => "no device is connected".to_string(),
        1 => "1 device is connected".to_string(),
        more => format!("{more} devices are connected"),
    };
    format!("Apple's device service answers; {connected}")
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
    if !std::io::stdin().is_terminal()
        || !std::io::stdout().is_terminal()
        || std::env::var_os("SWIFTBRIDGE_WINDOWLESS").is_some()
    {
        return Err("run this yourself in a terminal to choose and confirm the install".into());
    }
    if !args.ipa.is_file() {
        return Err(format!("there is no file at {}", args.ipa.display()));
    }
    // Both paths speak TLS to the iPhone. Only automatic signing needs to
    // start isideload or contact a server.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let phone = choose_phone(connected_phones().await?, args.udid.as_deref())?;
    if !phone.trusted {
        return Err(format!(
            "{} does not trust this PC yet. Unlock it, tap Trust when it asks, and try again.",
            phone.name.as_deref().unwrap_or("the device")
        ));
    }
    let app = ipa::App::unpack(&args.ipa)?;
    println!("Device   {}", phone.summary());
    println!("App      {}", args.ipa.display());
    println!("Bundle   {}", app.id);
    println!();
    if args.signing == Signing::Manual {
        return developer::install(&app, &phone, args.verbose).await;
    }
    let anisette = args.anisette.as_deref().unwrap_or(DEFAULT_ANISETTE_V3_URL);
    println!("Automatic signing");
    if args.signing == Signing::Personal {
        println!("Only a free personal team can be used with --personal.");
    } else {
        println!("Sign in to Apple, then choose a personal or paid team.");
    }
    println!("You will see the team and the app ID before anything is registered.");
    println!();
    println!("Your password goes only to Apple. A helper server, {anisette},");
    println!("makes the \"this is a Mac\" data that Apple wants with a sign-in. It sees");
    println!("a made-up machine identifier and your IP address, not the Apple ID or password.");
    println!("The certificate's private key is kept in the Windows Credential Manager.");
    println!();
    if !confirmed(&ask("Continue to Apple sign-in? [y/N] ")?) {
        println!("Stopped. Nothing was sent to Apple.");
        return Ok(());
    }

    start_isideload(args.verbose)?;

    // The slow and unsteady step goes first, while nothing has been typed:
    // nobody should enter a password only to hear that a server is slow.
    // Nothing about the user is in it, neither the Apple ID nor the password.
    println!();
    println!("Asking the helper server for the \"this is a Mac\" data (this can take a while)…");
    let generator = prepare_helper(anisette).await?;
    println!("  It answered.");
    println!();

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

    println!();
    println!("Signing in to Apple…");
    // 10 is isideload's own number of tries when Apple answers "too many
    // requests"; nothing is sent to Apple here yet.
    let mut account = AppleAccount::new(&apple_id, generator, false, None, Some(10))
        .await
        .map_err(|e| format!("{APPLE_NOT_REACHED}\n\n{e}"))?;
    // The data is good for a minute and typing takes longer. isideload asks
    // for it again by itself during the sign-in, without a second try, so it
    // is made fresh here, where a slow server can be asked again.
    let apple = account.grandslam_client.clone();
    fetch_anisette(&mut account.anisette_generator, &apple)
        .await
        .map_err(|details| helper_server_failure(anisette, PASSWORD_NOT_CHECKED, &details))?;
    // The sign-in itself is tried once and never again by this program: a
    // refused password or a two-factor step must not be repeated unasked.
    let signed_in = account.login(&password, two_factor).await;
    drop(password);
    signed_in.map_err(|e| sign_in_failure(anisette, &e.to_string()))?;

    // Typing a two-factor code takes a while as well.
    fetch_anisette(&mut account.anisette_generator, &apple)
        .await
        .map_err(|details| helper_server_failure(anisette, SIGNED_IN, &details))?;
    let mut session = DeveloperSession::from_account(&mut account)
        .await
        .map_err(|e| format!("signed in, but Apple gave no developer session.\n\n{e}"))?;

    // DeveloperTeam alone omits memberships. Read them for labels and free
    // team limits, then pass the confirmed team to both operations below.
    let teams: Vec<plist::Dictionary> = session
        .send_dev_request(
            &dev_url("listTeams", DeveloperDeviceType::Any),
            None,
            "teams",
        )
        .await
        .map_err(|e| install_failure(anisette, &e.to_string()))?;
    let Some(choice) = teams::choose(&teams, args.signing, &app.id, &phone.summary(), ask)? else {
        println!("Stopped. Nothing was registered or installed.");
        return Ok(());
    };
    let free = choice.is_free();
    let installed_id = choice.installed_id(&app.id);
    app.prepare_for_automatic(choice.signing_base(&app.id))?;
    let team = choice.team;
    let provider = phone.device.to_provider(UsbmuxdAddr::default(), NAME);
    let device = IdeviceInfo::from_device(&provider)
        .await
        .map_err(|e| e.to_string())?;
    if !device.udid.eq_ignore_ascii_case(&phone.device.udid) {
        return Err("the iPhone changed during sign-in. Reconnect it and try again.".into());
    }
    println!("Checking the iPhone's registration…");
    session
        .ensure_device_registered(&team, &device.name, &device.udid, None)
        .await
        .map_err(|e| provisioning_failure(anisette, &e.to_string(), free))?;
    // Never offer to revoke certificates on a shared or unrecognized team.
    let max_certs = if free {
        MaxCertsBehavior::Prompt(choose_certificates_to_revoke)
    } else {
        MaxCertsBehavior::Error
    };
    let mut sideloader =
        SideloaderBuilder::<_, ExtensionsBehaviorCallbackBox>::new(session, apple_id)
            .max_certs_behavior(max_certs)
            .storage(Box::new(KeyringStorage::new(NAME.to_string())))
            .machine_name(NAME.to_string())
            .build();

    println!("Getting the signing certificate and profile, then signing the app…");
    let (signed, _) = sideloader
        .sign_app(
            app.path.clone(),
            Some(team),
            // No request for the "increased memory limit" capability.
            false,
            None::<fn(f32) -> std::future::Ready<()>>,
            None,
            Some(&device.udid),
        )
        .await
        .map_err(|e| provisioning_failure(anisette, &e.to_string(), free))?;
    ipa::check_installed_id(&signed, &installed_id)?;
    println!("Installing over USB…");
    // The uploader calls back for every file and chunk, even when the
    // percentage has not changed. Keep the usual ten-percent steps.
    let last = std::sync::atomic::AtomicU64::new(0);
    isideload::sideload::install::install_app(&provider, &signed, |percent| {
        use std::sync::atomic::Ordering;
        if args.verbose && percent >= last.load(Ordering::Relaxed) + 10 {
            last.store(percent, Ordering::Relaxed);
            println!("  Installing over USB  {percent}%");
        }
    })
    .await
    .map_err(|e| install_failure(anisette, &e.to_string()))?;

    println!();
    println!("Installed. If asked, turn on Developer Mode in Settings › Privacy & Security.");
    if free {
        println!("If asked, trust your Apple ID in Settings › General › VPN & Device Management.");
    }
    if let Some(expires) = app.profile_expiry() {
        println!("Profile expires   {}", expires.to_xml_format());
    }
    if free {
        println!("A free profile lasts 7 days. Install the app again to renew it.");
    }
    Ok(())
}

/// Turns on isideload's own lines and the cryptography it needs.
fn start_isideload(verbose: bool) -> Result<(), String> {
    // Warnings always, its progress with --verbose. It shortens the Apple ID
    // in these lines and never puts the password in one.
    tracing_subscriber::fmt()
        .with_max_level(if verbose {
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
    isideload::init().map_err(|e| format!("isideload could not start: {e}"))
}

// ---------------------------------------------------------------------------
// The helper server
// ---------------------------------------------------------------------------

/// How often the helper server is asked before giving up.
const HELPER_TRIES: u32 = 3;
/// How long one try may take. isideload gives the connection 30 seconds and
/// sets no limit on what follows, so without this a silent server could keep
/// the program waiting for good.
const HELPER_TRY_LIMIT: Duration = Duration::from_secs(60);
/// A short breath between two tries.
const HELPER_PAUSE: Duration = Duration::from_secs(2);

const APPLE_NOT_REACHED: &str = "could not reach Apple's sign-in service (gsa.apple.com). \
     Is this PC online? Nothing about your Apple ID was sent.";

// What had and had not happened when the helper server let go.
const NOTHING_TYPED_YET: &str =
    "Apple was not asked to sign in, and you were not asked for your Apple ID or password.";
const PASSWORD_NOT_CHECKED: &str =
    "Apple was not asked to sign in, so the password was not checked.";
const STOPPED_AT_HELPER: &str =
    "The sign-in stopped at this server, not at Apple's check of the password.";
const SIGNED_IN: &str =
    "The sign-in itself worked: nothing is wrong with the Apple ID or the password.";

/// `swiftbridge-sideload helper`: only the helper server's step, to see whether it
/// answers, without an iPhone, an .ipa or an Apple ID.
async fn helper(anisette: Option<String>, verbose: bool) -> Result<(), String> {
    let anisette = anisette.as_deref().unwrap_or(DEFAULT_ANISETTE_V3_URL);
    start_isideload(verbose)?;
    println!("Asking {anisette} for the \"this is a Mac\" data (this can take a while)…");
    let started = std::time::Instant::now();
    prepare_helper(anisette).await?;
    println!(
        "  It answered, after {} seconds.",
        started.elapsed().as_secs()
    );
    println!("A sign-in can start from here. Nothing about you was sent.");
    Ok(())
}

/// Sets the helper server up and gets its data once, before anybody has
/// typed anything. What comes back is handed to the sign-in, which then has
/// the data ready.
///
/// The first time on a PC this is slow: the server and Apple together make
/// a made-up Mac, over a connection the server can take long to accept. The
/// result is kept in the Windows Credential Manager, so later runs only ask
/// for the short-lived part.
async fn prepare_helper(anisette: &str) -> Result<AnisetteDataGenerator, String> {
    let provider = RemoteV3AnisetteProvider::default_provider()
        .map_err(|e| format!("could not set up the anisette helper: {e}"))?
        .set_url(anisette)
        .set_storage(Box::new(KeyringStorage::new(NAME.to_string())));
    let mut generator = AnisetteDataGenerator::new(Arc::new(RwLock::new(provider)));
    let client_info = generator
        .get_client_info()
        .await
        .map_err(|e| format!("could not set up the anisette helper: {e}"))?;
    // Apple's address book for signing in. Asking for it names no account.
    let apple = GrandSlam::new(client_info, false, None)
        .await
        .map_err(|e| format!("{APPLE_NOT_REACHED}\n\n{e}"))?;
    fetch_anisette(&mut generator, &Arc::new(apple))
        .await
        .map_err(|details| helper_server_failure(anisette, NOTHING_TYPED_YET, &details))?;
    Ok(generator)
}

/// Gets the "this is a Mac" data from the helper server, asking up to three
/// times. This is the one step that is tried again: it carries neither the
/// Apple ID nor the password, and Apple's sign-in is not part of it.
///
/// isideload keeps the data for a minute, so a call soon after another costs
/// nothing, and its own requests for the data find it ready.
async fn fetch_anisette(
    generator: &mut AnisetteDataGenerator,
    apple: &Arc<GrandSlam>,
) -> Result<(), String> {
    with_tries(
        HELPER_TRIES,
        HELPER_PAUSE,
        async || {
            let fetch = generator.get_anisette_data(apple.clone());
            match tokio::time::timeout(HELPER_TRY_LIMIT, fetch).await {
                Ok(Ok(_)) => Ok(()),
                Ok(Err(report)) => Err(report.to_string()),
                Err(_) => Err(format!(
                    "no answer within {} seconds",
                    HELPER_TRY_LIMIT.as_secs()
                )),
            }
        },
        |next, problem: &String| {
            let what = if timed_out(problem) {
                "No answer in time"
            } else {
                "No usable answer"
            };
            println!("  {what}. Trying again ({next} of {HELPER_TRIES})…");
        },
    )
    .await
}

/// Runs `step` until it works, at most `tries` times, with `pause` between
/// two tries. `before_retry` hears the number of the try about to start and
/// what went wrong with the one before. The last failure is what comes back.
async fn with_tries<T, E>(
    tries: u32,
    pause: Duration,
    mut step: impl AsyncFnMut() -> Result<T, E>,
    mut before_retry: impl FnMut(u32, &E),
) -> Result<T, E> {
    let mut number = 1;
    loop {
        match step().await {
            Ok(value) => return Ok(value),
            Err(problem) if number >= tries => return Err(problem),
            Err(problem) => {
                number += 1;
                before_retry(number, &problem);
                tokio::time::sleep(pause).await;
            }
        }
    }
}

/// Who a failure came from, as far as isideload's error says.
#[derive(Debug, PartialEq)]
enum Culprit {
    /// Apple answered, and the answer was no.
    Apple,
    /// The anisette step failed: the helper server, or the provisioning it
    /// does together with Apple. No sign-in was judged.
    HelperServer,
    /// The error does not say.
    Unclear,
}

/// Reads isideload's error, the whole chain as text, for who it came from.
/// The wording looked for is that of isideload 0.6.0, the version Cargo.lock
/// pins.
fn culprit(error: &str) -> Culprit {
    // "Auth error <number>: <text>" is how isideload passes on an error that
    // Apple's sign-in service sent back. The other two only appear once
    // Apple has answered. An answer from Apple wins over anything else in
    // the chain: saying "the password was not checked" when it was would be
    // the worse mistake.
    if ["Auth error", "GrandSlam error", "2FA"]
        .iter()
        .any(|mark| error.contains(mark))
    {
        return Culprit::Apple;
    }
    let lowercase = error.to_lowercase();
    if lowercase.contains("anisette") || lowercase.contains("provisioning socket") {
        return Culprit::HelperServer;
    }
    Culprit::Unclear
}

/// Whether a failure was a wait that ran out, in tokio's words, isideload's
/// or this program's own.
fn timed_out(error: &str) -> bool {
    ["deadline has elapsed", "Timed out", "no answer within"]
        .iter()
        .any(|mark| error.contains(mark))
}

/// What to say when the helper server is why things stopped. `so_far` says
/// what had and had not happened by then.
fn helper_server_failure(server: &str, so_far: &str, details: &str) -> String {
    let what = if timed_out(details) {
        "did not answer in time"
    } else {
        "gave no usable answer"
    };
    // An example that is not the server that just failed.
    let another = if server.contains("ani.sidestore.io") {
        DEFAULT_ANISETTE_V3_URL
    } else {
        "https://ani.sidestore.io"
    };
    format!(
        "the helper server {server} {what}.\n\
         {so_far}\n\
         What to do:\n  \
           · run the same command again: these servers are slow at times\n  \
           · or use another one, for example: --anisette {another}\n\n\
         Details:\n{details}"
    )
}

/// What to say when isideload's sign-in call failed.
fn sign_in_failure(server: &str, error: &str) -> String {
    match culprit(error) {
        Culprit::Apple => format!("Apple did not accept the sign-in.\n\n{error}"),
        Culprit::HelperServer => helper_server_failure(server, STOPPED_AT_HELPER, error),
        Culprit::Unclear => format!(
            "the sign-in did not finish, and the error does not say whether Apple \
             judged the password.\n\n{error}"
        ),
    }
}

/// What to say when signing or installing failed after a good sign-in.
fn install_failure(server: &str, error: &str) -> String {
    match culprit(error) {
        Culprit::HelperServer => {
            let so_far = format!("{SIGNED_IN} The app was not installed.");
            helper_server_failure(server, &so_far, error)
        }
        _ => format!("the app was not installed.\n\n{error}"),
    }
}

/// An organization may limit automatic registration independently of the
/// user's ability to sign in. Never try another team after a refusal.
fn provisioning_failure(server: &str, error: &str, free: bool) -> String {
    let message = install_failure(server, error);
    if free || culprit(error) == Culprit::HelperServer {
        return message;
    }
    let lower = error.to_ascii_lowercase();
    if lower.contains("developer error 7460") || lower.contains("maximum number of certificates") {
        return format!(
            "{message}\n\nThe team has reached its development certificate limit. Nothing was revoked.\n\
             Check with the team admin or use Manual signing with an existing certificate and profile."
        );
    }
    if [
        "permission",
        "not authorized",
        "not allowed",
        "not permitted",
        "access denied",
    ]
    .iter()
    .any(|phrase| lower.contains(phrase))
    {
        return format!(
            "{message}\n\nAsk the team admin about automatic signing permissions, or use Manual signing\n\
             with a certificate and profile for this app and iPhone."
        );
    }
    message
}

fn confirmed(answer: &str) -> bool {
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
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
// What is kept on this PC
// ---------------------------------------------------------------------------

/// One thing this program keeps in the Windows Credential Manager.
#[derive(Debug, PartialEq)]
enum Kept {
    /// What makes Apple see the same made-up Mac the next time.
    MacData,
    /// The private key of the signing certificate, one for each Apple ID.
    CertificateKey,
    /// The chosen signing files and, if requested, their .p12 password.
    Developer,
}

/// Says whether an entry of the Credential Manager is this program's, going
/// by its name. isideload keeps two kinds of things, and the library it
/// stores them with names an entry `<what>.<the program's name>`.
///
/// Anything else is somebody else's and is never touched, also when its
/// name happens to end the same way.
fn kept_as(entry: &str) -> Option<Kept> {
    let what = [NAME, EARLIER_NAME]
        .iter()
        .find_map(|name| entry.strip_suffix(name)?.strip_suffix('.'))?;
    if what == ANISETTE_STATE_KEY {
        return Some(Kept::MacData);
    }
    if let Some(hash) = what.strip_prefix("developer/") {
        return (hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()))
            .then_some(Kept::Developer);
    }
    // The key is filed under the SHA-256 of the Apple ID it belongs to.
    let hash = what.strip_suffix("/key")?;
    (hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()))
        .then_some(Kept::CertificateKey)
}

/// The names of this program's entries in the Windows Credential Manager.
#[cfg(windows)]
fn kept_entries() -> Result<Vec<String>, String> {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_NOT_FOUND};
    use windows_sys::Win32::Security::Credentials::{
        CredEnumerateW, CredFree, CREDENTIALW, CRED_TYPE_GENERIC,
    };

    let mut count = 0u32;
    let mut list: *mut *mut CREDENTIALW = std::ptr::null_mut();
    // Windows can only pick entries by how their name starts, and these are
    // told apart by how it ends. So the user's entries are all listed, their
    // names are looked at, and nothing else of them is read.
    //
    // SAFETY: both pointers are to variables that live through the call.
    let listed = unsafe { CredEnumerateW(std::ptr::null(), 0, &mut count, &mut list) };
    if listed == 0 {
        // SAFETY: reads this thread's last error code and nothing else.
        let code = unsafe { GetLastError() };
        return if code == ERROR_NOT_FOUND {
            Ok(Vec::new())
        } else {
            Err(format!(
                "Windows did not list the Credential Manager's entries (error {code})"
            ))
        };
    }
    let mut found = Vec::new();
    for index in 0..count as usize {
        // SAFETY: Windows returned `count` valid pointers in `list`, each to
        // an entry whose name is a null-terminated string, and they stay
        // valid until `CredFree` below.
        let name = unsafe {
            let entry = &**list.add(index);
            if entry.Type != CRED_TYPE_GENERIC || entry.TargetName.is_null() {
                continue;
            }
            let length = (0..)
                .take_while(|&at| *entry.TargetName.add(at) != 0)
                .count();
            String::from_utf16_lossy(std::slice::from_raw_parts(entry.TargetName, length))
        };
        if kept_as(&name).is_some() {
            found.push(name);
        }
    }
    // SAFETY: `list` came from `CredEnumerateW` and is not used after this.
    unsafe { CredFree(list.cast()) };
    found.sort();
    Ok(found)
}

#[cfg(windows)]
fn remove_entry(name: &str) -> Result<(), String> {
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::Security::Credentials::{CredDeleteW, CRED_TYPE_GENERIC};

    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: `wide` is a null-terminated string that lives through the call.
    if unsafe { CredDeleteW(wide.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
        // SAFETY: reads this thread's last error code and nothing else.
        return Err(format!("error {}", unsafe { GetLastError() }));
    }
    Ok(())
}

#[cfg(not(windows))]
fn kept_entries() -> Result<Vec<String>, String> {
    Err("`forget` only knows the Windows Credential Manager".into())
}

#[cfg(not(windows))]
fn remove_entry(_name: &str) -> Result<(), String> {
    Err("`forget` only knows the Windows Credential Manager".into())
}

/// `swiftbridge-sideload forget`: removes what this program kept on this PC.
/// The Apple ID and its password are not among it: those were never kept.
fn forget(yes: bool) -> Result<(), String> {
    let entries = kept_entries()?;
    if entries.is_empty() {
        println!("This program has nothing in the Windows Credential Manager.");
        return Ok(());
    }
    println!("In the Windows Credential Manager, kept by this program:");
    for entry in &entries {
        let what = match kept_as(entry) {
            Some(Kept::MacData) => "the \"this is a Mac\" data",
            Some(Kept::Developer) => "saved manual signing settings for an app",
            _ => "a signing certificate's private key",
        };
        println!("  · {what}  ({entry})");
    }
    if !yes {
        if !std::io::stdin().is_terminal() {
            return Err("nothing was removed: run this in a terminal, or add --yes".into());
        }
        if !ask("Remove these? [y/N] ")?.eq_ignore_ascii_case("y") {
            println!("Nothing was removed.");
            return Ok(());
        }
    }
    let mut failed = Vec::new();
    for entry in &entries {
        if let Err(problem) = remove_entry(entry) {
            failed.push(format!("{entry} ({problem})"));
        }
    }
    if !failed.is_empty() {
        return Err(format!("could not remove {}", failed.join(", ")));
    }
    println!("Removed.");
    println!("Your .p12 and profile files and anything registered with Apple are unchanged.");
    println!("Automatic signing will ask Apple for a new certificate next time.");
    Ok(())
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
    fn the_commands_swiftbridge_drives_it_with_are_read() {
        assert_eq!(parse_args(&args("--version")), Ok(Command::Version));
        assert_eq!(parse_args(&args("check")), Ok(Command::Check));
        assert_eq!(parse_args(&args("licenses")), Ok(Command::Licenses));
        assert_eq!(
            parse_args(&args("forget")),
            Ok(Command::Forget { yes: false })
        );
        assert_eq!(
            parse_args(&args("forget --yes")),
            Ok(Command::Forget { yes: true })
        );
        assert!(parse_args(&args("forget everything")).is_err());
        assert!(parse_args(&args("forget --yes twice")).is_err());
        assert!(parse_args(&args("check now")).is_err());
    }

    /// `swiftbridge update` brings both programs to one version and checks
    /// that by asking each for its own, so the two numbers have to be one.
    #[test]
    fn the_helper_carries_swiftbridges_version() {
        let swiftbridge = include_str!("../../Cargo.toml");
        let line = swiftbridge
            .lines()
            .find(|line| line.starts_with("version"))
            .expect("SwiftBridge's Cargo.toml has a version");
        assert_eq!(
            line,
            format!("version = \"{}\"", env!("CARGO_PKG_VERSION")),
            "set the same version in sideload/Cargo.toml as in Cargo.toml"
        );
    }

    /// `swiftbridge install` names the helper server in its warnings before
    /// this program is even downloaded. It has to name the right one.
    #[test]
    fn swiftbridge_warns_about_the_server_that_is_used() {
        let warnings = include_str!("../../src/commands/install.rs");
        assert!(
            warnings.contains(&format!(
                "const ANISETTE: &str = \"{DEFAULT_ANISETTE_V3_URL}\";"
            )),
            "src/commands/install.rs names another helper server than {DEFAULT_ANISETTE_V3_URL}"
        );
    }

    #[test]
    fn the_device_service_is_summed_up_in_one_line() {
        assert_eq!(
            service_summary(0),
            "Apple's device service answers; no device is connected"
        );
        assert_eq!(
            service_summary(1),
            "Apple's device service answers; 1 device is connected"
        );
        assert_eq!(
            service_summary(3),
            "Apple's device service answers; 3 devices are connected"
        );
    }

    #[test]
    fn only_this_programs_own_entries_are_cleared() {
        let hash = "ab".repeat(32);
        assert_eq!(
            kept_as("ani_state.swiftbridge-sideload"),
            Some(Kept::MacData)
        );
        assert_eq!(
            kept_as(&format!("{hash}/key.swiftbridge-sideload")),
            Some(Kept::CertificateKey)
        );
        // What it kept while it was still a probe goes too.
        assert_eq!(
            kept_as("ani_state.swiftbridge-sideload-probe"),
            Some(Kept::MacData)
        );
        assert_eq!(
            kept_as(&format!("{hash}/key.swiftbridge-sideload-probe")),
            Some(Kept::CertificateKey)
        );
        assert_eq!(
            kept_as(&format!(
                "{}.swiftbridge-sideload",
                developer::key_for("org.example.Demo")
            )),
            Some(Kept::Developer)
        );

        for somebody_elses in [
            "ani_state.isideload",
            "ani_state.swiftbridge",
            "git:https://github.com",
            "swiftbridge-sideload",
            ".swiftbridge-sideload",
            "password.swiftbridge-sideload",
            "short/key.swiftbridge-sideload",
            "developer/mine.swiftbridge-sideload",
            "ani_state.swiftbridge-sideload.backup",
            "MicrosoftAccount:user=someone",
        ] {
            assert_eq!(
                kept_as(somebody_elses),
                None,
                "{somebody_elses} is not this program's"
            );
        }
        let not_a_hash = format!("{}/key.swiftbridge-sideload", "zz".repeat(32));
        assert_eq!(kept_as(&not_a_hash), None);
    }

    /// The licences travel inside the program, and name the one component
    /// that is not under a licence like SwiftBridge's own.
    #[test]
    fn the_notices_are_built_in_and_name_the_lgpl_component() {
        assert!(NOTICES.contains("apple-codesign-quick"));
        assert!(NOTICES.contains("GNU LESSER GENERAL PUBLIC LICENSE"));
        assert!(NOTICES.contains("Version 2.1, February 1999"));
    }

    /// NOTICES.md is written from Cargo.lock by `cargo run --example notices`.
    /// A dependency that was added or updated since makes it out of date.
    #[test]
    fn the_notices_are_those_of_the_dependencies_in_cargo_lock() {
        use sha2::{Digest, Sha256};

        let lock = include_str!("../Cargo.lock").replace("\r\n", "\n");
        let sum: String = Sha256::digest(lock.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert!(
            NOTICES.contains(&format!("Cargo.lock sha256: {sum}")),
            "Cargo.lock changed: run `cargo run --example notices` in the sideload folder"
        );
    }

    #[test]
    fn helper_takes_a_server_and_nothing_about_an_app() {
        assert_eq!(
            parse_args(&args("helper")),
            Ok(Command::Helper {
                anisette: None,
                verbose: false
            })
        );
        assert_eq!(
            parse_args(&args("helper --anisette https://example.test --verbose")),
            Ok(Command::Helper {
                anisette: Some("https://example.test".to_string()),
                verbose: true
            })
        );
        assert!(parse_args(&args("helper App.ipa")).is_err());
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
                signing: Signing::Automatic,
                udid: Some("0000-AB".to_string()),
                anisette: Some("https://example.test".to_string()),
                verbose: true,
            }))
        );
    }

    #[test]
    fn install_selects_one_method_and_manual_signing_cannot_take_a_server() {
        for (flag, expected) in [
            ("", Signing::Automatic),
            ("--automatic", Signing::Automatic),
            ("--manual", Signing::Manual),
            ("--developer", Signing::Manual),
            ("--personal", Signing::Personal),
        ] {
            let line = format!("install Demo.ipa {flag} --udid phone");
            let Ok(Command::Install(args)) = parse_args(&args(&line)) else {
                panic!("could not parse {line}");
            };
            assert_eq!(args.signing, expected);
        }
        for extra in [
            "--automatic",
            "--manual",
            "--personal",
            "--developer",
            "--anisette server",
            "--password test",
            "--apple-id user",
        ] {
            assert!(parse_args(&args(&format!("install Demo.ipa --manual {extra}"))).is_err());
        }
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

    /// The chain of isideload's error from the first real run, where the
    /// helper server took more than 30 seconds to accept the connection.
    const HELPER_TOO_SLOW: &str = "\
        Failed to log in to Apple ID\n\
        Failed to get anisette data for login\n\
        Failed to provision\n\
        Failed to connect to provisioning socket\n\
        deadline has elapsed";

    /// What isideload makes of a wrong password.
    const APPLE_SAID_NO: &str = "\
        Failed to log in to Apple ID\n\
        GrandSlam error during proof login request\n\
        Auth error -22406: Your Apple ID or password was entered incorrectly.";

    /// isideload's errors are rootcause reports; this is one as it prints.
    fn printed(report: rootcause::Report) -> String {
        report.to_string()
    }

    #[test]
    fn a_slow_helper_server_is_not_blamed_on_apple() {
        assert_eq!(culprit(HELPER_TOO_SLOW), Culprit::HelperServer);
        assert!(timed_out(HELPER_TOO_SLOW));

        let said = sign_in_failure("https://ani.iloader.app", HELPER_TOO_SLOW);
        assert!(said.contains("https://ani.iloader.app did not answer in time"));
        assert!(said.contains("not at Apple's check of the password"));
        assert!(said.contains("--anisette https://ani.sidestore.io"));
        assert!(!said.contains("did not accept"));
    }

    #[test]
    fn a_refused_password_is_apples_answer() {
        assert_eq!(culprit(APPLE_SAID_NO), Culprit::Apple);
        let said = sign_in_failure("https://ani.iloader.app", APPLE_SAID_NO);
        assert!(said.starts_with("Apple did not accept the sign-in."));
        assert!(!said.contains("helper server"));
    }

    /// The same two, read from real reports the way isideload builds them.
    #[test]
    fn the_culprit_is_read_from_a_printed_report() {
        use rootcause::prelude::*;

        let slow = report!("deadline has elapsed")
            .context("Failed to connect to provisioning socket")
            .context("Failed to provision")
            .context("Failed to get anisette data for login")
            .context("Failed to log in to Apple ID");
        assert_eq!(
            culprit(&printed(slow.into_dynamic())),
            Culprit::HelperServer
        );

        let refused = report!(isideload::SideloadError::AuthWithMessage(
            -22406,
            "Your Apple ID or password was entered incorrectly.".to_string(),
        ))
        .context("GrandSlam error during proof login request")
        .context("Failed to log in to Apple ID");
        assert_eq!(culprit(&printed(refused.into_dynamic())), Culprit::Apple);
    }

    #[test]
    fn a_failed_two_factor_step_is_apples_answer() {
        let error = "Failed to verify trusted device 2FA\nAuth error -21669: Incorrect code.";
        assert_eq!(culprit(error), Culprit::Apple);
    }

    /// Never tell someone their password was not checked when Apple did
    /// answer, whatever else the chain mentions.
    #[test]
    fn an_answer_from_apple_wins_over_a_mention_of_anisette() {
        let both = format!("{APPLE_SAID_NO}\nFailed to get anisette data for login");
        assert_eq!(culprit(&both), Culprit::Apple);
    }

    #[test]
    fn an_error_that_names_neither_is_left_unclear() {
        let offline = "Failed to fetch URL Bag\nerror sending request";
        assert_eq!(culprit(offline), Culprit::Unclear);
        let said = sign_in_failure("https://ani.iloader.app", offline);
        assert!(said.starts_with("the sign-in did not finish"));
    }

    /// A provisioning profile is Apple's and has nothing to do with the
    /// helper server's "provisioning".
    #[test]
    fn a_provisioning_profile_is_not_the_helper_server() {
        let error = "Failed to download provisioning profile\nDeveloper error 9401: no";
        assert_eq!(culprit(error), Culprit::Unclear);
        let said = install_failure("https://ani.iloader.app", error);
        assert!(said.starts_with("the app was not installed."));
    }

    #[test]
    fn a_team_refusal_explains_the_options_without_suggesting_revocation() {
        let refusal = provisioning_failure(
            "server",
            "You are not authorized to register this device",
            false,
        );
        assert!(refusal.contains("team admin"));
        assert!(refusal.contains("Manual signing"));
        let limit = provisioning_failure("server", "Developer error 7460: no", false);
        assert!(limit.contains("Nothing was revoked."));
        let free = provisioning_failure("server", "Developer error 7460: no", true);
        assert!(!free.contains("team admin"));
        let server = provisioning_failure("server", "Failed to get anisette headers", false);
        assert!(!server.contains("team admin"));
        assert!(server.contains("The sign-in itself worked"));
    }

    #[test]
    fn the_helper_server_can_fail_during_the_install_too() {
        let error = "Failed to list developer teams\nFailed to get anisette headers";
        let said = install_failure("https://ani.iloader.app", error);
        assert!(said.contains("gave no usable answer"));
        assert!(said.contains("The sign-in itself worked"));
        assert!(said.contains("The app was not installed."));
    }

    #[test]
    fn the_other_server_suggested_is_not_the_one_that_failed() {
        let said = helper_server_failure("https://ani.sidestore.io", NOTHING_TYPED_YET, "x");
        assert!(said.contains(&format!("--anisette {DEFAULT_ANISETTE_V3_URL}")));
    }

    /// Runs `with_tries` on a step that fails `failures` times and then
    /// works. Gives back the outcome, how often the step ran, and the tries
    /// that were announced.
    async fn tried(failures: u32) -> (Result<&'static str, String>, u32, Vec<u32>) {
        let mut runs = 0;
        let mut announced = Vec::new();
        let outcome = with_tries(
            3,
            Duration::ZERO,
            async || {
                runs += 1;
                if runs > failures {
                    Ok("data")
                } else {
                    Err(format!("failure {runs}"))
                }
            },
            |next, _problem: &String| announced.push(next),
        )
        .await;
        (outcome, runs, announced)
    }

    #[tokio::test]
    async fn a_step_that_works_is_run_once() {
        assert_eq!(tried(0).await, (Ok("data"), 1, vec![]));
    }

    #[tokio::test]
    async fn a_step_that_fails_is_tried_again_and_each_try_is_announced() {
        assert_eq!(tried(2).await, (Ok("data"), 3, vec![2, 3]));
    }

    #[tokio::test]
    async fn after_three_tries_the_last_failure_comes_back() {
        assert_eq!(
            tried(5).await,
            (Err("failure 3".to_string()), 3, vec![2, 3])
        );
    }

    #[test]
    fn only_numbers_on_the_list_are_taken() {
        assert_eq!(numbers_between("1, 3", 3), vec![1, 3]);
        assert_eq!(numbers_between("0, 4, x, 2", 3), vec![2]);
        assert!(numbers_between("", 3).is_empty());
    }
}
