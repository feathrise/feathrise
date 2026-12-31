//! 首先在同一个场景树中完成复制、撤销、重做，再用原菜单把当前东门交给 Blender。

use super::{MODEL, Run, gates, rendered};
use super::super::blender_handoff::{Visit::Save, active, confirm_export, positions, read_evidence, same_positions, signal};
use crate::{
    authoring::EditorAuthoringSession, resources::SceneEditorState,
    ui::{file_manager_validation::{evidence, fixture_focus},
        scene_context_menu::{SceneMenuAction, press_action_for_validation, visible_action_for_validation}},
};
use bevy::prelude::*;
use serde_json::{Value, json};
use std::path::Path;

#[derive(Resource)]
enum Exchange {
    OpenMenu(u8),
    Menu,
    Launch,
    Import,
    Preview,
    Closing(Value),
}

pub(super) fn advance(world: &mut World, run: &mut Run, pulse: &mut Option<Entity>) -> Result<Option<Value>, String> {
    fixture_focus(world);
    if !world.contains_resource::<Exchange>() { world.insert_resource(Exchange::OpenMenu(0)); }
    world.resource_scope(|world, mut stage: Mut<Exchange>| {
        let output = &run.output;
        match &*stage {
            Exchange::OpenMenu(frame) => {
                // 在已经换源的真实树行上发出右键，验证菜单冻结的也是东门而非其他共享实例。
                let Some(row) = super::visible_scene_row(world, MODEL, false) else { return Ok(None); };
                *stage = super::right_click_tree(world, Some(row), row, *frame)?.map_or(Exchange::Menu, Exchange::OpenMenu);
            }
            Exchange::Menu => {
                let action = SceneMenuAction::EditInBlender;
                if visible_action_for_validation(world, action).is_none() { return Ok(None); }
                let path = output.join("placement-blender-menu.png");
                let Some(shot) = evidence::capture(world, &mut run.capture, &path)? else { return Ok(None); };
                run.menu_shot = shot;
                *pulse = Some(press_action_for_validation(world, action).ok_or("东门的 Blender 菜单已失效")?);
                *stage = Exchange::Launch;
            }
            Exchange::Launch => {
                if !output.join("blender-save.started").is_file() { return Ok(None); }
                signal(output, Save, "launch")?;
                *stage = Exchange::Import;
            }
            Exchange::Import => {
                let Some(imported) = read_evidence(output, Save, "imported")? else {
                    if !active(world) { return Err(format!("东门副本导入失败：{}", world.resource::<SceneEditorState>().status)); }
                    return Ok(None);
                };
                let Some(visible) = rendered(world, false) else { return Ok(None); };
                if imported["copy"] != run.destination || imported["source_sha256"] != run.initial_sha256
                    || !same_positions(&positions(&imported, "positions")?, &positions(&visible, "east")?)
                    || !active(world)
                { return Err(format!("Blender 导入的不是当前东门副本：{imported}")); }
                signal(output, Save, "export")?;
                *stage = Exchange::Preview;
            }
            Exchange::Preview => {
                if !active(world) { return Err("首次东门预览前 Blender 已退出".into()); }
                let Some(preview) = adopted(world, run, "exported", 2)? else { return Ok(None); };
                // 第一次只在真实图元已经换源后确认，第二次保存紧接退出，核对末次回执的采用。
                signal(output, Save, "finish")?;
                *stage = Exchange::Closing(preview);
            }
            Exchange::Closing(preview) => {
                if active(world) { return Ok(None); }
                let Some(mut proof) = adopted(world, run, "finished", 3)? else { return Ok(None); };
                if Path::new(proof["session"].as_str().ok_or("缺少 Blender 会话路径")?).exists() {
                    return Err("东门验收的 Blender 临时会话未回收".into());
                }
                proof["preview"] = preview.clone();
                return Ok(Some(proof));
            }
        }
        Ok(None)
    })
}

fn adopted(world: &mut World, run: &Run, event: &str, undo: usize) -> Result<Option<Value>, String> {
    let Some(receipt) = read_evidence(&run.output, Save, event)? else {
        if event == "finished" { return Err("Blender 退出后没有留下最终回执".into()); }
        return Ok(None);
    };
    let records = gates(world).ok_or("Blender 保存后缺少门的摆放记录")?;
    let digest = receipt["glb_sha256"].as_str().ok_or("Blender 回执缺少文件摘要")?;
    // 初始副本已不同于西门原件，不能把仍在显示的副本误认为首次出件。
    if !records[0].asset_path.ends_with(&format!("blender-{digest}.glb")) {
        if active(world) { return Ok(None); }
        return Err(format!("东门未采用最后一次 Blender 出件：{}", world.resource::<SceneEditorState>().status));
    }
    let mut expected = run.original.clone();
    expected[0].asset_path.clone_from(&records[0].asset_path);
    let session = world.resource::<EditorAuthoringSession>();
    let history = [session.undo.len(), session.redo.len()];
    if records != expected || history != [undo, 0] {
        return Err("Blender 回填改变了三门的其他字段，或没有每次只产生一笔历史".into());
    }
    let Some(mut proof) = confirm_export(world, &run.assets, receipt)? else { return Ok(None); };
    proof["history"] = json!(history);
    Ok(Some(proof))
}
