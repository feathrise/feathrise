//! 在已验明归属的普通立方体工程内完成全局建层、改名、配对、引用检查与实际属性选择。
use super::driver::click_text;
use bevy::{
    prelude::*,
    render::view::screenshot::{Screenshot, save_to_disk},
    text::EditableText,
};
use feathrise_editor_ui::EditorButtonClick;
use feathrise_scene_content::{
    CollisionCatalog, CollisionLayerId, CollisionResponse, ScenePlacementRecord,
};
use std::path::Path;

pub(super) const NAME: &str = "验收地板";
const INITIAL: &str = "验收临时层";
const UNUSED: &str = "可删除验收层";

#[derive(Default)]
pub(super) struct Probe {
    stage: u8,
    id: Option<CollisionLayerId>,
}

fn fill(world: &mut World, name: &str, value: &str) -> bool {
    let Some(mut input) = world
        .query::<(&Name, &mut EditableText)>()
        .iter_mut(world)
        .find_map(|(field, input)| (field.as_str() == name).then_some(input))
    else {
        return false;
    };
    input.clear();
    input.editor.set_text(value);
    true
}

fn close_tab(world: &mut World) -> Result<Option<Entity>, String> {
    let entity =
        feathrise_editor_scene::standalone::scene_format_validation::collision_close_button(world)?;
    if let Some(e) = entity {
        world.entity_mut(e).insert(EditorButtonClick::triggered());
    }
    Ok(entity)
}

impl Probe {
    pub(super) fn advance(
        &mut self,
        world: &mut World,
        record: &ScenePlacementRecord,
        reopen: bool,
        pulse: &mut Option<Entity>,
        dir: &Path,
        proof: &mut serde_json::Value,
    ) -> Result<bool, String> {
        let table = world.resource::<CollisionCatalog>().clone();
        if reopen || self.stage == 18 {
            let Some(layer) = table
                .layer(record.collision_layer)
                .filter(|l| l.name == NAME)
            else {
                return Ok(false);
            };
            let solid = table.masks(layer.id).unwrap();
            let bound = world
                .query::<(
                    &feathrise_scene_content::CollisionLayerId,
                    &avian3d::prelude::CollisionLayers,
                    &ChildOf,
                )>()
                .iter(world)
                .any(|(id, mask, parent)| {
                    *id == layer.id
                        && mask.memberships.0 == solid.0
                        && mask.filters.0 == solid.1
                        && world
                            .get::<feathrise_scene::ScenePlacementInstance>(parent.parent())
                            .is_some_and(|i| i.id() == record.id)
                });
            if bound {
                proof["collision_layer"] = serde_json::json!({"name":NAME,"id":layer.id,"collider":true,"reopened":reopen});
            }
            return Ok(bound);
        }
        proof["collision_stage"] = self.stage.into();
        let clicked = match self.stage {
            0 => click_text(world, "碰撞层　默认环境 ▼"),
            1 => click_text(world, "管理工程碰撞层…"),
            2 | 4 => {
                let value = if self.stage == 2 { INITIAL } else { NAME };
                if fill(world, "碰撞层名称输入", value) {
                    self.stage += 1;
                }
                return Ok(false);
            }
            3 => click_text(world, "新增"),
            5 => {
                let Some(l) = table.layers.iter().find(|l| l.name == INITIAL) else {
                    return Ok(false);
                };
                self.id = Some(l.id);
                click_text(world, "改名")
            }
            6 => {
                if !table
                    .layers
                    .iter()
                    .any(|l| Some(l.id) == self.id && l.name == NAME)
                {
                    return Ok(false);
                }
                click_text(world, "默认环境　忽略")
            }
            7 => {
                if table.response(self.id.unwrap(), CollisionLayerId::WORLD)
                    != CollisionResponse::Block
                {
                    return Ok(false);
                }
                close_tab(world)?
            }
            // 管理链接保留了展开的检查器。随后使用真实层按钮修改摆放记录。
            8 => click_text(world, NAME),
            9 => {
                if Some(record.collision_layer) != self.id {
                    return Ok(false);
                }
                click_text(world, "碰撞层　验收地板 ▼")
            }
            10 => click_text(world, "管理工程碰撞层…"),
            11 => click_text(world, "删除此层"),
            12 => {
                let refused = world
                    .query::<&Text>()
                    .iter(world)
                    .any(|t| t.contains("无法删除"));
                let found = world
                    .query::<&Text>()
                    .iter(world)
                    .any(|t| t.contains(&record.id) && t.contains("打开的草稿"));
                if !refused || !found {
                    return Ok(false);
                }
                world
                    .spawn(Screenshot::primary_window())
                    .observe(save_to_disk(dir.join("collision-settings.png")));
                self.stage += 1;
                return Ok(false);
            }
            13 => {
                if !dir.join("collision-settings.png").is_file() {
                    return Ok(false);
                }
                if fill(world, "碰撞层搜索输入", "没有这个层") {
                    self.stage += 1;
                }
                return Ok(false);
            }
            14 => {
                if !world
                    .query::<&Text>()
                    .iter(world)
                    .any(|t| t.as_str() == "没有匹配的碰撞层")
                {
                    return Ok(false);
                }
                fill(world, "碰撞层搜索输入", "");
                fill(world, "碰撞层名称输入", UNUSED);
                proof["layer_search_verified"] = true.into();
                self.stage += 1;
                return Ok(false);
            }
            15 => click_text(world, "新增"),
            16 => {
                if !table.layers.iter().any(|l| l.name == UNUSED) {
                    return Ok(false);
                }
                click_text(world, "删除此层")
            }
            17 => {
                if table.layers.iter().any(|l| l.name == UNUSED)
                    || !world
                        .query::<&Text>()
                        .iter(world)
                        .any(|t| t.as_str() == "已删除无引用的碰撞层")
                {
                    return Ok(false);
                }
                proof["unused_layer_deleted"] = true.into();
                close_tab(world)?
            }
            _ => unreachable!(),
        };
        if let Some(entity) = clicked {
            *pulse = Some(entity);
            self.stage += 1;
        }
        Ok(false)
    }
}
