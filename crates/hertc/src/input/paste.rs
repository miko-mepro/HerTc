//! 按终端输入上限切分粘贴字节。

/// 单次发送上限。
pub const PASTE_CHUNK: usize = 32 * 1024;

/// 按上限切分，保持顺序；`limit` 为 0 时返回空。
pub fn chunks(text: &[u8], limit: usize) -> Vec<&[u8]> {
    if limit == 0 {
        return Vec::new();
    }
    text.chunks(limit).collect()
}
