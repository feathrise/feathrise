//! 公共曲线工具覆盖跨轨定时、四元数符号、切线、误差抽稀及异常输入。
use super::*;

fn track(path: &str, values: &[f32]) -> Channel {
    let keys = values.iter().enumerate().map(|(i, v)| Keyframe {
        time: i as f32,
        value: if path == "rotation" { Quat::from_rotation_x(v.to_radians()).to_array().to_vec() }
            else { vec![*v, 0., 0.] },
        in_tangent: vec![], out_tangent: vec![],
    }).collect();
    Channel::transform(path, keys)
}

fn apply(track: &mut Channel, tool: KeyBatch) -> Result<(), String> {
    let all = KeySelection(vec![(0, 0., f32::MAX)]);
    let mut range = TimeRange::default();
    range.include(0, &all, track.keys.iter().map(|key| key.time));
    track.edit_selected(tool, range, 0, &all, None, &mut KeySelection::default())?;
    track.validate()
}

#[test]
fn reverse_and_rescale_preserve_real_sampler_and_tangent_direction() {
    let mut curve = track("translation", &[1., 4., 5.]);
    curve.set_interpolation("CUBICSPLINE").unwrap();
    curve.keys[1].in_tangent[0] = 2.;
    curve.keys[1].out_tangent[0] = 5.;
    let before = curve.clone();
    apply(&mut curve, KeyBatch::Reverse).unwrap();
    assert_eq!(curve.keys[1].in_tangent[0], -5.);
    assert_eq!(curve.keys[1].out_tangent[0], -2.);
    apply(&mut curve, KeyBatch::Scale(2.)).unwrap();
    assert_eq!(curve.keys[1].out_tangent[0], -1.);
    for i in 0..32 {
        let t = i as f32 / 16.;
        assert_eq!(before.sample(t), curve.sample(4. - t * 2.));
    }
}

#[test]
fn selected_times_reject_invalid_factors_overlaps_and_clipped_scene_end() {
    let mut curve = track("translation", &[0.,1.,2.,3.]);
    for factor in [0., -1., f32::NAN, f32::INFINITY] {
        assert!(apply(&mut curve, KeyBatch::Scale(factor)).is_err());
    }
    let subset = KeySelection(vec![(0, 1., 2.)]);
    let range = TimeRange(Some((1.,2.)));
    for factor in [2., 3.] {
        assert!(curve.clone().edit_selected(KeyBatch::Scale(factor), range, 0, &subset,
            Some(3.), &mut KeySelection::default()).is_err());
    }
    assert!(apply(&mut curve, KeyBatch::Simplify(f32::NAN)).is_err());
}

#[test]
fn simplify_keeps_unselected_keys_cubic_overshoot_and_quaternion_cover() {
    let mut curve = track("translation", &[0.,1.,2.,3.,4.,5.,6.]);
    let selected = KeySelection(vec![(0, 0., 2.), (0, 4., 6.)]);
    curve.edit_selected(KeyBatch::Simplify(0.), TimeRange::default(), 0, &selected, None, &mut KeySelection::default()).unwrap();
    assert_eq!(curve.keys.iter().map(|key| key.time).collect::<Vec<_>>(), [0., 2., 3., 4., 6.]);
    let mut cubic = track("translation", &[1.,1.,1.]);
    cubic.set_interpolation("CUBICSPLINE").unwrap();
    cubic.keys[1].in_tangent[0] = 10.;
    apply(&mut cubic, KeyBatch::Simplify(0.1)).unwrap();
    assert_eq!(cubic.keys.len(), 3);
    let mut rotation = track("rotation", &[170., 180., 190.]);
    for v in &mut rotation.keys[1].value { *v = -*v; }
    apply(&mut rotation, KeyBatch::Simplify(0.01)).unwrap();
    assert_eq!(rotation.keys.len(), 2);
    let mut full_turn = track("rotation", &[0., 90., 180., 270., 360.]);
    apply(&mut full_turn, KeyBatch::Simplify(0.01)).unwrap();
    assert!(full_turn.keys.len() > 2);
}

#[test]
fn simplify_respects_cubic_error_peak_between_quarter_samples() {
    let mut curve = track("translation", &[0., 0., 0.]);
    curve.set_interpolation("CUBICSPLINE").unwrap();
    // t³−t² 在 2/3 处达峰 4/27，四分点最多测到 0.140625。
    curve.keys[1].in_tangent[0] = 1.;
    assert!(curve.sample(2. / 3.)[0].abs() > 0.145);
    apply(&mut curve, KeyBatch::Simplify(0.145)).unwrap();
    assert_eq!(curve.keys.len(), 3);
    apply(&mut curve, KeyBatch::Simplify(0.15)).unwrap();
    assert_eq!(curve.keys.len(), 2);
}

#[test]
fn automatic_and_smooth_tangents_differ_at_extrema_and_loop_closes_on_the_same_hemisphere() {
    let mut curve = track("translation", &[0.,3.,2.]);
    curve.set_interpolation("CUBICSPLINE").unwrap();
    apply(&mut curve, KeyBatch::Smooth).unwrap();
    assert_eq!(curve.keys[1].out_tangent[0], 1.);
    apply(&mut curve, KeyBatch::Auto).unwrap();
    assert_eq!(curve.keys[1].in_tangent[0], 0.);
    let mut rotation = track("rotation", &[0., 120., 240., 350.]);
    rotation.set_interpolation("CUBICSPLINE").unwrap();
    apply(&mut rotation, KeyBatch::Smooth).unwrap();
    apply(&mut rotation, KeyBatch::CloseLoop).unwrap();
    let start = &rotation.keys[0];
    let end = &rotation.keys[3];
    assert_eq!(end.value[3], -1.);
    assert_eq!(end.in_tangent[0], -start.out_tangent[0]);
}

#[test]
fn rotating_handles_edit_one_angular_speed_without_corrupting_quaternion_sign_or_other_axes() {
    let mut curve = track("rotation", &[0.,90.]);
    curve.set_interpolation("CUBICSPLINE").unwrap();
    curve.keys[0].value = (-Quat::from_euler(bevy::math::EulerRot::XYZ, 0.3, -0.8, 0.6)).to_array().to_vec();
    let speeds = [25., -55., 170.];
    for (axis, speed) in speeds.into_iter().enumerate() {
        curve = curve.preview_tangent(0, axis, true, speed).unwrap();
    }
    for (axis, speed) in speeds.into_iter().enumerate() {
        assert!((curve.keys[0].curve_slope(axis, true, true).unwrap() - speed).abs() < 0.001);
        assert_eq!(curve.keys[0].curve_slope(axis, false, true), Some(0.));
    }
    assert!(curve.preview_tangent(0, 3, true, 1.).is_none());
}
