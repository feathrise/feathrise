//! 在真实场景树右键清理已移除的外部摆放，沿用场景历史、保存和重开流程。

use super::*;
use crate::types::EditorAction;

pub(super) const REMOVE_IDS: [&str; 2] = ["scene-tree-group-0", "scene-tree-group-1"];

pub(super) fn removal_only() -> bool {
    std::env::var("FEATHRISE_SCENE_TREE_STARTUP_VALIDATION").as_deref() == Ok("loose")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::standalone::validation_fixture) enum Stage {
    Show(u8), Menu(u8), Capture, Clean(u8), Verify(u8), Hide(u8), Restore(u8), Restored,
}

pub(super) fn visible(world: &World, name: &str) -> bool {
    world.resource::<EditorGltfBrowserState>().entries.iter().any(|entry| entry.display_name == name)
}

pub(super) fn advance(world: &mut World, stage: &mut Stage, revision: &mut u64, pulse: &mut Option<Entity>) -> Result<bool, String> {
    let old = visible(world, "验收已移除摆放");
    let keep = visible(world, "验收独立节点");
    *stage = match *stage {
        Stage::Show(frame) => {
            if frame == 0 && (old || keep || !world.resource::<crate::SceneEditorSidebarState>().scene_tree.compact) {
                return Err("首屏应默认精简并隐藏未加入场景的节点".into());
            }
            set_compact(world, false, frame)?.map_or(Stage::Menu(0), Stage::Show)
        }
        Stage::Menu(frame) => {
            let Some(row) = world.query::<(Entity, &SceneObjectRow)>().iter(world).find_map(|(entity, target)| {
                (target.0.as_ref()?.key == SceneObjectKey::LooseNodes && ui_visible(world, entity)).then_some(entity)
            }) else { return Ok(false); };
            if !old || !keep { return Ok(false); }
            right_click_tree(world, Some(row), row, frame)?.map_or(Stage::Capture, Stage::Menu)
        }
        Stage::Capture => {
            if visible_action_for_validation(world, SceneMenuAction::CleanLoosePlacements).is_none() { return Ok(false); }
            request_screenshot(world, "scene-tree-loose-menu.png")?;
            Stage::Clean(0)
        }
        Stage::Clean(frame) => {
            if frame == 0 {
                let Some(result) = world.get_resource_mut::<StartupScreenshot>().and_then(|mut shot| check_ready(&mut shot.0))
                    else { return Ok(false); };
                result?;
                world.remove_resource::<StartupScreenshot>();
            }
            let button = visible_action_for_validation(world, SceneMenuAction::CleanLoosePlacements).ok_or("清理菜单提前关闭")?;
            click_control(world, button, frame)?.filter(|&next| next < 3).map_or(Stage::Verify(0), Stage::Clean)
        }
        Stage::Verify(pass) => {
            let session = world.resource::<EditorAuthoringSession>();
            if session.revision == *revision || old != (pass == 1) || !keep { return Ok(false); }
            let history = if pass == 1 { session.redo.last() } else { session.undo.last() };
            if !matches!(history, Some(EditorCommand::SourceGlbsChanged { before, after, .. })
                if after.cleanup_since(before).is_some_and(|change| change.count == 1))
            { return Err("清理未生成单笔主场景历史".into()); }
            if pass == 2 {
                *revision = session.revision;
                Stage::Hide(0)
            } else {
                let action = if pass == 0 { EditorAction::Undo } else { EditorAction::Redo };
                let Some(button) = crate::standalone::scene_format_validation::action_button(world, action) else { return Ok(false); };
                *revision = world.resource::<EditorAuthoringSession>().revision;
                world.entity_mut(button).insert(EditorButtonClick::triggered());
                *pulse = Some(button);
                Stage::Verify(pass + 1)
            }
        }
        Stage::Hide(frame) => set_compact(world, true, frame)?.map_or(Stage::Restore(0), Stage::Hide),
        Stage::Restore(frame) => {
            // 等待精简目录实际采用，再恢复完整显示，供后面的网格层级和重开检查使用。
            if frame == 0 && (old || keep) { return Ok(false); }
            set_compact(world, false, frame)?.map_or(Stage::Restored, Stage::Restore)
        }
        Stage::Restored => return Ok(!old && keep),
    };
    Ok(false)
}
