//! 正式工程的只读清单、编辑器迁移与路径校验；构建和F12运行由native_play唯一后台槽负责。
use feathrise_project::{
    DESCRIPTOR_FILE_NAMES as DESCRIPTOR_NAMES, DESCRIPTOR_MAX_BYTES as MANIFEST_LIMIT,
    LEGACY_DESCRIPTOR_FILE_NAME as LEGACY_DESCRIPTOR, parse_descriptor, serialize_descriptor,
};
use serde::Deserialize;
use std::{fs::{self, File}, io::Read, path::{Path, PathBuf}};
#[path = "project_context.rs"]
mod context;
pub use context::ProjectContext;
pub(crate) use context::DEFAULT_EDITOR_DATA;
pub(crate) use feathrise_project::DESCRIPTOR_FILE_NAME as TOML_DESCRIPTOR;
pub(crate) mod metadata;
// 只兼容旧清单里的固定字段值；它不再作为正式编辑器与游戏的DLL接口版本。
#[cfg(test)]
pub(crate) const LEGACY_SDK_ABI: u32 = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub manifest: PathBuf,
    pub root: PathBuf,
    pub package: String,
    pub context: ProjectContext,
}

impl Project {
    /// 构建或导出只核验，不能在另一条工作线程代替工程作者执行恢复。
    pub(crate) fn check_scene_save(&self) -> Result<(), String> {
        for root in &self.context.asset_roots {
            feathrise_editor_scene::ensure_no_pending_writes(root)?;
        }
        Ok(())
    }

    /// 工程资料可以在当前会话内重新保存；工作目录、构建及资产路由必须保持同一身份。
    pub(crate) fn same_session(&self, other: &Self) -> bool {
        let first = &self.context;
        let second = &other.context;
        self.id == other.id && self.root == other.root && self.manifest == other.manifest
            && self.package == other.package && first.id == second.id && first.root == second.root
            && first.format == second.format && first.asset_roots == second.asset_roots
            && first.editor_data == second.editor_data && first.storage_key == second.storage_key
            && first.startup_scene == second.startup_scene
    }

    /// 新后台事务选择当前已保存工程，同时拒绝被移动、替换或重配路由的会话。
    pub(crate) fn refresh_for_session(&self) -> Result<Self, String> {
        let current = open(&self.root)?;
        if !self.same_session(&current) {
            return Err("工程清单路由已变化，请重新打开工程".into());
        }
        Ok(current)
    }
}

#[derive(Deserialize)]
struct ProjectManifest {
    format: u32,
    id: String,
    name: String,
    cargo_manifest: PathBuf,
    package: String,
    #[serde(default)]
    asset_roots: Option<Vec<PathBuf>>,
    #[serde(default)]
    editor_data: Option<PathBuf>,
    #[serde(default)]
    startup_scene: Option<context::SceneSelection>,
}

pub(crate) use feathrise_project::find_descriptor_name;

pub(crate) fn descriptor_name(root: &Path) -> Result<&'static str, String> {
    find_descriptor_name(root)?.ok_or_else(|| "工程根缺少 feathrise.toml 清单".into())
}

/// 内部身份复核保持只读，不能在保存或构建事务中顺带改写作者工程。
pub fn open(requested: &Path) -> Result<Project, String> {
    open_with_migration(requested, false)
}

/// 用户通过编辑器打开工程时，旧 JSON 在完成校验后一次迁移为正式 TOML 清单。
pub(crate) fn open_for_editor(requested: &Path) -> Result<Project, String> {
    open_with_migration(requested, true)
}

fn open_with_migration(requested: &Path, migrate: bool) -> Result<Project, String> {
    let selected_name = if requested.is_file() {
        Some(requested.file_name().filter(|name| DESCRIPTOR_NAMES.iter().any(|candidate| {
            if cfg!(windows) {
                name.as_encoded_bytes().eq_ignore_ascii_case(candidate.as_bytes())
            } else {
                *name == *candidate
            }
        })).ok_or("请选择工程目录、feathrise.toml 或 editor-project.json 清单")?)
    } else {
        None
    };
    // 用选中的清单所在目录确定工程归属，避免清单本身的链接把打开请求改到另一个工程。
    let directory = if selected_name.is_some() {
        requested.parent().filter(|path| !path.as_os_str().is_empty()).unwrap_or(Path::new("."))
    } else {
        requested
    };
    let root = directory.canonicalize().map_err(|e| error(format!("工程目录无效：{e}")))?;
    if !root.is_dir() {
        return Err("工程根必须是目录".into());
    }
    if let Some(name) = selected_name {
        contained_file(&root.join(name), &root)?;
    }
    let name = descriptor_name(&root)?;
    let descriptor = contained_file(&root.join(name), &root)?;
    let bytes = read_descriptor_bytes(&descriptor)?;
    let manifest: ProjectManifest = parse_descriptor(name, &bytes)?;
    if !matches!(manifest.format, 1 | 2) {
        return Err(format!("不支持的工程清单版本：{}", manifest.format));
    }
    valid_text("工程 ID", &manifest.id, 128)?;
    valid_text("工程名称", &manifest.name, 256)?;
    valid_text("Cargo package", &manifest.package, 128)?;
    if manifest.cargo_manifest.as_os_str().is_empty() || manifest.cargo_manifest.is_absolute() {
        return Err("Cargo 入口必须是工程内的相对路径".into());
    }
    // canonical 后再检查包含关系，拒绝 ../、符号链接或 junction 逃出工程根。
    let cargo_manifest = contained_file(&root.join(manifest.cargo_manifest), &root)?;
    // 显式目录和 v2 默认目录均相对工程根解析，打开时只校验路径。
    let context = ProjectContext::resolve(
        &root,
        &manifest.id,
        &manifest.name,
        manifest.format,
        manifest.asset_roots,
        manifest.editor_data,
        manifest.startup_scene,
    )?;
    let project = Project {
        id: manifest.id,
        name: manifest.name,
        manifest: cargo_manifest,
        root,
        package: manifest.package,
        context,
    };
    if migrate && name == LEGACY_DESCRIPTOR {
        migrate_legacy_descriptor(&project.root, &bytes)?;
        // 重新经过正式入口读取 TOML，保证返回身份不再引用已经删除的旧清单。
        return open(&project.root);
    }
    Ok(project)
}

fn valid_text(label: &str, value: &str, max: usize) -> Result<(), String> {
    if value.trim().is_empty() || value.len() > max || value.chars().any(char::is_control) {
        return Err(format!("{label} 必须非空、不含控制字符且不超过 {max} 字节"));
    }
    Ok(())
}

fn read_descriptor_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::with_capacity(MANIFEST_LIMIT.min(4096));
    File::open(path)
        .map_err(|e| error(format!("无法打开工程清单：{e}")))?
        .take((MANIFEST_LIMIT + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| error(format!("无法读取工程清单：{e}")))?;
    if bytes.len() > MANIFEST_LIMIT {
        return Err("工程清单超过 64 KiB 上限".into());
    }
    Ok(bytes)
}

/// 先发布并复核新清单，再删除旧清单；失败时回退新文件，让旧工程保持可打开。
fn migrate_legacy_descriptor(root: &Path, legacy_raw: &[u8]) -> Result<(), String> {
    // 未知插件配置同样属于作者数据，普通 Value 会在转换前丢掉同名键的前值。
    let crate::unique_json::UniqueValue(value) = parse_descriptor(LEGACY_DESCRIPTOR, legacy_raw)?;
    let source = serialize_descriptor(&value)
        .map_err(|error| format!("旧工程清单无法转换为 TOML：{error}"))?;
    let migrated = source.into_bytes();
    if migrated.len() > MANIFEST_LIMIT {
        return Err("迁移后的工程清单超过 64 KiB 上限".into());
    }
    let _: ProjectManifest = parse_descriptor(TOML_DESCRIPTOR, &migrated)?;
    // 强类型清单只识别启动字段。删除旧 JSON 前还要复核插件字段及其嵌套值也能完整往返。
    if parse_descriptor::<serde_json::Value>(TOML_DESCRIPTOR, &migrated)? != value {
        return Err("旧工程清单无法无损转换为 TOML，已保留原 JSON".into());
    }
    let target = root.join(TOML_DESCRIPTOR);
    crate::startup_store::replace_project_file(&target, &migrated, false, || {
        if find_descriptor_name(root)? != Some(LEGACY_DESCRIPTOR) {
            return Err("迁移期间工程清单入口已变化".into());
        }
        let legacy = contained_file(&root.join(LEGACY_DESCRIPTOR), root)?;
        if read_descriptor_bytes(&legacy)? != legacy_raw {
            return Err("迁移期间旧工程清单已被外部修改".into());
        }
        Ok(())
    })?;

    let finish = (|| {
        let created = contained_file(&target, root)?;
        if read_descriptor_bytes(&created)? != migrated {
            return Err("迁移后的工程清单复核不一致".into());
        }
        let legacy = contained_file(&root.join(LEGACY_DESCRIPTOR), root)?;
        if read_descriptor_bytes(&legacy)? != legacy_raw {
            return Err("迁移发布后旧工程清单已被外部修改".into());
        }
        // 删除固定的旧入口本身；若它是工程内链接，不跟随链接删除其目标文件。
        fs::remove_file(root.join(LEGACY_DESCRIPTOR))
            .map_err(|error| format!("新工程清单已创建，但无法删除旧清单：{error}"))
    })();
    if let Err(error) = finish {
        return match rollback_migrated_descriptor(root, &migrated) {
            Ok(()) => Err(error),
            Err(rollback) => Err(format!("{error}；回退新工程清单也失败：{rollback}")),
        };
    }
    Ok(())
}

fn rollback_migrated_descriptor(root: &Path, migrated: &[u8]) -> Result<(), String> {
    let path = root.join(TOML_DESCRIPTOR);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("无法检查待回退的新工程清单：{error}")),
    };
    if !metadata.is_file() {
        return Err("待回退的新工程清单已不再是普通文件".into());
    }
    let created = contained_file(&path, root)?;
    if read_descriptor_bytes(&created)? != migrated {
        return Err("待回退的新工程清单已被外部修改".into());
    }
    fs::remove_file(path).map_err(|error| format!("无法回退新工程清单：{error}"))
}

fn contained_file(path: &Path, root: &Path) -> Result<PathBuf, String> {
    let canonical = path
        .canonicalize()
        .map_err(|e| error(format!("工程文件不存在或不可访问：{}：{e}", path.display())))?;
    if !canonical.starts_with(root) || !canonical.is_file() {
        return Err("工程文件必须是工程根内的普通文件".into());
    }
    Ok(canonical)
}

fn error(message: String) -> String { message }

/// 工程路径的只读展示：隐藏 Windows 文件系统规范前缀，原 PathBuf 继续承担全部 IO 与身份比较。
pub(crate) fn display_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    let Some(rest) = text.strip_prefix(r"\\?\") else {
        return text.into_owned();
    };
    let bytes = rest.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1..3] == *b":\\" {
        return rest.to_owned();
    }
    if rest.get(..4).is_some_and(|prefix| prefix.eq_ignore_ascii_case("UNC\\")) {
        let network = &rest[4..];
        let mut parts = network.split('\\');
        if parts.next().is_some_and(|server| !server.is_empty())
            && parts.next().is_some_and(|share| !share.is_empty())
        {
            return format!(r"\\{network}");
        }
    }
    // 设备、卷 GUID 与不完整前缀不等同于普通盘符/共享路径，避免为美观改变其含义。
    text.into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{
        fs,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn displayed_paths_hide_only_recognized_windows_filesystem_prefixes() {
        for (source, expected) in [
            (r"\\?\D:\worktrees\中文 工程\rpg", r"D:\worktrees\中文 工程\rpg"),
            (r"\\?\C:\", r"C:\"),
            (r"\\?\UNC\server\share\中文 工程", r"\\server\share\中文 工程"),
            (r"\\?\unc\server\share", r"\\server\share"),
            (r"D:\worktrees\rpg", r"D:\worktrees\rpg"),
            (r"\\server\share\rpg", r"\\server\share\rpg"),
            ("/home/中文 工程/rpg", "/home/中文 工程/rpg"),
            (r"\\?\UNC\server", r"\\?\UNC\server"),
            (r"\\?\UNC\\share", r"\\?\UNC\\share"),
            (r"\\?\Volume{1234}\rpg", r"\\?\Volume{1234}\rpg"),
            (r"\\.\COM1", r"\\.\COM1"),
        ] {
            let path = PathBuf::from(source);
            assert_eq!(display_path(&path), expected);
            assert_eq!(path.as_os_str(), source); // 展示不会回写最近工程或进程启动所用的真实路径。
        }
    }

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "独立编辑器 项目-{}-{}",
                std::process::id(),
                NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            fs::write(
                path.join("Cargo.toml"),
                "[package]\nname = \"new_editor_runtime\"\nversion = \"0.1.0\"\n",
            )
            .unwrap();
            let fixture = Self(path);
            fixture.write_manifest(LEGACY_SDK_ABI, "Cargo.toml");
            fixture
        }

        fn write_manifest(&self, sdk_abi: u32, cargo_manifest: &str) {
            let value = json!({
                "format": 1, "sdk_abi": sdk_abi, "id": "test-project", "name": "中文工程 空格", "cargo_manifest": cargo_manifest, "package": "new_editor_runtime"
            });
            fs::write(self.0.join(TOML_DESCRIPTOR), serialize_descriptor(&value).unwrap()).unwrap();
        }

        fn write_legacy_manifest(&self, sdk_abi: u32, cargo_manifest: &str) {
            let _ = fs::remove_file(self.0.join(TOML_DESCRIPTOR));
            fs::write(self.0.join(LEGACY_DESCRIPTOR), serde_json::to_vec(&json!({
                "format": 1, "sdk_abi": sdk_abi, "id": "test-project", "name": "中文工程 空格",
                "cargo_manifest": cargo_manifest, "package": "new_editor_runtime", "unknown": {"keep": true}
            })).unwrap()).unwrap();
        }

    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn opens_chinese_and_spaces_without_working_directory_dependency() {
        let fixture = Fixture::new();
        let project = open(&fixture.0).unwrap();
        assert_eq!(project.name, "中文工程 空格");
        assert_eq!(
            project.manifest,
            fixture.0.join("Cargo.toml").canonicalize().unwrap()
        );
    }

    #[test]
    fn editor_rejects_a_second_bom_without_rewriting_the_manifest() {
        for name in [TOML_DESCRIPTOR, LEGACY_DESCRIPTOR] {
            let fixture = Fixture::new();
            if name == LEGACY_DESCRIPTOR {
                fixture.write_legacy_manifest(LEGACY_SDK_ABI, "Cargo.toml");
            }
            let path = fixture.0.join(name);
            let original = fs::read(&path).unwrap();
            let bom = "\u{feff}".as_bytes();
            let invalid = [bom, bom, &original].concat();
            fs::write(&path, &invalid).unwrap();
            assert!(open_for_editor(&fixture.0).is_err(), "{name}");
            assert_eq!(fs::read(&path).unwrap(), invalid);

            fs::write(&path, [bom, &original].concat()).unwrap();
            assert_eq!(open_for_editor(&path).unwrap(), open(&fixture.0).unwrap());
        }
    }

    #[test]
    fn legacy_descriptor_is_migrated_once_and_directory_uses_the_new_manifest() {
        let fixture = Fixture::new();
        fixture.write_legacy_manifest(LEGACY_SDK_ABI, "Cargo.toml");
        let legacy = fixture.0.join(LEGACY_DESCRIPTOR);
        let project = open_for_editor(&legacy).unwrap();
        let descriptor = fixture.0.join(TOML_DESCRIPTOR);
        assert!(!legacy.exists());
        let value: toml::Value = toml::from_str(&fs::read_to_string(&descriptor).unwrap()).unwrap();
        assert_eq!(value["sdk_abi"].as_integer(), Some(LEGACY_SDK_ABI.into()));
        assert_eq!(value["unknown"]["keep"].as_bool(), Some(true));
        assert_eq!(project, open(&fixture.0).unwrap());
        assert_eq!(project, open(&descriptor).unwrap());
        assert!(open(&fixture.0.join("Cargo.toml")).unwrap_err().contains(TOML_DESCRIPTOR));
    }

    #[test]
    fn ambiguous_legacy_plugin_keys_do_not_create_toml_or_discard_original_json() {
        let fixture = Fixture::new();
        fixture.write_legacy_manifest(LEGACY_SDK_ABI, "Cargo.toml");
        let legacy = fixture.0.join(LEGACY_DESCRIPTOR);
        // 转义不同但解码相同的字段名，嵌套在启动清单类型不认识的数组里。
        let plugin = r#""plugin":[{"keep":true,"\u006beep":false}]"#;
        let text = fs::read_to_string(&legacy).unwrap().replace(r#""keep":true"#, plugin);
        let original = format!("\u{feff}{text}");
        fs::write(&legacy, &original).unwrap();
        let error = open_for_editor(&fixture.0).unwrap_err();
        assert!(error.contains("重复字段 keep"), "{error}");
        assert_eq!(fs::read_to_string(&legacy).unwrap(), original);
        assert!(!fixture.0.join(TOML_DESCRIPTOR).exists());
    }

    #[test]
    fn unrepresentable_legacy_json_keeps_the_old_manifest() {
        let fixture = Fixture::new();
        fixture.write_legacy_manifest(LEGACY_SDK_ABI, "Cargo.toml");
        let legacy = fixture.0.join(LEGACY_DESCRIPTOR);
        let mut value: serde_json::Value = serde_json::from_slice(&fs::read(&legacy).unwrap()).unwrap();
        value["unknown"] = serde_json::Value::Null;
        let original = serde_json::to_vec(&value).unwrap();
        fs::write(&legacy, &original).unwrap();
        assert!(open_for_editor(&fixture.0).unwrap_err().contains("无法转换为 TOML"));
        assert_eq!(fs::read(&legacy).unwrap(), original);
        assert!(!fixture.0.join(TOML_DESCRIPTOR).exists());
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn selected_linked_descriptor_uses_the_selected_project_root() {
        #[cfg(unix)]
        use std::os::unix::fs::symlink as link_file;
        #[cfg(windows)]
        use std::os::windows::fs::symlink_file as link_file;

        let fixture = Fixture::new();
        fixture.write_legacy_manifest(LEGACY_SDK_ABI, "Cargo.toml");
        let descriptor = fixture.0.join(LEGACY_DESCRIPTOR);
        let local = fixture.0.join("manifest-source.json");
        fs::rename(&descriptor, &local).unwrap();
        let linked = link_file(&local, &descriptor);
        #[cfg(windows)]
        if linked.as_ref().is_err_and(|error| {
            error.kind() == std::io::ErrorKind::PermissionDenied || error.raw_os_error() == Some(1314)
        }) {
            eprintln!("当前 Windows 未授予符号链接权限，清单链接实物用例未执行");
            return;
        }
        linked.unwrap();
        assert_eq!(open_for_editor(&descriptor).unwrap(), open(&fixture.0).unwrap());
        assert!(!descriptor.exists());
        assert!(local.exists());

        fs::remove_file(fixture.0.join(TOML_DESCRIPTOR)).unwrap();
        let other = Fixture::new();
        other.write_legacy_manifest(LEGACY_SDK_ABI, "Cargo.toml");
        link_file(other.0.join(LEGACY_DESCRIPTOR), &descriptor).unwrap();
        let error = open_for_editor(&fixture.0).unwrap_err();
        assert!(error.contains("工程根"), "{error}");
        assert_eq!(open_for_editor(&descriptor).unwrap_err(), error);
    }

    #[test]
    fn legacy_abi_does_not_control_saved_world_and_manifest_escape_is_rejected() {
        let fixture = Fixture::new();
        fixture.write_manifest(LEGACY_SDK_ABI + 1, "Cargo.toml");
        assert!(open(&fixture.0).is_ok()); // 旧DLL版本不支配普通游戏入口。
        let child = fixture.0.join("child");
        fs::create_dir(&child).unwrap();
        fs::copy(
            fixture.0.join(TOML_DESCRIPTOR),
            child.join(TOML_DESCRIPTOR),
        )
        .unwrap();
        let child_fixture = Fixture(child);
        child_fixture.write_manifest(LEGACY_SDK_ABI, "../Cargo.toml");
        assert!(open(&child_fixture.0).unwrap_err().contains("工程根"));
    }

    #[test]
    fn rejects_large_or_missing_manifest_inputs() {
        let fixture = Fixture::new();
        fs::write(
            fixture.0.join(TOML_DESCRIPTOR),
            vec![b' '; MANIFEST_LIMIT + 1],
        )
        .unwrap();
        assert!(open(&fixture.0).unwrap_err().contains("64 KiB"));
        fixture.write_manifest(LEGACY_SDK_ABI, "missing.toml");
        assert!(open(&fixture.0).is_err());
    }

}
