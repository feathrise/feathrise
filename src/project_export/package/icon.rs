//! 在 Windows 导出暂存副本中写入已保存的工程图标，并更新最终交付摘要。

use super::{
    files::{self, Plan, SourceFile},
    manifest::FileRecord,
    paths,
};
use crate::{
    build_artifacts,
    build_process::BuildControl,
    project::{Project, metadata},
};
use feathrise_editor_scene::project_icon;
use feathrise_scene_content::authoring_io::bytes_hash;
use std::{
    collections::HashSet, fs::File, io, os::windows::ffi::OsStrExt, path::Path, ptr, slice,
    sync::mpsc::SyncSender,
};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_RESOURCE_DATA_NOT_FOUND, ERROR_RESOURCE_TYPE_NOT_FOUND, FreeLibrary,
            GetLastError, HANDLE, HMODULE,
        },
        System::LibraryLoader::{
            BeginUpdateResourceW, EndUpdateResourceW, EnumResourceLanguagesExW,
            EnumResourceNamesExW, LOAD_LIBRARY_AS_DATAFILE_EXCLUSIVE, LoadLibraryExW,
            RESOURCE_ENUM_LN, UpdateResourceW,
        },
        UI::WindowsAndMessaging::{RT_GROUP_ICON, RT_ICON},
    },
    core::{BOOL, PCWSTR},
};

pub(super) fn source(
    project: &Project,
    descriptor_name: &str,
    plan: &Plan,
    control: &BuildControl,
) -> Result<Option<SourceFile>, String> {
    let descriptor = &plan.files[Path::new(descriptor_name)];
    let raw = files::read_bounded(
        &descriptor.source,
        feathrise_project::DESCRIPTOR_MAX_BYTES as u64,
        control,
    )?;
    if bytes_hash(&raw) != descriptor.record.sha256 {
        return Err("收集工程图标期间工程清单已变化，请重新导出".into());
    }
    let metadata: metadata::Metadata = feathrise_project::parse_descriptor(descriptor_name, &raw)?;
    let Some(relative) = metadata.icon else {
        return Ok(None);
    };
    let source = metadata::saved_icon_path(project, &relative)
        .map_err(|error| format!("无法读取已保存的工程图标 {}：{error}", relative.display()))?;
    // 常规导入图标已在资产快照中。旧工程也可使用清单中合法的工程内相对路径。
    if let Some(file) = plan
        .files
        .get(&relative)
        .filter(|file| file.source == source)
    {
        return Ok(Some(file.clone()));
    }
    let (sha256, bytes) = build_artifacts::hash_file(&source, control)?;
    Ok(Some(SourceFile {
        source,
        record: FileRecord {
            path: relative,
            bytes,
            sha256,
        },
    }))
}

pub(super) fn apply(
    mut plan: Plan,
    directory: &Path,
    control: &BuildControl,
    progress: &SyncSender<String>,
) -> Result<Plan, String> {
    let Some(icon) = &plan.saved_icon else {
        return Ok(plan);
    };
    control.check()?;
    let _ = progress.try_send("正在写入工程图标…".into());
    let source = paths::checked(&icon.source, false)?;
    let decoded = project_icon::decode(&source).map_err(|error| {
        format!(
            "无法读取已保存的工程图标 {}：{error}",
            icon.record.path.display()
        )
    })?;
    if source != icon.source || bytes_hash(&decoded.bytes) != icon.record.sha256 {
        return Err("已保存的工程图标在导出期间变化，请重新导出".into());
    }
    let images = decoded.windows_icon_pngs()?;
    let executable = paths::checked(&directory.join(&plan.executable), false)?;
    write_resources(&executable, &images, control)?;
    File::options()
        .write(true)
        .open(&executable)
        .and_then(|file| file.sync_all())
        .map_err(|error| format!("无法同步已写入工程图标的程序：{error}"))?;

    // 源运行清单仍校验原始构建制品，发布清单只登记已写入图标的暂存副本。
    let (sha256, bytes) = build_artifacts::hash_file(&executable, control)?;
    let entry = plan
        .files
        .get_mut(&plan.executable)
        .ok_or("导出包缺少写入图标的运行入口")?;
    plan.bytes = (plan.bytes - entry.record.bytes)
        .checked_add(bytes)
        .filter(|bytes| *bytes <= files::BYTE_LIMIT)
        .ok_or("写入工程图标后导出总大小超过 64 GiB")?;
    entry.record.bytes = bytes;
    entry.record.sha256 = sha256;
    Ok(plan)
}

fn write_resources(
    path: &Path,
    images: &[(u16, Vec<u8>)],
    control: &BuildControl,
) -> Result<(), String> {
    control.check()?;
    let path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let module = ResourceModule::open(&path)?;
    // 按资源表顺序复用外壳提取的首个图标组及其语言，保留程序的其余图标组和资源。
    let (group, languages) = match module.names(RT_GROUP_ICON)?.into_iter().next() {
        Some(group) => {
            let languages = module.languages(&group)?;
            (group, languages)
        }
        None => (ResourceName::Id(1), vec![0]),
    };
    let used_ids: HashSet<_> = module
        .names(RT_ICON)?
        .into_iter()
        .filter_map(|name| match name {
            ResourceName::Id(id) => Some(id),
            ResourceName::Text(_) => None,
        })
        .collect();
    drop(module);
    let ids: Vec<_> = (1..=u16::MAX)
        .filter(|id| !used_ids.contains(id))
        .take(images.len())
        .collect();
    if ids.len() != images.len() {
        return Err("程序没有足够的空闲图标资源编号".into());
    }

    // GRPICONDIR 使用独立图像资源 ID，宽高字节 0 表示 256 像素。
    let mut directory = vec![0, 0, 1, 0];
    directory.extend_from_slice(&(images.len() as u16).to_le_bytes());
    for (&id, (size, png)) in ids.iter().zip(images) {
        directory.extend_from_slice(&[*size as u8, *size as u8, 0, 0, 1, 0, 32, 0]);
        directory.extend_from_slice(&(png.len() as u32).to_le_bytes());
        directory.extend_from_slice(&id.to_le_bytes());
    }

    let update = ResourceUpdate::begin(&path)?;
    for language in languages {
        control.check()?;
        for (&id, (_, png)) in ids.iter().zip(images) {
            update.write(RT_ICON, integer_name(id), language, png)?;
        }
        update.write(RT_GROUP_ICON, group.as_ptr(), language, &directory)?;
    }
    control.check()?;
    update.commit()
}

fn integer_name(id: u16) -> PCWSTR {
    usize::from(id) as PCWSTR
}

enum ResourceName {
    Id(u16),
    Text(Vec<u16>),
}

impl ResourceName {
    fn as_ptr(&self) -> PCWSTR {
        match self {
            Self::Id(id) => integer_name(*id),
            Self::Text(name) => name.as_ptr(),
        }
    }
}

struct ResourceModule(HMODULE);

impl ResourceModule {
    fn open(path: &[u16]) -> Result<Self, String> {
        // 仅映射资源数据，读取时不装载目标程序的代码和依赖。
        let handle = unsafe {
            LoadLibraryExW(
                path.as_ptr(),
                ptr::null_mut(),
                LOAD_LIBRARY_AS_DATAFILE_EXCLUSIVE,
            )
        };
        if handle.is_null() {
            return Err(format!("无法读取程序资源：{}", io::Error::last_os_error()));
        }
        Ok(Self(handle))
    }

    fn names(&self, kind: PCWSTR) -> Result<Vec<ResourceName>, String> {
        unsafe extern "system" fn collect(
            _: HMODULE,
            _: PCWSTR,
            name: PCWSTR,
            data: isize,
        ) -> BOOL {
            // Win32 只在同步回调期间持有名称指针。低 16 位整数名称不解引用。
            let value = if name as usize <= usize::from(u16::MAX) {
                ResourceName::Id(name as u16)
            } else {
                let mut length = 0;
                while unsafe { *name.add(length) } != 0 {
                    length += 1;
                }
                ResourceName::Text(unsafe { slice::from_raw_parts(name, length + 1) }.to_vec())
            };
            unsafe { &mut *(data as *mut Vec<ResourceName>) }.push(value);
            1
        }
        let mut names = Vec::new();
        let result = unsafe {
            EnumResourceNamesExW(
                self.0,
                kind,
                Some(collect),
                ptr::from_mut(&mut names) as isize,
                RESOURCE_ENUM_LN,
                0,
            )
        };
        if result == 0 {
            let error = unsafe { GetLastError() };
            if !matches!(
                error,
                ERROR_RESOURCE_TYPE_NOT_FOUND | ERROR_RESOURCE_DATA_NOT_FOUND
            ) {
                return Err(format!(
                    "无法枚举程序图标资源：{}",
                    io::Error::from_raw_os_error(error as i32)
                ));
            }
        }
        Ok(names)
    }

    fn languages(&self, group: &ResourceName) -> Result<Vec<u16>, String> {
        unsafe extern "system" fn collect(
            _: HMODULE,
            _: PCWSTR,
            _: PCWSTR,
            language: u16,
            data: isize,
        ) -> BOOL {
            unsafe { &mut *(data as *mut Vec<u16>) }.push(language);
            1
        }
        let mut languages = Vec::new();
        let result = unsafe {
            EnumResourceLanguagesExW(
                self.0,
                RT_GROUP_ICON,
                group.as_ptr(),
                Some(collect),
                ptr::from_mut(&mut languages) as isize,
                RESOURCE_ENUM_LN,
                0,
            )
        };
        if result == 0 {
            return Err(format!(
                "无法枚举程序图标语言：{}",
                io::Error::last_os_error()
            ));
        }
        Ok(languages)
    }
}

impl Drop for ResourceModule {
    fn drop(&mut self) {
        unsafe {
            FreeLibrary(self.0);
        }
    }
}

struct ResourceUpdate(HANDLE);

impl ResourceUpdate {
    fn begin(path: &[u16]) -> Result<Self, String> {
        let handle = unsafe { BeginUpdateResourceW(path.as_ptr(), 0) };
        if handle.is_null() {
            return Err(format!(
                "无法打开程序以写入工程图标：{}",
                io::Error::last_os_error()
            ));
        }
        Ok(Self(handle))
    }

    fn write(&self, kind: PCWSTR, name: PCWSTR, language: u16, bytes: &[u8]) -> Result<(), String> {
        if unsafe {
            UpdateResourceW(
                self.0,
                kind,
                name,
                language,
                bytes.as_ptr().cast(),
                bytes.len() as u32,
            )
        } == 0
        {
            return Err(format!(
                "写入工程图标资源失败：{}",
                io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    fn commit(mut self) -> Result<(), String> {
        let handle = std::mem::replace(&mut self.0, ptr::null_mut());
        if unsafe { EndUpdateResourceW(handle, 0) } == 0 {
            return Err(format!(
                "提交工程图标资源失败：{}",
                io::Error::last_os_error()
            ));
        }
        Ok(())
    }
}

impl Drop for ResourceUpdate {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // 更新失败或取消时丢弃 Win32 尚未提交的修改，外层事务回收暂存目录。
            unsafe {
                EndUpdateResourceW(self.0, 1);
            }
        }
    }
}
