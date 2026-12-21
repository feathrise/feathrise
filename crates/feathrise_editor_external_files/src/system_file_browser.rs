//! 从后台打开系统文件浏览器。已有目录入口与导出回执共用平台启动方式。

use super::launcher::{platform_path, quiet};
use std::{io, path::Path, process::Command};

/// 在后台请求系统文件浏览器打开目录。
pub fn open_directory(path: &Path) -> io::Result<()> {
    let mut command = browser_command();
    command.arg(platform_path(path));
    launch(command)
}

/// 使用发布回执中的绝对路径，请求系统文件浏览器选中文件。
pub fn reveal_file(path: &Path) -> Result<(), String> {
    let metadata = path.metadata().map_err(|error| format!("无法定位文件：{error}"))?;
    if !metadata.is_file() {
        return Err("无法定位文件：该路径已不是文件".into());
    }
    reveal(&platform_path(path))
}

fn browser_command() -> Command {
    #[cfg(windows)]
    return Command::new(
        std::env::var_os("WINDIR")
            .map_or_else(|| "C:/Windows".into(), std::path::PathBuf::from)
            .join("explorer.exe"),
    );
    #[cfg(target_os = "macos")]
    return Command::new("open");
    #[cfg(not(any(windows, target_os = "macos")))]
    return Command::new("xdg-open");
}

fn launch(mut command: Command) -> io::Result<()> {
    quiet(&mut command);
    command.spawn().map(|_| ())
}

#[cfg(windows)]
fn reveal(path: &Path) -> Result<(), String> {
    use std::{os::windows::ffi::OsStrExt, ptr::{null, null_mut}};
    use windows_sys::Win32::{
        Foundation::RPC_E_CHANGED_MODE,
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize},
        UI::Shell::{SHOpenFolderAndSelectItems, SHParseDisplayName},
    };

    let path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: 保留参数为空。只有本次成功取得的 COM 初始化才在同一线程释放。
    let init = unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) };
    if init < 0 && init != RPC_E_CHANGED_MODE {
        return Err(format!("无法初始化系统文件浏览器（0x{:08X}）", init as u32));
    }
    // SAFETY: 路径是以零结尾的 UTF-16。解析出的绝对 Shell 项在使用后由 COM 释放。
    let result = unsafe {
        let mut item = null_mut();
        let parsed = SHParseDisplayName(path.as_ptr(), null_mut(), &mut item, 0, null_mut());
        let selected = if parsed >= 0 {
            // 数量为零时 Windows 打开该项的父目录并选中该项，文件名中的逗号不参与参数解析。
            SHOpenFolderAndSelectItems(item, 0, null(), 0)
        } else {
            parsed
        };
        CoTaskMemFree(item.cast());
        if init >= 0 {
            CoUninitialize();
        }
        selected
    };
    (result >= 0).then_some(()).ok_or_else(|| format!("系统文件浏览器未能选中文件（0x{:08X}）", result as u32))
}

#[cfg(target_os = "macos")]
fn reveal(path: &Path) -> Result<(), String> {
    let mut command = browser_command();
    command.arg("-R").arg(path);
    quiet(&mut command);
    let status = command.status().map_err(|error| format!("无法打开 Finder：{error}"))?;
    status.success().then_some(()).ok_or_else(|| format!("Finder 未能选中文件：{status}"))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn reveal(path: &Path) -> Result<(), String> {
    use std::fmt::Write as _;

    // FileManager1 按 URI 选择文件。按原始字节转义空格、中文和参数分隔符。
    let mut uri = String::from("array:string:file://");
    for &byte in path.as_os_str().as_encoded_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            let _ = write!(uri, "%{byte:02X}");
        }
    }
    let mut command = Command::new("dbus-send");
    command.args([
        "--session", "--print-reply", "--dest=org.freedesktop.FileManager1",
        "/org/freedesktop/FileManager1", "org.freedesktop.FileManager1.ShowItems",
    ]).arg(uri).arg("string:");
    quiet(&mut command);
    if command.status().is_ok_and(|status| status.success()) {
        return Ok(());
    }
    let folder = path.parent().ok_or("文件没有所在文件夹")?;
    open_directory(folder).map_err(|error| format!("无法打开所在文件夹：{error}"))?;
    Err("已打开所在文件夹，当前文件浏览器未能自动选中文件".into())
}
