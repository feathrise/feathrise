//! 后台按目录稳定顺序整理完整树，展开变化只需重做可见投影。
use feathrise_editor_scene_model::browser::types::{SceneBrowserEntry, SceneBrowserItem, SceneFolderRecord};
use std::collections::{BTreeMap, BTreeSet};

/// 递归追加一个父目录的子树；输入已经严格校验，所以递归深度最多十六层。
fn append_browser_subtree(
    parent_id: Option<String>, // 当前需要展开的父目录；`None`表示虚拟根目录。
    depth: usize,              // 根目录直属项目从深度一开始。
    folder_children: &mut BTreeMap<Option<String>, Vec<SceneFolderRecord>>, // 已按同级名称排序的目录分组。
    scene_children: &mut BTreeMap<Option<String>, Vec<SceneBrowserEntry>>, // 保留catalog顺序的场景分组。
    output: &mut Vec<SceneBrowserEntry>, // 后台独占构建的完整深度优先结果。
) {
    for folder in folder_children.remove(&parent_id).unwrap_or_default() {
        let folder_id = folder.id.clone(); // 递归键与公开行各自拥有稳定短身份。
        output.push(SceneBrowserEntry {
            item: SceneBrowserItem::Folder(folder_id.clone()), // 文件夹点击只携带稳定ID。
            display_name: folder.display_name,               // 作者名称已经通过长度和字符校验。
            published: false,                                // 虚拟文件夹没有运行时发布状态。
            depth,                                           // UI只按该值设置有限缩进。
            parent_folder_id: parent_id.clone(),             // 创建上下文和诊断保留直接父级。
        });
        append_browser_subtree(
            Some(folder_id), // 文件夹之后立即排列其展开时可见的完整子树。
            depth + 1,       // 有效文档保证不会越过十六层。
            folder_children, // 同一后台任务逐组取走，避免重复扫描全部目录。
            scene_children,    // 场景在各自父级的所有子目录之后追加。
            output,          // 完整结果只在任务结束后原子发布。
        );
    }
    if let Some(mut scenes) = scene_children.remove(&parent_id) {
        for map in &mut scenes {
            map.depth = depth; // 场景与同一父级的子文件夹使用相同树深度。
            map.parent_folder_id = parent_id.clone(); // 明确保留场景直接所属目录。
        }
        output.extend(scenes); // 同一目录的场景严格保持catalog作者顺序。
    }
}

/// 把全部受检目录和catalog场景整理为“目录优先、场景随后”的完整深度优先树。
pub fn build_browser_tree(
    folders: Vec<SceneFolderRecord>, // 主线程按固定预算冻结的全部文件夹记录。
    scenes: Vec<SceneBrowserEntry>,    // 主线程按catalog顺序冻结的全部场景记录。
) -> Vec<SceneBrowserEntry> {
    let total = folders.len().saturating_add(scenes.len()); // 只用于一次性预留最终结果容量。
    let mut folder_children = BTreeMap::<Option<String>, Vec<SceneFolderRecord>>::new(); // 父ID分组避免递归重复全表扫描。
    for folder in folders {
        folder_children
            .entry(folder.parent_id.clone()) // 根目录使用`None`键，普通目录使用稳定父ID。
            .or_default()
            .push(folder); // 每条受检文件夹只进入一个父级分组。
    }
    for siblings in folder_children.values_mut() {
        siblings.sort_by(|left, right| {
            left.display_name
                .to_lowercase()
                .cmp(&right.display_name.to_lowercase()) // 同级目录首先按不区分大小写名称排序。
                .then_with(|| left.display_name.cmp(&right.display_name)) // 折叠键相同时用原文保持确定性。
                .then_with(|| left.id.cmp(&right.id)) // 防御性稳定尾键不依赖输入数组顺序。
        });
    }
    let mut scene_children = BTreeMap::<Option<String>, Vec<SceneBrowserEntry>>::new(); // 分组过程保持每组的catalog插入顺序。
    for map in scenes {
        scene_children
            .entry(map.parent_folder_id.clone()) // 缺失归属键的场景进入根目录分组。
            .or_default()
            .push(map); // 每张catalog场景只进入一个直接父级。
    }
    let mut output = Vec::with_capacity(total); // 后台一次分配完整树结果。
    append_browser_subtree(
        None,                 // 从固定虚拟根目录开始展开。
        1,                    // 根目录行由UI固定显示，直属项目缩进一级。
        &mut folder_children, // 受检父树最终会恰好取空。
        &mut scene_children,    // catalog中存在的场景最终会恰好取空。
        &mut output,          // 返回前不向主世界暴露半成品。
    );
    output // 调用方以Arc原子采用完整树。
}

/// 根据会话展开集合从完整深度优先树生成一份可见行投影。
pub(crate) fn project_visible_browser_tree(
    full_entries: &[SceneBrowserEntry], // 只读完整树由Arc跨线程共享。
    expanded: &BTreeSet<String>,      // 最多512项的会话展开身份快照。
) -> Vec<SceneBrowserEntry> {
    let mut visible = Vec::with_capacity(full_entries.len()); // 最坏全部展开时只分配一次结果。
    let mut hidden_folder_depth = None; // 折叠目录深度用于跳过其连续深度优先后代。
    for entry in full_entries {
        if let Some(hidden_depth) = hidden_folder_depth {
            if entry.depth > hidden_depth {
                continue; // 当前项仍属于折叠目录后代，不复制到可见结果。
            }
            hidden_folder_depth = None; // 已到折叠目录的兄弟或祖先后续项，恢复可见。
        }
        visible.push(entry.clone()); // 只有当前可见行才复制短身份与名称。
        if let SceneBrowserItem::Folder(folder_id) = &entry.item
            && !expanded.contains(folder_id)
        {
            hidden_folder_depth = Some(entry.depth); // 后续更深项全部属于本折叠分支。
        }
    }
    visible // 主线程仅在完整投影身份仍匹配时一次替换。
}
