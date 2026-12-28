//! 追加式 GLB 编码与精确版本原子保存；原 buffer、未知字段/块及未编辑通道保留。

use super::{
    reader::{BIN_CHUNK, JSON_CHUNK, array},
    types::*,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use feathrise_scene_content::authoring_transaction::{PreparedWrite, commit_prepared_writes_checked};
use serde_json::{Value, json};
use std::{collections::HashSet, path::Path, sync::{Arc, atomic::{AtomicBool, Ordering}}};

#[cfg(test)]
thread_local! { static ENCODED_GLB_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[cfg(test)]
pub(super) fn take_glb_encodes() -> usize {
    ENCODED_GLB_COUNT.with(|count| count.replace(0))
}

#[cfg(test)]
thread_local! { static SOURCE_COPY_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
#[cfg(test)]
thread_local! { static CANCEL_ON_GEOMETRY_WRITE: std::cell::RefCell<Option<Arc<AtomicBool>>> = const { std::cell::RefCell::new(None) }; }

#[cfg(test)]
pub(super) fn take_source_copy_bytes() -> usize {
    SOURCE_COPY_BYTES.with(|bytes| bytes.replace(0))
}

#[cfg(test)]
pub(super) fn cancel_during_geometry_write() {
    CANCEL_ON_GEOMETRY_WRITE.with(|slot| {
        if let Some(cancel) = slot.borrow_mut().take() { cancel.store(true, Ordering::Release); }
    });
}

#[cfg(test)]
pub(super) fn cancel_on_geometry_write(cancel: Arc<AtomicBool>) {
    CANCEL_ON_GEOMETRY_WRITE.with(|slot| *slot.borrow_mut() = Some(cancel));
}

/// 首 buffer 有 URI 时，新增数据写入独立 data URI；旧缓冲及所有旧索引保持不变。
pub(super) struct AppendBuffer {
    pub bytes: Vec<u8>,
    original: Arc<[u8]>,
    first_view: usize,
    separate: bool,
}

impl AppendBuffer {
    /// 网格手势只编码本次改变的属性，首缓冲带 URI 时仍保留原文件全部块。
    pub fn attributes(json: &Value, original: Arc<[u8]>) -> Result<Self, String> {
        let buffers = match json.get("buffers") {
            Some(value) => value.as_array().ok_or("GLB buffers 不是数组")?.as_slice(),
            None => &[],
        };
        let first_view = match json.get("bufferViews") {
            Some(value) => value.as_array().ok_or("GLB bufferViews 不是数组")?.len(),
            None => 0,
        };
        let separate = buffers.first().is_some_and(|buffer| buffer.get("uri").is_some());
        Ok(Self { bytes: Vec::new(), original, first_view, separate })
    }

    /// 需要连续缓冲的后台事务都从同一版冻结前缀和几何块出发，分块响应取消。
    pub fn from_structure(source: &super::GlbStructure, json: &Value, cancel: Option<&AtomicBool>) -> Result<Self, String> {
        check_cancel(cancel)?;
        let mut output = Self::attributes(json, source.binary.clone())?;
        if !output.separate {
            output.bytes.try_reserve_exact(source.binary_len()).map_err(|_| "无法分配 GLB 事务缓冲")?;
            for block in source.binary_parts().flat_map(|part| part.chunks(1024 * 1024)) {
                check_cancel(cancel)?;
                output.bytes.extend_from_slice(block);
                #[cfg(test)]
                SOURCE_COPY_BYTES.with(|bytes| bytes.set(bytes.get().saturating_add(block.len())));
            }
            check_cancel(cancel)?;
        }
        Ok(output)
    }

    pub fn finish(self, json: &mut Value) -> Result<(Arc<[u8]>, Option<Arc<[u8]>>), String> {
        if self.separate {
            let index = json["buffers"].as_array().ok_or("GLB buffers 不是数组")?.len();
            if self.bytes.is_empty() {
                let count = json.get("bufferViews").map(|views| views.as_array().map(Vec::len).ok_or("GLB bufferViews 不是数组"))
                    .transpose()?.unwrap_or(0);
                if count != self.first_view { return Err("新增缓冲视图缺少数据".into()); }
                return Ok((self.original, None));
            }
            let views = json.get_mut("bufferViews").and_then(Value::as_array_mut)
                .ok_or("GLB bufferViews 不是数组")?;
            let added = views.get_mut(self.first_view..).ok_or("新增缓冲视图丢失")?;
            for view in added {
                if view["buffer"].as_u64() != Some(0) { return Err("新增缓冲视图指向意外的来源".into()); }
                view["buffer"] = json!(index);
            }
            let data: Arc<[u8]> = self.bytes.into();
            json["buffers"].as_array_mut().expect("已校验缓冲列表").push(json!({
                "byteLength": data.len(),
                "uri": format!("data:application/octet-stream;base64,{}", STANDARD.encode(data.as_ref())),
            }));
            Ok((self.original, Some(data)))
        } else {
            if !self.bytes.is_empty() {
                if json.get("buffers").is_none() || json["buffers"].as_array().is_some_and(Vec::is_empty) {
                    json["buffers"] = json!([{"byteLength": self.bytes.len()}]);
                } else {
                    json["buffers"][0]["byteLength"] = json!(self.bytes.len());
                }
            }
            Ok((self.bytes.into(), None))
        }
    }
}

pub(super) fn check_cancel(cancel: Option<&AtomicBool>) -> Result<(), String> {
    if cancel.is_some_and(|cancel| cancel.load(Ordering::Acquire)) {
        Err("GLB 事务已取消".into())
    } else { Ok(()) }
}

impl AnimationDocument {
    /// 场景保存事务已经持有源文件字节。沿用模型动画的解析器，避免从磁盘重新打开并取得另一份修订。
    pub fn from_glb_bytes(path: &Path, bytes: Vec<u8>) -> Result<Self, String> {
        let document = Self::from_bytes(path, bytes)?;
        if document.read_only {
            return Err("动画需要来源完整且可写入的 GLB".into());
        }
        Ok(document)
    }

    pub fn node_extra(&self, node: usize, key: &str) -> Option<&Value> {
        array(&self.source.json, "nodes").get(node)?.get("extras")?.get(key)
    }

    pub fn clip_extra(&self, clip: usize, key: &str) -> Option<&Value> {
        array(&self.source.json, "animations").get(clip)?.get("extras")?.get(key)
    }

    /// 只读当前已采用的网格和目录，不合入尚未编码的动作，也不拼接所有顶点和图片。
    pub fn source_structure(&self) -> &super::GlbStructure {
        &self.source.structure
    }

    /// 将场景编辑器拥有的片段合进同一主 GLB。采样器和关键帧沿用普通动画编码，其他片段继续引用原缓冲。
    pub fn encode_owned_clip(
        &self,
        previous: Option<usize>,
        clip: &Clip,
        extras: Value,
        finish: impl FnOnce(&mut Value, &[u8]) -> Result<(), String>,
    ) -> Result<Vec<u8>, String> {
        let clips = (!clip.channels.is_empty()).then_some((clip, extras));
        self.encode_scene_clips(clips, |json, binary, mut encoded| {
            if let Some(index) = previous {
                let animations = json["animations"].as_array_mut().ok_or("原动画列表无效")?;
                if index >= animations.len() {
                    return Err("原场景动画片段已换代".into());
                }
                if let Some(entry) = encoded.pop() {
                    animations[index] = entry;
                } else {
                    animations.remove(index);
                }
                if animations.is_empty() {
                    json.as_object_mut().ok_or("GLB 结构无效")?.remove("animations");
                }
            } else if let Some(entry) = encoded.pop() {
                json.as_object_mut().ok_or("GLB 结构无效")?.entry("animations")
                    .or_insert_with(|| json!([])).as_array_mut().ok_or("动画列表无效")?.push(entry);
            }
            finish(json, binary)
        })
    }

    /// 所有修改的场景片段共享一次 JSON/BIN 复制和发布，未重编码的片段由原事务保留。
    pub fn encode_scene_clips<'a>(
        &self,
        clips: impl IntoIterator<Item = (&'a Clip, Value)>,
        finish: impl FnOnce(&mut Value, &[u8], Vec<Value>) -> Result<(), String>,
    ) -> Result<Vec<u8>, String> {
        if self.read_only {
            return Err("仅支持保存独立 GLB 文件".into());
        }
        let mut json = self.source.json.clone();
        let mut output = self.source.append_output()?;
        let mut entries = Vec::new();
        for (clip, extras) in clips {
            let mut encoded = encode_new_clip(self, &mut json, &mut output.bytes, clip, None)?;
            encoded["extras"] = extras;
            entries.push(encoded);
        }
        let (binary, _) = output.finish(&mut json)?;
        finish(&mut json, &binary, entries)?;
        encode_chunks(&self.source.chunks, &json, &binary)
    }

    /// 后台只读比对磁盘身份；回到同一未变化文件时无需替换会话，也不丢失已保存的撤销历史。
    pub fn disk_unchanged(&self, path: &Path) -> Result<bool, String> {
        let canonical = path
            .canonicalize()
            .map_err(|error| format!("无法校验动画文件路径：{error}"))?;
        if canonical != self.source.path {
            return Ok(false);
        }
        // 只读 glTF 也会冻结外置 BIN 和图片。是否同版取决于全部输入，与能否写回无关。
        if !self.source.external_complete {
            return Ok(false);
        }
        if !super::external::file_matches_bytes(&canonical, self.disk_bytes())
            .map_err(|error| format!("无法校验动画文件：{error}"))?
        {
            return Ok(false);
        }
        super::external::unchanged(&self.source.path, &self.source.external)
    }

    /// 保存后只换磁盘身份；LINEAR/STEP 暂未使用的三次切线继续留在作者草稿中供撤销恢复。
    pub fn save_rebased(&self, path: &Path) -> Result<Self, String> {
        self.save_rebased_with_publication(path).0
    }

    /// 写后核验也可能失败；单独返回发布事实，供宿主从实际磁盘刷新而不误报保存成功。
    pub fn save_rebased_with_publication(&self, path: &Path) -> (Result<Self, String>, bool) {
        self.save_rebased_checked(path, || Ok(()))
    }

    /// 组合草稿在每次正式替换前复核发布许可。替换成功后必须报告实际回读结果，取消不能撤销已发布的文件。
    pub fn save_rebased_checked(
        &self, path: &Path, permit: impl Fn() -> Result<(), String>,
    ) -> (Result<Self, String>, bool) {
        let mut published = false;
        let result = self.save_rebased_inner(path, &mut published, permit);
        (result, published)
    }

    fn save_rebased_inner(
        &self, path: &Path, published: &mut bool, permit: impl Fn() -> Result<(), String>,
    ) -> Result<Self, String> {
        // 回读核验复用实际写入的编码字节，避免再编码一遍完整 GLB。
        let expected = self.write_current(path, published, permit)?;
        let saved = Self::load(path)?;
        // 保存与重读之间也可能发生外部导出，不能把另一份文件当成本次草稿的版本基线。
        if saved.source.bytes.as_ref() != expected.as_slice() {
            return Err("动画保存后文件再次被外部修改，原草稿已保留，请重新载入后处理冲突".into());
        }
        if !super::external::same(&self.source.external, &saved.source.external) {
            return Err("外部资源在保存期间发生变化，草稿仍保留，请重新载入后处理冲突".into());
        }
        self.rebase(saved)
    }

    pub(super) fn rebase(&self, mut saved: Self) -> Result<Self, String> {
        if saved.clips.len() < self.clips.len() {
            return Err("结构编辑丢失了已有动画，已保留原草稿".into());
        }
        // 结构事务只在旧片段后追加。旧片段继续使用会话稀疏编号，新增片段保留重读的键、事件和原轨数。
        let mut appended = saved.clips.split_off(self.clips.len());
        let mut counts = self.preserved_channel_counts.clone();
        if !appended.is_empty() {
            counts.resize(self.next_clip_index(), 0);
            for clip in &mut appended {
                saved.check_complete_channels(clip)?;
                // 与 Session::new 一样补齐材质编辑空行，只处理本次新增片段。
                saved.prepare_material_channels(&[], &mut clip.channels);
                let count = saved.preserved_channel_counts[clip.source_index];
                clip.source_index = counts.len();
                counts.push(count);
            }
        }
        let parsed = std::mem::replace(&mut saved.clips, self.clips.clone());
        saved.clips.sort_unstable_by_key(|clip| clip.source_index);
        // 文件按稳定片段身份排序写出。层级编辑可能换算了局部 TRS，不能用旧轴的键覆盖它。
        // 保留会话自己的片段和通道编号，未知轨道仍由原始 JSON 保存。
        for (clip, decoded) in saved.clips.iter_mut().zip(parsed) {
            let mut parsed = decoded.channels.into_iter().filter(|ch| !ch.is_material());
            for channel in &mut clip.channels {
                if let Some(node) = saved.nodes.get(channel.node)
                    && self.nodes.get(channel.node).is_some_and(|old| old.name != node.name) {
                    channel.node_name.clone_from(&node.name);
                }
                if channel.is_material() { continue; }
                let Some(current) = parsed.next() else { continue; };
                if channel.source_index != current.source_index || channel.node != current.node
                    || channel.path != current.path || channel.path == "weights" { continue; }
                if current.interpolation == "CUBICSPLINE" { channel.keys = current.keys; }
                else {
                    // 切为线性或阶梯后，文件中没有编辑器为撤销保留的曲线切线。只接收现用值。
                    for (key, parsed) in channel.keys.iter_mut().zip(current.keys) { key.value = parsed.value; }
                }
            }
        }
        // 新形态目标会扩展所有共享网格的权重。同步作者曲线，保留未参与当前插值的切线和稳定通道索引。
        for channel in saved.clips.iter_mut().flat_map(|clip| &mut clip.channels).filter(|channel| channel.path == "weights") {
            let width = saved.source.morph_nodes.get(channel.node)
                .and_then(Option::as_ref).map_or(0, |node| node.weights.len());
            if width <= channel.dimensions() { continue; }
            for key in &mut channel.keys {
                key.value.resize(width, 0.0);
                for tangent in [&mut key.in_tangent, &mut key.out_tangent] {
                    if !tangent.is_empty() { tangent.resize(width, 0.0); }
                }
            }
        }
        saved.clips.append(&mut appended);
        saved.preserved_channel_counts = counts;
        saved.materials = self.materials.clone();
        saved.materials.rebase();
        // 已核对本次编码的精确字节，节点身份未变；保存不应使同源跨动作剪贴板失效。
        saved.source_identity = self.source_identity.clone();
        // load 返回的新 Source 没有其他持有者，更新基线不会复制大 BIN 或影响原作者版本。
        std::sync::Arc::get_mut(&mut saved.source)
            .ok_or("无法建立动画保存后的独立版本基线")?
            .original_clips = saved.clips.iter().cloned().map(|mut clip| {
                clip.channels.retain(|c| !c.is_material());
                clip
            }).collect();
        Ok(saved)
    }

    /// 保存只作用于已加载的原文件；成功后会话重新读取以建立下一次保存的精确字节基线。
    pub fn save(&self, path: &Path) -> Result<(), String> {
        self.write_current(path, &mut false, || Ok(())).map(drop)
    }

    fn write_current(
        &self, path: &Path, published: &mut bool, permit: impl Fn() -> Result<(), String>,
    ) -> Result<Vec<u8>, String> {
        permit()?;
        if self.read_only {
            return Err("文件不是可写 GLB 或外部资源未完整冻结，仅可查看".into());
        }
        let canonical = path
            .canonicalize()
            .map_err(|error| format!("动画文件已不存在：{error}"))?;
        if canonical != self.source.path {
            return Err("保存目标必须与当前加载的动画文件相同".into());
        }
        let bytes = self.encode()?;
        let verify = || -> Result<(), String> {
            if path.canonicalize().map_err(|error| error.to_string())? != self.source.path {
                return Err("动画文件路径已变化，草稿已保留".into());
            }
            let current =
                std::fs::read(&canonical).map_err(|error| format!("无法校验动画文件：{error}"))?;
            if current.as_slice() != self.disk_bytes().as_ref() {
                return Err("动画文件已被外部修改，保存已停止；请先保留草稿再重新载入".into());
            }
            if !super::external::unchanged(&self.source.path, &self.source.external)? {
                return Err("GLB 的外部资源已被修改，保存已停止；原草稿已保留".into());
            }
            if canonical
                .metadata()
                .map_err(|error| error.to_string())?
                .permissions()
                .readonly()
            {
                return Err("动画文件为只读，草稿已保留".into());
            }
            permit()
        };
        verify()?;
        if bytes.as_slice() != self.disk_bytes().as_ref() {
            match commit_prepared_writes_checked(
                vec![PreparedWrite::borrowed(canonical.clone(), &bytes)],
                |_, _| verify(),
            ) {
                Ok(()) => *published = true,
                Err(error) => {
                    // 曾发布后即使已回滚，文件监听器仍可能观察到中间版本。
                    *published = !error.rollback_targets().is_empty();
                    return Err(format!("动画保存失败：{}", error.message()));
                }
            }
        }
        Ok(bytes)
    }

    /// 在后台生成含动画、材质与结构草稿的完整 GLB，供保存和整根预览共同使用。
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        let snapshot = self.structure_snapshot()?;
        // 只有从文件直接读取且未改动的快照才能原样返回旧字节。
        if !self.has_deferred_geometry() && Arc::ptr_eq(&snapshot, &self.source.structure) {
            return Ok(self.source.bytes.to_vec());
        }
        let bytes = snapshot.encode()?;
        if self.has_deferred_geometry() && self.source.structure.has_scene_marker()? {
            feathrise_scene_content::verify_scene_author_geometry_preserved(&self.source.bytes, &bytes)?;
        }
        Ok(bytes)
    }

    /// 动画、材质和关节修改合入同一内存版本。连续建模时没有这些覆盖，直接复用已核对的结构。
    pub fn structure_snapshot(&self) -> Result<Arc<super::GlbStructure>, String> {
        self.structure_snapshot_checked(None)
    }

    /// 所选另存和跨文档复制需要先合入作者草稿，取消信号也要覆盖大块原始缓冲与新增关键帧。
    pub(super) fn structure_snapshot_checked(&self, cancel: Option<&AtomicBool>) -> Result<Arc<super::GlbStructure>, String> {
        check_cancel(cancel)?;
        if self.read_only {
            return Err("仅支持保存独立 GLB 文件".into());
        }
        if self.removed_clips.is_empty() && self.retained_clips.is_empty() && self.clip_durations.is_empty()
            && self.joint_limits.is_empty() && !self.materials.changed() && self.clips == self.source.original_clips.as_ref()
        {
            return Ok(self.source.structure.clone());
        }
        let mut json = self.source.json.clone();
        let mut output = AppendBuffer::from_structure(&self.source.structure, &json, cancel)?;
        let mut source_animations = match json.get_mut("animations") {
            Some(Value::Array(animations)) => std::mem::take(animations),
            Some(_) if !self.clips.is_empty() => return Err("动画列表无效".into()),
            _ => Vec::new(),
        };
        let materials_changed = self.materials.encode(&mut json)?;
        if materials_changed {
            // 材质槽会改写网格引用；场景作者配方尚未同步更新时，不能让保存使整份配方失效。
            super::verify_scene_document_mesh_edit_base(self)?;
        }
        let mut changed = materials_changed || self.clips.len() != self.source.original_clips.len();
        changed |= self.write_joint_limits(&mut json)?;
        let mut animations = Vec::with_capacity(self.clips.len());
        let mut clip_indices = HashSet::new();
        for (position, clip) in self.clips_in_file_order().into_iter().enumerate() {
            check_cancel(cancel)?;
            let index = clip.source_index;
            if !clip_indices.insert(index) {
                return Err("动画片段身份重复".into());
            }
            let disk_index = self.disk_clip_index(index);
            changed |= disk_index != Some(position);
            let Some((original, source_animation)) = self.original_clip(index) else {
                let mut animation = encode_new_clip(self, &mut json, &mut output.bytes, clip, cancel)?;
                self.write_clip_duration(index, &mut animation)?;
                clip.write_material_channels(&mut animation)?;
                self.write_events(clip, &[], &mut animation)?;
                animations.push(animation);
                changed = true;
                continue;
            };
            // 同一文件中的模型缓冲保持追加式写入；复制/撤销可继续引用原访问器，
            // 未识别通道和扩展直接跟随原 JSON 片段恢复。
            let mut animation = disk_index
                .map(|index| std::mem::take(&mut source_animations[index]))
                .unwrap_or_else(|| source_animation.clone());
            changed |= self.write_clip_duration(index, &mut animation)?;
            changed |= clip.write_material_channels(&mut animation)?;
            changed |= self.write_events(clip, &original.events, &mut animation)?;
            let preserved = self.preserved_channel_counts.get(index).copied().unwrap_or(0);
            let raw_channels = array(source_animation, "channels");
            let authored = clip.standard_channels().take_while(|channel| channel.source_index < preserved).count();
            let original_known = original.channels.partition_point(|channel| channel.source_index < preserved);
            if authored != original_known {
                return Err("原动画通道必须保留".into());
            }
            let desired_len = preserved + clip.standard_channels().count() - authored;
            if desired_len < raw_channels.len() {
                // 保存后也能撤销追加通道；原始索引（含未知通道）不移动。
                animation["channels"].as_array_mut()
                    .ok_or("动画通道列表无效")?.truncate(desired_len);
                changed = true;
            }
            // 删除前一片段会压紧文件数组。原先按编号显示的无名动作必须保留当前名称，
            // 否则本次追加的冲突检查和保存重开会把同一动作识别成两个名字。
            if clip.name != original.name || disk_index != Some(position)
                && Self::clip_display_name(&animation, position) != clip.name
            {
                animation["name"] = Value::String(clip.name.clone());
                changed = true;
            }
            let mut channel_indices = HashSet::new();
            let mut targets: HashSet<_> = raw_channels.iter().take(preserved).filter_map(|channel| {
                Some((usize::try_from(channel["target"]["node"].as_u64()?).ok()?, channel["target"]["path"].as_str()?))
            }).collect();
            for (position, channel) in clip.standard_channels().enumerate() {
                check_cancel(cancel)?;
                if !channel_indices.insert(channel.source_index) {
                    return Err("动画通道身份重复".into());
                }
                let previous = original
                    .channels
                    .binary_search_by_key(&channel.source_index, |candidate| candidate.source_index)
                    .ok().map(|i| &original.channels[i]);
                if channel.source_index < preserved {
                    if previous.is_none_or(|previous| previous.node != channel.node || previous.path != channel.path) {
                        return Err("原动画通道目标已改变".into());
                    }
                } else if position < authored || channel.source_index != preserved + position - authored
                    || !self.can_animate_node(channel.node) || !targets.insert((channel.node, channel.path.as_str()))
                {
                    return Err("新增动画通道的索引或目标无效".into());
                }
                if previous == Some(channel) {
                    continue;
                }
                let (input, output) = append_channel_accessors(self, &mut json, &mut output.bytes, channel, cancel)?;
                // 新轨道可复用刚撤销后的尾部索引；只有同一目标才带上原扩展字段。
                let old_channel = previous.filter(|previous| previous.node == channel.node && previous.path == channel.path)
                    .and_then(|_| raw_channels.get(channel.source_index));
                let mut sampler = if let Some(old_channel) = old_channel {
                    let sampler_index = old_channel["sampler"].as_u64().ok_or("原 sampler 索引无效")? as usize;
                    source_animation["samplers"][sampler_index].clone()
                } else {
                    json!({})
                };
                sampler["input"] = json!(input);
                sampler["output"] = json!(output);
                sampler["interpolation"] = json!(channel.interpolation);
                let samplers = animation["samplers"]
                    .as_array_mut()
                    .ok_or("动画 sampler 列表无效")?;
                let next_sampler = samplers.len();
                // 共享 sampler 不能原位改动：为当前已编辑 channel 追加独立 sampler。
                samplers.push(sampler);
                let channels = animation["channels"].as_array_mut().ok_or("动画通道列表无效")?;
                if old_channel.is_some() {
                    channels[channel.source_index]["sampler"] = json!(next_sampler);
                } else {
                    let encoded = json!({
                        "sampler": next_sampler, "target": {"node": channel.node, "path": channel.path},
                    });
                    if channel.source_index == channels.len() {
                        channels.push(encoded);
                    } else {
                        *channels.get_mut(channel.source_index).ok_or("新增动画通道索引无效")? = encoded;
                    }
                }
                changed = true;
            }
            animations.push(animation);
        }
        if self.source.original_clips.iter().any(|clip|
            !clip_indices.contains(&clip.source_index) && !self.removed_clips.contains(&clip.source_index))
        {
            return Err("原 GLB 的动画片段仅可通过删除操作移除".into());
        }
        if !changed { return Ok(self.source.structure.clone()); }
        if animations.is_empty() {
            json.as_object_mut().ok_or("动画 JSON 无效")?.remove("animations");
        } else {
            json["animations"] = Value::Array(animations);
        }
        check_cancel(cancel)?;
        let mut next = self.source.structure.as_ref().clone();
        next.adopt_output(json, output)?;
        // 带场景作者根的 GLB 必须走 SDK 的字节级配方核验，普通 GLB 留在内存中。
        if !materials_changed && self.source.structure.has_scene_marker()? {
            // 只能将动画与同一几何快照比较，不能把上一次已验证文件当作本次动作的网格源。
            let base = if self.has_deferred_geometry() {
                std::borrow::Cow::Owned(self.source.structure.encode_checked(cancel)?)
            } else { std::borrow::Cow::Borrowed(self.source.bytes.as_ref()) };
            if let Some(rebound) = feathrise_scene_content::rebind_scene_animation_geometry_hash(&base, &next.encode_checked(cancel)?)? {
                check_cancel(cancel)?;
                return Ok(self.from_frozen_bytes(rebound)?.source.structure.clone());
            }
        }
        Ok(Arc::new(next))
    }
}

fn encode_new_clip(document: &AnimationDocument, json: &mut Value, binary: &mut Vec<u8>, clip: &Clip,
    cancel: Option<&AtomicBool>) -> Result<Value, String> {
    if clip.standard_channels().next().is_none() {
        return Err("新动画至少需要一条通道".into());
    }
    let mut samplers = Vec::with_capacity(clip.channels.len());
    let mut channels = Vec::with_capacity(clip.channels.len());
    let mut targets = HashSet::new();
    for (index, channel) in clip.standard_channels().enumerate() {
        if channel.source_index != index
            || !targets.insert((channel.node, channel.path.as_str()))
            || json["nodes"].get(channel.node).is_none_or(|node| node.get("matrix").is_some())
        {
            return Err("新动画通道身份或目标节点无效".into());
        }
        let (input, output) = append_channel_accessors(document, json, binary, channel, cancel)?;
        samplers.push(json!({"input": input, "output": output, "interpolation": channel.interpolation}));
        channels.push(json!({"sampler": index, "target": {"node": channel.node, "path": channel.path}}));
    }
    Ok(json!({"name": clip.name, "samplers": samplers, "channels": channels}))
}

fn append_channel_accessors(
    document: &AnimationDocument, json: &mut Value, binary: &mut Vec<u8>, channel: &Channel,
    cancel: Option<&AtomicBool>,
) -> Result<(usize, usize), String> {
    check_cancel(cancel)?;
    channel.validate()?;
    if channel.node >= array(json, "nodes").len() {
        return Err("通道目标节点已不存在".into());
    }
    let output_dimensions = if channel.path == "weights" {
        let weights = document.morph_weights(channel.node).ok_or("通道目标节点没有有效的形态键")?;
        if channel.dimensions() != weights.len() {
            return Err("权重通道维度与网格形态键数量不一致".into());
        }
        // 权重关键帧在 glTF 中是按目标索引排列的 SCALAR，三次模式依次写入切入、值和切出。
        1
    } else {
        channel.dimensions()
    };
    let times: Vec<f32> = channel.keys.iter().map(|key| key.time).collect();
    let input = append_accessor_inner(json, binary, &times, 1, true, cancel)?;
    let mut values = Vec::new();
    for (index, key) in channel.keys.iter().enumerate() {
        if index % 4096 == 0 { check_cancel(cancel)?; }
        if channel.interpolation == "CUBICSPLINE" {
            values.extend_from_slice(&key.in_tangent);
        }
        // 旋转四元数必须在写回前归一化，避免运行时加载器拒绝整份资源。
        if channel.path == "rotation" {
            let length = key.value.iter().map(|value| value * value).sum::<f32>().sqrt();
            if (length - 1.0).abs() > 0.01 {
                return Err("旋转四元数长度必须为 1；请先归一化该关键帧".into());
            }
        }
        values.extend_from_slice(&key.value);
        if channel.interpolation == "CUBICSPLINE" {
            values.extend_from_slice(&key.out_tangent);
        }
    }
    let output = append_accessor_inner(json, binary, &values, output_dimensions, false, cancel)?;
    Ok((input, output))
}

pub(super) fn append_accessor(
    json: &mut Value,
    binary: &mut Vec<u8>,
    values: &[f32],
    dimensions: usize,
    time: bool,
) -> Result<usize, String> {
    append_accessor_inner(json, binary, values, dimensions, time, None)
}

/// 与普通访问器共用编码，允许后台网格事务在大数组复制时及时取消。
pub(super) fn append_accessor_cancellable(
    json: &mut Value, binary: &mut Vec<u8>, values: &[f32], dimensions: usize,
    time: bool, cancel: &AtomicBool,
) -> Result<usize, String> {
    append_accessor_inner(json, binary, values, dimensions, time, Some(cancel))
}

fn append_accessor_inner(
    json: &mut Value, binary: &mut Vec<u8>, values: &[f32], dimensions: usize,
    time: bool, cancel: Option<&AtomicBool>,
) -> Result<usize, String> {
    check_cancel(cancel)?;
    let padding = (4 - binary.len() % 4) % 4;
    let length = values.len().checked_mul(4).ok_or("动画 accessor 大小溢出")?;
    let remaining = padding.checked_add(length).ok_or("动画缓冲偏移溢出")?;
    binary.len().checked_add(remaining).and_then(|size| u32::try_from(size).ok())
        .ok_or("追加动画数据后 GLB 缓冲超过 4 GiB")?;
    binary.try_reserve(remaining).map_err(|_| "无法为动画 accessor 分配缓冲")?;
    let start = binary.len() + padding;
    binary.resize(start, 0);
    for block in values.chunks(4096) {
        check_cancel(cancel)?;
        for value in block { binary.extend_from_slice(&value.to_le_bytes()); }
    }
    if json.get("bufferViews").is_none() {
        json["bufferViews"] = json!([]);
    }
    let views = json["bufferViews"]
        .as_array_mut()
        .ok_or("bufferViews 不是数组")?;
    let view = views.len();
    views.push(json!({"buffer": 0, "byteOffset": start, "byteLength": length}));
    if json.get("accessors").is_none() {
        json["accessors"] = json!([]);
    }
    let accessors = json["accessors"]
        .as_array_mut()
        .ok_or("accessors 不是数组")?;
    let accessor = accessors.len();
    let mut value = json!({"bufferView": view, "componentType": 5126,
        "count": values.len() / dimensions,
        "type": match dimensions { 1 => "SCALAR", 2 => "VEC2", 3 => "VEC3", 4 => "VEC4", _ => return Err("不支持的通道维度".into()) }});
    if time {
        value["min"] = json!([values.first().copied().ok_or("关键帧列表为空")?]);
        value["max"] = json!([values.last().copied().ok_or("关键帧列表为空")?]);
    }
    accessors.push(value);
    Ok(accessor)
}

pub(super) fn encode_chunks(
    chunks: &[Chunk],
    json: &Value,
    binary: &[u8],
) -> Result<Vec<u8>, String> {
    encode_parts(chunks, json, std::iter::once(binary), None)
}

/// serde 会分多次写出目录。单个内嵌 URI 也可能很大，按与 BIN 相同的粒度响应取消。
struct JsonOutput<'a> {
    bytes: Vec<u8>,
    cancel: Option<&'a AtomicBool>,
}

impl std::io::Write for JsonOutput<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        check_cancel(self.cancel).map_err(std::io::Error::other)?;
        let len = bytes.len().min(1024 * 1024);
        self.bytes.extend_from_slice(&bytes[..len]);
        Ok(len)
    }

    fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
}

/// 保存时直接把冻结前缀和各个几何块写入同一 BIN，避免先分配一份临时的整模缓冲。
pub(super) fn encode_parts<'a>(
    chunks: &[Chunk], json: &Value, parts: impl Iterator<Item = &'a [u8]> + Clone, cancel: Option<&AtomicBool>,
) -> Result<Vec<u8>, String> {
    check_cancel(cancel)?;
    #[cfg(test)]
    ENCODED_GLB_COUNT.with(|count| count.set(count.get() + 1));
    let mut writer = JsonOutput { bytes: Vec::new(), cancel };
    serde_json::to_writer(&mut writer, json).map_err(|error| format!("动画 JSON 编码失败：{error}"))?;
    let mut json_bytes = writer.bytes;
    while json_bytes.len() % 4 != 0 {
        json_bytes.push(b' ');
    }
    let mut output = Vec::new();
    output.extend_from_slice(b"glTF");
    output.extend_from_slice(&2u32.to_le_bytes());
    output.extend_from_slice(&0u32.to_le_bytes());
    let needs_bin_chunk = parts.clone().any(|part| !part.is_empty())
        && !chunks.iter().any(|chunk| chunk.kind == BIN_CHUNK);
    for chunk in chunks {
        if chunk.kind == BIN_CHUNK {
            write_chunk(&mut output, BIN_CHUNK, parts.clone(), cancel)?;
            continue;
        }
        let bytes = if chunk.kind == JSON_CHUNK { json_bytes.as_slice() } else { &chunk.bytes };
        write_chunk(&mut output, chunk.kind, std::iter::once(bytes), cancel)?;
        if needs_bin_chunk && chunk.kind == JSON_CHUNK {
            // 只有骨架的 GLB 可在创建首个动作时添加紧随 JSON 的 BIN。
            write_chunk(&mut output, BIN_CHUNK, parts.clone(), cancel)?;
        }
    }
    check_cancel(cancel)?;
    let length = u32::try_from(output.len()).map_err(|_| "GLB 文件超过 4 GiB")?;
    output[8..12].copy_from_slice(&length.to_le_bytes());
    Ok(output)
}

fn write_chunk<'a>(output: &mut Vec<u8>, kind: u32,
    bytes: impl Iterator<Item = &'a [u8]> + Clone, cancel: Option<&AtomicBool>) -> Result<(), String> {
    check_cancel(cancel)?;
    let length = bytes.clone().try_fold(0usize, |size, part| {
        check_cancel(cancel)?;
        size.checked_add(part.len()).ok_or_else(|| "GLB 数据块超过 4 GiB".to_string())
    })?;
    let padded_length = length
        .checked_add(3)
        .map(|length| length / 4 * 4)
        .and_then(|length| u32::try_from(length).ok())
        .ok_or("GLB 数据块超过 4 GiB")?;
    output.try_reserve_exact(padded_length as usize + 8).map_err(|_| "无法分配 GLB 输出缓冲")?;
    output.extend_from_slice(&padded_length.to_le_bytes());
    output.extend_from_slice(&kind.to_le_bytes());
    #[cfg(test)]
    if kind == BIN_CHUNK && cancel.is_some() { cancel_during_geometry_write(); }
    for block in bytes.flat_map(|part| part.chunks(1024 * 1024)) {
        check_cancel(cancel)?;
        output.extend_from_slice(block);
    }
    while output.len() % 4 != 0 {
        output.push(0);
    }
    Ok(())
}
