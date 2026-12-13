//! kitty 图形序列编码：静默控制、4096 字节分块与放置/删除命令。

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use hc_vt::kitty::{ImageFormat, SourceRect};

use crate::graphics::GraphicsOp;

/// Kitty 限制的是 base64 编码后的长度。非末块按完整三字节组切分，避免中间出现填充。
const CHUNK_BYTES: usize = 4096 / 4 * 3;

/// 把一帧的图形操作编码成字节串，保持输入顺序。
pub fn encode(ops: &[GraphicsOp]) -> Vec<u8> {
    let mut out = Vec::new();
    for op in ops {
        match op {
            GraphicsOp::Transmit {
                image_id,
                format,
                width,
                height,
                bytes,
            } => encode_transmit(&mut out, *image_id, *format, *width, *height, bytes),
            GraphicsOp::Place {
                image_id,
                placement_id,
                at,
                columns,
                rows,
                pixel_offset,
                source,
                z_index,
            } => encode_place(
                &mut out,
                *image_id,
                *placement_id,
                *at,
                *columns,
                *rows,
                *pixel_offset,
                *source,
                *z_index,
            ),
            GraphicsOp::Delete { image_id } => {
                out.extend_from_slice(format!("\x1b_Ga=d,d=i,i={image_id},q=2;\x1b\\").as_bytes());
            }
            GraphicsOp::Clear => {
                out.extend_from_slice(b"\x1b_Ga=d,d=a,q=2;\x1b\\");
            }
        }
    }
    out
}

fn encode_transmit(
    out: &mut Vec<u8>,
    image_id: u32,
    format: ImageFormat,
    width: u32,
    height: u32,
    bytes: &[u8],
) {
    let (format_code, payload) = pixel_payload(format, bytes);
    if payload.is_empty() {
        return;
    }
    let mut chunks = payload.chunks(CHUNK_BYTES).peekable();
    let Some(first) = chunks.next() else {
        return;
    };
    let more = u8::from(chunks.peek().is_some());
    out.extend_from_slice(
        format!("\x1b_Ga=t,f={format_code},s={width},v={height},i={image_id},q=2,m={more};")
            .as_bytes(),
    );
    out.extend_from_slice(STANDARD.encode(first).as_bytes());
    out.extend_from_slice(b"\x1b\\");
    while let Some(chunk) = chunks.next() {
        let more = u8::from(chunks.peek().is_some());
        out.extend_from_slice(format!("\x1b_Gm={more};").as_bytes());
        out.extend_from_slice(STANDARD.encode(chunk).as_bytes());
        out.extend_from_slice(b"\x1b\\");
    }
}

/// 逐像素换算成 kitty 直接传输的 RGB/RGBA；PNG 原样按 f=100 发送。
fn pixel_payload(format: ImageFormat, bytes: &[u8]) -> (u32, Vec<u8>) {
    match format {
        ImageFormat::Rgb => (24, bytes.to_vec()),
        ImageFormat::Rgba => (32, bytes.to_vec()),
        ImageFormat::Gray => {
            let mut out = Vec::with_capacity(bytes.len().saturating_mul(3));
            for value in bytes {
                out.extend_from_slice(&[*value, *value, *value]);
            }
            (24, out)
        }
        ImageFormat::GrayAlpha => {
            let mut out = Vec::with_capacity(bytes.len().saturating_mul(2));
            for pair in bytes.chunks_exact(2) {
                out.extend_from_slice(&[pair[0], pair[0], pair[0], pair[1]]);
            }
            (32, out)
        }
        ImageFormat::Png => (100, bytes.to_vec()),
    }
}

#[allow(clippy::too_many_arguments)]
fn encode_place(
    out: &mut Vec<u8>,
    image_id: u32,
    placement_id: u32,
    at: (u16, u16),
    columns: u32,
    rows: u32,
    pixel_offset: (u32, u32),
    source: SourceRect,
    z_index: i32,
) {
    let (x, y) = at;
    // x/y 指向原图，X/Y 是单元格内偏移。C=1 防止放置时移动光标并滚动整屏。
    let (pixel_x, pixel_y) = pixel_offset;
    out.extend_from_slice(format!("\x1b[{};{}H", y + 1, x + 1).as_bytes());
    out.extend_from_slice(
        format!(
            "\x1b_Ga=p,i={image_id},p={placement_id},c={columns},r={rows},\
             x={},y={},X={pixel_x},Y={pixel_y},w={},h={},z={z_index},C=1,q=2;\x1b\\",
            source.x, source.y, source.width, source.height
        )
        .as_bytes(),
    );
}
