//! 当前场景摆放网格的边框、身份徽标与双击相机定位。

use bevy::camera::primitives::Aabb; // glTF primitive局部包围盒用于联合世界范围。
use bevy::gltf::GltfMeshName; // 精确选择按源网格名称复核。
use bevy::prelude::*; // ECS、Mesh3d、Transform、UI与Gizmo类型。
use feathrise_scene::{MeshLodInspection, ScenePlacementRuntimePhase, ScenePlacementRuntimeStatus};
use feathrise_scene::author_view::{SelectionOutline, supports_selection_outline};
use crate::ui::theme as colors; // 铜金三维范围框沿用F12正式视觉语言。

use super::super::ui::sync_badge; // UI固定节点由独立模块增量同步。
use super::super::{
    PlacementMeshResolution, PlacementSelectionFrame, PlacementWorldBounds,
    SelectedPlacementMeshIdentity, SelectedPlacementViewportState, placement_focus_extent,
    selected_placement_mesh_info, transformed_placement_bounds,
}; // 完整解析结果、稳定身份和纯数学由功能域根统一定义。
use crate::authoring::EditorAuthoringSession; // 当前草稿决定选择所属场景。
use crate::components::{
    SceneEditorCamera, SceneEditorSelectedPlacementBadge, SceneEditorSelectedPlacementBadgeText,
};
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

/// 生成紧凑但可精确核对的实例、对象路径与网格名身份前缀。
fn placement_badge_prefix(identity: &SelectedPlacementMeshIdentity, previewing: bool) -> String {
    if identity.whole_instance {
        return format!(
            "{}资产：{} · 整实例",
            if previewing { "预览" } else { "已选" },
            identity.placement_id
        ); // 不能把整实例冒充空路径网格。
    }
    let path = if identity.node_path.is_empty() {
        "[空路径]".to_owned() // 无效行也必须可见诊断，不能静默隐藏身份缺口。
    } else {
        identity.node_path.join("/")
    };
    format!(
        "{}场景：{} / {} / {}",
        if previewing { "预览" } else { "已选" },
        identity.placement_id,
        path,
        identity.mesh_name // 预览不冒充正式选择。
    )
}

/// 同步摆放网格的边框与中央徽标，并在双击请求就绪后调整现有编辑相机。
#[allow(clippy::too_many_arguments)]
pub(crate) fn sync_selected_placement_viewport(
    mut commands: Commands,
    mut editor: ResMut<SceneEditorState>,
    browser: Res<EditorGltfBrowserState>,
    candidates: Res<LayerCandidateState>, // 选择表现与解析阶段使用同一个候选身份。
    session: Res<EditorAuthoringSession>,
    runtime: Res<ScenePlacementRuntimeStatus>,
    mut selection: ResMut<SelectedPlacementViewportState>,
    viewport: Option<ResMut<SceneEditorViewportState>>,
    materials: Res<Assets<StandardMaterial>>,
    (meshes, shading, cameras, surface_materials, lod_inspection): (
        Res<Assets<Mesh>>,
        Option<Res<crate::viewport::shading::ShadingState>>,
        Query<(Entity, Option<&SelectionOutline>), With<SceneEditorCamera>>,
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
    mut badges: Query<&mut Visibility, With<SceneEditorSelectedPlacementBadge>>,
    mut badge_texts: Query<&mut Text, With<SceneEditorSelectedPlacementBadgeText>>,
) {
    let previewing =
        editor.open && editor.tool == EditorTool::Inspect && candidates.hover.is_some() && !selection.explicit_focus_pending(); // 定位请求优先保持正式目标。
    let Some(info) = selected_placement_mesh_info(&editor, &browser, &session, &candidates, selection.explicit_focus_pending()) else {
        sync_selection_outline(&mut commands, &cameras, None);
        selection.outline_active = false;
        sync_badge(false, None, &mut selection, &mut badges, &mut badge_texts); // 中央徽标同步隐藏。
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
    // 工作背景的静态不透明网格沿实际投影描边，其余情况沿用铜金范围框。两种边框都保留对象原有表面着色。
    let outline = (source_valid && all_sources_visible && !inspecting_lod
        && !editor.close_requested && !editor.scene_transition_in_progress
        && shading.is_some_and(|shading| shading.uses_work_background()))
        .then(|| {
            let mut visible = Vec::with_capacity(selection.source_entities.len());
            for &entity in &selection.source_entities {
                let (_, mesh, _, _, inherited_visibility) = sources.get(entity).ok()?;
                if inherited_visibility.is_some_and(|visibility| !visibility.get()) { continue; }
                let material = materials.get(&surface_materials.get(entity).ok()?.0)?;
                if !supports_selection_outline(meshes.get(&mesh.0)?, material) { return None; }
                visible.push(entity);
            }
            (!visible.is_empty()).then(|| SelectionOutline::new(visible))
        })
        .flatten();
    selection.outline_active = outline.is_some() && cameras.single().is_ok();
    sync_selection_outline(&mut commands, &cameras, outline);

    let prefix = placement_badge_prefix(&info.identity, previewing); // 明确区分临时预览与正式选择。
    let badge_text = if !info.valid {
        format!("{prefix} · 引用无效，无法高亮") // 浏览器歧义、缺名或截断必须明确失败。
    } else if info.orphaned {
        format!("{prefix} · GLB中已不存在，仅可清除旧绑定") // 失效水绑定不冒充可见网格。
    } else {
        match &selection.resolution {
            PlacementMeshResolution::WaitingForRoot => {
                format!("{prefix} · 等待当前活动实例")
            }
            PlacementMeshResolution::WaitingForWorld => {
                format!("{prefix} · World实例加载中")
            }
            PlacementMeshResolution::Resolving => {
                format!("{prefix} · 正在解析精确网格")
            }
            PlacementMeshResolution::Missing => {
                format!("{prefix} · 当前完整实例中未找到")
            }
            PlacementMeshResolution::Invalid => {
                format!("{prefix} · 引用无效，无法高亮")
            }
            PlacementMeshResolution::Failed(detail) => {
                format!("{prefix} · 解析失败：{detail}")
            }
            PlacementMeshResolution::Ready if !source_valid => {
                format!("{prefix} · primitive渲染组件不完整")
            }
            PlacementMeshResolution::Ready if !all_sources_visible => {
                format!("{prefix} · 当前活动实例网格不可见")
            }
            PlacementMeshResolution::Ready if frame.is_none() && !selection.outline_active => {
                format!("{prefix} · 当前网格不可见或缺少Aabb，暂不可高亮和定位")
            }
            PlacementMeshResolution::Ready if frame.is_none() => {
                format!("{prefix} · 已描边，缺少Aabb暂不可定位")
            }
            PlacementMeshResolution::Ready if info.identity.whole_instance => {
                format!("{prefix} · 已高亮") // 统一候选单击不定位，不提示不存在的双击整实例操作。
            }
            PlacementMeshResolution::Ready if selection.source_is_author_preview => {
                format!("{prefix} · 已精确高亮作者预览 · 双击列表定位")
            }
            PlacementMeshResolution::Ready
                if runtime.scene_id.as_ref() == Some(&info.identity.scene_id)
                    && runtime.phase == ScenePlacementRuntimePhase::Failed =>
            {
                format!("{prefix} · 当前更新失败，正高亮上一完整版本 · 双击定位")
            }
            PlacementMeshResolution::Ready
                if runtime.scene_id.as_ref() == Some(&info.identity.scene_id)
                    && matches!(
                        runtime.phase,
                        ScenePlacementRuntimePhase::Waiting | ScenePlacementRuntimePhase::Building
                    ) =>
            {
                format!("{prefix} · 摆放更新中，正高亮上一完整版本")
            }
            PlacementMeshResolution::Ready => {
                format!("{prefix} · 已精确高亮 · 双击列表定位")
            }
        }
    };
    sync_badge(
        true,             // 场景树存在选择时始终显示身份和明确状态。
        Some(badge_text), // 文案由稳定身份、解析阶段和正式批次状态共同决定。
        &mut selection,
        &mut badges,
        &mut badge_texts,
    );

    if previewing || selection.focus_request.as_ref() != Some(&info.identity) {
        // 悬停期间即使身份相同也不消费双击定位请求。
        return; // 普通单击只高亮和显示身份，绝不自动移动作者相机。
    }
    if !placement_generation_settled(&info.identity, selection.source_is_author_preview, &runtime) {
        return; // 双击发生在正式批次构建中时等待新活动根，不定位旧版本。
    }
    match (selection.resolution.clone(), frame, viewport) {
        (PlacementMeshResolution::Ready, Some(frame), Some(mut viewport)) => {
            viewport.center = frame.center; // 保留当前透视、顶、前或侧视图，只移动观察中心。
            viewport.extent = placement_focus_extent(frame).max(crate::viewport::camera_math::framing_extent(
                frame.size * 0.5, viewport.yaw, viewport.pitch, viewport.render_size, editor.orthographic)); // 窄视口也容纳完整范围。
            selection.focus_request = None; // 成功采用后不在后续帧重复抢回用户相机。
            editor.status = if selection.source_is_author_preview {
                format!("已定位场景网格作者预览：{}", info.identity.mesh_name)
            } else if runtime.scene_id.as_ref() == Some(&info.identity.scene_id)
                && runtime.phase == ScenePlacementRuntimePhase::Failed
            {
                format!(
                    "已定位场景网格上一完整版本：{} · 当前摆放更新失败",
                    info.identity.mesh_name
                )
            } else {
                format!("已定位场景网格：{}", info.identity.mesh_name)
            };
        }
        (PlacementMeshResolution::Ready, None, _) => {
            selection.focus_request = None; // 终局缺范围时结束请求，避免永久等待。
            editor.status = format!(
                "场景网格{}当前不可见或缺少Aabb，暂不能定位",
                info.identity.mesh_name
            );
        }
        (PlacementMeshResolution::Missing, _, _) => {
            selection.focus_request = None;
            editor.status = format!(
                "当前完整实例中未找到场景网格{}，无法定位",
                info.identity.mesh_name
            );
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

fn sync_selection_outline(
    commands: &mut Commands,
    cameras: &Query<(Entity, Option<&SelectionOutline>), With<SceneEditorCamera>>,
    outline: Option<SelectionOutline>,
) {
    if let (Some(outline), Ok((camera, current))) = (outline, cameras.single()) {
        if current != Some(&outline) { commands.entity(camera).insert(outline); }
        return;
    }
    for (camera, current) in cameras {
        if current.is_some() { commands.entity(camera).remove::<SelectionOutline>(); }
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
