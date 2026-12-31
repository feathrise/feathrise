//! 实际GPU截图的单飞回读与后台编码；验收仅保存真实像素，不生成替代成功图片。

use super::Plan;
use bevy::{prelude::*, render::view::screenshot::{Screenshot, ScreenshotCaptured}, tasks::IoTaskPool};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// 读取实际固定底栏的成功文字及结果目录，不能以后台状态代替作者看见的完成提示。
pub(super) fn completion_feedback(world: &mut World, receipt: &super::super::types::ExportReceipt) -> Result<(Value, [Rect; 2]), String> {
    use super::super::components::{ExportOutcome, ExportOutcomeDirectory};
    fn label<M: Component>(world: &mut World) -> Result<(String, Rect), String> {
        let (entity, text, node, transform) = world.query_filtered::<(Entity, &Text, &ComputedNode, &UiGlobalTransform), With<M>>()
            .single(world).map_err(|_| "导出固定完成提示缺失或并非唯一")?;
        let bounds = Rect::from_center_size(transform.translation, node.size());
        if !super::driver::visible_node(world, entity) || bounds.size().min_element() <= 2. {
            return Err("导出固定完成提示没有实际可见布局".into());
        }
        Ok((text.0.clone(), bounds))
    }
    let (status, bounds) = label::<ExportOutcome>(world)?;
    let (directory, directory_bounds) = label::<ExportOutcomeDirectory>(world)?;
    if status != "导出成功" || receipt.directory.file_name().and_then(|name| name.to_str()) != Some(directory.as_str()) {
        return Err("导出成功提示或实际版本文件夹名称没有匹配本次完成回执".into());
    }
    let window = world.query_filtered::<&Window, With<bevy::window::PrimaryWindow>>().single(world)
        .map_err(|_| "成功提示核对缺少唯一作者窗口")?;
    let viewport = Rect::from_corners(Vec2::ZERO, Vec2::new(window.physical_width() as f32, window.physical_height() as f32));
    for rect in [bounds, directory_bounds] {
        if !rect.min.cmpge(viewport.min - Vec2::splat(1.1)).all() || !rect.max.cmple(viewport.max + Vec2::splat(1.1)).all() {
            return Err("导出固定成功提示超出作者窗口".into());
        }
    }
    Ok((json!({"text":status,"directory":directory,"status_bounds":bounds,"directory_bounds":directory_bounds}), [bounds, directory_bounds]))
}

/// 只投递原窗口指针与滚轮事件，设置区的位移继续由产品滚动系统产生。
pub(super) fn wheel_settings(world: &mut World, lines: f32) -> Result<(), String> {
    use bevy::{input::mouse::{MouseScrollUnit, MouseWheel}, window::{CursorMoved, PrimaryWindow, WindowEvent}};
    let (node, transform) = world.query_filtered::<(&ComputedNode, &UiGlobalTransform), With<super::super::components::ExportBody>>()
        .single(world).map_err(|_| "滚轮验收缺少唯一导出设置区")?;
    let position = transform.translation;
    if node.size().min_element() <= 2. { return Err("导出设置区没有实际可见高度".into()); }
    let (window, scale) = {
        let (entity, mut window) = world.query_filtered::<(Entity, &mut Window), With<PrimaryWindow>>().single_mut(world)
            .map_err(|_| "滚轮验收缺少唯一作者窗口")?;
        window.set_physical_cursor_position(Some(position.as_dvec2()));
        (entity, window.scale_factor())
    };
    let cursor = CursorMoved { window, position:position / scale, delta:None };
    world.write_message(cursor.clone());
    world.write_message(WindowEvent::CursorMoved(cursor));
    let wheel = MouseWheel { window, unit:MouseScrollUnit::Line, x:0., y:lines, phase:bevy::input::touch::TouchPhase::Moved };
    world.write_message(wheel.clone());
    world.write_message(WindowEvent::MouseWheel(wheel));
    Ok(())
}

/// 首行须与输出位置同屏。仅排版出字形不足以证明说明完整落在设置区的裁切范围内。
pub(super) fn source_visible(world: &mut World, expected: &str) -> bool {
    use bevy::{text::TextLayoutInfo, ui::CalculatedClip};
    let Ok((scroll, rows)) = world.query_filtered::<(&ScrollPosition, &Children), With<super::super::components::ExportBody>>()
        .single(world) else { return false };
    if scroll.y != 0. { return false; }
    let Some(&source) = rows.first().and_then(|row| world.get::<Children>(*row)).and_then(|labels| labels.last())
        else { return false };
    let Ok((text, layout, node, transform, clip)) = world.query::<(&Text, &TextLayoutInfo, &ComputedNode, &UiGlobalTransform, &CalculatedClip)>()
        .get(world, source) else { return false };
    let bounds = Rect::from_center_size(transform.translation, node.size());
    text.as_str() == expected && !layout.glyphs.is_empty() && !node.is_empty() && super::driver::visible_node(world, source)
        && clip.contains_point(bounds.min) && clip.contains_point(bounds.max)
}

pub(super) fn settings_position(world: &mut World) -> Result<(f32, f32, Rect), String> {
    let (node, scroll, transform, children) = world.query_filtered::<(&ComputedNode, &ScrollPosition, &UiGlobalTransform, &Children), With<super::super::components::ExportBody>>()
        .single(world).map_err(|_| "滚动核对缺少唯一设置正文")?;
    let maximum = ((node.content_size().y - (node.size().y - node.scrollbar_size.y)) * node.inverse_scale_factor()).max(0.);
    let viewport = Rect::from_center_size(transform.translation, node.size());
    let last = children.last().ok_or("设置正文没有最后一项")?;
    let (last_node, last_transform) = world.get::<ComputedNode>(*last).zip(world.get::<UiGlobalTransform>(*last))
        .ok_or("设置末项缺少真实排版")?;
    let last = Rect::from_center_size(last_transform.translation, last_node.size());
    if scroll.y > maximum + 1.1 || scroll.y < -1.1
        || (maximum > 1.1 && (scroll.y - maximum).abs() <= 1.1 && (last.max.y - viewport.max.y).abs() > 2.) {
        return Err(format!("设置区滚动越界或滚到底后留下额外空白：position={}，maximum={maximum}，content={:?}，viewport={viewport:?}，last={last:?}，inverse_scale={}",
            scroll.y, node.content_size(), node.inverse_scale_factor()));
    }
    Ok((scroll.y, maximum, last))
}

pub(super) fn screenshot(world: &mut World, plan: &mut Plan, name: &str) -> Result<Option<Value>, String> {
    if let Some(receiver) = &plan.screenshot {
        match receiver.try_recv() {
            Ok(result) => { plan.screenshot = None; return result.map(Some); }
            Err(async_channel::TryRecvError::Closed) => return Err("导出GPU截图任务未返回回执".into()),
            Err(async_channel::TryRecvError::Empty) => return Ok(None),
        }
    }
    let path = plan.report.parent().ok_or("导出报告缺少目录")?.join(name);
    let (sender, receiver) = async_channel::bounded(1);
    plan.screenshot = Some(receiver);
    world.spawn(Screenshot::primary_window()).observe(move |captured: On<ScreenshotCaptured>| {
        let image = captured.image.clone();
        let path = path.clone();
        let sender = sender.clone();
        IoTaskPool::get().spawn(async move {
            let result = (|| -> Result<Value, String> {
                let pixels = image.data.as_ref().ok_or("导出截图缺少CPU回读像素")?;
                if image.width() < 320 || image.height() < 240 || pixels.len() < 320 * 240 * 3 {
                    return Err("导出面板GPU截图尺寸无效".into());
                }
                let proof = json!({"source":"Bevy ScreenshotCaptured","width":image.width(),"height":image.height(),
                    "bytes":pixels.len(),"sha256":Sha256::digest(pixels).iter().map(|byte|format!("{byte:02x}")).collect::<String>(),"path":path});
                image.try_into_dynamic().map_err(|error| error.to_string())?.to_rgb8()
                    .save(&path).map_err(|error| error.to_string())?;
                Ok(proof)
            })();
            let _ = sender.try_send(result);
        }).detach();
    });
    Ok(None)
}
