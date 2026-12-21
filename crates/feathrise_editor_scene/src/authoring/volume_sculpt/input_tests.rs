//! 整平和锁高在整笔中保持首次真实落点。
use super::*;
#[test]
fn flatten_anchor_survives_pending_segments_and_new_strokes_resample_height() {
    let mut stroke = Stroke {
        spatial: None,
        shape: feathrise_terrain::volume::VolumeBrushShape::Box,
        half_height: 1.,
        lock_height: false,
        flatten_height: None,
        field: None,
        tool: EditorTool::VolumeFlatten,
        revision: 0,
        before: None,
        index: 0,
        released: false,
        last: None,
        tail: None,
        first_click_done: false,
        seed: None,
        new_region: false,
        history_slot: None,
        started: 0.,
    };
    let mut first = Vec3::new(1., 17.37, 2.);
    lock_flatten_height(&mut stroke, &mut first);
    for y in [4., -12., 28.] {
        let mut later = Vec3::new(8., y, 9.);
        lock_flatten_height(&mut stroke, &mut later);
        assert_eq!(later, Vec3::new(8., 17.37, 9.));
        assert_eq!(stroke.flatten_height, Some(17.37));
    }
    stroke.flatten_height = None; // 新按压建立新Stroke，不能沿用上一笔高度。
    let mut next = Vec3::new(8., 4.5, 9.);
    lock_flatten_height(&mut stroke, &mut next);
    assert_eq!(stroke.flatten_height, Some(4.5));
    stroke.tool = EditorTool::VolumeDig;
    let mut dig = Vec3::new(8., -3., 9.);
    lock_flatten_height(&mut stroke, &mut dig);
    assert_eq!(dig.y, -3., "挖掘必须仍能向内深入");
    stroke.lock_height = true;
    stroke.flatten_height = None;
    lock_flatten_height(&mut stroke, &mut dig);
    let mut later = Vec3::new(12., -8., 15.);
    lock_flatten_height(&mut stroke, &mut later);
    assert_eq!(
        later,
        Vec3::new(12., -3., 15.),
        "固定高度开挖不跟随新洞底下沉"
    );
}
