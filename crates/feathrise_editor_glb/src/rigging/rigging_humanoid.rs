//! 原生人形绑骨的静置参考。只构造 glTF 骨架元数据，不引入模型、动作或外部资产。

use serde_json::{Value, json};

pub(super) fn reference() -> Value {
    // 身高归一到 1，Y 向上，正面为 +Z，角色左侧为 +X。各段使用父节点局部偏移。
    // 与工程参考相同，实际骨长、静置轴和手部比例交给原生拟合器按模型和校正点计算。
    let mut nodes = Vec::<Value>::new();
    let mut add = |name: &str, parent: Option<usize>, offset: [f32; 3]| {
        let index = nodes.len();
        if let Some(parent) = parent {
            let children = &mut nodes[parent]["children"];
            if children.is_null() {
                *children = json!([]);
            }
            children.as_array_mut().unwrap().push(index.into());
        }
        // 内置骨架直接使用规范部位名。外部参考的真实节点名由原生拟合器原样带入。
        nodes.push(json!({"name":name, "translation":offset}));
        index
    };
    let hips = add("Hips", None, [0., 0.60, 0.]);
    let spine = add("Spine", Some(hips), [0., 0.05, 0.]);
    let spine1 = add("Spine1", Some(spine), [0., 0.06, 0.]);
    let chest = add("Spine2", Some(spine1), [0., 0.055, 0.]);
    let neck = add("Neck", Some(chest), [0., 0.045, 0.]);
    let head = add("Head", Some(neck), [0., 0.05, 0.]);
    add("HeadTop_End", Some(head), [0., 0.125, 0.]);

    for (side, x) in [("Left", 1.), ("Right", -1.)] {
        let mut limb = |part: &str, parent, [lateral, vertical, depth]: [f32; 3]| {
            add(&format!("{side}{part}"), Some(parent), [x * lateral, vertical, depth])
        };
        let shoulder = limb("Shoulder", chest, [0.047, 0.036, 0.]);
        let arm = limb("Arm", shoulder, [0.058, 0., 0.]);
        let forearm = limb("ForeArm", arm, [0.167, 0., 0.]);
        let hand = limb("Hand", forearm, [0.148, 0., 0.]);
        // 手心朝下，拇指向前。每指最后一个节点只标记指尖，供上游指骨求长度。
        for (finger, base, length, spread) in [
            ("Thumb", [0.016, -0.006, 0.013], 0.031, 0.023),
            ("Index", [0.037, 0., 0.011], 0.038, 0.003),
            ("Middle", [0.039, 0., 0.], 0.041, 0.),
            ("Ring", [0.037, 0., -0.010], 0.037, -0.003),
            ("Pinky", [0.034, 0., -0.019], 0.030, -0.006),
        ] {
            let mut joint = limb(&format!("Hand{finger}1"), hand, base);
            for (number, share) in [(2, 0.45), (3, 0.32), (4, 0.23)] {
                joint = limb(&format!("Hand{finger}{number}"), joint, [length * share, 0., spread * share]);
            }
        }
        let thigh = limb("UpLeg", hips, [0.048, -0.04, 0.]);
        let knee = limb("Leg", thigh, [0.005, -0.25, 0.]);
        let ankle = limb("Foot", knee, [0., -0.255, 0.]);
        let toe = limb("ToeBase", ankle, [0., -0.027, 0.055]);
        limb("Toe_End", toe, [0., 0., 0.026]);
    }
    let joints: Vec<_> = (0..nodes.len()).collect();
    json!({"asset":{"version":"2.0"}, "nodes":nodes, "skins":[{"joints":joints}]})
}
