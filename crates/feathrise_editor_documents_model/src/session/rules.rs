//! 工程规则侧栏和中央标签共享同一份已加载文档及待读取身份。
use super::{
    resources::DocumentState,
    types::{Document, SourceKey},
};
use crate::project_rules::{EMPTY, PATH};
use bevy::prelude::*;
use feathrise_scene_content::SceneId;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Tab {
    #[default]
    Variables,
    Rules,
    Locations,
}
impl Tab {
    pub fn title(self) -> &'static str {
        match self {
            Self::Variables => "工程变量",
            Self::Rules => "触发规则",
            Self::Locations => "地点区域",
        }
    }
    pub fn noun(self) -> &'static str {
        match self {
            Self::Variables => "变量",
            Self::Rules => "规则",
            Self::Locations => "地点",
        }
    }
}

#[derive(Default)]
pub struct SidebarDocument {
    pub page: Option<SidebarPage>,
    pub path: Option<String>,
    pub pending: Option<(String, Option<(SourceKey, u64)>)>,
    pub loading: bool,
    pub edit_pending: bool,
    pub error: String,
}

/// 入口确定数据作用域。场景页绑定作者已打开的场景，正文从不自行切换作用域。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SidebarPage {
    pub tab: Tab,
    pub scene: Option<SceneId>,
}

impl SidebarDocument {
    pub fn reserved_path(&self) -> Option<&str> {
        (self.page.is_some() || self.pending.is_some() || self.loading)
            .then_some(self.path.as_deref())
            .flatten()
    }
}

impl DocumentState {
    pub fn rules_sidebar_document(&self) -> Option<&Document> {
        let path = self.sidebar_rules.path.as_deref()?;
        self.documents
            .iter()
            .find(|d| d.path == path && d.disk.project_rules)
    }

    pub fn rules_in_sidebar(&self) -> bool {
        self.sidebar_rules.page.is_some()
    }
}

#[derive(Component, Clone, Default)]
pub struct InteractionRulesHost;
#[derive(Component, Clone, Default)]
pub struct SceneConfigRulesHost;
#[derive(Component)]
pub struct RulesEditorDialogOverlay;
#[derive(Component)]
pub struct AuthorButton;

#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum RulesStage {
    Sidebar,
    Bind,
    Sample,
    Pick,
    Finish,
}

/// 时间轴只生成追加候选，由工程规则在同一份草稿上核验两端身份并建立可取消的修改。
#[derive(Message)]
pub struct StageBoundRule {
    pub film: super::types::DocumentVersion,
    pub target: super::types::DocumentVersion,
    pub source: Arc<str>,
    pub pages: Vec<Arc<str>>,
    pub index: usize,
}

#[derive(Message)]
pub struct ShowBoundRule;

/// 同一时间仅为正在绘制的表单借用场景视口。场景提供投影，表单拥有取点和范围校验。
#[derive(Resource, Default)]
pub struct LocationViewport {
    pub active: Option<SceneId>,
    pub bottom: f32,
    pub starting: bool,
    pub point: Option<Vec3>,
    pub bounds: Option<(Vec3, Vec3)>,
}

#[derive(Resource, Default)]
pub struct RuleOpenRequest(pub bool);

#[cfg(any(test, feature = "test-support"))]
pub fn open_sidebar_project_rules_section(
    docs: &mut DocumentState,
    path: &Path,
    section: Tab,
) -> Result<(), String> {
    load_sidebar_project_rules_document(docs, path)?;
    docs.sidebar_rules.page = Some(SidebarPage {
        tab: section,
        scene: None,
    });
    Ok(())
}

/// 两个右栏入口只预留后台缓存，不激活、不关闭中央标签。
pub fn load_sidebar_project_rules_document(
    docs: &mut DocumentState,
    path: &Path,
) -> Result<(), String> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| n.eq_ignore_ascii_case(crate::project_rules::PATH))
        .ok_or("工程规则路径无效")?;
    let key = docs
        .documents
        .iter()
        .find(|d| d.disk.project_rules && d.disk.path == path)
        .map_or_else(|| name.to_owned(), |d| d.path.clone());
    docs.reserve_slot(&key)?;
    docs.sidebar_rules.path = Some(key.clone());
    docs.sidebar_rules.error.clear();
    if !docs.documents.iter().any(|doc| doc.path == key)
        && !(docs.sidebar_rules.loading
            && docs
                .loading
                .as_ref()
                .is_some_and(|request| request.path == key))
    {
        docs.sidebar_rules.pending = Some((key, None));
    }
    Ok(())
}

/// 仅复用已由原文档校验过的规则文件；首次进入或加载失败仍走后台打开。
pub fn select_loaded_sidebar_project_rules_section(docs: &mut DocumentState, section: Tab) -> bool {
    if !sidebar_project_rules_ready(docs) {
        return false;
    }
    docs.sidebar_rules.page = Some(SidebarPage {
        tab: section,
        scene: None,
    });
    docs.sidebar_rules.error.clear();
    true
}

/// 先读再改，稳定帧不把文档标为已变更，也不刷新中央预览。
pub fn set_sidebar_project_rules_page(
    docs: &mut ResMut<DocumentState>,
    page: Option<(Tab, Option<&SceneId>)>,
) -> bool {
    let previous = docs
        .sidebar_rules
        .page
        .as_ref()
        .map(|p| (p.tab, p.scene.as_ref()));
    if previous == page {
        return false;
    }
    docs.sidebar_rules.page = page.map(|(tab, scene)| SidebarPage {
        tab,
        scene: scene.cloned(),
    });
    true
}

pub fn sidebar_project_rules_ready(docs: &DocumentState) -> bool {
    docs.rules_sidebar_document()
        .is_some_and(|doc| !docs.file_change_pending(&doc.path))
}

pub fn set_sidebar_project_rules_error(docs: &mut DocumentState, error: String) {
    if docs.sidebar_rules.error != error {
        docs.sidebar_rules.error = error;
    }
}
fn checked_assets(project: &Path, assets: &Path) -> Result<PathBuf, String> {
    let project = project
        .canonicalize()
        .map_err(|e| format!("无法核对工程目录：{e}"))?;
    let root = assets
        .canonicalize()
        .map_err(|e| format!("无法核对主资产根：{e}"))?;
    if !root.starts_with(project) || !root.is_dir() {
        return Err("当前主资产根已经离开工程目录".into());
    }
    Ok(root)
}

fn existing(root: &Path, path: &Path) -> Result<Option<PathBuf>, String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => {
            // 文件浏览器使用磁盘上的真实拼写，两个入口必须找到同一份已打开的草稿。
            let actual = path
                .canonicalize()
                .map_err(|e| format!("无法定位工程规则：{e}"))?;
            if actual.parent() != Some(root) {
                return Err("工程规则已经离开主资产根".into());
            }
            Ok(Some(actual))
        }
        Ok(_) => Err("project_rules.json 必须是主资产根内的普通文件".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("无法读取工程规则：{e}")),
    }
}

/// 打开已有内容从不改写字节。并发首次创建时采用先发布的版本，完整写入后才通知文档编辑器。
pub fn open_or_create(
    project: &Path,
    assets: &Path,
    cancel: &AtomicBool,
) -> Result<(PathBuf, bool), String> {
    let root = checked_assets(project, assets)?;
    let path = root.join(PATH);
    if let Some(actual) = existing(&root, &path)? {
        return Ok((actual, false));
    }
    let created = feathrise_editor_assets::files::atomic_create(&path, EMPTY.as_bytes(), || {
        if cancel.load(Ordering::Acquire) || checked_assets(project, assets)? != root {
            return Err("打开工程规则的上下文已改变".into());
        }
        Ok(())
    });
    match created {
        Ok(()) => Ok((path, true)),
        Err(error) => existing(&root, &path)?
            .map(|actual| (actual, false))
            .ok_or(error),
    }
}
