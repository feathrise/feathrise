//! 后台受检扫描，保留类型筛选所需的目录、文件、精确定位及片段顺序。

use std::{fs::Metadata, path::{Path, PathBuf}, sync::atomic::{AtomicBool, Ordering}};
use feathrise_editor_project_browser_model::{
    AssetTypeFilter, DirectoryFilters, DirectoryQuery, DirectorySnapshot, EditorAssetEntry,
    FileEntryMetadata, FolderScope, file_operations::FileEntryStamp, hidden_author_directory, hidden_path, hidden_project_path,
    is_windows_drive_root, matches_file_name,
};
use feathrise_scene_content::SceneAssetKind;
use super::{filter::{GlbMetadata, ResourceTypes}, watch::{DirectoryCache, DirectoryWorker, ScanLocation}};

/// 根据扩展名判断场景编辑器可消费用途。
fn classify(path: &Path) -> SceneAssetKind {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "glb" | "gltf" => SceneAssetKind::Scene,
        "png" | "jpg" | "jpeg" | "ktx2" => SceneAssetKind::Texture,
        _ if path
            .to_str()
            .is_some_and(|path| super::document_format(path).is_some()) =>
        {
            SceneAssetKind::Data // 文本仍属于数据资产，不增加会落盘的SceneAssetKind枚举值。
        }
        "r16" | "bin" => SceneAssetKind::Data,
        _ => SceneAssetKind::Unsupported,
    }
}

/// 把系统路径转换成AssetServer使用的正斜杠相对路径。
fn asset_relative_path(root: &Path, path: &Path) -> Result<String, String> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| format!("资产路径越过assets根：{}", path.display()))?;
    Ok(relative
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/"))
}

/// 现有目录任务完成全部筛选及排序，列表和缩略图采用同一个快照。
pub(super) fn scan_directory(
    source: PathBuf, current_folder: String, query: DirectoryQuery<'_>, worker: &DirectoryWorker,
) -> Result<DirectorySnapshot, String> {
    check_cancelled(query.cancelled)?;
    let scope = query.scope;
    let root_label = scope.root_label();
    let entry_label = scope.entry_label();
    let root = source
        .canonicalize()
        .map_err(|error| format!("无法定位{root_label}根{}：{error}", source.display()))?;
    let requested = if current_folder.is_empty() {
        root.clone()
    } else {
        root.join(&current_folder)
    };
    let folder = requested
        .canonicalize()
        .map_err(|error| format!("无法打开{entry_label}目录{}：{error}", requested.display()))?;
    if !folder.starts_with(&root) {
        return Err(format!("{entry_label}目录越过{root_label}根：{}", folder.display()));
    }
    if matches!(scope, FolderScope::ProjectFiles) && hidden_project_path(&root, &folder) {
        return Err("工程文件目录指向隐藏的构建/Git/回收目录".into());
    }
    let asset_root = match scope {
        FolderScope::Assets => Some(root.clone()),
        FolderScope::ProjectFiles => query.asset_root.and_then(|path| path.canonicalize().ok())
            .filter(|asset_root| asset_root.starts_with(&root)),
        FolderScope::ProjectDiscovery { .. } => None,
    };
    let refresh_alias = if query.refresh && matches!(scope, FolderScope::ProjectDiscovery { .. }) {
        // 原目录若变成联接，仍要清除它作为真实子目录时留在父层的旧判断。
        let original = if current_folder.is_empty() { source } else { source.join(&current_folder) };
        original.parent().zip(original.file_name()).and_then(|(parent, name)| {
            Some(parent.canonicalize().ok()?.join(name))
        }).filter(|alias| alias != &folder)
    } else {
        None
    };
    worker.run(|cache| {
        let watch = if matches!(scope, FolderScope::ProjectDiscovery { .. }) {
            None // 工程选择可从磁盘根发起，只按请求读取，不订阅整棵目录树。
        } else if query.filters.kind != AssetTypeFilter::All {
            Some(notify::RecursiveMode::Recursive)
        } else {
            query.watch_folder.then_some(notify::RecursiveMode::NonRecursive)
        };
        worker.prepare(cache, ScanLocation {
            context: query.context, root: root.clone(), folder: folder.clone(), scope, asset_root: asset_root.clone(),
        }, watch, query.refresh, refresh_alias.as_deref());
        let source = CheckedFolder { root: &root, asset_root: asset_root.as_deref(), scope, cancelled: query.cancelled };
        source.snapshot(&folder, query.filters, query.reveal_file, cache)
    })
}

struct CheckedFolder<'a> {
    root: &'a Path,
    asset_root: Option<&'a Path>,
    scope: FolderScope,
    cancelled: Option<&'a AtomicBool>,
}

struct ScanEntry {
    path: PathBuf,
    display_name: String,
    metadata: Metadata,
    is_link: bool,
}

impl CheckedFolder<'_> {
    fn manifest_names(&self) -> &'static [&'static str] {
        match self.scope {
            FolderScope::ProjectDiscovery { manifest_names } => manifest_names,
            _ => &[],
        }
    }

    fn read(&self, folder: &Path, visible_layer: bool) -> Result<Vec<ScanEntry>, String> {
        check_cancelled(self.cancelled)?;
        let scope = self.scope;
        let root = self.root;
        let root_label = scope.root_label();
        let entry_label = scope.entry_label();
        let discovery = matches!(scope, FolderScope::ProjectDiscovery { .. });
        let manifest_names = self.manifest_names();
        let system_directories = if discovery {
            discovery_system_directories(folder, std::env::consts::OS)
        } else {
            &[]
        };
        let directory = match std::fs::read_dir(folder) {
            Ok(directory) => directory,
            Err(_) if discovery && !visible_layer => return Ok(Vec::new()),
            Err(error) => return Err(format!("读取{entry_label}目录{}失败：{error}", folder.display())),
        };
        let mut entries = Vec::new();
        for entry in directory {
            check_cancelled(self.cancelled)?;
            // 完整目录不设置产品数量上限；IO、排序与真实内存申请仍全部留在唯一后台槽。
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) if discovery => continue,
                Err(error) => return Err(format!("读取目录项失败：{error}")),
            };
            let kind = if discovery { entry.file_type().ok() } else { None };
            if !visible_layer && kind.is_some_and(|kind| !kind.is_dir()) {
                continue; // 深层清单另作定点探测，枚举时只收集真实目录。
            }
            let display_name = entry.file_name().to_string_lossy().into_owned();
            let matching_file = visible_layer && (manifest_names.is_empty() || matches_file_name(&display_name, manifest_names));
            // 依赖、缓存和系统目录先剪枝；不匹配的普通文件无需再读取元数据。
            if kind.is_some_and(|kind| {
                kind.is_file() && !matching_file
                    || !kind.is_file() && ignored_discovery_directory(&display_name, system_directories)
            }) {
                continue;
            }
            let path = entry.path();
            if matches!(scope, FolderScope::ProjectFiles) && hidden_project_path(&root, &path) {
                continue; // 不枚举构建产物或Git内部目录，含同名链接与worktree的.git文件。
            }
            let metadata = if visible_layer && (discovery || cfg!(windows)) {
                // 枚举缓存中的修改时间可能滞后。可操作行使用与文件任务预检一致的路径元数据。
                std::fs::symlink_metadata(&path)
            } else {
                entry.metadata()
            };
            let mut metadata = match metadata {
                Ok(metadata) => metadata,
                Err(_) if discovery => continue,
                Err(error) => return Err(format!("读取{}元数据失败：{error}", path.display())),
            };
            // 递归筛选不跟随重解析点，避免循环、重复目录和目录范围意外扩张。
            let is_link = is_link(&metadata);
            if is_link {
                if !visible_layer { continue; }
                if discovery {
                    // 显式选择可以进入有效链接，当前行仍交回链接原路径给宿主校验。
                    let Ok(target) = std::fs::metadata(&path) else { continue; };
                    metadata = target;
                }
            }
            // 工程选择只交回路径，宿主打开时另行校验；只读浏览磁盘时避免逐项打开受保护目录。
            if !discovery {
                let resolved = path.canonicalize().map_err(|error| format!("解析{}失败：{error}", path.display()))?;
                if !resolved.starts_with(root) {
                    return Err(format!("{entry_label}目录项越过{root_label}根：{}", path.display()));
                }
                if (scope == FolderScope::ProjectFiles || !visible_layer) && hidden_path(root, &resolved, scope) {
                    continue; // 目录别名同样受原浏览范围的隐藏项规则约束。
                }
            }
            let is_directory = metadata.is_dir();
            if !is_directory && (!metadata.is_file() || discovery && !matching_file) {
                continue;
            }
            if matches!(scope, FolderScope::Assets)
                && is_directory
                && hidden_author_directory(&display_name)
            {
                continue; // 资产浏览器不暴露已从catalog移除的场景私有文件。
            }
            entries.try_reserve(1).map_err(|error| {
                format!(
                    "{entry_label}目录{}无法分配完整条目列表：{error}",
                    folder.display()
                )
            })?;
            entries.push(ScanEntry {
                path,
                display_name,
                metadata,
                is_link,
            });
        }
        Ok(entries)
    }

    fn snapshot(
        &self,
        folder: &Path,
        filters: &DirectoryFilters,
        reveal_file: Option<&str>,
        cache: &mut DirectoryCache,
    ) -> Result<DirectorySnapshot, String> {
        let mut snapshot = DirectorySnapshot::default();
        let filename = filters.filename.to_lowercase();
        let filter = filters.kind;
        let with_glb = filter.needs_glb_metadata();
        let reveal_path = reveal_file.map(|path| self.root.join(path));
        let manifest_names = self.manifest_names();
        let mut has_manifest = directory_has_manifest(folder, manifest_names);
        for entry in self.read(folder, true)? {
            check_cancelled(self.cancelled)?;
            let is_directory = entry.metadata.is_dir();
            let mut animation = None;
            if is_directory {
                if !manifest_names.is_empty() {
                    let matches = if entry.is_link {
                        // 保留直属联接工程，但递归发现不进入链接，以免走回祖先或跨到其他卷。
                        directory_has_manifest(&entry.path, manifest_names)
                    } else {
                        self.subtree_types(entry.path.clone(), false, cache)?.has_matching_manifest()
                    };
                    if !matches { continue; }
                    // 本层可以显示联接，父目录的递归判断只汇总真实后代。
                    has_manifest |= !entry.is_link;
                }
                if filter == AssetTypeFilter::Asset
                    && self.asset_root.is_none_or(|root| {
                        !entry.path.starts_with(root) && !root.starts_with(&entry.path)
                    })
                {
                    continue; // 目录与登记根没有交集，里面不会有登记资产。
                }
                if filter != AssetTypeFilter::All
                    && (entry.is_link
                        || !self
                            .subtree_types(entry.path.clone(), with_glb, cache)?
                            .matches(filter))
                {
                    continue;
                }
            } else {
                if !filename.is_empty() && !entry.display_name.to_lowercase().contains(&filename) {
                    continue;
                }
                if filter != AssetTypeFilter::All {
                    let (types, metadata) = self.file_types(&entry, with_glb, cache);
                    if !types.matches(filter) {
                        if reveal_path.as_ref() == Some(&entry.path) {
                            return Err("当前类型筛选隐藏了定位目标，请选择「全部」后重试".into());
                        }
                        continue;
                    }
                    if filter == AssetTypeFilter::Animation && self.scope == FolderScope::Assets {
                        animation = metadata.map(|metadata| metadata.clips);
                    }
                }
            }
            let asset_path = asset_relative_path(self.root, &entry.path)?;
            if let Some(clips) = animation {
                snapshot.animations.insert(asset_path.clone(), clips);
            }
            snapshot.entries.try_reserve(1).map_err(|error| {
                format!("目录{}无法分配完整条目列表：{error}", folder.display())
            })?;
            snapshot.entries.push(EditorAssetEntry {
                asset_path,
                display_name: entry.display_name,
                is_directory,
                metadata: FileEntryMetadata {
                    bytes: entry.metadata.len(),
                    stamp: FileEntryStamp::from_metadata(Some(&entry.metadata)),
                },
                kind: if is_directory {
                    SceneAssetKind::Unsupported
                } else {
                    classify(&entry.path)
                },
            });
        }
        snapshot.entries.sort_by(|left, right| {
            right
                .is_directory
                .cmp(&left.is_directory)
                .then_with(|| {
                    left.display_name
                        .to_lowercase()
                        .cmp(&right.display_name.to_lowercase())
                })
                .then_with(|| left.asset_path.cmp(&right.asset_path)) // 同折叠名称按完整路径稳定排序，定位页码不随机变化。
        });
        if !manifest_names.is_empty() {
            cache.remember_discovery_listing(folder, has_manifest);
        }
        Ok(snapshot)
    }

    fn file_types(
        &self,
        entry: &ScanEntry,
        with_glb: bool,
        cache: &mut DirectoryCache,
    ) -> (ResourceTypes, Option<GlbMetadata>) {
        let mut types = ResourceTypes::from_path(
            &entry.path,
            self.asset_root
                .is_some_and(|root| entry.path.starts_with(root)),
        );
        let metadata = (with_glb && types.matches(AssetTypeFilter::Glb))
            .then(|| cache.glbs.read(&entry.path, &entry.metadata));
        if let Some(metadata) = &metadata {
            types.merge(metadata.types);
        }
        (types, metadata)
    }

    fn subtree_types(
        &self,
        path: PathBuf,
        with_glb: bool,
        cache: &mut DirectoryCache,
    ) -> Result<ResourceTypes, String> {
        check_cancelled(self.cancelled)?;
        if let Some(types) = cache.folder_types(&path, with_glb) {
            return Ok(types);
        }
        let manifest_names = self.manifest_names();
        if directory_has_manifest(&path, manifest_names) {
            cache.remember_folder(path, with_glb, ResourceTypes::MATCHING_MANIFEST);
            return Ok(ResourceTypes::MATCHING_MANIFEST);
        }
        // 后序汇总，每层只缓存匹配位，能在一次解析中为多种筛选保存完整祖先路径。
        let mut stack = vec![(
            self.read(&path, false)?.into_iter(),
            path,
            ResourceTypes::default(),
        )];
        while let Some((entries, _, types)) = stack.last_mut() {
            check_cancelled(self.cancelled)?;
            if let Some(entry) = entries.next() {
                if entry.metadata.is_dir() {
                    // 工程查找只需要证明这一枝存在清单，命中后无需遍历剩余目录或读取清单正文。
                    if let Some(cached) = cache.folder_types(&entry.path, with_glb) {
                        if cached.has_matching_manifest() { break; }
                        types.merge(cached);
                    } else if directory_has_manifest(&entry.path, manifest_names) {
                        cache.remember_folder(entry.path, with_glb, ResourceTypes::MATCHING_MANIFEST);
                        break;
                    } else {
                        stack.push((
                            self.read(&entry.path, false)?.into_iter(),
                            entry.path,
                            ResourceTypes::default(),
                        ));
                    }
                } else {
                    types.merge(self.file_types(&entry, with_glb, cache).0);
                }
            } else {
                let (_, path, types) = stack.pop().unwrap();
                cache.remember_folder(path, with_glb, types);
                let Some((_, _, parent)) = stack.last_mut() else {
                    return Ok(types);
                };
                parent.merge(types);
            }
        }
        // 只为找到清单的实际祖先链记录命中，早停后未检查的旁支继续按需扫描。
        for (_, path, _) in stack.into_iter().rev() {
            cache.remember_folder(path, with_glb, ResourceTypes::MATCHING_MANIFEST);
        }
        Ok(ResourceTypes::MATCHING_MANIFEST)
    }
}

fn check_cancelled(cancelled: Option<&AtomicBool>) -> Result<(), String> {
    if cancelled.is_some_and(|cancelled| cancelled.load(Ordering::Relaxed)) {
        return Err("目录扫描已取消".into());
    }
    Ok(())
}

fn directory_has_manifest(path: &Path, names: &[&str]) -> bool {
    names.iter().any(|name| path.join(name).is_file())
}

fn ignored_discovery_directory(name: &str, system_directories: &[&str]) -> bool {
    const COMMON: &[&str] = &["node_modules", "target", ".git", ".next", ".venv", "__pycache__"];
    matches_file_name(name, COMMON) || matches_file_name(name, system_directories)
}

fn discovery_system_directories(folder: &Path, os: &str) -> &'static [&'static str] {
    // Unix 系统名单只在 / 生效，保留用户目录以及 /Volumes、/mnt、/media、/run/media 等挂载入口。
    match (os, folder == Path::new("/")) {
        ("windows", _) if is_windows_drive_root(folder) => &[
            "Windows", "Program Files", "Program Files (x86)", "ProgramData", "Recovery",
            "PerfLogs", "Documents and Settings", "$Recycle.Bin", "System Volume Information",
        ],
        ("macos", true) => &[
            "Applications", "Library", "System", "bin", "dev", "etc", "private", "sbin", "usr", "var",
            ".vol", ".fseventsd", ".Spotlight-V100", ".Trashes",
        ],
        ("linux", true) => &[
            "bin", "boot", "dev", "etc", "lib", "lib32", "lib64", "libx32", "lost+found", "proc",
            "sbin", "sys", "usr",
        ],
        _ => &[],
    }
}

fn is_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    metadata.file_type().is_symlink()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_extensions_have_typed_editor_roles() {
        assert_eq!(classify(Path::new("tree.glb")), SceneAssetKind::Scene);
        assert_eq!(classify(Path::new("grass.PNG")), SceneAssetKind::Texture);
        assert_eq!(classify(Path::new("density.ktx2")), SceneAssetKind::Texture);
        for path in [
            "README.MD", "shader.WGSL", "tool.py", "config.TOML", "dialogue.yarn", "README",
        ] {
            assert_eq!(classify(Path::new(path)), SceneAssetKind::Data, "{path}");
        }
        assert_eq!(classify(Path::new("sound.ogg")), SceneAssetKind::Unsupported);
    }

    #[test]
    fn author_trash_is_hidden_from_regular_asset_browsing() {
        assert!(hidden_path(Path::new("root"), Path::new("root/.trash"), FolderScope::Assets)); // 删除备份不能被误选为正式场景资产。
        assert!(!hidden_path(Path::new("root"), Path::new("root/terrain"), FolderScope::Assets)); // 普通场景私有目录仍可浏览。
    }

    #[cfg(windows)]
    #[test]
    fn discovery_ignores_system_names_only_at_windows_drive_roots() {
        for folder in [r"C:\", r"\\?\D:\"] {
            let names = discovery_system_directories(Path::new(folder), "windows");
            assert!(ignored_discovery_directory("programdata", names));
            assert!(ignored_discovery_directory("$Recycle.Bin", names));
            assert!(!ignored_discovery_directory("Users", names));
        }
        for folder in [r"C:\Users", r"\\server\share\"] {
            let names = discovery_system_directories(Path::new(folder), "windows");
            assert!(!ignored_discovery_directory("Windows", names));
            assert!(ignored_discovery_directory("NODE_MODULES", names));
        }
    }

    #[test]
    fn discovery_ignores_macos_system_names_only_at_root() {
        let names = discovery_system_directories(Path::new("/"), "macos");
        assert!(ignored_discovery_directory("System", names));
        assert!(ignored_discovery_directory(".Spotlight-V100", names));
        for name in ["Users", "Volumes", "Network", "home", "net", "proc"] {
            assert!(!ignored_discovery_directory(name, names), "{name}");
        }
        assert!(discovery_system_directories(Path::new("/Volumes/work"), "macos").is_empty());
    }

    #[test]
    fn discovery_ignores_linux_system_names_only_at_root() {
        let names = discovery_system_directories(Path::new("/"), "linux");
        assert!(ignored_discovery_directory("proc", names));
        assert!(ignored_discovery_directory("lib64", names));
        for name in ["home", "root", "mnt", "media", "run", "opt", "srv", "var", "Applications"] {
            assert!(!ignored_discovery_directory(name, names), "{name}");
        }
        let names = discovery_system_directories(Path::new("/run/media/user"), "linux");
        assert!(!ignored_discovery_directory("lib64", names));
        assert!(ignored_discovery_directory("target", names));
    }

    #[test]
    fn only_project_root_output_is_hidden_while_reserved_names_remain_global() {
        let root = Path::new("fixture-project");
        for path in ["output", "output/game.exe", "OUTPUT/assets/scene.glb",
            ".feathrise-export-stage", "src/.feathrise-export-stage/data", "src/target",
            "src/.git/config", "assets/.trash/deleted.glb"] {
            assert!(hidden_path(root, &root.join(path), FolderScope::ProjectFiles), "{path}");
        }
        for path in ["src/output", "src/output/module.rs", "assets/output/texture.png", "output_helpers"] {
            assert!(!hidden_path(root, &root.join(path), FolderScope::ProjectFiles), "{path}");
        }
    }
}
