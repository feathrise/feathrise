//! 核对场景和 GLB 窗口实际排版的公共时间轴，并读取选中的材质键外观。

use super::{has_ancestor, inside_scroller, json, under, Value};
use bevy::prelude::*;
use feathrise_editor_ui::animation_timeline::{
    self as ui, icons::Icon, panel::{Action, Button, Host, Marker, Playbar, RowButton},
};

const TRANSPORT: [(Action, Icon); 5] = [
    (Action::First, Icon::First), (Action::PreviousFrame, Icon::PreviousFrame), (Action::Play, Icon::Play),
    (Action::NextFrame, Icon::NextFrame), (Action::Last, Icon::Last),
];

// 允许布局边缘取整造成的不足一个逻辑像素的偏差。
fn near(a: f32, b: f32) -> bool { (a - b).abs() < 1.0 }

fn rect(world: &World, entity: Entity) -> Option<Rect> {
    let node = world.get::<ComputedNode>(entity)?;
    let position = world.get::<UiGlobalTransform>(entity)?.translation;
    (world.get::<Node>(entity)?.display != Display::None
        && world.get::<InheritedVisibility>(entity)?.get() && !node.is_empty())
        .then(|| Rect::from_center_size(position * node.inverse_scale_factor(), node.size() * node.inverse_scale_factor()))
}

fn descendant<T: Component>(world: &mut World, parent: Entity) -> Option<Entity> {
    world.query_filtered::<Entity, With<T>>().iter(world)
        .find(|&id| under(world, id, parent) && rect(world, id).is_some())
}

fn child(world: &World, parent: Entity, matches: impl Fn(Entity) -> bool) -> Option<Entity> {
    world.get::<Children>(parent)?.iter().find(|&id| matches(id) && rect(world, id).is_some())
}

fn button(world: &mut World, root: Entity, action: Action) -> Option<(Entity, Rect)> {
    world.query::<(Entity, &Button)>().iter(world).find_map(|(id, button)| {
        if button.0 != action || !under(world, id, root) { return None; }
        Some((id, rect(world, id)?))
    })
}

fn guide(world: &World, lane: Entity, index: Option<usize>) -> Option<(Entity, Rect)> {
    let id = child(world, lane, |id| world.get::<ui::TimelineGuide>(id).is_some_and(|mark| mark.index == index))?;
    Some((id, rect(world, id)?))
}

fn guides(world: &World, lane: Entity, bounds: Rect) -> Result<([f32; 3], Rect), String> {
    let mut ticks = [0.0; 3];
    for (slot, (index, x)) in [(0, bounds.min.x), (4, bounds.center().x), (8, bounds.max.x)].into_iter().enumerate() {
        let (_, tick) = guide(world, lane, Some(index)).ok_or_else(|| format!("轨道缺少可见刻线 {index}"))?;
        ticks[slot] = tick.center().x;
        if !near(ticks[slot], x) {
            return Err(format!("刻线 {index} 未与实际轨道对齐：{} / {x}", ticks[slot]));
        }
    }
    let (playhead, line) = guide(world, lane, None).ok_or("轨道缺少可见播放头")?;
    if (line.width() - 2.0).abs() >= 0.75
        || world.get::<BackgroundColor>(playhead).map(|color| color.0) != Some(ui::ACCENT)
    {
        return Err(format!("实际播放头应为约 2 逻辑像素的金线，测得 {} px", line.width()));
    }
    Ok((ticks, line))
}

fn transport(world: &mut World, playbar: Entity) -> Result<Vec<String>, String> {
    TRANSPORT.into_iter().map(|(action, expected)| {
        let (button, _) = button(world, playbar, action).ok_or_else(|| format!("播放栏缺少可见按钮 {action:?}"))?;
        let icon = child(world, button, |id| {
            world.get::<Icon>(id).is_some_and(|&icon| icon == expected || expected == Icon::Play && icon == Icon::Pause)
        }).ok_or_else(|| format!("播放按钮 {action:?} 缺少已显示的线稿图标"))?;
        if child(world, icon, |id| world.get::<BackgroundColor>(id).is_some_and(|color| color.0.to_srgba().alpha > 0.0)).is_none() {
            return Err(format!("播放图标 {action:?} 缺少已排版的线段"));
        }
        Ok(format!("{:?}", world.get::<Icon>(icon).unwrap()))
    }).collect()
}

fn operation_gaps(world: &mut World, panel: Entity) -> Result<Vec<f32>, String> {
    use Action::*;
    let state = world.get::<ui::panel::PanelState>(panel).ok_or("缺少时间轴文档投影")?;
    // 只读片段没有写入按钮。保留相同分组和锚定右端的视区操作。
    let buttons: Vec<_> = [PreviousPage, NextPage, PreviousKey, NextKey, InsertKey, DeleteKeys, Copy, Paste, Fit, ZoomOut, ZoomIn]
        .into_iter().filter(|action| state.controls.iter().any(|(id, _)| id == action)).collect();
    let frame = rect(world, panel).ok_or("时间轴面板尚未排版")?;
    let bounds = buttons.iter().copied().map(|action| button(world, panel, action).map(|(_, rect)| rect)
        .ok_or_else(|| format!("面板缺少可见操作按钮 {action:?}"))).collect::<Result<Vec<_>, _>>()?;
    if bounds.iter().any(|&button| button.intersect(frame).size().distance(button.size()) >= 1.0) {
        return Err("时间轴面板边框裁切了底部操作按钮".into());
    }
    bounds.windows(2).enumerate().map(|(i, pair)| {
        let [a, b] = [pair[0], pair[1]];
        let gap = b.min.x - a.max.x;
        let spaced = match buttons[i + 1] {
            PreviousKey => near(gap, 9.0),
            Fit => gap >= 8.0,
            _ => near(gap, 4.0),
        };
        if !near(a.center().y, b.center().y) || !spaced {
            return Err(format!("动画操作按钮组排版不符，按钮 {:?} 后的实际间距为 {gap}", buttons[i]));
        }
        Ok(gap)
    }).collect()
}

pub(super) fn measure(world: &mut World) -> Result<Option<Value>, String> {
    let panel = world.query_filtered::<(Entity, &Host), With<ui::TimelineViewRoot>>().iter(world)
        .find_map(|(id, owner)| (*owner == Host::Animation && rect(world, id).is_some() && has_ancestor::<ui::Dock>(world, id)).then_some(id));
    let Some(panel) = panel else { return Ok(None); };
    let (Some(ruler), Some(scroller), Some(playbar)) = (
        descendant::<ui::Ruler>(world, panel), descendant::<ui::Channels>(world, panel), descendant::<Playbar>(world, panel),
    ) else { return Ok(None); };
    let row = world.query_filtered::<Entity, With<ui::ChannelRow>>().iter(world)
        .find(|&id| under(world, id, scroller) && rect(world, id).is_some() && inside_scroller(world, id, scroller));
    let Some(row) = row else { return Ok(None); };
    let grid = descendant::<ui::TimelineGrid>(world, panel).ok_or("时间轴缺少公共网格")?;
    if !under(world, ruler, grid) || !under(world, scroller, grid) { return Err("帧尺与通道未在同一网格内".into()); }
    let outline = world.get::<ComputedNode>(panel).ok_or("缺少面板实际边框布局")?;
    let border = outline.border();
    let border = [border.min_inset.x, border.min_inset.y, border.max_inset.x, border.max_inset.y]
        .map(|size| size * outline.inverse_scale_factor());
    let color = world.get::<BorderColor>(panel).ok_or("面板缺少实际边框色")?;
    if border.into_iter().any(|size| size <= 0.0) || [color.left, color.top, color.right, color.bottom]
        .into_iter().any(|color| color.to_srgba().alpha <= 0.0)
    {
        return Err("面板四边应有可见边框".into());
    }
    let row_height = rect(world, row).ok_or("通道行尚未排版")?.height();
    let ruler_height = rect(world, ruler).ok_or("帧尺尚未排版")?.height();
    if !near(row_height, 29.0) || !near(ruler_height, 21.0) {
        return Err(format!("通道应高 29、帧尺应高 21 逻辑像素，实际为 {row_height} / {ruler_height}"));
    }
    let lane = |row| child(world, row, |id| world.get::<ui::TimelineLane>(id).is_some());
    let (ruler_lane, row_lane) = (lane(ruler).ok_or("帧尺缺少轨道")?, lane(row).ok_or("通道缺少轨道")?);
    let (ruler_rect, row_rect) = (rect(world, ruler_lane).unwrap(), rect(world, row_lane).unwrap());
    if !near(ruler_rect.min.x, row_rect.min.x) || !near(ruler_rect.max.x, row_rect.max.x) {
        return Err(format!("帧尺与通道轨道边缘不对齐：{ruler_rect:?} / {row_rect:?}"));
    }
    let (ruler_ticks, ruler_cursor) = guides(world, ruler_lane, ruler_rect)?;
    let (row_ticks, row_cursor) = guides(world, row_lane, row_rect)?;
    if ruler_ticks.into_iter().zip(row_ticks).any(|(ruler, row)| !near(ruler, row))
        || !near(ruler_cursor.center().x, row_cursor.center().x)
    {
        return Err("帧尺与通道中的刻线或播放头未对齐".into());
    }
    let caption = child(world, row, |id| world.get::<ui::ChannelCaption>(id).is_some())
        .and_then(|id| rect(world, id)).ok_or("通道名称列尚未排版")?;
    // 记录真实裁剪区能装下的完整行数，轨道数量少时也能比较不同文档的空间分配。
    let channels_height = rect(world, scroller).ok_or("缺少通道滚动区布局")?.height();
    let capacity = feathrise_editor_core::animation_timeline::viewport_capacity(channels_height);
    let gaps = operation_gaps(world, panel)?;
    Ok(Some(json!({"row_height":row_height,"ruler_height":ruler_height,"caption_width":caption.width(),
        "channels_height":channels_height,"channel_capacity":capacity,
        "panel_border":border,"ruler_ticks_x":ruler_ticks,"track_ticks_x":row_ticks,
        "playhead_x":ruler_cursor.center().x,"playhead_width":ruler_cursor.width(),"transport_icons":transport(world, playbar)?,
        "operation_gaps":gaps})))
}

pub(super) fn material_key(world: &mut World, caption: Entity, time: f32) -> Option<Entity> {
    let slot = world.get::<RowButton>(caption)?.slot;
    world.query::<(Entity, &Host, &Marker)>().iter(world).find_map(|(id, host, marker)| {
        (*host == Host::Animation && marker.row == slot && marker.time == Some(time) && rect(world, id).is_some()).then_some(id)
    })
}

pub(super) fn measure_material_key(world: &World, marker: Entity) -> Result<Value, String> {
    let lane = world.get::<ChildOf>(marker).ok_or("材质关键帧没有轨道")?.parent();
    let key = rect(world, marker).ok_or("选中的材质关键帧不可见")?;
    let track = rect(world, lane).ok_or("材质轨道尚未排版")?;
    let diamond = child(world, marker, |id| world.get::<BackgroundColor>(id).is_some_and(|color| color.0 == ui::ACCENT))
        .and_then(|id| rect(world, id)).ok_or("选中的材质关键帧缺少金色菱形")?;
    let (_, cursor) = guide(world, lane, None).ok_or("材质关键帧轨道没有播放头")?;
    let portion = (key.center().x - track.min.x) / track.width();
    if !(0.05..0.95).contains(&portion) || !(cursor.min.x - 1.0..=cursor.max.x + 1.0).contains(&diamond.center().x)
        || !near(diamond.width(), 8.0) || !near(diamond.height(), 8.0)
    {
        return Err("非边界材质关键帧未显示与金色播放头对齐的 8 px 菱形".into());
    }
    Ok(json!({"center_x":diamond.center().x,"width":diamond.width(),"track_fraction":portion,"color":"#e2b772"}))
}
