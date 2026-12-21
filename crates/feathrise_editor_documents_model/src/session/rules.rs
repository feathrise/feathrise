//! 工程规则侧栏和中央标签共享同一份已加载文档及待读取身份。
use super::{resources::DocumentState, types::{Document, SourceKey}};
use feathrise_scene_content::SceneId;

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
