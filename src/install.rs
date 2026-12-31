use crate::{package, settings, windows};
use anyhow::{ensure, Context, Result};
use std::{fs, path::Path, process::Command, thread, time::Duration};

pub fn run(exe: &Path, source: bool, updating: bool, stage_only: bool) -> Result<()> {
    if updating || stage_only {
        let version = package::verify(&fs::read(exe)?)?;
        ensure!(
            version == package::stable_version(package::CURRENT)?,
            "更新文件与版本不符"
        );
    }
    if updating {
        for _ in 0..100 {
            if !windows::running() {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        ensure!(!windows::running(), "旧版程序尚未退出，请稍后重试");
    }
    let base = settings::dir()?;
    let target = base.join("EarLink.exe");
    let existing = target.exists();
    ensure!(existing || !stage_only, "尚未安装 EarLink");
    let backup = base.join("EarLink.previous.exe");
    if exe != target {
        replace(exe, &target, &backup)
            .context("更新未完成。请从托盘退出 EarLink 后重新运行安装包")?;
    }
    if stage_only {
        return Ok(());
    }
    if windows::running() {
        let message:Vec<u16>="新版已安装，正在使用的连接不受影响。请从托盘退出后重新打开 EarLink，或在下次登录时使用新版。\0".encode_utf16().collect();
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW(
                std::ptr::null_mut(),
                message.as_ptr(),
                std::ptr::null(),
                0x40,
            );
        }
        return Ok(());
    }
    let mut launch = Command::new(&target);
    if !existing && !updating {
        launch.arg("--installed");
    }
    if source {
        launch.arg("--source");
    }
    if let Err(err) = launch.spawn() {
        if existing && exe != target {
            fs::rename(&backup, &target).context("启动失败，请从 EarLink.previous.exe 恢复")?;
            Command::new(target).spawn()?;
        }
        return Err(err).context("新版启动失败");
    }
    Ok(())
}

// Stage on the destination volume. A running Windows image may be renamed, not overwritten.
fn same_content(a: &Path, b: &Path) -> bool {
    match (fs::read(a), fs::read(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

fn replace(from: &Path, target: &Path, backup: &Path) -> Result<()> {
    // 重放同一安装包：正式件已是本次内容就不再轮转，备份保留上一版。
    if target.exists() && same_content(from, target) {
        return Ok(());
    }
    let staged = target.with_extension("new");
    // 上次在两次改名之间中断：正式件缺失、暂存件已核实为本次内容，直接提交暂存件。
    if !target.exists() && staged.exists() && same_content(from, &staged) {
        return fs::rename(&staged, target).map_err(Into::into);
    }
    fs::copy(from, &staged)?;
    let had_old = target.exists();
    if had_old {
        fs::rename(target, backup)?;
    }
    if let Err(err) = fs::rename(staged, target) {
        if had_old {
            fs::rename(backup, target)?;
        }
        return Err(err.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replacement_preserves_old_file_and_settings() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("EarLink-test-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let old = dir.join("app.exe");
        let backup = dir.join("previous.exe");
        let new = dir.join("signed.exe");
        let config = dir.join("settings.json");
        fs::write(&config, b"prefs")?;
        fs::write(&old, b"before")?;
        assert!(replace(&new, &old, &backup).is_err());
        assert_eq!(fs::read(&old)?, b"before");
        fs::write(&new, b"after")?;
        replace(&new, &old, &backup)?;
        assert_eq!(fs::read(&old)?, b"after");
        assert_eq!(fs::read(&backup)?, b"before");
        // 重放同一安装包不得把备份冲成新版。
        replace(&new, &old, &backup)?;
        assert_eq!(fs::read(&old)?, b"after");
        assert_eq!(fs::read(&backup)?, b"before");
        assert_eq!(fs::read(&config)?, b"prefs");
        for file in [old, backup, new, config] {
            fs::remove_file(file)?;
        }
        fs::remove_dir(dir)?;
        Ok(())
    }
}
