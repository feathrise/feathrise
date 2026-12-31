//! 文档身份、标签停放、草稿保存点和加载票据的状态转换，共享原生输入只在激活时绑定。
use super::{resources::DocumentState, types::*};
use crate::constants::MAX_DOCUMENTS;
use feathrise_editor_core::{PresetWorkspaceTab, PresetWorkspaceState};
use feathrise_editor_core::save_report::{SaveDocument, SaveFile, SaveKind, SaveOwner, SaveState};

impl SourceKey {
    pub(super) fn save_file(&self, path: std::path::PathBuf, revision: u64) -> SaveFile {
        SaveFile::planned(SaveDocument {
            kind: SaveKind::Text,
            key: self.path.as_str().into(),
            owner: SaveOwner::Generation(self.generation),
            revision,
            ticket: 0,
        }, path, "文件文档")
    }
}

impl Document {
    /// 单文档载入和批量替换首次纳入磁盘文件都从相同的干净保存点起步。
    /// 文件已经在后台通过格式与根目录核验，主线程只接管现成的正文和分页。
    pub fn from_loaded(
        path: String, generation: u64, disk: DiskIdentity, source: SourceContents, mode: ViewMode,
    ) -> Self {
        Self {
            format: crate::document_format(&path).expect("IO只采用白名单文本文档"),
            path,
            generation,
            disk,
            pages: source.pages,
            source: source.text,
            revision: 0,
            saved_revision: 0,
            history: Default::default(),
            mode,
            preview_scroll: Default::default(),
            preview: Default::default(),
            preview_revision: None,
            preview_clipped: false,
            confirm_reload: false,
            external: Default::default(),
            status: String::new(),
        }
    }

    pub fn dirty(&self) -> bool {
        self.content_revision() != self.saved_revision
    }
    /// 清单和真正受理共享同一个内容保存点，撤销后的派生修订不能用作正文身份。
    pub fn planned_save(&self, forms: &[super::cinematic::Identity]) -> SaveFile {
        let mut file = self.source_key().save_file(self.disk.path.clone(), self.content_revision());
        if self.has_cinematic_form(forms) {
            file.state = SaveState::Skipped;
            file.detail = Some(super::cinematic::FORM_NOTICE.into());
        } else if !self.dirty() {
            file.state = SaveState::Unchanged;
        }
        file
    }
    pub fn source_key(&self) -> SourceKey {
        SourceKey {
            path: self.path.clone(),
            generation: self.generation,
        }
    }
    pub fn owns_form(&self, key: Option<&SourceKey>) -> bool {
        key.is_some_and(|key| key.generation == self.generation && key.path == self.path)
    }
    pub fn has_cinematic_form(&self, forms: &[super::cinematic::Identity]) -> bool {
        forms.iter().any(|key| key.matches(self))
    }
    pub fn source_text(&self) -> &str {
        &self.source
    }
}

impl DocumentState {
    pub fn ui_layout_in_center(&self) -> bool {
        self.in_center() && self.current().is_some_and(|doc| {
            self.expanded.as_ref().is_some_and(|tab| tab.path == doc.path)
                && super::ui_layout::is_document(&doc.path, &doc.source)
        })
    }

    /// 验收读取工作台对应的同一份正文与回执，所有编辑仍经过原生输入及文档工具栏。
    #[cfg(feature = "validation")]
    pub fn project_rules_observed(&self) -> Option<(&str, bool, bool, &str)> {
        let doc = self.rules_sidebar_document().or_else(|| self.current().filter(|d| d.disk.project_rules))?;
        Some((doc.source_text(), doc.dirty(), doc.mode == ViewMode::Edit && self.in_center(), doc.status.as_str()))
    }

    /// 路径复制只借用现有根身份，不能规范化文件系统而把当前工作树替换成链接目标。
    pub fn asset_root(&self) -> &std::path::Path { &self.root }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_asset_root_for_tests(&mut self, root: std::path::PathBuf) { self.root = root; }

    /// 外部打开只提示磁盘版本；不把未保存草稿隐式提交到外部工具。
    pub fn has_unsaved_draft(&self, path: &str) -> bool {
        self.documents.iter().any(|doc| doc.path == path && (doc.dirty() || self.has_pending_form(doc)))
    }

    pub fn has_pending_form(&self, doc: &Document) -> bool {
        doc.owns_form(self.rules_form_input.as_ref()) || doc.has_cinematic_form(&self.cinematic_forms)
    }

    /// 仅文件首次读取确已失败时压缩空画布；保存/解析诊断不得隐藏已有正文与草稿。
    pub fn load_failed(&self) -> bool {
        self.current().is_none() && self.pending_load.is_none() && self.io.is_none() && !self.error.is_empty()
    }

    pub fn current(&self) -> Option<&Document> {
        self.documents
            .iter()
            .find(|doc| self.active.as_deref() == Some(doc.path.as_str()))
    }
    pub fn current_mut(&mut self) -> Option<&mut Document> {
        let path = self.active.as_deref()?;
        self.documents.iter_mut().find(|doc| path == doc.path)
    }
    pub fn owns_shortcuts(&self) -> bool {
        self.visible && self.active.is_some()
    }
    pub fn owns_wheel(&self) -> bool {
        self.visible && self.wheel_owned
    }
    pub fn in_center(&self) -> bool {
        self.central_active
    }
    pub fn expanded(&self) -> bool {
        self.expanded.is_some() || !self.parked.is_empty()
    }
    pub fn panel_in_center(&self) -> bool {
        self.expanded.is_some()
    }

    pub fn tab_count(&self) -> usize {
        self.expanded.iter().count() + self.parked.len()
    }

    pub fn active_tab_id(&self) -> Option<u64> {
        self.expanded.as_ref().map(|tab| tab.id)
    }

    pub fn tabs(&self) -> impl Iterator<Item = &ExpandedDocument> {
        self.expanded.iter().chain(self.parked.iter())
    }

    pub fn has_tab_path(&self, path: &str) -> bool {
        self.tabs().any(|tab| tab.path == path)
    }

    /// 批量关闭只释放中央身份；所有原文、脏草稿、原生状态和在途IO仍留在本进程会话。
    pub fn close_all_tabs(&mut self) -> Option<(String, PresetWorkspaceTab)> {
        self.parked.clear();
        self.central_active = false;
        self.expanded.take().map(|tab| (tab.path, tab.return_tab))
    }

    /// 仅关闭无草稿的文件身份；尚未载入的只读标签也可关闭，不取消文件任务或历史。
    pub fn close_unmodified_tabs(&mut self) -> Option<(String, PresetWorkspaceTab)> {
        let keep = |tab: &ExpandedDocument| {
            self.documents.iter().any(|doc| doc.path == tab.path
                && (doc.dirty() || doc.owns_form(self.rules_form_input.as_ref())
                    || doc.has_cinematic_form(&self.cinematic_forms)))
                || self.saving_batch.iter().any(|key| key.path == tab.path)
        };
        let removed = feathrise_editor_core::workspace_tabs::retain(
            &mut self.expanded, &mut self.parked, keep,
        )?; // 活动已保存文件关闭后，优先继续最近使用的未保存文档。
        if self.expanded.is_none() {
            self.central_active = false;
        }
        Some((removed.path, removed.return_tab))
    }

    /// 放大固定路径并复用已有标签；满槽拒绝新文件，不替换当前标签或丢弃草稿。
    pub fn expand(
        &mut self,
        path: String,
        workspace: &mut PresetWorkspaceState,
    ) -> Result<(), String> {
        if super::cinematic::is_path(&path) {
            return Err("请从场景树或文件窗口打开剧情演出时间轴".into());
        }
        if !self.tabs().any(|tab| tab.path == path) && self.tab_count() >= MAX_DOCUMENTS {
            return Err("8个文档标签已打开，请先关闭一个标签再打开新文件；草稿仍会保留".into());
        }
        self.reserve_slot(&path)?;
        feathrise_editor_core::workspace_tabs::open(
            &mut self.expanded, &mut self.parked, &mut self.next_tab, path, workspace,
        );
        self.center_activation = self.center_activation.wrapping_add(1);
        Ok(())
    }

    /// 预留中的中央标签、工程规则侧栏和演出同样占用文档槽。同一路径只算一次。
    /// 先只读核对整批，跨文件替换不能靠淘汰文档换取空间。
    pub fn has_capacity_for<'a>(&'a self, additional: impl IntoIterator<Item = &'a str>) -> bool {
        let mut paths = [""; MAX_DOCUMENTS];
        let mut count = 0;
        for path in self.documents.iter().map(|doc| doc.path.as_str())
            .chain(self.tabs().map(|tab| tab.path.as_str()))
            .chain(self.sidebar_rules.reserved_path())
            .chain(self.cinematic.as_ref().map(|film| film.path.as_str()))
            .chain(additional)
        {
            if paths[..count].contains(&path) { continue; }
            if count == MAX_DOCUMENTS { return false; }
            paths[count] = path;
            count += 1;
        }
        true
    }

    /// 单文件显式打开仍可淘汰未占用的干净缓存，不能挤掉已打开页面或未确认输入。
    pub fn reserve_slot(&mut self, path: &str) -> Result<(), String> {
        while !self.has_capacity_for([path]) {
            let sidebar = self.sidebar_rules.reserved_path();
            let cinematic = self.cinematic.as_ref().map(|film| film.path.as_str());
            if let Some(index) = self.documents.iter().position(|doc| {
                !doc.dirty()
                    && !self.has_pending_form(doc)
                    && self.saving.as_deref() != Some(&doc.path)
                    && !self.saving_batch.iter().any(|key| key.path == doc.path && key.generation == doc.generation)
                    && !self.tabs().any(|tab| tab.path == doc.path)
                    && sidebar != Some(&doc.path)
                    && cinematic != Some(&doc.path)
                    && doc.path != path
            }) {
                self.documents.remove(index);
            } else {
                return Err("8份文档会话已占满，请先保存或丢弃草稿，并关闭一个文档标签后再打开新文件".into());
            }
        }
        Ok(())
    }

    pub fn request_load(&mut self, path: String) {
        if self.sidebar_rules.loading && self.loading.as_ref().is_some_and(|request| request.path == path) {
            return; // 中央同时打开同一文件时，直接等待右侧已请求的共同会话。
        }
        if let Err(error) = self.reserve_slot(&path) {
            self.error = error;
            return;
        }
        self.load_ticket = self.load_ticket.wrapping_add(1);
        let expected_document = self.documents.iter().find(|doc| doc.path == path)
            .map(|doc| (doc.source_key(), doc.revision));
        self.pending_load = Some(LoadRequest {
            path,
            ticket: self.load_ticket,
            expected_document,
        });
        self.error.clear();
    }

    pub fn keep_draft(&mut self, path: &str) {
        if let Some(doc) = self.documents.iter_mut().find(|doc| doc.path == path && doc.external.warning) {
            doc.external.warning = false;
            doc.confirm_reload = false;
            doc.status = "已保留内置内容；磁盘版本仍有变化，保存会继续检查冲突".into();
        }
    }

    pub fn reload_document(&mut self, path: &str, sidebar: bool) {
        if self.io.is_some() {
            return;
        }
        let mut expected = None;
        if let Some(doc) = self.documents.iter_mut().find(|doc| doc.path == path) {
            if (doc.dirty() || doc.owns_form(self.rules_form_input.as_ref()) || doc.has_cinematic_form(&self.cinematic_forms)) && !doc.confirm_reload {
                doc.confirm_reload = true;
                doc.status = "重新载入会丢弃本文件全部草稿；再点“确认丢弃”继续".into();
                return;
            }
            doc.mode = ViewMode::Preview;
            expected = Some((doc.source_key(), doc.revision));
        }
        if sidebar {
            self.sidebar_rules.pending = Some((path.to_owned(), expected));
        } else {
            self.request_load(path.to_owned());
        }
    }

    pub fn request_save(&mut self) {
        if self.active.as_ref().is_some_and(|path| self.file_change_pending(path)) {
            return;
        }
        if self.current().is_some_and(|doc| doc.has_cinematic_form(&self.cinematic_forms)) {
            self.current_mut().unwrap().status = super::cinematic::FORM_NOTICE.into();
            if self.io.is_none() && !super::json::save_busy(self) {
                self.begin_save_files(vec![self.current().unwrap().planned_save(&self.cinematic_forms)], false);
            }
            return;
        }
        if self.io.is_some() || self.pending_load.is_some() {
            if let Some(doc) = self.current_mut() {
                doc.status = "文件任务进行中，请完成后再保存".into();
            }
            return;
        }
        let Some(doc) = self.current_mut() else {
            return;
        };
        if !doc.dirty() {
            doc.status = "文档没有未保存改动".into();
            if !super::json::save_busy(self) {
                self.begin_save_files(vec![self.current().unwrap().planned_save(&self.cinematic_forms)], false);
            }
            return;
        }
        doc.confirm_reload = false;
        doc.history.break_group(); // 保存点不能藏在连续输入分组内；保存之后的输入另成一步。
        let path = doc.path.clone();
        let checking = super::json::save_busy(self);
        if super::json::before_save(self, &path) {
            self.start_save(&path);
        } else if !checking && let Some(doc) = self.current() {
            // 新受理的 JSON 可能先异步校验。已有诊断直接拒绝，重复点击不抢走在途票据。
            let mut file = doc.planned_save(&self.cinematic_forms);
            if self.json.save.is_none() {
                file.state = SaveState::Failed;
                file.detail = Some(doc.status.clone());
            }
            self.begin_save_files(vec![file], false);
        }
    }

    /// JSON仅在同修订校验通过后抵达这里；切文件仍结清用户明确提交的原文件。
    pub fn start_save(&mut self, path: &str) {
        if self.file_change_pending(path) {
            if let Some(doc) = self.documents.iter().find(|doc| doc.path == path) {
                self.reject_json_save(&doc.source_key(), SaveState::Skipped, "文件变更进行中，暂未保存");
            }
            return;
        }
        let Some(doc) = self.documents.iter_mut().find(|doc| doc.path == path) else { return; };
        doc.status = "正在后台保存完整文档…".into();
        let path = doc.path.clone();
        let generation = doc.generation;
        let revision = doc.content_revision(); // 保存回执结清内容身份，撤销仍使用单调增长的派生修订。
        let disk = doc.disk.clone();
        let pages = doc.pages.clone(); // 保存只共享有界源分块的Arc，不复制全文。
        let key = doc.source_key();
        let ticket = if self.pending_json_save(&key) {
            self.save_ticket
        } else {
            self.begin_save_files(vec![key.save_file(disk.path.clone(), revision)], false)
        };
        let roots = self.source_roots();
        self.saving = Some(path.clone());
        self.io = Some(IoSlot::Save {
            roots,
            request: SaveRequest::One { ticket, path, generation, revision, disk, pages },
        });
    }

    /// 等待 JSON 校验时可以切走。只有原文件的同代请求能接续这张保存票据。
    fn pending_json_save(&self, key: &SourceKey) -> bool {
        let Some([row]) = self.save_files.as_deref() else { return false; };
        !self.last_save_batch && row.state == SaveState::Running
            && row.document.key.as_os_str() == key.path.as_str()
            && row.document.owner == SaveOwner::Generation(key.generation)
    }

    pub fn reject_json_save(&mut self, key: &SourceKey, state: SaveState, message: &str) {
        if self.pending_json_save(key) && let Some(files) = &mut self.save_files {
            let row = &mut std::sync::Arc::make_mut(files)[0];
            row.state = state;
            row.detail = Some(message.into());
        }
    }
}

impl DocumentState {
    pub fn sidebar_load_request(&mut self) -> Option<LoadRequest> {
        let (path, expected_document) = self.sidebar_rules.pending.take()?;
        if expected_document.is_none() && self.documents.iter().any(|doc| doc.path == path) {
            return None; // 可能已经通过中央标签读到了同一份文件。
        }
        self.load_ticket = self.load_ticket.wrapping_add(1);
        self.sidebar_rules.loading = true;
        Some(LoadRequest { path, ticket: self.load_ticket, expected_document })
    }

    pub fn load_error(&mut self, path: &str, error: String, central: bool, sidebar_load: bool) {
        if let Some(doc) = self.documents.iter_mut().find(|doc| doc.path == path) {
            doc.status.clone_from(&error);
        }
        if sidebar_load { self.sidebar_rules.error.clone_from(&error); }
        if central { self.error = error; }
    }
}
