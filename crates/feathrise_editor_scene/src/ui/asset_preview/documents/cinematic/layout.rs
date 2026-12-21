//! 场景工作台的静态时间轴和侧栏挂点，具体控件由剧情演出插件挂载。
use bevy::{prelude::*, ui::RelativeCursorPosition};
use feathrise_editor_documents_model::session::cinematic::components::{
    Panel, PropertiesBody, PropertiesHost, Splitter, TimelineHost,
};
use feathrise_editor_ui::animation_timeline as axis;

/// 公共分隔条和滚动正文停靠在场景画布下方，视口仍占据工作区剩余高度。
pub(crate) fn dock() -> impl Scene {
    bsn! {
        Panel @axis::dock() Children [
            Splitter @axis::dock_splitter()--
            @axis::dock_body() Children [
                TimelineHost Node { width: percent(100), min_width: px(0), min_height: px(0),
                    flex_grow: 1.0, flex_direction: FlexDirection::Column }
            ]
        ]
    }
}

pub(crate) fn properties_page() -> impl Scene {
    use crate::ui::sidebars::{EditorRightSidebarTab, EditorSidebarTab, SceneEditorSidebarPage};
    bsn! {
        PropertiesHost SceneEditorSidebarPage(EditorSidebarTab::Right(EditorRightSidebarTab::Cinematic))
        ScrollPosition::default() RelativeCursorPosition::default()
        feathrise_editor_ui::EditorScrollArea crate::components::SceneEditorRightPanelScroll
        Node { display: Display::None, width: percent(100), min_width: px(0), min_height: px(0),
            flex_grow: 1.0, flex_direction: FlexDirection::Column, padding: UiRect::all(px(4)),
            row_gap: px(3), overflow: Overflow::scroll_y() }
        Children [
            PropertiesBody Node { display: Display::None, width: percent(100), min_width: px(0),
                flex_direction: FlexDirection::Column, flex_shrink: 0.0, row_gap: px(3) }
        ]
    }
}
