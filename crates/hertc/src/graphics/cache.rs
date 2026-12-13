//! VT 图像数据缓存：按 `(pane, image_id, image_generation)` 保留解码后的像素，
//! 超限时丢弃最久未用且当前不在任何 pane 可见 placement 里的条目。

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use hc_vt::kitty::{ImageData, ImageFormat};

/// 图像数据缓存上限：32 MiB。
pub(crate) const IMAGE_CACHE_LIMIT: usize = 32 * 1024 * 1024;

/// 一张图像的传输签名：内容不变时避免重传。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ImageSignature {
    format: ImageFormat,
    width: u32,
    height: u32,
    len: usize,
    hash: u64,
}

pub(crate) fn signature(data: &ImageData) -> ImageSignature {
    let mut hasher = DefaultHasher::new();
    data.bytes.hash(&mut hasher);
    ImageSignature {
        format: data.format,
        width: data.width,
        height: data.height,
        len: data.bytes.len(),
        hash: hasher.finish(),
    }
}

struct CachedImage {
    data: Arc<ImageData>,
    last_used: u64,
}

/// 图像缓存。键包含 VT 的 generation，图像内容变化由新键体现。
#[derive(Default)]
pub(crate) struct ImageCache {
    entries: BTreeMap<(String, u32, u64), CachedImage>,
    bytes: usize,
    tick: u64,
}

impl ImageCache {
    pub fn get(&mut self, pane: &str, image_id: u32, generation: u64) -> Option<Arc<ImageData>> {
        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;
        let entry = self.entries.get_mut(&(pane.to_owned(), image_id, generation))?;
        entry.last_used = tick;
        Some(Arc::clone(&entry.data))
    }

    pub fn insert(&mut self, pane: &str, image_id: u32, generation: u64, data: Arc<ImageData>) {
        self.tick = self.tick.wrapping_add(1);
        let size = data.bytes.len();
        if let Some(previous) = self.entries.insert(
            (pane.to_owned(), image_id, generation),
            CachedImage {
                data,
                last_used: self.tick,
            },
        ) {
            self.bytes = self.bytes.saturating_sub(previous.data.bytes.len());
        }
        self.bytes = self.bytes.saturating_add(size);
    }

    /// 每帧把可见图像标记为最近使用；不可见条目保留原来的使用时刻。
    pub fn touch_visible(&mut self, visible: &HashSet<(&str, u32)>) {
        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;
        for ((pane, image_id, _), entry) in &mut self.entries {
            if visible.contains(&(pane.as_str(), *image_id)) {
                entry.last_used = tick;
            }
        }
    }

    /// 丢弃最久未用的不可见条目，返回最后一条丢弃提示。
    pub fn evict(&mut self, visible: &HashSet<(&str, u32)>) -> Option<String> {
        let mut note = None;
        while self.bytes > IMAGE_CACHE_LIMIT {
            let candidate = self
                .entries
                .iter()
                .filter(|((pane, image_id, _), _)| !visible.contains(&(pane.as_str(), *image_id)))
                .min_by_key(|(key, entry)| (entry.last_used, *key))
                .map(|(key, _)| key.clone());
            let Some(key) = candidate else {
                break;
            };
            if let Some(entry) = self.entries.remove(&key) {
                self.bytes = self.bytes.saturating_sub(entry.data.bytes.len());
                note = Some(format!("图像缓存超出 32 MiB，丢弃图像 {}", key.1));
            }
        }
        note
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }
}
