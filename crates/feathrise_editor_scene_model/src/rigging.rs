//! 绑骨和场景文件工具共用当前模型判定，场景只需提供模态状态与树选区。
use bevy::{ecs::system::SystemParam, gltf::Gltf, prelude::*, window::PrimaryWindow};
use feathrise_editor_animation_model::media::*;
use feathrise_editor_core::{PresetWorkspaceState, SceneEditorNumericScrubMouseGuard};
use feathrise_editor_documents_model::session::DocumentState;
use feathrise_editor_glb_model::rigging::{resources::{RiggingState,Session}, types::*};
use crate::{sidebars::{EditorRightSidebarTab, SceneEditorSidebarState}, workbench::SceneEditorLayoutState};
use std::path::{Path,PathBuf};

#[derive(Resource, Clone, Copy)]
pub struct RigScenes {
    pub sidebar_page: fn() -> Box<dyn Scene>,
    pub launch: fn() -> Box<dyn Scene>,
    pub manual_entry: fn() -> Box<dyn Scene>,
    pub motion_properties_host: fn() -> Box<dyn Scene>,
}

#[derive(Resource, Default, Clone, Copy, PartialEq, Eq)]
pub struct RigHost {
    pub active: bool,
    pub can_input: bool,
    pub selected: bool,
    pub owns_properties: bool,
    pub requested: bool,
}

/// 同帧交还给宿主的文件操作，不让绑定任务持有目录或工作台会话。
#[derive(Message)]
pub enum RigWorkspaceAction {
    Motion { root: PathBuf, path: String, generation: u64, active_tab: Option<u64> },
    Launch { path: String, mounted: bool, picking_reference: bool, central: bool },
}

#[derive(Message)]
pub struct RigPublished { pub path: String, pub follow: bool }

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RigStage { Actions, Landmarks, Manual, Poll, Sidebar, Present, Humanoid }

#[derive(SystemParam)]
struct ReferenceContext<'w> {
    media: Option<Res<'w, AssetPreviewWorkspace>>,
    preview: Option<Res<'w, AssetPreviewState>>,
    documents: Option<Res<'w, DocumentState>>,
    workspace: Option<Res<'w, PresetWorkspaceState>>,
}

impl ReferenceContext<'_> {
    fn matches(&self, session: &Session) -> bool {
        let (Some(media), Some(preview), Some(documents), Some(workspace)) = (
            self.media.as_deref(), self.preview.as_deref(), self.documents.as_deref(), self.workspace.as_deref(),
        ) else { return false };
        let source = &session.source;
        session.reference_mode()
            && media.model_tool_target(workspace.active_tab)
                .is_some_and(|(tab, path)| preview.selected_tab == Some(tab) && path == source.path)
            && documents.asset_root() == source.root.as_path()
            && preview.selected_path.as_deref() == Some(source.path.as_str())
            && matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. })
            && preview.model.as_ref().is_some_and(|model| {
                model.generation == source.generation && model.target == AssetPreviewModelTarget::Scene0
            })
    }
}

/// 左侧文件行进入绑骨选引用时，普通资产选择仍指向当前工作对象。
#[derive(SystemParam)]
pub struct RigReferenceInput<'w> {
    state: Option<ResMut<'w, RiggingState>>,
    context: ReferenceContext<'w>,
}

impl RigReferenceInput<'_> {
    pub fn select(&mut self, path: &str) -> bool {
        let Some(state) = self.state.as_deref_mut().filter(|state| state.panel_open) else { return false };
        let busy = state.work.is_some();
        let marker_drag = state.owns_mouse();
        let Some(session) = state.session.as_mut().filter(|session| self.context.matches(session)) else {
            return false;
        };
        // 检测期间只暂存点击。生成期间冻结引用，继续吞掉双击，避免打开文件中断绑定。
        if !marker_drag && (!busy || matches!(session.notice, Notice::Inspecting)) {
            session.choose_reference(path);
        }
        true
    }
}

#[derive(SystemParam)]
pub struct RigReferenceRows<'w> {
    state: Option<Res<'w, RiggingState>>,
    context: ReferenceContext<'w>,
}

impl RigReferenceRows<'_> {
    pub fn active(&self) -> bool {
        self.state.as_deref().filter(|state| state.panel_open)
            .and_then(|state| state.session.as_ref()).is_some_and(|session| self.context.matches(session))
    }

    pub fn selected<'a>(&'a self, ordinary: Option<&'a str>) -> Option<&'a str> {
        let session = self.state.as_deref().filter(|state| state.panel_open)
            .and_then(|state| state.session.as_ref()).filter(|session| self.context.matches(session));
        session.map_or(ordinary, |session| session.reference_path.as_deref())
    }
}

#[derive(SystemParam)]
pub struct Context<'w, 's> {
    pub preview: Res<'w, AssetPreviewState>,
    documents: Res<'w, DocumentState>,
    media: Res<'w, AssetPreviewWorkspace>,
    workspace: Res<'w, PresetWorkspaceState>,
    pub host: Res<'w, RigHost>,
    sidebar: Res<'w, SceneEditorSidebarState>,
    gltfs: Option<Res<'w, Assets<Gltf>>>,
    layout: Option<Res<'w, SceneEditorLayoutState>>,
    numeric: Option<Res<'w, feathrise_editor_ui::ActiveNumericInputScrub>>,
    host_overlay: Option<Res<'w, feathrise_editor_core::EditorHostOverlay>>,
    pub mouse_guard: Option<Res<'w, SceneEditorNumericScrubMouseGuard>>,
    windows: Query<'w, 's, &'static Window, With<PrimaryWindow>>,
}

impl Context<'_, '_> {
    pub fn asset_root(&self) -> &Path {
        self.documents.asset_root()
    }

    pub fn can_pick_project_animation(&self, file_window: bool) -> bool {
        self.host.active
            && (file_window || self.sidebar.assets_browser_visible())
            && (file_window || self.layout.as_ref().is_none_or(|layout| layout.content_shown()))
            && (file_window || self.mouse_guard.as_ref().is_none_or(|guard| !guard.blocked()))
            && self.can_input()
    }

    pub fn central(&self) -> bool {
        self.media.model_tool_target(self.workspace.active_tab).is_some()
    }

    pub fn active_tab_id(&self) -> Option<u64> {
        self.media.model_tool_target(self.workspace.active_tab).map(|(id, _)| id)
    }

    /// 空 GLB 也可以先创建骨架，手动编辑不依赖人形检测和已有网格。
    pub fn manual_path(&self) -> Option<&str> {
        let (tab, path) = self.media.model_tool_target(self.workspace.active_tab)?;
        (self.host.active
            && self.preview.selected_tab == Some(tab) && self.preview.selected_path.as_deref() == Some(path)
            && self.preview.external_preview.is_none()
            && Path::new(path).extension()?.eq_ignore_ascii_case("glb")).then_some(path)
    }

    pub fn world_from_model(&self) -> Mat4 {
        self.media.scene_animation.as_ref().filter(|_| self.preview.scene_tool_active())
            .map_or(Mat4::IDENTITY, |target| target.world)
    }

    pub fn rigging_sidebar_shown(&self) -> bool {
        self.sidebar.right == EditorRightSidebarTab::Rigging
            && self.inspector_shown()
    }

    pub fn owns_properties(&self) -> bool {
        self.host.owns_properties
    }

    pub fn motion_properties_shown(&self) -> bool {
        self.sidebar.right == EditorRightSidebarTab::Assets
            && self.inspector_shown()
            && self.owns_properties()
    }

    pub fn inspector_shown(&self) -> bool {
        self.layout.as_ref().is_none_or(|layout| layout.inspector_shown())
    }

    pub fn candidate(&self) -> Option<Candidate<'_>> {
        let path = self.preview.selected_path.as_deref()?;
        let root = self.documents.asset_root();
        if root.as_os_str().is_empty()
            || !self.host.active
            || self.preview.external_preview.is_some()
            || !matches!(
                self.preview.content,
                AssetPreviewContent::Model {
                    phase: AssetPreviewPhase::Ready,
                    ..
                }
            )
            || !Path::new(path)
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("glb"))
        {
            return None;
        }
        // 场景挂载和独立文件都只认活动文档，侧栏选取参考动作不会改变绑骨对象。
        let visible = if let Some((tab, active)) = self.media.model_tool_target(self.workspace.active_tab) {
            self.preview.selected_tab == Some(tab) && active == path
        } else {
            self.preview.scene_animation_tab.is_none()
                && self.sidebar.right == EditorRightSidebarTab::Assets
                && self.inspector_shown()
                && self.host.selected
        };
        if !visible {
            return None;
        }
        let model = self.preview.model.as_ref()?;
        if model.target != AssetPreviewModelTarget::Scene0 || model.scene_mesh_count == 0 {
            return None;
        }
        let gltf = self.gltfs.as_ref()?.get(&model.catalog.gltf)?;
        let entry = if gltf.skins.is_empty() {
            Entry::Unskinned
        } else {
            Entry::Skinned
        };
        Some(Candidate {
            root,
            path,
            generation: model.generation,
            entry,
        })
    }

    pub fn can_input(&self) -> bool {
        self.host.can_input
            && self
                .numeric
                .as_ref()
                .is_none_or(|numeric| numeric.entity.is_none())
            && self
                .host_overlay
                .as_ref()
                .is_none_or(|overlay| !overlay.active)
            && self.windows.single().is_ok_and(|window| window.focused)
    }
}

use crate::tree::{SceneMenuAction, TreeItemBinding};
use feathrise_editor_animation_model::{
    data::{AnimationDocument, BoneCollectionEdit, HumanoidSpec, JointEdit},
    motion::MotionRequest,
};
use std::sync::Arc;

/// 资产目录菜单归宿主，表单的输入、显示和当前文档检查归绑定插件。
#[derive(Resource, Default)]
pub struct HumanoidHost {
    pub enabled: bool,
    pub open: Option<(TreeItemBinding, SceneMenuAction)>,
    pub waiting: bool,
}

#[derive(Component, Clone, Default)]
pub struct HumanoidPanel;
#[derive(Component)]
pub struct HumanoidStatus;

#[derive(Message)]
pub enum HumanoidSubmit {
    Status(String),
    Shape { binding: TreeItemBinding, source: Arc<AnimationDocument>, spec: HumanoidSpec },
    Motions { binding: TreeItemBinding, request: MotionRequest },
}

/// 只把本次结构更改和来源交给宿主，提交前仍须按当前树身份核实写入权限。
#[derive(Message)]
pub enum ManualSubmit {
    Status(String),
    Edit { source: Arc<AnimationDocument>, edit: Option<JointEdit>, pending: Option<usize> },
    Collection { source: Arc<AnimationDocument>, edit: BoneCollectionEdit },
}
