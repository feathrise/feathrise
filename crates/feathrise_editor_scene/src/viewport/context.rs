//! 同一三维视口控制器的数据适配：场景和模型只各持有自己的观察快照。

use bevy::{ecs::system::SystemParam, prelude::*, ui::RelativeCursorPosition, window::PrimaryWindow};
use feathrise_editor_ui::UiInteraction;
use feathrise_editor_core::{EditorSelectionColor, EditorSettings, EditorSnapSettings, viewport::ViewportView};
use feathrise_editor_animation_model::{
    media::{AssetPreviewModelBounds, AssetPreviewModelTarget, AssetPreviewSceneNode},
    preview::PreviewRuntime,
    resources::{AnimationEditorState, BindingState},
};

use super::{components::{DocumentCanvas, ViewportCamera, ViewportCanvas, ViewportHost}, placement_move::MoveCamera, shading};
use crate::{
    authoring::TerrainExternalChangeState,
    components::SceneEditorOrientationAxisRoot,
    resources::{SceneBrowserState, SceneDeletionTask, SceneEditorLayoutState, SceneEditorSettingsState, SceneEditorState, SceneEditorViewportState},
    types::EditorViewportFraming,
    ui::{
        asset_preview::{AssetPreviewNavigation, AssetPreviewState, AssetPreviewWorkspace, DocumentState,
            gltf_tree::{FocusTarget, TreeState}, rigging::RiggingState, types::{AssetPreviewContent, AssetPreviewPhase}},
        sidebars::{EditorLeftSidebarTab, EditorRightSidebarTab, SceneEditorSidebarState},
        vegetation_preset_editor::{PresetWorkspaceTab, VegetationPresetEditorState},
    },
};

/// 内容层换挂和标签切换可能不在同一系统。只有二者相符，工作台才接受该文档的工具。
#[derive(SystemParam)]
pub(crate) struct ActiveDocument<'w, 's> {
    canvas: Query<'w, 's, &'static ViewportCanvas, With<DocumentCanvas>>,
    workspace: Option<Res<'w, VegetationPresetEditorState>>,
}

impl ActiveDocument<'_, '_> {
    pub(crate) fn host(&self) -> Option<ViewportHost> {
        let host = self.canvas.single().ok()?.0;
        let tab = match host {
            ViewportHost::Scene => PresetWorkspaceTab::Scene,
            ViewportHost::Asset => PresetWorkspaceTab::AssetPreview,
        };
        self.workspace.as_ref().is_none_or(|workspace| workspace.active_tab == tab).then_some(host)
    }
}

pub(crate) fn scene_document(document: ActiveDocument) -> bool {
    document.host() == Some(ViewportHost::Scene)
}

/// 共用实际画布和相机取样；来源身份由调用方核对，拖动期间可继续读取画布外光标。
#[derive(SystemParam)]
pub(crate) struct ViewportPointer<'w, 's> {
    scene: Option<Res<'w, SceneEditorViewportState>>,
    asset: Option<Res<'w, AssetPreviewState>>,
    document: ActiveDocument<'w, 's>,
    canvases: Query<'w, 's, (&'static ViewportCanvas, &'static ComputedNode, &'static RelativeCursorPosition, &'static UiInteraction)>,
    cameras: Query<'w, 's, (&'static ViewportCamera, &'static Projection, &'static GlobalTransform, &'static Transform)>,
    controls: Query<'w, 's, (&'static ViewportHost, &'static Node, &'static RelativeCursorPosition),
        Or<(With<SceneEditorOrientationAxisRoot>, With<feathrise_editor_ui::viewport_tools::ToolRail>)>>,
    shading: shading::Pointer<'w, 's>,
    windows: Query<'w, 's, &'static Window, With<PrimaryWindow>>,
}

#[derive(Clone, Copy)]
pub(crate) struct ViewportPointerFrame {
    pub(crate) camera_entity: Entity,
    pub(crate) camera: MoveCamera,
    pub(crate) transform: GlobalTransform,
    pub(crate) cursor: Option<Vec2>,
    pub(crate) cursor_over: bool,
    pub(crate) hovered: bool,
}

/// 对象点选、框选和节点手柄按同一个按下点起手。低帧率下同一帧可能还包含移动和松开。
#[derive(SystemParam)]
pub(crate) struct ViewportPress<'w, 's> {
    events: Option<Res<'w, Messages<bevy::picking::pointer::PointerInput>>>,
    hit: feathrise_editor_ui::UiPointerHit<'w, 's>,
    canvas: Query<'w, 's, Entity, With<DocumentCanvas>>,
    parents: Query<'w, 's, &'static ChildOf>,
    controls: Query<'w, 's, (), With<UiInteraction>>,
}

impl ViewportPress<'_, '_> {
    pub(super) fn start(&self, frame: &ViewportPointerFrame) -> Option<Vec2> {
        use bevy::picking::pointer::{PointerAction, PointerButton, PointerId};
        let press = self.events.as_ref().and_then(|events| events.iter_current_update_messages()
            .filter(|event| event.pointer_id == PointerId::Mouse
                && matches!(event.action, PointerAction::Press(PointerButton::Primary))).last());
        let Some(press) = press else { return frame.hovered.then_some(frame.cursor).flatten(); };
        let canvas = self.canvas.single().ok()?;
        if !self.hit.covers(&press.location, canvas) { return None; }
        let start = self.hit.normalized(&press.location, canvas)?;
        // 同帧移动时按原位置查找最近的交互控件。画布内的渲染层会冒泡到画布，浮窗和按钮不会。
        if !frame.hovered || frame.cursor != Some(start) {
            let hit = self.hit.target_at(&press.location, |_| true)?;
            let owner = std::iter::once(hit).chain(self.parents.iter_ancestors(hit))
                .find(|entity| self.controls.contains(*entity))?;
            if owner != canvas { return None; }
        }
        Some(start)
    }
}

impl ViewportPointer<'_, '_> {
    /// 编辑手势和高亮跟随唯一文档画布，不能用同屏的文件预览推断当前对象。
    pub(crate) fn document_host(&self) -> Option<ViewportHost> {
        self.document.host()
    }

    /// 对象手柄和网格编辑共用文档画布，浮层只阻挡起手，捕获后仍可读到画布外光标。
    pub(crate) fn document_input(&self, host: ViewportHost) -> Option<ViewportPointerFrame> {
        if self.document_host()? != host { return None; }
        let mut frame = self.current_frame(host)?;
        frame.hovered &= !self.over_controls(host);
        Some(frame)
    }

    pub(crate) fn frame(&self, host: ViewportHost) -> Option<ViewportPointerFrame> {
        self.sample(host, false)
    }

    /// 两个编辑相机都是无父根，表现阶段可直接取本帧姿态，避免标记跟随视角延迟一帧。
    pub(crate) fn current_frame(&self, host: ViewportHost) -> Option<ViewportPointerFrame> {
        self.sample(host, true)
    }

    fn sample(&self, host: ViewportHost, current: bool) -> Option<ViewportPointerFrame> {
        let camera = match host {
            ViewportHost::Scene => self.scene.as_ref()?.camera,
            ViewportHost::Asset => self.asset.as_ref()?.camera?,
        };
        let mut canvases = self.canvases.iter().filter(|(canvas, _, _, _)| canvas.0 == host);
        let (_, node, cursor, interaction) = canvases.next()?;
        if canvases.next().is_some() { return None; } // 身份不唯一时不得把输入投到另一画布。
        let (owner, projection, global, local) = self.cameras.get(camera).ok()?;
        if owner.0 != host { return None; }
        let transform = if current { GlobalTransform::from(*local) } else { *global };
        Some(ViewportPointerFrame {
            camera_entity: camera,
            camera: MoveCamera::from_projection(projection, &transform, node.size(), node.inverse_scale_factor())?,
            transform,
            cursor: cursor.normalized.filter(|position| position.is_finite()),
            cursor_over: cursor.cursor_over(),
            hovered: cursor.cursor_over() && *interaction != UiInteraction::None,
        })
    }

    pub(crate) fn focused(&self) -> bool {
        self.windows.single().is_ok_and(|window| window.focused)
    }

    /// 浮层和焦点只阻止开始手势，已捕获的拖动仍使用 frame 继续追踪。
    pub(crate) fn accepts(&self, host: ViewportHost) -> bool {
        self.focused() && !self.over_controls(host)
    }

    fn over_controls(&self, host: ViewportHost) -> bool {
        self.shading.cursor_over_host(host)
            || self.controls.iter().any(|(owner, node, cursor)| *owner == host
                && node.display != Display::None && cursor.cursor_over())
    }

    pub(crate) fn ray(&self, host: ViewportHost) -> Option<(Ray3d, Vec2)> {
        if !self.accepts(host) { return None; }
        let frame = self.current_frame(host)?;
        if !frame.hovered { return None; }
        let cursor = frame.cursor?;
        Some((frame.camera.ray(cursor)?, cursor))
    }
}

/// 只在来源、可见性和全局模态都有效时接收视口输入；捕获中的拖动不会挡住自己。
#[derive(SystemParam)]
pub(crate) struct Views<'w, 's> {
    pub(super) editor: ResMut<'w, SceneEditorState>,
    pub(super) viewport: Option<ResMut<'w, SceneEditorViewportState>>,
    pub(super) navigation: Option<ResMut<'w, AssetPreviewNavigation>>,
    pub(super) preview: Option<Res<'w, AssetPreviewState>>,
    rigging: Option<Res<'w, RiggingState>>,
    tree: Option<Res<'w, TreeState>>,
    animation: Option<Res<'w, AnimationEditorState>>,
    animation_preview: Option<Res<'w, PreviewRuntime>>,
    binding: Option<Res<'w, BindingState>>,
    documents: Option<Res<'w, DocumentState>>,
    settings: Option<ResMut<'w, EditorSettings>>,
    workspace: Option<Res<'w, VegetationPresetEditorState>>,
    media: Option<Res<'w, AssetPreviewWorkspace>>,
    dialog: Option<Res<'w, SceneEditorSettingsState>>,
    browser: Option<Res<'w, SceneBrowserState>>,
    deletion: Option<Res<'w, SceneDeletionTask>>,
    conflict: Option<Res<'w, TerrainExternalChangeState>>,
    layout: Option<Res<'w, SceneEditorLayoutState>>,
    sidebar: Option<Res<'w, SceneEditorSidebarState>>,
    external: Option<Res<'w, crate::game_authoring::ExternalAssetPreviewRequest>>,
    workspace_model: Option<Res<'w, feathrise_editor_core::WorkspacePreviewModel>>,
    controller: Option<Res<'w, crate::ui::asset_preview::documents::animation_controller::ControllerPreviewRequest>>,
    cinematic: Option<Res<'w, crate::ui::asset_preview::documents::cinematic::Studio>>,
    tool_hosts: Query<'w, 's, &'static crate::game_authoring::DomainToolPreviewHost>,
    windows: Query<'w, 's, &'static Window, With<PrimaryWindow>>,
    canvases: Query<'w, 's, (&'static ViewportCanvas, &'static ComputedNode)>,
    transforms: Query<'w, 's, &'static GlobalTransform>,
}

/// 普通 GLB 节点的局部图元范围按当前实体姿态投影；没有网格的骨骼按点取景。
fn node_frame(node: &AssetPreviewSceneNode, transform: &GlobalTransform, fallback_half: Vec3) -> Option<(Vec3, Vec3)> {
    let Some(bounds) = node.local_bounds else {
        let point = transform.translation();
        return point.is_finite().then_some((point, fallback_half / 3.0));
    };
    let aabb = bevy::camera::primitives::Aabb::from_min_max(bounds.minimum, bounds.maximum);
    let frame = super::placement_selection::transformed_placement_bounds(transform, &aabb).frame();
    (frame.center.is_finite() && frame.size.is_finite()).then_some((frame.center, frame.size * 0.5))
}

impl Views<'_, '_> {
    pub(crate) fn editor(&self) -> &SceneEditorState { &self.editor }
    pub(crate) fn scene_viewport(&self) -> Option<&SceneEditorViewportState> { self.viewport.as_deref() }
    pub(crate) fn scene_active(&self) -> bool {
        self.workspace.as_ref().is_none_or(|workspace| workspace.active_tab == PresetWorkspaceTab::Scene)
    }
    pub(crate) fn rigging_owns_mouse(&self) -> bool {
        self.rigging.as_ref().is_some_and(|rigging| rigging.owns_mouse())
    }
    pub(crate) fn capture_click(&mut self, host: ViewportHost) {
        self.editor.suppress_world_pick_this_frame = true;
        if host == ViewportHost::Asset && let Some(navigation) = self.navigation.as_mut() {
            navigation.mouse_captured = true;
        }
    }

    pub(crate) fn available(&self, host: ViewportHost) -> bool {
        if !self.editor.open || self.editor.close_requested || self.editor.new_scene_dialog_open
            || self.editor.suppress_world_pick_this_frame
            || self.editor.scene_transition_in_progress || self.editor.pending_scene_transition.is_some()
            || self.editor.unsaved_changes_confirmation_open()
            || self.dialog.as_ref().is_some_and(|dialog| dialog.open || dialog.owns_mouse_this_frame)
            || self.browser.as_ref().is_some_and(|browser| browser.dialog.is_some())
            || self.deletion.as_ref().is_some_and(|deletion| deletion.busy())
            || self.conflict.as_ref().is_some_and(|conflict| conflict.modal_open())
            || !self.windows.single().is_ok_and(|window| window.focused)
        {
            return false;
        }
        match host {
            // 资产中的拖动与释放帧不能落到背后的场景；资产视口本身则不检查自己的捕获。
            ViewportHost::Scene => self.viewport.is_some() && self.scene_active()
                && !self.cinematic.as_deref().zip(self.documents.as_deref()).is_some_and(|(studio, documents)|
                    crate::ui::asset_preview::documents::cinematic::locks_viewport(studio, documents))
                && self.navigation.as_ref().is_none_or(|navigation| !navigation.dragging()),
            ViewportHost::Asset => {
                let Some(preview) = self.preview.as_deref() else { return false; };
                if self.navigation.is_none() || !preview.render_visible || preview.model_bounds.is_none()
                    || !matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. })
                {
                    return false;
                }
                if let Some(key) = preview.embedded_model {
                    return self.workspace.as_ref().and_then(|state| state.mesh_preview()).is_some_and(|source| source.key == key);
                }
                if let Some(root) = preview.embedded_root {
                    return self.workspace_model.as_ref().is_some_and(|source| source.root == root
                        && self.workspace.as_ref().is_some_and(|workspace| source.tab == workspace.active_tab));
                }
                if preview.embedded_primitive.is_some() {
                    return self.workspace.as_ref().and_then(|workspace| workspace.blade_preview_reference())
                        .and_then(crate::ui::asset_preview::primitive_preview_reference)
                        .is_some_and(|(path, target)| preview.selected_path.as_deref() == Some(path)
                            && preview.embedded_primitive == Some(target));
                }
                let central = self.media.as_ref().zip(self.workspace.as_ref())
                    .is_some_and(|(media, workspace)| media.active(workspace.active_tab));
                if central {
                    self.media.as_ref().is_some_and(|media| !media.restore_view
                        && media.expanded.as_ref().is_some_and(|tab| preview.selected_path.as_deref() == Some(tab.path.as_str())))
                } else {
                    if self.layout.as_ref().is_some_and(|layout| !layout.inspector_shown()) { return false; }
                    let Some(sidebar) = self.sidebar.as_ref() else { return false; };
                    // 状态机把同一模型实例挂在右侧属性；仍复用公共视口导航和原宿主显隐。
                    if self.controller.as_ref().is_some_and(|request| request.host.is_some() && request.model == preview.selected_path) {
                        return sidebar.tab_active(crate::ui::sidebars::EditorSidebarTab::Right(EditorRightSidebarTab::Scene));
                    }
                    if let Some(identity) = preview.external_preview {
                        let Some(external) = self.external.as_ref().filter(|external| external.active && external.identity == Some(identity)) else { return false; };
                        let page = external.host.and_then(|host| self.tool_hosts.get(host).ok());
                        page.map_or(sidebar.right == EditorRightSidebarTab::Scene,
                            |host| sidebar.tool_page_visible(EditorLeftSidebarTab::Domain(host.0)))
                    } else {
                        sidebar.right == EditorRightSidebarTab::Assets && preview.selected_path == self.editor.selected_asset
                    }
                }
            }
        }
    }

    pub(crate) fn view(&self, host: ViewportHost) -> Option<ViewportView> {
        match host {
            ViewportHost::Scene => self.viewport.as_ref().map(|viewport| viewport.view(self.editor.orthographic)),
            ViewportHost::Asset => self.navigation.as_ref().map(|navigation| navigation.view),
        }
    }

    pub(crate) fn set_view(&mut self, host: ViewportHost, view: ViewportView) {
        match host {
            ViewportHost::Scene => {
                if let Some(viewport) = self.viewport.as_mut() {
                    if viewport.view(self.editor.orthographic) != view { viewport.set_view(view); }
                    if self.editor.orthographic != view.orthographic { self.editor.orthographic = view.orthographic; }
                    let direction = view.direction(0.0);
                    if self.editor.view != direction { self.editor.view = direction; }
                }
            }
            ViewportHost::Asset => {
                if let Some(navigation) = self.navigation.as_mut() {
                    if navigation.view != view { navigation.view = view; }
                }
            }
        }
    }

    pub(crate) fn snapping(&self) -> EditorSnapSettings {
        EditorSettings::snapping(self.settings.as_deref())
    }

    pub(crate) fn set_snapping(&mut self, snap: EditorSnapSettings) {
        let snap = snap.sanitized();
        if let Some(settings) = self.settings.as_mut() && settings.editor_snapping != snap {
            settings.editor_snapping = snap;
        }
    }

    pub(crate) fn set_selection_color(&mut self, color: EditorSelectionColor) {
        if let Some(settings) = self.settings.as_mut() && settings.editor_selection_color != color {
            settings.editor_selection_color = color;
        }
    }

    pub(crate) fn camera(&self, host: ViewportHost) -> Option<Entity> {
        match host {
            ViewportHost::Scene => self.viewport.as_ref().map(|viewport| viewport.camera),
            ViewportHost::Asset => self.preview.as_ref().and_then(|preview| preview.camera),
        }
    }

    pub(crate) fn front_yaw(&self, host: ViewportHost) -> f32 {
        if host == ViewportHost::Scene { return 0.0; }
        self.rigging.as_deref().zip(self.documents.as_deref()).zip(self.preview.as_deref())
            .map_or(0.0, |((rigging, documents), preview)| rigging.front_yaw(documents.asset_root(), preview))
    }

    /// 只聚焦当前显示的正式选择；数据换代或姿态还未完整发布时不拿旧结果冒充选择。
    fn asset_selection_frame(&self) -> Option<(Vec3, Vec3)> {
        let preview = self.preview.as_deref()?;
        let AssetPreviewModelBounds { minimum, maximum } = preview.model_bounds?;
        let full = ((minimum + maximum) * 0.5, (maximum - minimum).abs() * 0.5);
        if preview.embedded_model.is_some() || preview.embedded_root.is_some() { return Some(full); }
        let documents = self.documents.as_deref()?;
        if let Some(point) = self.rigging.as_deref().and_then(|rigging|
            rigging.selected_landmark(documents.asset_root(), preview))
        {
            let half = full.1 / 3.0;
            if let Some(target) = self.media.as_ref().and_then(|media| media.scene_animation.as_ref())
                .filter(|target| preview.scene_tool_active() && preview.selected_tab == Some(target.id))
            {
                return Some((target.world.transform_point3(point), Mat3::from_mat4(target.world).abs() * half));
            }
            return Some((point, half));
        }
        let model = preview.model.as_ref()?;
        if let AssetPreviewModelTarget::Primitive(id) = model.target {
            // 单图元已经是明确选择；只采用仍匹配当前目标的实际包围盒。
            return model.selected_primitive.filter(|choice| choice.id == id).map(|_| full);
        }
        let path = preview.selected_path.as_deref()?;
        let media = self.media.as_deref()?;
        let workspace = self.workspace.as_deref()?;
        let tab = media.expanded.as_ref().filter(|tab| media.active(workspace.active_tab) && tab.path == path)?;
        let tree_target = self.tree.as_deref().and_then(|tree|
            tree.focus_target(documents.asset_root(), path, model.generation, tab.id));

        if let Some(animation) = self.animation.as_deref().filter(|animation| animation.preview_requested(preview)) {
            let source_is_current = if let Some(request) = animation.rig_preview.as_ref() {
                request.request.matches(preview, media, workspace.active_tab, documents.asset_root())
            } else {
                animation.source().is_some_and(|source| source.strip_prefix(documents.asset_root()).ok()
                    == Some(std::path::Path::new(path)))
            };
            if source_is_current {
                let runtime = self.animation_preview.as_deref()?;
                let session = animation.current().filter(|session| !session.source_changed)?;
                // 编辑动画时通道树持有正式骨骼选择；只读预览则以 GLB 场景树实际选中行为准。
                let target = if animation.editable() { session.selected_node.map(FocusTarget::Node) } else { tree_target }?;
                let FocusTarget::Node(mut node) = target else { return Some(full) };
                if animation.retargeting() && !animation.editable() {
                    let mapping = self.binding.as_deref()?.mapping.as_ref()?;
                    node = self.tree.as_deref()?.mapped_focus_node(mapping)?;
                }
                let pose = runtime.published_pose.as_deref().filter(|pose| pose.matches_session(session))?;
                let identity = runtime.identity.as_ref()?;
                if !runtime.complete || Some(identity.scene) != preview.scene_root()
                    || Some(identity.path.as_path()) != animation.source()
                    || identity.revision != animation.source_revision()
                { return None; }
                let point = if animation.retargeting() {
                    let binding = self.binding.as_deref()?;
                    let identity = binding.identity.as_ref()?;
                    if !animation.in_place_rig_preview() || !binding.active || !binding.ready()
                        || !identity.retarget || runtime.binding_revision != binding.revision
                        || !runtime.rig_pose_published(animation)
                        || identity.revision != animation.source_revision()
                        || identity.request != animation.model_binding_revision
                        || Some(identity.source.as_path()) != animation.source()
                        || Some(identity.model.as_str()) != animation.preview_model_path()
                    { return None; }
                    self.transforms.get(binding.node(runtime.front, node)?).ok()?.translation()
                } else {
                    if self.binding.as_deref().is_some_and(|binding| binding.embedded()
                        && binding.identity.as_ref().and_then(|identity| identity.embedded_generation) != Some(model.generation))
                    { return None; }
                    pose.world.get(node)?.transform_point3(Vec3::ZERO)
                };
                return point.is_finite().then_some((point, full.1 / 3.0));
            }
        }

        match tree_target? {
            FocusTarget::Scene => Some(full),
            FocusTarget::Node(index) => {
                let node = model.scene_nodes.get(&index)?;
                node_frame(node, self.transforms.get(node.entity).ok()?, full.1)
            }
        }
    }

    pub(crate) fn has_asset_selection(&self) -> bool { self.asset_selection_frame().is_some() }

    pub(crate) fn focus(&mut self, host: ViewportHost, selected: bool) {
        let scene_landmark = selected && self.preview.as_ref().is_some_and(|preview| preview.scene_tool_active()
            && self.rigging.as_ref().is_some_and(|rig| rig.mounted_tool(preview)));
        if host == ViewportHost::Scene && !scene_landmark {
            self.editor.viewport_framing_requested = Some(if selected { EditorViewportFraming::Selected } else { EditorViewportFraming::Scene });
            return;
        }
        let Some(preview) = self.preview.as_deref() else { return; };
        let Some(bounds) = preview.model_bounds else { return; };
        let center = (bounds.minimum + bounds.maximum) * 0.5;
        let half = (bounds.maximum - bounds.minimum).abs() * 0.5;
        let (target_center, target_half) = if selected {
            let Some(frame) = self.asset_selection_frame() else { return; };
            frame
        } else { (center, half) };
        let size = self.canvases.iter().find_map(|(canvas, node)| (canvas.0 == host && node.size().min_element() > 0.0)
            .then_some(node.size().as_uvec2())).unwrap_or(UVec2::ONE);
        if let Some(mut view) = self.view(host) {
            if host == ViewportHost::Asset { view.set_bounds(center, half); }
            view.frame(target_center, target_half, size);
            self.set_view(host, view);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{resources::SceneEditorNumericScrubMouseGuard, viewport::navigation::NavigationGate};
    use feathrise_editor_ui::ActiveNumericInput;

    #[derive(Resource, Default)]
    struct Available(bool);

    fn check(views: Views, gate: NavigationGate, mut result: ResMut<Available>) {
        result.0 = views.available(ViewportHost::Scene) && !gate.blocked();
    }

    #[derive(Resource, Default)]
    struct PointerResult {
        scene: Option<(Vec2, Vec3)>,
        asset: Option<(Vec2, Vec3)>,
        document: [Option<bool>; 2],
        scene_ray: bool,
        asset_ray: bool,
    }

    fn capture_pointer(pointer: ViewportPointer, mut result: ResMut<PointerResult>) {
        let frame = |host| pointer.frame(host).map(|frame| (frame.camera.size, frame.transform.translation()));
        result.scene = frame(ViewportHost::Scene);
        result.asset = frame(ViewportHost::Asset);
        result.document = [ViewportHost::Scene, ViewportHost::Asset]
            .map(|host| pointer.document_input(host).map(|frame| frame.hovered));
        result.scene_ray = pointer.ray(ViewportHost::Scene).is_some();
        result.asset_ray = pointer.ray(ViewportHost::Asset).is_some();
    }

    #[test]
    fn pointer_uses_the_selected_host_and_rejects_ambiguous_or_stale_targets() {
        let mut app = App::new();
        let scene_pose = Transform::from_xyz(0.0, 0.0, 6.0);
        let asset_pose = Transform::from_xyz(0.0, 0.0, 3.0);
        let scene_camera = app.world_mut().spawn((ViewportCamera(ViewportHost::Scene),
            Projection::default(), scene_pose, GlobalTransform::from(scene_pose))).id();
        let asset_camera = app.world_mut().spawn((ViewportCamera(ViewportHost::Asset),
            Projection::default(), asset_pose, GlobalTransform::from(asset_pose))).id();
        app.insert_resource(SceneEditorViewportState {
            _image: default(), camera: scene_camera, center: Vec3::ZERO,
            scene_center: Vec3::ZERO, scene_half_extents: Vec3::ONE, extent: 1.0,
            yaw: 0.0, pitch: 0.0, framed_scene_id: None, render_size: UVec2::ONE,
        }).insert_resource(AssetPreviewState { camera: Some(asset_camera), ..default() })
            .init_resource::<PointerResult>().add_systems(Update, capture_pointer);
        let window = app.world_mut().spawn((Window::default(), PrimaryWindow)).id();
        for (host, size) in [(ViewportHost::Scene, 600.0), (ViewportHost::Asset, 300.0)] {
            let mut canvas = app.world_mut().spawn((ViewportCanvas(host),
                ComputedNode { size: Vec2::splat(size), inverse_scale_factor: 1.0, ..default() },
                RelativeCursorPosition { cursor_over: true, normalized: Some(Vec2::ZERO) },
                UiInteraction::Hovered));
            if host == ViewportHost::Scene { canvas.insert(DocumentCanvas); }
        }
        app.update();
        let result = app.world().resource::<PointerResult>();
        assert_eq!(result.scene, Some((Vec2::splat(600.0), Vec3::Z * 6.0)));
        assert_eq!(result.asset, Some((Vec2::splat(300.0), Vec3::Z * 3.0)));
        assert!(result.scene_ray && result.asset_ray);
        assert_eq!(result.document, [Some(true), None]); // 文件侧栏可以导航，不可接管文档手势。

        let axis = app.world_mut().spawn((SceneEditorOrientationAxisRoot, ViewportHost::Scene,
            Node::default(), RelativeCursorPosition { cursor_over: true, normalized: Some(Vec2::ZERO) })).id();
        app.update();
        let result = app.world().resource::<PointerResult>();
        assert!(!result.scene_ray && result.asset_ray); // 场景浮层不能阻止资产画布。
        assert_eq!(result.document, [Some(false), None]); // 浮层上保留已捕获的帧，禁止新起手。
        app.world_mut().despawn(axis);
        let rail = app.world_mut().spawn((feathrise_editor_ui::viewport_tools::ToolRail::default(), ViewportHost::Asset,
            Node::default(), RelativeCursorPosition { cursor_over: true, normalized: Some(Vec2::ZERO) })).id();
        app.update();
        let result = app.world().resource::<PointerResult>();
        assert!(result.scene_ray && !result.asset_ray); // 蒙皮、姿势和对象竖栏共享一次鼠标门。
        app.world_mut().despawn(rail);
        app.world_mut().resource_mut::<AssetPreviewState>().camera = Some(scene_camera);
        app.update();
        assert!(app.world().resource::<PointerResult>().asset.is_none()); // 不能使用另一宿主的相机。
        app.world_mut().resource_mut::<AssetPreviewState>().camera = Some(asset_camera);
        let duplicate = app.world_mut().spawn((ViewportCanvas(ViewportHost::Asset),
            ComputedNode { size: Vec2::splat(300.0), inverse_scale_factor: 1.0, ..default() },
            RelativeCursorPosition::default(), UiInteraction::Hovered)).id();
        app.update();
        assert!(app.world().resource::<PointerResult>().asset.is_none()); // 同宿主不唯一时失败关闭。
        app.world_mut().despawn(duplicate);
        app.world_mut().get_mut::<Window>(window).unwrap().focused = false;
        app.update();
        let result = app.world().resource::<PointerResult>();
        assert!(result.scene.is_some() && result.asset.is_some()); // 可继续读取拖动帧，但不能开始射线交互。
        assert!(!result.scene_ray && !result.asset_ray);
    }

    #[test]
    fn modal_focus_and_external_capture_block_view_controls_without_closing_the_editor() {
        let mut app = App::new();
        app.insert_resource(SceneEditorState { open: true, ..default() })
            .insert_resource(SceneEditorViewportState {
                _image: default(), camera: Entity::PLACEHOLDER, center: Vec3::ZERO,
                scene_center: Vec3::ZERO, scene_half_extents: Vec3::ONE, extent: 1.0,
                yaw: 0.0, pitch: 0.0, framed_scene_id: None, render_size: UVec2::ONE,
            })
            .init_resource::<SceneEditorNumericScrubMouseGuard>()
            .init_resource::<SceneEditorSettingsState>()
            .init_resource::<SceneEditorLayoutState>()
            .init_resource::<ActiveNumericInput>()
            .init_resource::<AssetPreviewNavigation>()
            .init_resource::<Available>()
            .add_systems(Update, check);
        let window = app.world_mut().spawn((Window::default(), PrimaryWindow)).id();
        app.update();
        assert!(app.world().resource::<Available>().0);
        app.world_mut().resource_mut::<SceneEditorSettingsState>().open = true;
        app.update();
        assert!(!app.world().resource::<Available>().0);
        app.world_mut().resource_mut::<SceneEditorSettingsState>().open = false;
        app.world_mut().resource_mut::<ActiveNumericInput>().entity = Some(Entity::PLACEHOLDER);
        app.update();
        assert!(!app.world().resource::<Available>().0);
        app.world_mut().resource_mut::<ActiveNumericInput>().entity = None;
        app.world_mut().resource_mut::<SceneEditorLayoutState>().owns_mouse_this_frame = true;
        app.update();
        assert!(!app.world().resource::<Available>().0);
        app.world_mut().resource_mut::<SceneEditorLayoutState>().owns_mouse_this_frame = false;
        app.world_mut().resource_mut::<AssetPreviewNavigation>().mouse_captured = true;
        app.update();
        assert!(!app.world().resource::<Available>().0);
        app.world_mut().resource_mut::<AssetPreviewNavigation>().mouse_captured = false;
        app.world_mut().resource_mut::<SceneEditorState>().suppress_world_pick_this_frame = true;
        app.update();
        assert!(!app.world().resource::<Available>().0);
        app.world_mut().resource_mut::<SceneEditorState>().suppress_world_pick_this_frame = false;
        app.world_mut().get_mut::<Window>(window).unwrap().focused = false;
        app.update();
        assert!(!app.world().resource::<Available>().0);
        app.world_mut().get_mut::<Window>(window).unwrap().focused = true;
        app.update();
        assert!(app.world().resource::<Available>().0);
        assert!(app.world().resource::<SceneEditorState>().open);
    }

    #[test]
    fn object_focus_uses_local_geometry_and_current_world_transform() {
        let node = AssetPreviewSceneNode {
            entity: Entity::PLACEHOLDER,
            local_bounds: Some(AssetPreviewModelBounds {
                minimum: Vec3::new(0.0, -2.0, -3.0), maximum: Vec3::new(2.0, 2.0, 3.0),
            }),
        };
        let transform = GlobalTransform::from(Transform::from_xyz(10.0, 0.0, 0.0)
            .with_rotation(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2))
            .with_scale(Vec3::splat(2.0)));
        let (center, half) = node_frame(&node, &transform, Vec3::splat(50.0)).unwrap();
        assert!(center.distance(Vec3::new(10.0, 0.0, -2.0)) < 1e-5);
        assert!(half.distance(Vec3::new(6.0, 4.0, 2.0)) < 1e-5);
        let bone = AssetPreviewSceneNode { local_bounds: None, ..node };
        assert_eq!(node_frame(&bone, &transform, Vec3::splat(6.0)), Some((Vec3::new(10.0, 0.0, 0.0), Vec3::splat(2.0))));
    }
}
