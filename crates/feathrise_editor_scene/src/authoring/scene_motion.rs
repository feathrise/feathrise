//! 场景会话持有当前草稿与撤销历史，动画文档同时服务于预览、保存和来源核验。

pub use feathrise_editor_scene_model::motion::*;

impl super::EditorAuthoringSession {
    fn scene_motion(&mut self) -> Result<&mut SceneMotionDocument, String> {
        self.draft
            .as_mut()
            .map(|draft| &mut draft.motion)
            .ok_or_else(|| "当前未加载场景".into())
    }

    fn record_clip_change(&mut self, change: SceneMotionClipChange) -> String {
        let id = change.id().to_owned();
        self.undo
            .push(super::EditorCommand::SceneMotionClipChanged(
                Box::new(change),
            ));
        // 由原输入系统统一将已作废的重做历史移交后台释放。
        id
    }

    pub(crate) fn new_scene_motion_clip(&mut self, name: &str) -> Result<String, String> {
        let change = self.scene_motion()?.create(name)?;
        Ok(self.record_clip_change(change))
    }

    pub(crate) fn duplicate_scene_motion_clip(&mut self, id: &str) -> Result<String, String> {
        let change = self.scene_motion()?.duplicate(id)?;
        Ok(self.record_clip_change(change))
    }

    pub(crate) fn add_trimmed_scene_motion_clip(&mut self, change: SceneMotionClipChange) -> Result<String, String> {
        let motion = self.scene_motion()?;
        motion.apply_clip_history(&change, false)?;
        motion.select_clip(change.id());
        Ok(self.record_clip_change(change))
    }

    pub(crate) fn remove_scene_motion_clip(&mut self, id: &str) -> Result<(), String> {
        let change = self.scene_motion()?.remove(id)?;
        self.record_clip_change(change);
        Ok(())
    }

    pub(crate) fn rename_scene_motion_clip(&mut self, id: &str, name: &str) -> Result<(), String> {
        if let Some((before, after)) = self.scene_motion()?.rename(id, name)? {
            self.undo
                .push(super::EditorCommand::SceneMotionNameChanged {
                    clip_id: id.into(),
                    before,
                    after,
                });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
