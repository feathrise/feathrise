//! 只读取本轮可见历史、原按钮提示和多选属性。每次等真实客户区与作者语言完成换代才截图。

use super::{Action, Hint, air_wall, move_cursor, pointer_click, property, request_screenshot, ui_visible};
use crate::{
    standalone::validation_fixture::native_window,
    ui::{history_view::HistoryLine, placement_transform::PlacementPropertiesSection as Section,
        scene_inspector::BatchSummary, tooltips::TooltipText},
    workbench::{MenuHistoryButtons, WorkbenchFloatingPanel, WorkbenchFloatingPanels},
};
use bevy::{ecs::system::RunSystemOnce, math::DVec2, prelude::*};
use feathrise_editor_core::{EditorLocalePreference as Preference, EditorSettings};
use feathrise_editor_ui::localization::EditorLocale;
use serde_json::{Value, json};

pub(super) struct Layouts {
    size: UVec2,
    maximized: bool,
    narrow: UVec2,
    preference: Preference,
    locale: EditorLocale,
    index: usize,
    capturing: bool,
    settled: bool,
}

fn joint(text: &str, locale: EditorLocale) -> bool {
    let operation = match locale {
        EditorLocale::Chinese => "移动 · 民居 + 整平地基",
        EditorLocale::English => "Move · 民居 + level foundation",
    };
    text.contains(operation)
}

pub(super) fn menu_undo(world: &World) -> Option<Entity> {
    world.get_resource::<MenuHistoryButtons>()?.0[0]
}

/// 让真实悬停退出浮窗或树行，等下一帧公共鼠标门和提示自己解除。
pub(super) fn leave_panel(world: &mut World, window: Entity) -> Result<(), String> {
    let center = world.get::<Window>(window).ok_or("未找到历史验收窗口")?.physical_size().as_dvec2() * 0.5;
    move_cursor(world, window, center);
    Ok(())
}

pub(super) fn tip(world: &mut World, button: Entity, hint: Hint) -> Option<(String, Value)> {
    let locale = *world.resource::<EditorLocale>();
    let menu = world.get_resource::<MenuHistoryButtons>()?.0;
    let menu_bounds = if hint == Hint::MenuUndo {
        if menu[0] != Some(button) { return None; }
        let slot = world.get::<ChildOf>(button)?.parent();
        let panel = world.get::<ChildOf>(slot)?.parent();
        Some(Rect::from_center_size(world.get::<UiGlobalTransform>(panel)?.translation,
            world.get::<ComputedNode>(panel)?.size()))
    } else {
        if menu.contains(&Some(button)) { return None; }
        None
    };
    let action = locale.text(if hint == Hint::Redo { "label.redo" } else { "label.undo" });
    let (mut title, mut description) = (None, None);
    for (entity, label, text) in world.query::<(Entity, &TooltipText, &Text)>().iter(world) {
        if !readable(world, entity) { continue; }
        // 字形未被自身裁剪，也可能被上层菜单压住。标题与两行说明都须落在菜单外。
        if let Some(panel) = menu_bounds {
            let glyphs = crate::ui::list_layout::glyph_bounds_from(world, entity, 0)?;
            if !panel.intersect(glyphs).is_empty() { return None; }
        }
        match label {
            TooltipText::Title if text.split(" · ").next() == Some(action) => title = Some(text.0.clone()),
            TooltipText::Description if joint(text.as_str(), locale) => description = Some(text.0.clone()),
            _ => {}
        }
    }
    Some((description?, json!({"title":title?, "button":button.to_bits(),
        "menu_undo":menu[0].map(Entity::to_bits), "locale":if locale == EditorLocale::Chinese { "zh" } else { "en" }})))
}

pub(super) fn history_text(world: &mut World) -> String {
    world.query_filtered::<(Entity, &Text), With<HistoryLine>>().iter(world)
        .filter_map(|(entity, text)| readable(world, entity).then_some(text.as_str()))
        .collect::<Vec<_>>().join("\n")
}

/// 文字本身忽略拾取。以当前字形为落点，核对实际鼠标边沿与接收输入的最上层浮窗。
pub(super) fn inspect_entry(world: &mut World, window: Entity, pending: &mut Option<(DVec2, u8)>,
    proof: &mut Value) -> Result<bool, String> {
    let locale = *world.resource::<EditorLocale>();
    let row = world.query_filtered::<(Entity, &Text), With<HistoryLine>>().iter(world)
        .find_map(|(entity, text)| (joint(text.as_str(), locale) && readable(world, entity)).then_some(entity));
    let Some(row) = row else {
        if pending.is_some() { return Err("只读历史行在点击中消失".into()); }
        return Ok(false);
    };
    let glyphs = crate::ui::list_layout::glyph_bounds_from(world, row, 0).ok_or("历史行没有可见字形")?;
    let (point, frame) = pending.unwrap_or((glyphs.center().round().as_dvec2(), 0));
    if frame > 0 {
        let panel = std::iter::successors(Some(row), |e| world.get::<ChildOf>(*e).map(ChildOf::parent))
            .find(|e| world.get::<WorkbenchFloatingPanel>(*e).is_some()).ok_or("历史行未挂在浮窗下")?;
        let receiver = world.run_system_once(|panels: WorkbenchFloatingPanels| panels.hovered()).map_err(|e| e.to_string())?;
        let cursor = world.get::<Window>(window).and_then(Window::physical_cursor_position);
        let hit = receiver == Some(panel) && super::super::tree_pointer_at(world, window, None, point)
            && cursor.is_some_and(|p| glyphs.contains(p)
                && world.get::<ComputedNode>(row).unwrap().contains_point(*world.get::<UiGlobalTransform>(row).unwrap(), p));
        if !hit {
            if frame == 1 { move_cursor(world, window, point); return Ok(false); }
            return Err(format!("历史行点击未命中，行 {row:?}，面板 {panel:?}，接收者 {receiver:?}，指针 {cursor:?}"));
        }
        if frame >= 2 {
            let mouse = world.resource::<ButtonInput<MouseButton>>();
            let edge = match frame {
                2 if mouse.just_pressed(MouseButton::Left) => "press",
                3 if mouse.just_released(MouseButton::Left) => "release",
                _ => return Err("未观察到只读历史行的真实鼠标边沿".into()),
            };
            proof[edge] = json!({"row":row.to_bits(),"panel":panel.to_bits(),"receiver":receiver.map(Entity::to_bits),
                "left_down":mouse.pressed(MouseButton::Left),
                "cursor":cursor.unwrap().to_array(),"glyphs":[glyphs.min.to_array(), glyphs.max.to_array()]});
        }
    }
    Ok(pointer_click(world, pending, window, point, MouseButton::Left))
}

// 复用文件统计的真实字形边界，末行即使中心可见也不能只显示一半。
fn readable(world: &World, entity: Entity) -> bool {
    if !ui_visible(world, entity) { return false; }
    let Some(bounds) = crate::ui::list_layout::glyph_bounds_from(world, entity, 0) else { return false; };
    world.get::<bevy::ui::CalculatedClip>(entity).is_none_or(|clip|
        clip.contains_point(bounds.min) && clip.contains_point(bounds.max))
}

fn chests(world: &mut World, locale: EditorLocale) -> Option<String> {
    property(world, Action::DisplayLodOriginal)?;
    if world.query_filtered::<Entity, With<TooltipText>>().iter(world).any(|e| ui_visible(world, e)) {
        return None;
    }
    let (counts, mixed) = match locale {
        EditorLocale::Chinese => (["可写 2", "锁定 1", "不可写 0"], "多个值"),
        EditorLocale::English => (["Editable 2", "Locked 1", "Read-only 0"], "Mixed"),
    };
    let summary = world.query_filtered::<(Entity, &Text), With<BatchSummary>>().iter(world)
        .find_map(|(entity, text)| (readable(world, entity) && counts.iter().all(|part| text.contains(*part)))
            .then(|| text.0.clone()))?;
    let help = locale.text("batch.help");
    if !world.query::<(Entity, &Text)>().iter(world).any(|(entity, text)| text.as_str() == help && readable(world, entity)) {
        return None;
    }
    // 模式不同会隐藏对应的数值行。要分别核对显示和碰撞末行，不能拿其他字段的占位文字替代。
    let mut labels = world.query::<(Entity, &Section, &Text)>();
    [Section::DisplayLod, Section::CollisionLod].into_iter().all(|section| labels.iter(world)
        .any(|(entity, role, text)| *role == section && text.as_str() == mixed && readable(world, entity)))
        .then(|| format!("{summary}\n{help}\n{mixed}\n{mixed}"))
}

impl Layouts {
    pub(super) fn new(world: &World, window: Entity) -> Result<Self, String> {
        let (size, maximized) = native_window(window)?;
        let view = world.get::<Window>(window).ok_or("未找到历史验收主窗口")?;
        let narrow = (Vec2::new(980., 900.) * view.scale_factor()).round().as_uvec2()
            .min(UVec2::new(size.x * 4 / 5, size.y));
        Ok(Self { size, maximized, narrow, preference: world.resource::<EditorSettings>().ui_locale,
            locale: *world.resource::<EditorLocale>(), index: 0, capturing: false, settled: false })
    }

    pub(super) fn resize(&mut self, world: &mut World, window: Entity, narrow: bool) -> Result<Option<f32>, String> {
        let size = if narrow { self.narrow } else { self.size };
        let maximized = !narrow && self.maximized;
        let (actual, maximized_now) = native_window(window)?;
        let settled = std::mem::take(&mut self.settled);
        if maximized_now != maximized {
            world.get_mut::<Window>(window).unwrap().set_maximized(maximized);
            return Ok(None);
        }
        if actual != size && !maximized {
            world.get_mut::<Window>(window).unwrap().resolution.set_physical_resolution(size.x, size.y);
            return Ok(None);
        }
        let view = world.get::<Window>(window).unwrap();
        if actual != size || view.physical_size() != size { return Ok(None); }
        if !settled { self.settled = true; return Ok(None); }
        // 同 window_chrome 的真实逻辑宽度，不能用物理像素较少替代进入“更多”档。
        let width = view.width() / world.resource::<UiScale>().0.max(0.25);
        if narrow != (width < 1060.) {
            return Err(format!("历史验收窗口没有切到指定收纳档，逻辑宽度 {width}，窄窗 {narrow}"));
        }
        Ok(Some(width))
    }

    fn language(&mut self, world: &mut World, preference: Preference) -> Option<EditorLocale> {
        if world.resource::<EditorSettings>().ui_locale != preference {
            world.resource_mut::<EditorSettings>().ui_locale = preference;
            self.settled = false;
            return None;
        }
        let locale = EditorLocale::resolve(preference, self.locale);
        (*world.resource::<EditorLocale>() == locale).then_some(locale)
    }

    pub(super) fn tip_language(&mut self, world: &mut World, alternate: bool) -> bool {
        let preference = if !alternate { self.preference } else {
            match self.locale {
                EditorLocale::Chinese => Preference::English,
                EditorLocale::English => Preference::Chinese,
            }
        };
        self.language(world, preference).is_some()
    }

    pub(super) fn advance(&mut self, world: &mut World, window: Entity, history: bool, proof: &mut Value) -> Result<bool, String> {
        if self.capturing {
            if !air_wall::captured(world)? { return Ok(false); }
            self.index += 1;
            self.capturing = false;
        }
        if !history {
            // 离开树行再等语言和布局，避免完整名称气泡盖住下一行的锁。
            leave_panel(world, window)?;
        }
        let matrix = [(Preference::Chinese, false), (Preference::English, false),
            (Preference::English, true), (Preference::Chinese, true)];
        let (preference, narrow) = matrix.get(self.index).copied().unwrap_or((self.preference, false));
        let Some(locale) = self.language(world, preference) else { return Ok(false); };
        let Some(width) = self.resize(world, window, narrow)? else { return Ok(false); };
        if self.index == matrix.len() {
            self.index = 0;
            return Ok(true);
        }
        let text = if history {
            let text = history_text(world);
            if !text.contains("1/1") || !joint(&text, locale) { return Ok(false); }
            text
        } else {
            let Some(text) = chests(world, locale) else { return Ok(false); };
            text
        };
        let name = format!("{}-{}-{}.png", if history { "history" } else { "chests" },
            if locale == EditorLocale::Chinese { "zh" } else { "en" }, if narrow { "narrow" } else { "wide" });
        let size = world.get::<Window>(window).unwrap().physical_size();
        proof[&name] = json!({"width":size.x,"height":size.y,"logical_width":width,"text":text});
        request_screenshot(world, &name)?;
        self.capturing = true;
        Ok(false)
    }
}
