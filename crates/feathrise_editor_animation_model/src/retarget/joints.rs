//! 权重传递和动作适配共用人形关节语义。只接受完整词组，未知名称不能凭部分相似自动认领。
use std::collections::HashMap;

pub fn joint_map<'a>(joints: impl IntoIterator<Item = (usize, &'a str)>) -> Result<HashMap<String, usize>, String> {
    let index = Index::new(joints)?;
    index.require_unique()?;
    Ok(index.auto.into_iter().filter_map(|(role, i)| Some((role, i?))).collect())
}

pub(super) struct Index {
    pub raw: HashMap<String, usize>,
    pub auto: HashMap<String, Option<usize>>,
}

impl Index {
    pub fn require_unique(&self) -> Result<(), String> {
        if let Some((role, _)) = self.auto.iter().find(|(_, index)| index.is_none()) {
            return Err(format!("骨骼「{role}」不唯一，请明确骨架映射"));
        }
        Ok(())
    }

    pub fn new<'a>(joints: impl IntoIterator<Item = (usize, &'a str)>) -> Result<Self, String> {
        let mut raw = HashMap::new();
        let mut auto = HashMap::new();
        for (i, name) in joints {
            if name.trim().is_empty() { return Err("存在未命名关节，请先为骨骼命名".into()); }
            if raw.insert(name.to_owned(), i).is_some() {
                return Err(format!("同一骨架有重名关节「{name}」，请先改名"));
            }
            // 两个别名可能落在同一部位，保留两个原名给作者选，不取先出现的一个。
            auto.entry(joint_key(name)).and_modify(|slot| *slot = None).or_insert(Some(i));
        }
        Ok(Self { raw, auto })
    }
}

pub fn joint_key(name: &str) -> String {
    let tail = name.rsplit([':', '|']).next().unwrap_or(name).trim();
    let compact: String = tail.chars().filter(|c| !matches!(c, '.' | '_' | '-' | ' ')).collect();
    let lower = compact.to_lowercase();
    let token = ["mixamorig", "bip001", "bip01", "def", "jbipc", "jbip"]
        .into_iter().find_map(|prefix| lower.strip_prefix(prefix)).unwrap_or(&lower);
    let center = match token {
        "hips" | "hip" | "pelvis" | "骨盆" | "臀部" => "Hips",
        "spine" | "spine01" | "腰" | "脊柱" => "Spine",
        "spine1" | "spine02" | "chest" | "胸" => "Spine1",
        "spine2" | "spine03" | "upperchest" | "上胸" => "Spine2",
        "neck" | "neck01" | "颈" | "脖子" => "Neck",
        "head" | "头" | "头部" => "Head",
        "headtopend" => "HeadTop_End",
        _ => "",
    };
    if !center.is_empty() { return center.to_owned(); }
    // 同时支持 LeftArm、L_UpperArm 和 upper_arm.L。优先识别完整方向词，
    // 避免 lowerarm_r 中的首字母 l 抢先匹配。
    for (side, markers) in [("Left", ["left", "左", "l"]), ("Right", ["right", "右", "r"])] {
        for marker in markers {
            for part in [token.strip_prefix(marker), token.strip_suffix(marker)].into_iter().flatten() {
                if let Some(limb) = limb_name(part) { return format!("{side}{limb}"); }
            }
        }
    }
    name.to_owned()
}

fn limb_name(part: &str) -> Option<String> {
    let limb = match part {
        "shoulder" | "clavicle" | "锁骨" | "肩" => "Shoulder",
        "upperarm" | "arm" | "uparm" | "大臂" | "上臂" => "Arm",
        "lowerarm" | "forearm" | "elbow" | "小臂" | "前臂" => "ForeArm",
        "wrist" | "hand" | "手腕" | "手" => "Hand",
        "thigh" | "upleg" | "upperleg" | "大腿" => "UpLeg",
        "calf" | "leg" | "lowerleg" | "shin" | "knee" | "小腿" => "Leg",
        "ankle" | "foot" | "脚" | "足" => "Foot",
        "toe" | "toes" | "toebase" | "ball" | "脚趾" => "ToeBase",
        "toeend" => "Toe_End",
        _ => {
            let finger = part.strip_prefix("hand").unwrap_or(part);
            let i = finger.find(|c: char| c.is_ascii_digit())?;
            let name = match &finger[..i] {
                "thumb" => "Thumb",
                "index" | "findex" => "Index",
                "middle" | "fmiddle" => "Middle",
                "ring" | "fring" => "Ring",
                "pinky" | "little" | "fpinky" => "Pinky",
                _ => return None,
            };
            return Some(format!("Hand{name}{}", finger[i..].parse::<u32>().ok()?));
        }
    };
    Some(limb.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joint_keys_support_mixed_rig_dialects_without_guessing_accessories() {
        for (name, role) in [
            ("mixamorig:LeftHandRing1", "LeftHandRing1"), ("DEF-upper_arm.L", "LeftArm"),
            ("J_Bip_R_LowerArm", "RightForeArm"), ("Bip001 L Calf", "LeftLeg"),
            ("spine_01", "Spine"), ("index_01_r", "RightHandIndex1"),
            ("Rig:右手", "RightHand"), ("L_HandSocket", "L_HandSocket"),
            ("LeftArmTwist", "LeftArmTwist"), ("Rig:Unknown", "Rig:Unknown"),
        ] {
            assert_eq!(joint_key(name), role, "{name}");
        }
        assert!(joint_map([(0, "Arm.L"), (2, "leftUpperArm")]).is_err());
        assert_eq!(joint_map([(8, "forearm_r")]).unwrap()["RightForeArm"], 8);
    }
}
