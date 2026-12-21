//! 地点表单拥有取点事务。视口只提供当前帧交点和预览，两个角必须属于同一行和同一份修订。
use super::{DocumentState, Identity, Selection, Studio, Tab, active, values};
use bevy::prelude::*;
use feathrise_editor_core::{PresetWorkspaceState, PresetWorkspaceTab, SceneEditorSystemSet};
use feathrise_editor_documents_model::session::{
    DocumentContext, DocumentNotice,
    rules::{LocationViewport, RulesStage},
};

#[derive(Message)]
pub(super) struct DrawLocation;

struct Drawing {
    document: Identity,
    selection: Selection,
    anchor: Option<Vec3>,
    top: f32,
}
#[derive(Resource, Default)]
struct LocationDrawing(Option<Drawing>);

pub(super) fn install(app: &mut App) {
    app.add_message::<DrawLocation>()
        .init_resource::<LocationDrawing>()
        .init_resource::<LocationViewport>()
        .add_systems(
            Update,
            start
                .run_if(on_message::<DrawLocation>)
                .after(super::controls::input)
                .in_set(SceneEditorSystemSet::Input),
        )
        .add_systems(
            Update,
            pick.run_if(|s: Res<LocationDrawing>| s.0.is_some())
                .in_set(RulesStage::Pick),
        );
}

fn height(text: &str) -> Option<f32> {
    let value = values::xyz(text).ok()?[1].parse::<f32>().ok()?;
    value.is_finite().then_some(value)
}

fn start(
    docs: Res<DocumentState>,
    mut s: ResMut<Studio>,
    mut drawing: ResMut<LocationDrawing>,
    world_tab: Res<PresetWorkspaceState>,
    editor: Res<DocumentContext>,
    mut view: ResMut<LocationViewport>,
) {
    if s.sel.tab != Tab::Locations || !s.editing_item {
        return;
    }
    let Some(document) = active(&docs).filter(|k| s.key.as_ref() == Some(k)) else {
        return;
    };
    if !docs.rules_in_sidebar() || world_tab.active_tab != PresetWorkspaceTab::Scene {
        s.notice = "请先在中央打开目标场景，再在交互侧栏绘制。".into();
        return;
    }
    let Some(scene) = editor
        .selected_scene_id
        .as_ref()
        .filter(|_| !editor.scene_changing)
    else {
        s.notice = "请先打开要绘制地点的场景".into();
        return;
    };
    if !s.form.scene.trim().is_empty() && s.form.scene.trim() != scene.0 {
        s.notice = format!("请切换到地点所属的场景「{}」，或修改场景 ID", s.form.scene);
        return;
    }
    let Some((bottom, top)) = height(&s.form.min)
        .zip(height(&s.form.max))
        .filter(|(lo, hi)| lo < hi)
    else {
        s.notice = "请在最小、最大坐标中填写有效的 Y 值，顶部须高于底面".into();
        return;
    };
    view.active = Some(scene.clone());
    view.bottom = bottom;
    view.starting = true;
    drawing.0 = Some(Drawing {
        document,
        selection: s.sel,
        anchor: None,
        top,
    });
}

fn corners(first: Vec3, second: Vec3, bottom: f32, top: f32) -> Option<(Vec3, Vec3)> {
    let min = Vec3::new(first.x.min(second.x), bottom, first.z.min(second.z));
    let max = Vec3::new(first.x.max(second.x), top, first.z.max(second.z));
    (min.is_finite() && max.is_finite() && max.cmpgt(min).all()).then_some((min, max))
}

fn pick(
    mut drawing: ResMut<LocationDrawing>,
    docs: Res<DocumentState>,
    mut s: ResMut<Studio>,
    mut view: ResMut<LocationViewport>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut mouse: ResMut<ButtonInput<MouseButton>>,
    mut status: MessageWriter<DocumentNotice>,
) {
    let Some(d) = drawing.0.as_mut() else { return };
    if let Some(scene) = view.active.as_ref()
        && s.sel == d.selection
        && s.editing_item
        && s.key.as_ref() == Some(&d.document)
        && active(&docs).as_ref() == Some(&d.document)
    {
        if keys.just_pressed(KeyCode::Escape) {
            keys.clear_just_pressed(KeyCode::Escape);
            s.notice = "已取消绘制，保留原地点范围".into();
        } else {
            let Some(point) = view.point else { return };
            let bounds = d.anchor.and_then(|a| corners(a, point, view.bottom, d.top));
            if !mouse.just_pressed(MouseButton::Left) {
                view.bounds = bounds;
                return;
            }
            // 第二角完成时不能把同一次点击当成选物体。
            mouse.clear_just_pressed(MouseButton::Left);
            if d.anchor.is_none() {
                d.anchor = Some(point);
                status.write(DocumentNotice("地点区域 · 点击另一对角，Esc 取消".into()));
                return;
            }
            let Some((min, max)) = bounds else {
                status.write(DocumentNotice(
                    "请点击另一对角，使范围具有宽度和深度".into(),
                ));
                return;
            };
            let xyz = |v: Vec3| format!("{}, {}, {}", v.x, v.y, v.z);
            s.form.scene.clone_from(&scene.0);
            s.form.min = xyz(min);
            s.form.max = xyz(max);
            s.notice = "地点范围已回填，点击「保存地点」写入工程".into();
            s.refresh();
        }
        status.write(DocumentNotice(s.notice.clone()));
    }
    view.active = None;
    drawing.0 = None;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn corner_order_preserves_the_authored_height_and_rejects_flat_regions() {
        let a = Vec3::new(3., 0., -2.);
        let b = Vec3::new(-1., 0., 4.);
        assert_eq!(
            corners(a, b, -2., 7.),
            Some((Vec3::new(-1., -2., -2.), Vec3::new(3., 7., 4.)))
        );
        assert_eq!(corners(b, a, -2., 7.), corners(a, b, -2., 7.));
        assert!(corners(a, a, -2., 7.).is_none());
        assert!(corners(a, b, 2., 2.).is_none());
    }
}
