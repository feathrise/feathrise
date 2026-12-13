//! 当前场景摆放网格的边框、选择反馈与双击相机定位。

use bevy::camera::primitives::Aabb; // glTF primitive局部包围盒用于联合世界范围。
use bevy::gltf::GltfMeshName; // 精确选择按源网格名称复核。
use bevy::prelude::*; // ECS、Mesh3d、Transform、UI与Gizmo类型。
use feathrise_scene::{MeshLodInspection, ScenePlacementRuntimePhase, ScenePlacementRuntimeStatus};
use feathrise_scene::author_view::supports_selection_outline;
use crate::ui::theme as colors; // 铜金三维范围框沿用F12正式视觉语言。

use feathrise_editor_ui::localization::EditorLocale;
use crate::ui::gltf_browser::{asset_file_name, content::localized};
use super::super::{
    PlacementMeshResolution, PlacementSelectionFrame, PlacementWorldBounds,
    SelectedPlacementMeshIdentity, SelectedPlacementViewportState, placement_focus_extent,
    selected_placement_mesh_info, transformed_placement_bounds,
}; // 完整解析结果、稳定身份和纯数学由功能域根统一定义。
use crate::authoring::EditorAuthoringSession; // 当前草稿决定选择所属场景。
use crate::components::SceneEditorCamera;
use crate::resources::{SceneEditorState, SceneEditorViewportState}; // 双击只调整现有编辑相机会话态。
use crate::types::EditorTool; // 候选悬停仅在选择模式影响辅助表现。
use crate::ui::gltf_browser::EditorGltfBrowserState; // 读取右栏公开稳定网格选择。
use feathrise_author_tools::{AuthorTool, SelectionPreview};
use crate::viewport::tool_preview::AuthorToolFrame;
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
    materials: Res<Assets<StandardMaterial>>,
    (meshes, cameras, surface_materials, lod_inspection): (
        Res<Assets<Mesh>>,
        Query<(), With<SceneEditorCamera>>,
        Query<&MeshMaterial3d<StandardMaterial>>,
        Option<Res<MeshLodInspection>>,
    ),
    sources: Query<(
        Option<&GltfMeshName>, // 独立Primitive没有Scene0名称。
        &Mesh3d,
        &GlobalTransform,
        Option<&Aabb>,
        Option<&InheritedVisibility>,
    )>,
    locale: Option<Res<EditorLocale>>,
) {
    let previewing =
        editor.open && editor.tool == EditorTool::Inspect && candidates.hover.is_some() && !selection.explicit_focus_pending(); // 定位请求优先保持正式目标。
    let Some(info) = selected_placement_mesh_info(&editor, &browser, &session, &candidates, selection.explicit_focus_pending()) else {
        selection.outline_sources.clear();
        selection.outline_active = false;
        selection.feedback = None;
        selection.frame = None; // Gizmo下一帧不绘制旧范围。
        if !previewing {
            // 跨类型候选悬停保留原正式定位请求，退出后继续验证身份。
            selection.focus_request = None; // 离开选择上下文后不得迟到移动相机。
        }
        return;
    };

    let mut source_valid = selection.resolved_identity.as_ref() == Some(&info.identity)
        && selection.resolution == PlacementMeshResolution::Ready
        && !selection.source_entities.is_empty(); // 只有完整DFS原子发布的非空结果可支撑边框。
    let mut all_sources_visible = source_valid; // 精确网格只在全部部件当前可见时显示边框。
    let mut all_sources_have_aabb = source_valid; // 缺任一Aabb时仍可描投影外沿，但不伪造范围。
    let mut world_bounds: Option<PlacementWorldBounds> = None; // 第一项有效Aabb播种，后续固定最多64项联合。
    if source_valid {
        for &entity in &selection.source_entities {
            let Ok((name, _, global, aabb, inherited_visibility)) = sources.get(entity)
            else {
                source_valid = false; // 当前primitive缺少完整渲染组件时不发布部分边框。
                break;
            };
            if !info.identity.whole_instance
                && name.is_none_or(|name| name.0 != info.identity.mesh_name)
            {
                source_valid = false; // 实体复用或异常改名不能继承旧选择信用。
                break;
            }
            if inherited_visibility.is_some_and(|visibility| !visibility.get()) {
                if info.identity.whole_instance {
                    continue; // 整实例只联合当前可见部件，隐藏规划节点或LOD不遮蔽其他网格。
                }
                all_sources_visible = false; // 精确网格保留原完整可见门。
            }
            if let Some(aabb) = aabb {
                let bounds = transformed_placement_bounds(global, aabb); // 固定八角保留父级非均匀缩放和剪切。
                world_bounds = Some(world_bounds.map_or(bounds, |current| current.merge(bounds)));
            } else {
                all_sources_have_aabb = false; // 不读取Mesh顶点同步补算，明确暂不可定位。
            }
        }
    }
    let frame = (source_valid && all_sources_visible && all_sources_have_aabb)
        .then(|| world_bounds.map(|bounds| bounds.frame()))
        .flatten(); // 当前可见且所有Aabb齐备才发布取景范围。
    if selection.frame != frame {
        selection.frame = frame; // Gizmo和双击相机读取同一完整联合值。
    }

    // 模型LOD预览继续使用范围框，避免将选中轮廓与实际三角线叠画。
    let inspecting_lod = lod_inspection.is_some_and(|inspection| inspection.request.is_some());
    // 普通网格只提交可复用的真实表面。相机上唯一的描边清单由公共选择系统发布。
    let state = &mut *selection;
    state.outline_sources.clear();
    if source_valid && all_sources_visible && !inspecting_lod && cameras.single().is_ok()
        && !editor.close_requested && !editor.scene_transition_in_progress
    {
        for &entity in &state.source_entities {
            let Ok((_, mesh, _, _, visibility)) = sources.get(entity) else { continue; };
            if visibility.is_some_and(|visibility| !visibility.get()) { continue; }
            let supported = surface_materials.get(entity).ok()
                .and_then(|surface| materials.get(&surface.0))
                .zip(meshes.get(&mesh.0))
                .is_some_and(|(material, mesh)| supports_selection_outline(mesh, material));
            if !supported {
                state.outline_sources.clear();
                break; // 变形或裁切的模型沿用现有范围提示，避免只描出多部件对象的一部分。
            }
            state.outline_sources.push(entity);
        }
    }
    state.outline_active = !state.outline_sources.is_empty();

    let locale = locale.as_deref().copied().unwrap_or_default();
    let label = |zh, en| localized(locale, zh, en);
    let status = if !info.valid {
        label("引用无效，无法高亮", "Invalid reference, cannot highlight")
    } else if info.orphaned {
        label("源网格已删除，仅可清除旧绑定", "Source mesh removed, clear the old binding")
    } else {
        match &selection.resolution {
            PlacementMeshResolution::WaitingForRoot => label("等待当前活动实例", "Waiting for active instance"),
            PlacementMeshResolution::WaitingForWorld => label("实例加载中", "Loading instance"),
            PlacementMeshResolution::Resolving => label("正在解析网格", "Resolving mesh"),
            PlacementMeshResolution::Missing => label("实例中未找到", "Missing from instance"),
            PlacementMeshResolution::Invalid => label("引用无效，无法高亮", "Invalid reference, cannot highlight"),
            PlacementMeshResolution::Failed(_) => label("解析失败", "Resolution failed"),
            PlacementMeshResolution::Ready if !source_valid => label("图元渲染组件不完整", "Incomplete primitive components"),
            PlacementMeshResolution::Ready if !all_sources_visible => label("网格不可见", "Mesh hidden"),
            PlacementMeshResolution::Ready if frame.is_none() && !selection.outline_active =>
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


/// 投影轮廓未接管时绘制铜金范围框；工程视口继续通过现有协议接收选中对象。
pub(crate) fn draw_selected_placement_highlight_frame(
    editor: Res<SceneEditorState>,
    selection: Res<SelectedPlacementViewportState>,
    snapshot: Option<Res<crate::standalone::embedded_snapshot::EmbeddedSnapshotState>>,
    mut tools: ResMut<AuthorToolFrame>,
) {
    if !editor.open {
        return; // 关闭F12时不提交任何作者辅助线。
    }
    if selection.outline_active && !snapshot.is_some_and(|state| state.enabled) {
        return;
    }
    let Some(PlacementSelectionFrame { center, size }) = selection.frame else {
        return; // 等待、失败、不可见或缺Aabb时不伪造三维范围。
    };
    let Some(identity) = &selection.resolved_identity else { return; };
    let half = size.max(Vec3::splat(0.1)) * 0.5;
    // 范围复用原有完整解析缓存；只交换稳定身份和三个半轴，由所在视口生成完整框线。
    tools.push(AuthorTool::Selection(SelectionPreview {
        target: format!("placement:{}/{}/{}/{}", identity.scene_id.as_str(), identity.placement_id,
            identity.node_path.join("/"), identity.mesh_name),
        center: center.to_array(),
        half_axes: [(Vec3::X * half.x).to_array(), (Vec3::Y * half.y).to_array(), (Vec3::Z * half.z).to_array()],
        color: colors::TEXT_ACCENT.to_linear().to_f32_array(),
    }));
}

#[cfg(test)]
mod tests {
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
            .init_resource::<AuthorToolFrame>()
            .add_systems(Update, (sync_selected_placement_viewport, draw_selected_placement_highlight_frame).chain());

        app.world_mut().resource_mut::<EditorGltfBrowserState>().selected_placement_id = Some("角色".into());
        let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(Cuboid::default());
        let material = app.world_mut().resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial {
            base_color: Color::srgb(0.8, 0.2, 0.1),
            alpha_mode: AlphaMode::Blend,
            ..default()
        });
        let parent = app.world_mut().spawn(Transform::default()).id();
        let source = app.world_mut().spawn((
            Mesh3d(mesh),
            MeshMaterial3d(material.clone()),
            ChildOf(parent),
            InheritedVisibility::VISIBLE,
            Aabb::from_min_max(Vec3::splat(-0.5), Vec3::splat(0.5)),
        )).id();
        app.insert_resource(SelectedPlacementViewportState {
            resolved_identity: Some(SelectedPlacementMeshIdentity {
                scene_id: draft.scene_id.clone(), placement_id: "角色".into(), whole_instance: true,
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
        let frame = app.world().resource::<AuthorToolFrame>();
        assert!(matches!(
            frame.preview.items.as_slice(),
            [AuthorTool::Selection(border)] if border.color == colors::TEXT_ACCENT.to_linear().to_f32_array()
        ), "场景背景继续提交铜金边框");
    }
}
