//! UV 小窗中的材质节点。图按创建顺序求值，上游只指向早于本节点的输出，避免递归和环路。
//! 保存时生成普通 glTF PBR 贴图，游戏和导出工具无需认识作者节点。

mod bake;
#[cfg(test)]
mod tests;

use super::{
    MeshEditState, SWATCHES,
    jobs::{JobKind, Prepared},
    native_source::{NativeOrigin, NativeSource},
};
use feathrise_editor_ui::localization::EditorLocale;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) enum NodeKind {
    Color,
    Checker,
    Gradient,
    Noise,
    Mix,
    Multiply,
}

impl NodeKind {
    fn title(self) -> &'static str {
        match self {
            Self::Color => "颜色",
            Self::Checker => "棋格",
            Self::Gradient => "渐变",
            Self::Noise => "噪波",
            Self::Mix => "混合",
            Self::Multiply => "正片叠底",
        }
    }
    fn blend(self) -> bool {
        matches!(self, Self::Mix | Self::Multiply)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NodeAction {
    Toggle,
    Add(NodeKind),
    Remove,
    Select(i8),
    Link(usize),
    Adjust(i8),
    Output(usize),
    Load,
    Apply,
    Tint,
}

#[derive(Clone, Serialize, Deserialize)]
struct Layer {
    kind: NodeKind,
    color: [u8; 3],
    inputs: [usize; 2],
    amount: u32,
}

impl Layer {
    fn new(kind: NodeKind, color: [u8; 3], inputs: [usize; 2]) -> Self {
        let amount = match kind {
            NodeKind::Mix => 50,
            NodeKind::Multiply => 100,
            NodeKind::Gradient => 1,
            _ => 8,
        };
        Self {
            kind,
            color,
            inputs,
            amount,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Graph {
    version: u8,
    nodes: Vec<Layer>,
    base: usize,
    // 灰度控制粗糙度、金属度，发光使用 RGB。空插口沿用创建普通材质的默认值。
    maps: [Option<usize>; 3],
}

impl Default for Graph {
    fn default() -> Self {
        let solid = |i: usize| Layer::new(NodeKind::Color, SWATCHES[i], [0, 0]);
        Self {
            version: 1,
            base: 2,
            maps: [None; 3],
            nodes: vec![
                solid(7),
                solid(3),
                Layer::new(NodeKind::Checker, [0; 3], [0, 1]),
            ],
        }
    }
}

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
            focus: graph.base,
            graph,
        }
    }
}

impl Graph {
    /// 角色夹具用原节点命令给长裤添加蓝灰格纹，同时接通粗糙度通道。
    #[cfg(feature = "validation")]
    pub(super) fn trousers() -> Result<Self, String> {
        let mut graph = Self::default();
        graph.edit(1, NodeAction::Tint, SWATCHES[5])?;
        // 按腿部 UV 岛的跨度重复棋格，再把结果与深色连接，压低两种布纹的亮度差。
        graph.nodes[2].amount = 48;
        let mixed = graph.edit(2, NodeAction::Add(NodeKind::Mix), SWATCHES[0])?;
        graph.nodes[mixed].inputs = [2, 0];
        graph.nodes[mixed].amount = 80;
        graph.edit(2, NodeAction::Output(1), SWATCHES[0])?;
        Ok(graph)
    }

    /// extras 是用户提供的文件内容，先逐端口验证，再允许显示或参加烘焙。
    fn read(value: &serde_json::Value) -> Result<Self, String> {
        let graph = Self::deserialize(value).map_err(|_| "节点材质格式错误")?;
        if graph.version != 1
            || graph.base >= graph.nodes.len()
            || graph
                .maps
                .iter()
                .flatten()
                .any(|&slot| slot >= graph.nodes.len())
        {
            return Err("节点版本或输出连接无效".into());
        }
        for (i, node) in graph.nodes.iter().enumerate() {
            if node.kind == NodeKind::Color {
                continue;
            }
            if node.inputs.iter().any(|&input| input >= i)
                || if node.kind.blend() {
                    node.amount > 100
                } else {
                    node.amount == 0
                }
            {
                return Err("节点输入形成环路或参数无效".into());
            }
        }
        Ok(graph)
    }

    fn edit(&mut self, focus: usize, action: NodeAction, color: [u8; 3]) -> Result<usize, String> {
        use NodeAction::*;
        let node = &mut self.nodes[focus];
        match action {
            Tint if node.kind == NodeKind::Color => node.color = color,
            Add(kind) => {
                let next = self.nodes.len();
                // 先选择要继续加工的节点。另一个输入优先用前一色，可再独立重接。
                self.nodes.push(Layer::new(
                    kind,
                    color,
                    [focus, if focus == 0 { next - 1 } else { focus - 1 }],
                ));
                self.base = next;
                return Ok(next);
            }
            Remove => {
                if self.nodes.len() == 1 {
                    return Err("材质必须保留一个基础色节点".into());
                }
                if self
                    .nodes
                    .iter()
                    .any(|n| n.kind != NodeKind::Color && n.inputs.contains(&focus))
                {
                    return Err("先把下游节点的 A、B 输入改接到其他节点".into());
                }
                self.nodes.remove(focus);
                let shift = |slot: &mut usize| {
                    if *slot > focus {
                        *slot -= 1;
                    }
                };
                for layer in &mut self.nodes {
                    for input in &mut layer.inputs {
                        shift(input);
                    }
                }
                for map in &mut self.maps {
                    if *map == Some(focus) {
                        *map = None;
                    } else if let Some(slot) = map {
                        shift(slot);
                    }
                }
                if self.base == focus {
                    self.base = focus.saturating_sub(1);
                } else {
                    shift(&mut self.base);
                }
                return Ok(focus.min(self.nodes.len() - 1));
            }
            Link(port) if port < 2 && node.kind != NodeKind::Color => {
                node.inputs[port] = (node.inputs[port] + 1) % focus;
            }
            Adjust(step) if node.kind != NodeKind::Color => {
                node.amount = if node.kind.blend() {
                    node.amount
                        .saturating_add_signed(i32::from(step) * 5)
                        .min(100)
                } else {
                    node.amount.saturating_add_signed(i32::from(step)).max(1)
                };
            }
            Output(0) => self.base = focus,
            Output(port @ 1..=3) => {
                let map = &mut self.maps[port - 1];
                *map = (*map != Some(focus)).then_some(focus);
            }
            _ => return Err("当前节点不支持此操作".into()),
        }
        Ok(focus)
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
            NodeAction::Output(0) => graph.base == panel.focus,
            NodeAction::Output(i @ 1..=3) => graph.maps[i - 1] == Some(panel.focus),
            _ => false,
        }
    }

    pub(crate) fn node_caption(&self, locale: EditorLocale) -> String {
        let panel = &self.surface.nodes;
        let graph = &panel.graph;
        let node = &graph.nodes[panel.focus];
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
            .maps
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
            graph.nodes.len(),
            locale.editor_label(node.kind.title()),
            graph.base + 1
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
            let len = panel.graph.nodes.len();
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
            && !(matches!(action, Add(_))
                && panel.graph.nodes.len() == panel.graph.nodes.capacity())
        {
            panel.focus = Arc::make_mut(&mut panel.graph).edit(panel.focus, action, color)?;
            return Ok("已更新节点草稿，烘焙后应用到选面");
        }
        let mut draft = panel.clone();
        self.jobs.submit(JobKind::Texture, move || {
            if action == Load {
                let NativeOrigin::Asset { document, .. } = &source.origin else {
                    return Err("材质来源已更换".into());
                };
                let data = document
                    .material_nodes(slot)
                    .ok_or("当前材质没有可读取的节点")?;
                draft.graph = Arc::new(Graph::read(data)?);
                draft.focus = draft.graph.base;
            } else {
                draft.focus = Arc::make_mut(&mut draft.graph).edit(draft.focus, action, color)?;
            }
            Ok(Prepared::MaterialNodes(source, draft))
        });
        Ok("正在更新节点草稿")
    }
}
