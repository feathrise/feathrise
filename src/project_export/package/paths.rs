//! 导出路径校验；在创建目录前拒绝资产重叠、父路径覆盖与链接跳转。

use crate::project::Project;
use std::{fs, path::{Component, Path, PathBuf}};

pub(super) fn ordinary(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 { return false; }
    }
    !metadata.file_type().is_symlink()
}

/// 版本目录和启动程序共用工程名；只转换 Windows 无法表示的部分，保留中文和名称中的空格。
pub(super) fn project_name(name: &str) -> String {
    let name: String = name.chars().map(|character| {
        if character.is_control() || "<>:\"/\\|?*".contains(character) { '_' } else { character }
    }).collect();
    let mut name = name.trim_end_matches(['.', ' ']).to_owned();
    if name.is_empty() { name.push('_'); }
    if device_name(&name) { name.insert(0, '_'); }
    name
}

fn device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|value| matches!(value, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"))
}

pub(super) fn relative(path: &Path) -> Result<(), String> {
    if path.as_os_str().is_empty() || path.components().count() > 64 {
        return Err("导出相对路径不能为空或超过64层".into());
    }
    for component in path.components() {
        let Component::Normal(name) = component else { return Err("导出路径不能是绝对路径、当前目录或父跳转".into()); };
        let name = name.to_str().ok_or("导出路径必须使用UTF-8名称")?;
        // Windows 的单个文件名预算按 UTF-16 单元计算，不能把合法中文名按 UTF-8 字节误判超长。
        if name.encode_utf16().count() > 255 || name.contains([':', '<', '>', '"', '|', '?', '*'])
            || name.ends_with(['.', ' ']) || name.chars().any(char::is_control) || device_name(name) {
            return Err("导出路径包含不安全的Windows名称".into());
        }
    }
    Ok(())
}

pub(super) fn checked(path: &Path, directory: bool) -> Result<PathBuf, String> {
    if !path.is_absolute() { return Err("导出文件校验需要绝对路径".into()); }
    let mut current = PathBuf::new();
    for component in path.components() {
        if matches!(component, Component::ParentDir | Component::CurDir) { return Err("导出路径不能含父跳转或当前目录".into()); }
        current.push(component);
        if matches!(component, Component::Prefix(_)) { continue; }
        let metadata = fs::symlink_metadata(&current).map_err(|error| format!("导出路径不可访问：{}：{error}", current.display()))?;
        if !ordinary(&metadata) { return Err(format!("导出不接受符号链接或junction：{}", current.display())); }
    }
    let metadata = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if metadata.is_dir() != directory || (!directory && !metadata.is_file()) { return Err("导出来源类型已变化".into()); }
    path.canonicalize().map_err(|error| error.to_string())
}

pub(super) fn contains(root: &Path, path: &Path) -> bool {
    let mut root = root.components();
    let mut candidate = path.components();
    loop {
        match (root.next(), candidate.next()) {
            (None, _) => return true,
            (Some(left), Some(right)) => {
                #[cfg(windows)]
                let equal = windows_component_equal(left.as_os_str(), right.as_os_str());
                #[cfg(not(windows))]
                let equal = left == right;
                if !equal { return false; }
            }
            _ => return false,
        }
    }
}

#[cfg(windows)]
fn windows_component_equal(left: &std::ffi::OsStr, right: &std::ffi::OsStr) -> bool {
    use std::os::windows::ffi::OsStrExt;
    const CSTR_EQUAL: i32 = 2;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CompareStringOrdinal(left: *const u16, left_len: i32, right: *const u16, right_len: i32, ignore_case: i32) -> i32;
    }
    if left == right { return true; }
    let left: Vec<_> = left.encode_wide().collect();
    let right: Vec<_> = right.encode_wide().collect();
    let (Ok(left_len), Ok(right_len)) = (i32::try_from(left.len()), i32::try_from(right.len())) else { return false; };
    // Windows序数大小写规则覆盖Ä/ä等同一目录名；仅比较ASCII会把空资产根误当作可发布目标。
    // 缓冲区在调用期间保持有效，并显式传入UTF-16长度；仅CSTR_EQUAL表示相同，不能接受排序结果。
    unsafe { CompareStringOrdinal(left.as_ptr(), left_len, right.as_ptr(), right_len, 1) == CSTR_EQUAL }
}

fn overlaps(left: &Path, right: &Path) -> bool { contains(left, right) || contains(right, left) }

/// 父位置和最终目标共用路径解析；只容许末级缺席，已有各级仍拒绝链接和非目录。
pub(super) fn directory(project: &Project, selected: &Path) -> Result<PathBuf, String> {
    let selected = if selected.is_absolute() { selected.to_owned() } else { project.root.join(selected) };
    if selected.parent().is_none() { return checked(&selected, true); }
    let name = selected.file_name().ok_or("请选择工程导出的子目录")?;
    relative(Path::new(name))?;
    let parent = checked(selected.parent().ok_or("导出目录缺少父目录")?, true)?;
    let destination = parent.join(name);
    match fs::symlink_metadata(&destination) {
        Ok(_) => { checked(&destination, true)?; }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
        Err(error) => return Err(format!("导出目录不可访问：{error}")),
    }
    Ok(destination)
}

pub(super) fn destination(project: &Project, selected: &Path, target: &Path) -> Result<PathBuf, String> {
    let destination = directory(project, selected)?;
    destination_scope(project, &destination, target)?;
    Ok(destination)
}

/// 重叠限制约束实际发布的构建目录；其父位置可以是工程根、上级目录或盘符根。
pub(super) fn destination_scope(project: &Project, destination: &Path, target: &Path) -> Result<(), String> {
    if destination.components().any(|part| part.as_os_str().to_string_lossy()
        .to_ascii_lowercase().starts_with(super::player_data::DIRECTORY_PREFIX)) {
        return Err("导出目标不能占用玩家数据目录".into());
    }
    if contains(&destination, &project.root) { return Err("导出目录不能覆盖工程根或其父目录".into()); }
    let data_root = project.context.author_data_root();
    if project.context.asset_roots.iter().any(|asset| overlaps(&destination, asset))
        || overlaps(&destination, data_root) || overlaps(&destination, target) {
        return Err("导出目录不能与资产根、作者数据或构建缓存相互包含".into());
    }
    // 源码/清单目录不能成为导出目标，即使调用时恰好为空也不改变其工程职责。
    for reserved in ["src", "crates", "tests", "examples", "benches", ".git", ".cargo", ".feathrise", "target", "plugins", "editor_plugins"] {
        if overlaps(&destination, &project.root.join(reserved)) { return Err("导出目录不能占用工程源码、插件或构建目录".into()); }
    }
    Ok(())
}
