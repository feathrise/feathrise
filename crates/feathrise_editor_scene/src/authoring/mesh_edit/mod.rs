//! 单个作者网格的动态点、边、面编辑；密集候选在后台准备，确认时采用完整记录。
//!
//! 【需求设计】Tab切对象/编辑模式，1/2/3选择元素；原竖栏承接G/R/S与XYZ约束，B框选及拓扑操作共用会话。
//! 所有建模手势独立预览，经画面和文档身份核验，确认后只增加一条撤销。

#[cfg(feature = "validation")]
pub(crate) mod character_validation;

mod mesh_geometry; // 对接公共工作网格，空气墙只在草稿写回时量化。
mod morph; // 形态键沿用原生网格的选区和文件事务。
mod surface; // 所选三角 UV 与材质使用完整文档事务，允许拆分图元和新增图片。
mod material_nodes;
pub(crate) use material_nodes::{NodeAction, NodeKind};
mod paint; // 画布笔触由工作网格拾取，按原面角 UV 修改当前图元的基础色贴图。
mod uv_preview; // 选面的 UV 线框及单位方格只在后台重绘。
mod uv_input;
mod native_source; // 原生 GLB 与场景复用工作网格，仅数据读取和事务提交按来源适配。
#[cfg(test)]
mod transform_math; // 覆盖场景、动画与网格共用手柄的世界变换、逆算和拾取。
mod input;
mod preview;
mod origin;
mod objects; // 标记第二网格，在当前文档完成分离、合并或布尔运算。
mod render;
mod resources;
use feathrise_editor_mesh_model::selection;
#[cfg(test)]
mod selection_tests;
use feathrise_editor_scene_model::mesh_session::selection_geometry;
use feathrise_editor_mesh_model::quality;
#[cfg(test)]
#[path = "modifiers/tests.rs"]
mod modifiers;
pub(crate) use quality::Issue as MeshIssue;
pub(crate) use types::ModifierAction;
use feathrise_editor_scene_model::mesh_session::jobs;
mod types;
#[cfg(feature = "validation")]
pub(crate) mod validation_pick; // 验收目标按帧预算发现，实际选择仍走公共拾取与窗口输入。

pub(crate) use resources::MeshEditState;
#[cfg(feature = "validation")]
pub(crate) use render::VertexWireSample;
#[cfg(any(test, feature = "validation"))]
pub(crate) use resources::ValidationMesh;
pub(crate) use morph::MorphSource;
pub(crate) use native_source::{NativeSurfaceCandidate, SceneNativeEntry};
#[cfg(test)]
pub(in crate::authoring) use native_source::main_scene_source;
pub(in crate::authoring) use preview::{EditWorld, sync_companion};
#[cfg(any(test, feature = "validation"))]
pub(crate) use types::SculptTip;
pub(crate) use types::SculptAction;
pub(crate) use types::{MeshEditAction, MeshElementKind, ShapeEdit, MeshSurfaceAction};
pub(crate) use surface::SWATCHES;
pub(crate) use types::{PaintAction, UvAction, UvCheck, UvMode};
pub(crate) use uv_preview::MeshUvPreview;

use bevy::prelude::*;

/// 统一 UI 请求、元素快捷键和手势必须先于普通对象输入及公共鼠标门收口。
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct MeshEditInput;

pub(crate) fn install(app: &mut App) {
    app.init_resource::<MeshEditState>()
        .add_systems(Update, input::sample.pipe(input::handle_input)
            .in_set(MeshEditInput)
            .in_set(crate::SceneEditorSystemSet::Input)
            .after(feathrise_editor_ui::EditorUiSystemSet::NumericInput)
            .before(crate::viewport::placement_move::handle_placement_move)
            .before(crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard));
    render::install(app);
    app.add_systems(PostUpdate, uv_preview::sync);
}

#[cfg(test)]
mod ui_fixtures;
#[cfg(test)]
mod gpu_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod rest_morph_tests;
