//! Checking the install bundle before it is pushed to a server. The bundle carries `SHA256SUMS` and, when it was built
//! with a release key, `SHA256SUMS.sig` (an OpenSSH signature, namespace `overseer-bundle`). Once a trusted key is
//! pinned in `release_signers` in the app's config folder, only a bundle signed by it is installed. The private key is
//! never read here, and nothing in this module changes a machine.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const NAMESPACE: &str = "overseer-bundle";
const IDENTITY: &str = "overseer-release";
const SSH_KEYGEN: &str = "/usr/bin/ssh-keygen";

#[derive(Debug, Clone, PartialEq)]
pub enum Signature {
    /// Signed by the pinned key.
    Valid,
    /// A signature is present, but no key is pinned to check it against.
    Unverifiable,
    /// No signature, and no key is pinned, so none was asked for.
    Unsigned,
}

impl Signature {
    pub fn label(&self) -> &'static str {
        match self {
            Signature::Valid => "valid",
            Signature::Unverifiable => "signed, but no trusted key is pinned",
            Signature::Unsigned => "unsigned",
        }
    }
}

pub fn signers_path() -> PathBuf {
    crate::registry::config_dir().join("release_signers")
}

/// The bundle's files must match its checksum list, and, when a key is pinned, the list must carry a valid signature
/// from it. Errors say what to do; nothing is installed on an error.
pub fn verify_bundle(dir: &Path, signers: &Path) -> Result<Signature, String> {
    let sums = dir.join("SHA256SUMS");
    let sig = dir.join("SHA256SUMS.sig");
    let ok = Command::new("sha256sum")
        .args(["--check", "--quiet", "SHA256SUMS"])
        .current_dir(dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("could not check the bundle's checksums ({e})"))?
        .success();
    if !ok {
        return Err("The install bundle does not match its checksum list (a file was changed or is missing). Rebuild it with deploy/build-bundle.sh. Nothing was installed.".into());
    }
    let pinned = signers.is_file();
    if !sig.is_file() {
        return if pinned {
            Err("This app only installs bundles signed by your release key, and this bundle is not signed. Rebuild it with deploy/build-bundle.sh (it signs with the key in your config folder). Nothing was installed.".into())
        } else {
            Ok(Signature::Unsigned)
        };
    }
    if !pinned {
        return Ok(Signature::Unverifiable);
    }
    let text = std::fs::read(&sums).map_err(|e| e.to_string())?;
    let mut child = Command::new(SSH_KEYGEN)
        .args(["-Y", "verify", "-f"])
        .arg(signers)
        .args(["-I", IDENTITY, "-n", NAMESPACE, "-s"])
        .arg(&sig)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("could not run ssh-keygen to check the signature ({e})"))?;
    child.stdin.take().ok_or("no stdin")?.write_all(&text).map_err(|e| e.to_string())?;
    if child.wait().map_err(|e| e.to_string())?.success() {
        Ok(Signature::Valid)
    } else {
        Err("The bundle's signature does not match your pinned release key. It may have been changed after it was built. Nothing was installed.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command as C;

    struct Rig {
        dir: tempfile::TempDir,
    }

    impl Rig {
        fn new() -> Self {
            Rig { dir: tempfile::tempdir().unwrap() }
        }
        fn bundle(&self) -> PathBuf {
            let p = self.dir.path().join("bundle");
            std::fs::create_dir_all(&p).unwrap();
            p
        }
        fn sums(&self) {
            let b = self.bundle();
            if !b.join("a.bin").exists() {
                std::fs::write(b.join("a.bin"), "payload").unwrap();
            }
            let out = C::new("sha256sum").arg("a.bin").current_dir(&b).output().unwrap();
            std::fs::write(b.join("SHA256SUMS"), out.stdout).unwrap();
        }
        fn key(&self, name: &str) -> PathBuf {
            let k = self.dir.path().join(name);
            let st = C::new(SSH_KEYGEN).args(["-q", "-t", "ed25519", "-N", "", "-C", "test", "-f"]).arg(&k).status().unwrap();
            assert!(st.success());
            k
        }
        fn pin(&self, key: &Path) -> PathBuf {
            let publ = std::fs::read_to_string(key.with_extension("pub")).unwrap();
            let parts: Vec<&str> = publ.split_whitespace().collect();
            let p = self.dir.path().join("release_signers");
            std::fs::write(&p, format!("{IDENTITY} namespaces=\"{NAMESPACE}\" {} {}\n", parts[0], parts[1])).unwrap();
            p
        }
        fn sign(&self, key: &Path) {
            let st = C::new(SSH_KEYGEN)
                .args(["-Y", "sign", "-q", "-n", NAMESPACE, "-f"])
                .arg(key)
                .arg(self.bundle().join("SHA256SUMS"))
                .status()
                .unwrap();
            assert!(st.success());
        }
        fn nowhere(&self) -> PathBuf {
            self.dir.path().join("no-such-signers")
        }
    }

    #[test]
    fn a_bundle_signed_by_the_pinned_key_is_valid() {
        let r = Rig::new();
        r.sums();
        let k = r.key("k1");
        r.sign(&k);
        assert_eq!(verify_bundle(&r.bundle(), &r.pin(&k)).unwrap(), Signature::Valid);
    }

    #[test]
    fn a_changed_file_fails_the_checksums_before_anything_else() {
        let r = Rig::new();
        r.sums();
        std::fs::write(r.bundle().join("a.bin"), "tampered").unwrap();
        assert!(verify_bundle(&r.bundle(), &r.nowhere()).unwrap_err().contains("checksum list"));
    }

    #[test]
    fn a_rewritten_checksum_list_fails_the_signature() {
        let r = Rig::new();
        r.sums();
        let k = r.key("k1");
        r.sign(&k);
        std::fs::write(r.bundle().join("a.bin"), "tampered").unwrap();
        r.sums(); // an attacker fixes the list to match the new file
        assert!(verify_bundle(&r.bundle(), &r.pin(&k)).unwrap_err().contains("does not match your pinned release key"));
    }

    #[test]
    fn a_bundle_signed_by_another_key_is_refused() {
        let r = Rig::new();
        r.sums();
        let (mine, other) = (r.key("mine"), r.key("other"));
        r.sign(&other);
        assert!(verify_bundle(&r.bundle(), &r.pin(&mine)).is_err());
    }

    #[test]
    fn once_a_key_is_pinned_an_unsigned_bundle_is_refused() {
        let r = Rig::new();
        r.sums();
        let k = r.key("k1");
        assert!(verify_bundle(&r.bundle(), &r.pin(&k)).unwrap_err().contains("not signed"));
    }

    #[test]
    fn without_a_pinned_key_the_bundle_is_allowed_and_said_to_be_unsigned_or_unverifiable() {
        let r = Rig::new();
        r.sums();
        assert_eq!(verify_bundle(&r.bundle(), &r.nowhere()).unwrap(), Signature::Unsigned);
        let k = r.key("k1");
        r.sign(&k);
        assert_eq!(verify_bundle(&r.bundle(), &r.nowhere()).unwrap(), Signature::Unverifiable);
    }
}
