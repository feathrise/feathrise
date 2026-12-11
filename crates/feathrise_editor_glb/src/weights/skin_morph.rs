//! 冻结蒙皮图元的形态目标；后台拾取和原生候选网格共用原顶点次序。

use crate::files::active;
use bevy::{mesh::morph::MorphAttributes, prelude::*};
use feathrise_editor_animation_model::data::GlbStructure;
use gltf::accessor::{DataType, Dimensions, Iter};
use std::sync::{Arc, atomic::AtomicBool};

pub(super) type Deltas = Option<Vec<[f32; 3]>>;

pub(super) struct Targets {
    pub(super) positions: Vec<Deltas>,
    directions: Vec<[Deltas; 2]>,
    names: Option<Vec<String>>,
    vertices: usize,
    has_positions: bool,
}

impl Targets {
    pub(super) fn read(
        structure: &GlbStructure,
        mesh: &gltf::Mesh<'_>,
        primitive: &gltf::Primitive<'_>,
        buffers: &[Arc<[u8]>],
        vertices: usize,
        cancel: &AtomicBool,
    ) -> Result<Self, String> {
        // 位置与公共建模器共用冻结访问器，稀疏目标的空槽保留原顶点编号。
        let positions = structure.primitive_position_morphs(mesh.index(), primitive.index(), cancel)?;
        let mut directions = Vec::new();
        directions.try_reserve_exact(positions.len()).map_err(|_| "无法分配形态目标")?;
        for target in primitive.morph_targets() {
            active(cancel)?;
            directions.push([
                read_directions(target.normals(), buffers, vertices, cancel)?,
                read_directions(target.tangents(), buffers, vertices, cancel)?,
            ]);
        }
        if positions.len() != directions.len() {
            return Err("蒙皮图元的形态键数量已变化".into());
        }
        let names = mesh.extras().as_ref()
            .and_then(|extras| serde_json::from_str::<TargetNames>(extras.get()).ok())
            .map(|extras| extras.target_names);
        let has_positions = positions.iter().any(Option::is_some);
        Ok(Self { positions, directions, names, vertices, has_positions })
    }

    pub(super) fn has_positions(&self) -> bool { self.has_positions }

    pub(super) fn write_mesh(&self, mesh: &mut Mesh, cancel: &AtomicBool) -> Result<(), String> {
        active(cancel)?;
        if mesh.count_vertices() != self.vertices {
            return Err("候选网格的形态键顶点次序已变化".into());
        }
        let count = self.vertices.checked_mul(self.positions.len()).ok_or("形态顶点数量溢出")?;
        let mut targets = Vec::new();
        targets.try_reserve_exact(count).map_err(|_| "无法分配原生网格形态")?;
        // 原生 Mesh 按目标存储完整 POSITION、NORMAL、TANGENT，缺失语义按 glTF 补零。
        for (positions, [normals, tangents]) in self.positions.iter().zip(&self.directions) {
            let sample = |values: &Deltas, index| values.as_ref()
                .map_or(Vec3::ZERO, |values| Vec3::from_array(values[index]));
            for vertex in 0..self.vertices {
                if vertex % 2048 == 0 { active(cancel)?; }
                targets.push(MorphAttributes::new(sample(positions, vertex), sample(normals, vertex), sample(tangents, vertex)));
            }
        }
        active(cancel)?;
        mesh.try_set_morph_targets(targets).map_err(|error| error.to_string())?;
        if let Some(names) = &self.names {
            mesh.try_set_morph_target_names(names.clone()).map_err(|error| error.to_string())?;
        }
        Ok(())
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct TargetNames {
    target_names: Vec<String>,
}

fn read_directions(
    accessor: Option<gltf::Accessor<'_>>, buffers: &[Arc<[u8]>], vertices: usize,
    cancel: &AtomicBool,
) -> Result<Deltas, String> {
    let Some(accessor) = accessor else { return Ok(None); };
    if accessor.data_type() != DataType::F32 || accessor.dimensions() != Dimensions::Vec3
        || accessor.count() != vertices || accessor.sparse().is_some_and(|values| values.count() == 0 || values.count() > vertices)
    {
        return Err("形态键法线或切线访问器无效".into());
    }
    let reader = Iter::<[f32; 3]>::new(accessor, |buffer| buffers.get(buffer.index()).map(AsRef::as_ref))
        .ok_or("形态键法线或切线数据不可读")?;
    let mut values = Vec::new();
    values.try_reserve_exact(vertices).map_err(|_| "无法分配形态方向")?;
    for (index, delta) in reader.enumerate() {
        if index % 2048 == 0 { active(cancel)?; }
        if !Vec3::from_array(delta).is_finite() { return Err("形态键法线或切线包含非有限值".into()); }
        values.push(delta);
    }
    if values.len() != vertices { return Err("形态键法线或切线数量不匹配".into()); }
    Ok(Some(values))
}
