//! 动画挂载的只读查询，供树、场景拾取及绘制判断实际显示的实例。
use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_scene_content::SceneId;
use crate::{
    media::{AssetPreviewContent, AssetPreviewPhase, AssetPreviewState, AssetPreviewWorkspace},
    preview::PreviewRuntime,
    resources::{AnimationEditorState, BindingState},
    types::ModelBank,
};

/// 仅替换工具或动画已经接管显示的原件。其余同源实例、绑定等待与退役空档仍显示原件。
#[derive(SystemParam)]
pub struct AnimatedPlacement<'w> {
    media: Option<Res<'w, AssetPreviewWorkspace>>,
    binding: Option<Res<'w, BindingState>>,
    preview: Option<Res<'w, AssetPreviewState>>,
    animation: Option<Res<'w, AnimationEditorState>>,
    runtime: Option<Res<'w, PreviewRuntime>>,
}

impl AnimatedPlacement<'_> {
    pub fn temporary_pose_owner(&self, scene: &SceneId) -> Option<&str> {
        let target = self.media.as_ref()?.scene_animation.as_ref()?;
        (!target.model_tool && &target.scene == scene && self.animation.as_ref()?.current()?.pose.is_some())
            .then_some(target.instance.as_str())
    }

    pub fn selected_joint(&self, scene: &SceneId, instance: &str) -> Option<&str> {
        let target = self.media.as_ref()?.scene_animation.as_ref()?;
        if target.model_tool || &target.scene != scene || target.instance != instance { return None; }
        let session = self.animation.as_ref()?.current()?;
        let node = session.selected_node.filter(|node| session.metadata.joints.contains(node))?;
        Some(&session.document.nodes.get(node)?.name)
    }

    pub fn displayed_bank(&self, original: Entity) -> Option<&ModelBank> {
        if self.media.as_ref()?.scene_tool_active() || self.replaced_root()? != original { return None; }
        self.binding.as_ref()?.banks.get(self.runtime.as_ref()?.front)
    }

    pub fn replaced_root(&self) -> Option<Entity> {
        let target = self.media.as_ref()?.scene_animation.as_ref()?;
        if target.model_tool {
            let preview = self.preview.as_ref()?;
            return (preview.scene_tool_active() && preview.selected_tab == Some(target.id)
                && matches!(preview.content, AssetPreviewContent::Model {
                    phase: AssetPreviewPhase::Ready, ..
                })).then_some(target.root);
        }
        let binding = self.binding.as_ref()?;
        let id = binding.identity.as_ref()?;
        (binding.active && binding.embedded() && self.preview.as_ref()?.selected_tab == Some(target.id)
            && id.revision == self.animation.as_ref()?.source_revision() && id.model == target.path)
            .then_some(target.root)
    }
}
