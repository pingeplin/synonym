//! "Core has no trust-all code": `scripts/check-no-trust-all.sh` finds code that can trust any certificate.

use std::path::{Path, PathBuf};
use std::process::Command;

const TRUST_ALL_SWITCH: &str = concat!("danger_accept_", "invalid_certs(true)");
const VERIFIER_IMPL: &str = concat!("impl rustls::client::danger::ServerCert", "Verifier for AcceptAll {}");

fn script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/check-no-trust-all.sh")
}

fn check(dir: &Path) -> bool {
    Command::new("bash").arg(script()).arg(dir).output().unwrap().status.success()
}

fn tree(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join("no_trust_all").join(name);
    let _ = std::fs::remove_dir_all(&root);
    for (path, content) in files {
        let file = root.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, content).unwrap();
    }
    root
}

#[test]
fn core_has_no_trust_all_code() {
    assert!(check(&Path::new(env!("CARGO_MANIFEST_DIR")).join("..")));
}

#[test]
fn script_rejects_a_trust_all_switch() {
    let dir = tree("switch", &[("app/src/lib.rs", &format!("builder.{TRUST_ALL_SWITCH};"))]);
    assert!(!check(&dir));
}

#[test]
fn script_rejects_a_verifier_outside_the_tls_module() {
    let dir = tree("verifier_outside", &[("syno-connect/src/net.rs", VERIFIER_IMPL)]);
    assert!(!check(&dir));
}

#[test]
fn script_allows_a_verifier_inside_the_tls_module() {
    let dir = tree("verifier_inside", &[("syno-connect/src/tls/verifier.rs", VERIFIER_IMPL)]);
    assert!(check(&dir));
}
