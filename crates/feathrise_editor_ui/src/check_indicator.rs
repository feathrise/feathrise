//! 可叠加的开关共用勾选框。原按钮持有业务状态和点击，指示器不新增输入路径。

use bevy::{prelude::*, ui::FocusPolicy};

use crate::{colors, line_icon};

#[derive(Component, Clone, Copy, Default, PartialEq, Eq)]
pub struct EditorChecked(pub bool);

#[derive(Component, Clone, Copy, Default)]
pub(super) struct CheckIndicator;

/// 作为带 EditorChecked 的按钮的直接子节点。方框常驻，避免勾选时推移同排文字。
pub fn check_indicator() -> impl Scene {
    bsn! {
        CheckIndicator Pickable::IGNORE ~{FocusPolicy::Pass}
        Node {
            width: px(14), height: px(14), flex_shrink: 0.0,
            justify_content: JustifyContent::Center, align_items: AlignItems::Center,
            border: px(1), border_radius: BorderRadius::all(px(3)),
        }
        BackgroundColor(Color::NONE) BorderColor::all(colors::TEXT_MUTED)
        Children [@line_icon(&[&[(4., 12.), (10., 18.), (20., 6.)]], 13., colors::PANEL_BG_STRONG) ~{Visibility::Hidden}]
    }
}

pub(super) fn sync(
    checked: Query<&EditorChecked>,
    mut boxes: Query<(&ChildOf, &Children, &mut BackgroundColor), With<CheckIndicator>>,
    mut marks: Query<&mut Visibility>,
) {
    for (owner, children, mut fill) in &mut boxes {
        let on = checked.get(owner.parent()).is_ok_and(|value| value.0);
        fill.set_if_neq(BackgroundColor(if on { colors::TEXT_PRIMARY } else { Color::NONE }));
        if let Ok(mut mark) = marks.get_mut(children[0]) {
            mark.set_if_neq(if on { Visibility::Inherited } else { Visibility::Hidden });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_state_tracks_each_parent_without_replacing_the_button() {
        let mut app = App::new();
        app.add_systems(PostUpdate, sync);
        let mut pair = |on| {
            let button = app.world_mut().spawn(EditorChecked(on)).id();
            let frame = app.world_mut().spawn((CheckIndicator, BackgroundColor::default(), ChildOf(button))).id();
            let mark = app.world_mut().spawn((Visibility::Hidden, ChildOf(frame))).id();
            (button, mark)
        };
        let (first, a) = pair(true);
        let (_, b) = pair(false);
        app.update();
        assert_eq!(app.world().get::<Visibility>(a), Some(&Visibility::Inherited));
        assert_eq!(app.world().get::<Visibility>(b), Some(&Visibility::Hidden));
        app.world_mut().entity_mut(first).insert(EditorChecked(false));
        app.update();
        assert_eq!(app.world().get::<Visibility>(a), Some(&Visibility::Hidden));
    }
}
