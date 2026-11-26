//! 控制器草稿挂到原资产预览实际骨架。只把输入写入这一个专用实例，不推进玩法角色。

use super::{Studio, active};
use crate::ui::asset_preview::types::{AssetPreviewContent, AssetPreviewPhase, AssetPreviewState};
use crate::ui::asset_preview::documents::DocumentState;
use bevy::prelude::*;
use feathrise_scene::character_animation::{
    ControllerAsset, ControllerBinding, ControllerInputs, Value, resolve_controller_player,
};

#[derive(Resource, Default)]
pub(crate) struct ControllerPreviewRequest {
    pub(crate) host: Option<Entity>,
    pub(crate) model: Option<String>,
    pub(super) rig: Option<Entity>,
    player: Option<Entity>,
    generation: Option<u64>,
    inputs: Option<(u64, bool)>,
    asset: Handle<ControllerAsset>,
    pub(super) notice: Option<String>,
}

pub(super) fn apply(
    mut commands: Commands,
    mut studio: ResMut<Studio>,
    docs: Res<DocumentState>,
    editor: Res<crate::resources::SceneEditorState>,
    mut request: ResMut<ControllerPreviewRequest>,
    preview: Option<Res<AssetPreviewState>>,
    hosts: Query<Entity, With<super::view::ControllerPreviewHost>>,
    players: Query<(), With<AnimationPlayer>>,
    mut inputs: Query<&mut ControllerInputs>,
) {
    let host = hosts.single().ok();
    let model = studio.definition.as_ref().and_then(|def| def.preview_model.as_ref());
    let Some((preview, model, host)) = preview.as_deref().zip(model).zip(host)
        .map(|((preview, model), host)| (preview, model, host))
        .filter(|_| editor.open && active(&docs).is_some())
    else {
        if let Some(root) = request.rig {
            commands.entity(root).try_remove::<(ControllerBinding, ControllerInputs)>();
        }
        if request.host.is_some() || request.model.is_some() {
            *request = ControllerPreviewRequest::default();
        }
        return;
    };
    if request.host != Some(host) { request.host = Some(host); }
    if request.model.as_deref() != Some(model.as_str()) {
        request.model = Some(model.clone());
    }
    let ready = preview.selected_path.as_ref() == Some(model)
        && matches!(&preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. });
    let root = ready.then(|| preview.scene_root()).flatten();
    let Some(root) = root else {
        request.rig = None;
        request.player = None;
        request.generation = None;
        request.inputs = None;
        request.notice = (!preview.status.is_empty()).then(|| preview.status.clone());
        return;
    };
    let generation = preview.model.as_ref().map(|model| model.generation);
    if request.rig != Some(root) || request.generation != generation
        || request.player.is_some_and(|player| !players.contains(player))
    {
        request.player = None;
        request.rig = Some(root);
        request.generation = generation;
        request.asset = Handle::default();
        request.inputs = None;
        // 骨架只在完整 Scene0 换代时解析。模型没有内嵌动作时，SDK 仍可按实际蒙皮创建播放器。
        commands.queue(move |world: &mut World| {
            let current = world.get_resource::<ControllerPreviewRequest>()
                .is_some_and(|request| request.rig == Some(root) && request.generation == generation)
                && world.get_resource::<AssetPreviewState>()
                    .is_some_and(|preview| preview.scene_root() == Some(root));
            if !current { return; }
            let result = resolve_controller_player(world, root);
            let mut request = world.resource_mut::<ControllerPreviewRequest>();
            match result {
                Ok(player) => {
                    request.player = Some(player);
                    request.notice = None;
                }
                Err(error) => request.notice = Some(error),
            }
        });
        return;
    }
    let Some(player) = request.player else {
        return;
    };
    if request.notice.is_some() { request.notice = None; }
    if request.asset != studio.asset {
        commands.entity(root).try_insert(ControllerBinding::new(studio.asset.clone(), player));
        request.asset = studio.asset.clone();
    }
    let desired = (studio.parameters_revision, studio.playing);
    if request.inputs == Some(desired) && studio.trigger.is_none() && !studio.step && inputs.contains(root) {
        return;
    }
    if let Ok(mut live) = inputs.get_mut(root) {
        set_inputs(&mut studio, &mut live);
    } else {
        let mut input = ControllerInputs::default();
        set_inputs(&mut studio, &mut input);
        commands.entity(root).try_insert(input);
    }
    request.inputs = Some(desired);
}

fn set_inputs(studio: &mut Studio, live: &mut ControllerInputs) {
    live.set_preview_clock(true);
    live.set_paused(!studio.playing);
    if let Some(definition) = studio.definition.as_ref() {
        for parameter in &definition.parameters {
            match studio.values.get(&parameter.id).unwrap_or(&parameter.default) {
                Value::Bool(value) => { live.set_bool(&parameter.id, *value); }
                Value::Float(value) => { live.set_float(&parameter.id, *value); }
                Value::Trigger => {}
            }
        }
    }
    if let Some(trigger) = studio.trigger.take() { live.trigger(&trigger); }
    if std::mem::take(&mut studio.step) { live.step(1. / 60.); }
}
