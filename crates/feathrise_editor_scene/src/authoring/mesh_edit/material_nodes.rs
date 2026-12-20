//! UV 小窗中的材质节点。图按创建顺序求值，上游只指向早于本节点的输出，避免递归和环路。
//! 保存时生成普通 glTF PBR 贴图，游戏和导出工具无需认识作者节点。

use super::{
    MeshEditState,
    jobs::{JobKind, Prepared},
    native_source::NativeSource,
};
use feathrise_editor_ui::localization::EditorLocale;
use std::sync::Arc;

pub(super) use feathrise_editor_mesh_model::surface::material::Graph;

pub(crate) use feathrise_editor_mesh_model::tools::{NodeAction, NodeKind};

#[derive(Clone)]
pub(super) struct NodePanel {
    pub open: bool,
    pub graph: Arc<Graph>,
    focus: usize,
}

impl Default for NodePanel {
    fn default() -> Self {
        let graph = Arc::<Graph>::default();
        Self {
            open: false,
            focus: graph.base(),
            graph,
        }
    }
}

impl MeshEditState {
    #[cfg(feature = "validation")]
    pub(crate) fn node_snapshot(&self) -> serde_json::Value {
        serde_json::to_value(self.surface.nodes.graph.as_ref()).expect("节点图只包含整数和枚举")
    }

    pub(crate) fn nodes_open(&self) -> bool {
        self.surface.nodes.open && self.surface_open()
    }

    pub(super) fn node_selected(&self, action: NodeAction) -> bool {
        let panel = &self.surface.nodes;
        let graph = &panel.graph;
        match action {
            NodeAction::Toggle => self.nodes_open(),
            NodeAction::Output(0) => graph.base() == panel.focus,
            NodeAction::Output(i @ 1..=3) => graph.maps()[i - 1] == Some(panel.focus),
            _ => false,
        }
    }

    pub(crate) fn node_caption(&self, locale: EditorLocale) -> String {
        let panel = &self.surface.nodes;
        let graph = &panel.graph;
        let node = &graph.nodes()[panel.focus];
        let detail = if node.kind == NodeKind::Color {
            let [r, g, b] = node.color;
            format!("#{r:02X}{g:02X}{b:02X}")
        } else {
            let value = if node.kind.blend() {
                format!("{}%", node.amount)
            } else {
                format!("×{}", node.amount)
            };
            format!(
                "A {}   B {}   {value}",
                node.inputs[0] + 1,
                node.inputs[1] + 1
            )
        };
        let [r, m, e] = graph
            .maps()
            .map(|slot| slot.map_or_else(|| "—".into(), |i| (i + 1).to_string()));
        let labels = if locale == EditorLocale::English {
            ["Color", "Rough", "Metal", "Glow"]
        } else {
            ["基础色", "粗糙", "金属", "发光"]
        };
        let [base, rough, metal, glow] = labels;
        format!(
            "{} / {}   {}\n{detail}\n\n{base} ← {}   {rough} ← {r}\n{metal} ← {m}   {glow} ← {e}",
            panel.focus + 1,
            graph.nodes().len(),
            locale.editor_label(node.kind.title()),
            graph.base() + 1
        )
    }

    pub(super) fn node_action(
        &mut self,
        action: NodeAction,
        source: Arc<NativeSource>,
        slot: usize,
        color: [u8; 3],
    ) -> Result<&'static str, String> {
        use NodeAction::*;
        let panel = &mut self.surface.nodes;
        if action == Toggle {
            panel.open = !panel.open;
            if panel.open {
                self.surface.paint.close();
            }
            return Ok(if panel.open {
                "选择节点，切换 A、B 上游或连接输出，烘焙后才写入选面"
            } else {
                "已收起节点"
            });
        }
        if !panel.open {
            return Err("请先打开材质节点".into());
        }
        if let Select(step) = action {
            let len = panel.graph.nodes().len();
            panel.focus = if step < 0 {
                (panel.focus + len - 1) % len
            } else {
                (panel.focus + 1) % len
            };
            return Ok("已切换节点");
        }
        // 大图反序列化、重排和仍被预览占用的快照复制交给既有单飞任务。
        if action != Load
            && action != Remove
            && Arc::strong_count(&panel.graph) == 1
            && (!matches!(action, Add(_)) || panel.graph.can_append_without_copy())
        {
            panel.focus = Arc::make_mut(&mut panel.graph).edit(panel.focus, action, color)?;
            return Ok("已更新节点草稿，烘焙后应用到选面");
        }
        let mut draft = panel.clone();
        let document = self.surface_document().cloned().ok_or("材质来源已更换")?;
        self.jobs.submit(JobKind::SurfaceDraft, move |cancel| {
            if action == Load {
                let data = document
                    .material_nodes(slot)
                    .ok_or("当前材质没有可读取的节点")?;
                draft.graph = Arc::new(Graph::read(data, cancel)?);
                draft.focus = draft.graph.base();
            } else {
                draft.focus = Arc::make_mut(&mut draft.graph).edit_cancellable(draft.focus, action, color, cancel)?;
            }
            Ok(Prepared::MaterialNodes(source, draft))
        });
        Ok("正在更新节点草稿")
    }
}
