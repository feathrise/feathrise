//! 菜单、搜索与外部程序共用的文件请求及工程源码边界。进程和安装路径只由外部工具插件持有。

use bevy::prelude::*;
use std::path::{Component, Path, PathBuf};

pub use feathrise_editor_core::ExternalEditor;

/// 安装快照与菜单动作同时供搜索、固定文件栏和独立文件窗读取。
#[derive(Resource, Clone, Default, PartialEq, Eq)]
pub struct ExternalEditors(pub [bool; 3]);

pub const EXTERNAL_MENU_ITEMS: [(&str, ExternalFileAction); 7] = [
    ("用 VS Code 打开", ExternalFileAction::VsCode(None)),
    ("用 VS Code 打开工程并定位文件", ExternalFileAction::VsCodeProject(None)),
    ("用 Zed 打开", ExternalFileAction::Zed(None)),
    ("用 Zed 打开工程并定位文件", ExternalFileAction::ZedProject(None)),
    ("用 RustRover 打开", ExternalFileAction::RustRover(None)),
    ("用 RustRover 打开工程并定位文件", ExternalFileAction::RustRoverProject(None)),
    ("打开所在文件夹", ExternalFileAction::Folder),
];

impl ExternalEditors {
    pub fn installed(&self, editor: ExternalEditor) -> bool {
        self.0[editor as usize]
    }
    pub fn visible(&self, action: ExternalFileAction, file: bool) -> bool {
        // 目录也能打开当前项目；只有明确指定文件行列的动作需要真实文件。
        action.editor().is_none_or(|editor| self.installed(editor)) && (action.location().is_none() || file)
    }
    pub fn menu_size(&self, file: bool, base_rows: usize, compact_width: f32) -> Vec2 {
        let rows = base_rows + EXTERNAL_MENU_ITEMS.iter().filter(|(_, action)| self.visible(*action, file)).count();
        let projects = ExternalEditor::ALL.into_iter().any(|editor| self.installed(editor));
        Vec2::new(if projects { 240.0 } else { compact_width }, 10.0 + rows as f32 * 24.0 + rows.saturating_sub(1) as f32 * 2.0)
    }
    #[cfg(any(test, feature = "runtime_test_support"))]
    pub fn for_tests(editors: &[ExternalEditor]) -> Self {
        let mut available = Self::default();
        for editor in editors {
            available.0[*editor as usize] = true;
        }
        available
    }
}

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ExternalFilesDrive;

/// 每次检测或打开返回完整可用性快照，场景按原任务顺序一次采用菜单和提示。
#[derive(Resource, Default)]
pub struct ExternalFilesHost {
    pub open: bool,
    pub status: Option<String>,
    pub installed: Option<[bool; 3]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExternalFileAction {
    VsCode(Option<(usize, usize)>), // 1起始的逻辑行与字符列；没有定位时只打开文件。
    VsCodeProject(Option<(usize, usize)>), // 打开当前工作树项目；文件默认定位首行，目录只打开项目根。
    Zed(Option<(usize, usize)>),
    ZedProject(Option<(usize, usize)>),
    RustRover(Option<(usize, usize)>),
    RustRoverProject(Option<(usize, usize)>),
    // 源码安全根始终是当前项目；是否把项目交给IDE独立选择，两种方式均核验磁盘摘要。
    ProjectSource {
        editor: ExternalEditor,
        line: usize,
        column: usize,
        digest: [u8; 32],
        in_project: bool,
    },
    Folder,
}

impl ExternalFileAction {
    pub fn editor(self) -> Option<ExternalEditor> {
        match self {
            Self::VsCode(_) | Self::VsCodeProject(_) => Some(ExternalEditor::VsCode),
            Self::Zed(_) | Self::ZedProject(_) => Some(ExternalEditor::Zed),
            Self::RustRover(_) | Self::RustRoverProject(_) => Some(ExternalEditor::RustRover),
            Self::ProjectSource { editor, .. } => Some(editor),
            Self::Folder => None,
        }
    }
    pub fn in_project(self) -> bool {
        matches!(
            self,
            Self::VsCodeProject(_)
                | Self::ZedProject(_)
                | Self::RustRoverProject(_)
                | Self::ProjectSource {
                    in_project: true,
                    ..
                }
        )
    }
    pub fn location(self) -> Option<(usize, usize)> {
        match self {
            Self::VsCode(pos)
            | Self::VsCodeProject(pos)
            | Self::Zed(pos)
            | Self::ZedProject(pos)
            | Self::RustRover(pos)
            | Self::RustRoverProject(pos) => pos,
            Self::ProjectSource { line, column, .. } => Some((line, column)),
            Self::Folder => None,
        }
    }
}

/// 菜单与搜索只请求打开磁盘文件，不自动提交内置草稿。
#[derive(Message, Clone)]
pub struct OpenExternalFile {
    pub path: String,
    pub action: ExternalFileAction,
    pub has_draft: bool,
}

/// 工程文件入口冻结显式根；只交给既有唯一IO槽，不把源码路径解释为资产路径。
#[derive(Message, Clone)]
pub struct OpenExternalProjectFile {
    pub root: std::path::PathBuf,
    pub request: OpenExternalFile,
}

pub fn checked_path(root: &Path, relative: &str) -> Result<PathBuf, String> {
    // 文件菜单的空白目标可明确指向根目录本身；只接受单独的点，不放宽父级或拼接跳转。
    if relative == "." {
        return root
            .canonicalize()
            .map_err(|error| format!("无法打开当前根目录：{error}"));
    }
    if relative.is_empty()
        || Path::new(relative)
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err("只能打开 assets 内的资产相对路径".into());
    }
    let root = root
        .canonicalize()
        .map_err(|error| format!("无法打开 assets 目录：{error}"))?;
    let path = root
        .join(relative)
        .canonicalize()
        .map_err(|error| format!("无法打开资产：{error}"))?;
    if !path.starts_with(&root) {
        return Err("资产路径超出 assets 目录".into());
    }
    Ok(path)
}

pub fn checked_project(root: &Path) -> Result<PathBuf, String> {
    let project = if let Some(paths) = feathrise_editor_core::editor_project_paths() {
        // 独立工程允许资产目录有多级路径；IDE、源码引用和个人导航仍使用显式工程根。
        let expected = paths
            .asset_root()
            .canonicalize()
            .map_err(|error| format!("无法定位工程资产目录：{error}"))?;
        if root
            .canonicalize()
            .map_err(|error| format!("无法定位作者资产目录：{error}"))?
            != expected
        {
            return Err("作者资产来源不属于当前编辑工程".into());
        }
        paths
            .project_root()
            .canonicalize()
            .map_err(|error| format!("无法打开当前工程目录：{error}"))?
    } else {
        // 一体入口仍从原始assets路径取父目录，assets链接不能重定向工作区根。
        root.parent()
            .ok_or_else(|| "无法确定当前工程目录".to_owned())?
            .canonicalize()
            .map_err(|error| format!("无法打开当前工程目录：{error}"))?
    };
    if !project.join("Cargo.toml").is_file() {
        return Err("当前资产目录旁未找到工程的 Cargo.toml，请使用单文件打开".into());
    }
    Ok(project)
}

/// 源码结果的独立边界；不能把../或其他任意项目文件混入既有资产打开入口。
pub fn is_project_source(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 1024
        && !path.contains(['\\', ':'])
        && Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
        && (path == "build.rs"
            || ["src/", "crates/", "apps/"]
                .iter()
                .any(|prefix| path.starts_with(prefix)))
        && Path::new(path)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("rs"))
}

/// 搜索与实际外部打开共用相同的受检读取；只在IO池调用，保留完整磁盘摘要。
pub fn read_project_source(
    project: &Path,
    relative: &str,
) -> Result<([u8; 32], std::sync::Arc<str>), String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    if !is_project_source(relative) {
        return Err("源码引用必须位于当前工程src、crates或apps目录".into());
    }
    let path = checked_path(project, relative)?;
    let file = std::fs::File::open(path).map_err(|error| format!("无法读取源码：{error}"))?;
    let metadata = file.metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() > 256 * 1024 {
        return Err("源码超过256 KiB引用查询预算".into());
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(256 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() > 256 * 1024 {
        return Err("源码超过256 KiB引用查询预算".into());
    }
    let text = std::str::from_utf8(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes))
        .map_err(|_| "源码不是UTF-8编码".to_owned())?;
    if text.contains('\0') {
        return Err("源码包含二进制字符".into());
    }
    Ok((
        Sha256::digest(&bytes).into(),
        std::sync::Arc::from(text.replace("\r\n", "\n")),
    ))
}
