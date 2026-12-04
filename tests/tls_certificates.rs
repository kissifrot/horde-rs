#![cfg(target_os = "linux")]

mod common;
use aws_lc_sys as aws_lc;
use common::CommandTimeout;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::Path,
    process::Command,
    ptr::{self, NonNull},
    sync::Arc,
    thread,
};
use tokio_rustls::rustls::{
    AlertDescription, Error, ServerConfig, ServerConnection, SignatureAlgorithm, SignatureScheme,
    StreamOwned,
    crypto::aws_lc_rs,
    pki_types::{CertificateDer, PrivatePkcs8KeyDer, SubjectPublicKeyInfoDer, pem::PemObject},
    sign::{CertifiedKey, Signer, SigningKey, SingleCertAndKey},
    version::TLS13,
};

#[test]
fn trusted_self_signed_certificate_still_requires_a_strong_rsa_key() {
    let strong = run_with_trusted_certificate(2048, true);
    assert_eq!(strong["status_codes"], json!({"200": 1}));
    assert_eq!(strong["failed"], 0);

    let weak = run_with_trusted_certificate(1024, false);
    assert_eq!(weak["failure_details"]["connection"], 1);
}

fn run_with_trusted_certificate(bits: u16, expect_success: bool) -> Value {
    // These public test keys are only for the loopback server.
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tls");
    let certificate = fixtures.join(format!("self-signed-rsa-{bits}.pem"));
    let key = fixtures.join(format!("self-signed-rsa-{bits}-key.pem"));
    let cert = CertificateDer::from_pem_file(&certificate).unwrap();
    let key = PrivatePkcs8KeyDer::from_pem_file(key).unwrap();
    let spki = ParsedFixtureKey::new(&key).spki();
    let identity = CertifiedKey::new(
        vec![cert],
        Arc::new(FixtureRsaKey {
            key: Arc::new(key),
            spki,
        }),
    );
    identity.keys_match().unwrap();
    // Use the same signature scheme for both keys so the test isolates key size.
    let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_protocol_versions(&[&TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(SingleCertAndKey::from(identity)));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut connection, _) = common::accept(&listener);
        let mut tls = ServerConnection::new(Arc::new(config)).unwrap();
        if let Err(error) = tls.complete_io(&mut connection) {
            assert!(!expect_success, "{error}");
            let tls_error = error
                .get_ref()
                .and_then(|source| source.downcast_ref::<Error>());
            assert!(
                matches!(
                    tls_error,
                    Some(Error::AlertReceived(
                        AlertDescription::DecryptError | AlertDescription::BadCertificate
                    ))
                ),
                "{error}"
            );
            return;
        }

        assert!(expect_success, "Horde accepted the RSA-{bits} certificate");
        let mut stream = StreamOwned::new(tls, connection);
        let mut request = BufReader::new(&mut stream);
        let mut line = String::new();
        request.read_line(&mut line).unwrap();
        assert_eq!(line, "GET / HTTP/1.1\r\n");
        loop {
            line.clear();
            assert_ne!(request.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
        }
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .unwrap();
        stream.flush().unwrap();
    });
    let output = Command::new(env!("CARGO_BIN_EXE_horde"))
        .env("SSL_CERT_FILE", &certificate)
        .env_remove("SSL_CERT_DIR")
        .env("NO_PROXY", "127.0.0.1")
        .env("no_proxy", "127.0.0.1")
        .args(["-n", "1", "-c", "1", "--timeout", "5", "--json"])
        .arg(format!("https://{address}/"))
        .output_timeout()
        .unwrap();
    server.join().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

// The standard rustls signer rejects the RSA-1024 key before it reaches Horde.
#[derive(Clone, Debug)]
struct FixtureRsaKey {
    key: Arc<PrivatePkcs8KeyDer<'static>>,
    spki: SubjectPublicKeyInfoDer<'static>,
}

impl SigningKey for FixtureRsaKey {
    fn choose_scheme(&self, offered: &[SignatureScheme]) -> Option<Box<dyn Signer>> {
        offered
            .contains(&self.scheme())
            .then(|| Box::new(self.clone()) as Box<dyn Signer>)
    }

    fn public_key(&self) -> Option<SubjectPublicKeyInfoDer<'_>> {
        Some(self.spki.as_ref().into())
    }

    fn algorithm(&self) -> SignatureAlgorithm {
        SignatureAlgorithm::RSA
    }
}

impl Signer for FixtureRsaKey {
    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, Error> {
        ParsedFixtureKey::new(&self.key).sign(message)
    }

    fn scheme(&self) -> SignatureScheme {
        SignatureScheme::RSA_PSS_SHA256
    }
}

// The existing AWS-LC backend can sign with the public test key through its C API.
// Parse the key per use so its native handle stays on the calling thread.
struct ParsedFixtureKey(NonNull<aws_lc::EVP_PKEY>);

impl ParsedFixtureKey {
    fn new(key: &PrivatePkcs8KeyDer<'_>) -> Self {
        let der = key.secret_pkcs8_der();
        let mut input = der.as_ptr();
        // SAFETY: input points to der for the entire call. A null first argument
        // makes AWS-LC allocate a fresh key and transfer ownership to the caller.
        let key = unsafe {
            aws_lc::d2i_AutoPrivateKey(ptr::null_mut(), &mut input, der.len().try_into().unwrap())
        };
        Self(NonNull::new(key).expect("AWS-LC could not parse the test key"))
    }

    fn spki(&self) -> SubjectPublicKeyInfoDer<'static> {
        // SAFETY: this is a live EVP key. A null output only queries the size.
        let len = unsafe { aws_lc::i2d_PUBKEY(self.0.as_ptr(), ptr::null_mut()) };
        assert!(len > 0, "AWS-LC could not measure the test public key");
        let mut der = vec![0; len as usize];
        let mut output = der.as_mut_ptr();
        // SAFETY: the output buffer has the size AWS-LC reported for this key.
        let written = unsafe { aws_lc::i2d_PUBKEY(self.0.as_ptr(), &mut output) };
        assert_eq!(written, len);
        der.into()
    }

    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, Error> {
        // SAFETY: the returned RSA key is borrowed from the live EVP key.
        let rsa = unsafe { aws_lc::EVP_PKEY_get0_RSA(self.0.as_ptr()) };
        assert!(!rsa.is_null(), "the TLS test key must be RSA");
        // SAFETY: RSA_size reads the borrowed key. SHA256 reads message and
        // writes a digest of exactly SHA256_DIGEST_LENGTH bytes.
        let (size, digest) = unsafe {
            let mut digest = [0; aws_lc::SHA256_DIGEST_LENGTH as usize];
            aws_lc::SHA256(message.as_ptr(), message.len(), digest.as_mut_ptr());
            (aws_lc::RSA_size(rsa) as usize, digest)
        };
        let mut signature = vec![0; size];
        let mut len = 0;
        // SAFETY: rsa remains live, digest is a SHA-256 digest, and signature
        // has RSA_size writable bytes, as required by RSA_sign_pss_mgf1.
        let success = unsafe {
            aws_lc::RSA_sign_pss_mgf1(
                rsa,
                &mut len,
                signature.as_mut_ptr(),
                signature.len(),
                digest.as_ptr(),
                digest.len(),
                aws_lc::EVP_sha256(),
                ptr::null(),
                aws_lc::RSA_PSS_SALTLEN_DIGEST,
            )
        };
        if success != 1 {
            return Err(Error::General(
                "AWS-LC could not sign with the test key".into(),
            ));
        }
        signature.truncate(len);
        Ok(signature)
    }
}

impl Drop for ParsedFixtureKey {
    fn drop(&mut self) {
        // SAFETY: this handle owns the key returned by d2i_AutoPrivateKey.
        unsafe { aws_lc::EVP_PKEY_free(self.0.as_ptr()) }
    }
}
