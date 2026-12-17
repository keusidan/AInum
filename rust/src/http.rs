//! The one way every HTTP client of AInum is made: [`client_builder`].
//!
//! On a PC it is reqwest's own builder, which checks a server's certificate with the operating
//! system's verifier (rustls-platform-verifier). That verifier cannot work in the command line the
//! Android app carries: on Android it must be set up from the app's Java side first, and the command
//! line is a separate process without a JVM, so its first HTTPS request would stop the whole program.
//! There the builder is given the root certificates itself ([`tls_certs_only`]), which keeps reqwest
//! away from the platform verifier: the system's certificate folder when it can be read (the same
//! roots the app trusts: Android's default network security configuration trusts the system store and
//! not the user-added one, and the app does not change that for other hosts), else the Mozilla roots
//! built into the program.
//!
//! [`tls_certs_only`]: reqwest::ClientBuilder::tls_certs_only

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use base64::Engine;

/// Where Android keeps the root certificates it trusts, best first. Since Android 14 the list is
/// updated through the Conscrypt module (`/apex/...`); the folder under `/system` is the older one,
/// which earlier versions use.
pub const ANDROID_CERT_DIRS: &[&str] = &["/apex/com.android.conscrypt/cacerts", "/system/etc/security/cacerts"];

/// A builder for an HTTP client that works on every platform AInum runs on. Use it wherever a
/// `reqwest::Client::builder()` was used.
pub fn client_builder() -> reqwest::ClientBuilder {
    #[cfg(target_os = "android")]
    {
        reqwest::Client::builder().tls_certs_only(android_roots().certs.iter().cloned())
    }
    #[cfg(not(target_os = "android"))]
    {
        reqwest::Client::builder()
    }
}

/// Where the roots of a [`Roots`] came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RootSource {
    /// The system's certificate folder.
    System(PathBuf),
    /// The Mozilla roots built into the program (no folder could be read).
    Bundled,
}

/// Root certificates handed to reqwest, and where they came from.
#[derive(Clone, Debug)]
pub struct Roots {
    pub certs: Vec<reqwest::Certificate>,
    pub source: RootSource,
}

/// The roots this Android process uses, read once.
pub fn android_roots() -> &'static Roots {
    static ROOTS: OnceLock<Roots> = OnceLock::new();
    ROOTS.get_or_init(|| {
        let dirs: Vec<&Path> = ANDROID_CERT_DIRS.iter().map(Path::new).collect();
        roots_from(&dirs)
    })
}

/// The roots of the first of [dirs] that holds usable certificates, else the bundled ones.
pub fn roots_from(dirs: &[&Path]) -> Roots {
    for dir in dirs {
        let Ok(ders) = read_cert_dir(dir) else { continue };
        let certs = usable(ders);
        if !certs.is_empty() {
            return Roots { certs, source: RootSource::System(dir.to_path_buf()) };
        }
    }
    Roots { certs: usable(bundled_ders()), source: RootSource::Bundled }
}

/// The Mozilla roots built into the program, as DER.
pub fn bundled_ders() -> Vec<Vec<u8>> {
    webpki_root_certs::TLS_SERVER_ROOT_CERTS.iter().map(|c| c.as_ref().to_vec()).collect()
}

/// Every certificate in the files of [dir], as DER. Android keeps one PEM certificate per file
/// (named after its hash), with the certificate's text description in front of it; a file may hold
/// several. Files that hold none, and sub-folders, are skipped.
pub fn read_cert_dir(dir: &Path) -> std::io::Result<Vec<Vec<u8>>> {
    let mut names: Vec<PathBuf> = std::fs::read_dir(dir)?.filter_map(|e| e.ok()).map(|e| e.path()).collect();
    // the same order on every read, so the same certificate wins when two are the same
    names.sort();
    let mut out = Vec::new();
    for path in names {
        if !path.is_file() {
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else { continue };
        out.extend(pem_certificates(&String::from_utf8_lossy(&bytes)));
    }
    Ok(out)
}

/// The DER bytes of every `CERTIFICATE` block in [text]; a block that is not valid base64 is skipped.
pub fn pem_certificates(text: &str) -> Vec<Vec<u8>> {
    const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
    const END: &str = "-----END CERTIFICATE-----";
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find(BEGIN) {
        let body = &rest[start + BEGIN.len()..];
        let Some(end) = body.find(END) else { break };
        let b64: String = body[..end].chars().filter(|c| !c.is_whitespace()).collect();
        if let Ok(der) = base64::engine::general_purpose::STANDARD.decode(b64.as_bytes())
            && !der.is_empty()
        {
            out.push(der);
        }
        rest = &body[end + END.len()..];
    }
    out
}

/// The certificates of [ders] that a client can be built with. All of them are tried at once first;
/// only when that fails is each one tried alone, so one certificate the TLS library cannot read does
/// not take the others down with it.
fn usable(ders: Vec<Vec<u8>>) -> Vec<reqwest::Certificate> {
    let certs: Vec<reqwest::Certificate> = ders.iter().filter_map(|d| reqwest::Certificate::from_der(d).ok()).collect();
    if certs.is_empty() || builds(&certs) {
        return certs;
    }
    certs.into_iter().filter(|c| builds(std::slice::from_ref(c))).collect()
}

fn builds(certs: &[reqwest::Certificate]) -> bool {
    reqwest::Client::builder().tls_certs_only(certs.iter().cloned()).build().is_ok()
}

/// The folder to name in `SSL_CERT_DIR` on Android so that libraries that read the native roots
/// themselves (`rustls-native-certs`, used by the WebSocket client) find the system's roots: the
/// first of [`ANDROID_CERT_DIRS`] that holds certificates. None elsewhere, when one of
/// `SSL_CERT_DIR` / `SSL_CERT_FILE` is set already, or when no folder can be read.
pub fn android_cert_dir_env() -> Option<PathBuf> {
    if !cfg!(target_os = "android") {
        return None;
    }
    if std::env::var_os("SSL_CERT_DIR").is_some() || std::env::var_os("SSL_CERT_FILE").is_some() {
        return None;
    }
    first_cert_dir(&ANDROID_CERT_DIRS.iter().map(Path::new).collect::<Vec<_>>())
}

/// The first of [dirs] that holds at least one certificate.
pub fn first_cert_dir(dirs: &[&Path]) -> Option<PathBuf> {
    dirs.iter().find(|d| read_cert_dir(d).is_ok_and(|c| !c.is_empty())).map(|d| d.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pem_of(der: &[u8]) -> String {
        let b64 = base64::engine::general_purpose::STANDARD.encode(der);
        let lines: Vec<String> = b64.as_bytes().chunks(64).map(|c| String::from_utf8_lossy(c).into_owned()).collect();
        format!("-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n", lines.join("\n"))
    }

    #[test]
    fn the_bundled_roots_are_many_and_all_usable() {
        let ders = bundled_ders();
        assert!(ders.len() > 100, "{}", ders.len());
        assert_eq!(usable(ders.clone()).len(), ders.len());
    }

    #[test]
    fn a_folder_like_androids_is_read_text_and_all() {
        let dir = tempfile::tempdir().unwrap();
        let ders = bundled_ders();
        // Android's files: the certificate's description first, then the PEM block
        for (i, der) in ders.iter().take(3).enumerate() {
            let text = format!("Certificate:\n    Data:\n        Version: 3 (0x2)\n{}", pem_of(der));
            std::fs::write(dir.path().join(format!("{i:08x}.0")), text).unwrap();
        }
        // two in one file, a file with none, and a folder: read, skipped, skipped
        std::fs::write(dir.path().join("both.pem"), format!("{}{}", pem_of(&ders[3]), pem_of(&ders[4]))).unwrap();
        std::fs::write(dir.path().join("README"), "nothing here").unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let read = read_cert_dir(dir.path()).unwrap();
        assert_eq!(read.len(), 5);
        let roots = roots_from(&[dir.path()]);
        assert_eq!(roots.source, RootSource::System(dir.path().to_path_buf()));
        assert_eq!(roots.certs.len(), 5);
        assert_eq!(first_cert_dir(&[Path::new("/no/such/folder"), dir.path()]).as_deref(), Some(dir.path()));
    }

    #[test]
    fn a_missing_or_empty_folder_falls_back_to_the_bundled_roots() {
        let empty = tempfile::tempdir().unwrap();
        std::fs::write(empty.path().join("x.0"), "-----BEGIN CERTIFICATE-----\n!!!not base64!!!\n-----END CERTIFICATE-----\n").unwrap();
        let roots = roots_from(&[Path::new("/no/such/folder"), empty.path()]);
        assert_eq!(roots.source, RootSource::Bundled);
        assert_eq!(roots.certs.len(), bundled_ders().len());
        assert!(first_cert_dir(&[empty.path()]).is_none());
    }

    #[test]
    fn a_certificate_the_library_refuses_is_left_out_alone() {
        let mut ders = bundled_ders().into_iter().take(2).collect::<Vec<_>>();
        ders.insert(1, b"not a certificate at all".to_vec());
        let certs = usable(ders);
        assert_eq!(certs.len(), 2);
    }

    #[test]
    fn pem_blocks_are_found_between_other_text() {
        let a = pem_of(b"abc");
        let text = format!("junk\n{a}middle\n{}", pem_of(b"defg"));
        assert_eq!(pem_certificates(&text), vec![b"abc".to_vec(), b"defg".to_vec()]);
        assert!(pem_certificates("-----BEGIN CERTIFICATE-----\nAAAA").is_empty());
    }

    #[test]
    fn the_builder_builds_here() {
        client_builder().build().unwrap();
        // what the Android path does, on this machine
        reqwest::Client::builder().tls_certs_only(roots_from(&[]).certs).build().unwrap();
        assert!(android_cert_dir_env().is_none());
    }
}
