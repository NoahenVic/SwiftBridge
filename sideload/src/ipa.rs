//! Both signers work on a fresh copy. The original .ipa stays as it was,
//! and even two installs of App.ipa never share a temporary folder.
use apple_codesign_quick::Bundle;
use std::fs::{self, File};
use std::io::{self, Cursor, Read};
use std::path::{Path, PathBuf};
use tempfile::TempDir;
use zip::{write::SimpleFileOptions, CompressionMethod, ZipArchive, ZipWriter};

pub struct App {
    scratch: TempDir,
    pub path: PathBuf,
    pub id: String,
}

impl App {
    pub fn unpack(ipa: &Path) -> Result<Self, String> {
        let scratch =
            tempfile::tempdir().map_err(|e| format!("cannot make a temporary folder: {e}"))?;
        let path =
            extract(ipa, scratch.path()).map_err(|e| format!("cannot unpack the .ipa: {e}"))?;
        let id = check_bundle(&path)?;
        Ok(Self { scratch, path, id })
    }

    pub fn needs_more_profiles(&self) -> bool {
        ["PlugIns", "Extensions", "Watch", "AppClips"]
            .iter()
            .any(|folder| self.path.join(folder).exists())
    }

    // Only the unpacked scratch copy changes. Keep extension IDs aligned
    // with the main ID when removing an existing automatic signing suffix.
    pub fn prepare_for_automatic(&self, base: &str) -> Result<(), String> {
        if base == self.id {
            return Ok(());
        }
        let mut app = isideload::sideload::application::Application::new(self.path.clone())
            .map_err(|e| format!("cannot read the app for automatic signing: {e}"))?;
        app.update_bundle_id(&self.id, base)
            .map_err(|e| e.to_string())?;
        app.bundle.write_info().map_err(|e| e.to_string())?;
        for extension in app.bundle.app_extensions() {
            extension.write_info().map_err(|e| e.to_string())?;
        }
        check_installed_id(&self.path, base)
    }

    pub fn profile_expiry(&self) -> Option<plist::Date> {
        let bytes = fs::read(self.path.join("embedded.mobileprovision")).ok()?;
        let profile = apple_codesign_quick::ProvisioningProfile::parse(&bytes).ok()?;
        profile.plist().get("ExpirationDate")?.as_date()
    }

    /// idevice sends Install for an .ipa, but Upgrade for a directory.
    /// Package just the signed bundle in memory so the first install works
    /// too. The user's unsigned archive is never overwritten.
    pub fn package(&self) -> io::Result<Vec<u8>> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        let mut folders = vec![self.path.clone()];
        while let Some(folder) = folders.pop() {
            let bundle = Bundle::open(&folder).ok();
            let executable = bundle.as_ref().and_then(|b| b.executable_name().ok());
            for entry in fs::read_dir(&folder)? {
                let entry = entry?;
                let kind = entry.file_type()?;
                let path = entry.path();
                if kind.is_dir() {
                    folders.push(path);
                    continue;
                }
                if !kind.is_file() {
                    return Err(io::Error::other("unexpected link in the signed app"));
                }
                let relative = path
                    .strip_prefix(self.scratch.path())
                    .map_err(io::Error::other)?;
                let name = format!("Payload/{}", relative.to_string_lossy().replace('\\', "/"));
                let binary = executable.is_some_and(|exe| entry.file_name() == exe)
                    || path.extension().is_some_and(|ext| ext == "dylib");
                let options = SimpleFileOptions::default()
                    // The Windows default would discard the executable bit.
                    .system(zip::System::Unix)
                    .compression_method(CompressionMethod::Deflated)
                    .compression_level(Some(1))
                    .unix_permissions(if binary { 0o755 } else { 0o644 });
                writer.start_file(name, options)?;
                io::copy(&mut File::open(path)?, &mut writer)?;
            }
        }
        Ok(writer.finish()?.into_inner())
    }
}

/// Check the result of automatic signing against what the user confirmed
/// before sending the app to the phone.
pub fn check_installed_id(path: &Path, expected: &str) -> Result<(), String> {
    let bundle = Bundle::open(path).map_err(|e| format!("cannot read the signed app: {e}"))?;
    let actual = bundle.bundle_identifier().map_err(|e| e.to_string())?;
    if actual != expected {
        return Err(format!(
            "the signed app's bundle ID differs from {expected}. Nothing was installed."
        ));
    }
    Ok(())
}

fn extract(ipa: &Path, root: &Path) -> io::Result<PathBuf> {
    let mut archive = ZipArchive::new(File::open(ipa)?)?;
    let mut app = None;
    let mut remaining = 4_u64 * 1024 * 1024 * 1024;
    for index in 0..archive.len() {
        let mut file = archive.by_index(index)?;
        let name = file.name()?;
        if file.is_symlink()
            || file.enclosed_name().is_none()
            || name.contains(['\\', ':'])
            || name.split('/').any(|s| s.ends_with(['.', ' ']))
        {
            return Err(io::Error::other(
                "the archive contains a link or unsafe path",
            ));
        }
        let Some(payload) = name.strip_prefix("Payload/") else {
            continue;
        };
        let Some((folder, rest)) = payload.split_once('/') else {
            continue;
        };
        if !folder.ends_with(".app") {
            continue;
        }
        let path = root.join(folder);
        if app.get_or_insert(path.clone()) != &path {
            return Err(io::Error::other("more than one app in Payload"));
        }
        if file.is_dir() {
            continue;
        }
        let out = path.join(rest);
        if !out.starts_with(&path) || rest.is_empty() || rest.starts_with('/') {
            return Err(io::Error::other("invalid path in Payload"));
        }
        fs::create_dir_all(out.parent().unwrap())?;
        let mut target = File::create_new(out)?;
        let length = io::copy(&mut file.by_ref().take(remaining + 1), &mut target)?;
        remaining = remaining
            .checked_sub(length)
            .ok_or_else(|| io::Error::other("the app exceeds 4 GiB"))?;
    }
    app.ok_or_else(|| io::Error::other("expected an app in Payload"))
}

// The signer uses CFBundleExecutable as a file name when writing the new
// signature. Check nested bundles too, before either signer touches them.
fn check_bundle(path: &Path) -> Result<String, String> {
    let bundle =
        Bundle::open(path).map_err(|e| format!("cannot read the app's Info.plist: {e}"))?;
    let id = bundle.bundle_identifier().map_err(|e| e.to_string())?;
    if id.is_empty()
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
    {
        return Err("invalid bundle identifier in Info.plist".into());
    }
    let exe = bundle.executable_name().map_err(|e| e.to_string())?;
    if exe.contains(['/', '\\', ':', '\0'])
        || exe.ends_with(['.', ' '])
        || !path.join(exe).is_file()
    {
        return Err(format!("invalid or missing executable for {id}"));
    }
    for folder in ["Frameworks", "PlugIns", "Extensions"] {
        let dir = path.join(folder);
        if !dir.is_dir() {
            continue;
        }
        for item in fs::read_dir(dir).map_err(|e| e.to_string())? {
            let item = item.map_err(|e| e.to_string())?.path();
            if item.join("Info.plist").is_file() {
                check_bundle(&item)?;
            }
        }
    }
    Ok(id.to_string())
}
