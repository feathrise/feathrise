//! 节点图按创建顺序连线，只有通过端口校验的图可以参与预览和烘焙。

use super::SWATCHES;
use crate::{check_cancel, tools::{NodeKind, NodeAction}};
use serde::{Deserialize, Serialize};
use std::sync::atomic::AtomicBool;

#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct Layer {
    pub kind: NodeKind,
    pub color: [u8; 3],
    pub inputs: [usize; 2],
    pub amount: u32,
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

#[derive(Clone, Serialize)]
pub struct Graph {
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

impl Graph {
    pub fn nodes(&self) -> &[Layer] { &self.nodes }
    pub fn base(&self) -> usize { self.base }
    pub fn maps(&self) -> [Option<usize>; 3] { self.maps }
    pub fn can_append_without_copy(&self) -> bool { self.nodes.len() < self.nodes.capacity() }

    /// 角色夹具用原节点命令给长裤添加蓝灰格纹，同时接通粗糙度通道。
    #[cfg(feature = "validation")]
    pub fn trousers() -> Result<Self, String> {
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
    pub fn read(value: &serde_json::Value, cancel: &AtomicBool) -> Result<Self, String> {
        check_cancel(cancel)?;
        // 直接借用冻结 JSON，逐个反序列化并核对连接，取消时不必等完整节点表复制完。
        let invalid = |_| "节点材质格式错误";
        let layers = value["nodes"].as_array().ok_or("节点材质格式错误")?;
        let version = u8::deserialize(&value["version"]).map_err(invalid)?;
        let base = usize::deserialize(&value["base"]).map_err(invalid)?;
        let maps = <[Option<usize>; 3]>::deserialize(&value["maps"]).map_err(invalid)?;
        if version != 1 || base >= layers.len() || maps.iter().flatten().any(|&slot| slot >= layers.len())
        {
            return Err("节点版本或输出连接无效".into());
        }
        let mut nodes = Vec::with_capacity(layers.len());
        for (i, layer) in layers.iter().enumerate() {
            check_cancel(cancel)?;
            let node = Layer::deserialize(layer).map_err(invalid)?;
            if node.kind != NodeKind::Color
                && (node.inputs.iter().any(|&input| input >= i)
                    || if node.kind.blend() { node.amount > 100 } else { node.amount == 0 })
            {
                return Err("节点输入形成环路或参数无效".into());
            }
            nodes.push(node);
        }
        Ok(Self { version, base, maps, nodes })
    }

    pub fn edit(&mut self, focus: usize, action: NodeAction, color: [u8; 3]) -> Result<usize, String> {
        self.edit_cancellable(focus, action, color, &AtomicBool::new(false))
    }

    pub fn edit_cancellable(&mut self, focus: usize, action: NodeAction, color: [u8; 3],
        cancel: &AtomicBool) -> Result<usize, String> {
        check_cancel(cancel)?;
        use NodeAction::*;
        let node = self.nodes.get_mut(focus).ok_or("节点已失效")?;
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
                for n in &self.nodes {
                    check_cancel(cancel)?;
                    if n.kind != NodeKind::Color && n.inputs.contains(&focus) {
                        return Err("先把下游节点的 A、B 输入改接到其他节点".into());
                    }
                }
                self.nodes.remove(focus);
                let shift = |slot: &mut usize| {
                    if *slot > focus {
                        *slot -= 1;
                    }
                };
                for layer in &mut self.nodes {
                    check_cancel(cancel)?;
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
