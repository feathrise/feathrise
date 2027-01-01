//! 保存前退出专项。首窗提交原作者编辑，重开等待真实恢复采用，不重放首窗编辑。

use super::scene_tree::history;
use crate::{
    authoring::{EditorAuthoringSession, courtyards::CourtyardAuthoringState},
    recovery::validation::adopted,
    resources::SceneEditorState,
    standalone::{
        author_workflow_validation::{expanded_model_ready, reveal_asset},
        embedded_validation as author, preview_ready_for,
    },
    ui::scene_documents::SceneDocuments,
};
use bevy::prelude::*;
use feathrise_editor_animation_model::{
    data::AnimationDocument,
    resources::{AnimationDocumentVersion, AnimationEditorState, Edit},
};
use feathrise_editor_core::{PresetWorkspaceState, PresetWorkspaceTab, editor_project_paths};
use feathrise_editor_scene_model::io::save::SceneSaveWait;
use serde_json::{Value, json};
use std::sync::Arc;

const SCENE: &str = "M1-SAMPLE";
const MODEL: &str = "scene/animation.glb";
const POSITION: [f32; 3] = [7., 1., -2.];

#[derive(Default)]
enum Phase {
    #[default]
    Scene,
    Placing(author::AuthorProbe),
    BatchLod,
    Model,
    Clip(Arc<AnimationDocument>),
    Text,
    Returning(Entity),
    Ready,
}

#[derive(Resource, Default)]
struct Run {
    phase: Phase,
    batch_lod: bool,
    recover_text: bool,
    reopen: Option<bool>,
    scene: Option<SceneSaveWait>,
    model: Option<AnimationDocumentVersion>,
}

/// 只启用有界场景与文本探针，不安装常驻视口输入或通用保存驱动。
pub fn install(app: &mut App, batch_lod: bool, recover_text: bool) {
    super::install_locale_document_probe(app);
    app.insert_resource(author::Installed).insert_resource(Run { batch_lod, recover_text, ..default() });
}

/// 复用原验收的按钮脉冲，但连续操作时必须先确认顶栏已从上一笔换绑到当前修订。
pub fn pulse_scene_history(world: &mut World, redo: bool) -> Result<Option<Entity>, String> {
    let Some(button) = author::pulse_history(world, redo)? else { return Ok(None); };
    if super::ui_visible(world, button)
        && crate::ui::asset_preview::documents::validation::bound_to_scene(world, button) {
        Ok(Some(button))
    } else {
        author::release_pulse(world, button);
        Ok(None)
    }
}

/// 宿主通过原场景入口打开 M1-SAMPLE 后逐帧调用。切到文件期间场景相机会暂停。
pub fn step(world: &mut World, reopen: bool) -> Result<Option<Value>, String> {
    if !world.contains_resource::<Run>() {
        return Err("保存前退出专项未安装".into());
    }
    let ready = world.resource_scope(|world, mut run: Mut<Run>| run.advance(world, reopen))?;
    if !ready { return Ok(None); }
    let proof = observe(world)?;
    if !reopen && (proof["scene"]["dirty"] != true || proof["scene"]["same_session"] != true
        || proof["scene"]["save_advanced"] != false || proof["glb"]["same_document"] != true
        || proof["glb"]["dirty"] != true || proof["text"]["dirty"] != true)
    {
        return Err(format!("未同时保留三份原草稿：{proof}"));
    }
    Ok(Some(proof))
}

impl Run {
    fn advance(&mut self, world: &mut World, reopen: bool) -> Result<bool, String> {
        if *self.reopen.get_or_insert(reopen) != reopen {
            return Err("重开核对必须使用新的编辑器进程".into());
        }
        match &self.phase {
            Phase::Scene => {
                if !preview_ready_for(world, SCENE) { return Ok(false); }
                // 首载的迁移脏位不能代表恢复。待真实摆放及其显示队列采用后再切到独立 GLB。
                if reopen && (!adopted(world, "scene") || world.resource::<CourtyardAuthoringState>().visual_sync_pending()) {
                    return Ok(false);
                }
                let before = author::probe(world)?;
                let session = world.resource::<EditorAuthoringSession>();
                let receipt = session.save_receipt(world.get_resource::<SceneDocuments>());
                if receipt.owner.is_none() { return Ok(false); }
                self.scene = Some(receipt);
                if reopen {
                    reveal_asset(world, MODEL)?;
                    self.phase = Phase::Model;
                } else {
                    // 初次加载可能只补齐迁移字段。禁止为清掉星号而在验收前保存一次。
                    if before.undo_len != 0 || before.redo_len != 0
                        || before.dirty && !session.current_draft_is_unedited_load_migration()
                    {
                        return Err("保存前退出专项需要未编辑的样例场景".into());
                    }
                    if self.batch_lod {
                        history::begin(world, true)?;
                        self.phase = Phase::BatchLod;
                    } else {
                        author::request_cuboid(world, POSITION)?;
                        self.phase = Phase::Placing(before);
                    }
                }
            }
            Phase::BatchLod => {
                if history::advance(world)?.is_none() { return Ok(false); }
                reveal_asset(world, MODEL)?;
                self.phase = Phase::Model;
            }
            Phase::Placing(before) => {
                let current = author::probe(world)?;
                if current.revision == before.revision { return Ok(false); }
                if !placed_once(before, &current) {
                    return Err(format!("原场景创建未形成唯一未保存摆放：{current:?}"));
                }
                reveal_asset(world, MODEL)?;
                self.phase = Phase::Model;
            }
            Phase::Model | Phase::Clip(_) => {
                // 原入口负责打开标签，不能反过来先等仅在文件打开后才会到达的恢复回执。
                if !expanded_model_ready(world, MODEL) || reopen && !adopted(world, "glb") { return Ok(false); }
                let path = editor_project_paths().ok_or("缺少验收工程根")?.asset_root().join(MODEL);
                let mut editor = world.resource_mut::<AnimationEditorState>();
                if editor.busy() || editor.active.as_deref() != Some(path.as_path())
                    || editor.author_path() != Some(path.as_path())
                {
                    return Ok(false);
                }
                let Some(session) = editor.current() else { return Ok(false); };
                if !reopen && matches!(self.phase, Phase::Model) {
                    if session.dirty() || !session.history.is_empty() || session.document.clips.len() != 1 {
                        return Err("独立 GLB 未从一段原始动画开始".into());
                    }
                    self.model = Some(AnimationDocumentVersion::capture(session));
                    let original = session.document.clone();
                    editor.queue_new_clip(None)?;
                    self.phase = Phase::Clip(original);
                    return Ok(false);
                }
                // 新建命令必须被刚才的会话采用，历史还要指向这段真正可读的新增动画。
                if let Phase::Clip(original) = &self.phase
                    && (!self.model.as_ref().is_some_and(|v| v.same_session(session))
                        || !session.dirty() || session.cursor != 1 || session.saved_cursor != Some(0)
                        || session.source_changed || !applied_new_clip(original, &session.document, &session.history))
                {
                    return Err(format!("新建动画未由原 GLB 会话采用：{}，历史 {}/{}，各段标准轨数 {:?}",
                        editor.status, session.cursor, session.history.len(),
                        session.document.clips.iter().map(|clip| clip.standard_channels().count()).collect::<Vec<_>>()));
                }
                self.model = Some(AnimationDocumentVersion::capture(session));
                super::request_close_document(world)?;
                self.phase = Phase::Text;
            }
            Phase::Text => {
                if !super::close_document_ready(world)? { return Ok(false); }
                if reopen {
                    if self.recover_text && !adopted(world, "text") { return Ok(false); }
                    if !self.recover_text && adopted(world, "text") {
                        return Err("有外改的文本不应采用恢复副本".into());
                    }
                } else {
                    let text = super::edit_close_document(world)?;
                    if text["dirty"] != true || text["can_undo"] != true || text["can_redo"] != true {
                        return Err("文本两次编辑与一次撤销未保留真实草稿和历史".into());
                    }
                }
                self.phase = Phase::Returning(super::request_scene_tab(world)?);
            }
            Phase::Returning(pulse) => {
                if world.resource::<PresetWorkspaceState>().active_tab != PresetWorkspaceTab::Scene {
                    return Ok(false);
                }
                let _ = world.despawn(*pulse);
                self.phase = Phase::Ready;
            }
            Phase::Ready => return Ok(preview_ready_for(world, SCENE)),
        }
        Ok(false)
    }
}

/// 单节点夹具的新建动作是两帧静置 TRS。历史只含标准轨，采用时会额外补齐空材质行。
fn applied_new_clip(before: &AnimationDocument, after: &AnimationDocument, history: &[Edit]) -> bool {
    let ([original], [kept, added], [Edit::AppendClip(created)], [node]) =
        (before.clips.as_slice(), after.clips.as_slice(), history, before.nodes.as_slice())
    else { return false; };
    if !Arc::ptr_eq(&before.source_identity, &after.source_identity) || original != kept
        || created.source_index != 1 || created.name == original.name || !created.events.is_empty()
        || original.standard_channels().map(|c| c.path.as_str()).ne(["translation"])
        // 预期和采用共用补行方法，另查两段都只有空材质行，避免把意外新增的材质键当成默认值。
        || original.channels.iter().chain(&added.channels).any(|c| c.is_material() && !c.keys.is_empty())
    {
        return false;
    }
    let mut tracks = created.channels.iter();
    for (path, value) in [
        ("translation", node.translation.as_slice()),
        ("rotation", node.rotation.as_slice()),
        ("scale", node.scale.as_slice()),
    ] {
        let Some(track) = tracks.next() else { return false; };
        if track.node != 0 || track.path != path || !matches!(track.keys.as_slice(), [a, b]
            if a.time == 0. && b.time == 1. && a.value == value && b.value == value)
        {
            return false;
        }
    }
    let mut expected = created.as_ref().clone();
    before.prepare_material_channels(&[], &mut expected.channels);
    tracks.next().is_none() && &expected == added
}

fn placed_once(before: &author::AuthorProbe, current: &author::AuthorProbe) -> bool {
    current.dirty && current.save_sequence == before.save_sequence
        && current.undo_len == before.undo_len + 1 && current.redo_len == 0
        && current.placements.len() == before.placements.len() + 1
        && current.placements.starts_with(&before.placements)
        && current.placements.last().is_some_and(|added| {
            Some(&added.id) == current.last_added_id.as_ref() && added.translation == POSITION
        })
}

/// 游戏退出后重新读各所有者，不能返回上次缓存的正文或只看当前页星号。
/// 记录加载迁移和真实历史，供宿主将原进程草稿与重开时实际读到的版本分别对照。
pub fn observe(world: &World) -> Result<Value, String> {
    let run = world.get_resource::<Run>().ok_or("保存前退出专项未安装")?;
    if !matches!(run.phase, Phase::Ready) { return Err("三份文档尚未全部打开".into()); }
    let current = author::probe(world)?;
    let session = world.resource::<EditorAuthoringSession>();
    let editor = world.resource::<SceneEditorState>();
    let wait = run.scene.as_ref().ok_or("场景初始身份丢失")?;
    let draft = session.draft.as_ref().ok_or("场景会话已丢失")?;
    let mut scene = serde_json::to_value(&current).map_err(|e| e.to_string())?;
    // 两种场景都保留完整摆放属性，单比 ID 和坐标无法识别丢稿或锁定项被改。
    scene["recovery"] = super::recovery_author_snapshot(world).ok_or("缺少本轮摆放草稿与历史快照")?;
    scene["scene_id"] = json!(draft.scene_id.as_str());
    scene["path"] = json!(draft.placements_path());
    scene["disk_sha256"] = json!(draft.placement_glb_hash);
    scene["load_migration"] = json!(session.current_draft_is_unedited_load_migration());
    scene["save_advanced"] = json!(current.save_sequence != wait.before);
    scene["same_session"] = json!(session.owns_save(wait, editor, world.get_resource::<SceneDocuments>()));

    let path = editor_project_paths().ok_or("缺少验收工程根")?.asset_root().join(MODEL);
    let animation = world.resource::<AnimationEditorState>();
    let model = animation.sessions.get(&path).ok_or("独立 GLB 会话已丢失")?;
    if model.document.source_path() != path.as_path() { return Err("独立 GLB 来源不匹配".into()); }
    let clips = &model.document.clips;
    if clips.len() != 2 || clips.iter().any(|clip| !clip.events.is_empty()
        || clip.channels.iter().any(|c| c.is_material() && !c.keys.is_empty())) {
        return Err("独立 GLB 两段动画、空材质行或事件不符".into());
    }
    // 夹具仅四条标准轨。核对实际节点、插值和关键帧，不能用相同的片段名称和通道数代替。
    let tracks = clips.iter().map(|clip| clip.standard_channels().map(|c| {
        let keys = c.keys.iter().map(|k| (k.time, &k.value)).collect::<Vec<_>>();
        json!({"node":c.node,"path":c.path,"interpolation":c.interpolation,"keys":keys})
    }).collect::<Vec<_>>()).collect::<Vec<_>>();
    // 只散列夹具一段平移动画的已载入字节。实际磁盘文件由宿主独立读取，不能互代。
    let glb = json!({
        "path": MODEL, "clips": clips.iter().map(|clip| &clip.name).collect::<Vec<_>>(), "tracks": tracks,
        "disk_sha256": feathrise_scene_content::authoring_io::bytes_hash(model.document.disk_bytes()),
        "channels": clips.iter().map(|clip| clip.standard_channels().count()).collect::<Vec<_>>(),
        "material_rows": clips.iter().map(|clip| clip.channels.iter().filter(|c| c.is_material()).count()).collect::<Vec<_>>(),
        "dirty": model.dirty(), "history_len": model.history.len(), "cursor": model.cursor,
        "saved_cursor": model.saved_cursor, "source_changed": model.source_changed,
        "same_document": run.model.as_ref().is_some_and(|v| v.matches(model)),
    });
    let text = super::close_document_snapshot(world).ok_or("普通文本会话已丢失")?;
    Ok(json!({"scene":scene, "glb":glb, "text":text, "adopted":{
        "scene":adopted(world, "scene"), "glb":adopted(world, "glb"), "text":adopted(world, "text")
    }}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_drafts_distinguishes_rest_clip_from_copied_motion_and_empty_material_rows() {
        use feathrise_editor_animation_model::{
            data::tests::{TemporaryDirectory, fixture_parts, glb},
            resources::Session,
        };
        // 复用读写夹具的单平移片段和一份网格，和实窗一样经过 Session::new 及 Edit::apply。
        let (mut source, binary) = fixture_parts();
        source["nodes"] = json!([{"name":"NativeAnimation","mesh":0}]);
        source["animations"].as_array_mut().unwrap().remove(0);
        let directory = TemporaryDirectory::new();
        let file = directory.0.join("animation.glb");
        std::fs::write(&file, glb(&source, &binary)).unwrap();
        let before = Session::new(AnimationDocument::load(&file).unwrap()).document;
        let created = before.create_clip().unwrap();
        let check = |base: &AnimationDocument, clip| {
            let history = [Edit::AppendClip(Arc::new(clip))];
            let mut after = base.clone();
            history[0].apply(&mut after, true).unwrap();
            assert_eq!(after.clips[1].channels.iter().filter(|c| c.is_material()).count(), 2);
            assert!(!applied_new_clip(base, &after, &[]));
            applied_new_clip(base, &after, &history)
        };
        assert!(check(&before, created.clone()));
        let mut keyed = (*before).clone();
        let key = keyed.clips[0].channels[0].keys[0].clone();
        keyed.clips[0].channels.iter_mut().find(|c| c.is_material()).unwrap().keys.push(key);
        assert!(!check(&keyed, created.clone()));
        let mut wrong_end = created.clone();
        wrong_end.channels[1].keys[1].time = 2.;
        assert!(!check(&before, wrong_end));
        let mut copied = created;
        copied.channels = before.clips[0].channels.clone();
        assert!(!check(&before, copied));
    }

    #[test]
    fn save_drafts_requires_install_and_cannot_edit_in_reopen_mode() {
        let mut app = App::new();
        assert!(step(app.world_mut(), false).is_err());
        install(&mut app, false, true);
        assert!(step(app.world_mut(), true).unwrap().is_none());
        assert!(step(app.world_mut(), false).is_err());
        assert!(observe(app.world()).is_err());
    }

    #[test]
    fn save_drafts_rejects_wrong_history_target_and_incidental_save() {
        let before = author::AuthorProbe {
            revision: 1, save_sequence: 0, undo_len: 0, redo_len: 0,
            dirty: false, last_added_id: None, placements: Vec::new(),
        };
        let mut after = author::AuthorProbe {
            revision: 2, undo_len: 1, dirty: true, last_added_id: Some("box".into()),
            placements: vec![author::PlacementProbe { id: "box".into(), translation: POSITION }],
            ..before.clone()
        };
        assert!(placed_once(&before, &after));
        after.last_added_id = Some("other".into());
        assert!(!placed_once(&before, &after));
        after.last_added_id = Some("box".into());
        after.save_sequence += 1;
        assert!(!placed_once(&before, &after));
    }
}
