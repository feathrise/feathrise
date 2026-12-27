//! 时间轴的关键帧事务。场景和 GLB 只负责寻址、原生数据适配及提交历史。

use super::Keyframe;
use crate::types::KeySelection;

mod tools;
pub use tools::{KeyBatch, TimeRange, rotation_error_degrees};

/// 搬运整枚键，只改时间。值、四元数符号、切线与场景投影由各自的载体保留。
pub trait TimedKey: Clone {
    fn time(&self) -> f32;
    fn set_time(&mut self, time: f32);
}

impl TimedKey for Keyframe {
    fn time(&self) -> f32 { self.time }
    fn set_time(&mut self, time: f32) { self.time = time; }
}

pub enum Change<'a, T> {
    Move(&'a KeySelection, f32),
    SetTime(&'a KeySelection, f32),
    Delete(&'a KeySelection),
    Paste { keys: &'a [T], origin: f32, at: f32 },
}

/// 先用时间筛选，再提取完整数据，避免复制未选中的原生曲线。
pub fn copy<T>(row: usize, selection: &KeySelection, times: impl Iterator<Item = f32>, key: impl Fn(usize) -> T) -> Vec<T> {
    times.enumerate().filter(|&(_, time)| selection.contains(row, time)).map(|(i, _)| key(i)).collect()
}

/// 多对象、多通道共用同一个剪贴板原点，粘贴时保留彼此间的时间差。
pub fn origin<'a, T: TimedKey + 'a>(rows: impl Iterator<Item = &'a Vec<T>>) -> Result<f32, String> {
    rows.filter_map(|keys| keys.first().map(TimedKey::time)).reduce(f32::min).ok_or_else(|| "请先选择关键帧".into())
}

fn check_time(time: f32, end: Option<f32>) -> Result<(), String> {
    if !time.is_finite() || time < 0.0 { return Err("关键帧时间必须为非负有限数".into()); }
    if end.is_some_and(|end| time > end) { return Err("关键帧时间超出片段结束帧".into()); }
    Ok(())
}

/// 数字框直接写绝对时间，靠近零帧时不能先算差值再加回。冲突时原通道保持完整。
pub(super) fn move_key<T: TimedKey>(keys: &mut [T], index: usize, time: f32, end: Option<f32>) -> Result<usize, String> {
    let current = keys.get(index).ok_or("关键帧已不存在")?.time();
    check_time(time, end)?;
    if current == time { return Ok(index); }
    let next = keys.partition_point(|k| k.time() < time);
    if keys.get(next).is_some_and(|k| k.time() == time) { return Err("目标位置已有关键帧".into()); }
    let next = next - usize::from(next > index);
    keys[index].set_time(time);
    if next < index { keys[next..=index].rotate_right(1); }
    else if next > index { keys[index..=next].rotate_left(1); }
    Ok(next)
}

/// 仅修改后台事务的候选通道。任一通道失败时，调用方丢弃整个候选和新选区。
/// 场景传入明确的结束帧，原生动作允许随键延长。
pub fn apply<T: TimedKey>(keys: &mut Vec<T>, row: usize, change: Change<'_, T>, end: Option<f32>,
    selected: &mut KeySelection) -> Result<bool, String> {
    let added = match change {
        Change::Delete(selection) => {
            let count = keys.len();
            keys.retain(|key| !selection.contains(row, key.time()));
            return Ok(count != keys.len());
        }
        Change::SetTime(selection, time) => {
            let mut indices = keys.iter().enumerate().filter(|(_, k)| selection.contains(row, k.time()));
            let Some((index, _)) = indices.next() else { return Ok(false); };
            if indices.next().is_some() { return Err("请选择单个关键帧修改时间".into()); }
            move_key(keys, index, time, end)?;
            selected.0.push((row, time, time));
            return Ok(true);
        }
        Change::Move(selection, delta) => {
            let (mut moved, rest): (Vec<_>, _) = std::mem::take(keys).into_iter()
                .partition(|k| selection.contains(row, k.time()));
            *keys = rest;
            for key in &mut moved { key.set_time(key.time() + delta); }
            moved
        }
        Change::Paste { keys, origin, at } => {
            let mut pasted = keys.to_vec();
            for key in &mut pasted { key.set_time(key.time() - origin + at); }
            pasted
        }
    };
    if added.is_empty() { return Ok(false); }
    for key in &added { check_time(key.time(), end)?; }
    merge(keys, added, selected, row)?;
    Ok(true)
}

/// 两列键已各自有序。按实际秒值精确判重，穿过的静止键必须截断新选区。
fn merge<T: TimedKey>(target: &mut Vec<T>, added: Vec<T>, selected: &mut KeySelection, row: usize) -> Result<(), String> {
    let mut old = std::mem::take(target).into_iter().peekable();
    let mut added = added.into_iter().peekable();
    target.reserve(old.len() + added.len());
    let mut run = None;
    while old.peek().is_some() || added.peek().is_some() {
        let take_new = match (old.peek(), added.peek()) {
            (Some(a), Some(b)) => {
                if a.time() == b.time() { return Err("目标位置已有关键帧".into()); }
                b.time() < a.time()
            }
            (_, Some(_)) => true,
            _ => false,
        };
        if take_new {
            let key = added.next().unwrap();
            if target.last().is_some_and(|last| last.time() >= key.time()) { return Err("所选键在目标帧发生重叠".into()); }
            run.get_or_insert(key.time());
            target.push(key);
        } else {
            if let Some(start) = run.take() { selected.0.push((row, start, target.last().unwrap().time())); }
            target.push(old.next().unwrap());
        }
    }
    if let Some(start) = run { selected.0.push((row, start, target.last().unwrap().time())); }
    Ok(())
}
