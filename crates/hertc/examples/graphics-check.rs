//! 验证图形帧层：坐标换算、遮挡裁剪、跨帧 diff、kitty 编码与图像缓存上限。
//!
//! 全部输入由注入的 `Placement`、几何与读图回调构成，不依赖真终端或 core。

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use hc_vt::kitty::{ImageData, ImageFormat, KittyError, Placement, SourceRect};
use hertc::graphics::{Graphics, GraphicsOp, Occluder, PaneView, encode};
use hertc::workspace::model::Rect;

fn check(failures: &mut u32, what: &str, ok: bool) {
    println!("{} {what}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *failures += 1;
    }
}

fn rect(x: u16, y: u16, w: u16, h: u16) -> Rect {
    Rect { x, y, w, h }
}

fn placement(
    image_id: u32,
    placement_id: u32,
    col: i32,
    row: i32,
    columns: u32,
    rows: u32,
) -> Placement {
    Placement {
        image_id,
        placement_id,
        is_virtual: false,
        columns,
        rows,
        x_offset: 0,
        y_offset: 0,
        source: SourceRect {
            x: 0,
            y: 0,
            width: columns * 10,
            height: rows * 10,
        },
        viewport_pos: Some((col, row)),
        pixel_size: (columns * 10, rows * 10),
        z_index: 0,
    }
}

fn image_generation(id: u32) -> Result<u64, KittyError> {
    Ok(100 + u64::from(id))
}

fn small_image(id: u32) -> Result<ImageData, KittyError> {
    Ok(ImageData {
        format: ImageFormat::Rgb,
        width: 4,
        height: 4,
        bytes: vec![id as u8; 4 * 4 * 3],
        generation: 100 + u64::from(id),
    })
}

fn pane_view<'a>(
    pane: &'a str,
    rect: Rect,
    placement: &'a Placement,
    load: &'a dyn Fn(u32) -> Result<ImageData, KittyError>,
    image_generation: &'a dyn Fn(u32) -> Result<u64, KittyError>,
) -> PaneView<'a> {
    PaneView {
        pane,
        rect,
        viewport_rows: rect.h,
        scroll_offset: 0,
        generation: 1,
        placements: Some(std::slice::from_ref(placement)),
        image: load,
        image_generation,
    }
}

fn place_info(op: &GraphicsOp) -> Option<((u16, u16), u32, u32, SourceRect)> {
    match op {
        GraphicsOp::Place {
            at,
            columns,
            rows,
            source,
            ..
        } => Some((*at, *columns, *rows, *source)),
        _ => None,
    }
}

fn transmits(ops: &[GraphicsOp]) -> usize {
    ops.iter()
        .filter(|op| matches!(op, GraphicsOp::Transmit { .. }))
        .count()
}

fn deletes(ops: &[GraphicsOp]) -> Vec<u32> {
    ops.iter()
        .filter_map(|op| match op {
            GraphicsOp::Delete { image_id } => Some(*image_id),
            _ => None,
        })
        .collect()
}

fn overlaps(at: (u16, u16), columns: u32, rows: u32, area: Rect) -> bool {
    let x0 = i64::from(at.0);
    let y0 = i64::from(at.1);
    let x1 = x0 + i64::from(columns);
    let y1 = y0 + i64::from(rows);
    let ax0 = i64::from(area.x);
    let ay0 = i64::from(area.y);
    let ax1 = ax0 + i64::from(area.w);
    let ay1 = ay0 + i64::from(area.h);
    x0 < ax1 && ax0 < x1 && y0 < ay1 && ay0 < y1
}

fn main() {
    let mut failures = 0;
    let load = small_image;

    // 2.2 坐标换算：贴底、滚回、pane 变窄、zoom。
    {
        let pane = rect(10, 5, 20, 10);
        let p = placement(7, 3, 2, 3, 4, 2);
        let mut graphics = Graphics::new();
        let ops = graphics.frame(
            &[PaneView {
                pane: "p1",
                rect: pane,
                viewport_rows: 10,
                scroll_offset: 0,
                generation: 1,
                placements: Some(std::slice::from_ref(&p)),
                image: &load,
                image_generation: &image_generation,
            }],
            &[],
        );
        let at = ops.iter().find_map(place_info).map(|info| info.0);
        check(
            &mut failures,
            "2.2 贴底时 y = rect.y + viewport_row",
            at == Some((12, 8)),
        );

        let ops = graphics.frame(
            &[PaneView {
                pane: "p1",
                rect: pane,
                viewport_rows: 10,
                scroll_offset: 5,
                generation: 1,
                placements: None,
                image: &load,
                image_generation: &image_generation,
            }],
            &[],
        );
        let at = ops.iter().find_map(place_info).map(|info| info.0);
        check(
            &mut failures,
            "2.2 滚回 5 行后屏幕行号相差 5",
            at == Some((12, 13)),
        );
        check(
            &mut failures,
            "2.2 仅滚动时不重传图像",
            transmits(&ops) == 0,
        );
    }
    {
        // 右边界裁剪：pane 宽度 3，placement 从第 2 列开始占 4 列。
        let pane = rect(10, 5, 3, 10);
        let p = placement(7, 3, 2, 3, 4, 2);
        let mut graphics = Graphics::new();
        let ops = graphics.frame(
            &[PaneView {
                pane: "p1",
                rect: pane,
                viewport_rows: 10,
                scroll_offset: 0,
                generation: 1,
                placements: Some(std::slice::from_ref(&p)),
                image: &load,
                image_generation: &image_generation,
            }],
            &[],
        );
        let info = ops.iter().find_map(place_info);
        check(
            &mut failures,
            "2.2 pane 变窄后右边界裁到可见列",
            info.is_some_and(|(at, columns, rows, _)| at == (12, 8) && columns == 1 && rows == 2),
        );
        check(
            &mut failures,
            "2.2 右侧裁剪后源宽按可见列比例缩小",
            info.is_some_and(|(_, _, _, source)| source.width == 10 && source.x == 0),
        );
    }
    {
        // zoom 只是传入新的 rect。
        let p = placement(7, 3, 2, 3, 4, 2);
        let mut graphics = Graphics::new();
        let ops = graphics.frame(
            &[PaneView {
                pane: "p1",
                rect: rect(0, 0, 40, 20),
                viewport_rows: 20,
                scroll_offset: 0,
                generation: 1,
                placements: Some(std::slice::from_ref(&p)),
                image: &load,
                image_generation: &image_generation,
            }],
            &[],
        );
        let at = ops.iter().find_map(place_info).map(|info| info.0);
        check(&mut failures, "2.2 zoom 后按新矩形换算", at == Some((2, 3)));
    }

    // 2.3 遮挡：toast、模式条与移除后恢复。
    {
        let pane = rect(0, 0, 20, 10);
        let p = placement(7, 3, 2, 2, 4, 4);
        let toast = rect(3, 3, 2, 2);
        let mut graphics = Graphics::new();
        let ops = graphics.frame(
            &[PaneView {
                pane: "p1",
                rect: pane,
                viewport_rows: 10,
                scroll_offset: 0,
                generation: 1,
                placements: Some(std::slice::from_ref(&p)),
                image: &load,
                image_generation: &image_generation,
            }],
            &[Occluder { rect: toast }],
        );
        let fragments: Vec<_> = ops.iter().filter_map(place_info).collect();
        check(
            &mut failures,
            "2.3 toast 把 placement 切成 4 个可见片段",
            fragments.len() == 4,
        );
        check(
            &mut failures,
            "2.3 toast 覆盖区域不出现图像片段",
            fragments
                .iter()
                .all(|(at, columns, rows, _)| !overlaps(*at, *columns, *rows, toast)),
        );

        let ops = graphics.frame(
            &[PaneView {
                pane: "p1",
                rect: pane,
                viewport_rows: 10,
                scroll_offset: 0,
                generation: 1,
                placements: None,
                image: &load,
                image_generation: &image_generation,
            }],
            &[],
        );
        let fragments: Vec<_> = ops.iter().filter_map(place_info).collect();
        check(
            &mut failures,
            "2.3 移除 toast 后恢复为完整 placement",
            fragments.len() == 1
                && fragments[0].0 == (2, 2)
                && fragments[0].1 == 4
                && fragments[0].2 == 4,
        );
        check(
            &mut failures,
            "2.3 恢复时删除多余的 host 片段",
            deletes(&ops).len() == 3 && transmits(&ops) == 0,
        );
    }
    {
        let pane = rect(0, 0, 20, 10);
        let p = placement(7, 3, 2, 2, 4, 8);
        let mode_bar = rect(0, 9, 20, 1);
        let mut graphics = Graphics::new();
        let ops = graphics.frame(
            &[PaneView {
                pane: "p1",
                rect: pane,
                viewport_rows: 10,
                scroll_offset: 0,
                generation: 1,
                placements: Some(std::slice::from_ref(&p)),
                image: &load,
                image_generation: &image_generation,
            }],
            &[Occluder { rect: mode_bar }],
        );
        let fragments: Vec<_> = ops.iter().filter_map(place_info).collect();
        check(
            &mut failures,
            "2.3 模式条所在行不出现图像",
            fragments
                .iter()
                .all(|(at, columns, rows, _)| !overlaps(*at, *columns, *rows, mode_bar)),
        );
    }

    // 2.4 diff：首次、未变、仅几何变化、新增与消失。
    {
        let pane = rect(0, 0, 20, 10);
        let p = placement(7, 3, 2, 2, 4, 2);
        let q = placement(9, 4, 10, 2, 4, 2);
        let mut graphics = Graphics::new();

        let ops = graphics.frame(
            &[PaneView {
                pane: "p1",
                rect: pane,
                viewport_rows: 10,
                scroll_offset: 0,
                generation: 1,
                placements: Some(std::slice::from_ref(&p)),
                image: &load,
                image_generation: &image_generation,
            }],
            &[],
        );
        check(
            &mut failures,
            "2.4 首次出现发出 transmit + place",
            transmits(&ops) == 1 && ops.iter().filter_map(place_info).count() == 1,
        );

        let ops = graphics.frame(
            &[PaneView {
                pane: "p1",
                rect: pane,
                viewport_rows: 10,
                scroll_offset: 0,
                generation: 1,
                placements: Some(std::slice::from_ref(&p)),
                image: &load,
                image_generation: &image_generation,
            }],
            &[],
        );
        check(
            &mut failures,
            "2.4 generation 与几何未变时零 op",
            ops.is_empty(),
        );

        let ops = graphics.frame(
            &[PaneView {
                pane: "p1",
                rect: pane,
                viewport_rows: 10,
                scroll_offset: 2,
                generation: 1,
                placements: None,
                image: &load,
                image_generation: &image_generation,
            }],
            &[],
        );
        check(
            &mut failures,
            "2.4 仅几何变化时只发 place",
            transmits(&ops) == 0
                && deletes(&ops).is_empty()
                && ops.iter().filter_map(place_info).count() == 1,
        );

        let both = [p, q];
        let ops = graphics.frame(
            &[PaneView {
                pane: "p1",
                rect: pane,
                viewport_rows: 10,
                scroll_offset: 0,
                generation: 2,
                placements: Some(&both),
                image: &load,
                image_generation: &image_generation,
            }],
            &[],
        );
        check(
            &mut failures,
            "2.4 新增 placement 传数据、未变的图像不重传",
            transmits(&ops) == 1 && ops.iter().filter_map(place_info).count() == 2,
        );

        let ops = graphics.frame(
            &[PaneView {
                pane: "p1",
                rect: pane,
                viewport_rows: 10,
                scroll_offset: 0,
                generation: 3,
                placements: Some(std::slice::from_ref(&q)),
                image: &load,
                image_generation: &image_generation,
            }],
            &[],
        );
        check(
            &mut failures,
            "2.4 消失的 placement 发 delete",
            deletes(&ops).len() == 1 && transmits(&ops) == 0,
        );
        check(
            &mut failures,
            "2.4 delete 使用的是 host 图像 id",
            deletes(&ops).first().is_some_and(|id| *id >= 1_000_000),
        );
    }
    {
        // 首次未重读、随后同 generation 给出快照时仍要补放。
        let pane = rect(0, 0, 20, 10);
        let p = placement(7, 3, 2, 2, 4, 2);
        let mut graphics = Graphics::new();
        let ops = graphics.frame(
            &[PaneView {
                pane: "p1",
                rect: pane,
                viewport_rows: 10,
                scroll_offset: 0,
                generation: 1,
                placements: None,
                image: &load,
                image_generation: &image_generation,
            }],
            &[],
        );
        check(&mut failures, "2.4 首次未重读时零 op", ops.is_empty());
        let ops = graphics.frame(
            &[PaneView {
                pane: "p1",
                rect: pane,
                viewport_rows: 10,
                scroll_offset: 0,
                generation: 1,
                placements: Some(std::slice::from_ref(&p)),
                image: &load,
                image_generation: &image_generation,
            }],
            &[],
        );
        check(
            &mut failures,
            "2.4 首次未重读后补上 placement 快照时正常放置",
            transmits(&ops) == 1 && ops.iter().filter_map(place_info).count() == 1,
        );
    }
    {
        // 虚拟放置与完全在视口外的 placement 都不呈现。
        let pane = rect(0, 0, 20, 10);
        let mut virtual_placement = placement(7, 3, 2, 2, 4, 2);
        virtual_placement.is_virtual = true;
        let mut outside = placement(8, 4, 2, 2, 4, 2);
        outside.viewport_pos = None;
        let mut graphics = Graphics::new();
        let ops = graphics.frame(
            &[PaneView {
                pane: "p1",
                rect: pane,
                viewport_rows: 10,
                scroll_offset: 0,
                generation: 1,
                placements: Some(&[virtual_placement, outside]),
                image: &load,
                image_generation: &image_generation,
            }],
            &[],
        );
        check(
            &mut failures,
            "2.4 虚拟放置与视口外 placement 不产生 op",
            ops.is_empty(),
        );
    }
    {
        // 同一 placement 的图像内容变化时重传。
        let version = Rc::new(Cell::new(0u8));
        let version_for_load = Rc::clone(&version);
        let changing = move |_id: u32| -> Result<ImageData, KittyError> {
            let generation = u64::from(version_for_load.get());
            Ok(ImageData {
                format: ImageFormat::Rgb,
                width: 4,
                height: 4,
                bytes: vec![generation as u8; 4 * 4 * 3],
                generation,
            })
        };
        let version_for_generation = Rc::clone(&version);
        let changing_generation = move |_id: u32| -> Result<u64, KittyError> {
            Ok(u64::from(version_for_generation.get()))
        };
        let pane = rect(0, 0, 20, 10);
        let p = placement(7, 3, 2, 2, 4, 2);
        let mut graphics = Graphics::new();
        graphics.frame(
            &[PaneView {
                pane: "p1",
                rect: pane,
                viewport_rows: 10,
                scroll_offset: 0,
                generation: 1,
                placements: Some(std::slice::from_ref(&p)),
                image: &changing,
                image_generation: &changing_generation,
            }],
            &[],
        );
        version.set(1);
        let ops = graphics.frame(
            &[PaneView {
                pane: "p1",
                rect: pane,
                viewport_rows: 10,
                scroll_offset: 0,
                generation: 2,
                placements: Some(std::slice::from_ref(&p)),
                image: &changing,
                image_generation: &changing_generation,
            }],
            &[],
        );
        check(
            &mut failures,
            "2.4 图像 generation 变化且内容不同时重传并重放",
            deletes(&ops).len() == 1
                && transmits(&ops) == 1
                && ops.iter().filter_map(place_info).count() == 1,
        );
    }

    // 2.5 编码：分块、放置、删除与全清。
    {
        let data: Vec<u8> = (0..4097).map(|index| (index % 251) as u8).collect();
        let op = GraphicsOp::Transmit {
            image_id: 1_000_000,
            format: ImageFormat::Rgb,
            width: 100,
            height: 100,
            bytes: data.clone(),
        };
        let encoded = STANDARD.encode(&data);
        let (first, second) = encoded.split_at(4096);
        let expected = format!(
            "\x1b_Ga=t,f=24,s=100,v=100,i=1000000,q=2,m=1;{first}\x1b\\\
             \x1b_Gm=0;{second}\x1b\\"
        );
        check(
            &mut failures,
            "2.5 传输按 base64 编码后 4096 字节分块且首块带完整控制参数",
            encode(&[op]) == expected.into_bytes(),
        );

        let gray = GraphicsOp::Transmit {
            image_id: 42,
            format: ImageFormat::Gray,
            width: 2,
            height: 1,
            bytes: vec![1, 2],
        };
        let expected = format!(
            "\x1b_Ga=t,f=24,s=2,v=1,i=42,q=2,m=0;{}\x1b\\",
            STANDARD.encode([1, 1, 1, 2, 2, 2])
        );
        check(
            &mut failures,
            "2.5 Gray 在编码前展开成 RGB",
            encode(&[gray]) == expected.into_bytes(),
        );

        let place = GraphicsOp::Place {
            image_id: 1_000_000,
            placement_id: 1,
            at: (10, 4),
            columns: 4,
            rows: 2,
            pixel_offset: (3, 5),
            source: SourceRect {
                x: 6,
                y: 7,
                width: 8,
                height: 9,
            },
            z_index: -2,
        };
        let expected = "\x1b[5;11H\x1b_Ga=p,i=1000000,p=1,c=4,r=2,\
                        x=6,y=7,X=3,Y=5,w=8,h=9,z=-2,C=1,q=2;\x1b\\";
        check(
            &mut failures,
            "2.5 放置命令逐字节完整",
            encode(&[place]) == expected.as_bytes(),
        );

        let delete = GraphicsOp::Delete { image_id: 42 };
        check(
            &mut failures,
            "2.5 删除命令带 a=d,d=i",
            encode(&[delete]) == b"\x1b_Ga=d,d=i,i=42,q=2;\x1b\\",
        );
        check(
            &mut failures,
            "2.5 全清命令带 a=d,d=a",
            encode(&[GraphicsOp::Clear]) == b"\x1b_Ga=d,d=a,q=2;\x1b\\",
        );
        check(
            &mut failures,
            "2.5 所有编码序列以 ESC _ G 开头、ESC \\ 结尾",
            encode(&[GraphicsOp::Clear]).starts_with(b"\x1b_G")
                && encode(&[GraphicsOp::Clear]).ends_with(b"\x1b\\"),
        );
    }

    // 2.6 缓存上限：上限内保留、超限丢弃顺序、提示与重新读图。
    {
        let reads: Rc<RefCell<BTreeMap<u32, usize>>> = Rc::new(RefCell::new(BTreeMap::new()));
        let reads_for_load = Rc::clone(&reads);
        let load = move |id: u32| -> Result<ImageData, KittyError> {
            *reads_for_load.borrow_mut().entry(id).or_insert(0) += 1;
            Ok(ImageData {
                format: ImageFormat::Gray,
                width: 4000,
                height: 3000,
                bytes: vec![id as u8; 12_000_000],
                generation: 100 + u64::from(id),
            })
        };
        let pane = rect(0, 0, 20, 10);
        let p10 = placement(10, 1, 0, 0, 4, 4);
        let p20 = placement(20, 1, 0, 0, 4, 4);
        let p30 = placement(30, 1, 0, 0, 4, 4);

        let mut graphics = Graphics::new();
        graphics.frame(&[pane_view("a", pane, &p10, &load, &image_generation)], &[]);
        check(
            &mut failures,
            "2.6 首次读图并进入缓存",
            reads.borrow().get(&10) == Some(&1),
        );

        graphics.frame(&[], &[]);
        graphics.frame(&[pane_view("b", pane, &p20, &load, &image_generation)], &[]);
        check(
            &mut failures,
            "2.6 上限内的图像全部保留且无提示",
            reads.borrow().get(&20) == Some(&1) && graphics.take_note().is_none(),
        );

        graphics.frame(
            &[
                pane_view("b", pane, &p20, &load, &image_generation),
                pane_view("c", pane, &p30, &load, &image_generation),
            ],
            &[],
        );
        let note = graphics.take_note();
        check(
            &mut failures,
            "2.6 超限时丢弃最旧的不可见图像 10",
            note.as_deref()
                .is_some_and(|text| text.contains("丢弃图像 10")),
        );
        check(
            &mut failures,
            "2.6 丢弃顺序按最近使用时间",
            reads.borrow().get(&10) == Some(&1),
        );

        graphics.frame(&[pane_view("a", pane, &p10, &load, &image_generation)], &[]);
        let note = graphics.take_note();
        check(
            &mut failures,
            "2.6 被丢弃的图像重新可见时重新读取",
            reads.borrow().get(&10) == Some(&2),
        );
        check(
            &mut failures,
            "2.6 重新读图后仍按最近使用最旧的丢弃",
            note.as_deref()
                .is_some_and(|text| text.contains("丢弃图像 20")),
        );
    }

    // popup 和下面的 pane 可以使用相同的 Kitty 图像 id 和 generation。
    {
        let image = placement(7, 1, 0, 0, 1, 1);
        let popup_image = |id| {
            let mut data = small_image(id)?;
            data.bytes.fill(42);
            Ok(data)
        };
        let mut graphics = Graphics::new();
        let ops = graphics.frame_with_popup(
            &[
                pane_view("pane", rect(0, 0, 30, 20), &image, &small_image, &image_generation),
                pane_view("popup", rect(8, 4, 10, 8), &image, &popup_image, &image_generation),
            ],
            &[],
            Some(("popup", &[])),
        );
        let pixels: Vec<_> = ops.iter().filter_map(|op| match op {
            GraphicsOp::Transmit { bytes, .. } => bytes.first().copied(),
            _ => None,
        }).collect();
        check(&mut failures, "相同 Kitty 图像 id 的 pane 与 popup 各用自己的像素", pixels == [7, 42]);
    }

    // storage generation 变化时先比较图像自身 generation，只有图像变了才读字节。
    {
        let reads: Rc<RefCell<BTreeMap<u32, usize>>> = Rc::new(RefCell::new(BTreeMap::new()));
        let image_generation_value = Rc::new(Cell::new(50u64));
        let reads_for_load = Rc::clone(&reads);
        let generation_for_load = Rc::clone(&image_generation_value);
        let load = move |_id: u32| -> Result<ImageData, KittyError> {
            *reads_for_load.borrow_mut().entry(7).or_insert(0) += 1;
            let generation = generation_for_load.get();
            Ok(ImageData {
                format: ImageFormat::Rgb,
                width: 4,
                height: 4,
                bytes: vec![generation as u8; 4 * 4 * 3],
                generation,
            })
        };
        let generation_for_callback = Rc::clone(&image_generation_value);
        let image_generation_callback =
            move |_id: u32| -> Result<u64, KittyError> { Ok(generation_for_callback.get()) };
        let pane = rect(0, 0, 20, 10);
        let p = placement(7, 3, 2, 2, 4, 2);
        let mut graphics = Graphics::new();
        let ops = graphics.frame(
            &[PaneView {
                pane: "p1",
                rect: pane,
                viewport_rows: 10,
                scroll_offset: 0,
                generation: 1,
                placements: Some(std::slice::from_ref(&p)),
                image: &load,
                image_generation: &image_generation_callback,
            }],
            &[],
        );
        check(
            &mut failures,
            "2.6 图像首次读取并传输",
            reads.borrow().get(&7) == Some(&1) && transmits(&ops) == 1,
        );

        let ops = graphics.frame(
            &[PaneView {
                pane: "p1",
                rect: pane,
                viewport_rows: 10,
                scroll_offset: 0,
                generation: 2,
                placements: Some(std::slice::from_ref(&p)),
                image: &load,
                image_generation: &image_generation_callback,
            }],
            &[],
        );
        check(
            &mut failures,
            "2.6 storage generation 变化但图像 generation 未变时零读图零 transmit",
            ops.is_empty() && reads.borrow().get(&7) == Some(&1) && transmits(&ops) == 0,
        );

        let ops = graphics.frame(
            &[PaneView {
                pane: "p1",
                rect: pane,
                viewport_rows: 10,
                scroll_offset: 1,
                generation: 2,
                placements: Some(std::slice::from_ref(&p)),
                image: &load,
                image_generation: &image_generation_callback,
            }],
            &[],
        );
        check(
            &mut failures,
            "2.6 仅几何变化不读图像像素",
            transmits(&ops) == 0 && reads.borrow().get(&7) == Some(&1),
        );

        image_generation_value.set(51);
        let ops = graphics.frame(
            &[PaneView {
                pane: "p1",
                rect: pane,
                viewport_rows: 10,
                scroll_offset: 0,
                generation: 3,
                placements: Some(std::slice::from_ref(&p)),
                image: &load,
                image_generation: &image_generation_callback,
            }],
            &[],
        );
        check(
            &mut failures,
            "2.6 图像 generation 变化时重读并重传",
            reads.borrow().get(&7) == Some(&2) && deletes(&ops).len() == 1 && transmits(&ops) == 1,
        );
    }

    // 2.1 clear：返回全清并重置 pane 状态。
    {
        let pane = rect(0, 0, 20, 10);
        let p = placement(7, 3, 2, 2, 4, 2);
        let mut graphics = Graphics::new();
        graphics.frame(
            &[PaneView {
                pane: "p1",
                rect: pane,
                viewport_rows: 10,
                scroll_offset: 0,
                generation: 1,
                placements: Some(std::slice::from_ref(&p)),
                image: &load,
                image_generation: &image_generation,
            }],
            &[],
        );
        let ops = graphics.clear();
        check(
            &mut failures,
            "2.1 clear 返回一条全清操作",
            ops == vec![GraphicsOp::Clear],
        );
        let ops = graphics.frame(
            &[PaneView {
                pane: "p1",
                rect: pane,
                viewport_rows: 10,
                scroll_offset: 0,
                generation: 1,
                placements: Some(std::slice::from_ref(&p)),
                image: &load,
                image_generation: &image_generation,
            }],
            &[],
        );
        check(
            &mut failures,
            "2.1 clear 后同一 placement 重新传输与放置",
            transmits(&ops) == 1 && ops.iter().filter_map(place_info).count() == 1,
        );
    }

    println!("failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
}
