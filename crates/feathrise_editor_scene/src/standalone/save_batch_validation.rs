//! 本轮独占工程的联合保存驱动。域命令产生两份源修改，原顶栏保存一次，重开只读实际根。
use super::scene_format_validation;
use crate::{
    authoring::EditorAuthoringSession,
    resources::SceneEditorState,
    ui::{placement_instances::PlacementInstanceIndex, scene_source_glb::SourceGlbRequest},
};
use bevy::prelude::*;
use feathrise_editor_scene_model::tree::{EditorGltfMeshSelection, SceneObjectKey, SceneObjectTarget};
use feathrise_scene::ScenePlacementInstance;
use feathrise_scene_content::SceneId;
use serde_json::{Value, json};

pub const SOURCES: [&str; 2] = ["scene/safety-a.glb", "scene/safety-b.glb"];
pub const ORIGINAL: [&str; 2] = ["East", "West"];
pub const MESHES: [&str; 2] = ["East-Mesh", "West-Mesh"];
pub const EDITED: [&str; 2] = ["East-New", "West-New"];
pub const YAW: f32 = 47.0;
const POSITION: Vec3 = Vec3::new(5., 1., -2.);

/// 首次布局可能改变渲染尺寸并使自动取景失效。相机就绪后走原场景工具栏重新请求，不写相机结果。
pub fn press_frame_scene(world: &mut World) -> Option<Entity> {
    use crate::viewport::components::ViewportHost;
    let button = scene_format_validation::action_button(world, crate::types::EditorAction::FrameScene)?;
    if world.get::<ViewportHost>(button) != Some(&ViewportHost::Scene) { return None; }
    world.entity_mut(button).insert(feathrise_editor_ui::EditorButtonClick::triggered());
    Some(button)
}

/// 只遍历两份小夹具各自的活动实例，防止旧投影、同名节点或另一份源冒充已读取。
fn loaded_names(world: &mut World) -> Result<Option<Vec<String>>, String> {
    let mut children = world.query::<&Children>();
    let session = world.resource::<EditorAuthoringSession>();
    let draft = session.draft.as_ref().ok_or("缺少联合保存场景")?;
    let mut names = Vec::new();
    for (i, path) in SOURCES.iter().enumerate() {
        let placement = draft.placements.placements.iter().find(|item| item.asset_path == *path)
            .ok_or("联合保存场景缺少源引用")?;
        let roots = world.resource::<PlacementInstanceIndex>().roots_for(&draft.scene_id, &placement.id);
        let Some(root) = roots.iter().copied().find(|&e| world.get::<ScenePlacementInstance>(e)
            .is_some_and(|p| p.is_active() && p.asset_path() == *path)) else { return Ok(None) };
        let Some(name) = children.query(world).iter_descendants(root)
            .filter_map(|e| world.get::<Name>(e))
            .find(|name| [ORIGINAL[i], EDITED[i]].contains(&name.as_str())) else { return Ok(None) };
        names.push(name.to_string());
    }
    Ok(Some(names))
}

fn scene_snapshot(world: &World) -> Result<Value, String> {
    let session = world.resource::<EditorAuthoringSession>();
    let editor = world.resource::<SceneEditorState>();
    let draft = session.draft.as_ref().filter(|d| d.scene_id.as_str() == "M1-SAMPLE"
        && editor.selected_scene_id.as_ref() == Some(&d.scene_id)).ok_or("已换出联合保存场景")?;
    Ok(json!({
        "save_ticket":world.resource::<crate::authoring::DraftSaveTask>().ticket,
        "revision":session.revision,"sequence":session.successful_save_sequence,"dirty":editor.dirty,
        "status":editor.status,"undo":session.undo.len(),"yaw":draft.manifest.environment.skybox_yaw_degrees,
        "placements":draft.placements.placements.iter().map(|p| (&p.id, p.translation)).collect::<Vec<_>>(),
        "sources":SOURCES.map(|path| draft.source_glb_edits.version(path)
            .map(|v| (&v.original_hash, &v.content_hash))),
    }))
}

fn rename(world: &mut World, index: usize, expected_hash: String) -> Result<(), String> {
    let session = world.resource::<EditorAuthoringSession>();
    let draft = session.draft.as_ref().ok_or("场景已关闭")?;
    let (row, record) = draft.placements.placements.iter().enumerate()
        .find(|(_, p)| p.asset_path == SOURCES[index] && p.asset_target.is_scene0())
        .ok_or("找不到当前完整源模型")?;
    // 小夹具固定一网格、一节点。按磁盘摘要、摆放 ID 与文档修订走属性面板同一改名命令。
    let name = ORIGINAL[index].to_owned();
    let mesh = EditorGltfMeshSelection {
        placement_id: record.id.clone(), node_path: vec![name.clone()], mesh_name: MESHES[index].to_owned(),
        mesh_index: Some(0), node_index: Some(0), valid: true, empty_source_folder: false,
    };
    let target = SceneObjectTarget {
        scene_id: draft.scene_id.clone(), revision: session.revision,
        key: SceneObjectKey::Placement { index: row, id: record.id.clone(), mesh: Some(mesh) },
        name, hidden: record.editor.hidden, locked: record.editor.locked, copyable: true,
    };
    world.write_message(SourceGlbRequest::Rename { target, expected_hash, name: EDITED[index].into() });
    Ok(())
}

#[derive(Default)]
pub struct Driver {
    pub before: Value,
    pub pending: Value,
    cube: String,
    requested: usize,
    pressed: Option<Entity>,
    saving: bool,
}

impl Driver {
    /// 预览就绪后再投递，后续按作者修订和源版本推进，避免按估算帧数提交尚未准备好的批次。
    pub fn prepare(&mut self, world: &mut World, reopen: bool, hashes: &[String; 2]) -> Result<Option<Value>, String> {
        if self.before.is_null() {
            let Some(names) = loaded_names(world)? else { return Ok(None) };
            self.before = scene_snapshot(world)?;
            self.before["loaded_names"] = json!(names);
            if reopen { return Ok(Some(self.before.clone())); }
            if names != ORIGINAL || self.before["yaw"] == YAW || self.before["undo"] != 0 {
                return Err(format!("联合保存起点不符：{}", self.before));
            }
            scene_format_validation::request_cuboid_at(world, &SceneId::parse("M1-SAMPLE")?, POSITION)?;
            return Ok(None);
        }
        if !self.pending.is_null() { return Ok(Some(self.pending.clone())); }
        let session = world.resource::<EditorAuthoringSession>();
        if session.source_glb_busy { return Ok(None); }
        let draft = session.draft.as_ref().ok_or("联合保存已失去活动草稿")?;
        let Some(cube) = draft.placements.placements.iter().find(|p| p.translation == POSITION.to_array())
            else { return Ok(None); };
        if self.requested == 0 { self.cube.clone_from(&cube.id); }
        if self.requested > 0 {
            let i = self.requested - 1;
            let Some(version) = draft.source_glb_edits.version(SOURCES[i]) else { return Ok(None) };
            if version.original_hash != hashes[i] || !version.file.meshes.iter()
                .any(|mesh| mesh.node_path.last().is_some_and(|name| name == EDITED[i]))
            {
                return Err("源节点改名未由同一文档采用".into());
            }
        }
        if self.requested < SOURCES.len() {
            rename(world, self.requested, hashes[self.requested].clone())?;
            self.requested += 1;
            return Ok(None);
        }
        // 清单和主 GLB 各有真实改动。首件按实际替换顺序确认，不能用相同字节推断是否已发布。
        let before = draft.manifest.environment.clone();
        let mut after = before.clone();
        after.skybox_yaw_degrees = YAW;
        after.validate()?;
        world.resource_scope(|world, mut session: Mut<EditorAuthoringSession>| {
            crate::authoring::commit_environment_change(&mut session, &mut world.resource_mut::<SceneEditorState>(),
                before, after, "联合保存中断核验");
        });
        self.pending = scene_snapshot(world)?;
        if self.pending["dirty"] != true || self.pending["sequence"] != self.before["sequence"]
            || self.pending["yaw"] != YAW || self.pending["undo"] != 4 {
            return Err(format!("联合保存前四笔实际修改未全部采用：{}", self.pending));
        }
        Ok(Some(self.pending.clone()))
    }

    /// 对照案落盘后等正式立方体接管。失败案保留作者预览，不能收紧为同一条件。
    pub fn saved_cube_visible(&self, world: &World) -> bool {
        let Some(root) = scene_format_validation::outlined_placement(world, "M1-SAMPLE", &self.cube) else { return false; };
        let Some(draft) = world.resource::<EditorAuthoringSession>().draft.as_ref() else { return false; };
        let Some(cube) = draft.placements.placements.iter().find(|p| p.id == self.cube) else { return false; };
        !world.resource::<crate::viewport::SelectedPlacementViewportState>().source_is_author_preview
            && world.get::<ScenePlacementInstance>(root).is_some_and(|p| p.is_active() && p.matches_record(&draft.scene_id, cube))
            && feathrise_scene::builtin_placement_visual_ready(world, root)
    }

    pub fn save(&mut self, world: &mut World, control: bool) -> Result<Option<Value>, String> {
        if self.pressed.is_none() && !self.saving {
            // 保存按钮可能仍绑定上一次编辑前的修订。只在最新绑定就绪后投递一次真实请求。
            if !scene_format_validation::action_button(world, crate::types::EditorAction::Save)
                .is_some_and(|button| crate::ui::asset_preview::documents::validation::bound_to_scene(world, button))
            {
                return Ok(None);
            }
            if self.pending["save_ticket"] != world.resource::<crate::authoring::DraftSaveTask>().ticket
                || self.pending["revision"] != world.resource::<EditorAuthoringSession>().revision {
                return Err("联合保存点击前票号或草稿已改变".into());
            }
            if world.resource::<SceneEditorState>().close_requested {
                return Err("普通保存前不应存在关闭请求".into());
            }
            self.pressed = scene_format_validation::cube_save::press_save(world)?;
            return Ok(None);
        }
        if let Some(button) = self.pressed.take() {
            super::embedded_validation::release_pulse(world, button);
            self.saving = true;
        }
        let session = world.resource::<EditorAuthoringSession>();
        let editor = world.resource::<SceneEditorState>();
        if editor.save_requested || session.saving { return Ok(None); }
        let before = self.before["sequence"].as_u64().ok_or("保存序号缺失")?;
        if session.successful_save_sequence == before && !editor.status.contains("保存失败") {
            return Ok(None);
        }
        if !control && !editor.status.starts_with("场景保存失败，可修正后重新保存：")
            && !editor.status.starts_with("场景保存失败，正在确认磁盘旧版本") {
            return Err(format!("普通保存的失败提示与回滚结果不符：{}", editor.status));
        }
        // 保存序号与失败提示可能早于清单投影。只读本次场景票的终态，强退时不会产生作者回执。
        let ticket = self.pending["save_ticket"].as_u64().ok_or("缺少联合保存前票号")?.wrapping_add(1);
        let revision = self.pending["revision"].as_u64().ok_or("缺少联合保存前修订")?;
        let Some(files) = super::save_receipts::scene_save_files(world, "M1-SAMPLE", revision, ticket, None)?
            else { return Ok(None) };
        let mut observed = scene_snapshot(world)?;
        observed["pid"] = json!(std::process::id());
        observed["nonce"] = Value::String(std::env::var("FEATHRISE_V2_SAVE_NONCE").map_err(|_| "缺少联合保存首窗身份")?);
        observed["files"] = Value::Array(files);
        if session.successful_save_sequence != before.wrapping_add(u64::from(control)) || editor.dirty == control
            || (!control && ["sources", "placements", "yaw", "undo"].iter()
                .any(|&key| observed[key] != self.pending[key])) {
            return Err(format!("联合保存回执与草稿不一致：{observed}"));
        }
        Ok(Some(observed))
    }
}
