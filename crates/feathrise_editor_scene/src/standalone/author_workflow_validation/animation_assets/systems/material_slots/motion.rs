//! 复用共享网格的窗口夹具，沿原时间轴和数字框写入动画，独立读盘并换路径重开。

use super::*;
use crate::standalone::validation_fixture::{open_scene_tree, type_numeric, ui_visible};
use feathrise_editor_animation::{AnimationNumericField as Field, AnimationNumericInput};
use feathrise_editor_ui::NumericInputDisabled;

const SAVED: &str = "independent-motion/material-slots.glb";
const INPUTS: [(Field, f32); 4] = [
    (Field::Color(0), 0.125), (Field::Color(1), 0.75), (Field::Color(2), 0.25), (Field::Roughness, 0.375),
];
const DISPLAYED: [u8; 4] = [2, 2, 0, 0];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stage {
    Tree(bool), Select(bool), Open(bool), Edit, Channel(usize), Click(usize), Type(usize), Check(usize),
    Frame(bool), Picture(bool), Save, Read, Next, Restore,
}

fn field(world: &mut World, index: usize) -> Option<Entity> {
    let revision = world.resource::<AnimationEditorState>().revision;
    world.query_filtered::<(Entity, &AnimationNumericInput), Without<NumericInputDisabled>>().iter(world)
        .find_map(|(entity, input)| (input.field == INPUTS[index].0 && input.binding == revision
            && ui_visible(world, entity)).then_some(entity))
}

fn channel(author: &AnimationEditorState, index: usize) -> Option<usize> {
    let path = if index == 3 { "roughnessFactor" } else { "baseColorFactor" };
    author.current()?.document.clips.first()?.channels.iter().position(|c| c.node == 0 && c.path == path)
}

fn published(world: &World, clip: usize) -> bool {
    let author = world.resource::<AnimationEditorState>();
    let runtime = world.resource::<PreviewRuntime>();
    let binding = world.resource::<BindingState>();
    binding.active && binding.embedded() && runtime.complete && !author.busy() && !author.playing
        && author.current().is_some_and(|s| s.clip == clip && s.position == 0.0
            && runtime.published_pose.as_ref().is_some_and(|pose| pose.matches_session(s) && pose.time == 0.0))
}

pub(super) fn advance(world: &mut World, probe: &mut Probe, fixture: &mut Fixture, paths: &Paths, stage: Stage)
    -> Result<bool, String>
{
    use Stage::*;
    use bridge::AnimationCommand::{NextClip, ToggleEditing};
    let ready = bridge::input_ready(world);
    let next = match stage {
        // 新路径先显示磁盘模型，再采用作者文档。等两者一致再点片段，避免按下时仍是上一版目录。
        Tree(reopened) if expanded_model_ready(world, if reopened { SAVED } else { REOPENED })
            && ready && super::published(world) && open_scene_tree(world)? => Select(reopened),
        Select(reopened) if click_tree_item(world, fixture, ContentKind::Animation, 0)? => Open(reopened),
        Open(reopened) => {
            let button = bridge::composition_button(world, "open-clip");
            if !click_property_button(world, fixture, "OpenMaterialClip", button)? { return Ok(false); }
            if reopened { Frame(true) } else { Edit }
        }
        Edit if click_animation_button(world, fixture, ToggleEditing)? => Channel(0),
        Channel(index) if ready => {
            let author = world.resource::<AnimationEditorState>();
            if !author.editable() || author.playing || author.position() != 0.0 { return Ok(false); }
            let row = channel(author, index).ok_or("网格平移轨缺少材质通道")?;
            bridge::select_channel(world, bridge::KeyIdentity { clip: 0, channel: row, key: 0 })?;
            Click(index)
        }
        Click(index) if click_window_button(world, fixture, "ClickMaterialField", |w| field(w, index))? => Type(index),
        Type(index) => {
            let entity = field(world, index);
            if !type_numeric(world, entity, &INPUTS[index].1.to_string())? { return Ok(false); }
            Check(index)
        }
        Check(index) if ready => {
            let author = world.resource::<AnimationEditorState>();
            let Some(session) = author.current().filter(|s| s.cursor > index) else { return Ok(false); };
            let row = channel(author, index).ok_or("材质轨被替换")?;
            let keys = &session.document.clips[0].channels[row].keys;
            let axis = if index == 3 { 0 } else { index };
            if session.cursor != index + 1 || keys.len() != 1 || keys[0].time != 0.0 || keys[0].value.get(axis) != Some(&INPUTS[index].1) {
                return Err(format!("材质输入 {index} 未生成唯一的当前帧关键帧和单笔历史"));
            }
            match index { 0 | 1 => Click(index + 1), 2 => Channel(3), _ => Frame(false) }
        }
        Frame(reopened) if published(world, 0) => {
            let author = world.resource::<AnimationEditorState>();
            let path = if reopened { SAVED } else { REOPENED };
            let Some(session) = author.current().filter(|_| author.source() == Some(paths.assets.join(path).as_path())) else { return Ok(false); };
            if reopened && (session.dirty() || session.cursor != 0 || author.editable()) { return Err("材质动画重开应为干净预览".into()); }
            if colors(world, path) != Some(DISPLAYED) { return Ok(false); }
            probe.proof[if reopened { "animation_reopened" } else { "animation_preview" }] = json!(DISPLAYED);
            capture_mode(world, if reopened { "glb-material-motion-reopened.png" } else { "glb-material-motion.png" })?;
            Picture(reopened)
        }
        Picture(reopened) if mode_captured(world)? => if reopened { Next } else { Save },
        Save if click_document_button(world, fixture, EditorAction::Save)? => Read,
        Read if probe.read.is_none() => {
            let Some(result) = bridge::animation_probe(world, &paths.assets.join(REOPENED), None)? else { return Ok(false); };
            if let Some(Err(error)) = result.save_receipt { return Err(error); }
            if result.save_receipt.is_none() || result.dirty { return Ok(false); }
            let root = paths.assets.clone();
            probe.read = Some(IoTaskPool::get().spawn(async move { read_motion(&root) }));
            return Ok(false);
        }
        Read => {
            let Some(done) = probe.read.as_mut().and_then(check_ready) else { return Ok(false); };
            probe.proof["animation_saved"] = done?;
            reveal_asset(world, SAVED)?;
            Tree(true)
        }
        Next if click_animation_button(world, fixture, NextClip)? => Restore,
        Restore if published(world, 1) && colors(world, SAVED) == Some(NEW) => {
            probe.proof["animation_restored"] = json!(NEW);
            fixture.created_clip_proof.as_mut().ok_or("缺少动画回执")?["material_slots"] = probe.proof.clone();
            return Ok(true);
        }
        _ => return Ok(false),
    };
    trace(fixture, json!({"kind":"material_motion","step":format!("{stage:?}")}));
    probe.step = Step::Motion(next);
    Ok(false)
}

/// 直接检查 GLB JSON，验证动画键归属、原生平移轨和另一片段，避免仅靠同一读写器自证。
fn read_motion(root: &std::path::Path) -> Result<Value, String> {
    let bytes = std::fs::read(root.join(REOPENED)).map_err(|e| e.to_string())?;
    let glb = gltf::Glb::from_slice(&bytes).map_err(|e| e.to_string())?;
    let doc: Value = serde_json::from_slice(&glb.json).map_err(|e| e.to_string())?;
    let tracks = &doc["animations"][0]["extras"]["feathrise_material_tracks"];
    if *tracks != json!({"node:0":{
        "color":[{"time":0.0,"value":[0.125,0.75,0.25]}],
        "roughness":[{"time":0.0,"value":[0.375,0.0,0.0]}]
    }}) || doc["animations"][0]["channels"][0]["target"] != json!({"node":0,"path":"translation"})
        || !doc["animations"][1]["extras"]["feathrise_material_tracks"].is_null()
    { return Err(format!("保存后的原生变换或节点材质轨不符：{tracks}")); }
    let dest = root.join(SAVED);
    std::fs::create_dir(dest.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(dest, bytes).map_err(|e| e.to_string())?;
    Ok(tracks.clone())
}
