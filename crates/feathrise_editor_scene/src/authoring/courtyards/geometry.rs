//! 院落地形拾取的会话身份。实际模板和整组变换由建筑插件计算。

/// 盖印冻结模板和朝向，移动或复制冻结目标副本成员；这里只公开固定大小用途身份。
pub(crate) fn clipmap_cursor_target(
    ui: &crate::ui::courtyard::CourtyardUiState,
    catalogs: [u64; 2],
) -> Option<crate::viewport::vegetation_ground::GroundCursorTarget> {
    use crate::ui::courtyard::CourtyardViewportMode;
    let (preset_id, selected_id, quarter_turns) = match ui.mode {
        CourtyardViewportMode::Stamp => {
            (Some(ui.selected_preset_id.clone()?), None, ui.quarter_turns)
        }
        CourtyardViewportMode::MoveGroup | CourtyardViewportMode::CopyGroup => {
            (None, Some(ui.selected_placement_ids.first()?.clone()), 0)
        }
        _ => return None,
    };
    Some(
        crate::viewport::vegetation_ground::GroundCursorTarget::Courtyard {
            mode: ui.mode as u8,
            preset_id,
            selected_id,
            quarter_turns,
            catalogs,
        },
    )
}

#[cfg(test)]
mod tests {
    use bevy::prelude::Vec3;
    use feathrise_editor_building::OPERATIONS;
    use feathrise_scene_content::{CourtyardPresetCatalogAsset, ScenePlacementRecord};

    #[test]
    fn neutral_fixture_stamps_twice_and_keeps_member_edit_after_group_move_and_reload() {
        let catalog: CourtyardPresetCatalogAsset = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/courtyard_presets.courtyard_presets.json",
        )))
        .expect("随包院落目录应可加载"); // 使用仓库自有的中性24成员几何夹具。
        let preset = catalog
            .presets
            .iter()
            .find(|item| item.id == "fixture-yard")
            .expect("随包小院样板须存在"); // 保留多成员覆盖，夹具不引用原游戏样例。
        let first_ids: Vec<String> = (0..preset.members.len())
            .map(|index| format!("first-{index}"))
            .collect(); // 第一印章每成员有独立场景身份。
        let second_ids: Vec<String> = (0..preset.members.len())
            .map(|index| format!("second-{index}"))
            .collect(); // 第二印章不能复用第一处的记录 ID。
        let first = (OPERATIONS.instantiate_preset)(preset, &first_ids, "yard-first", Vec3::ZERO, 0.0)
            .expect("第一处院落应能形成完整候选"); // 空地原点形成第一份独立布局。
        let mut second = (OPERATIONS.instantiate_preset)(
            preset,
            &second_ids,
            "yard-second",
            Vec3::new(60.0, 0.0, 0.0),
            0.0,
        )
        .expect("第二处院落应能形成完整候选"); // 第二份从同一预设盖印。
        assert_eq!(first.len(), 24); // 实际样板不能在实例化时漏掉墙段、铺地或装饰。
        assert_eq!(second.len(), first.len()); // 两处副本成员数量一致。
        assert_ne!(first[1].id, second[1].id); // 同名厢房在两处场景实例中具有独立记录。
        second[1].translation[0] += 0.25; // 模拟作者只调整第二处左厢房，不改变模板或第一处。
        let source = second.into_iter().enumerate().collect::<Vec<_>>();
        let moved = (OPERATIONS.transform_group)(&source, Vec3::new(60.0, 0.0, 50.0), 90.0, None)
            .expect("完整组移动和旋转应保留各成员当前值");
        assert!((moved[1].translation[2] - 56.75).abs() < 0.001); // 厢房额外移动的0.25米随整体旋转仍被保留。
        assert_eq!(
            moved[1].courtyard.as_ref().unwrap().instance_id,
            "yard-second"
        ); // 移动保持第二处副本身份。
        assert_eq!(moved[1].courtyard.as_ref().unwrap().yaw_degrees, 90.0); // 保存的新锚点朝向与整体操作一致。
        assert_eq!(first[1].translation, [-7.0, 0.0, 0.0]); // 第一处院落不受第二处局部编辑影响。
        let saved = serde_json::to_string(&moved).expect("院落成员应能写入普通摆放格式"); // 模拟场景 placements 的序列化边界。
        let reloaded: Vec<ScenePlacementRecord> =
            serde_json::from_str(&saved).expect("保存后的院落成员应能重载"); // 使用正式记录反序列化格式。
        assert_eq!(reloaded, moved); // 成员模型、建筑引用、组身份和局部编辑全都保留。
    }
}
