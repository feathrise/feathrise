//! 手动骨架的集合页。切组与选择只改变工具状态，文件变更交给宿主的公共结构事务。
use std::sync::Arc;
use bevy::prelude::*;
use feathrise_editor_animation_model::data::{AnimationDocument, BoneCollectionEdit as Edit};
use feathrise_editor_glb_model::rigging::{manual::Tool, resources::RiggingState,
    types::{COLLECTION_COLORS, CollectionAction, ManualText}};
use feathrise_editor_ui::{EditorChecked, colors, localization::EditorLocale};

pub(super) fn command(
    tool: &mut Tool, doc: &Arc<AnimationDocument>, action: CollectionAction,
    text: impl Fn(ManualText) -> Result<String, String>,
) -> Result<Option<Edit>, String> {
    use CollectionAction::*;
    if action == Create {
        return Ok(Some(Edit::Create { name: text(ManualText::Collection)?, color: COLLECTION_COLORS[0] }));
    }
    let groups = doc.bone_collections();
    let index = tool.collection;
    let group = groups.get(index).ok_or("请先新建骨骼集合")?;
    Ok(Some(match action {
        Previous | Next => {
            let step = if action == Previous { groups.len() - 1 } else { 1 };
            tool.collection = (index + step) % groups.len();
            tool.refresh_collection = true;
            return Ok(None);
        }
        Select => {
            tool.select_collection(doc);
            return Ok(None);
        }
        Rename => Edit::Rename { index, name: text(ManualText::Collection)? },
        Delete => Edit::Delete { index },
        Add | Remove if tool.selected_nodes().is_empty() => return Err("请先选择骨骼关节".into()),
        Add => Edit::Add { index, nodes: tool.selected_joints.clone() },
        Remove => Edit::Remove { index, nodes: tool.selected_joints.clone() },
        Visible => Edit::SetVisible { index, visible: !group.visible },
        Locked => Edit::SetLocked { index, locked: !group.locked },
        Solo => Edit::SetSolo { index, solo: doc.bone_solo() != Some(index) },
        Color(i) => Edit::SetColor { index, color: *COLLECTION_COLORS.get(i).ok_or("无效的骨骼颜色")? },
        Create => unreachable!(),
    }))
}

pub(super) fn caption(tool: &Tool, locale: EditorLocale) -> String {
    let Some(doc) = tool.source.upgrade() else { return String::new(); };
    let groups = doc.bone_collections();
    let Some(group) = groups.get(tool.collection) else { return locale.text("rig.collection.empty").to_owned(); };
    let mut label = locale.format("rig.collection.status", &[
        ("index", (tool.collection + 1).to_string()), ("total", groups.len().to_string()),
        ("name", group.name.clone()), ("members", group.nodes.len().to_string()),
        ("selected", tool.selected_nodes().len().to_string()),
    ]);
    if let Some(solo) = doc.bone_solo().and_then(|i| groups.get(i)) {
        label.push('\n');
        label.push_str(&locale.format("rig.collection.solo_name", &[("name", solo.name.clone())]));
    }
    label
}

pub(super) fn present(
    state: Res<RiggingState>,
    mut buttons: Query<(&CollectionAction, &mut Node, Option<&mut EditorChecked>, &mut BorderColor)>,
) {
    let Some(tool) = state.manual.as_ref().filter(|tool| tool.collections_open) else { return; };
    let Some(doc) = tool.source.upgrade() else { return; };
    let groups = doc.bone_collections();
    let group = groups.get(tool.collection);
    for (&action, mut node, checked, mut border) in &mut buttons {
        use CollectionAction::*;
        let shown = match action {
            Create => true,
            Previous | Next => groups.len() > 1,
            _ => group.is_some(),
        };
        let display = if shown { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
        let Some(group) = group else { continue; };
        if let Some(mut checked) = checked {
            checked.set_if_neq(EditorChecked(match action {
                Visible => group.visible,
                Locked => group.locked,
                Solo => doc.bone_solo() == Some(tool.collection),
                _ => false,
            }));
        }
        if let Color(i) = action {
            let selected = COLLECTION_COLORS.get(i) == Some(&group.color);
            border.set_if_neq(BorderColor::all(if selected { colors::TEXT_PRIMARY } else { colors::COPPER_BORDER_WEAK }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_editor_glb_model::rigging::types::ManualAction;

    #[test]
    fn bone_collection_selection_uses_node_ids_and_cannot_edit_an_unselected_or_hidden_joint() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../feathrise_editor_animation/tests/fixtures/animation_preview/skinned_rig.glb");
        let original = Arc::new(AnimationDocument::load(&path).unwrap());
        let joints = original.skin_preview_topology();
        let mut tool = Tool::default();
        tool.follow_document(&original);
        tool.select_slot(1, true, &original);
        tool.select_slot(1, true, &original);
        assert_eq!(tool.editable_joint(&joints).unwrap(), joints[0].node);
        tool.select_slot(0, true, &original);
        assert!(tool.command(ManualAction::Delete, &joints, |_| unreachable!()).is_err());
        let edited = Arc::new(original.edit_structure(|draft| {
            for (index, name) in ["身体", "武器"].into_iter().enumerate() {
                draft.edit_bone_collection(Edit::Create { name: name.into(), color: COLLECTION_COLORS[index] })?;
                draft.edit_bone_collection(Edit::Add { index, nodes: Arc::from([joints[index].node]) })?;
            }
            draft.edit_bone_collection(Edit::SetLocked { index: 1, locked: true })?;
            draft.edit_bone_collection(Edit::SetSolo { index: 1, solo: true }).map(drop)
        }).unwrap());
        tool.follow_document(&edited);
        assert_eq!((tool.collection, tool.slot), (1, 1));
        assert!(tool.editable_joint(&joints).is_err());
        assert!(tool.point(0).is_none());
        assert!(tool.point(1).is_some());
        let act = |tool: &mut Tool, action| command(tool, &edited, action, |_| unreachable!()).unwrap();
        assert_eq!(act(&mut tool, CollectionAction::Previous), None);
        assert_eq!(tool.selected_nodes(), [joints[1].node]);
        assert_eq!(act(&mut tool, CollectionAction::Select), None);
        assert!(Arc::ptr_eq(&tool.selected_joints, &edited.bone_collections()[0].nodes));
        assert!(tool.command(ManualAction::Apply, &joints, |_| unreachable!()).is_err());
        assert_eq!(act(&mut tool, CollectionAction::Next), None);
        let add = act(&mut tool, CollectionAction::Add).unwrap();
        assert_eq!(add, Edit::Add { index: 1, nodes: Arc::from([joints[0].node]) });
        let expanded = Arc::new(edited.edit_structure(|draft| draft.edit_bone_collection(add).map(drop)).unwrap());
        tool.follow_document(&expanded);
        assert_eq!(tool.slot, 0);
        // 单显组不变时，移出主选也要跳转到剩余的可见成员。
        let reduced = Arc::new(expanded.edit_structure(|draft| draft.edit_bone_collection(Edit::Remove {
            index: 1, nodes: tool.selected_joints.clone(),
        }).map(drop)).unwrap());
        tool.follow_document(&reduced);
        assert_eq!(tool.selected_nodes(), [joints[1].node]);
    }
}
