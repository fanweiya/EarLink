use anyhow::{ensure, Context, Result};
use ed25519_dalek::{Signature, VerifyingKey};
use semver::Version;

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
pub const MAX_SIZE: usize = 24 * 1024 * 1024;
pub const MAGIC: &[u8] = b"EarLink/Windows-x64/v1";
pub const VERSION_SIZE: usize = 32;
const SIGNATURE_SIZE: usize = 64;

// The PE overlay contains the product marker, padded version, and Ed25519 signature.
pub fn verify(data: &[u8]) -> Result<Version> {
    let raw = hex::decode(include_str!("../publisher.pub").trim())?;
    let key = VerifyingKey::from_bytes(&raw.try_into().ok().context("更新公钥不正确")?)?;
    verify_with(data, &key)
}

fn verify_with(data: &[u8], key: &VerifyingKey) -> Result<Version> {
    let trailer = MAGIC.len() + VERSION_SIZE + SIGNATURE_SIZE;
    ensure!(
        (trailer + 2..=MAX_SIZE).contains(&data.len()) && data.starts_with(b"MZ"),
        "更新包格式不正确"
    );
    let (body, bytes) = data.split_at(data.len() - SIGNATURE_SIZE);
    let suffix = &data[data.len() - trailer..];
    ensure!(suffix.starts_with(MAGIC), "不是已签名的 EarLink 更新包");
    key.verify_strict(body, &Signature::from_slice(bytes)?)
        .context("更新签名校验失败，已取消安装")?;
    let version = std::str::from_utf8(&body[body.len() - VERSION_SIZE..])?.trim_end_matches('\0');
    stable_version(version)
}

pub fn stable_version(value: &str) -> Result<Version> {
    let v = Version::parse(value)?;
    ensure!(v.pre.is_empty() && v.build.is_empty(), "仅支持正式版更新");
    Ok(v)
}

pub fn verify_update(data: &[u8], expected: &Version) -> Result<()> {
    let version = verify(data)?;
    ensure!(
        version == *expected && version > stable_version(CURRENT)?,
        "更新版本不匹配或已过期"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    #[test]
    fn verified_bytes_include_executable_and_version() {
        let key = SigningKey::from_bytes(&[10; 32]);
        let mut package = b"MZtest".to_vec();
        package.extend(MAGIC);
        let mut field = [0; VERSION_SIZE];
        field[..5].copy_from_slice(b"2.0.0");
        package.extend(field);
        package.extend(key.sign(&package).to_bytes());
        assert_eq!(
            verify_with(&package, &key.verifying_key()).unwrap(),
            Version::new(2, 0, 0)
        );
        assert!(verify(&package).is_err());
        for offset in [2, 8, 6 + MAGIC.len(), package.len() - 1] {
            package[offset] ^= 1;
            assert!(verify_with(&package, &key.verifying_key()).is_err());
            package[offset] ^= 1;
        }
        assert!(verify(&[]).is_err());
        assert!(stable_version("0.3.0-rc.1").is_err());
        assert!(stable_version("1.0.0+dev").is_err());
    }
}
