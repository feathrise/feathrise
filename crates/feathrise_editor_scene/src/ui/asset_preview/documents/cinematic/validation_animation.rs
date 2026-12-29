//! 通过已有 GLB 作者写入器生成升降台片段。实窗使用时间轴原输入、片段选择器和编辑器公共历史。

use feathrise_editor_scene_glb::motion::SceneMotionGlb;
use super::{policy_validation::END, *};
use crate::authoring::scene_motion::{
    SceneMotionDocument, SceneMotionKey, SceneMotionPlayback, SceneMotionTrack,
};
use feathrise_cinematic::SceneAnimationAction::{self, Pause, Play, Resume};
use feathrise_scene::ScenePlacementInstance;
use feathrise_scene_content::{ScenePlacementAssetTarget, ScenePlacementsAsset};
use feathrise_scene_glb::write_scene_placements_glb;
use std::path::Path;

const PLATFORM: &str = "cinematic-animation-platform";

/// 宿主仅在本轮独占的夹具中调用，返回可独立验证的已保存片段 ID。
pub fn seed_cinematic_animation(placements: &mut ScenePlacementsAsset, path: &str) -> Result<(Vec<u8>, String), String> {
    placements.placements.push(serde_json::from_value(json!({
        "id": PLATFORM, "asset_path": "", "asset_target": ScenePlacementAssetTarget::DEFAULT_CUBOID,
        "translation": [9.0, 2.0, 3.0], "yaw_degrees": 0.0, "scale": [1.0, 1.0, 1.0],
    })).map_err(|error| error.to_string())?);
    let bytes = write_scene_placements_glb(placements, path, None)?;
    let path = Path::new(path);
    let mut motion = SceneMotionDocument::from_glb(path, bytes.clone(), placements)?;
    motion.create("验收升降台")?;
    let id = motion.active_clip_id().ok_or("升降台片段创建后缺少 ID")?.to_owned();
    motion.replace(PLATFORM, Some(SceneMotionTrack {
        placement_id: PLATFORM.into(),
        duration_seconds: 2.0,
        playback: SceneMotionPlayback::Once,
        position: vec![
            SceneMotionKey { time: 0.0, value: [10.0, 2.0, 3.0] },
            SceneMotionKey { time: 2.0, value: [18.0, 2.0, 3.0] },
        ],
        rotation: Vec::new(),
        scale: Vec::new(),
        material: default(),
        curves: Default::default(), supports_material: true,
        collider: None,
    }));
    let (bytes, _) = motion.encode_glb(path, bytes, placements, false)?;
    Ok((bytes, id))
}

const CUES: [(&str, SceneAnimationAction); 3] = [("0.5", Play), ("1.25", Pause), ("2.5", Resume)];

pub(super) fn has_cues(world: &World, count: usize) -> bool {
    stable(world) && studio(world).film.is_some_and(|film| {
        matches!(film.scene_animations.as_slice(), [track]
            if track.instance.is_none() && track.cues.len() == count
                && track.cues.iter().zip(CUES).all(|(cue, (time, action))|
                    cue.action == action && cue.time.to_string() == time))
    })
}

pub(super) fn at_x(world: &mut World, x: f32) -> bool {
    world.query::<(&ScenePlacementInstance, &Transform, &InheritedVisibility)>().iter(world)
        .any(|(placement, transform, visible)| {
            placement.is_active() && placement.scene_id().as_str() == SCENE_ID && placement.id() == PLATFORM
                && visible.get() && (transform.translation.x - x).abs() < 0.08
        })
}

fn cue(world: &mut World, r: &mut Run, w: Entity, local: usize, time: &str, command: SceneAnimationAction) -> bool {
    use feathrise_editor_documents_model::session::cinematic::components::Entry;
    match local {
        0 => select_lane(world, r, w, Lane::Animation),
        1 => action(world, r, w, Action::PickSceneAnimation),
        2 => {
            let entry = visible(world, |entry: &Entry| *entry == Entry::Clip(0));
            click(world, &mut r.click, w, entry)
        }
        3 => set(world, Field::At, time),
        4 => action(world, r, w, Action::SceneAnimationAction(command)),
        5 => action(world, r, w, Action::New),
        _ => false,
    }
}

fn history(world: &mut World, r: &mut Run, w: Entity, action: EditorAction, count: usize) -> bool {
    // 公共命令可能在点击同帧开始重建时间轴。以重建后的演出内容为回执。
    if has_cues(world, count) {
        r.hover.take();
        return true;
    }
    public_action(world, r, w, action);
    false
}

pub(super) fn step(world: &mut World, r: &mut Run, w: Entity) -> Result<bool, String> {
    if !stable(world) {
        return Ok(false);
    }
    Ok(match r.stage - END {
        n @ 0..=17 => {
            let (time, command) = CUES[n / 6];
            cue(world, r, w, n % 6, time, command)
        }
        18 => has_cues(world, 3),
        19 => history(world, r, w, EditorAction::Undo, 2),
        20 => history(world, r, w, EditorAction::Redo, 3),
        21 => public_action(world, r, w, EditorAction::Save),
        22 => world.resource::<DocumentState>().current()
            .is_some_and(|doc| !doc.dirty() && doc.status.contains("已保存")),
        23 => drag_playhead(world, r, w, 0.75),
        24 => at_x(world, 11.0),
        25 => drag_playhead(world, r, w, 1.75),
        26 => at_x(world, 13.0),
        27 => drag_playhead(world, r, w, 2.25),
        28 => {
            if !at_x(world, 13.0) { return Ok(false); }
            let Some(shot) = evidence::capture(world, &mut r.capture, &r.work.join("cinematic-animation.png"))?
            else { return Ok(false); };
            r.animation_shot = Some(shot);
            true
        }
        29 => drag_playhead(world, r, w, 3.25),
        30 => at_x(world, 16.0),
        31 => drag_playhead(world, r, w, 0.25),
        32 => {
            if at_x(world, 9.0) {
                finish(world, r, None);
            }
            false
        }
        _ => return Err("未知演出动画轨验收阶段".into()),
    })
}
