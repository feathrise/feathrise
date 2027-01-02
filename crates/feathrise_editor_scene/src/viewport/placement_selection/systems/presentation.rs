//! 当前场景摆放网格的边框、选择反馈与双击相机定位。

use bevy::prelude::*; // ECS、Mesh3d、Transform、UI与Gizmo类型。
use feathrise_scene::{MeshLodInspection, ScenePlacementRuntimePhase, ScenePlacementRuntimeStatus};

use feathrise_editor_ui::localization::EditorLocale;
use feathrise_editor_animation_model::preview::PreviewRuntime;
use crate::ui::gltf_browser::{asset_file_name, content::localized};
use super::super::{
    PlacementMeshResolution,
    SelectedPlacementMeshIdentity, SelectedPlacementViewportState, placement_focus_extent,
    selected_placement_mesh_info,
}; // 完整解析结果、稳定身份和纯数学由功能域根统一定义。
use crate::authoring::EditorAuthoringSession; // 当前草稿决定选择所属场景。
use crate::resources::{SceneEditorState, SceneEditorViewportState}; // 双击只调整现有编辑相机会话态。
use crate::types::EditorTool; // 候选悬停仅在选择模式影响辅助表现。
use crate::ui::gltf_browser::EditorGltfBrowserState; // 读取右栏公开稳定网格选择。
use crate::ui::asset_preview::{animation::AnimatedPlacement, gltf_tree::TreeView};
use crate::viewport::selection_outline::{SelectionMeshes, Unavailable};
use crate::viewport::content_selection::LayerCandidateState; // 预览身份来自统一候选，不回写Outliner。

/// 当前正式批次是否已经结束构建；作者预览不依赖全图正式采用状态。
fn placement_generation_settled(
    identity: &SelectedPlacementMeshIdentity,
    author_preview: bool,
    runtime: &ScenePlacementRuntimeStatus,
) -> bool {
    author_preview
        || runtime.scene_id.as_ref() != Some(&identity.scene_id)
        || matches!(
            runtime.phase,
            ScenePlacementRuntimePhase::Ready | ScenePlacementRuntimePhase::Failed
        ) // 没有当前场景状态时，唯一活动根本身就是可采用的完整空间证据。
}

/// 只认当前场景实例已发布的动画表面。沿用描边预算，图元缺失、换代或被重挂时不展示半个节点。
fn animated_surfaces<'a>(
    identity: &SelectedPlacementMeshIdentity, browser: &EditorGltfBrowserState, tree: &TreeView,
    animation: &'a AnimatedPlacement, runtime: &PreviewRuntime,
    surfaces: &feathrise_editor_animation_model::surface::SurfaceIdentity,
) -> Option<impl Iterator<Item = Entity> + 'a> {
    let target = tree.media.as_ref()?.scene_animation.as_ref()?;
    if target.scene != identity.scene_id || target.instance != identity.placement_id
        || tree.workspace.as_ref()?.active_tab != feathrise_editor_core::PresetWorkspaceTab::Scene
    { return None; }
    let bank = animation.displayed_bank(target.root)?;
    let editor = tree.animation.as_ref()?;
    let preview = tree.preview.as_ref()?;
    let binding = tree.binding.as_ref()?;
    if binding.identity.as_ref()?.embedded_generation != Some(preview.model.as_ref()?.generation)
        || !runtime.model_pose_published(editor, preview, binding) { return None; }
    let (node, count) = browser.animated_node_outline(target, editor)?;
    if !(1..=super::super::MAX_SELECTED_PRIMITIVES).contains(&count) { return None; }
    let owner = bank.nodes.get(&node)?;
    let entries = bank.primitives.range((node, 0)..=(node, usize::MAX));
    let indices = entries.clone().map(|(&(_, index), &entity)| {
        let source = surfaces.resolve(entity)?;
        (source.node == *owner && source.node_index == node && source.index == index).then_some(index)
    });
    indices.eq((0..count).map(Some)).then_some(entries.map(|(_, &entity)| entity))
}

/// 选择诊断移入底栏，与取景请求共用同一份解析结论。路径和源 ID 在检查器查看。
#[allow(clippy::too_many_arguments)]
pub(crate) fn sync_selected_placement_viewport(
    mut editor: ResMut<SceneEditorState>,
    browser: Res<EditorGltfBrowserState>,
    candidates: Res<LayerCandidateState>, // 选择表现与解析阶段使用同一个候选身份。
    session: Res<EditorAuthoringSession>,
    runtime: Res<ScenePlacementRuntimeStatus>,
    mut selection: ResMut<SelectedPlacementViewportState>,
    viewport: Option<ResMut<SceneEditorViewportState>>,
    meshes: SelectionMeshes,
    animation: AnimatedPlacement,
    tree: TreeView,
    pose: Option<Res<PreviewRuntime>>,
    surfaces: feathrise_editor_animation_model::surface::SurfaceIdentity,
    lod_inspection: Option<Res<MeshLodInspection>>,
    locale: Option<Res<EditorLocale>>,
) {
    let previewing =
        editor.open && editor.tool == EditorTool::Inspect && candidates.hover.is_some() && !selection.explicit_focus_pending(); // 定位请求优先保持正式目标。
    let Some(info) = selected_placement_mesh_info(&editor, &browser, &session, &candidates, selection.explicit_focus_pending()) else {
        selection.outline_sources.clear();
        selection.feedback = None;
        selection.frame = None; // Gizmo下一帧不绘制旧范围。
        if !previewing {
            // 跨类型候选悬停保留原正式定位请求，退出后继续验证身份。
            selection.focus_request = None; // 离开选择上下文后不得迟到移动相机。
        }
        return;
    };

    let locale = locale.as_deref().copied().unwrap_or_default();
    let label = |zh, en| localized(locale, zh, en);
    // 选中的是单个关节，由共用骨架和手柄指示。不能给角色整件描边或检查已隐藏的原模型。
    if info.identity.whole_instance && !selection.explicit_focus_pending()
        && let Some(joint) = animation.selected_joint(&info.identity.scene_id, &info.identity.placement_id)
    {
        selection.outline_sources.clear();
        selection.frame = None;
        selection.feedback = Some(format!("{} · {joint}", label("已选骨骼", "Joint selected")));
        return;
    }

    // 取景回执与实际高亮共享同一次可见表面检查。LOD 检查时只画范围，避免叠在三角线上。
    let state = &mut *selection;
    state.outline_sources.clear();
    let frame_only = lod_inspection.is_some_and(|inspection| inspection.request.is_some());
    let result = if info.valid && state.resolved_identity.as_ref() == Some(&info.identity)
        && state.resolution == PlacementMeshResolution::Ready && !state.source_entities.is_empty()
    {
        // 原图元仍是作者事务的身份。只有高亮和取景按节点、图元号换用当前帧的可见表面。
        let bank = state.root_entity.and_then(|root| animation.displayed_bank(root));
        let visible = state.source_entities.iter().map(|&entity| {
            bank.and_then(|bank| {
                let source = surfaces.resolve(entity)?;
                bank.primitives.get(&(source.node_index, source.index)).copied()
            }).unwrap_or(entity)
        });
        meshes.project(
            visible,
            (!info.identity.whole_instance).then_some(info.identity.mesh_name.as_str()),
            frame_only,
            &mut state.outline_sources,
        )
    } else if !info.valid && !previewing && state.resolution == PlacementMeshResolution::Invalid
        && state.resolved_identity.as_ref() == Some(&info.identity)
        && let Some(pose) = pose.as_deref()
        && let Some(visible) = animated_surfaces(&info.identity, &browser, &tree, &animation, pose, &surfaces)
    {
        // 只发布轮廓或包围框，不能把动画替身写进场景的原图元、定位或编辑凭据。
        meshes.project(visible, Some(&info.identity.mesh_name), frame_only, &mut state.outline_sources)
    } else { Err(Unavailable::Invalid) };
    let frame = result.ok().flatten();
    state.frame = frame;

    let status = if !info.valid && (frame.is_some() || !state.outline_sources.is_empty()) {
        label("已高亮", "Highlighted")
    } else if !info.valid {
        label("引用无效，无法高亮", "Invalid reference, cannot highlight")
    } else {
        match &selection.resolution {
            PlacementMeshResolution::WaitingForRoot => label("等待当前活动实例", "Waiting for active instance"),
            PlacementMeshResolution::WaitingForWorld => label("实例加载中", "Loading instance"),
            PlacementMeshResolution::Resolving => label("正在解析网格", "Resolving mesh"),
            PlacementMeshResolution::Missing => label("实例中未找到", "Missing from instance"),
            PlacementMeshResolution::Invalid => label("引用无效，无法高亮", "Invalid reference, cannot highlight"),
            PlacementMeshResolution::Failed(_) => label("解析失败", "Resolution failed"),
            PlacementMeshResolution::ReadyWithoutOutline(_) =>
                label("图元超过高亮缓存上限，未显示轮廓", "Too many primitives to outline"),
            PlacementMeshResolution::Ready if matches!(result, Err(Unavailable::Invalid)) => label("图元渲染组件不完整", "Incomplete primitive components"),
            PlacementMeshResolution::Ready if matches!(result, Err(Unavailable::Hidden)) => label("网格不可见", "Mesh hidden"),
            PlacementMeshResolution::Ready if frame.is_none() && selection.outline_sources.is_empty() =>
                label("不可见或缺少包围盒，暂不可高亮和定位", "Hidden or missing bounds, cannot highlight or frame"),
            PlacementMeshResolution::Ready if frame.is_none() => label("已描边，缺少包围盒暂不可定位", "Outlined, missing bounds for framing"),
            PlacementMeshResolution::Ready if info.identity.whole_instance => label("已高亮", "Highlighted"),
            PlacementMeshResolution::Ready if selection.source_is_author_preview =>
                label("作者预览 · 双击树行定位", "Preview · Double-click tree row to frame"),
            PlacementMeshResolution::Ready if runtime.scene_id.as_ref() == Some(&info.identity.scene_id)
                && runtime.phase == ScenePlacementRuntimePhase::Failed =>
                label("更新失败，正高亮上一完整版本 · 双击定位", "Update failed, previous version highlighted · Double-click to frame"),
            PlacementMeshResolution::Ready if runtime.scene_id.as_ref() == Some(&info.identity.scene_id)
                && matches!(runtime.phase, ScenePlacementRuntimePhase::Waiting | ScenePlacementRuntimePhase::Building) =>
                label("更新中，正高亮上一完整版本", "Updating, previous version highlighted"),
            PlacementMeshResolution::Ready => label("双击树行定位", "Double-click tree row to frame"),
        }
    };
    let record = browser.placement_record_index(&info.identity.placement_id, session.placement_structure_revision)
        .and_then(|index| session.draft.as_ref()?.placements.placements.get(index))
        .filter(|record| record.id == info.identity.placement_id);
    let mut feedback = if previewing { label("预览", "Preview") }
        else if info.identity.whole_instance { label("已选摆放", "Placement selected") }
        else if browser.transform_source_node().is_some() { label("已选源节点", "Source node selected") }
        else { label("已选网格", "Mesh selected") }.to_owned();
    let name = if info.identity.whole_instance { record.map(|record| record.editor.name.as_str()) }
        else { info.identity.node_path.last().map(String::as_str).or(Some(info.identity.mesh_name.as_str())) };
    let file = record.map(|record| asset_file_name(&record.asset_path));
    for part in [file, name, Some(status)].into_iter().flatten().filter(|part| !part.is_empty()) {
        feedback.push_str(" · ");
        feedback.push_str(part);
    }
    if let PlacementMeshResolution::Failed(detail) = &selection.resolution {
        feedback.push_str(" · ");
        feedback.push_str(detail);
    }
    selection.feedback = Some(feedback);

    if previewing || selection.focus_request.as_ref() != Some(&info.identity) {
        // 悬停期间即使身份相同也不消费双击定位请求。
        return; // 普通单击只高亮和显示身份，绝不自动移动作者相机。
    }
    if !placement_generation_settled(&info.identity, selection.source_is_author_preview, &runtime) {
        return; // 双击发生在正式批次构建中时等待新活动根，不定位旧版本。
    }
    // 整件摆放没有单个网格名。聚焦回执沿用底栏的名称，未命名时仍显示文件。
    let target = name.filter(|name| !name.is_empty()).or(file).unwrap_or_else(|| label("所选对象", "Selection"));
    match (selection.resolution.clone(), frame, viewport) {
        (PlacementMeshResolution::Ready, Some(frame), Some(mut viewport)) => {
            viewport.center = frame.center; // 保留当前透视、顶、前或侧视图，只移动观察中心。
            viewport.extent = placement_focus_extent(frame).max(crate::viewport::camera_math::framing_extent(
                frame.size * 0.5, viewport.yaw, viewport.pitch, viewport.render_size, editor.orthographic)); // 窄视口也容纳完整范围。
            selection.focus_request = None; // 成功采用后不在后续帧重复抢回用户相机。
            editor.status = if selection.source_is_author_preview {
                format!("{} · {target}", label("已定位作者预览", "Framed preview"))
            } else if runtime.scene_id.as_ref() == Some(&info.identity.scene_id)
                && runtime.phase == ScenePlacementRuntimePhase::Failed
            {
                format!("{} · {target}", label("更新失败，已定位上一完整版本", "Update failed, framed previous version"))
            } else {
                format!("{} · {target}", label("已定位", "Framed"))
            };
        }
        (PlacementMeshResolution::Ready, None, _) => {
            selection.focus_request = None; // 终局缺范围时结束请求，避免永久等待。
            editor.status = format!("{target} · {}", label("不可见或缺少包围盒，暂不能定位", "Hidden or missing bounds, cannot frame"));
        }
        (PlacementMeshResolution::ReadyWithoutOutline(_), _, _) => {
            selection.focus_request = None;
            editor.status = format!("{target} · {status}");
        }
        (PlacementMeshResolution::Missing, _, _) => {
            selection.focus_request = None;
            editor.status = format!("{target} · {}", label("在当前实例中未找到，无法定位", "Missing from current instance, cannot frame"));
        }
        (PlacementMeshResolution::Invalid, _, _) => {
            selection.focus_request = None;
            editor.status = "当前场景网格引用无效，无法定位".to_owned();
        }
        (PlacementMeshResolution::Failed(detail), _, _) => {
            selection.focus_request = None;
            editor.status = format!("场景网格解析失败，无法定位：{detail}");
        }
        _ => {} // 根、World或固定预算解析仍在推进时保留本次定位请求。
    }
}


#[cfg(test)]
mod tests {
    use bevy::camera::primitives::Aabb;
    use crate::viewport::{selection_outline, tool_preview::AuthorToolFrame};
    use feathrise_author_tools::AuthorTool;
    use bevy::ecs::system::{IntoSystem, System}; // 初始化生产系统即可触发Bevy查询访问冲突校验。

    use super::*; // 回归直接锁定完整系统参数组合。

    #[test] // 生产查询初始化必须保证源网格和UI徽标的组件借用合法。
    fn viewport_sync_system_initializes_without_visibility_conflicts() {
        let mut world = World::new(); // 最小World足以初始化全部SystemParam查询状态。
        let mut system = IntoSystem::into_system(sync_selected_placement_viewport); // 使用真实生产系统锁定过滤组合。
        system.initialize(&mut world); // 若互斥过滤退化，Bevy会在本行以B0001终止测试。
    }

    #[test]
    fn placement_selection_draws_border_without_surface_overlay() {
        let draft = crate::authoring::test_heightfield_draft(vec![0; 121].into());
        let mut app = App::new();
        app.insert_resource(SceneEditorState { open: true, tool: EditorTool::Inspect, ..default() })
            .init_resource::<EditorGltfBrowserState>()
            .init_resource::<LayerCandidateState>()
            .init_resource::<ScenePlacementRuntimeStatus>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<Assets<Mesh>>()
            .add_systems(Update, sync_selected_placement_viewport);

        app.world_mut().resource_mut::<EditorGltfBrowserState>().selected_placement_id = Some("角色".into());
        let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(Cuboid::default());
        let material = app.world_mut().resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial {
            base_color: Color::srgb(0.8, 0.2, 0.1),
            alpha_mode: AlphaMode::Blend,
            ..default()
        });
        let scene = draft.scene_id.clone();
        let parent = app.world_mut().spawn(Transform::default()).id();
        let source = app.world_mut().spawn((
            Mesh3d(mesh.clone()),
            MeshMaterial3d(material.clone()),
            ChildOf(parent),
            InheritedVisibility::VISIBLE,
            Aabb::from_min_max(Vec3::new(-0.5, -0.5, 0.0), Vec3::new(0.5, 0.5, 0.0)),
        )).id();
        app.insert_resource(SelectedPlacementViewportState {
            resolved_identity: Some(SelectedPlacementMeshIdentity {
                scene_id: draft.scene_id.clone(), placement_id: "角色".into(), whole_instance: true,
                unnamed_mesh: None,
                node_path: Vec::new(), mesh_name: String::new(),
            }),
            resolution: PlacementMeshResolution::Ready,
            source_entities: vec![source],
            ..default()
        })
        .insert_resource(EditorAuthoringSession { draft: Some(draft), ..default() });
        app.update();

        let mut mesh_entities = app.world_mut().query::<&Mesh3d>();
        assert_eq!(mesh_entities.iter(app.world()).count(), 1, "选中时不能复制任何网格用于面填充");
        assert_eq!(app.world().get::<MeshMaterial3d<StandardMaterial>>(source).unwrap().0, material);
        let mut frame = AuthorToolFrame::default();
        let selection = app.world().resource::<SelectedPlacementViewportState>();
        let color = selection_outline::selection_color(None);
        assert!(selection_outline::present(
            &selection.outline_sources, selection.frame, color, false, &mut frame, String::new,
        ).is_none());
        assert!(matches!(
            frame.preview.items.as_slice(),
            [AuthorTool::Selection(border)] if border.color == color.to_f32_array() && border.half_axes[2] == [0.0; 3]
        ), "无法描边的平面只画实际范围，不能挤出两层选中框");

        // 动画切换可见表面时，取景使用实际移动后的姿态，写入身份仍是原图元。
        use feathrise_editor_animation_model::{
            media::{AssetPreviewState, AssetPreviewWorkspace, SceneAnimationTarget},
            preview::PreviewRuntime, resources::{AnimationEditorState, BindingState},
            types::{BindingIdentity, EmbeddedNodeIndex, EmbeddedPrimitive},
        };
        app.world_mut().entity_mut(parent).insert(EmbeddedNodeIndex(2));
        app.world_mut().entity_mut(source).insert((InheritedVisibility::HIDDEN,
            EmbeddedPrimitive { index: 1, material: None, inverted: false }));
        let moved = app.world_mut().spawn((Mesh3d(mesh), MeshMaterial3d(material),
            GlobalTransform::from_translation(Vec3::X * 4.), InheritedVisibility::VISIBLE,
            Aabb::from_min_max(Vec3::splat(-0.5), Vec3::splat(0.5)))).id();
        app.world_mut().resource_mut::<SelectedPlacementViewportState>().root_entity = Some(parent);
        let animation = AnimationEditorState::default();
        let mut binding = BindingState { active: true, identity: Some(BindingIdentity {
            source: "actor.glb".into(), revision: animation.source_revision(), request: 0, model: "actor.glb".into(),
            retarget: false, target: None, embedded_generation: Some(1),
        }), ..default() };
        binding.banks[1].primitives.insert((2, 1), moved);
        app.insert_resource(animation).insert_resource(binding)
            .insert_resource(PreviewRuntime { front: 1, ..default() })
            .insert_resource(AssetPreviewState { selected_tab: Some(3), ..default() })
            .insert_resource(AssetPreviewWorkspace { scene_animation: Some(SceneAnimationTarget {
                id: 3, scene, path: "actor.glb".into(), asset_root: default(), instance: "角色".into(),
                index: 0, root: parent, world: Mat4::IDENTITY, layer: 0, model_tool: false,
            }), ..default() });
        app.update();
        let selection = app.world().resource::<SelectedPlacementViewportState>();
        assert_eq!(selection.source_entities, [source]);
        assert_eq!(selection.frame.unwrap().center, Vec3::X * 4.);
        app.world_mut().resource_mut::<AssetPreviewState>().selected_tab = Some(4);
        app.update();
        assert!(app.world().resource::<SelectedPlacementViewportState>().frame.is_none());
    }
}
