//! 性能检查：三 pane 同时输出时的吞吐、帧耗时与输入延迟。

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use hertc::graphics::{self, Graphics, Occluder, PaneView};
use hertc::input::keys::KeyMap;
use hertc::input::route::Router;
use hertc::render::pane;
use hertc::render::theme::Palette;
use hertc::render::vt::PaneVt;
use hertc::runtime::View;
use hertc::selection::{Point, Selection};
use hertc::workspace::model::Rect as PaneRect;
use hc_vt::Wide;
use hc_vt::kitty::{ImageData, KittyError};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

const COLS: u16 = 200;
const ROWS: u16 = 50;
const LINES: usize = 5000;

fn check(failures: &mut u32, what: &str, ok: bool) {
    println!("{} {what}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *failures += 1;
    }
}

fn payload(tag: u8, lines: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for index in 0..lines {
        out.extend_from_slice(
            format!("\x1b[3{tag}m[{tag}] line {index:05}\x1b[0m\r\n").as_bytes(),
        );
    }
    out
}

/// 标准 base64，供图形吞吐检查拼 kitty 传输序列。
fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// 64x64 RGBA 渐变，按 16x8 单元格放置到 pane 第 2 行第 2 列。
fn image_sequence(tag: u8) -> Vec<u8> {
    let mut pixels = Vec::with_capacity(64 * 64 * 4);
    for y in 0..64u32 {
        for x in 0..64u32 {
            pixels.extend_from_slice(&[
                (x * 3 + u32::from(tag)) as u8,
                (y * 3 + u32::from(tag)) as u8,
                200,
                255,
            ]);
        }
    }
    format!(
        "\x1b[2;2H\x1b_Ga=T,f=32,s=64,v=64,c=16,r=8,i={tag},q=2;{}\x1b\\",
        base64(&pixels)
    )
    .into_bytes()
}

fn draw(pane: &mut PaneVt, buffer: &mut Buffer) {
    let frame = pane.frame().expect("frame");
    for (y, row) in frame.rows.iter().enumerate() {
        if row.y < 0 || y as u16 >= ROWS {
            continue;
        }
        for (x, cell) in row.cells.iter().enumerate() {
            if x as u16 >= COLS || cell.wide == Wide::SpacerTail {
                continue;
            }
            if let Some(target) = buffer.cell_mut((x as u16, y as u16)) {
                target.set_symbol(if cell.text.is_empty() {
                    " "
                } else {
                    &cell.text
                });
            }
        }
    }
}

fn main() {
    let mut failures = 0;
    let mut panes: Vec<PaneVt> = (0..3).map(|_| PaneVt::new(COLS, ROWS, 2000)).collect();
    let payloads: Vec<Vec<u8>> = (0..3).map(|tag| payload(tag, LINES)).collect();

    let start = Instant::now();
    for (pane, payload) in panes.iter_mut().zip(&payloads) {
        pane.feed(payload);
    }
    let feed = start.elapsed();
    let bytes: usize = payloads.iter().map(Vec::len).sum();
    let mbps = bytes as f64 / 1_000_000.0 / feed.as_secs_f64();
    println!("三 pane 输出 {bytes} 字节用时 {feed:?}，{mbps:.1} MB/s");
    check(&mut failures, "7.4 三 pane 同时输出吞吐", mbps > 5.0);

    let mut buffer = Buffer::empty(Rect::new(0, 0, COLS, ROWS));
    let frames = 120;
    let start = Instant::now();
    for _ in 0..frames {
        for pane in panes.iter_mut() {
            draw(pane, &mut buffer);
        }
    }
    let per_frame = start.elapsed() / frames;
    println!("三 pane 每帧导出与绘制 {per_frame:?}");
    check(
        &mut failures,
        "7.4 含三 pane 的帧耗时低于 16ms",
        per_frame < Duration::from_millis(16),
    );

    // 6.1 拖拽自动滚动：滚动加选区高亮的整屏绘制
    let mut view = View::new(10_000_000, true);
    let area = PaneRect {
        x: 0,
        y: 0,
        w: COLS,
        h: ROWS,
    };
    view.sync(&[("p1", area)]);
    for index in 0..2000 {
        view.feed("p1", format!("line {index:04}\r\n").as_bytes());
    }
    let theme = Palette::default();
    let selection = Selection::character("p1", Point::new(1900, 0));
    let start = Instant::now();
    for step in 0..frames {
        let delta = if step % 2 == 0 { 3 } else { -3 };
        view.scroll("p1", delta);
        let content = view.content_rect(area);
        let mut buffer = Buffer::empty(Rect::new(0, 0, content.w, content.h));
        let overlay = pane::Overlay {
            selection: Some(&selection),
            cursor: Some(Point::new(1900, 10)),
            theme: &theme,
        };
        view.draw(
            &mut buffer,
            &[("p1", content)],
            Some("p1"),
            Some((overlay, "p1")),
        );
    }
    let per_scroll_frame = start.elapsed() / frames;
    println!("滚动加选区的每帧绘制 {per_scroll_frame:?}");
    check(
        &mut failures,
        "6.1 拖拽自动滚动的帧耗时低于 16ms",
        per_scroll_frame < Duration::from_millis(16),
    );

    // 7.4 三 pane 持续出图：每帧各 pane 重传一张新 generation 的图，走完
    // 读像素、裁剪、diff、编码的整条路径。
    let mut kitty_panes: Vec<PaneVt> = (0..3)
        .map(|_| PaneVt::new(COLS / 3, ROWS, 2000))
        .collect();
    let kitty_rects = [
        PaneRect {
            x: 0,
            y: 0,
            w: COLS / 3,
            h: ROWS,
        },
        PaneRect {
            x: COLS / 3,
            y: 0,
            w: COLS / 3,
            h: ROWS,
        },
        PaneRect {
            x: COLS / 3 * 2,
            y: 0,
            w: COLS / 3,
            h: ROWS,
        },
    ];
    let occluders = [Occluder {
        rect: PaneRect {
            x: 0,
            y: ROWS - 1,
            w: COLS,
            h: 1,
        },
    }];
    let mut graphics = Graphics::new();
    let mut encoded = 0usize;
    let start = Instant::now();
    for _ in 0..frames {
        let sequences: Vec<Vec<u8>> = (0..3)
            .map(|pane| image_sequence(pane as u8 + 1))
            .collect();
        for (pane, sequence) in kitty_panes.iter_mut().zip(&sequences) {
            pane.feed(sequence);
            pane.refresh_kitty().expect("refresh kitty");
        }
        let mut images: Vec<Box<dyn Fn(u32) -> Result<ImageData, KittyError> + '_>> = Vec::new();
        let mut generations: Vec<Box<dyn Fn(u32) -> Result<u64, KittyError> + '_>> = Vec::new();
        for pane in &kitty_panes {
            images.push(Box::new(|id| pane.image(id)));
            generations.push(Box::new(|id| pane.image_generation(id)));
        }
        let mut views = Vec::with_capacity(kitty_panes.len());
        for (index, (pane, rect)) in kitty_panes.iter().zip(kitty_rects).enumerate() {
            let (generation, placements) = pane.kitty();
            views.push(PaneView {
                pane: "p",
                rect,
                viewport_rows: rect.h,
                scroll_offset: 0,
                generation,
                placements,
                image: images[index].as_ref(),
                image_generation: generations[index].as_ref(),
            });
        }
        let ops = graphics.frame(&views, &occluders);
        encoded += graphics::encode(&ops).len();
    }
    let per_kitty_frame = start.elapsed() / frames;
    println!("三 pane 持续出图每帧（含传输、放置与编码） {per_kitty_frame:?}，编码 {encoded} 字节");
    check(
        &mut failures,
        "7.4 三 pane 持续出图的帧耗时低于 16ms",
        per_kitty_frame < Duration::from_millis(16),
    );
    check(
        &mut failures,
        "7.4 三 pane 持续出图每帧都有编码输出",
        encoded > 0,
    );

    let mut router = Router::new(KeyMap::defaults());
    let key = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE);
    let start = Instant::now();
    for _ in 0..1000 {
        let _ = router.press(key);
    }
    let per_key = start.elapsed() / 1000;
    println!("单次输入路由 {per_key:?}");
    check(
        &mut failures,
        "7.4 输入路由延迟低于 200µs",
        per_key < Duration::from_micros(200),
    );

    println!("failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
}
