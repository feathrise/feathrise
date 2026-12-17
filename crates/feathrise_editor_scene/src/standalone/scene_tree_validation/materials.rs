//! 用场景树真实鼠标菜单分别整理源 GLB 和主场景，核对文件范围、历史和发布后的目录。

use super::*;
use crate::types::EditorAction;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::standalone::validation_fixture) enum Stage {
    Show(u8), Expand(u8), Menu(Target, u8), Capture(Target), Choose(Target, u8), Verify(Target, u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::standalone::validation_fixture) enum Target { Mesh, Source, MainGroup, MainItem }

fn row(world: &mut World, target: Target) -> Option<Entity> {
    let instance = matches!(target, Target::Mesh | Target::Source).then_some(MODEL);
    let matches = |file: &crate::ui::gltf_browser::mounted::FileRow| {
        file.validation_row(instance).is_some_and(|(item, _)| match target {
            Target::Mesh => matches!(item.kind, Kind::Mesh(_)) && item.name == MESH,
            Target::MainItem => item.kind == Kind::Material && item.index == 1,
            _ => item.kind.is_material() && item.kind != Kind::Material,
        })
    };
    tree_object_row(world,
        |object, _, _| matches!(&object.key, SceneObjectKey::GlbMaterials { file, .. }
            | SceneObjectKey::SourceGlbData { file, .. } if matches(file)),
        |entry| matches!(&entry.kind, EditorGltfBrowserEntryKind::FileContent(file) if matches(file)))
}

fn unused(world: &World, relative: &str) -> Option<bool> {
    let path = crate::authoring::workspace_asset_root().join(relative);
    let index = crate::ui::gltf_browser::validation_file_index(world, &path)?;
    Some((0..index.len()).any(|raw| index.get(raw).is_some_and(|row|
        row.kind == Kind::Material && row.name == "验收闲置材质")))
}

pub(super) fn advance(world: &mut World, stage: &mut Stage, revision: &mut u64, pulse: &mut Option<Entity>)
    -> Result<Option<Value>, String> {
    *stage = match *stage {
        Stage::Show(frame) => set_compact(world, false, frame)?.map_or(Stage::Expand(0), Stage::Show),
        Stage::Expand(frame) => {
            let Some(root) = scene_row(world, MODEL, false) else { return Ok(None); };
            let arrow = row_arrow(world, root)?;
            click_control(world, arrow, frame)?.map_or(Stage::Menu(Target::Mesh, 0), Stage::Expand)
        }
        Stage::Menu(target, frame) => {
            let Some(row) = row(world, target) else { return Ok(None); };
            let hit = row_name(world, row).unwrap_or(row);
            right_click_tree(world, Some(row), hit, frame)?.map_or(Stage::Capture(target), |next| Stage::Menu(target, next))
        }
        Stage::Capture(target) => {
            let cleanup = visible_action_for_validation(world, SceneMenuAction::CleanUnusedMaterials).is_some();
            if target == Target::Mesh {
                if visible_action_for_validation(world, SceneMenuAction::CollapseDescendants).is_none() { return Ok(None); }
                if cleanup { return Err("源网格误显示材质清理命令".into()); }
            } else if !cleanup { return Ok(None); }
            for action in [SceneMenuAction::ExpandDescendants, SceneMenuAction::CollapseDescendants, SceneMenuAction::CollapseOtherBranches] {
                if visible_action_for_validation(world, action).is_some() != (target != Target::MainItem) {
                    return Err(format!("文件目录分支菜单不符：{target:?}"));
                }
            }
            if target == Target::Mesh {
                *revision = world.resource::<EditorAuthoringSession>().revision;
                request_screenshot(world, "source-mesh-menu.png")?;
            } else if target == Target::Source {
                if unused(world, ASSET_PATH) != Some(true) || unused(world, MAIN_ASSET_PATH) != Some(true) {
                    return Err("两份 GLB 应各有一项闲置材质".into());
                }
                request_screenshot(world, "source-material-menu.png")?;
            } else if target == Target::MainGroup {
                request_screenshot(world, "main-material-menu.png")?;
            }
            Stage::Choose(target, 0)
        }
        Stage::Choose(target, frame) => {
            if frame == 0 && target != Target::MainItem {
                let Some(result) = world.get_resource_mut::<StartupScreenshot>().and_then(|mut shot| check_ready(&mut shot.0))
                    else { return Ok(None); };
                result?;
                world.remove_resource::<StartupScreenshot>();
            }
            let action = match target {
                Target::Mesh => SceneMenuAction::CollapseDescendants,
                Target::MainGroup => SceneMenuAction::ExpandDescendants,
                _ => SceneMenuAction::CleanUnusedMaterials,
            };
            let button = visible_action_for_validation(world, action).ok_or("文件目录菜单提前关闭")?;
            let done = if target == Target::MainGroup { Stage::Menu(Target::MainItem, 0) } else { Stage::Verify(target, 0) };
            click_control(world, button, frame)?.filter(|&next| next < 3).map_or(done, |next| Stage::Choose(target, next))
        }
        Stage::Verify(Target::Mesh, _) => {
            let Some(entity) = row(world, Target::Mesh) else { return Ok(None); };
            let browser = world.resource::<EditorGltfBrowserState>();
            let Some(index) = world.get::<SceneEditorGltfBrowserRow>(entity).and_then(|slot| slot.bound_entry(browser))
                else { return Ok(None); };
            if !matches!(&browser.entries[index].kind, EditorGltfBrowserEntryKind::FileContent(file)
                if matches!(file.validation_row(Some(MODEL)), Some((_, Some(true))))) { return Ok(None); }
            if world.resource::<EditorAuthoringSession>().revision != *revision { return Err("折叠分支改写了作者数据".into()); }
            Stage::Menu(Target::Source, 0)
        }
        Stage::Verify(target, pass) => {
            let session = world.resource::<EditorAuthoringSession>();
            let source = target == Target::Source;
            if session.revision == *revision || unused(world, ASSET_PATH) != Some(pass == 1)
                || unused(world, MAIN_ASSET_PATH) != Some(source) { return Ok(None); }
            let history = if pass == 1 { session.redo.last() } else { session.undo.last() };
            if !matches!(history, Some(EditorCommand::SourceGlbsChanged { before, after, .. })
                if after.differs_at(before, ASSET_PATH) == source && after.differs_at(before, MAIN_ASSET_PATH) != source)
            { return Err("右键清理未准确限定到所点击文件的单笔历史".into()); }
            *revision = session.revision;
            if !source { return Ok(Some(json!({"startup":{"materials":[ASSET_PATH, MAIN_ASSET_PATH]}}))); }
            if pass == 2 { Stage::Menu(Target::MainGroup, 0) } else {
                let action = if pass == 0 { EditorAction::Undo } else { EditorAction::Redo };
                let button = crate::standalone::scene_format_validation::action_button(world, action).ok_or("历史按钮不可用")?;
                world.entity_mut(button).insert(EditorButtonClick::triggered());
                *pulse = Some(button);
                Stage::Verify(target, pass + 1)
            }
        }
    };
    Ok(None)
}
