//! 场景工具与视角的状态栏文本；工作台自身不读取完整场景会话。

use crate::resources::SceneEditorState;
use crate::types::{EditorTool, EditorView};
pub(super) use feathrise_editor_workbench::status_bar::helpers::{summary, runtime_detail};
#[cfg(test)]
pub(super) use feathrise_editor_workbench::status_bar::helpers::copy_detail;

fn tool_label(tool: EditorTool) -> &'static str {
    match tool {
        EditorTool::Inspect => "选择",
        EditorTool::Domain(_) => "扩展工具",
        EditorTool::Raise => "抬高",
        EditorTool::Lower => "降低",
        EditorTool::Smooth => "平滑",
        EditorTool::Flatten => "整平",
        EditorTool::VolumeDig => "三维挖掘",
        EditorTool::VolumeFill => "三维填充",
        EditorTool::VolumeSmooth => "三维平滑",
        EditorTool::VolumeFlatten => "三维整平",
        EditorTool::Water => "静水绘制",
        EditorTool::RiverSpline => "河流",
        EditorTool::Waterfall => "瀑布",
        EditorTool::PlaceAsset => "资产摆放",
        EditorTool::Building => "建筑",
        EditorTool::WallLine => "沿线围墙",
        EditorTool::Portal => "传送点",
        EditorTool::Surface => "地表绘制",
        EditorTool::Puddles => "积水绘制",
        EditorTool::Vegetation => "植被绘制",
        EditorTool::Boundary => "空气墙",
        EditorTool::MotionTrigger => "动画触发",
        EditorTool::LocationRegion => "绘制地点区域",
    }
}

pub(super) fn tool_context(editor: &SceneEditorState, locale: feathrise_editor_ui::localization::EditorLocale) -> String {
    let view = match editor.view {
        EditorView::Perspective => "自由",
        EditorView::Top => "顶视",
        EditorView::Front => "前视",
        EditorView::Side => "侧视",
    };
    let tool = locale.editor_label(if editor.placement_transform_enabled {
            "变换"
        } else {
            tool_label(editor.tool)
        });
    let view = locale.editor_label(view);
    let projection = locale.editor_label(if editor.orthographic {
            "正交"
        } else {
            "透视"
        });
    let mut text = format!("{tool} · {view} · {projection}");
    if matches!(
        editor.tool,
        EditorTool::Raise
            | EditorTool::Lower
            | EditorTool::Smooth
            | EditorTool::Flatten
            | EditorTool::VolumeDig
            | EditorTool::VolumeFill
            | EditorTool::VolumeSmooth
            | EditorTool::VolumeFlatten
            | EditorTool::Water
            | EditorTool::Surface
            | EditorTool::Puddles
            | EditorTool::Vegetation
    ) || (matches!(editor.tool, EditorTool::Domain(_)) && editor.domain_brush_active)
    {
        text.push_str(&locale.format("status.tool.radius", &[("value", format!("{:.1}", editor.brush_radius))]));
        if matches!(editor.tool, EditorTool::Domain(_)) {
            text.push_str(&locale.format("status.tool.spacing", &[("value", format!("{:.1}", editor.brush_spacing))]));
        } else {
            text.push_str(&locale.format("status.tool.strength", &[("value", format!("{:.2}", editor.brush_strength))]));
        }
        if matches!(editor.tool, EditorTool::Raise | EditorTool::Lower | EditorTool::Smooth | EditorTool::Flatten) {
            text.push_str(&format!(" · {:.1}m/s", editor.terrain_sculpt_speed));
        }
    }
    text
}
