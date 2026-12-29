//! 在真实配方和姿势求解入口回归四种挂件。计时仅覆盖批量 CPU 求解，不含加载、动画采样和渲染。
use super::*;
use std::{hint::black_box, time::Instant};

const TIPS: [usize; 4] = [5, 7, 9, 11];
const STEP: f32 = 1. / 60.;
// 在最远 40 米的传送样本中也给矩阵逆变换和 f32 写回保留舍入空间。
const EPS: f32 = 1e-4;

fn actor(collision: bool) -> AnimationDocument {
    let constraints = TIPS.map(|node| RigConstraint {
        node, target: node + 1, weight: 1., enabled: true,
        kind: RigKind::Spring { stiffness: 100., damping: 16. },
    });
    let mut rig = json!({"controllers":[], "constraints":constraints});
    if collision {
        rig["colliders"] = json!([
            {"start":1,"end":null,"radius":0.16},
            {"start":2,"end":3,"radius":0.24},
            {"start":4,"end":null,"radius":0.10}
        ]);
    }
    // 每个目标距相应身体表面 1 cm。前进时，未启用碰撞的弹簧会落进身体。
    let doc = test_scene(&json!({
        "asset":{"version":"2.0"}, "scene":0, "scenes":[{"nodes":[0]}],
        "extras":{"feathriseRig":rig},
        "skins":[{"joints":[0,1,2,3,4,5,7,9,11],"skeleton":0}],
        "nodes":[
            {"name":"Root","children":[1,2,3,4,5,6,7,8,9,10,11,12]},
            {"name":"Head","translation":[0,1.7,0]},
            {"name":"Chest","translation":[0,1.4,0]},
            {"name":"Hips","translation":[0,0.85,0]},
            {"name":"Hand","translation":[0.65,0.9,0]},
            {"name":"Hair"},   {"name":"HairGoal","translation":[0,1.7,0.17]},
            {"name":"Cape"},   {"name":"CapeGoal","translation":[0,1.2,0.25]},
            {"name":"Hem"},    {"name":"HemGoal","translation":[0,0.85,0.25]},
            {"name":"Tassel"}, {"name":"TasselGoal","translation":[0.65,0.9,0.11]}
        ]
    }));
    // 读取器会对无法解析的记录回退，不能让空计划通过对照或进入计时。
    assert_eq!(doc.rig().constraints.len(), TIPS.len());
    assert_eq!(doc.rig().colliders.len(), if collision { 3 } else { 0 });
    doc
}

// 在根空间独立量四个采样点到已知身体表面的距离，不读取解算器的接触标记。
fn gaps(local: &[Transform]) -> [f32; 4] {
    TIPS.map(|i| {
        let p = local[i].translation;
        let trunk = p.distance(Vec3::Y * p.y.clamp(0.85, 1.4)) - 0.24;
        trunk.min(p.distance(local[1].translation) - 0.16)
            .min(p.distance(local[4].translation) - 0.10)
    })
}

fn motion(frame: usize) -> Transform {
    // 0.5 秒直行，0.5 秒转向 90°，随后在同一帧停止平移和转动。
    let turn = (frame as f32 - 30.).clamp(0., 30.);
    Transform::from_xyz(turn * 0.02, 0., frame.min(30) as f32 * 0.02)
        .with_rotation(Quat::from_rotation_y(turn / 30. * std::f32::consts::FRAC_PI_2))
}

#[test]
fn turn_stop_and_teleport_use_the_current_body_and_independent_history() {
    let (free, body) = (actor(false), actor(true));
    let base = pose(&body);
    let (mut a, mut b) = (RigState::default(), RigState::default());
    let mut penetrated = [false; 4];
    let mut turn_lag = 0_f32;
    let mut previous = base.clone();
    let mut other = RigState::default();
    for frame in 0..=240 {
        let mut input = base.clone();
        input[0] = motion(frame);
        let dt = if frame == 0 { 0. } else { STEP };
        let mut control = input.clone();
        let mut result = input.clone();
        solve(&free, &free.rig().constraints, &mut control, &mut a, dt).unwrap();
        solve(&body, &body.rig().constraints, &mut result, &mut b, dt).unwrap();
        let no_body = gaps(&control);
        let with_body = gaps(&result);
        for (slot, tip) in TIPS.into_iter().enumerate() {
            penetrated[slot] |= no_body[slot] < -EPS;
            assert!(with_body[slot] >= -EPS, "第 {frame} 帧节点 {tip} 穿入 {with_body:?}");
            let p = result[tip].translation;
            let error = p.distance(input[tip + 1].translation);
            if (31..=60).contains(&frame) { turn_lag = turn_lag.max(error); }
            if frame > 210 {
                assert!(error < EPS && p.distance(previous[tip].translation) < EPS,
                    "急停后未收敛或继续抖动，第 {frame} 帧节点 {tip} 误差 {error}");
            }
        }
        assert_eq!(result[..5], input[..5], "不得改动角色根或身体骨");
        if frame == 0 {
            other.clone_from(&b);
        } else {
            // 两个角色同帧转身、急停。只传送第二个，保持一帧以检查残留速度，再继续原轨迹。
            let mut moved = input.clone();
            if frame >= 46 {
                if frame == 47 { moved[0] = motion(46); }
                moved[0].translation += Vec3::new(32., 0., -24.);
            }
            let interval = if frame == 46 { 0. } else { STEP };
            solve(&body, &body.rig().constraints, &mut moved, &mut other, interval).unwrap();
            assert!(Arc::ptr_eq(b.plan.as_ref().unwrap(), other.plan.as_ref().unwrap()));
            assert!(gaps(&moved).iter().all(|gap| *gap >= -EPS));
            for i in TIPS {
                if frame < 46 {
                    assert_eq!(moved[i], result[i], "共用计划的两个实例在传送前已相互干扰");
                } else if frame <= 47 || frame > 210 {
                    assert!(moved[i].translation.abs_diff_eq(input[i + 1].translation, EPS),
                        "节点 {i} 传送后残留旧动量，或急停后没有收敛，第 {frame} 帧");
                }
            }
        }
        previous = result;
    }
    assert_eq!(penetrated, [true; 4], "对照组必须真的穿入头、躯干或手部");
    assert!(turn_lag > 0.01, "转身时没有形成可观察的惯性");
}

#[test]
#[ignore = "使用独占 CPU、相同构建档位与硬件记录分布，无 CI 耗时门槛"]
fn secondary_motion_cpu_aba() {
    let (free, body) = (actor(false), actor(true));
    let base = pose(&body);
    for actors in [1, 16, 64] {
        for (mode, doc, constraints) in [
            ("fk", &free, &[][..]),
            ("spring", &free, free.rig().constraints.as_slice()),
            ("body", &body, body.rig().constraints.as_slice()),
            ("spring_repeat", &free, free.rig().constraints.as_slice()),
            ("fk_repeat", &free, &[][..]),
        ] {
            let mut seed = RigState::default();
            solve(doc, constraints, &mut base.clone(), &mut seed, 0.).unwrap();
            let mut crowd = vec![(base.clone(), seed.clone()); actors];
            let mut samples = Vec::new();
            // 第一轮预热。轨迹与输入复制均在计时窗外，三轮各 120 帧覆盖急停后的首秒。
            for cycle in 0..4 {
                for frame in 0..120 {
                    let root = motion(frame);
                    for (i, (local, _)) in crowd.iter_mut().enumerate() {
                        local.clone_from(&base);
                        local[0] = root;
                        local[0].translation.x += i as f32 * 1.5;
                    }
                    let dt = if frame == 0 { 0. } else { STEP };
                    let start = Instant::now();
                    for (local, state) in &mut crowd {
                        solve(doc, constraints, local, state, dt).unwrap();
                    }
                    let elapsed = start.elapsed().as_nanos();
                    black_box(&crowd);
                    if cycle > 0 { samples.push(elapsed); }
                    if mode == "body" {
                        for (local, state) in &crowd {
                            assert!(gaps(local).iter().all(|gap| *gap >= -EPS));
                            assert!(Arc::ptr_eq(seed.plan.as_ref().unwrap(), state.plan.as_ref().unwrap()));
                        }
                    }
                }
            }
            samples.sort_unstable();
            println!("P17_CPU {}", json!({"scope":"rig::solve batch only","actors":actors,"mode":mode,
                "samples":samples.len(),"p50_ns":samples[samples.len()/2],
                "p95_ns":samples[samples.len()*95/100],"max_ns":samples.last()}));
        }
    }
}
