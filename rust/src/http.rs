//! The one way every HTTP and WebSocket TLS client of AInum is made: [`client_builder`] and
//! [`tls_client_config`].
//!
//! All TLS connections enforce TLS 1.3 and hybrid post-quantum key exchange (`X25519MLKEM768`) by
//! default. For unmanaged external services verified not to support ML-KEM yet (such as
//! `api.github.com` / `github.com` during self-update), [`client_builder_unmanaged_fallback`]
//! offers `X25519MLKEM768` first while permitting classical TLS 1.3 key-exchange fallback.
//!
//! On a PC, server certificates are verified with the operating system's verifier
//! (`rustls-platform-verifier`). On Android, that verifier must be initialized from the JVM first,
//! which the standalone CLI process does not have; there the system certificate folder (or the
//! bundled Mozilla roots) is loaded directly into a `rustls::RootCertStore`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use base64::Engine;
use rustls::crypto::CryptoProvider;

/// Where Android keeps the root certificates it trusts, best first. Since Android 14 the list is
/// updated through the Conscrypt module (`/apex/...`); the folder under `/system` is the older one,
/// which earlier versions use.
pub const ANDROID_CERT_DIRS: &[&str] = &["/apex/com.android.conscrypt/cacerts", "/system/etc/security/cacerts"];

/// Build a `rustls` crypto provider restricted to TLS 1.3 cipher suites.
///
/// When `allow_unmanaged_fallback` is `false`, only `X25519MLKEM768` is offered.
/// When `true`, `X25519MLKEM768` is offered first with `X25519` and `SECP256R1` fallback for
/// unmanaged external endpoints that do not yet support ML-KEM.
pub fn mlkem_crypto_provider(allow_unmanaged_fallback: bool) -> Arc<CryptoProvider> {
    let mut provider = rustls::crypto::aws_lc_rs::default_provider();
    provider.kx_groups = if allow_unmanaged_fallback {
        vec![
            rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768,
            rustls::crypto::aws_lc_rs::kx_group::X25519,
            rustls::crypto::aws_lc_rs::kx_group::SECP256R1,
        ]
    } else {
        vec![rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768]
    };
    provider.cipher_suites.retain(|suite| suite.version() == &rustls::version::TLS13);
    Arc::new(provider)
}

/// Build a `rustls::ClientConfig` enforcing TLS 1.3 and ML-KEM-768 (or ML-KEM-first fallback for
/// unmanaged external services when `allow_unmanaged_fallback` is `true`).
pub fn tls_client_config(allow_unmanaged_fallback: bool) -> rustls::ClientConfig {
    let provider = mlkem_crypto_provider(allow_unmanaged_fallback);
    let builder = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .expect("TLS 1.3 is supported by aws-lc-rs");

    #[cfg(target_os = "android")]
    {
        let store = root_cert_store_from_ders(&android_root_ders());
        builder.with_root_certificates(store).with_no_client_auth()
    }
    #[cfg(not(target_os = "android"))]
    {
        let verifier = rustls_platform_verifier::Verifier::new(provider).expect("platform TLS verifier initialized");
        builder.dangerous().with_custom_certificate_verifier(Arc::new(verifier)).with_no_client_auth()
    }
}

fn http_tls_client_config(allow_unmanaged_fallback: bool) -> rustls::ClientConfig {
    let mut config = tls_client_config(allow_unmanaged_fallback);
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    config
}

/// A builder for an HTTP client that works on every platform AInum runs on and strictly enforces
/// TLS 1.3 + `X25519MLKEM768`. Use it wherever a `reqwest::Client::builder()` was used.
pub fn client_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder().tls_backend_preconfigured(http_tls_client_config(false))
}

/// A builder for unmanaged external services verified not to support ML-KEM yet (e.g. GitHub
/// Releases on `api.github.com` / `github.com`). Still enforces TLS 1.3 and offers
/// `X25519MLKEM768` first.
pub fn client_builder_unmanaged_fallback() -> reqwest::ClientBuilder {
    reqwest::Client::builder().tls_backend_preconfigured(http_tls_client_config(true))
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

#[cfg(any(target_os = "android", test))]
fn android_root_ders() -> Vec<Vec<u8>> {
    for dir in ANDROID_CERT_DIRS.iter().map(Path::new) {
        if let Ok(ders) = read_cert_dir(dir)
            && !ders.is_empty()
        {
            return ders;
        }
    }
    bundled_ders()
}

#[cfg(any(target_os = "android", test))]
fn root_cert_store_from_ders(ders: &[Vec<u8>]) -> rustls::RootCertStore {
    let mut store = rustls::RootCertStore::empty();
    for der in ders {
        let _ = store.add(rustls_pki_types::CertificateDer::from(der.clone()));
    }
    if store.is_empty() {
        for der in bundled_ders() {
            let _ = store.add(rustls_pki_types::CertificateDer::from(der));
        }
    }
    store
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
    use rustls::{ClientConnection, NamedGroup, ProtocolVersion, ServerConfig, ServerConnection};
    use rustls_pki_types::pem::PemObject;
    use rustls_pki_types::{CertificateDer, PrivateKeyDer, ServerName};
    use std::process::Command;

    fn pem_of(der: &[u8]) -> String {
        let b64 = base64::engine::general_purpose::STANDARD.encode(der);
        let lines: Vec<String> = b64.as_bytes().chunks(64).map(|c| String::from_utf8_lossy(c).into_owned()).collect();
        format!("-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n", lines.join("\n"))
    }

    fn generate_test_ca_and_leaf() -> (CertificateDer<'static>, Vec<CertificateDer<'static>>, PrivateKeyDer<'static>) {
        let dir = tempfile::tempdir().unwrap();
        let ca_cert_path = dir.path().join("ca.crt");
        let ca_key_path = dir.path().join("ca.key");
        let leaf_csr_path = dir.path().join("leaf.csr");
        let leaf_cert_path = dir.path().join("leaf.crt");
        let leaf_key_path = dir.path().join("leaf.key");
        let ext_path = dir.path().join("leaf.ext");
        std::fs::write(
            &ext_path,
            "basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\nsubjectAltName=DNS:localhost,IP:127.0.0.1\n",
        )
        .unwrap();
        let out = Command::new("openssl")
            .args([
                "req",
                "-x509",
                "-newkey",
                "ec",
                "-pkeyopt",
                "ec_paramgen_curve:P-256",
                "-nodes",
                "-subj",
                "/CN=Test CA",
                "-addext",
                "basicConstraints=critical,CA:TRUE",
                "-addext",
                "keyUsage=critical,keyCertSign",
                "-days",
                "1",
                "-keyout",
            ])
            .arg(&ca_key_path)
            .arg("-out")
            .arg(&ca_cert_path)
            .output()
            .expect("openssl req ca failed");
        assert!(out.status.success(), "openssl req ca failed: {}", String::from_utf8_lossy(&out.stderr));
        let out = Command::new("openssl")
            .args(["req", "-new", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes", "-subj", "/CN=localhost", "-keyout"])
            .arg(&leaf_key_path)
            .arg("-out")
            .arg(&leaf_csr_path)
            .output()
            .expect("openssl req leaf failed");
        assert!(out.status.success(), "openssl req leaf failed: {}", String::from_utf8_lossy(&out.stderr));
        let out = Command::new("openssl")
            .args(["x509", "-req", "-CAcreateserial", "-days", "1", "-in"])
            .arg(&leaf_csr_path)
            .arg("-CA")
            .arg(&ca_cert_path)
            .arg("-CAkey")
            .arg(&ca_key_path)
            .arg("-extfile")
            .arg(&ext_path)
            .arg("-out")
            .arg(&leaf_cert_path)
            .output()
            .expect("openssl x509 sign failed");
        assert!(out.status.success(), "openssl x509 sign failed: {}", String::from_utf8_lossy(&out.stderr));
        let ca_pem = std::fs::read(&ca_cert_path).unwrap();
        let cert_pem = std::fs::read(&leaf_cert_path).unwrap();
        let key_pem = std::fs::read(&leaf_key_path).unwrap();
        let ca_cert = CertificateDer::from_pem_slice(&ca_pem).unwrap();
        let certs = CertificateDer::pem_slice_iter(&cert_pem).collect::<Result<Vec<_>, _>>().unwrap();
        let key = PrivateKeyDer::from_pem_slice(&key_pem).unwrap();
        (ca_cert, certs, key)
    }

    fn drive_handshake(client: &mut ClientConnection, server: &mut ServerConnection) -> Result<(), rustls::Error> {
        let mut buf = Vec::new();
        while client.is_handshaking() || server.is_handshaking() {
            buf.clear();
            client.write_tls(&mut buf).unwrap();
            if !buf.is_empty() {
                let mut slice = buf.as_slice();
                while !slice.is_empty() {
                    if server.read_tls(&mut slice).unwrap() == 0 {
                        break;
                    }
                }
                server.process_new_packets()?;
            }
            buf.clear();
            server.write_tls(&mut buf).unwrap();
            if !buf.is_empty() {
                let mut slice = buf.as_slice();
                while !slice.is_empty() {
                    if client.read_tls(&mut slice).unwrap() == 0 {
                        break;
                    }
                }
                client.process_new_packets()?;
            }
        }
        Ok(())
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
        client_builder_unmanaged_fallback().build().unwrap();
        let store = root_cert_store_from_ders(&android_root_ders());
        assert!(!store.is_empty());
        assert!(android_cert_dir_env().is_none());
    }

    #[test]
    fn strict_and_fallback_tls_policies_behave_as_required() {
        let (ca_cert, certs, key) = generate_test_ca_and_leaf();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(ca_cert).unwrap();

        let strict_client = Arc::new(
            rustls::ClientConfig::builder_with_provider(mlkem_crypto_provider(false))
                .with_protocol_versions(&[&rustls::version::TLS13])
                .unwrap()
                .with_root_certificates(roots.clone())
                .with_no_client_auth(),
        );
        let fallback_client = Arc::new(
            rustls::ClientConfig::builder_with_provider(mlkem_crypto_provider(true))
                .with_protocol_versions(&[&rustls::version::TLS13])
                .unwrap()
                .with_root_certificates(roots)
                .with_no_client_auth(),
        );

        let mut mlkem_srv_provider = rustls::crypto::aws_lc_rs::default_provider();
        mlkem_srv_provider.kx_groups = vec![rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768];
        let mlkem_srv = Arc::new(
            ServerConfig::builder_with_provider(Arc::new(mlkem_srv_provider))
                .with_protocol_versions(&[&rustls::version::TLS13])
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(certs.clone(), key.clone_key())
                .unwrap(),
        );

        let mut x25519_srv_provider = rustls::crypto::aws_lc_rs::default_provider();
        x25519_srv_provider.kx_groups = vec![rustls::crypto::aws_lc_rs::kx_group::X25519];
        let x25519_srv = Arc::new(
            ServerConfig::builder_with_provider(Arc::new(x25519_srv_provider))
                .with_protocol_versions(&[&rustls::version::TLS13])
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(certs.clone(), key.clone_key())
                .unwrap(),
        );

        let tls12_srv = Arc::new(
            ServerConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
                .with_protocol_versions(&[&rustls::version::TLS12])
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(certs, key)
                .unwrap(),
        );

        // Strict accepts X25519MLKEM768, rejects classical-only and TLS 1.2.
        let mut c = ClientConnection::new(strict_client.clone(), ServerName::try_from("localhost").unwrap()).unwrap();
        let mut s = ServerConnection::new(mlkem_srv.clone()).unwrap();
        drive_handshake(&mut c, &mut s).expect("strict ML-KEM-768 handshake should succeed");
        assert_eq!(c.protocol_version(), Some(ProtocolVersion::TLSv1_3));
        assert_eq!(c.negotiated_key_exchange_group().unwrap().name(), NamedGroup::X25519MLKEM768);

        let mut c = ClientConnection::new(strict_client.clone(), ServerName::try_from("localhost").unwrap()).unwrap();
        let mut s = ServerConnection::new(x25519_srv.clone()).unwrap();
        assert!(drive_handshake(&mut c, &mut s).is_err());

        let mut c = ClientConnection::new(strict_client, ServerName::try_from("localhost").unwrap()).unwrap();
        let mut s = ServerConnection::new(tls12_srv.clone()).unwrap();
        assert!(drive_handshake(&mut c, &mut s).is_err());

        // Fallback prefers ML-KEM, allows classical TLS 1.3, and still rejects TLS 1.2.
        let mut c = ClientConnection::new(fallback_client.clone(), ServerName::try_from("localhost").unwrap()).unwrap();
        let mut s = ServerConnection::new(mlkem_srv).unwrap();
        drive_handshake(&mut c, &mut s).expect("fallback prefers ML-KEM");
        assert_eq!(c.negotiated_key_exchange_group().unwrap().name(), NamedGroup::X25519MLKEM768);

        let mut c = ClientConnection::new(fallback_client.clone(), ServerName::try_from("localhost").unwrap()).unwrap();
        let mut s = ServerConnection::new(x25519_srv).unwrap();
        drive_handshake(&mut c, &mut s).expect("fallback allows classical TLS 1.3 for unmanaged hosts");
        assert_eq!(c.protocol_version(), Some(ProtocolVersion::TLSv1_3));

        let mut c = ClientConnection::new(fallback_client, ServerName::try_from("localhost").unwrap()).unwrap();
        let mut s = ServerConnection::new(tls12_srv).unwrap();
        assert!(drive_handshake(&mut c, &mut s).is_err());
    }
}
