//! 图形帧层：把每个 pane 的 kitty placement 换算成屏幕片段，与上一帧
//! 的 host placement 对齐，只产出必要的传输、放置与删除操作。
//!
//! 输入只有 pane 的内容区矩形、视口行数、滚动偏移、VT generation、可选
//! 的 placement 快照与按需读图回调；输出是不含终端状态的操作列表。
//! 坐标与裁剪在 `geometry`，图像缓存上限在 `cache`，编码在 `encode`。

mod cache;
mod encode;
pub(crate) mod geometry;

use std::collections::{BTreeMap, HashSet};

use hc_vt::kitty::{ImageData, ImageFormat, KittyError, Placement, SourceRect};
use std::sync::Arc;

use crate::workspace::model::Rect;

pub use encode::encode;

use cache::{ImageCache, ImageSignature, signature};
use geometry::CellRect;

/// 一个 placement 最多切成多少块可见片段，超出截断。
const MAX_FRAGMENTS: usize = 64;

/// host 图像 id 的起点，避免与 VT 的 image id 混淆。
const HOST_IMAGE_ID_BASE: u32 = 1_000_000;

/// 一帧里一个可见 pane 的输入。
pub struct PaneView<'a> {
    /// pane 标识，跨帧稳定。
    pub pane: &'a str,
    /// 内容区屏幕矩形，左上为文本原点（gutter 已排除）。
    pub rect: Rect,
    /// 内容区可见行数。
    pub viewport_rows: u16,
    /// 距底部行数；0 表示贴底。
    pub scroll_offset: usize,
    /// VT 的 placement generation。
    pub generation: u64,
    /// 可用的 placement 快照；`None` 时沿用绘制端已保存的内容。
    pub placements: Option<&'a [Placement]>,
    /// 按需读取图像数据。
    pub image: &'a dyn Fn(u32) -> Result<ImageData, KittyError>,
    /// 只读图像自身的 generation，不复制像素。
    pub image_generation: &'a dyn Fn(u32) -> Result<u64, KittyError>,
}

/// 屏幕绝对遮挡矩形（侧栏、tab bar、状态行、模式条、toast、浮层）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Occluder {
    pub rect: Rect,
}

/// 一个已经放置在 host 终端上的片段，跨帧由
/// `(vt image_id, vt placement_id, 片段序号)` 稳定对应。
#[derive(Debug, Clone)]
pub struct HostPlacement {
    host_image: u32,
    placement_id: u32,
    image_generation: u64,
    signature: Option<ImageSignature>,
    at: (u16, u16),
    columns: u32,
    rows: u32,
    pixel_offset: (u32, u32),
    source: SourceRect,
    z_index: i32,
}

/// 一帧要写出的图形操作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphicsOp {
    Transmit {
        image_id: u32,
        format: ImageFormat,
        width: u32,
        height: u32,
        bytes: Vec<u8>,
    },
    Place {
        image_id: u32,
        placement_id: u32,
        at: (u16, u16),
        columns: u32,
        rows: u32,
        pixel_offset: (u32, u32),
        source: SourceRect,
        z_index: i32,
    },
    Delete {
        image_id: u32,
    },
    Clear,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Geometry {
    rect: Rect,
    viewport_rows: u16,
    scroll_offset: usize,
}

#[derive(Default)]
struct PaneState {
    initialized: bool,
    applied: bool,
    generation: u64,
    geometry: Option<Geometry>,
    occluders: Vec<Rect>,
    logical: Vec<Placement>,
    hosts: BTreeMap<(u32, u32, u32), HostPlacement>,
}

struct PlannedFragment {
    key: (u32, u32, u32),
    vt_image: u32,
    at: (u16, u16),
    columns: u32,
    rows: u32,
    pixel_offset: (u32, u32),
    source: SourceRect,
    z_index: i32,
}

/// 每 pane 的 host placement 状态、图像缓存与最近一条提示。
pub struct Graphics {
    panes: BTreeMap<String, PaneState>,
    cache: ImageCache,
    next_host_image: u32,
    note: Option<String>,
}

impl Default for Graphics {
    fn default() -> Self {
        Self::new()
    }
}

impl Graphics {
    pub fn new() -> Self {
        Self {
            panes: BTreeMap::new(),
            cache: ImageCache::default(),
            next_host_image: HOST_IMAGE_ID_BASE,
            note: None,
        }
    }

    /// 计算本帧的图形操作。没有变化时返回空表且不读图。
    pub fn frame(&mut self, panes: &[PaneView<'_>], occluders: &[Occluder]) -> Vec<GraphicsOp> {
        self.frame_with_popup(panes, occluders, None)
    }

    /// popup 只受其上层表面遮挡，其外框仍遮挡下方 pane。
    pub fn frame_with_popup(
        &mut self,
        panes: &[PaneView<'_>],
        occluders: &[Occluder],
        popup: Option<(&str, &[Occluder])>,
    ) -> Vec<GraphicsOp> {
        let mut ops = Vec::new();
        let mut seen = HashSet::new();
        let mut visible_images = HashSet::new();
        let occluder_rects: Vec<Rect> = occluders.iter().map(|item| item.rect).collect();
        let popup = popup.map(|(pane, covers)| {
            (pane, covers.iter().map(|item| item.rect).collect::<Vec<_>>())
        });

        for view in panes {
            seen.insert(view.pane.to_string());
            let covers = popup.as_ref().filter(|(pane, _)| *pane == view.pane)
                .map_or(&occluder_rects, |(_, covers)| covers);
            self.frame_pane(view, covers, &mut ops, &mut visible_images);
        }

        let gone: Vec<String> = self
            .panes
            .keys()
            .filter(|pane| !seen.contains(*pane))
            .cloned()
            .collect();
        for pane in gone {
            if let Some(state) = self.panes.remove(&pane) {
                for host in state.hosts.values() {
                    ops.push(GraphicsOp::Delete {
                        image_id: host.host_image,
                    });
                }
            }
        }

        self.cache.touch_visible(&visible_images);
        if let Some(note) = self.cache.evict(&visible_images) {
            self.note = Some(note);
        }
        ops
    }

    /// 取走最近一条提示；没有时返回 `None`。
    pub fn take_note(&mut self) -> Option<String> {
        self.note.take()
    }

    /// 退出、断线或切到不呈现图形时全清并重置 pane 与缓存状态。
    pub fn clear(&mut self) -> Vec<GraphicsOp> {
        self.panes.clear();
        self.cache.clear();
        self.note = None;
        vec![GraphicsOp::Clear]
    }

    fn frame_pane<'a>(
        &mut self,
        view: &PaneView<'a>,
        occluders: &[Rect],
        ops: &mut Vec<GraphicsOp>,
        visible_images: &mut HashSet<(&'a str, u32)>,
    ) {
        let pane = view.pane.to_string();
        let mut state = self.panes.remove(&pane).unwrap_or_default();
        let provided = view.placements.is_some();

        let check_images = provided && (!state.applied || state.generation != view.generation);
        let moved = view.placements.is_some_and(|list| list != state.logical);
        if let Some(list) = view.placements.filter(|_| moved) {
            state.logical = list.to_vec();
        }

        for placement in &state.logical {
            if !placement.is_virtual && placement.viewport_pos.is_some() {
                visible_images.insert((view.pane, placement.image_id));
            }
        }

        let geometry = Geometry {
            rect: view.rect,
            viewport_rows: view.viewport_rows,
            scroll_offset: view.scroll_offset,
        };

        if !state.initialized {
            state.initialized = true;
            state.generation = view.generation;
            state.geometry = Some(geometry);
            state.occluders = occluders.to_vec();
            if provided {
                self.apply_plan(view, geometry, occluders, &mut state, true, ops);
                state.applied = true;
            }
            self.panes.insert(pane, state);
            return;
        }

        let same_geometry = state.geometry == Some(geometry);
        let same_occluders = state.occluders == occluders;
        if !check_images && !moved && same_geometry && same_occluders {
            self.panes.insert(pane, state);
            return;
        }

        self.apply_plan(view, geometry, occluders, &mut state, check_images, ops);
        state.geometry = Some(geometry);
        state.occluders = occluders.to_vec();
        if provided {
            state.generation = view.generation;
            state.applied = true;
        }
        self.panes.insert(pane, state);
    }

    fn apply_plan(
        &mut self,
        view: &PaneView<'_>,
        geometry: Geometry,
        occluders: &[Rect],
        state: &mut PaneState,
        check_images: bool,
        ops: &mut Vec<GraphicsOp>,
    ) {
        let plans = plan_fragments(geometry, occluders, &state.logical);

        let desired: HashSet<(u32, u32, u32)> = plans.iter().map(|plan| plan.key).collect();
        let mut deletes = Vec::new();
        let stale: Vec<(u32, u32, u32)> = state
            .hosts
            .keys()
            .filter(|key| !desired.contains(*key))
            .copied()
            .collect();
        for key in stale {
            if let Some(host) = state.hosts.remove(&key) {
                deletes.push(GraphicsOp::Delete {
                    image_id: host.host_image,
                });
            }
        }

        let mut transmits = Vec::new();
        let mut places = Vec::new();
        for plan in &plans {
            if let Some(host) = state.hosts.get_mut(&plan.key) {
                let mut repaint = false;
                if check_images
                    && let Some(current) = self.current_image_generation(view, plan.vt_image)
                    && host.image_generation != current
                    && let Some((generation, signature, data)) =
                        self.image_for(view.pane, plan.vt_image, current, view.image)
                {
                    if host.signature != Some(signature) {
                        // 图像内容变化：先删掉旧图像再传新数据，确保终端刷新显示。
                        transmits.push(GraphicsOp::Delete {
                            image_id: host.host_image,
                        });
                        transmits.push(transmit_op(host.host_image, &data));
                        repaint = true;
                    }
                    host.signature = Some(signature);
                    host.image_generation = generation;
                }
                if repaint || placement_changed(host, plan) {
                    places.push(place_op(host.host_image, host.placement_id, plan));
                }
                host.at = plan.at;
                host.columns = plan.columns;
                host.rows = plan.rows;
                host.pixel_offset = plan.pixel_offset;
                host.source = plan.source;
                host.z_index = plan.z_index;
            } else if let Some(current) = self.current_image_generation(view, plan.vt_image)
                && let Some((generation, signature, data)) =
                    self.image_for(view.pane, plan.vt_image, current, view.image)
            {
                let host_image = self.alloc_host_image();
                transmits.push(transmit_op(host_image, &data));
                let placement_id = 1;
                places.push(place_op(host_image, placement_id, plan));
                state.hosts.insert(
                    plan.key,
                    HostPlacement {
                        host_image,
                        placement_id,
                        image_generation: generation,
                        signature: Some(signature),
                        at: plan.at,
                        columns: plan.columns,
                        rows: plan.rows,
                        pixel_offset: plan.pixel_offset,
                        source: plan.source,
                        z_index: plan.z_index,
                    },
                );
            }
        }

        ops.extend(deletes);
        ops.extend(transmits);
        ops.extend(places);
    }

    fn current_image_generation(&mut self, view: &PaneView<'_>, image_id: u32) -> Option<u64> {
        match (view.image_generation)(image_id) {
            Ok(generation) => Some(generation),
            Err(error) => {
                self.note = Some(format!("读取图像 {image_id} 的 generation 失败: {error}"));
                None
            }
        }
    }

    fn image_for(
        &mut self,
        pane: &str,
        image_id: u32,
        image_generation: u64,
        load: &dyn Fn(u32) -> Result<ImageData, KittyError>,
    ) -> Option<(u64, ImageSignature, Arc<ImageData>)> {
        if let Some(data) = self.cache.get(pane, image_id, image_generation) {
            return Some((image_generation, signature(&data), data));
        }
        let data = match load(image_id) {
            Ok(data) => data,
            Err(error) => {
                self.note = Some(format!("读取图像 {image_id} 失败: {error}"));
                return None;
            }
        };
        if data.format == ImageFormat::Png {
            self.note = Some(format!("图像 {image_id} 的 PNG 格式未解码"));
            return None;
        }
        if data.bytes.is_empty() {
            self.note = Some(format!("图像 {image_id} 没有像素数据"));
            return None;
        }
        let generation = data.generation;
        let data = Arc::new(data);
        let signature = signature(&data);
        self.cache.insert(pane, image_id, generation, Arc::clone(&data));
        Some((generation, signature, data))
    }

    fn alloc_host_image(&mut self) -> u32 {
        let id = self.next_host_image;
        self.next_host_image = self.next_host_image.wrapping_add(1);
        if self.next_host_image == 0 {
            self.next_host_image = HOST_IMAGE_ID_BASE;
        }
        id
    }
}

fn plan_fragments(
    geometry: Geometry,
    occluders: &[Rect],
    placements: &[Placement],
) -> Vec<PlannedFragment> {
    let occluders: Vec<CellRect> = occluders
        .iter()
        .map(|rect| geometry::cell_rect(*rect))
        .filter(|rect| rect.w > 0 && rect.h > 0)
        .collect();
    let mut plans = Vec::new();
    for placement in placements {
        let Some(full) = geometry::full_rect(geometry.rect, geometry.scroll_offset, placement)
        else {
            continue;
        };
        let Some(visible) = geometry::clip_to(full, geometry.rect) else {
            continue;
        };
        let fragments = visible_fragments(visible, &occluders);
        for (index, fragment) in fragments.into_iter().enumerate() {
            let source = geometry::fragment_source(full, fragment, placement.source);
            if source.width == 0 || source.height == 0 {
                continue;
            }
            let (at, (columns, rows)) = (
                geometry::screen_origin(fragment),
                geometry::screen_size(fragment),
            );
            plans.push(PlannedFragment {
                key: (placement.image_id, placement.placement_id, index as u32),
                vt_image: placement.image_id,
                at,
                columns,
                rows,
                pixel_offset: geometry::fragment_pixel_offset(
                    full,
                    fragment,
                    placement.x_offset,
                    placement.y_offset,
                ),
                source,
                z_index: placement.z_index,
            });
        }
    }
    plans
}

fn visible_fragments(visible: CellRect, occluders: &[CellRect]) -> Vec<CellRect> {
    let mut fragments = vec![visible];
    for occluder in occluders {
        let mut next = Vec::new();
        for fragment in &fragments {
            next.extend(geometry::subtract(*fragment, *occluder));
        }
        if next.len() > MAX_FRAGMENTS {
            next.truncate(MAX_FRAGMENTS);
        }
        fragments = next;
        if fragments.is_empty() {
            break;
        }
    }
    fragments.sort_by_key(|fragment| (fragment.y, fragment.x));
    fragments
}

fn placement_changed(host: &HostPlacement, plan: &PlannedFragment) -> bool {
    host.at != plan.at
        || host.columns != plan.columns
        || host.rows != plan.rows
        || host.pixel_offset != plan.pixel_offset
        || host.source != plan.source
        || host.z_index != plan.z_index
}

fn transmit_op(image_id: u32, data: &ImageData) -> GraphicsOp {
    GraphicsOp::Transmit {
        image_id,
        format: data.format,
        width: data.width,
        height: data.height,
        bytes: data.bytes.clone(),
    }
}

fn place_op(image_id: u32, placement_id: u32, plan: &PlannedFragment) -> GraphicsOp {
    GraphicsOp::Place {
        image_id,
        placement_id,
        at: plan.at,
        columns: plan.columns,
        rows: plan.rows,
        pixel_offset: plan.pixel_offset,
        source: plan.source,
        z_index: plan.z_index,
    }
}
