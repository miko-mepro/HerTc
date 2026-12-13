//! 按视口坐标读取 OSC 8 URI 或软换行连接的文本。

use std::ops::Range;
use std::ptr;

use crate::ffi;
use crate::screen_text::{
    KITTY_UNICODE_PLACEHOLDER, grid_ref_graphemes, grid_ref_wide, grid_ref_wrap_state, ok,
    screen_point,
};
use crate::{Error, Vt, Wide};

/// 与上游 `viewport_link_selection` 的读取上限一致。
const LINK_CELL_LIMIT: usize = 8192;

/// 链接 URI 与它占用的可见单元格。
#[derive(Debug, PartialEq, Eq)]
pub struct Link {
    pub uri: String,
    pub regions: Vec<LinkRegion>,
}

/// 视口相对坐标，起止列均包含在范围内。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkRegion {
    pub row: u16,
    pub start_col: u16,
    pub end_col: u16,
}

impl Vt {
    /// 从当前视口读取链接。`resolve_text` 接收完整的非空白文本及命中格的字节偏移。
    pub fn viewport_link(
        &self,
        col: u16,
        row: u16,
        resolve_text: impl FnOnce(&str, usize) -> Option<Range<usize>>,
    ) -> Result<Option<Link>, Error> {
        let (cols, rows) = self.size()?;
        if col >= cols || row >= rows {
            return Ok(None);
        }

        let mut grid = self.grid_ref(ffi::Point {
            tag: ffi::POINT_TAG_VIEWPORT,
            value: ffi::PointValue {
                coordinate: ffi::PointCoordinate {
                    x: col,
                    y: row.into(),
                },
            },
        })?;
        if grid_ref_wide(&grid)? == Wide::SpacerTail {
            let Some(head) = col.checked_sub(1) else {
                return Ok(None);
            };
            grid.x = head;
        }
        if grid_ref_wide(&grid)? == Wide::SpacerHead {
            return Ok(None);
        }
        let mut point = ffi::PointCoordinate::default();
        // grid 由同一终端取得，转换期间只读。
        unsafe {
            ok(ffi::ghostty_terminal_point_from_grid_ref(
                self.raw,
                &grid,
                ffi::POINT_TAG_SCREEN,
                &mut point,
            ))?;
        }
        let absolute_row = point.y as usize;
        let viewport_start = absolute_row
            .checked_sub(usize::from(row))
            .ok_or(Error::Ghostty(ffi::INVALID_VALUE))?;
        let viewport = viewport_start..viewport_start + usize::from(rows);
        let anchor = GridCell {
            vt: self,
            grid,
            row: absolute_row,
            cols,
        };

        if let Some(uri) = hyperlink_uri(&grid)? {
            let Some((cells, _)) = collect_cells(anchor, (), &viewport, false, |cell| {
                Ok((hyperlink_uri(&cell.grid)?.as_deref() == Some(uri.as_slice())).then_some(()))
            })?
            else {
                return Ok(None);
            };
            let regions = visible_regions(cells.into_iter().map(|(cell, ())| cell), &viewport)?;
            let uri = String::from_utf8(uri).map_err(|_| Error::InvalidHyperlinkUri)?;
            return Ok(Some(Link { uri, regions }));
        }

        let Some(text) = cell_text(&anchor)? else {
            return Ok(None);
        };
        let screen = 0..self.total_rows()?;
        let Some((cells, clicked)) = collect_cells(anchor, text, &screen, true, cell_text)? else {
            return Ok(None);
        };
        let mut text = String::new();
        let mut clicked_byte = 0;
        for (index, (_, grapheme)) in cells.iter().enumerate() {
            if index == clicked {
                clicked_byte = text.len();
            }
            text.push_str(grapheme);
        }
        let Some(range) =
            resolve_text(&text, clicked_byte).filter(|range| range.contains(&clicked_byte))
        else {
            return Ok(None);
        };
        let Some(uri) = text.get(range.clone()) else {
            return Ok(None);
        };
        let mut byte = 0;
        let matching = cells.into_iter().filter_map(|(cell, grapheme)| {
            let start = byte;
            byte += grapheme.len();
            (start < range.end && byte > range.start).then_some(cell)
        });
        Ok(Some(Link {
            uri: uri.to_owned(),
            regions: visible_regions(matching, &viewport)?,
        }))
    }
}

/// GridRef 在一次读取期间可沿当前行移动，跨行时重新向 Ghostty 取引用。
#[derive(Clone, Copy)]
struct GridCell<'a> {
    vt: &'a Vt,
    grid: ffi::GridRef,
    row: usize,
    cols: u16,
}

impl GridCell<'_> {
    fn advance(
        &mut self,
        backwards: bool,
        rows: &Range<usize>,
        soft_wrap_only: bool,
    ) -> Result<bool, Error> {
        loop {
            let next_col = if backwards {
                self.grid.x.checked_sub(1)
            } else {
                (self.grid.x + 1 < self.cols).then_some(self.grid.x + 1)
            };
            if let Some(col) = next_col {
                self.grid.x = col;
            } else {
                let next_row = if backwards {
                    self.row.checked_sub(1)
                } else {
                    self.row.checked_add(1)
                };
                let Some(row) = next_row.filter(|row| rows.contains(row)) else {
                    return Ok(false);
                };
                if soft_wrap_only {
                    let (wraps, continues) = grid_ref_wrap_state(&self.grid)?;
                    if !(if backwards { continues } else { wraps }) {
                        return Ok(false);
                    }
                }
                let col = if backwards { self.cols - 1 } else { 0 };
                let y = u32::try_from(row).map_err(|_| Error::Ghostty(ffi::INVALID_VALUE))?;
                self.grid = self.vt.grid_ref(screen_point(col, y))?;
                self.row = row;
            }
            if !matches!(
                grid_ref_wide(&self.grid)?,
                Wide::SpacerHead | Wide::SpacerTail
            ) {
                return Ok(true);
            }
        }
    }
}

fn collect_cells<'a, T>(
    anchor: GridCell<'a>,
    value: T,
    rows: &Range<usize>,
    soft_wrap_only: bool,
    read: impl Fn(&GridCell<'a>) -> Result<Option<T>, Error>,
) -> Result<Option<(Vec<(GridCell<'a>, T)>, usize)>, Error> {
    let mut cells = vec![(anchor, value)];
    let mut clicked = 0;
    for backwards in [true, false] {
        let mut cell = anchor;
        while cell.advance(backwards, rows, soft_wrap_only)? {
            let Some(value) = read(&cell)? else { break };
            if cells.len() == LINK_CELL_LIMIT {
                return Ok(None);
            }
            cells.push((cell, value));
        }
        if backwards {
            cells.reverse();
            clicked = cells.len() - 1;
        }
    }
    Ok(Some((cells, clicked)))
}

fn cell_text(cell: &GridCell<'_>) -> Result<Option<String>, Error> {
    let graphemes = grid_ref_graphemes(&cell.grid)?;
    let Some(first) = graphemes.first().copied() else {
        return Ok(None);
    };
    if first == KITTY_UNICODE_PLACEHOLDER || char::from_u32(first).is_none_or(char::is_whitespace) {
        return Ok(None);
    }
    Ok(Some(
        graphemes.into_iter().filter_map(char::from_u32).collect(),
    ))
}

fn hyperlink_uri(grid: &ffi::GridRef) -> Result<Option<Vec<u8>>, Error> {
    let mut len = 0;
    // Ghostty 先报告所需长度，再把 URI 复制到调用方提供的内存。
    let result = unsafe { ffi::ghostty_grid_ref_hyperlink_uri(grid, ptr::null_mut(), 0, &mut len) };
    if result != ffi::OUT_OF_SPACE {
        ok(result)?;
    }
    if len == 0 {
        return Ok(None);
    }
    let mut bytes = vec![0; len];
    unsafe {
        ok(ffi::ghostty_grid_ref_hyperlink_uri(
            grid,
            bytes.as_mut_ptr(),
            bytes.len(),
            &mut len,
        ))?;
    }
    bytes.truncate(len);
    Ok(Some(bytes))
}

fn visible_regions<'a>(
    cells: impl Iterator<Item = GridCell<'a>>,
    viewport: &Range<usize>,
) -> Result<Vec<LinkRegion>, Error> {
    let mut regions: Vec<LinkRegion> = Vec::new();
    for cell in cells.filter(|cell| viewport.contains(&cell.row)) {
        let row = (cell.row - viewport.start) as u16;
        let start_col = cell.grid.x;
        let end_col =
            (start_col + u16::from(grid_ref_wide(&cell.grid)? == Wide::Wide)).min(cell.cols - 1);
        if let Some(previous) = regions
            .last_mut()
            .filter(|region| region.row == row && region.end_col + 1 == start_col)
        {
            previous.end_col = end_col;
        } else {
            regions.push(LinkRegion {
                row,
                start_col,
                end_col,
            });
        }
    }
    Ok(regions)
}
