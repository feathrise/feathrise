//! 场景同源专项只补充全体摆放的观测。输入、重载请求、保存与重开仍走原网格验收。
use super::{ASSET_PATH, MODEL, native_mesh::{self, Step, instance_positions}};
use crate::authoring::{EditorAuthoringSession, source_glbs::SourceGlbEdits};
use bevy::prelude::*;
use feathrise_editor_animation_model::types::EmbeddedNodeIndex;
use feathrise_scene::ScenePlacementInstance;
use serde_json::{Value, json};
use std::time::Instant;

pub(in crate::standalone::validation_fixture) fn stress() -> bool {
    std::env::var("FEATHRISE_SCENE_MESH_STRESS").as_deref() == Ok("1")
        && std::env::var("FEATHRISE_SCENE_TREE_STARTUP_VALIDATION").as_deref() == Ok("mesh")
}

fn recover() -> bool {
    std::env::var("FEATHRISE_SCENE_MESH_RELOAD_VALIDATION").as_deref() == Ok("recover")
        && matches!(std::env::var("FEATHRISE_SCENE_TREE_STARTUP_VALIDATION").as_deref(), Ok("mesh" | "mesh-single"))
}

#[derive(Resource, Default)]
struct Observation {
    ids: Vec<String>,
    frames: Vec<f64>,
    expected: Option<Vec<[f32; 3]>>,
    settle: Option<Instant>,
    settle_frames: usize,
    settle_ms: Option<f64>,
    settle_sample_ms: f64,
    reload: Option<Reload>,
}

struct Reload {
    nodes: Vec<Entity>,
    edits: SourceGlbEdits,
    history: (usize, usize),
    start: Instant,
    frames: usize,
    changed_frames: usize,
    behind: usize,
    sample_ms: f64,
    elapsed_ms: Option<f64>,
}

impl Reload {
    fn preserved(&self, world: &World) -> bool {
        let session = world.resource::<EditorAuthoringSession>();
        self.history == (session.undo.len(), session.redo.len()) && session.draft.as_ref()
            .is_some_and(|d| d.source_glb_edits.verify_current(&self.edits).is_ok())
    }
}

fn fixture_ids() -> Vec<String> {
    let count = if stress() { 100 } else { 3 };
    std::iter::once(MODEL.to_owned()).chain((0..count-1).map(|i| format!("scene-tree-group-{i}"))).collect()
}

/// 取得每个活动摆放的原始节点，避免把同一批旧实体继续显示草稿当作重载成功。
fn nodes(world: &mut World, ids: &[String]) -> Option<Vec<Entity>> {
    let roots: std::collections::HashMap<_, _> = world.query::<(Entity, &ScenePlacementInstance)>().iter(world)
        .filter(|(_, p)| p.scene_id().as_str() == "M1-SAMPLE" && p.is_active() && p.asset_path() == ASSET_PATH)
        .map(|(root, p)| (p.id().to_owned(), root)).collect();
    let mut children = world.query::<&Children>();
    ids.iter().map(|id| children.query(world).iter_descendants(*roots.get(id)?)
        .find(|&node| world.get::<EmbeddedNodeIndex>(node).is_some_and(|index| index.0 == super::probe_mesh_node()))).collect()
}

pub(super) fn matches_all(world: &mut World, ids: &[String], expected: &[[f32; 3]]) -> bool {
    ids.iter().all(|id| instance_positions(world, id).as_deref() == Some(expected))
}

pub(super) fn reopened(world: &mut World) -> Option<Value> {
    let mut proof = native_mesh::reopened(world)?;
    if stress() {
        let ids = fixture_ids();
        let expected = instance_positions(world, MODEL)?;
        if !matches_all(world, &ids, &expected) { return None; }
        proof["rendered_instances"] = json!(ids.len());
    }
    Some(proof)
}

pub(super) fn advance(world: &mut World, step: &mut Step) -> Result<Option<Value>, String> {
    if !stress() && !recover() { return native_mesh::advance(world, step); }
    if !world.contains_resource::<Observation>() {
        world.insert_resource(Observation { ids: fixture_ids(), ..default() });
    }
    world.resource_scope(|world, mut obs: Mut<Observation>| obs.observe(world, step))
}

impl Observation {
    fn observe(&mut self, world: &mut World, step: &mut Step) -> Result<Option<Value>, String> {
        // 从实际拾取到最终面编辑重做。退出后的全体同步、截图和强制重载分开计量。
        if self.expected.is_none() && !matches!(step, Step::Enter | Step::Base) {
            self.frames.push(world.resource::<Time<Real>>().delta_secs_f64() * 1000.0);
            if *step == Step::Exit {
                self.expected = Some(instance_positions(world, MODEL).ok_or("缺少已确认的目标网格")?);
            }
        }
        if *step == Step::ReleaseExitRedo { self.settle = Some(Instant::now()); }
        if let Some(start) = self.settle && self.settle_ms.is_none() {
            self.settle_frames += 1;
            let sample = Instant::now();
            let ready = matches_all(world, &self.ids, self.expected.as_deref().ok_or("未采集编辑后的可见几何")?);
            self.settle_sample_ms += sample.elapsed().as_secs_f64() * 1000.0;
            if ready {
                self.settle_ms = Some(start.elapsed().as_secs_f64() * 1000.0);
            }
        }
        if *step == Step::Finished && self.reload.is_none() {
            if self.settle_ms.is_none() { return Ok(None); }
            if recover() { *step = Step::ReloadStart; }
        }
        if *step == Step::ReloadStart {
            let Some(nodes) = nodes(world, &self.ids) else { return Ok(None); };
            if !matches_all(world, &self.ids, self.expected.as_deref().ok_or("未采集重载前几何")?) { return Ok(None); }
            let session = world.resource::<EditorAuthoringSession>();
            let edits = session.draft.as_ref().ok_or("重载前缺少场景草稿")?.source_glb_edits.clone();
            self.reload = Some(Reload { nodes, edits, history: (session.undo.len(), session.redo.len()),
                start: Instant::now(), frames: 0, changed_frames: 0, behind: 0, sample_ms: 0.0, elapsed_ms: None });
        }
        if matches!(step, Step::ReloadWait | Step::ReloadCapture | Step::Finished) {
            let expected = self.expected.as_deref().ok_or("未采集编辑后的可见几何")?;
            if let Some(reload) = &mut self.reload {
                if !reload.preserved(world) {
                    return Err("重载期间已确认草稿或撤销重做记录被改写".into());
                }
                if *step == Step::ReloadWait {
                    reload.frames += 1;
                    let sample = Instant::now();
                    let behind = self.ids.iter().filter(|id| instance_positions(world, id).as_deref() != Some(expected)).count();
                    reload.sample_ms += sample.elapsed().as_secs_f64() * 1000.0;
                    if behind > 0 {
                        reload.changed_frames += 1;
                        reload.behind += behind;
                        return Ok(None);
                    }
                    if reload.nodes.iter().any(|&node| world.get_entity(node).is_ok())
                        || nodes(world, &self.ids).is_none() { return Ok(None); }
                    reload.elapsed_ms = Some(reload.start.elapsed().as_secs_f64() * 1000.0);
                } else if !matches_all(world, &self.ids, expected) {
                    return Err("恢复后出现过期实例画面".into());
                }
            } else if !matches_all(world, &self.ids, expected) { return Ok(None); }
        }
        // 恢复模式逐帧记录延迟，全体换代后仍执行原来的历史、磁盘、截图与最终几何复核。
        let Some(mut proof) = native_mesh::advance(world, step)? else { return Ok(None); };
        let mesh = &mut proof["startup"]["native_mesh"];
        if mesh["after"] != json!(self.expected) { return Err("采集的目标与最终编辑结果不同".into()); }
        mesh["rendered_instances"] = json!(self.ids.len());
        if stress() {
            self.frames.sort_unstable_by(f64::total_cmp);
            let n = self.frames.len();
            let p = |q: usize| self.frames[(n * q).div_ceil(100) - 1];
            mesh["stress"] = json!({"instances":self.ids.len(), "edit_frames":n,
                "edit_ms":self.frames.iter().sum::<f64>(), "p50_ms":p(50), "p95_ms":p(95), "max_ms":p(100),
                "settle_frames":self.settle_frames,"settle_ms":self.settle_ms,"settle_sample_ms":self.settle_sample_ms});
        }
        if let Some(reload) = &self.reload {
            mesh["source_reload"] = json!({"instance_nodes_replaced": reload.nodes.iter().all(|&n| world.get_entity(n).is_err()),
                "draft_and_history_preserved":reload.preserved(world),"source_untouched":mesh["source_untouched_before_save"],
                "frames":reload.frames,"changed_frames":reload.changed_frames,"instance_frames_behind":reload.behind,
                "recovered_instances":self.ids.len(),"elapsed_ms":reload.elapsed_ms,"sample_ms":reload.sample_ms});
        }
        Ok(Some(proof))
    }
}
