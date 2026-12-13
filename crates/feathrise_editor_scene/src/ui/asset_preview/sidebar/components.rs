//! 资产页固定文本、文件路径行及带选择身份的显式复制按钮。

use super::types::SidebarField;
use bevy::prelude::*;

#[derive(Component, Clone, Copy, Default)]
pub(super) struct AssetSidebarText(pub(super) SidebarField);

#[derive(Component, Clone, Copy, Default)]
pub(super) struct AssetSidebarPathRow;

/// 文件切换后旧按下不能复制新文件；反馈只属于按钮绑定的同一路径。
#[derive(Component, Clone, Default)]
pub(super) struct AssetSidebarCopyPath {
    pub(super) path: Option<String>,
    pub(super) feedback: String,
}

/// 文件级属性只在树根或工程文件被选中时出现，内部对象使用自己的检查器。
#[derive(Component, Clone, Copy, Default)]
pub(super) struct AssetFileProperties;

/// 切换目标时只挂载该对象的字段行，通常三到五行。
#[derive(Component, Clone, Copy, Default)]
pub(super) struct AssetItemFields;

#[derive(Component, Clone, Copy)]
pub(super) struct ItemValue(pub(super) Option<LocalField>);

#[derive(Clone, Copy)]
pub(super) enum LocalField { Position, Rotation, Scale, Matrix }

impl LocalField {
    pub(super) fn label(self) -> &'static str {
        match self { Self::Position => "位置", Self::Rotation => "旋转 XYZW", Self::Scale => "缩放", Self::Matrix => "局部矩阵" }
    }

    pub(super) fn text(self, value: feathrise_editor_animation_model::request::GlbNodeTransform) -> Option<String> {
        use feathrise_editor_animation_model::request::GlbNodeTransform::{Matrix, Trs};
        let xyz = |v: Vec3| format!("{:.3}   {:.3}   {:.3}", v.x, v.y, v.z);
        Some(match (self, value) {
            (Self::Position, Trs(t)) => xyz(t.translation),
            (Self::Rotation, Trs(t)) => {
                let q = t.rotation;
                format!("{:.3}   {:.3}   {:.3}   {:.3}", q.x, q.y, q.z, q.w)
            }
            (Self::Scale, Trs(t)) => xyz(t.scale),
            (Self::Matrix, Matrix(m)) => format!("{m:?}"),
            _ => return None,
        })
    }
}

/// 场景中的可编辑网格在原变换控件之后借用同一个来源信息区，离开后归还文件页。
#[derive(Component, Clone, Copy, Default)]
pub(super) struct AssetItemSummary;

#[derive(Component, Clone, Copy, Default)]
pub(super) struct AssetSummaryHome;

#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub(in crate::ui::asset_preview) enum GlbInspectorToggle { More, FileInfo, ObjectInfo, CollisionLod }

#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub(in crate::ui::asset_preview) enum GlbInspectorGroup { More, FileInfo, ObjectInfo, CollisionLod, Overrides }

#[derive(Component, Clone, Copy)]
pub(super) struct GlbInspectorArrow(pub(super) GlbInspectorToggle);

/// 详情和复制按钮由文件属性与独立 GLB 共用，切换布局时保留原绑定。
#[derive(Component, Clone, Copy, Default)]
pub(super) struct AssetFileInfoHome;

#[derive(Component, Clone, Copy, Default)]
pub(super) struct AssetFileInfoContent;
