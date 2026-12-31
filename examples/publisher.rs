#[path = "../src/package.rs"]
#[allow(dead_code)]
mod package;
#[path = "../src/windows.rs"]
#[allow(dead_code)]
mod windows;

use anyhow::{ensure, Context, Result};
use ed25519_dalek::{Signer, SigningKey};
use std::io::Write;
use std::process::{Command, Stdio};
use std::{env, fs, path::PathBuf};

fn configure_ci(key: &SigningKey) -> Result<()> {
    ensure!(env::var_os("CI").is_none(), "请在原发布账户本机配置");
    let mut child = Command::new("gh")
        .args([
            "secret",
            "set",
            "EARLINK_SIGNING_SEED_HEX",
            "--repo",
            "github.com/fanweiya/EarLink",
            "--env",
            "update-signing",
        ])
        .env_remove("GH_DEBUG")
        .stdin(Stdio::piped())
        .spawn()
        .context("请安装 GitHub CLI 并登录发布账户")?;
    child
        .stdin
        .take()
        .context("无法打开 GitHub CLI 的输入管道")?
        .write_all(hex::encode(key.to_bytes()).as_bytes())?;
    ensure!(child.wait()?.success(), "GitHub 环境密钥配置失败");
    println!("公钥匹配，已配置 EarLink 的 update-signing 环境密钥");
    Ok(())
}

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let action = args
        .next()
        .context("请指定 init、sign、verify 或 configure-ci")?;
    if action == "verify" {
        let data = fs::read(args.next().context("请指定安装包")?)?;
        println!("签名有效，版本 {}", package::verify(&data)?);
        return Ok(());
    }
    let dir = PathBuf::from(env::var_os("LOCALAPPDATA").context("缺少用户目录")?)
        .join("EarLink-Publisher");
    let path = dir.join("signing.dpapi");
    if action == "init" {
        ensure!(!path.exists(), "本机已有发布密钥");
        let mut seed = [0; 32];
        getrandom::getrandom(&mut seed)?;
        fs::create_dir_all(dir)?;
        fs::write(path, windows::protect(&hex::encode(seed))?)?;
        println!(
            "{}",
            hex::encode(SigningKey::from_bytes(&seed).verifying_key().as_bytes())
        );
        return Ok(());
    }
    ensure!(action == "sign" || action == "configure-ci", "操作无效");
    let sealed = fs::read_to_string(path).context("请在持有发布密钥的 Windows 用户下签名")?;
    let mut seed = [0; 32];
    hex::decode_to_slice(windows::unprotect(&sealed)?, &mut seed)?;
    let key = SigningKey::from_bytes(&seed);
    ensure!(
        hex::encode(key.verifying_key().as_bytes()) == include_str!("../publisher.pub").trim(),
        "发布密钥与项目不匹配"
    );
    if action == "configure-ci" {
        return configure_ci(&key);
    }
    let mut data = fs::read(args.next().context("请指定编译好的程序")?)?;
    ensure!(package::verify(&data).is_err(), "程序已有签名");
    let version = package::CURRENT;
    package::stable_version(version)?;
    ensure!(version.len() <= package::VERSION_SIZE, "版本号过长");
    data.extend(package::MAGIC);
    let mut field = [0; package::VERSION_SIZE];
    field[..version.len()].copy_from_slice(version.as_bytes());
    data.extend(field);
    data.extend(key.sign(&data).to_bytes());
    ensure!(
        package::verify(&data)?.to_string() == version,
        "签名自检失败"
    );
    fs::write(args.next().context("请指定输出文件名")?, data)?;
    Ok(())
}
