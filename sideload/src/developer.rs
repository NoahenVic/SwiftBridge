//! Manual signing. Everything needed to sign comes from two files
//! already on the PC. No Apple account, anisette or developer API session.
mod profile;
#[cfg(test)]
mod tests;

use crate::{ask, ipa::App, Phone, NAME};
use idevice::usbmuxd::UsbmuxdAddr;
use isideload::util::device::IdeviceInfo;
use keyring::Entry;
use profile::Profile;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use zeroize::Zeroizing;

pub async fn install(app: &App, phone: &Phone, verbose: bool) -> Result<(), String> {
    if app.needs_more_profiles() {
        return Err(
            "this app has extensions or another app inside it. Each needs its own profile.\n\
                    Use a single app without extensions or sign it with Xcode."
                .into(),
        );
    }
    println!("Manual signing · Local certificate and profile");
    println!("Your team must already have registered this iPhone and the app.");
    let entry = Entry::new(NAME, &key_for(&app.id))
        .map_err(|_| "cannot open Windows Credential Manager")?;
    let saved = match Settings::load(&entry) {
        Ok(saved) => saved,
        Err(problem) => {
            println!("{problem} You can still choose the files below.");
            None
        }
    };
    let Some((settings, fresh)) = choose(saved)? else {
        println!("Stopped. Nothing was signed or installed.");
        return Ok(());
    };

    let profile = Profile::read(
        read_file(&settings.profile, "mobileprovision")?,
        &app.id,
        &phone.device.udid,
        SystemTime::now(),
    )?;
    println!();
    println!("Team              {}", profile.team());
    println!("Bundle            {}", app.id);
    println!("iPhone            {}", phone.summary());
    println!("Profile expires   {}", profile.expires.to_xml_format());
    let p12 = Zeroizing::new(read_file(&settings.certificate, "p12")?);
    let password = match settings.password.as_ref() {
        Some(saved) => saved.clone(),
        None => Zeroizing::new(
            rpassword::prompt_password(".p12 export password (hidden): ")
                .map_err(|_| "could not read the .p12 password from the terminal")?,
        ),
    };
    let signer = profile.signer(&p12, &password, SystemTime::now())?;
    let expiry = signer
        .signer_certificate()
        .tbs_certificate
        .validity
        .not_after
        .to_system_time();
    println!(
        "Certificate ends  {}",
        plist::Date::from(expiry).to_xml_format()
    );
    if !crate::confirmed(&ask(
        "Sign with this team and install on this iPhone? [y/N] ",
    )?) {
        println!("Stopped. Nothing was signed or installed.");
        return Ok(());
    }

    println!("Signing on this PC…");
    profile.sign(&app.path, &signer)?;
    drop(signer);
    drop(p12);
    if fresh {
        if let Err(problem) = settings.offer_to_save(&entry, &password) {
            println!("{problem} This install can still go ahead.");
        }
    }
    drop(password);
    drop(settings);

    let provider = phone.device.to_provider(UsbmuxdAddr::default(), NAME);
    send_signed(
        app,
        &phone.device.udid,
        async || {
            IdeviceInfo::from_device(&provider)
                .await
                .map(|device| device.udid)
                .map_err(|e| format!("cannot confirm the connected iPhone: {e}"))
        },
        async |package| {
            idevice::utils::installation::install_bytes_with_callback(
                &provider,
                package,
                None,
                |(percent, _)| async move {
                    if verbose {
                        println!("  {percent}%");
                    }
                },
                (),
            )
            .await
            .map_err(|e| e.to_string())
        },
    )
    .await?;
    println!("Installed. If asked, turn on Developer Mode in Settings › Privacy & Security.");
    println!("Profile expires   {}", profile.expires.to_xml_format());
    Ok(())
}

// Choosing files and signing can take minutes. Verify the app and re-read
// the device identity immediately before handing the package to USB.
async fn send_signed(
    app: &App,
    expected_phone: &str,
    connected: impl AsyncFnOnce() -> Result<String, String>,
    upload: impl AsyncFnOnce(Vec<u8>) -> Result<(), String>,
) -> Result<(), String> {
    crate::ipa::check_installed_id(&app.path, &app.id)?;
    let package = app
        .package()
        .map_err(|e| format!("cannot package the signed app: {e}"))?;
    if !expected_phone.eq_ignore_ascii_case(&connected().await?) {
        return Err("the iPhone changed during signing. Reconnect it and try again.".into());
    }
    println!("Installing over USB…");
    upload(package).await.map_err(|e| {
        format!(
            "the app was signed, but the iPhone did not finish installing it.\n\
         Check Developer Mode, the signing certificate and the profile.\n\n{e}"
        )
    })
}

fn choose(saved: Option<Settings>) -> Result<Option<(Settings, bool)>, String> {
    loop {
        println!();
        if let Some(files) = &saved {
            println!("  1  Use saved signing settings");
            println!("     {}", files.certificate.display());
            println!("     {}", files.profile.display());
            println!("  2  Change signing settings");
        } else {
            println!("  1  Set up signing");
        }
        println!("  ?  How does this work?");
        println!("     Press Enter to go back");
        match ask("Choose: ")?.as_str() {
            "" => return Ok(None),
            "?" => {
                println!("\nIn your Apple Developer account, choose the team that owns the app.");
                println!("Ask its admin for an iOS development profile covering the bundle ID");
                println!("and iPhone UDID shown above, with your Apple Development certificate.");
                println!("Export your certificate and private key together as a .p12 file.");
                println!(
                    "Keep both files outside the project. Only the signed app goes to the phone."
                );
            }
            "1" if saved.is_some() => return Ok(saved.map(|files| (files, false))),
            "2" if saved.is_none() => println!("Choose one of the lines above."),
            "1" | "2" => {
                println!("Paste the paths to the two files outside the project. Leave either blank to stop.");
                let Some(certificate) = ask_path("Apple Development certificate and key (.p12): ")?
                else {
                    return Ok(None);
                };
                let Some(profile) = ask_path("iOS development profile (.mobileprovision): ")?
                else {
                    return Ok(None);
                };
                return Ok(Some((
                    Settings {
                        certificate,
                        profile,
                        password: None,
                    },
                    true,
                )));
            }
            _ => println!("Choose one of the lines above."),
        }
    }
}

fn ask_path(question: &str) -> Result<Option<PathBuf>, String> {
    let answer = ask(question)?;
    let path = answer.trim_matches(['"', '\'']);
    if path.is_empty() {
        return Ok(None);
    }
    std::path::absolute(path)
        .map(Some)
        .map_err(|_| "cannot read that file name".into())
}

fn read_file(path: &Path, extension: &str) -> Result<Vec<u8>, String> {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
    {
        return Err(format!(
            "choose a .{extension} file. Use Change signing settings to replace a saved file."
        ));
    }
    let file = path.canonicalize().map_err(|_| {
        format!(
            "cannot find {}. Check the path or choose Change signing settings.",
            path.display()
        )
    })?;
    if file
        .ancestors()
        .skip(1)
        .any(|p| p.join("swiftbridge.toml").is_file())
    {
        return Err(
            "move the signing files outside the SwiftBridge project before using them".into(),
        );
    }
    fs::read(file).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

// One entry per app. Neither the files nor a password ever go into the
// project, memory.json, command line or environment.
pub(super) fn key_for(id: &str) -> String {
    format!("developer/{:x}", Sha256::digest(id.as_bytes()))
}

struct Settings {
    certificate: PathBuf,
    profile: PathBuf,
    password: Option<Zeroizing<String>>,
}

impl Settings {
    fn load(entry: &Entry) -> Result<Option<Self>, String> {
        let bytes = match entry.get_secret() {
            Ok(bytes) => Zeroizing::new(bytes),
            Err(keyring::Error::NoEntry) => return Ok(None),
            Err(_) => return Err("Could not read the saved signing settings.".into()),
        };
        let (certificate, profile, password): (PathBuf, PathBuf, Option<String>) =
            serde_json::from_slice(&bytes)
                .map_err(|_| "The saved signing settings are unreadable.")?;
        Ok(Some(Self {
            certificate,
            profile,
            password: password.map(Zeroizing::new),
        }))
    }

    fn offer_to_save(&self, entry: &Entry, password: &str) -> Result<(), String> {
        println!("\nRemember these settings for this app in Windows Credential Manager?");
        println!("  1  File locations only");
        println!("  2  File locations and the .p12 export password");
        println!("     Press Enter to leave saved settings unchanged");
        let keep = match ask("Choose: ")?.as_str() {
            "1" => None,
            "2" => Some(password),
            _ => return Ok(()),
        };
        self.save(entry, keep)?;
        println!("Saved for this app.");
        Ok(())
    }

    fn save(&self, entry: &Entry, keep: Option<&str>) -> Result<(), String> {
        let bytes = Zeroizing::new(
            serde_json::to_vec(&(&self.certificate, &self.profile, keep))
                .map_err(|_| "Could not save the file names.")?,
        );
        entry
            .set_secret(&bytes)
            .map_err(|_| "Could not save the settings in Windows Credential Manager.")?;
        Ok(())
    }
}
