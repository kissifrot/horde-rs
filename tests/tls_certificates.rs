#![cfg(target_os = "linux")]

mod common;
use common::CommandTimeout;
use std::process::Command;

#[test]
fn trusted_self_signed_certificate_still_requires_a_strong_rsa_key() {
    let output = Command::new("python3")
        .args([
            "-c",
            include_str!("fixtures/tls/self_signed.py"),
            env!("CARGO_BIN_EXE_horde"),
        ])
        .output_timeout()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
