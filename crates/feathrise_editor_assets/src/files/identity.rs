//! 文件整理和覆盖发布共用卷号及文件 ID。调用方决定句柄共享模式与持有时间。

use std::{fs::{File, Metadata}, io, path::Path, time::SystemTime};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileKey {
    pub volume: u64,
    pub id: [u8; 16],
}

#[cfg(unix)]
pub fn metadata_file_key(metadata: &Metadata) -> Option<FileKey> {
    use std::os::unix::fs::MetadataExt;
    let mut id = [0; 16];
    id[..8].copy_from_slice(&metadata.ino().to_le_bytes());
    Some(FileKey { volume: metadata.dev(), id })
}

#[cfg(not(unix))]
pub fn metadata_file_key(_metadata: &Metadata) -> Option<FileKey> {
    // Windows 的卷序列号与文件 ID 由调用方通过打开的真实句柄取得。
    None
}

#[cfg(windows)]
pub fn file_key(file: &File, path: &Path) -> Result<FileKey, String> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::{
        Foundation::{ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED},
        Storage::FileSystem::{FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx},
    };
    let mut info = FILE_ID_INFO::default();
    // FileIdInfo 的卷序列号加 128 位 ID 属于此句柄，能识别原路径被同长度、同时间的文件替换。
    if unsafe { GetFileInformationByHandleEx(file.as_raw_handle(), FileIdInfo,
        (&raw mut info).cast(), std::mem::size_of::<FILE_ID_INFO>() as u32) } == 0
    {
        let error = io::Error::last_os_error();
        let reason = if matches!(error.raw_os_error().map(|code| code as u32),
            Some(ERROR_INVALID_FUNCTION | ERROR_INVALID_PARAMETER | ERROR_NOT_SUPPORTED))
        {
            "此卷或 Windows 版本不支持 FileIdInfo"
        } else { "无法从句柄取得文件 ID" };
        return Err(format!("{reason} {}：{error}", path.display()));
    }
    let id = info.FileId.Identifier;
    if id == [0; 16] { return Err(format!("文件系统未返回有效文件 ID：{}", path.display())); }
    Ok(FileKey { volume: info.VolumeSerialNumber, id })
}

#[derive(PartialEq, Eq)]
pub(super) struct FileVersion {
    key: FileKey,
    bytes: u64,
    modified: SystemTime,
}

/// 仅持有句柄至取完文件身份。Windows 的 MoveFileExW 可能因为尚有读取句柄而拒绝其他进程原子换入。
pub(super) fn version(path: &Path) -> Result<Option<FileVersion>, String> {
    let error = |e: io::Error| format!("无法核对目标文件 {}：{e}", path.display());
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(error(e)),
    };
    let metadata = file.metadata().map_err(error)?;
    #[cfg(windows)]
    let key = file_key(&file, path)?;
    #[cfg(not(windows))]
    let key = metadata_file_key(&metadata).ok_or("此平台无法核对目标文件 ID")?;
    Ok(Some(FileVersion { key, bytes: metadata.len(), modified: metadata.modified().map_err(error)? }))
}
