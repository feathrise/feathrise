//! 场景与世界环境共用的作者基线、回显输入与界面身份。

use bevy::prelude::*;
use feathrise_scene_content::{WorldEnvironmentAsset, WorldEnvironmentProfile};

pub mod controls;
pub mod panel;

/// 场景协调挂载时机，环境插件负责同一组控件及其自适应布局。
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EnvironmentSetup;

/// 时钟、天气与当前场景作者状态收口后统一更新回显和天空小窗。
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EnvironmentPresentation;

/// F12 对唯一全局世界环境文件的作者草稿与保存基线。
#[derive(Resource, Clone, Debug)]
pub struct GlobalEnvironmentAuthoringState {
    /// 当前实时预览和下一次保存使用的完整有效配置。
    pub draft: WorldEnvironmentAsset,
    /// 最近一次成功加载或保存的磁盘基线，用于判断拖回起点和测试。
    pub saved: WorldEnvironmentAsset,
    /// 用户是否已经修改全局草稿且尚未成功落盘。
    pub dirty: bool,
    /// 每次完整全局操作递增；单文件和联合任务都按该身份拒收过期结果。
    pub revision: u64,
    /// 最近一次观察到的运行时全局资产修订。
    pub source_revision: u64,
    /// 文件缺失、加载或校验失败的可见诊断；编辑仍从安全默认值继续。
    pub load_error: Option<String>,
    /// 首次同步完成前草稿仍使用编译期安全默认值。
    pub initialized: bool,
    /// 当前选中的全局套装与列表修订属于作者界面。
    pub selected_environment_id: Option<String>,
    pub library_listing_revision: u64,
}

impl Default for GlobalEnvironmentAuthoringState {
    fn default() -> Self {
        let asset = WorldEnvironmentAsset::default(); // 编辑器即使独立启动也有完整可保存配置。
        Self {
            draft: asset.clone(), // 初始预览不等待磁盘 IO。
            saved: asset,         // 首次资产事件到达后再替换真实基线。
            dirty: false,         // 默认值尚未被作者修改。
            revision: 0,          // 首次操作才推进作者身份。
            source_revision: 0,   // 尚未观察运行时资产注册表。
            load_error: None,     // 文件未决不等于失败。
            initialized: false,   // 同步系统会采用全局注册表当前有效值与错误。
            selected_environment_id: None,
            library_listing_revision: 0,
        }
    }
}

impl GlobalEnvironmentAuthoringState {
    /// 提交一次完整全局快照变化并进入统一关闭/保存门。
    pub fn mark_changed(
        &mut self,
        session_revision: &mut u64,
        editor_dirty: &mut bool,
    ) {
        self.dirty = true; // 全局文件与场景文件保存责任保持独立。
        self.revision = self.revision.wrapping_add(1); // 迟到单文件或联合任务失去采用资格。
        *session_revision = session_revision.wrapping_add(1); // 联合事务使用统一作者身份冻结两份草稿。
        *editor_dirty = true; // 顶部保存和关闭确认继续使用唯一可见脏状态。
    }

    pub fn maintain_environment_selection(&mut self) {
        if self.selected_environment().is_none() {
            self.selected_environment_id = Some(self.draft.library.default_profile_id.clone())
                .filter(|id| self.draft.library.profiles.contains_key(id));
        }
    }

    pub fn selected_environment(&self) -> Option<&WorldEnvironmentProfile> {
        self.draft
            .library
            .profiles
            .get(self.selected_environment_id.as_deref()?)
    }

    pub fn selected_celestial(&self) -> &feathrise_scene_content::CelestialLightingProfile {
        self.selected_environment()
            .map_or(&self.draft.celestial_lighting, |profile| {
                &profile.appearance.celestial_lighting
            })
    }

    pub fn selected_celestial_mut(
        &mut self,
    ) -> &mut feathrise_scene_content::CelestialLightingProfile {
        // 旧文件的基础天体参数给遗留场景使用。库套装修改只写选中的完整方案。
        if let Some(id) = self.selected_environment_id.as_deref()
            && let Some(profile) = self.draft.library.profiles_mut().get_mut(id)
        {
            &mut profile.appearance.celestial_lighting
        } else {
            &mut self.draft.celestial_lighting
        }
    }
}
