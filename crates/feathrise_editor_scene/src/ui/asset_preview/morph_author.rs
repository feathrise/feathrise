//! 形态键以 GLB 图元的基础三角形为选区。点、边、面共用原模型射线与文件草稿。

use super::{
    AnimationEditorState, AssetPreviewState, DocumentState,
    gltf_tree::{MeshSelectionGizmos, TreeItemBinding, TreeView},
    structure_edits,
};
use crate::{
    SceneEditorSystemSet,
    authoring::{EditorAuthoringSession, mesh_edit::MeshElementKind},
    resources::SceneEditorState,
    ui::{
        placement_transform::{
            numeric_field_style, property_button, property_button_visual, property_column,
        },
        scene::FONT_PATH,
        theme,
    },
};
use bevy::{
    math::Affine3A,
    gltf::{Gltf, GltfNode},
    mesh::morph::MorphWeights,
    picking::mesh_picking::ray_cast::RayMeshHit,
    prelude::*,
    text::{FontSourceTemplate, LineBreak},
    transform::TransformSystems,
    ui::InteractionDisabled,
};
use feathrise_editor_animation_model::{
    host::AnimationHost, media::AssetPreviewPrimitiveId,
};
use feathrise_editor_ui::{
    EditorButtonClick, NumericInputCommitOutcome, NumericInputCommitted, NumericInputScrubConfig,
    NumericInputSetValue, NumericInputSpec, NumericScrubFieldOptions, NumericValue, UiInteraction,
    localization::{EditorLocale, label_scene},
    metrics, spawn_numeric_scrub_field,
};

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Source {
    pub(super) file: TreeItemBinding,
    pub(super) node: usize,
    pub(super) primitive: AssetPreviewPrimitiveId,
}

struct Pick {
    triangle: usize,
    corners: u8,
    world: [Vec3; 3],
    node_to_world: Affine3A,
}

#[derive(Default)]
struct Edit {
    kind: MeshElementKind,
    hit: Option<Pick>,
    offset: Vec3,
}

struct BasePose {
    node: Entity,
    primitive: Option<usize>,
    weights: Option<Vec<f32>>,
}

#[derive(Resource, Default)]
pub(crate) struct Tool {
    source: Option<Source>,
    edit: Option<Edit>,
    base: Option<BasePose>,
}

impl Tool {
    pub(crate) fn active(&self) -> bool {
        self.edit.is_some()
    }

    #[cfg(feature = "validation")]
    pub(super) fn validation_hit(&self) -> bool {
        self.edit.as_ref().is_some_and(|edit| edit.hit.is_some())
    }

    pub(super) fn pick(&mut self, hit: Option<(usize, usize, &GlobalTransform, &RayMeshHit)>) {
        let Some((edit, source)) = self.edit.as_mut().zip(self.source.as_ref()) else {
            return;
        };
        // 同一个网格可在不同节点上实例化。节点号和加载器记录的图元号须同时吻合。
        edit.hit = hit.and_then(|(node, primitive, matrix, hit)| {
            if node != source.node || primitive != source.primitive.primitive {
                return None;
            }
            Some(Pick {
                triangle: hit.triangle_index?,
                corners: corners(edit.kind, hit.barycentric_coords),
                world: hit.triangle?,
                node_to_world: matrix.affine(),
            })
        });
    }
}

fn corners(kind: MeshElementKind, barycentric: Vec3) -> u8 {
    let weights = barycentric.to_array();
    let most = (0..3)
        .max_by(|&a, &b| weights[a].total_cmp(&weights[b]))
        .unwrap_or(0);
    let least = (0..3)
        .min_by(|&a, &b| weights[a].total_cmp(&weights[b]))
        .unwrap_or(0);
    match kind {
        MeshElementKind::Vertex => 1 << most,
        MeshElementKind::Edge => 0b111 ^ (1 << least),
        MeshElementKind::Face => 0b111,
    }
}

#[derive(Component, Clone, Copy)]
pub(super) enum Action {
    Start,
    Kind(MeshElementKind),
    Apply,
    Cancel,
}

#[derive(Component, Clone, Copy)]
enum Part {
    Panel,
    Entry,
    Form,
}

#[derive(Component, Clone, Copy, Default)]
struct Hint;

#[derive(Component, Clone, Copy, Default)]
struct Offsets;

#[derive(Component, Clone, Copy)]
pub(super) struct Axis(usize);

pub(super) fn panel() -> impl Scene {
    let button = |label, action| property_button(label, action, 0.0);
    bsn! {
        ~{Part::Panel} ~{Node { display: Display::None, ..property_column() }}
        Children [
            ~{Part::Entry} ~{Node { display: Display::None, ..property_column() }}
            Children [@button("新建形态键", Action::Start)]--
            ~{Part::Form} ~{Node { display: Display::None, ..property_column() }}
            Children [
                Node { width: percent(100), column_gap: px(3) }
                Children [
                    @button(MeshElementKind::Vertex.label(), Action::Kind(MeshElementKind::Vertex))--
                    @button(MeshElementKind::Edge.label(), Action::Kind(MeshElementKind::Edge))--
                    @button(MeshElementKind::Face.label(), Action::Kind(MeshElementKind::Face))
                ]--
                Hint Text("") TextLayout { linebreak: LineBreak::AnyCharacter } Pickable::IGNORE
                TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
                    font_size: px(metrics::FONT_HINT) } TextColor(theme::TEXT_MUTED)--
                Text("模型局部偏移") @label_scene("模型局部偏移") Pickable::IGNORE
                TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
                    font_size: px(metrics::FONT_HINT) } TextColor(theme::TEXT_PRIMARY)--
                Offsets ~{property_column()}--
                Node { width: percent(100), column_gap: px(3) }
                Children [@button("应用形态键", Action::Apply)-- @button("取消", Action::Cancel)]
            ]
        ]
    }
}

pub(super) fn install(app: &mut App) {
    app.init_resource::<Tool>()
        .add_systems(
            Update,
            input
                // 读取已提交的树选区。视口拾取和本帧姿态驱动都在此之后看到工具占用。
                .after(super::opening::open)
                .after(crate::ui::gltf_browser::handle_gltf_browser_input)
                .in_set(SceneEditorSystemSet::Input),
        )
        .add_systems(
            Update,
            (mount_offsets, present).in_set(SceneEditorSystemSet::Presentation),
        )
        .add_systems(Update, sync_base_mesh.after(input).after(crate::authoring::mesh_edit::MeshEditInput).in_set(SceneEditorSystemSet::Input))
        .add_systems(PostUpdate, draw.after(TransformSystems::Propagate));
}

#[cfg(test)]
pub(crate) fn install_base_mesh_sync_for_test(app: &mut App) {
    app.add_systems(Update, sync_base_mesh.after(crate::authoring::mesh_edit::MeshEditInput));
}

fn sync_base_mesh(
    preview: Res<AssetPreviewState>,
    mut tool: ResMut<Tool>,
    mesh_edit: Option<Res<crate::authoring::mesh_edit::MeshEditState>>,
    surface: Option<Res<super::surface_projection::SurfaceProjection>>,
    mut host: ResMut<AnimationHost>,
    mut animation: ResMut<AnimationEditorState>,
    mut weights: Query<&mut MorphWeights>,
) {
    // 【需求设计】场景网格和 GLB 共用动画视口占用门；建模输入之后同帧通知动画还原并停播。
    // 实际姿态由原有动画与场景归还流程处理，不能仅凭此标志认定所有画面均已还原。
    let owns_viewport = tool.active() || mesh_edit.as_deref().is_some_and(|state|
        state.active() || state.pending_scene_entry().is_some())
        || surface.as_deref().is_some_and(|surface| surface.held_modeling_node().is_some());
    if host.geometry_owns_viewport != owns_viewport {
        host.geometry_owns_viewport = owns_viewport;
        animation.playing = false;
    }
    let wanted = mesh_edit.as_deref().and_then(|state| state.native_node())
        .or_else(|| surface.as_deref().and_then(|surface| surface.held_modeling_node()))
        .map(|node| (node, None)).or_else(||
        tool.edit.as_ref().zip(tool.source.as_ref()).and_then(|(_, source)| {
        let node = preview.model.as_ref()?.scene_nodes.get(&source.node)?.entity;
        Some((node, Some(source.primitive.primitive)))
    }));
    if wanted == tool.base.as_ref().map(|base| (base.node, base.primitive)) { return; }

    // 仅形态键作者工具需要临时归零；普通建模的拾取与画布都使用文件默认形态。
    if let Some(base) = tool.base.take() {
        if let Some(original) = base.weights && let Ok(mut current) = weights.get_mut(base.node)
            && current.weights().len() == original.len() && current.weights().iter().all(|&weight| weight == 0.0)
        {
            current.weights_mut().copy_from_slice(&original);
        }
    }
    let Some((node, primitive)) = wanted else { return; };
    let initial_weights = primitive.and_then(|_| weights.get_mut(node).ok()).and_then(|mut weights| {
        if weights.weights().iter().all(|&weight| weight == 0.0) { return None; }
        let original = weights.weights().to_vec();
        weights.weights_mut().fill(0.0);
        Some(original)
    });
    // 蒙皮组件保持原样；共用网格工作台用临时静态副本显示基础几何，不能拆掉 GPU 绑定。
    tool.base = Some(BasePose { node, primitive, weights: initial_weights });
}

fn mount_offsets(
    mut commands: Commands,
    assets: Option<Res<AssetServer>>,
    rows: Query<Entity, Added<Offsets>>,
) {
    let Some(assets) = assets else {
        return;
    };
    for row in &rows {
        let font = feathrise_editor_core::editor_font(&assets, FONT_PATH);
        commands.entity(row).with_children(|parent| {
            for (axis, label) in ["X", "Y", "Z"].into_iter().enumerate() {
                let options = NumericScrubFieldOptions::new(
                    label,
                    "",
                    NumericValue::F32(0.0),
                    NumericInputSpec::f32(3)
                        .with_step_buttons(false)
                        .with_live_update(false)
                        .with_replace_on_first_key(true),
                    NumericInputScrubConfig::linear(0.01, 0.001, f32::MIN, f32::MAX, 1.0),
                )
                .with_style(numeric_field_style(false));
                let field = spawn_numeric_scrub_field(parent, Axis(axis), font.clone(), options);
                parent
                    .commands()
                    .entity(field)
                    .entry::<Node>()
                    .and_modify(|mut node| node.width = percent(100));
            }
        });
    }
}

pub(super) fn input(
    mut context: ParamSet<(TreeView, ResMut<AnimationEditorState>)>,
    documents: Res<DocumentState>,
    session: Option<Res<EditorAuthoringSession>>,
    mut editor: ResMut<SceneEditorState>,
    mesh_edit: Option<Res<crate::authoring::mesh_edit::MeshEditState>>,
    preview: Res<AssetPreviewState>,
    gltfs: Option<Res<Assets<Gltf>>>,
    nodes: Option<Res<Assets<GltfNode>>>,
    mut tool: ResMut<Tool>,
    mut actions: Query<(&Action, &mut EditorButtonClick), Without<InteractionDisabled>>,
    fields: Query<(Entity, &Axis)>,
    mut commits: MessageReader<NumericInputCommitted>,
    mut values: MessageWriter<NumericInputSetValue>,
) {
    let source = {
        // 树可能读取同一动画草稿。固化选中图元后，才借用会话写入修改。
        let tree = context.p0();
        if tree.menu_active(&editor) && !editor.scene_transition_in_progress {
            tree.morph_source()
        } else {
            None
        }
    };
    if source != tool.source {
        tool.source = source;
        tool.edit = None;
        for (_, mut click) in &mut actions {
            click.invalidate();
        }
    }

    for commit in commits.read() {
        if let Some(edit) = tool.edit.as_mut()
            && commit.outcome == NumericInputCommitOutcome::Accepted
            && let Ok((_, axis)) = fields.get(commit.entity)
            && let Some(value) = commit.value.as_f32().filter(|value| value.is_finite())
        {
            edit.offset[axis.0] = value;
        }
    }

    let mut animation = context.p1();
    for (action, click) in &actions {
        if !click.is_clicked() {
            continue;
        }
        match *action {
            Action::Start if tool.source.is_some() && mesh_edit.as_deref().is_none_or(|state| state.native_node().is_none()) => {
                let unskinned = tool.source.as_ref().and_then(|source| preview.model.as_ref()
                    .and_then(|model| gltfs.as_deref()?.get(&model.catalog.gltf))
                    .and_then(|gltf| gltf.nodes.get(source.node))
                    .and_then(|handle| nodes.as_deref()?.get(handle)))
                    .is_some_and(|node| node.skin.is_none());
                if !unskinned {
                    editor.status = "形态键编辑需要基础网格预览就绪；蒙皮节点请先使用共用建模工作台".into();
                    continue;
                }
                animation.stop_rig_preview();
                tool.edit = Some(Edit::default());
                for (entity, _) in &fields {
                    values.write(NumericInputSetValue {
                        entity,
                        value: NumericValue::F32(0.0),
                        cancel_edit: true,
                    });
                }
            }
            Action::Kind(kind) => {
                if let Some(edit) = tool.edit.as_mut()
                    && kind != edit.kind
                {
                    edit.kind = kind;
                    edit.hit = None;
                }
            }
            Action::Cancel => tool.edit = None,
            Action::Apply => {
                let Some(((source, edit), session)) = tool
                    .source
                    .as_ref()
                    .zip(tool.edit.as_ref())
                    .zip(session.as_deref())
                else {
                    continue;
                };
                let Some(hit) = edit.hit.as_ref().filter(|_| edit.offset != Vec3::ZERO) else {
                    continue;
                };
                let (node, primitive, triangle, mask, offset) = (
                    source.node,
                    source.primitive.primitive,
                    hit.triangle,
                    hit.corners,
                    edit.offset,
                );
                // 磁盘原始三角仍是顶点身份来源。解析顶点、构造访问器都在同一后台事务进行。
                match structure_edits::queue(
                    &mut animation,
                    &source.file,
                    session,
                    &documents,
                    move |doc| {
                        doc.append_triangle_position_morph(node, primitive, triangle, mask, offset)
                            .map(drop)
                    },
                ) {
                    Ok(()) => tool.edit = None,
                    Err(error) => editor.status = error,
                }
            }
            _ => {}
        }
    }
}

fn present(
    tool: Res<Tool>,
    locale: Option<Res<EditorLocale>>,
    mut sections: Query<(&Part, &mut Node)>,
    mut hint: Query<&mut Text, With<Hint>>,
    mut buttons: Query<(
        Entity,
        &Action,
        &UiInteraction,
        &mut BackgroundColor,
        &mut BorderColor,
        Has<InteractionDisabled>,
    )>,
    mut commands: Commands,
) {
    let active = tool.edit.as_ref();
    for (part, mut node) in &mut sections {
        let visible = match part {
            Part::Panel => tool.source.is_some(),
            Part::Entry => tool.source.is_some() && active.is_none(),
            Part::Form => active.is_some(),
        };
        let display = if visible {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
    }
    if let Some(edit) = active {
        let source = if edit.hit.is_some() {
            "调整局部偏移后应用"
        } else {
            "在模型上选取基础网格的点、边或面"
        };
        let message = locale
            .as_deref()
            .copied()
            .unwrap_or_default()
            .editor_label(source);
        for mut text in &mut hint {
            if text.as_str() != message {
                text.0 = message.to_owned();
            }
        }
    }
    for (entity, button, interaction, mut background, mut border, disabled) in &mut buttons {
        let selected =
            matches!(*button, Action::Kind(kind) if active.is_some_and(|edit| edit.kind == kind));
        let blocked = matches!(button, Action::Apply)
            && !active.is_some_and(|edit| edit.hit.is_some() && edit.offset != Vec3::ZERO);
        if blocked != disabled {
            if blocked {
                commands.entity(entity).insert(InteractionDisabled);
            } else {
                commands.entity(entity).remove::<InteractionDisabled>();
            }
        }
        let (fill, stroke) = property_button_visual(*interaction, selected);
        background.set_if_neq(fill);
        border.set_if_neq(stroke);
    }
}

fn draw(tool: Res<Tool>, mut gizmos: Gizmos<MeshSelectionGizmos>) {
    let Some((edit, pick)) = tool
        .edit
        .as_ref()
        .and_then(|edit| edit.hit.as_ref().map(|pick| (edit, pick)))
    else {
        return;
    };
    let world_offset = pick.node_to_world.transform_vector3(edit.offset);
    let [a, b, c] = pick.world;
    let radius = a.distance(b).max(b.distance(c)).max(c.distance(a)) * 0.035;
    let shifted = pick.world.map(|point| point + world_offset);
    if !radius.is_finite() || shifted.iter().any(|point| !point.is_finite()) {
        return;
    }
    for (index, (from, to)) in pick.world.into_iter().zip(shifted).enumerate() {
        if pick.corners & (1 << index) == 0 {
            continue;
        }
        gizmos.sphere(
            Isometry3d::from_translation(from),
            radius,
            theme::TEXT_ACCENT,
        );
        if from != to {
            gizmos.line(from, to, theme::TEXT_PRIMARY);
        }
    }
    for (a, b) in [(0, 1), (1, 2), (2, 0)] {
        let mask = (1 << a) | (1 << b);
        if pick.corners & mask != mask {
            continue;
        }
        gizmos.line(pick.world[a], pick.world[b], theme::TEXT_ACCENT);
        if world_offset != Vec3::ZERO {
            gizmos.line(shifted[a], shifted[b], theme::TEXT_PRIMARY);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_editor_animation_model::media::{AssetPreviewModelSession, AssetPreviewSceneNode};

    #[test]
    fn morph_elements_share_the_hit_triangle_corner_order() {
        let near_second = Vec3::new(0.2, 0.75, 0.05);
        assert_eq!(corners(MeshElementKind::Vertex, near_second), 0b010);
        assert_eq!(corners(MeshElementKind::Edge, near_second), 0b011);
        assert_eq!(corners(MeshElementKind::Face, near_second), 0b111);
    }

    #[test]
    fn morph_author_temporarily_zeroes_and_restores_only_its_owned_weights() {
        let mut app = App::new();
        app.init_resource::<AssetPreviewState>().init_resource::<Tool>()
            .init_resource::<AnimationHost>().init_resource::<AnimationEditorState>()
            .add_systems(Update, sync_base_mesh);
        let node = app.world_mut().spawn(MorphWeights::new(vec![0.5], None).unwrap()).id();
        let mut model = AssetPreviewModelSession::new(1, Handle::default());
        model.scene_nodes.insert(0, AssetPreviewSceneNode { entity: node, local_bounds: None });
        app.world_mut().resource_mut::<AssetPreviewState>().model = Some(model);
        {
            let mut tool = app.world_mut().resource_mut::<Tool>();
            tool.source = Some(Source { file: TreeItemBinding { asset_root: default(), path: "model.glb".into(),
                tab: 1, revision: 1, generation: 1 }, node: 0,
                primitive: AssetPreviewPrimitiveId { mesh: 0, primitive: 0 } });
            tool.edit = Some(Edit::default());
        }
        app.world_mut().resource_mut::<AnimationEditorState>().playing = true;
        app.update();
        assert_eq!(app.world().get::<MorphWeights>(node).unwrap().weights(), &[0.0]);
        assert!(app.world().resource::<AnimationHost>().geometry_owns_viewport);
        assert!(!app.world().resource::<AnimationEditorState>().playing);

        app.world_mut().resource_mut::<Tool>().edit = None;
        app.update();
        assert_eq!(app.world().get::<MorphWeights>(node).unwrap().weights(), &[0.5]);
        assert!(!app.world().resource::<AnimationHost>().geometry_owns_viewport);
        assert!(!app.world().resource::<AnimationEditorState>().playing);

        app.world_mut().resource_mut::<Tool>().edit = Some(Edit::default());
        app.update();
        app.world_mut().get_mut::<MorphWeights>(node).unwrap().weights_mut()[0] = 0.75;
        app.world_mut().resource_mut::<Tool>().edit = None;
        app.update();
        assert_eq!(app.world().get::<MorphWeights>(node).unwrap().weights(), &[0.75],
            "外部接管后的权重不能被旧工具恢复覆盖");
    }
}
