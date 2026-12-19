//! `ainum gui update`, and the app half of `ainum update`: replace the installed GUI app with the app
//! release of the same version as the command line's release.
//!
//! The app releases are `linux-v<version>`, `windows-v<version>` and `macos-v<version>`, with the assets
//! `AInum-v<version>-linux-x64.tar.gz`, `AInum-v<version>-windows-x64.zip` and `AInum-v<version>-macos.zip`,
//! each with a `<asset>.sha256`. Linux and Windows archives hold the contents of the app's folder (the
//! executable at the top); the macOS one holds `AInum.app`.
//!
//! The archive is downloaded into memory and its SHA-256 checked, then unpacked into a folder next to
//! the app (so the files can be moved, not copied, into place). The unpacked command line in its `bin`
//! folder must report the expected version before anything is replaced. Each file is then renamed over
//! the old one: a running app keeps the files it has open (Windows: the old file is moved aside to
//! `<name>.old-<pid>` first, since a running program cannot be replaced but can be renamed).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};

use crate::gui::{Found, Kind, Os};
use crate::update::{Options, Release, Version};

/// Largest app archive accepted.
const MAX_APP_ARCHIVE: usize = 400 * 1024 * 1024;

/// The tag of the app release for [os] (`linux-v2.2.0`).
pub fn app_tag(os: Os, version: Version) -> Option<String> {
    let prefix = match os {
        Os::Linux => "linux-v",
        Os::Windows => "windows-v",
        Os::Mac => "macos-v",
        Os::Other => return None,
    };
    Some(format!("{prefix}{version}"))
}

/// The app's archive for [os] and [arch] (as in `std::env::consts`), or why there is none.
pub fn app_asset(os: Os, arch: &str, version: Version) -> Result<String, String> {
    match (os, arch) {
        (Os::Linux, "x86_64") => Ok(format!("AInum-v{version}-linux-x64.tar.gz")),
        (Os::Windows, "x86_64") => Ok(format!("AInum-v{version}-windows-x64.zip")),
        // one universal app for Intel and Apple silicon
        (Os::Mac, _) => Ok(format!("AInum-v{version}-macos.zip")),
        (Os::Other, _) => Err("this OS has no GUI app release".to_string()),
        (_, other) => Err(format!("the GUI app has no release for this architecture ({other})")),
    }
}

/// An installed app: its folder (Linux, Windows) or its `.app` bundle (macOS).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    pub root: PathBuf,
    pub os: Os,
}

impl Install {
    /// The command line the app carries.
    pub fn cli(&self) -> PathBuf {
        match self.os {
            Os::Mac => self.root.join("Contents").join("Resources").join("bin").join("ainum"),
            Os::Windows => self.root.join("bin").join("ainum.exe"),
            Os::Linux | Os::Other => self.root.join("bin").join("ainum"),
        }
    }

    /// Flutter's `version.json` of the app.
    pub fn version_json(&self) -> PathBuf {
        match self.os {
            Os::Mac => self.root.join("Contents/Frameworks/App.framework/Resources/flutter_assets/version.json"),
            _ => self.root.join("data").join("flutter_assets").join("version.json"),
        }
    }
}

/// Whether [root] is the folder (or bundle) of a Flutter app: nothing else is ever written to.
pub fn looks_like_app(root: &Path, os: Os) -> bool {
    match os {
        Os::Mac => root.extension().is_some_and(|e| e.eq_ignore_ascii_case("app")) && root.join("Contents").join("Info.plist").is_file(),
        _ => root.join("data").join("flutter_assets").is_dir(),
    }
}

/// A build folder of a developer's checkout (`build/linux/x64/release/bundle`, ...), not an install.
pub fn is_dev_build(root: &Path) -> bool {
    let parts: Vec<String> = root.components().map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase()).collect();
    parts.windows(2).any(|w| w[0] == "build" && matches!(w[1].as_str(), "linux" | "windows" | "macos"))
}

/// The install the found app belongs to (links resolved).
pub fn install_of(found: &Found, os: Os) -> Result<Install> {
    let path = std::fs::canonicalize(&found.path).unwrap_or_else(|_| found.path.clone());
    let root = match found.kind {
        Kind::MacApp => path,
        Kind::Exe => path.parent().map(Path::to_path_buf).ok_or_else(|| anyhow!("{} has no folder", path.display()))?,
    };
    if !looks_like_app(&root, os) {
        bail!("{} does not look like an installed AInum app (no data/flutter_assets); it is not updated", root.display());
    }
    Ok(Install { root, os })
}

/// The version of a found app without failing: its install's version, when it is one.
pub fn found_version(found: &Found, os: Os) -> Option<Version> {
    install_of(found, os).ok().and_then(|i| installed_version(&i))
}

/// `{"app_name":"arce_ai","version":"2.2.0","build_number":"2002000",...}` -> 2.2.0
pub fn parse_version_json(text: &str) -> Option<Version> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    Version::parse(v.get("version")?.as_str()?)
}

/// `ainum 2.2.0` -> 2.2.0
pub fn parse_cli_version(out: &str) -> Option<Version> {
    Version::parse(out.trim().strip_prefix("ainum ")?)
}

/// The installed app's version: its own `version.json`, else what its command line says. The command
/// line in the app's folder may be a link to another install (one put on PATH, updated on its own), so
/// what it says is the app's version only when the app does not say it itself.
pub fn installed_version(install: &Install) -> Option<Version> {
    if let Some(v) = std::fs::read_to_string(install.version_json()).ok().and_then(|t| parse_version_json(&t)) {
        return Some(v);
    }
    let cli = install.cli();
    if cli.is_file()
        && let Ok(out) = std::process::Command::new(&cli).arg("--version").output()
        && out.status.success()
    {
        return parse_cli_version(&String::from_utf8_lossy(&out.stdout));
    }
    None
}

// ---------------------------------------------------------------- unpacking

/// Unpacks [archive] (`.tar.gz` or `.zip`, by [asset]'s ending) into the empty folder [into]. Entries
/// that would land outside [into] are refused.
pub fn unpack(archive: &[u8], asset: &str, into: &Path) -> Result<()> {
    if asset.ends_with(".tar.gz") {
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(std::io::Cursor::new(archive)));
        tar.set_preserve_permissions(true);
        tar.set_overwrite(true);
        for entry in tar.entries().context("reading the tar archive")? {
            let mut entry = entry?;
            // `unpack_in` refuses `..` and absolute paths
            if !entry.unpack_in(into)? {
                bail!("the archive has an entry outside its folder: {}", entry.path()?.display());
            }
        }
        return Ok(());
    }
    if asset.ends_with(".zip") {
        #[cfg(target_os = "macos")]
        {
            // ditto keeps the bundle's symlinks and permissions, which the zip reader below can lose
            let file = into.join(".download.zip");
            std::fs::write(&file, archive)?;
            let out = std::process::Command::new("/usr/bin/ditto").arg("-x").arg("-k").arg(&file).arg(into).output();
            let _ = std::fs::remove_file(&file);
            let out = out.context("cannot run /usr/bin/ditto")?;
            if !out.status.success() {
                bail!("could not unpack {asset}: {}", String::from_utf8_lossy(&out.stderr).trim());
            }
            return Ok(());
        }
        #[cfg(not(target_os = "macos"))]
        return unzip(archive, into);
    }
    bail!("unknown archive type: {asset}")
}

#[cfg(not(target_os = "macos"))]
fn unzip(archive: &[u8], into: &Path) -> Result<()> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(archive)).context("reading the zip archive")?;
    for i in 0..zip.len() {
        let mut file = zip.by_index(i)?;
        let Some(rel) = file.enclosed_name() else {
            bail!("the archive has an entry outside its folder: {}", file.name());
        };
        let path = into.join(rel);
        if file.is_dir() {
            std::fs::create_dir_all(&path)?;
            continue;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut out = std::fs::File::create(&path).with_context(|| format!("cannot write {}", path.display()))?;
        std::io::copy(&mut file, &mut out)?;
        #[cfg(unix)]
        if let Some(mode) = file.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode & 0o777))?;
        }
    }
    Ok(())
}

/// The new app inside the unpacked folder: the folder itself, or the one `.app` in it on macOS.
pub fn new_root(unpacked: &Path, os: Os) -> Result<PathBuf> {
    let root = match os {
        Os::Mac => std::fs::read_dir(unpacked)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("app")) && p.is_dir())
            .ok_or_else(|| anyhow!("the archive has no .app"))?,
        _ => unpacked.to_path_buf(),
    };
    if !looks_like_app(&root, os) {
        bail!("the archive does not hold an AInum app");
    }
    Ok(root)
}

// ---------------------------------------------------------------- putting it in place

/// Moves [src] over [dst] (a file or a link).
fn move_file(src: &Path, dst: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        // a running program (or a loaded DLL) cannot be overwritten, but it can be renamed
        if std::fs::symlink_metadata(dst).is_ok() {
            let old = aside(dst);
            let _ = std::fs::remove_file(&old);
            std::fs::rename(dst, &old).with_context(|| format!("cannot move {} aside", dst.display()))?;
            if let Err(e) = std::fs::rename(src, dst) {
                let _ = std::fs::rename(&old, dst);
                return Err(anyhow!("cannot replace {}: {e}", dst.display()));
            }
            let _ = std::fs::remove_file(&old); // fails while it is in use; removed by the next update
            return Ok(());
        }
    }
    if std::fs::symlink_metadata(dst).is_ok_and(|m| m.is_dir()) {
        bail!("{} is a folder in the installed app but a file in the new one", dst.display());
    }
    std::fs::rename(src, dst).with_context(|| format!("cannot replace {}", dst.display()))
}

#[cfg(windows)]
fn aside(path: &Path) -> PathBuf {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    path.with_file_name(format!("{name}.old-update"))
}

/// Moves every file of the tree [from] to the same place under [to], creating folders as needed.
/// Files of the installed app that the new one does not have are left as they are.
pub fn merge_into(from: &Path, to: &Path) -> Result<usize> {
    let mut moved = 0;
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        for entry in std::fs::read_dir(from.join(&rel))? {
            let entry = entry?;
            let rel = rel.join(entry.file_name());
            let meta = std::fs::symlink_metadata(entry.path())?;
            if meta.is_dir() {
                let dst = to.join(&rel);
                if !dst.is_dir() {
                    std::fs::create_dir_all(&dst).with_context(|| format!("cannot create {}", dst.display()))?;
                }
                stack.push(rel);
            } else {
                move_file(&entry.path(), &to.join(&rel))?;
                moved += 1;
            }
        }
    }
    Ok(moved)
}

/// Replaces the bundle [root] with [new] as a whole (macOS): the old one is kept until the new one is
/// in place.
fn replace_bundle(new: &Path, root: &Path) -> Result<()> {
    let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let old = root.with_file_name(format!(".{name}.old-{}", std::process::id()));
    std::fs::rename(root, &old).with_context(|| format!("cannot move {} aside", root.display()))?;
    if let Err(e) = std::fs::rename(new, root) {
        let _ = std::fs::rename(&old, root);
        return Err(anyhow!("cannot put the new app at {}: {e}", root.display()));
    }
    let _ = std::fs::remove_dir_all(&old);
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("/usr/bin/xattr").arg("-dr").arg("com.apple.quarantine").arg(root).output();
    }
    Ok(())
}

/// The folder the new app is unpacked into: next to (Linux, Windows: inside) the install, so the files
/// are on the same disk and can be renamed into place.
pub fn staging_dir(install: &Install) -> PathBuf {
    let pid = std::process::id();
    match install.os {
        Os::Mac => {
            let name = install.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            install.root.with_file_name(format!(".{name}.update-{pid}"))
        }
        _ => install.root.join(format!(".ainum-update-{pid}")),
    }
}

/// Puts the app unpacked in [staging] in place of [install], after checking that its command line is
/// [version].
pub fn install_from(staging: &Path, install: &Install, version: Version) -> Result<()> {
    let new = new_root(staging, install.os)?;
    let fresh = Install { root: new.clone(), os: install.os };
    let cli = fresh.cli();
    if cli.is_file() {
        let out = std::process::Command::new(&cli).arg("--version").output().context("cannot run the new app's command line")?;
        let said = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !out.status.success() || parse_cli_version(&said) != Some(version) {
            bail!("the new app's command line does not report {version} (it says '{said}')");
        }
    }
    match install.os {
        Os::Mac => replace_bundle(&new, &install.root),
        _ => merge_into(&new, &install.root).map(|_| ()),
    }
}

// ---------------------------------------------------------------- the command

/// Updates the app [found] to [target]. Prints what it does; an error says why it did not.
pub async fn update(
    client: &reqwest::Client,
    repo: &str,
    releases: &[Release],
    target: Version,
    found: &Found,
    opts: &Options,
) -> Result<()> {
    let os = Os::current();
    let install = install_of(found, os)?;
    let installed = installed_version(&install);
    println!(
        "GUI app:         {}  ({})",
        installed.map(|v| v.to_string()).unwrap_or_else(|| "version unknown".into()),
        install.root.display()
    );
    if is_dev_build(&install.root) && !opts.force {
        bail!("{} looks like a build folder and will not be replaced (use --force to install anyway)", install.root.display());
    }
    let asset = app_asset(os, std::env::consts::ARCH, target).map_err(|e| anyhow!(e))?;
    let tag = app_tag(os, target).ok_or_else(|| anyhow!("this OS has no GUI app release"))?;
    let release = releases
        .iter()
        .find(|r| r.tag_name == tag && !r.draft && !r.prerelease)
        .ok_or_else(|| anyhow!("{repo} has no {tag} release (the app for this OS is not published for {target})"))?;
    let sum = format!("{asset}.sha256");
    let missing: Vec<&str> = [asset.as_str(), sum.as_str()].into_iter().filter(|n| !release.has_asset(n)).collect();
    if !missing.is_empty() {
        bail!("{tag} is missing {}", missing.join(" and "));
    }
    if installed == Some(target) && !opts.force {
        println!("GUI app already at {target}");
        return Ok(());
    }
    if opts.check {
        println!("GUI app update available: {asset}");
        return Ok(());
    }
    if let Some(v) = installed
        && v > target
        && opts.version.is_none()
    {
        println!("The GUI app is newer than {target}, so it is left as is");
        return Ok(());
    }

    println!("Downloading: {asset}");
    let archive =
        crate::update::get_bytes(client, &crate::update::download_url(repo, &tag, &asset), MAX_APP_ARCHIVE, "application/octet-stream")
            .await?;
    let sums = crate::update::get_bytes(client, &crate::update::download_url(repo, &tag, &sum), 4096, "application/octet-stream").await?;
    let expected = crate::update::parse_checksum(&String::from_utf8_lossy(&sums), &asset).map_err(|e| anyhow!(e))?;
    crate::update::verify(&archive, &expected).map_err(|e| anyhow!(e))?;
    println!("SHA-256 verified: {expected}");

    let staging = staging_dir(&install);
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).with_context(|| format!("cannot write next to the app ({}; no permission?)", staging.display()))?;
    let done = unpack(&archive, &asset, &staging).and_then(|()| install_from(&staging, &install, target));
    let _ = std::fs::remove_dir_all(&staging);
    done?;
    let from = installed.map(|v| v.to_string()).unwrap_or_else(|| "?".into());
    println!("Updated the GUI app {from} -> {target}: {}", install.root.display());
    println!("If the app is open, quit and start it again to use the new version.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn tags_and_assets_match_the_release_workflows() {
        assert_eq!(app_tag(Os::Linux, v("2.2.0")).unwrap(), "linux-v2.2.0");
        assert_eq!(app_tag(Os::Windows, v("2.2.0")).unwrap(), "windows-v2.2.0");
        assert_eq!(app_tag(Os::Mac, v("2.2.0")).unwrap(), "macos-v2.2.0");
        assert_eq!(app_tag(Os::Other, v("2.2.0")), None);
        assert_eq!(app_asset(Os::Linux, "x86_64", v("2.2.0")).unwrap(), "AInum-v2.2.0-linux-x64.tar.gz");
        assert_eq!(app_asset(Os::Windows, "x86_64", v("2.2.0")).unwrap(), "AInum-v2.2.0-windows-x64.zip");
        assert_eq!(app_asset(Os::Mac, "aarch64", v("2.2.0")).unwrap(), "AInum-v2.2.0-macos.zip");
        assert_eq!(app_asset(Os::Mac, "x86_64", v("2.2.0")).unwrap(), "AInum-v2.2.0-macos.zip");
        assert!(app_asset(Os::Linux, "aarch64", v("2.2.0")).is_err());
        assert!(app_asset(Os::Windows, "aarch64", v("2.2.0")).is_err());
    }

    #[test]
    fn versions_are_read_from_the_command_line_or_version_json() {
        assert_eq!(parse_cli_version("ainum 2.2.0\n"), Some(v("2.2.0")));
        assert_eq!(parse_cli_version("arce 2.2.0"), None);
        assert_eq!(parse_version_json(r#"{"app_name":"arce_ai","version":"2.1.2","build_number":"2001002"}"#), Some(v("2.1.2")));
        assert_eq!(parse_version_json("{}"), None);
        assert_eq!(parse_version_json("not json"), None);
    }

    fn fake_app(root: &Path, version: &str) {
        std::fs::create_dir_all(root.join("data/flutter_assets")).unwrap();
        std::fs::create_dir_all(root.join("lib")).unwrap();
        std::fs::write(root.join("data/flutter_assets/version.json"), format!(r#"{{"version":"{version}"}}"#)).unwrap();
        std::fs::write(root.join("ainum-gui"), version).unwrap();
        std::fs::write(root.join("lib/libapp.so"), version).unwrap();
    }

    #[test]
    fn only_an_app_folder_is_an_install() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("AInum");
        fake_app(&root, "2.1.0");
        let found = Found { path: root.join("ainum-gui"), kind: Kind::Exe };
        let install = install_of(&found, Os::Linux).unwrap();
        assert_eq!(install.root, std::fs::canonicalize(&root).unwrap());
        assert_eq!(installed_version(&install), Some(v("2.1.0")));
        // `ainum-gui` alone in a folder like /usr/bin is never treated as the app's folder
        let bin = tmp.path().join("usr-bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("ainum-gui"), "x").unwrap();
        assert!(install_of(&Found { path: bin.join("ainum-gui"), kind: Kind::Exe }, Os::Linux).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_the_app_finds_its_real_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("opt/AInum");
        fake_app(&root, "2.1.0");
        let link = tmp.path().join("ainum-gui");
        std::os::unix::fs::symlink(root.join("ainum-gui"), &link).unwrap();
        let install = install_of(&Found { path: link, kind: Kind::Exe }, Os::Linux).unwrap();
        assert_eq!(install.root, std::fs::canonicalize(&root).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn the_app_says_its_version_even_when_its_command_line_is_a_link_to_a_newer_one() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("AInum");
        fake_app(&root, "2.2.0");
        // a command line installed on its own, already at a newer version, linked into the app's folder
        let other = tmp.path().join("local-bin-ainum");
        std::fs::write(&other, "#!/bin/sh\necho ainum 2.3.1\n").unwrap();
        std::fs::set_permissions(&other, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::os::unix::fs::symlink(&other, root.join("bin/ainum")).unwrap();
        let install = Install { root: root.clone(), os: Os::Linux };
        assert_eq!(installed_version(&install), Some(v("2.2.0")));
    }

    #[test]
    fn build_folders_are_recognized() {
        assert!(is_dev_build(Path::new("/home/u/AInum/gui/build/linux/x64/release/bundle")));
        assert!(is_dev_build(Path::new("C:/src/AInum/gui/build/windows/x64/runner/Release")));
        assert!(!is_dev_build(Path::new("/home/u/Applications/AInum")));
        assert!(!is_dev_build(Path::new("/opt/build/AInum")));
    }

    fn tar_gz(files: &[(&str, &[u8])]) -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut b = tar::Builder::new(gz);
        for (name, data) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o755);
            h.set_cksum();
            b.append_data(&mut h, name, *data).unwrap();
        }
        b.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn a_tar_gz_is_unpacked_and_merged_over_the_old_app() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("AInum");
        fake_app(&root, "2.1.0");
        std::fs::write(root.join("only-in-old"), "keep").unwrap();
        let archive = tar_gz(&[
            ("./ainum-gui", b"2.2.0"),
            ("./lib/libapp.so", b"2.2.0"),
            ("./data/flutter_assets/version.json", br#"{"version":"2.2.0"}"#),
            ("./bin/arce", b"new cli"),
        ]);
        let install = Install { root: root.clone(), os: Os::Linux };
        let staging = staging_dir(&install);
        std::fs::create_dir_all(&staging).unwrap();
        unpack(&archive, "AInum-v2.2.0-linux-x64.tar.gz", &staging).unwrap();
        install_from(&staging, &install, v("2.2.0")).unwrap();
        std::fs::remove_dir_all(&staging).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("ainum-gui")).unwrap(), "2.2.0");
        assert_eq!(std::fs::read_to_string(root.join("lib/libapp.so")).unwrap(), "2.2.0");
        assert_eq!(std::fs::read_to_string(root.join("bin/arce")).unwrap(), "new cli");
        assert_eq!(std::fs::read_to_string(root.join("only-in-old")).unwrap(), "keep");
        assert_eq!(installed_version(&install), Some(v("2.2.0")));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(root.join("ainum-gui")).unwrap().permissions().mode() & 0o111, 0o111);
        }
        assert!(!staging.exists());
    }

    #[cfg(unix)]
    #[test]
    fn the_new_command_line_must_report_the_target_version() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("AInum");
        fake_app(&root, "2.1.0");
        let archive = tar_gz(&[
            ("./ainum-gui", b"new"),
            ("./data/flutter_assets/version.json", br#"{"version":"2.2.0"}"#),
            ("./bin/ainum", b"#!/bin/sh\necho 'ainum 2.1.9'\n"),
        ]);
        let install = Install { root: root.clone(), os: Os::Linux };
        let staging = staging_dir(&install);
        std::fs::create_dir_all(&staging).unwrap();
        unpack(&archive, "x.tar.gz", &staging).unwrap();
        let err = install_from(&staging, &install, v("2.2.0")).unwrap_err().to_string();
        assert!(err.contains("2.1.9"), "{err}");
        // nothing was replaced
        assert_eq!(std::fs::read_to_string(root.join("ainum-gui")).unwrap(), "2.1.0");
        // the right one goes in
        std::fs::write(staging.join("bin/ainum"), "#!/bin/sh\necho 'ainum 2.2.0'\n").unwrap();
        install_from(&staging, &install, v("2.2.0")).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("ainum-gui")).unwrap(), "new");
    }

    #[test]
    fn entries_outside_the_folder_and_foreign_archives_are_refused() {
        let tmp = tempfile::tempdir().unwrap();
        // tar::Builder refuses to write `..` itself, so the header is written by hand
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut b = tar::Builder::new(gz);
        let mut h = tar::Header::new_gnu();
        h.as_gnu_mut().unwrap().name[..12].copy_from_slice(b"../escape.sh");
        h.set_size(1);
        h.set_mode(0o644);
        h.set_cksum();
        b.append(&h, &b"x"[..]).unwrap();
        let bad = b.into_inner().unwrap().finish().unwrap();
        let into = tmp.path().join("in");
        std::fs::create_dir_all(&into).unwrap();
        let _ = unpack(&bad, "x.tar.gz", &into);
        assert!(!tmp.path().join("escape.sh").exists());
        assert!(unpack(b"x", "x.rar", &into).is_err());
        // an archive without an app is not installed
        let other = tar_gz(&[("./readme", b"x")]);
        let into2 = tmp.path().join("in2");
        std::fs::create_dir_all(&into2).unwrap();
        unpack(&other, "x.tar.gz", &into2).unwrap();
        assert!(new_root(&into2, Os::Linux).is_err());
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn a_zip_is_unpacked_too() {
        use std::io::Write;
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, data) in [("AInum.exe", &b"exe"[..]), ("data/flutter_assets/version.json", br#"{"version":"2.2.0"}"#)] {
            w.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(data).unwrap();
        }
        let archive = w.finish().unwrap().into_inner();
        let tmp = tempfile::tempdir().unwrap();
        unpack(&archive, "AInum-v2.2.0-windows-x64.zip", tmp.path()).unwrap();
        assert_eq!(std::fs::read(tmp.path().join("AInum.exe")).unwrap(), b"exe");
        assert!(new_root(tmp.path(), Os::Windows).is_ok());
    }

    #[test]
    fn a_mac_bundle_is_swapped_whole() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("AInum.app");
        std::fs::create_dir_all(root.join("Contents")).unwrap();
        std::fs::write(root.join("Contents/Info.plist"), "old").unwrap();
        std::fs::write(root.join("Contents/stale"), "old").unwrap();
        let install = Install { root: root.clone(), os: Os::Mac };
        let staging = staging_dir(&install);
        let new = staging.join("AInum.app");
        std::fs::create_dir_all(new.join("Contents")).unwrap();
        std::fs::write(new.join("Contents/Info.plist"), "new").unwrap();
        install_from(&staging, &install, v("2.2.0")).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("Contents/Info.plist")).unwrap(), "new");
        assert!(!root.join("Contents/stale").exists(), "a bundle is replaced, not merged");
        let left: Vec<_> = std::fs::read_dir(tmp.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert!(left.iter().all(|n| !n.contains(".old-")), "{left:?}");
    }
}
