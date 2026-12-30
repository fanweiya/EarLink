use anyhow::{ensure, Context, Result};
use std::{
    ffi::OsString,
    io,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    ptr::{null, null_mut},
    sync::OnceLock,
};
use windows_sys::Win32::{
    Foundation::{GetLastError, LocalFree, SetLastError, ERROR_ALREADY_EXISTS, WAIT_OBJECT_0},
    Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    },
    System::Threading::{
        CreateEventW, OpenEventW, SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE,
    },
};
use winreg::{enums::*, RegKey};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APP: &str = "EarLink";
static SHOW: OnceLock<OwnedHandle> = OnceLock::new();

pub fn machine_name() -> String {
    RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(r"SYSTEM\CurrentControlSet\Control\ComputerName\ActiveComputerName")
        .and_then(|key| key.get_value("ComputerName"))
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| "Windows PC".to_owned())
}

fn startup_command() -> Result<OsString> {
    let mut cmd = OsString::from("\"");
    cmd.push(std::env::current_exe()?);
    cmd.push("\" --tray");
    ensure!(
        cmd.encode_wide().count() <= 260,
        "请将程序移至更短的路径后再开启自启动"
    );
    Ok(cmd)
}

pub fn autostart() -> bool {
    let Ok(cmd) = startup_command() else {
        return false;
    };
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(RUN)
        .and_then(|key| key.get_value::<OsString, _>(APP))
        .is_ok_and(|value| value == cmd)
}

pub fn set_autostart(enable: bool) -> Result<()> {
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey_with_flags(RUN, KEY_SET_VALUE)
        .context("无法打开当前用户的启动项")?;
    if enable {
        key.set_value(APP, &startup_command()?)
            .context("无法启用开机启动")?;
    } else if let Err(e) = key.delete_value(APP) {
        if e.kind() != io::ErrorKind::NotFound {
            return Err(e).context("无法关闭开机启动");
        }
    }
    Ok(())
}

fn event_name() -> Vec<u16> {
    "Local\\EarLink.Show.v1\0".encode_utf16().collect()
}

pub fn running() -> bool {
    let name = event_name();
    unsafe {
        let raw = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
        if raw.is_null() {
            return false;
        }
        drop(OwnedHandle::from_raw_handle(raw));
        true
    }
}

pub fn single_instance() -> Result<bool> {
    let name = event_name();
    // An auto-reset event also acts as the session-local instance marker.
    unsafe {
        SetLastError(0);
        let raw = CreateEventW(null(), 0, 0, name.as_ptr());
        if raw.is_null() {
            return Err(io::Error::last_os_error()).context("无法创建单实例事件");
        }
        let existing = GetLastError() == ERROR_ALREADY_EXISTS;
        let handle = OwnedHandle::from_raw_handle(raw);
        if existing {
            if SetEvent(handle.as_raw_handle()) == 0 {
                return Err(io::Error::last_os_error()).context("无法唤起已运行的窗口");
            }
            return Ok(false);
        }
        Ok(SHOW.set(handle).is_ok())
    }
}

pub fn take_show_request() -> bool {
    SHOW.get().is_some_and(|handle| unsafe {
        WaitForSingleObject(handle.as_raw_handle(), 0) == WAIT_OBJECT_0
    })
}

pub fn protect(key: &str) -> Result<String> {
    Ok(hex::encode(
        dpapi(key.as_bytes(), true).context("无法保护配对密钥")?,
    ))
}

pub fn unprotect(blob: &str) -> Result<String> {
    let bytes = hex::decode(blob).context("配对密钥格式不正确")?;
    let key = dpapi(&bytes, false).context("无法使用当前 Windows 账户读取配对密钥")?;
    String::from_utf8(key).context("配对密钥内容无效")
}

fn dpapi(data: &[u8], encrypt: bool) -> Result<Vec<u8>> {
    ensure!(!data.is_empty(), "配对密钥为空");
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len().try_into()?,
        pbData: data.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    // DPAPI reads the borrowed input and allocates the output via LocalAlloc.
    unsafe {
        let flags = CRYPTPROTECT_UI_FORBIDDEN;
        let ok = if encrypt {
            CryptProtectData(&input, null(), null(), null(), null(), flags, &mut output)
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                flags,
                &mut output,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error().into());
        }
        ensure!(!output.pbData.is_null(), "Windows 未返回密钥数据");
        let bytes = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let result = bytes.to_vec();
        if !encrypt {
            for byte in bytes {
                std::ptr::write_volatile(byte, 0);
            }
        }
        LocalFree(output.pbData.cast());
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_round_trip() -> Result<()> {
        let key = "ab".repeat(32);
        let protected = protect(&key)?;
        assert_ne!(protected, key);
        assert_eq!(unprotect(&protected)?, key);
        assert!(unprotect("invalid").is_err());
        assert!(unprotect("00").is_err());
        Ok(())
    }

    #[test]
    fn startup_quotes_the_executable() -> Result<()> {
        let expected = format!("\"{}\" --tray", std::env::current_exe()?.display());
        assert_eq!(startup_command()?, OsString::from(expected));
        Ok(())
    }
}
