//! 在独占立方体工程内验证碰撞管理的分栏和矩阵交互、实际属性选择与重开。
use super::driver::{click_text, press_button, visible};
use bevy::{
    prelude::*,
    render::view::screenshot::{Screenshot, save_to_disk},
    text::EditableText,
    ui::InteractionDisabled,
};
use feathrise_editor_ui::InteractionButton;
use feathrise_scene_content::{
    CollisionCatalog, CollisionLayerId, CollisionResponse, ScenePlacementRecord,
};
use std::path::Path;

pub(super) const NAME: &str = "验收地板";
const INITIAL: &str = "验收临时层";
const UNUSED: &str = "可删除验收层";
const DETAILS_SCREENSHOT: &str = "collision-details.png";
const MATRIX_SCREENSHOT: &str = "collision-matrix.png";
const COMPLETE: u8 = 35;

#[derive(Default)]
pub(super) struct Probe {
    stage: u8,
    id: Option<CollisionLayerId>,
    screenshot_pending: bool,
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
    Ok(entity.map(|entity| press_button(world, entity)))
}

fn has_label(world: &mut World, label: &str) -> bool {
    world
        .query::<(Entity, &Text)>()
        .iter(world)
        .any(|(entity, text)| text.as_str() == label && visible(world, entity))
}

fn response_button(
    world: &mut World,
    from: CollisionLayerId,
    to: CollisionLayerId,
    response: CollisionResponse,
) -> Option<Entity> {
    // 多个单元格有相同响应，按双端身份定位实际按钮，再核对可见的下拉文字。
    let name = format!("碰撞关系:{}:{}", from.0, to.0);
    let caption = format!("{} ▼", response.label());
    world
        .query_filtered::<(Entity, &Name), (With<InteractionButton>, Without<InteractionDisabled>)>()
        .iter(world)
        .find_map(|(entity, marker)| {
            (marker.as_str() == name && visible(world, entity))
                .then_some(entity)
                .filter(|&button| {
                    world.get::<Children>(button).is_some_and(|children| {
                        children.iter().any(|child| {
                            world.get::<Text>(child).is_some_and(|text| text.as_str() == caption)
                                && visible(world, child)
                        })
                    })
                })
        })
}

fn draft_row_visible(world: &mut World, record: &ScenePlacementRecord) -> bool {
    let mut named = world.query::<(Entity, &Name)>();
    let mut children = world.query::<&Children>();
    let hierarchy = children.query(world);
    named.iter(world).any(|(row, name)| {
        if name.as_str() != "碰撞层引用行" || !visible(world, row) {
            return false;
        }
        let mut id = false;
        let mut draft = false;
        // 对象 ID 与来源应出现在同一条连续列表记录，避免把相邻记录误判为命中。
        for entity in hierarchy.iter_descendants(row) {
            if let Some(text) = world.get::<Text>(entity).filter(|_| visible(world, entity)) {
                id |= text.as_str() == record.id;
                draft |= text.as_str() == "打开的草稿";
            }
        }
        id && draft
    })
}

fn references_visible(
    world: &mut World,
    record: &ScenePlacementRecord,
    scope: &str,
    proof: &mut serde_json::Value,
) -> bool {
    let scope_checked = has_label(world, scope);
    let draft_found = draft_row_visible(world, record);
    let loaded = world
        .query::<(Entity, &Text)>()
        .iter(world)
        .any(|(entity, text)| {
            visible(world, entity) && text.starts_with("找到 ") && text.ends_with(" 条引用")
        });
    proof["reference_ui"] = serde_json::json!({"scope":scope,"scope_checked":scope_checked,"draft_found":draft_found,"loaded":loaded});
    scope_checked && draft_found && loaded
}

impl Probe {
    fn screenshot(&mut self, world: &mut World, dir: &Path, file: &str) -> bool {
        let path = dir.join(file);
        if self.screenshot_pending {
            if !path.is_file() {
                return false;
            }
            self.screenshot_pending = false;
            true
        } else {
            world
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(path));
            self.screenshot_pending = true;
            false
        }
    }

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
        let default_layer = CollisionLayerId::WORLD;
        if reopen || self.stage == COMPLETE {
            let Some(layer) = table
                .layer(record.collision_layer)
                .filter(|l| l.name == NAME)
            else {
                return Ok(false);
            };
            if table.response(layer.id, default_layer) != CollisionResponse::Sense {
                return Ok(false);
            }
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
                proof["collision_response"] = "感应".into();
            }
            return Ok(bound);
        }
        proof["collision_stage"] = self.stage.into();
        let clicked = match self.stage {
            // 层名和下拉箭头分开排版，按可见标题定位所属按钮。
            0 | 18 => click_text(world, "碰撞层　默认环境"),
            1 => click_text(world, "管理工程碰撞层…"),
            2 => {
                if !has_label(world, "目标层") || !has_label(world, "查看引用") {
                    return Ok(false);
                }
                proof["collision_layouts"]["default"] = "分栏详情".into();
                click_text(world, "新增")
            }
            3 | 6 | 31 => {
                let value = match self.stage {
                    3 => INITIAL,
                    6 => NAME,
                    _ => UNUSED,
                };
                if fill(world, "碰撞层名称输入", value) {
                    self.stage += 1;
                }
                return Ok(false);
            }
            4 | 32 => click_text(world, "创建碰撞层"),
            5 => {
                let Some(l) = table.layers.iter().find(|l| l.name == INITIAL) else {
                    return Ok(false);
                };
                self.id = Some(l.id);
                click_text(world, "改名")
            }
            7 => click_text(world, "保存名称"),
            8 => {
                if !table
                    .layers
                    .iter()
                    .any(|l| Some(l.id) == self.id && l.name == NAME)
                {
                    return Ok(false);
                }
                response_button(world, self.id.unwrap(), default_layer, CollisionResponse::Ignore)
                    .map(|entity| press_button(world, entity))
            }
            9 => click_text(world, "阻挡"),
            10 => {
                if response_button(world, self.id.unwrap(), default_layer, CollisionResponse::Block)
                    .is_some()
                    && self.screenshot(world, dir, DETAILS_SCREENSHOT)
                {
                    proof["collision_layouts"]["details_response"] = "阻挡".into();
                    proof["collision_layouts"]["details_screenshot"] = DETAILS_SCREENSHOT.into();
                    self.stage += 1;
                }
                return Ok(false);
            }
            11 => click_text(world, "关系矩阵"),
            12 => {
                let id = self.id.unwrap();
                // 匹配上三角的反向列顺序，确认新层仍选中且同一对只展示一次。
                if !has_label(world, &format!("✓ {NAME}"))
                    || response_button(world, id, default_layer, CollisionResponse::Block).is_some()
                {
                    return Ok(false);
                }
                response_button(world, default_layer, id, CollisionResponse::Block)
                    .map(|entity| press_button(world, entity))
            }
            13 => click_text(world, "感应"),
            14 => {
                let id = self.id.unwrap();
                if table.response(id, default_layer) != CollisionResponse::Sense
                    || response_button(world, default_layer, id, CollisionResponse::Sense).is_none()
                {
                    return Ok(false);
                }
                proof["direct_response_option"] = "感应".into();
                proof["collision_layouts"]["matrix_response"] = "感应".into();
                click_text(world, "默认环境")
            }
            15 => {
                if !has_label(world, "✓ 默认环境") {
                    return Ok(false);
                }
                click_text(world, "分栏详情")
            }
            16 => {
                if !has_label(world, "目标层") || !has_label(world, "✓ 默认环境") {
                    return Ok(false);
                }
                proof["collision_layouts"]["selection_shared"] = true.into();
                click_text(world, NAME)
            }
            17 => {
                if response_button(world, self.id.unwrap(), default_layer, CollisionResponse::Sense)
                    .is_none()
                {
                    return Ok(false);
                }
                proof["collision_layouts"]["reverse_response_shared"] = true.into();
                close_tab(world)?
            }
            // 经属性下拉改变实际摆放记录，再从交互目录打开同一管理页。
            19 => click_text(world, NAME),
            20 => {
                if Some(record.collision_layer) != self.id
                    || !has_label(world, &format!("碰撞层　{NAME}"))
                {
                    return Ok(false);
                }
                click_text(world, "交互")
            }
            21 => click_text(world, "碰撞管理"),
            22 => {
                if !has_label(world, "目标层") || !has_label(world, "✓ 验收地板") {
                    return Ok(false);
                }
                proof["gameplay_sidebar_entry"] = true.into();
                click_text(world, "查看引用")
            }
            23 => {
                if !references_visible(world, record, "✓ 当前场景", proof) {
                    return Ok(false);
                }
                proof["current_scene_references"] = true.into();
                click_text(world, "所有场景")
            }
            24 => {
                if !references_visible(world, record, "✓ 所有场景", proof) {
                    return Ok(false);
                }
                proof["all_scene_references"] = true.into();
                click_text(world, "关系矩阵")
            }
            25 => {
                let id = self.id.unwrap();
                if response_button(world, default_layer, id, CollisionResponse::Sense).is_some()
                    && references_visible(world, record, "✓ 所有场景", proof)
                    && self.screenshot(world, dir, MATRIX_SCREENSHOT)
                {
                    proof["collision_layouts"]["matrix_reference_scope_shared"] = true.into();
                    proof["collision_layouts"]["matrix_screenshot"] = MATRIX_SCREENSHOT.into();
                    self.stage += 1;
                }
                return Ok(false);
            }
            26 => click_text(world, "分栏详情"),
            27 => {
                if !references_visible(world, record, "✓ 所有场景", proof) {
                    return Ok(false);
                }
                click_text(world, "当前场景")
            }
            28 => {
                if !references_visible(world, record, "✓ 当前场景", proof) {
                    return Ok(false);
                }
                click_text(world, "删除此层")
            }
            29 => {
                let refused = world
                    .query::<(Entity, &Text)>()
                    .iter(world)
                    .any(|(entity, text)| visible(world, entity) && text.contains("无法删除"));
                if refused
                    && has_label(world, "✓ 所有场景")
                    && draft_row_visible(world, record)
                    && fill(world, "碰撞层搜索输入", "没有这个层")
                {
                    proof["used_layer_delete_refused"] = true.into();
                    self.stage += 1;
                }
                return Ok(false);
            }
            30 => {
                if !has_label(world, "没有匹配的碰撞层") {
                    return Ok(false);
                }
                let button = click_text(world, "新增");
                if button.is_some() {
                    fill(world, "碰撞层搜索输入", "");
                    proof["layer_search_verified"] = true.into();
                }
                button
            }
            33 => {
                if !table.layers.iter().any(|l| l.name == UNUSED) {
                    return Ok(false);
                }
                click_text(world, "删除此层")
            }
            34 => {
                if table.layers.iter().any(|l| l.name == UNUSED)
                    || !has_label(world, "已删除无引用的碰撞层")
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
