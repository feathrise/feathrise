//! 调权、静置骨架和姿势镜像共用同一套左右命名规则与人体中面计算。
use bevy::prelude::Vec3;
use feathrise_scene_content::humanoid;
use std::{collections::BTreeMap, sync::atomic::{AtomicBool, Ordering}};

/// 键名统一转小写，保留命名空间。重名关节不能靠数组顺序决定配对。
pub fn opposite_name(name: &str) -> Option<String> {
    let name = name.to_lowercase();
    let (namespace, tail) = name.rsplit_once(':').unwrap_or(("", &name));
    let alternate = if let Some(part) = tail.strip_prefix("left") {
        format!("right{part}")
    } else if let Some(part) = tail.strip_prefix("right") {
        format!("left{part}")
    } else {
        [
            (".l", ".r"),
            ("_l", "_r"),
            ("-l", "-r"),
            ("_left", "_right"),
            (".left", ".right"),
        ]
        .into_iter()
        .find_map(|(left, right)| {
            tail.strip_suffix(left)
                .map(|part| format!("{part}{right}"))
                .or_else(|| tail.strip_suffix(right).map(|part| format!("{part}{left}")))
        })?
    };
    Some(if namespace.is_empty() {
        alternate
    } else {
        format!("{namespace}:{alternate}")
    })
}

pub struct SkeletonMirror {
    pub opposite: Vec<Option<usize>>,
    /// 中面上一点与单位法线。没有可辨左右的骨对时由调用方明确选定坐标系。
    pub plane: Option<(Vec3, Vec3)>,
}

pub fn skeleton_mirror<'a>(
    structure: &super::GlbStructure,
    joints: impl IntoIterator<Item = (usize, &'a str, Vec3)>,
    cancel: &AtomicBool,
) -> Result<SkeletonMirror, String> {
    let active = |index: usize| if index % 256 == 0 && cancel.load(Ordering::Relaxed) {
        Err("操作已取消")
    } else { Ok(()) };
    let mut rows = Vec::new();
    let mut names = BTreeMap::new();
    let mut roles = humanoid::Bindings::default();
    for (index, (node, name, point)) in joints.into_iter().enumerate() {
        active(index)?;
        let explicit = structure.joint_role(node)?;
        let role = humanoid::role(name, explicit);
        roles.insert(index, &role, explicit);
        // 非人形骨骼及同场景多套具名骨架保留原名配对。已指派的节点不能被旧名称再认领。
        let raw = explicit.is_none().then_some(name);
        if let Some(name) = raw {
            names.entry(name.to_lowercase()).and_modify(|entry| *entry = None).or_insert(Some(index));
        }
        rows.push((role, point, raw));
    }
    let mut opposite = Vec::with_capacity(rows.len());
    for (index, (role, _, raw)) in rows.iter().enumerate() {
        active(index)?;
        let semantic = opposite_name(role).and_then(|other| roles.by_role(&humanoid::joint_key(&other))).flatten();
        opposite.push(semantic.or_else(|| raw.and_then(opposite_name).and_then(|key| names.get(&key).copied().flatten())));
    }
    // 优先使用肩、上臂确定正面，角色绕 Y 转过后仍能在自身坐标系工作。
    let mut pair: Option<(bool, f32, Vec3, Vec3)> = None;
    for (index, (name, a, _)) in rows.iter().enumerate() {
        active(index)?;
        let Some(other) = opposite[index] else { continue };
        if opposite[other] != Some(index) { opposite[index] = None; continue; }
        if index >= other { continue; }
        let b = rows[other].1;
        let name = name.to_lowercase();
        let priority = name.ends_with("leftarm") || name.ends_with("rightarm") || name.contains("shoulder");
        let candidate = (priority, a.distance_squared(b), *a, b);
        if pair.as_ref().is_none_or(|previous| candidate.0.cmp(&previous.0)
            .then(candidate.1.total_cmp(&previous.1)).is_ge()) { pair = Some(candidate); }
    }
    let plane = pair.and_then(|(_, _, a, b)| {
        (a - b).with_y(0.0).try_normalize().map(|axis| (a.midpoint(b), axis))
    });
    Ok(SkeletonMirror { opposite, plane })
}
