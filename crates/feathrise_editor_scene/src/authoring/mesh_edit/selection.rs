//! 随拓扑增长的点、边、面选区；快照共享未改动的位集，取消与后台预览使用同一份选择。

use std::sync::Arc;

/// 计数随选区快照一起复制和撤销，避免工具栏、检查器、状态栏各自逐帧扫描整个位集。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct MeshSelection(Arc<Vec<u64>>, usize);

impl MeshSelection {
    /// 等待票据只需判断共享选区是否换代，不在交互帧逐位比较大选区。
    pub(super) fn same_snapshot(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub(super) fn single(index: usize) -> Self {
        let mut selection = Self::default();
        selection.insert(index);
        selection
    }

    pub(super) fn all(count: usize) -> Self {
        let mut words = vec![u64::MAX; count / 64];
        if count % 64 != 0 {
            words.push((1u64 << (count % 64)) - 1);
        }
        Self(Arc::new(words), count)
    }

    pub(super) fn contains(&self, index: usize) -> bool {
        self.0.get(index / 64).is_some_and(|word| word & (1u64 << (index % 64)) != 0)
    }

    pub(super) fn insert(&mut self, index: usize) {
        let words = Arc::make_mut(&mut self.0);
        let word = index / 64;
        if words.len() <= word {
            words.resize(word + 1, 0);
        }
        let bit = 1u64 << (index % 64);
        if words[word] & bit == 0 {
            words[word] |= bit;
            self.1 += 1;
        }
    }

    pub(super) fn remove(&mut self, index: usize) {
        if self.contains(index) {
            let words = Arc::make_mut(&mut self.0);
            words[index / 64] &= !(1u64 << (index % 64));
            self.1 -= 1;
            trim(words);
        }
    }

    pub(super) fn toggle(&mut self, index: usize) {
        if self.contains(index) {
            self.remove(index);
        } else {
            self.insert(index);
        }
    }

    pub(super) fn union_with(&mut self, other: &Self) {
        let words = Arc::make_mut(&mut self.0);
        if words.len() < other.0.len() {
            words.resize(other.0.len(), 0);
        }
        for (word, rhs) in words.iter_mut().zip(other.0.iter()) {
            self.1 += (!*word & rhs).count_ones() as usize;
            *word |= rhs;
        }
    }

    pub(super) fn subtract(&mut self, other: &Self) {
        let words = Arc::make_mut(&mut self.0);
        for (word, rhs) in words.iter_mut().zip(other.0.iter()) {
            self.1 -= (*word & rhs).count_ones() as usize;
            *word &= !rhs;
        }
        trim(words);
    }

    pub(super) fn len(&self) -> usize {
        self.1
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn same_storage(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().copied().enumerate().flat_map(|(index, mut word)| {
            std::iter::from_fn(move || {
                if word == 0 {
                    return None;
                }
                let next = word.trailing_zeros() as usize;
                word &= word - 1;
                Some(index * 64 + next)
            })
        })
    }
}

impl FromIterator<usize> for MeshSelection {
    fn from_iter<T: IntoIterator<Item = usize>>(indices: T) -> Self {
        let mut selection = Self::default();
        for index in indices {
            selection.insert(index);
        }
        selection
    }
}

#[cfg(any(test, feature = "validation"))]
impl From<u128> for MeshSelection {
    fn from(mask: u128) -> Self {
        let mut words = vec![mask as u64, (mask >> 64) as u64];
        trim(&mut words);
        Self(Arc::new(words), mask.count_ones() as usize)
    }
}

#[cfg(test)]
impl PartialEq<u128> for MeshSelection {
    fn eq(&self, mask: &u128) -> bool {
        self == &Self::from(*mask)
    }
}

fn trim(words: &mut Vec<u64>) {
    while words.last() == Some(&0) {
        words.pop();
    }
}

#[test]
fn count_follows_word_boundaries_and_shared_snapshots() {
    let original = MeshSelection::all(65);
    let mut selected = original.clone();
    selected.insert(64);
    selected.toggle(63);
    selected.toggle(129);
    assert_eq!(selected.len(), 65);
    let group = [0, 64, 127, 129, 130, 130].into_iter().collect();
    selected.union_with(&group);
    assert_eq!(selected.len(), 67);
    selected.subtract(&group);
    assert_eq!(selected.len(), 62);
    assert_eq!(selected.len(), selected.iter().count());
    assert_eq!(original.len(), 65);
    selected.subtract(&original);
    assert!(selected.is_empty());
    assert_eq!(selected.len(), 0);
    assert_eq!(MeshSelection::from(1_u128 << 127).len(), 1);
}
