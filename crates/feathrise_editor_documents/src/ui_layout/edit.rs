//! 控件树编辑和 Rust 宏往返校验。在中央文档的唯一布局任务中调用。
use super::fields;
use bevy::prelude::*;
use feathrise_editor_documents_model::ui_layout::{Edit, Edited};
use feathrise_ui_bsn::{UiLayout, UiWidget, WidgetKind};
use std::sync::Arc;

pub(super) fn prepare(original: &UiLayout, before: &str, mut selected: String,
    edit: Edit) -> Result<Option<Edited>, String> {
    let mut layout = original.clone();
    apply(&mut layout.root, &mut selected, edit)?;
    // 无实际变化时不重排源码，也不生成撤销记录。
    if layout == *original { return Ok(None); }
    // Rust 文档只替换受支持的 bsn! 正文，函数、导入和手写业务代码保留原字节。
    let source: Arc<str> = Arc::from(layout.replace_document(before)?);
    if UiLayout::parse_document(&source)? != layout {
        return Err("布局包含无法写入界面源码的属性".into());
    }
    Ok(Some((Arc::new(layout), source, selected)))
}

fn apply(root: &mut UiWidget, selected: &mut String, edit: Edit) -> Result<(), String> {
    match edit {
        Edit::Insert(kind) => {
            let id = (1..)
                .map(|n| format!("widget_{n}"))
                .find(|id| root.find(id).is_none())
                .expect("控件 ID 空间可用");
            let mut widget = UiWidget::new(id.clone(), kind);
            if kind == WidgetKind::Container {
                widget.padding = 8.0;
                widget.gap = 6.0;
                widget.background = Some([42, 50, 58, 255]);
            }
            // 控件库只在选中容器时向内添加；按钮的装饰子控件仍可显式指定父节点。
            let slot = if root
                .find(selected)
                .is_some_and(|item| item.kind == WidgetKind::Container)
            {
                root.find_mut(selected)
            } else {
                root.parent_mut(selected)
            };
            slot.ok_or("请先选中容器或控件")?.children.push(widget);
            *selected = id;
        }
        Edit::Remove => {
            let parent = root.parent_mut(selected).ok_or("请选择可删除的控件")?;
            parent.children.retain(|child| child.id != *selected);
            selected.clone_from(&parent.id);
        }
        Edit::Shift(delta) => {
            let parent = root.parent_mut(selected).ok_or("请选择可移位的控件")?;
            let index = parent
                .children
                .iter()
                .position(|child| child.id == *selected)
                .ok_or("控件已删除")?;
            let target = index
                .saturating_add_signed(delta as isize)
                .min(parent.children.len() - 1);
            parent.children.swap(index, target);
        }
        Edit::Direction => {
            let widget = root.find_mut(selected).ok_or("请选择容器")?;
            widget.direction = if widget.direction == FlexDirection::Row {
                FlexDirection::Column
            } else {
                FlexDirection::Row
            };
        }
        Edit::Properties(values) => fields::apply(root, selected, &values)?,
        Edit::Position(id, position) => {
            let widget = root.find_mut(&id).ok_or("拖动的控件已移除")?;
            widget.position = Some(position);
            // 拖动转为明确左上坐标，不能叠加旧的右下锚点或居中负边距。
            widget.style.left = Val::Auto;
            widget.style.top = Val::Auto;
            widget.style.right = Val::Auto;
            widget.style.bottom = Val::Auto;
            widget.style.position_type = PositionType::Relative;
            widget.style.margin = UiRect::ZERO;
            *selected = id;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_change_keeps_the_original_source_and_creates_no_history_entry() {
        let layout = UiLayout::parse("#root Node {} Children [ #label Node {} Text(\"中文\") ]").unwrap();
        let source = layout.to_rust();
        assert!(prepare(&layout, &source, "label".into(), Edit::Shift(-1)).unwrap().is_none());
    }

    #[test]
    fn palette_adds_inside_a_container_and_alongside_a_button() {
        let mut layout = UiLayout::parse(r#"#root Node {} Children [
            #panel Node {} Children [ #button Node {} Button ]
        ]"#).unwrap();
        for (selection, kind) in [("panel", WidgetKind::Binding), ("button", WidgetKind::Text)] {
            let mut selected = selection.to_owned();
            apply(&mut layout.root, &mut selected, Edit::Insert(kind)).unwrap();
            assert_eq!(layout.root.parent_mut(&selected).unwrap().id, "panel");
        }
    }

    #[test]
    fn dragging_right_bottom_anchored_widget_commits_one_unambiguous_left_top_position() {
        let mut layout = UiLayout::parse(r#"#root Node { width: percent(100), height: percent(100) }
            Children [ #bar Node { position_type: PositionType::Absolute, right: px(18), bottom: px(14),
                width: px(414), margin: UiRect::left(px(-207)) } UiBind("hud.bar") ]"#).unwrap();
        let mut selected = "root".to_string();
        apply(&mut layout.root, &mut selected, Edit::Position("bar".into(), Vec2::new(40.0, 70.0))).unwrap();
        let bar = layout.root.find("bar").unwrap();
        assert_eq!(bar.position, Some(Vec2::new(40.0, 70.0)));
        assert_eq!((bar.style.right, bar.style.bottom), (Val::Auto, Val::Auto));
        assert_eq!(bar.style.margin, UiRect::ZERO);
        assert_eq!(bar.binding, "hud.bar");
        assert_eq!(UiLayout::parse(&layout.to_bsn()).unwrap(), layout);
    }
}
