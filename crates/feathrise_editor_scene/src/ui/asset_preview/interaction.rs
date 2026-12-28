//! 场景树当前图元的预览与引用操作；只改变临时预览会话，不写作者数据。

use bevy::clipboard::Clipboard; // 显式复制按钮复用项目唯一系统剪贴板资源。
use bevy::prelude::*; // Interaction、Commands、AssetServer和ECS资源。

use super::resources::AssetPreviewNavigation; // 切换目标时恢复新对象的完整取景。
use super::subassets::{
    material_reference,  // 原材质/std完整引用。
    primitive_reference, // MeshN/PrimitiveN完整引用。
    scene_reference,     // 明确Scene0而非整个多Scene文件。
};
use super::types::*; // 按钮动作、模型会话和当前阶段。
use crate::resources::{SceneEditorNumericScrubMouseGuard, SceneEditorState}; // F12身份与统一鼠标门。
use crate::ui::asset_context_menu::helpers::copy_asset_text_status; // 与右键路径菜单共用真实剪贴板反馈。
use crate::ui::sidebars::{EditorRightSidebarTab, SceneEditorSidebarState}; // 隐藏资产页不接收旧按钮动作。

/// 场景与图元经预览按钮显式切换；材质行由草稿投影直接接入同一画布。
pub(super) fn inspected_target(
    selection: Option<&feathrise_editor_animation_model::request::GlbTreeSelection>,
    documents: Option<&super::DocumentState>,
    path: &str,
    state: &AssetPreviewState,
) -> Option<(AssetPreviewModelTarget, Option<usize>)> {
    if state.is_embedded() {
        return None; // 正文的当前档位不能被右栏旧目标替换。
    }
    match selection.zip(documents).and_then(|(tree, doc)| tree.properties_for(doc.asset_root(), path)) {
        Some(item) => match item.action? {
            feathrise_editor_animation_model::request::GlbTreeAction::Preview(target, material) => Some((target, material)),
            feathrise_editor_animation_model::request::GlbTreeAction::OpenClip => None,
        },
        None => (!state.sidebar_model_tools_hidden && state.external_preview.is_none() && state.model.is_some()
            && state.selected_path.as_deref() == Some(path)).then_some((AssetPreviewModelTarget::Scene0, None)),
    }
}

pub(super) fn primary_reference(source: &str, target: AssetPreviewModelTarget) -> String {
    match target {
        AssetPreviewModelTarget::Scene0 => scene_reference(source),
        AssetPreviewModelTarget::Primitive(id) => primitive_reference(source, id),
        AssetPreviewModelTarget::Material(index) => material_reference(source, Some(index)),
    }
}

pub(super) fn selected_material_reference(path: &str, target: AssetPreviewModelTarget, material: Option<usize>) -> Option<String> {
    matches!(target, AssetPreviewModelTarget::Primitive(_)).then(|| material_reference(path, material))
}

pub(super) use feathrise_editor_scene_model::preview::subassets::{show_scene0, show_primitive};

/// 子列表按钮只处理一次原按钮内释放的点击，导航工具按钮继续交给原系统。
#[allow(clippy::too_many_arguments)] // 显式列出F12身份、剪贴板、实体和鼠标门，避免隐藏全局副作用。
pub(super) fn handle_asset_preview_actions(
    buttons: Query<(&feathrise_editor_ui::EditorButtonClick, &AssetPreviewAction), Changed<feathrise_editor_ui::EditorButtonClick>>, // 固定按钮只在边沿执行。
    mut commands: Commands,                   // Scene0/primitive互斥实体回收。
    server: Res<AssetServer>,                 // 单体句柄只登记异步加载。
    mut clipboard: Option<ResMut<Clipboard>>, // 无剪贴板插件的测试环境仍可验证其他动作。
    mut editor: ResMut<SceneEditorState>,       // 当前选择身份和全局结果反馈。
    sidebar: Res<SceneEditorSidebarState>,      // 隐藏资产页拒绝旧Interaction。
    guard: Res<SceneEditorNumericScrubMouseGuard>, // 其他作者手势拥有鼠标时不切换预览。
    mut state: ResMut<AssetPreviewState>,     // 当前唯一预览会话。
    mut navigation: ResMut<AssetPreviewNavigation>, // 切目标重置观察状态。
    mut scene_roots: Query<&mut Visibility, With<AssetPreviewModelRoot>>, // 完整根显隐。
    central: (
        Option<ResMut<super::AssetPreviewWorkspace>>,
        Option<ResMut<feathrise_editor_core::PresetWorkspaceState>>,
    ),
    documents: Option<Res<super::DocumentState>>,
    selection: Option<Res<feathrise_editor_animation_model::request::GlbTreeSelection>>,
) {
    let (mut media, mut workspace) = central;
    // 中央子模型操作与画布使用同一文件身份，不依赖隐藏的资产页。
    let in_center = media.as_ref().zip(workspace.as_ref()).is_some_and(|(media, workspace)| {
        media.active(workspace.active_tab)
            && media.expanded.as_ref().is_some_and(|entry| {
                state.selected_path.as_deref() == Some(entry.path.as_str())
            })
    });
    let restoring = in_center && media.as_ref().is_some_and(|media| media.restore_view);
    let catalog_ready_after_failure = matches!(
        state.content,
        AssetPreviewContent::Model { phase: AssetPreviewPhase::Failed, .. }
    ) && state.model.as_ref().is_some_and(|model| model.catalog.phase == AssetPreviewCatalogPhase::Ready);
    if !editor.open
        || editor.close_requested
        || editor.pending_scene_transition.is_some()
        || (!in_center && sidebar.right != EditorRightSidebarTab::Assets)
        || (restoring && !catalog_ready_after_failure)
        || guard.blocked()
        || state.external_preview.is_some()
    // 装备预览保持完整模型身份，不切换成未绑定作者字段的primitive。
    // 角色预览禁止切到脱离骨架的primitive。
    {
        return; // 关闭、切换场景、换页或其他鼠标所有者优先。
    }
    let Some(path) = editor.selected_asset.as_deref() else { return };
    let Some((target, material)) = inspected_target(selection.as_deref(), documents.as_deref(), path, &state) else { return };
    for (interaction, action) in &buttons {
        if !interaction.is_clicked() {
            continue; // 悬停与按住只由表现系统改变颜色。
        }
        if matches!(action, AssetPreviewAction::CopyPrimaryReference | AssetPreviewAction::CopyMaterialReference)
            && documents.as_ref().is_some_and(|documents| documents.file_change_pending(path))
        {
            continue; // 整理回执采用前，旧地址可能已从磁盘移除。
        }
        let result = match *action {
            AssetPreviewAction::PreviewSelected if state.selected_path.as_deref() != Some(path)
                || media.as_deref().and_then(|media| super::workspace::idle_model_tab(media, &state)).is_some() => {
                let (Some(media), Some(workspace)) = (media.as_deref_mut(), workspace.as_deref_mut()) else { return };
                if let Err(error) = super::workspace::expand(media, workspace, path, &state, &navigation) {
                    editor.status = error;
                } else if let Some(entry) = media.expanded.as_mut() {
                    entry.target = target;
                    entry.framed = false;
                }
                return;
            }
            AssetPreviewAction::PreviewSelected => match target {
                AssetPreviewModelTarget::Scene0 => show_scene0(&mut commands, &mut state, &mut navigation, &mut scene_roots),
                AssetPreviewModelTarget::Primitive(id) => show_primitive(id, &mut commands, &server, &mut state, &mut navigation, &mut scene_roots),
                // 材质预览由真正的材质行选择驱动，按钮不单独创建第二个请求。
                AssetPreviewModelTarget::Material(_) => Ok(()),
            },
            AssetPreviewAction::CopyPrimaryReference => (|| {
                    let reference = primary_reference(path, target);
                    let Some(clipboard) = clipboard.as_mut() else {
                        return Err("系统剪贴板尚未就绪，请稍后重试".to_owned()); // 不伪报复制成功。
                    };
                    let description = if matches!(
                        target,
                        AssetPreviewModelTarget::Scene0
                    ) {
                        "Scene0引用" // 完整场景按钮的精确语义。
                    } else {
                        "网格引用" // 单体主引用的精确语义。
                    };
                    let status = copy_asset_text_status(description, &reference, |value| {
                        clipboard.set_text(value) // 用户明确点击后只写一次短文本。
                    });
                    state.status = status.clone(); // 画布下方与全局底栏同步真实结果。
                    Ok(())
                })(),
            AssetPreviewAction::CopyMaterialReference => selected_material_reference(path, target, material)
                .ok_or_else(|| "当前Scene0没有唯一材质；请先选择一个primitive".to_owned())
                .and_then(|reference| {
                    let Some(clipboard) = clipboard.as_mut() else {
                        return Err("系统剪贴板尚未就绪，请稍后重试".to_owned()); // 保留当前预览不变。
                    };
                    let status = copy_asset_text_status("材质引用", &reference, |value| {
                        clipboard.set_text(value) // 包含MaterialN/std或DefaultMaterial/std。
                    });
                    state.status = status.clone(); // 只改变临时反馈文字。
                    Ok(())
                }),
            AssetPreviewAction::ZoomOut
            | AssetPreviewAction::Reset
            | AssetPreviewAction::ZoomIn => continue, // 原导航系统独占缩放与重置语义。
        };
        if let Err(error) = result {
            state.status = error; // 失败不切换目标、不重试剪贴板。
        } else if matches!(action, AssetPreviewAction::PreviewSelected) {
            if restoring && let Some(media) = media.as_mut() {
                // 已采用的手动目标优先于失败的恢复请求，等待原加载链完成后按新目标取景。
                media.restore_view = false;
            }
            // 预览进度由 AssetPreviewStatusText 持续投影。复制到全局回执会让旧图元的加载路径留在材质球下方。
            break;
        }
        editor.status.clone_from(&state.status); // 明确的拒绝与剪贴板结果仍回显到底栏。
        break; // 单帧最多执行一个按钮，避免异常多Pressed组合重复平台写入。
    }
}

#[cfg(test)] // 引用生成与按钮目标切换回归不访问系统剪贴板。
#[path = "interaction_tests.rs"] // 测试夹具保持生产文件低于模块拆分阈值。
mod tests; // 覆盖Scene0/primitive完整引用和分页边界。
#[cfg(test)]
pub(super) use tests::{inspect_indexed_primitive, inspect_primitive};
