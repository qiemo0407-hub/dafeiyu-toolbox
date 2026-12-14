//! 子进程输出解码：UTF-8 严格模式优先，失败再按 GBK（cp936）解一次。

/// 解码 yt-dlp / ffmpeg 的原始输出，避免中文路径变乱码。
pub fn decode_buffer(buf: &[u8]) -> String {
    if buf.is_empty() {
        return String::new();
    }
    match std::str::from_utf8(buf) {
        Ok(text) => text.to_string(),
        Err(_) => {
            let (text, _, _) = encoding_rs::GBK.decode(buf);
            let text = text.to_string();
            if !text.contains('\u{FFFD}') {
                return text;
            }
            String::from_utf8_lossy(buf).to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_passthrough() {
        assert_eq!(decode_buffer("中文 abc".as_bytes()), "中文 abc");
    }

    #[test]
    fn gbk_fallback() {
        let (bytes, _, _) = encoding_rs::GBK.encode("中文路径");
        assert_eq!(decode_buffer(&bytes), "中文路径");
    }
}
