//! 预览、已选片段与显式动画编辑分开记录，编辑权限绑定当前作者来源和工作区。

use crate::resources::{AnimationEditorState, WeightFrame};
use feathrise_editor_core::PresetWorkspaceTab;
use std::path::Path;

#[derive(Default)]
pub struct AnimationEditMode {
    tab: Option<PresetWorkspaceTab>,
    editing_source: Option<u64>,
}

impl AnimationEditorState {
    /// 撤销先还原临时姿势，已提交的关键帧历史保持原游标。
    pub fn revert_temporary_pose(&mut self) -> bool {
        let reverted = self.current_mut().is_some_and(|session| session.pose.take().is_some());
        if reverted { self.changed(); }
        reverted
    }

    pub fn sync_animation_scope(&mut self, tab: PresetWorkspaceTab, open: bool, weights: bool) {
        let switched = self.edit_mode.tab.replace(tab).is_some_and(|old| old != tab);
        if !open {
            self.return_to_animation_preview();
        } else if switched || weights {
            // 临时切到场景只结束写入。返回同一文档时，可直接从原时间轴重新进入编辑。
            self.exit_animation_edit();
        }
    }

    pub fn return_to_animation_preview(&mut self) {
        if let Some(session) = self.current_mut() { session.selected_clip = None; }
        self.exit_animation_edit();
    }

    fn writable_source(&self) -> bool {
        // 工程动作已经校验并复用源 GLB 的作者会话。角色文件只提供预览目标。
        (self.in_place_rig_preview() || !self.retargeting())
            && self.author_path().is_some_and(|path| !self.source_write_reserved(path))
            && self.active_document().is_some_and(|doc| !doc.read_only)
    }

    pub fn can_select_current_clip(&self) -> bool {
        self.writable_source() && self.current().is_some_and(|session|
            session.document.clips.get(session.clip).is_some())
    }

    pub fn select_current_clip(&mut self) -> bool {
        if !self.can_select_current_clip() {
            return false;
        }
        let session = self.current_mut().expect("已确认当前片段可选");
        session.selected_clip = Some(session.clip);
        self.changed();
        true
    }

    /// 空片段与人形动作都写入当前 GLB；生成后先选中片段，编辑权限仍由用户显式开启。
    pub fn queue_new_clip(&mut self, motions: Option<crate::motion::MotionRequest>) -> Result<(), String> {
        use crate::{resources::PendingAction, types::Command};
        if self.busy() || !self.can_create_clip() {
            return Err("请先完成当前编辑、姿势或保存任务".into());
        }
        let session = &self.sessions[self.active.as_ref().unwrap()];
        if session.source_changed {
            return Err("源 GLB 已在外部修改，请先解决文件冲突".into());
        }
        let command = match motions {
            Some(request) => Command::GenerateMotions { expected: session.document.clone(), request },
            None => Command::CreateClip,
        };
        self.exit_animation_edit();
        self.stop_rig_preview();
        self.playing = false;
        self.pending = Some(PendingAction::Command(command));
        Ok(())
    }

    pub fn can_create_clip(&self) -> bool {
        self.active.as_ref().filter(|path| self.source_write_blocker(path).is_none())
            .and_then(|path| self.sessions.get(path)).is_some_and(|session|
            session.pose.is_none() && session.document.can_create_clip())
    }

    pub fn can_edit_selected(&self) -> bool {
        self.can_select_current_clip()
            && self.current().is_some_and(|session| session.selected_clip == Some(session.clip))
    }

    pub fn enter_animation_edit(&mut self) -> bool {
        if !self.can_edit_selected() {
            return false;
        }
        self.edit_mode.editing_source = Some(self.source_revision);
        if let Some(session) = self.current_mut() {
            session.timeline_open = true;
        }
        self.playing = false;
        self.changed();
        true
    }

    /// 收起时间轴时保留已确认的动画草稿；临时姿势仍须先插入或还原。
    pub fn close_animation_timeline(&mut self) -> bool {
        if let Some(source) = self.author_path().map(Path::to_owned)
            && !self.close_timeline_session(&source)
        {
            return false;
        }
        if let Some(session) = self.active.as_ref().and_then(|path| self.sessions.get_mut(path)) {
            session.selected_clip = None;
            session.timeline_open = false;
        }
        self.stop_rig_preview();
        self.playing = false;
        self.return_to_animation_preview();
        self.changed();
        true
    }

    /// 从场景打开指定源文件时只收起该文件，不能关闭当前其他标签的动画。
    pub fn close_animation_timeline_for_source(&mut self, source: &Path) -> bool {
        let current = self.author_path() == Some(source);
        if !self.close_timeline_session(source) { return false; }
        if current {
            self.stop_rig_preview();
            self.playing = false;
            self.return_to_animation_preview();
            self.changed();
        }
        true
    }

    fn close_timeline_session(&mut self, source: &Path) -> bool {
        if let Some(session) = self.sessions.get_mut(source) {
            if session.pose.is_some() {
                self.status = "请先插入或还原临时姿势".into();
                return false;
            }
            session.selected_clip = None;
            session.timeline_open = false;
        }
        true
    }

    /// 时间轴是否由当前动作会话或显式动作预览打开；各宿主共用这一显示条件。
    pub fn timeline_shown(&self) -> bool {
        self.current().is_some_and(|session| session.timeline_open)
            || self.in_place_rig_preview() || self.editing_animation()
    }

    /// 临时姿势留在同一作者会话；画布手势松开、真实姿态发布后才可从选中骨进入修权。
    pub fn can_begin_pose_weights(&self) -> bool {
        self.editing_animation() && !self.busy() && !self.owns_mouse()
            && self.weight_frame(self.position()).is_some()
            && self.current().is_some_and(|session| !session.source_changed
                && session.selected_node.is_some_and(|node| session.document.can_animate_node(node)))
    }

    /// 修权时可临时浏览同一动作的其他时间。换动作、模型绑定或源文件后书签失效。
    pub fn can_return_to_pose(&self, frame: WeightFrame) -> bool {
        self.weight_frame(frame.time) == Some(frame) && self.can_edit_selected()
            && self.current().is_some_and(|session| !session.source_changed
                && (session.pose.is_none() || session.position == frame.time))
    }

    pub fn restore_pose_weights(&mut self, frame: WeightFrame, source_node: usize) -> bool {
        if self.busy() || !self.can_return_to_pose(frame) {
            return false;
        }
        let Some(session) = self.current_mut().filter(|session| session.document.can_animate_node(source_node)) else {
            return false;
        };
        // 允许在片段末尾以外摆姿。修权期间平移时间尺不应把这个已显示过的帧截回时长终点。
        session.position = frame.time;
        session.elapsed = f64::from(frame.time);
        // 权重树可以另选关节。动画仍以源骨骼定位，未换骨时保留原通道、关键帧选区和滚动位置。
        if session.selected_node != Some(source_node) {
            self.select_pose_node(source_node);
        }
        self.weight_rest = None;
        self.enter_animation_edit()
    }

    pub fn exit_animation_edit(&mut self) {
        if self.edit_mode.editing_source.take().is_some() {
            // 失效旧按钮和数值绑定，画布输入复验模式后还原未提交手势。
            self.changed();
        }
    }

    pub fn editing_animation(&self) -> bool {
        // 权限随当前来源保留。撤销唯一片段后，仍可在同一编辑态重做。
        self.edit_mode.editing_source == Some(self.source_revision) && self.writable_source()
    }
}
