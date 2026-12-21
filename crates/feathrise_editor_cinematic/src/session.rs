//! 按原文档身份采纳后台结果，切换标签后只允许更新对应文件的草稿。
use super::*;
use feathrise_editor_core::PresetWorkspaceTab;
use feathrise_editor_documents_model::session::cinematic::matches_scene;
use feathrise_scene_content::SceneId;

impl Studio {
    pub(super) fn refresh(&mut self) {
        self.form_revision = self.form_revision.wrapping_add(1);
    }
    pub(super) fn seek(&mut self, time: f32) {
        if let Some(t) = &self.timeline {
            self.cursor = time.clamp(0., t.film.duration);
            self.playing = false;
            // 定位可采样物件和字幕；只有显式试播才接管构图相机。
            self.sampling = true;
            // 选中条目的时间是待编辑属性。只给尚未手调时间的新条目跟随播放头。
            let d = &mut self.draft;
            if !self.pending_text && !d.settings && d.selection.is_none() && d.form.at == d.baseline.at {
                let at = format!("{:.3}", self.cursor);
                if d.form.at != at {
                    d.form.at.clone_from(&at);
                    d.baseline.at = at;
                    self.refresh();
                }
            }
        }
    }
    pub(super) fn cancel_drag(&mut self) {
        if let Some(preview) = self.drag_preview.take() {
            self.seek(preview.original);
        }
    }
    pub(super) fn select(&mut self, lane: Lane, item: Option<Item>) {
        self.draft = FormDraft { lane, selection: item, ..default() };
        if let (Some(t), Some(item)) = (&self.timeline, item) {
            let (form, kind) = Form::from_item(&t.film, item);
            self.notice = t.label(item).into_owned();
            self.cursor = form.at.parse().unwrap_or(self.cursor);
            self.draft.form = form;
            self.draft.kind = kind;
            self.sampling = true;
            self.playing = false;
        } else {
            self.draft.form = Form {
                at: self.cursor.to_string(),
                ..default()
            };
            self.draft.kind = match lane {
                Lane::Animation => Kind::SceneAnimation,
                Lane::Dialogue => Kind::Subtitle,
                _ => Kind::Pose,
            };
            if lane != Lane::Actor {
                self.draft.form.target.clear();
            }
        }
        self.reset_form_baseline();
    }
    pub(super) fn reset_form_baseline(&mut self) {
        self.draft.baseline = self.draft.form.clone();
        self.draft.baseline_kind = self.draft.kind;
        self.draft.policy_changed = false;
        self.refresh();
    }
    pub(super) fn has_form_edits(&self) -> bool {
        let d = &self.draft;
        d.form != d.baseline
            || d.selection.is_some() && d.kind != d.baseline_kind
            || d.settings && (d.policy_changed || self.timeline.as_ref().is_some_and(|t|
                d.control_camera != t.film.control_camera || d.control_player != t.film.control_player))
    }
    pub(super) fn busy(&self) -> bool {
        self.job.as_ref().is_some_and(|job| job.editing)
    }
    pub(super) fn protect_form(&self, docs: &mut DocumentState) {
        let Some(key) = &self.key else { return; };
        let pending = self.pending_text || self.has_form_edits() || self.busy();
        if let Some(index) = docs.cinematic_forms.iter().position(|input| input == key) {
            if !pending { docs.cinematic_forms.swap_remove(index); }
        } else if pending {
            docs.cinematic_forms.push(key.clone());
        }
    }
    fn park_form(&mut self, docs: &mut DocumentState) {
        self.pending_text = false;
        self.protect_form(docs);
        if let Some(key) = &self.key
            && self.has_form_edits() && docs.documents.iter().any(|doc| key.matches(doc))
        {
            self.parked.push((key.clone(), std::mem::take(&mut self.draft), self.cursor));
        }
        self.rendered_form = None;
    }
}

pub(super) fn active_in_scene(docs: &DocumentState, editor: &DocumentContext, tab: PresetWorkspaceTab) -> bool {
    matches_scene(docs, current_scene(editor), tab)
}

pub(super) fn current_scene(editor: &DocumentContext) -> Option<&SceneId> {
    editor.selected_scene_id.as_ref().filter(|_| editor.open && !editor.close_requested && !editor.scene_changing)
}

pub(super) fn start(s: &mut Studio, documents: &DocumentState, edit: Option<Edit>) -> Result<(), String> {
    let d = documents.current().ok_or("等待演出加载")?;
    let key = active(documents).ok_or("当前演出已经改变")?;
    if s.job.is_some() {
        return Err("正在处理上一笔演出编辑，请稍候".into());
    }
    if edit.is_some()
        && (s.key.as_ref() != Some(&key)
            || s.timeline.is_none()
            || documents.file_change_pending(&d.path)
            || documents.is_loading(&d.path))
    {
        return Err("文件正在变更，待当前修订载入后再编辑".into());
    }
    let source = d.source.clone();
    let crlf = d.disk.crlf;
    let editing = edit.is_some();
    s.job = Some(Job {
        key,
        editing,
        task: AsyncComputeTaskPool::get().spawn(async move { model::prepare(source, edit, crlf) }),
    });
    Ok(())
}
pub(super) fn sync(
    mut s: ResMut<Studio>,
    mut docs: ResMut<DocumentState>,
    editor: Res<DocumentContext>,
    time: Res<Time<Real>>,
) {
    let key = editor.open.then(|| active(&docs)).flatten();
    if s.key.is_some() && s.key != key {
        s.park_form(&mut docs);
        s.key = None;
        s.timeline = None;
        s.drag_preview = None;
        s.notice.clear();
        s.sampling = false;
        s.previewing = false;
        s.playing = false;
    }
    if let Some(job) = s.job.as_mut()
        && let Some(reply) = check_ready(&mut job.task)
    {
        let job = s.job.take().unwrap();
        if let Some(index) = docs.documents.iter().position(|d| job.key.matches(d)) {
            let document = &mut docs.documents[index];
            match reply {
                Ok(mut prepared) => {
                    // 已确认的后台编辑即使切走也归入原文件；仅当前修订可发布 UI 与世界预览。
                    if let Some((source, pages)) = prepared.text.take() {
                        document.replace_content(source, pages, default());
                    }
                    let revision = document.revision;
                    if job.editing {
                        s.parked.retain(|(key, _, _)| *key != job.key);
                        docs.cinematic_forms.retain(|key| *key != job.key);
                    }
                    if key.as_ref() == Some(&job.key) {
                        let same = s.key.as_ref().is_some_and(|old| {
                            old.path == job.key.path && old.generation == job.key.generation
                        });
                        s.key = Some(Identity {
                            revision,
                            ..job.key
                        });
                        s.timeline = Some(prepared.timeline);
                        s.drag_preview = None;
                        if !same {
                            s.cursor = 0.;
                            s.sampling = false;
                            s.previewing = false;
                            s.playing = false;
                        }
                        let lane = if same { s.draft.lane } else { Lane::Camera };
                        // 拖动后的键可能跨过另一个键。只采用后台新修订明确回传的选择。
                        if let Some((lane, index, item)) = prepared.moved {
                            s.select(lane, Some(item));
                            s.draft.selected_marker = index;
                        } else {
                            s.select(lane, None);
                            s.notice.clear();
                        }
                        if let Some(i) = s.parked.iter().position(|(key, _, _)| Some(key) == s.key.as_ref()) {
                            let (_, draft, cursor) = s.parked.swap_remove(i);
                            s.draft = draft;
                            s.cursor = cursor;
                            s.refresh();
                        }
                    }
                }
                Err(e) => {
                    if job.editing && key.as_ref() != Some(&job.key) && !s.parked.iter().any(|(key, _, _)| *key == job.key) {
                        docs.cinematic_forms.retain(|key| *key != job.key);
                    }
                    if key.as_ref() == Some(&job.key) {
                        s.cancel_drag();
                        s.notice = e;
                        if !job.editing {
                            s.key = Some(job.key);
                            s.timeline = None;
                        }
                    }
                }
            }
        }
    }
    let key = editor.open.then(|| active(&docs)).flatten();
    if s.key != key && s.job.is_none() {
        s.parked.retain(|(key, _, _)| docs.documents.iter().any(|doc| key.matches(doc)));
        if key.is_some() {
            let _ = start(&mut s, &docs, None);
        } else {
            s.key = None;
            s.timeline = None;
        }
    }
    let docs = &mut *docs;
    docs.cinematic_forms.retain(|key| docs.documents.iter().any(|doc| key.matches(doc)));
    if s.playing
        && let Some(t) = &s.timeline
    {
        let end = t.film.duration;
        s.cursor = (s.cursor + time.delta_secs()).min(end);
        if s.cursor >= end {
            s.playing = false;
        }
    }
}
