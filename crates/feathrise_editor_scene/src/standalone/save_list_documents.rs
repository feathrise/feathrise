//! F1 的独立 GLB 和文本业务探针，仅由已核验工程归属的 validation 宿主持有。
//! 宿主安装 install_locale_document_probe，以 Documents::new 传入原 check_owner。
//! 当前场景首窗只走 glb(true)。工程首窗再走 text(true)、save_text，轮询 verify_text(Written)。
//! external_text 完成后用相同快捷键再次保存，轮询 verify_text(Conflict)、restore_text。
//! 此后由宿主发出工程保存全部，依次轮询 verify_text(Written)、verify_glb。
//! 重开进程只走 glb(false)、text(false)、verify_reopened。所有轮询均等待 true 或 Some。

use super::{
    author_workflow_validation::{expanded_model_ready, reveal_asset},
    preview_ready_for, validation_fixture::{self as fixture, CLOSE_DOCUMENT_PATH as TEXT},
};
use crate::ui::asset_preview::documents::{DocumentState, project_close};
use bevy::{prelude::*, tasks::{IoTaskPool, Task, futures::check_ready}};
use feathrise_editor_animation_model::{
    data::AnimationDocument, resources::{AnimationDocumentVersion, AnimationEditorState, Edit, Session},
};
use feathrise_editor_core::{
    PresetWorkspaceState, PresetWorkspaceTab, editor_project_paths,
    save_report::{SaveDocument, SaveFile, SaveOwner, SaveState},
};
use feathrise_editor_documents_model::session::{io, types::Document};
use feathrise_editor_domain_api::project_save::{ProjectSaveReport, SaveScope};
use feathrise_scene_content::authoring_io::bytes_hash;
use feathrise_scene_save::authoring_transaction::{PreparedWrite, commit_prepared_writes_checked};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};

const GLB: &str = "scene/animation.glb";
const SCENE: &str = "M1-SAMPLE";
pub const INITIAL_TEXT: &str = "F1 draft\n";
const OUTSIDE: &[u8] = b"F1 external writer\n";
type CheckOwner = Arc<dyn Fn() -> Result<(), String> + Send + Sync>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Probe { Text(SaveState), External(bool), Close, Glb, Reopen }

/// 仅在父进程或 IO 槽调用。两次关闭取证和父进程独立验盘使用同一组目标、同一顺序。
pub fn file_hashes(root: &Path, paths: &[&str]) -> Result<Vec<String>, String> {
    paths.iter().map(|path| {
        let target = root.join(path);
        if target.canonicalize().map_err(|e| e.to_string())? != target {
            return Err(format!("保存目标的实际路径已变化：{}", target.display()));
        }
        std::fs::read(&target).map(|bytes| bytes_hash(&bytes)).map_err(|e| e.to_string())
    }).collect()
}

/// 按原作者的完整文件行核对公共投影，包括会话、路径、修订、票号和冲突详情。
fn check_report(world: &World, row: &SaveFile, batch: bool) -> Result<(), String> {
    let report = world.resource::<ProjectSaveReport>();
    let scope = if batch { SaveScope::Project } else { SaveScope::Current };
    if report.scope() != scope || report.in_queue() || !batch && report.len() != 1
        || !report.files().any(|entry| entry.as_ref() == row)
    {
        return Err(format!("工程保存回执与原作者文件行不符：{row:?}"));
    }
    Ok(())
}

struct Submitted {
    document: SaveDocument,
    source: Arc<str>,
    previous: u64,
    later: Option<u64>,
}

pub struct Documents {
    owner: CheckOwner,
    io: Option<(Probe, Task<Result<Value, String>>)>,
    edit: Option<bool>,
    source: Option<AnimationDocumentVersion>,
    returning: Option<Entity>,
    returned: bool,
    opening_text: bool,
    generation: Option<u64>,
    submitted: Option<Submitted>,
    saved: Option<Arc<str>>,
    last_ticket: u64,
}

impl Documents {
    pub fn new(owner: impl Fn() -> Result<(), String> + Send + Sync + 'static) -> Self {
        Self {
            owner: Arc::new(owner), io: None, edit: None, source: None, returning: None,
            returned: false, opening_text: false, generation: None, submitted: None,
            saved: None, last_ticket: 0,
        }
    }

    /// 复用动画作者验收的资产定位和双击入口。新建只排一次，必须等原编辑历史真正采用。
    pub fn glb(&mut self, world: &mut World, edit: bool) -> Result<bool, String> {
        if self.edit.is_none() {
            if !preview_ready_for(world, SCENE) { return Ok(false); }
            reveal_asset(world, GLB)?;
            self.edit = Some(edit);
            return Ok(false);
        }
        if self.edit != Some(edit) { return Err("重开必须使用新进程".into()); }
        if let Some(pulse) = self.returning {
            if world.resource::<PresetWorkspaceState>().active_tab != PresetWorkspaceTab::Scene {
                return Ok(false);
            }
            let _ = world.despawn(pulse);
            self.returning = None;
            self.returned = true;
        }
        if self.returned {
            if !preview_ready_for(world, SCENE) { return Ok(false); }
            let session = self.session(world)?;
            if session.dirty() != edit || !self.source.as_ref().is_some_and(|v| v.matches(session)) {
                return Err("返回场景时独立动画草稿或文档身份已变化".into());
            }
            return Ok(true);
        }
        if !expanded_model_ready(world, GLB) { return Ok(false); }
        let path = assets()?.join(GLB);
        let mut editor = world.resource_mut::<AnimationEditorState>();
        if editor.busy() || editor.author_path() != Some(path.as_path()) || editor.active.as_ref() != Some(&path) {
            return Ok(false);
        }
        let Some(session) = editor.current() else { return Ok(false); };
        if self.source.is_none() {
            if session.document.source_path() != path || session.dirty() || !session.history.is_empty()
                || edit && !expected_clips(&session.document, false)
            {
                return Err("独立动画未从预期的样例或已保存版本打开".into());
            }
            self.source = Some(AnimationDocumentVersion::capture(session));
            if edit {
                editor.queue_new_clip(None)?;
                return Ok(false);
            }
        } else if edit {
            let [Edit::AppendClip(created)] = session.history.as_slice() else {
                return Err(format!("独立 GLB 未形成一条新建动作历史：{}", editor.status));
            };
            // 历史记录原始变换轨。正式采用会补齐没有关键帧的材质行，按同一规则对照完整片段。
            let mut expected = created.as_ref().clone();
            session.document.prepare_material_channels(&[], &mut expected.channels);
            if !self.source.as_ref().is_some_and(|v| v.same_session(session)) || !session.dirty()
                || session.cursor != 1 || session.saved_cursor != Some(0) || session.source_changed
                || !expected_clips(&session.document, true) || expected != session.document.clips[1]
            {
                return Err(format!("独立 GLB 没有采用新建动作：{}", editor.status));
            }
            self.source = Some(AnimationDocumentVersion::capture(session));
        }
        self.returning = Some(fixture::request_scene_tab(world)?);
        Ok(false)
    }

    fn session<'a>(&self, world: &'a World) -> Result<&'a Session, String> {
        world.resource::<AnimationEditorState>().sessions.get(&assets()?.join(GLB))
            .filter(|session| self.source.as_ref().is_some_and(|v| v.same_session(session)))
            .ok_or_else(|| "独立 GLB 原会话已消失或换代".into())
    }

    pub fn glb_file(&self, world: &World) -> Result<SaveFile, String> {
        Ok(self.session(world)?.planned_save(&assets()?.join(GLB)))
    }

    pub fn glb_snapshot(&self, world: &World) -> Result<Value, String> {
        let session = self.session(world)?;
        Ok(json!({
            "path": GLB, "clip_count": session.document.clips.len(),
            "channels": session.document.clips.iter().map(|clip| clip.standard_channels().count()).collect::<Vec<_>>(),
            "cursor": session.cursor, "saved_cursor": session.saved_cursor, "dirty": session.dirty(),
            "source_changed": session.source_changed, "history_len": session.history.len(),
            "same_document": self.source.as_ref().is_some_and(|v| v.matches(session)),
            "save_ticket": session.adopted_disk_save().map(|(id, _)| id),
        }))
    }

    pub fn text(&mut self, world: &mut World, edit: bool) -> Result<bool, String> {
        if self.edit != Some(edit) || !self.returned { return Err("请先检查本轮独立动画".into()); }
        if !self.opening_text {
            fixture::request_close_document(world)?;
            self.opening_text = true;
            return Ok(false);
        }
        if !fixture::close_document_ready(world)? { return Ok(false); }
        let state = world.resource::<DocumentState>();
        if !state.in_center() || state.active.as_deref() != Some(TEXT) { return Ok(false); }
        if self.generation.is_none() {
            let doc = state.current().ok_or("当前文本尚未载入")?;
            if doc.disk.path != assets()?.join(TEXT) || doc.dirty() || doc.disk.bom || doc.disk.crlf
                || doc.source.len() > 4096 || edit && doc.source.as_ref() != INITIAL_TEXT
            {
                return Err("只允许本轮自建的干净 UTF-8 普通文本".into());
            }
            self.generation = Some(doc.generation);
            if edit { fixture::edit_close_document(world)?; }
        }
        if self.document(world)?.dirty() != edit || self.session(world)?.dirty() != edit {
            return Err("打开文本后，文本或停放的 GLB 草稿与预期不符".into());
        }
        Ok(true)
    }

    fn document<'a>(&self, world: &'a World) -> Result<&'a Document, String> {
        world.resource::<DocumentState>().documents.iter()
            .find(|doc| doc.path == TEXT && Some(doc.generation) == self.generation)
            .ok_or_else(|| "原文本文档已丢失或换代".into())
    }

    pub fn text_file(&self, world: &World) -> Result<SaveFile, String> {
        Ok(self.document(world)?.planned_save(&world.resource::<DocumentState>().cinematic_forms))
    }

    /// 两次单项保存都从原窗口 Ctrl+S 进入。按下前记住内容，下一帧只认原文档的新票据。
    pub fn save_text(&mut self, world: &mut World, window: Entity, redo: bool) -> Result<bool, String> {
        use bevy::input::{ButtonState, keyboard::Key};
        if let Some(mut pending) = self.submitted.take() {
            fixture::key_state(world, window, KeyCode::KeyS, Key::Character("s".into()), ButtonState::Released);
            fixture::key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Released);
            let doc = self.document(world)?;
            let row = self.text_row(world)?.ok_or_else(|| format!("Ctrl+S 没有受理当前文本：{}", doc.status))?;
            pending.document.ticket = row.document.ticket;
            if row.state != SaveState::Running || row.document != pending.document
                || project_close::latest_is_batch(world) || doc.source != pending.source
                || world.resource::<DocumentState>().saving.as_deref() != Some(TEXT)
            {
                return Err(format!("Ctrl+S 未冻结当前文本，或未在写入期间取得票据：{row:?}"));
            }
            // 原 drive_tasks 首帧只启动写盘，下帧才采用。此处重做不会等到写盘回执后。
            if redo {
                fixture::redo_locale_document(world)?;
                pending.later = Some(self.document(world)?.content_revision());
            }
            self.submitted = Some(pending);
            return Ok(true);
        }
        let state = world.resource::<DocumentState>();
        let doc = self.document(world)?;
        if self.edit != Some(true) || !doc.dirty() || self.io.is_some()
            || !state.in_center() || !state.visible || state.active.as_deref() != Some(TEXT)
            || world.resource::<PresetWorkspaceState>().active_tab != PresetWorkspaceTab::Document
        {
            return Err("当前文本不是可提交的本轮草稿".into());
        }
        if state.io.is_some() || state.pending_load.is_some() || !world.get::<Window>(window).is_some_and(|w| w.focused) {
            return Ok(false);
        }
        self.submitted = Some(Submitted {
            document: self.text_file(world)?.document,
            source: doc.source.clone(), previous: doc.saved_revision, later: None,
        });
        fixture::key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Pressed);
        fixture::key_state(world, window, KeyCode::KeyS, Key::Character("s".into()), ButtonState::Pressed);
        Ok(false)
    }

    fn text_row<'a>(&self, world: &'a World) -> Result<Option<&'a SaveFile>, String> {
        let doc = self.document(world)?;
        Ok(project_close::latest_files(world).and_then(|rows| rows.iter().find(|row| {
            row.document.ticket != self.last_ticket && row.path == doc.disk.path
                && row.document.key.as_os_str() == TEXT && row.document.owner == SaveOwner::Generation(doc.generation)
        })))
    }

    pub fn verify_text(&mut self, world: &World, expected: SaveState) -> Result<Option<Value>, String> {
        let Some(row) = self.text_row(world)? else { return Ok(None); };
        if row.state == SaveState::Running { return Ok(None); }
        let doc = self.document(world)?;
        let batch = project_close::latest_is_batch(world);
        if row.state != expected || batch != self.submitted.is_none()
            || self.submitted.as_ref().is_some_and(|pending| pending.document != row.document)
        {
            return Err(format!("文本回执未匹配提交身份或保存范围：{row:?}"));
        }
        let submitted = self.submitted.as_ref();
        let source = submitted.map_or(&doc.source, |pending| &pending.source).clone();
        let later = submitted.and_then(|pending| pending.later);
        let disk: Arc<[u8]> = match expected {
            SaveState::Written if doc.saved_revision == row.document.revision
                && doc.dirty() == later.is_some()
                && doc.content_revision() == later.unwrap_or(doc.saved_revision)
                && (doc.source != source) == later.is_some() => Arc::from(source.as_bytes()),
            SaveState::Conflict if doc.dirty() && doc.source == source
                && submitted.is_some_and(|pending| pending.previous == doc.saved_revision)
                && row.detail.is_some() => Arc::from(OUTSIDE),
            _ => return Err("文本保存点、当前修订或冲突保护与实际回执不符".into()),
        };
        let mut snapshot = fixture::close_document_snapshot(world).ok_or("原文本探针未安装")?;
        let Some(proof) = self.poll(Probe::Text(expected), move |_, root| check_text(root, &disk))? else {
            return Ok(None);
        };
        check_report(world, row, batch)?;
        snapshot["disk"] = proof;
        snapshot["receipt"] = json!({
            "target": row.path, "document": row.document.key,
            "ticket": row.document.ticket, "submitted_revision": row.document.revision, "batch": batch,
            "state": format!("{expected:?}"), "detail": row.detail,
            "trigger": if batch { "save_all" } else { "Ctrl+S" }, "later_revision": later,
        });
        if expected == SaveState::Written { self.saved = Some(source); }
        self.last_ticket = row.document.ticket;
        self.submitted = None;
        Ok(Some(snapshot))
    }

    pub fn external_text(&mut self, world: &World) -> Result<bool, String> {
        self.change_fixture(world, false)
    }

    pub fn restore_text(&mut self, world: &World) -> Result<bool, String> {
        self.change_fixture(world, true)
    }

    pub fn close_hashes(&mut self, paths: &'static [&str]) -> Result<Option<Value>, String> {
        self.poll(Probe::Close, move |_, root| Ok(json!(file_hashes(root, paths)?)))
    }

    pub fn pending_conflict<'a>(&self, world: &'a World) -> Result<&'a SaveFile, String> {
        let Some([row]) = project_close::latest_files(world).map(|files| files.as_ref()) else {
            return Err("关闭前后的单项文本冲突回执丢失".into());
        };
        if row.state != SaveState::Conflict || row.document.ticket != self.last_ticket
            || row.document.revision != self.document(world)?.content_revision()
        {
            return Err(format!("关闭前后的冲突票据或未存文本修订已变化：{row:?}"));
        }
        check_report(world, row, false)?;
        Ok(row)
    }

    fn change_fixture(&mut self, world: &World, restore: bool) -> Result<bool, String> {
        let saved = self.saved.clone().ok_or("首笔文本尚未核盘")?;
        if !self.document(world)?.dirty() || self.submitted.is_some() {
            return Err("实际未保留后续文本草稿或仍有写入在途".into());
        }
        // 只覆盖这笔检查刚验证过的版本。外部另有改字、目录换代或链接替身一律停下。
        let proof = self.poll(Probe::External(restore), move |owner, root| {
            let (before, after) = if restore { (OUTSIDE, saved.as_bytes()) } else { (saved.as_bytes(), OUTSIDE) };
            let path = root.join(TEXT);
            let check = || {
                owner()?;
                if io::checked_path(root, TEXT)? != path || io::read_bytes(&path)? != before {
                    return Err("外改夹具的路径或预期文件内容已变化".to_owned());
                }
                Ok(())
            };
            check()?;
            commit_prepared_writes_checked(vec![PreparedWrite::borrowed(path.clone(), after)], |_, _| check())
                .map_err(|error| error.message().to_owned())?;
            check_text(root, after)
        })?;
        Ok(proof.is_some())
    }

    pub fn verify_glb(&mut self, world: &World) -> Result<Option<Value>, String> {
        let session = self.session(world)?;
        let file = self.glb_file(world)?;
        let editor = world.resource::<AnimationEditorState>();
        let Some(row) = editor.save_files.as_ref().and_then(|rows| rows.first()) else { return Ok(None); };
        if row.state == SaveState::Running || editor.busy() { return Ok(None); }
        if row.state != SaveState::Written || row.document.owner != file.document.owner || row.path != file.path
            || row.document.key != file.document.key || row.document.revision != file.document.revision
            || session.adopted_disk_save().map(|(id, _)| id) != Some(row.document.ticket)
            || session.saved_cursor != Some(1) || session.dirty() || session.source_changed
            || !expected_clips(&session.document, true)
        {
            return Err(format!("GLB 发布、原会话保存点或实际采用记录不匹配：{row:?}"));
        }
        let expected = session.document.disk_bytes().clone();
        let Some(disk) = self.poll(Probe::Glb, move |_, root| check_glb(root, &expected, true))? else {
            return Ok(None);
        };
        check_report(world, row, true)?;
        // 正式保存采用会替换文档 Arc。上面核对原会话、保存票和回读字节后才记录新版身份。
        self.source = Some(AnimationDocumentVersion::capture(session));
        let mut proof = self.glb_snapshot(world)?;
        proof["disk"] = disk;
        Ok(Some(proof))
    }

    /// 两个重开用例都从实际会话读回。只有保存全部才应包含首窗的第二步文本和新增动画。
    pub fn verify_reopened(&mut self, world: &World, saved_all: bool) -> Result<Option<Value>, String> {
        let doc = self.document(world)?;
        let session = self.session(world)?;
        let suffix = if saved_all { "第二步临时修改\n" } else { "" };
        if self.edit != Some(false) || doc.dirty() || doc.saved_revision != 0 || session.dirty()
            || doc.history.can_undo() || doc.history.can_redo() || doc.source.strip_prefix(INITIAL_TEXT) != Some(suffix)
            || session.cursor != 0 || session.saved_cursor != Some(0) || !session.history.is_empty()
            || session.source_changed || !expected_clips(&session.document, saved_all)
        {
            return Err(format!("重开文本、独立动画或历史与保存范围不符，保存全部={saved_all}"));
        }
        let (text, glb) = (doc.source.clone(), session.document.disk_bytes().clone());
        let Some(disk) = self.poll(Probe::Reopen, move |_, root| Ok(json!({
            "text": check_text(root, text.as_bytes())?, "glb": check_glb(root, &glb, saved_all)?,
        })))? else { return Ok(None); };
        Ok(Some(json!({
            "text": fixture::close_document_snapshot(world).ok_or("重开文本探针缺失")?,
            "glb": self.glb_snapshot(world)?, "disk": disk,
        })))
    }

    /// 只在本槽空闲时接收下一步。与原文件任务分工，既不写会话结果也不推进作者保存点。
    fn poll(&mut self, probe: Probe,
        job: impl FnOnce(&CheckOwner, &Path) -> Result<Value, String> + Send + 'static,
    ) -> Result<Option<Value>, String> {
        if let Some((running, task)) = self.io.as_mut() {
            if *running != probe { return Err("前一步文件核对尚未结束".into()); }
            let Some(result) = check_ready(task) else { return Ok(None); };
            self.io = None;
            return result.map(Some);
        }
        let owner = self.owner.clone();
        let root = assets()?;
        self.io = Some((probe, IoTaskPool::get().spawn(async move {
            owner()?;
            job(&owner, root)
        })));
        Ok(None)
    }
}

fn assets() -> Result<&'static Path, String> {
    Ok(editor_project_paths().ok_or("验收工程未绑定")?.asset_root())
}

fn check_text(root: &Path, expected: &[u8]) -> Result<Value, String> {
    let path = io::checked_path(root, TEXT)?;
    let bytes = io::read_bytes(&path)?;
    if path != root.join(TEXT) || bytes != expected { return Err("验收普通文本磁盘原字节不符".into()); }
    Ok(json!({"sha256":bytes_hash(&bytes), "bytes":bytes.len()}))
}

/// 单节点样例只有一段平移。新建的静置动作含三条变换轨，空材质行不算动画通道。
fn expected_clips(document: &AnimationDocument, added: bool) -> bool {
    let clips = &document.clips;
    clips.len() == 1 + usize::from(added)
        && clips[0].name == "中性平移动画"
        && clips[0].standard_channels().map(|c| c.path.as_str()).eq(["translation"])
        && (!added || clips[1].standard_channels().map(|c| c.path.as_str()).eq(["translation", "rotation", "scale"]))
        && clips.iter().flat_map(|clip| &clip.channels).all(|c| !c.is_material() || c.keys.is_empty())
}

fn check_glb(root: &Path, expected: &[u8], added: bool) -> Result<Value, String> {
    let path = root.join(GLB);
    let disk = AnimationDocument::load(&path)?;
    if disk.source_path() != path || disk.disk_bytes().as_ref() != expected
        || !expected_clips(&disk, added)
    {
        return Err("独立 GLB 磁盘动作或原字节与实际采用版本不符".into());
    }
    Ok(json!({
        "sha256": bytes_hash(expected), "clip_count": disk.clips.len(),
        "clip_names": disk.clips.iter().map(|clip| &clip.name).collect::<Vec<_>>(),
    }))
}
