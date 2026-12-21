//! UV 小窗中的材质节点。图按创建顺序求值，上游只指向早于本节点的输出，避免递归和环路。
//! 保存时生成普通 glTF PBR 贴图，游戏和导出工具无需认识作者节点。

use super::MeshEditState;
#[cfg(feature = "validation")]
pub(super) use feathrise_editor_mesh_model::surface::material::Graph;
use feathrise_editor_ui::localization::EditorLocale;

pub(crate) use feathrise_editor_mesh_model::tools::{NodeAction, NodeKind};

impl MeshEditState {
    #[cfg(feature = "validation")]
    pub(crate) fn node_snapshot(&self) -> serde_json::Value {
        serde_json::to_value(self.surface.nodes.graph.as_ref()).expect("节点图只包含整数和枚举")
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
}
