//! NCM 解密核心（纯 Rust 实现，运行时零依赖）。
//!
//! 容器格式与公开的 ncmdump 实现一致：头部用 AES-128-ECB 解出 RC4 密钥，
//! 生成 256 字节 keyBox 后按位置异或音频数据。仅处理本机已有文件，全程本地完成。

use std::fmt;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use aes::cipher::{generic_array::GenericArray, BlockDecrypt, KeyInit};
use aes::Aes128;
use base64::Engine;
use serde::{Deserialize, Serialize};

const MAGIC: &[u8; 8] = b"CTENFDAM";
const CORE_KEY: &[u8; 16] = b"hzHRAmso5kInbaxW";
/// 注意：源码里的 `\\]` 表示一个反斜杠字节。
const META_KEY: &[u8; 16] = b"#14ljk_!\\]&0U<'(";
const KEY_PREFIX: &[u8] = b"neteasecloudmusic";
const META_PREFIX_LEN: usize = 22; // "163 key(Don't modify):"
const XOR_KEY_BYTE: u8 = 0x64;
const XOR_META_BYTE: u8 = 0x63;
const PNG_MAGIC: [u8; 8] = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
const MAX_COVER_BYTES: u32 = 16 * 1024 * 1024;
const CHUNK_SIZE: usize = 1024 * 1024;
const BAD_CHARS: &[char] = &['\\', '/', ':', '*', '?', '"', '<', '>', '|'];

#[derive(Debug)]
pub struct Error(pub String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error(format!("文件读写失败：{e}"))
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// 歌曲元数据（只保留命名与界面需要的字段）。
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Meta {
    #[serde(rename = "musicName", skip_serializing_if = "Option::is_none")]
    pub music_name: Option<String>,
    /// 已按「、」拼接好的歌手串。
    #[serde(skip_serializing_if = "String::is_empty")]
    pub artist: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
}

/// 解析后的头部信息，供解密阶段复用。
pub struct Header {
    pub audio_offset: u64,
    pub format: &'static str,
    pub meta: Option<Meta>,
    pub image: Option<Vec<u8>>,
    pub keystream: [u8; 256],
    pub audio_size: u64,
}

impl Header {
    pub fn image_ext(&self) -> &'static str {
        match &self.image {
            Some(img) if img.len() >= 8 && img[..8] == PNG_MAGIC => "png",
            _ => "jpg",
        }
    }
}

fn aes_ecb_decrypt(key: &[u8], data: &[u8]) -> Result<Vec<u8>> {
    if data.is_empty() || data.len() % 16 != 0 {
        return Err(Error("AES 数据长度不是 16 的倍数".into()));
    }
    let cipher = Aes128::new(GenericArray::from_slice(key));
    let mut out = Vec::with_capacity(data.len());
    for chunk in data.chunks(16) {
        let mut block = *GenericArray::from_slice(chunk);
        cipher.decrypt_block(&mut block);
        out.extend_from_slice(block.as_slice());
    }
    // 去 PKCS7 填充；填充非法时原样保留（与独立版行为一致）。
    if let Some(&pad) = out.last() {
        let pad = pad as usize;
        if pad >= 1 && pad <= 16 && pad <= out.len() {
            out.truncate(out.len() - pad);
        }
    }
    Ok(out)
}

/// NCM 专用 keyBox（改进型 RC4 KSA）。
pub fn build_key_box(key: &[u8]) -> Result<[u8; 256]> {
    if key.is_empty() {
        return Err(Error("密钥为空".into()));
    }
    let mut box_ = [0u8; 256];
    for (i, v) in box_.iter_mut().enumerate() {
        *v = i as u8;
    }
    let mut last_byte: u8 = 0;
    let mut key_offset = 0usize;
    for i in 0..256 {
        let swap = box_[i];
        let c = swap.wrapping_add(last_byte).wrapping_add(key[key_offset]);
        key_offset += 1;
        if key_offset >= key.len() {
            key_offset = 0;
        }
        box_[i] = box_[c as usize];
        box_[c as usize] = swap;
        last_byte = c;
    }
    Ok(box_)
}

/// keyStreamByte 只依赖 index 的低 8 位，展开成 256 字节循环序列。
pub fn keystream_256(box_: &[u8; 256]) -> [u8; 256] {
    let mut ks = [0u8; 256];
    for i in 0..256usize {
        let j = (i + 1) & 0xff;
        let b = box_[j] as usize;
        ks[i] = box_[(b + box_[(b + j) & 0xff] as usize) & 0xff];
    }
    ks
}

fn read_exact(reader: &mut impl Read, buf: &mut [u8], what: &str) -> Result<()> {
    reader
        .read_exact(buf)
        .map_err(|_| Error(format!("NCM 文件不完整（{what} 段被截断）")))
}

fn read_u32(reader: &mut impl Read, what: &str) -> Result<u32> {
    let mut buf = [0u8; 4];
    read_exact(reader, &mut buf, what)?;
    Ok(u32::from_le_bytes(buf))
}

fn xor_in_place(buf: &mut [u8], byte: u8) {
    for b in buf.iter_mut() {
        *b ^= byte;
    }
}

/// 从 artist 的 `[["歌手A"], ["歌手B"]]` 结构取出歌手并用「、」拼接。
fn join_artist(value: &serde_json::Value) -> String {
    let mut parts: Vec<String> = Vec::new();
    match value {
        serde_json::Value::Array(items) => {
            for item in items {
                let name = match item {
                    serde_json::Value::Array(first) => first.first(),
                    other => Some(other),
                };
                if let Some(serde_json::Value::String(s)) = name {
                    let s = s.trim();
                    if !s.is_empty() {
                        parts.push(s.to_string());
                    }
                }
            }
        }
        serde_json::Value::String(s) if !s.trim().is_empty() => parts.push(s.trim().to_string()),
        _ => {}
    }
    parts.join("、")
}

fn meta_from_json(value: &serde_json::Value) -> Meta {
    let music_name = value
        .get("musicName")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let artist = value.get("artist").map(join_artist).unwrap_or_default();
    let album = value
        .get("album")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let format = value
        .get("format")
        .and_then(|v| v.as_str())
        .map(|s| s.to_lowercase());
    Meta {
        music_name,
        artist,
        album,
        format,
    }
}

/// 解析 NCM 头部：得到密文 keyBox、元数据、输出格式、音频起始偏移与封面。
pub fn parse_header(path: &Path, want_cover: bool) -> Result<Header> {
    let file = File::open(path).map_err(|e| Error(format!("文件无法访问：{e}")))?;
    let file_size = file.metadata()?.len();
    let mut reader = BufReader::new(file);

    let mut magic = [0u8; 8];
    read_exact(&mut reader, &mut magic, "魔数")?;
    if &magic != MAGIC {
        return Err(Error("不是网易云 NCM 文件".into()));
    }
    reader.seek(SeekFrom::Current(2))?;

    let key_len = read_u32(&mut reader, "密钥长度")?;
    if key_len == 0 || key_len > 16 * 1024 * 1024 {
        return Err(Error("NCM 文件损坏（密钥段长度异常）".into()));
    }
    let mut raw_key = vec![0u8; key_len as usize];
    read_exact(&mut reader, &mut raw_key, "密钥")?;
    xor_in_place(&mut raw_key, XOR_KEY_BYTE);

    let plain_key =
        aes_ecb_decrypt(CORE_KEY, &raw_key).map_err(|_| Error("NCM 密钥解析失败".into()))?;
    if plain_key.len() <= KEY_PREFIX.len() || &plain_key[..KEY_PREFIX.len()] != KEY_PREFIX {
        return Err(Error("NCM 密钥解析失败".into()));
    }
    let box_ = build_key_box(&plain_key[KEY_PREFIX.len()..])?;
    let keystream = keystream_256(&box_);

    let meta_len = read_u32(&mut reader, "元数据长度")? as usize;
    let mut meta = None;
    if meta_len > 0 {
        if meta_len > 16 * 1024 * 1024 {
            return Err(Error("NCM 文件损坏（元数据段长度异常）".into()));
        }
        let mut raw_meta = vec![0u8; meta_len];
        read_exact(&mut reader, &mut raw_meta, "元数据")?;
        // 元数据缺失或格式异常不影响音频解密，统一降级为 None。
        if raw_meta.len() > META_PREFIX_LEN {
            xor_in_place(&mut raw_meta, XOR_META_BYTE);
            let b64 = String::from_utf8_lossy(&raw_meta[META_PREFIX_LEN..]).to_string();
            if let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(b64.as_bytes()) {
                if let Ok(plain) = aes_ecb_decrypt(META_KEY, &decoded) {
                    let text = String::from_utf8_lossy(&plain).to_string();
                    let json_text = text.strip_prefix("music:").unwrap_or(&text);
                    if let Ok(value) = serde_json::from_str::<serde_json::Value>(json_text) {
                        meta = Some(meta_from_json(&value));
                    }
                }
            }
        }
    }

    reader.seek(SeekFrom::Current(5))?; // 跳过 CRC32 与保留位
    let cover_frame_len = read_u32(&mut reader, "封面帧长度")? as u64;
    let image_len = read_u32(&mut reader, "封面长度")?;

    let image_start = reader.stream_position()?;
    let mut image = None;
    if image_len > 0 && want_cover && image_len <= MAX_COVER_BYTES {
        let mut buf = vec![0u8; image_len as usize];
        if reader.read_exact(&mut buf).is_ok() {
            image = Some(buf);
        }
    }
    let audio_offset = image_start + cover_frame_len;
    if audio_offset > file_size {
        return Err(Error("NCM 文件不完整（音频段被截断）".into()));
    }

    // 嗅探加密后的音频头，判断输出格式。
    reader.seek(SeekFrom::Start(audio_offset))?;
    let probe_len = std::cmp::min(256, (file_size - audio_offset) as usize);
    let mut head = vec![0u8; probe_len];
    let head_len = reader.read(&mut head)?;
    head.truncate(head_len);
    for (i, b) in head.iter_mut().enumerate() {
        *b ^= keystream[i & 0xff];
    }
    let format = sniff_format(&head, meta.as_ref());

    Ok(Header {
        audio_offset,
        format,
        meta,
        image,
        keystream,
        audio_size: file_size - audio_offset,
    })
}

fn sniff_format(head: &[u8], meta: Option<&Meta>) -> &'static str {
    if head.len() >= 4 && &head[..4] == b"fLaC" {
        return "flac";
    }
    if head.len() >= 3 && head[0] == 0x49 && head[1] == 0x44 && head[2] == 0x33 {
        return "mp3";
    }
    match meta.and_then(|m| m.format.as_deref()) {
        Some("flac") => "flac",
        Some("mp3") => "mp3",
        _ => "mp3",
    }
}

/// 把音频段解密写出到 dst，返回写出的字节数。
pub fn decrypt_to_file(
    src_path: &Path,
    dst_path: &Path,
    header: &Header,
    on_progress: &mut dyn FnMut(u64, u64),
) -> Result<u64> {
    let mut input = BufReader::with_capacity(CHUNK_SIZE, File::open(src_path)?);
    input.seek(SeekFrom::Start(header.audio_offset))?;
    let mut output = File::create(dst_path)?;

    let total = header.audio_size;
    let mut written: u64 = 0;
    let mut buf = vec![0u8; CHUNK_SIZE];
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        for (i, b) in buf[..n].iter_mut().enumerate() {
            *b ^= header.keystream[((written + i as u64) & 0xff) as usize];
        }
        output.write_all(&buf[..n])?;
        written += n as u64;
        on_progress(written, total);
    }
    output.flush()?;
    Ok(written)
}

/// 去掉文件名非法字符，并裁掉结尾的点与空格。
pub fn sanitize_name(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .filter(|c| !BAD_CHARS.contains(c) && !c.is_control())
        .collect();
    cleaned.trim().trim_end_matches(&['.', ' '][..]).to_string()
}

/// 计算输出基础名：优先「歌名 - 歌手」，否则用源文件名。
pub fn build_base_name(source: &Path, meta: Option<&Meta>, rename_by_meta: bool) -> String {
    if rename_by_meta {
        if let Some(meta) = meta {
            if let Some(name) = meta
                .music_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let combined = if meta.artist.is_empty() {
                    name.to_string()
                } else {
                    format!("{name} - {}", meta.artist)
                };
                let cleaned = sanitize_name(&combined);
                if !cleaned.is_empty() {
                    return cleaned;
                }
            }
        }
    }
    let stem = source
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let lower = stem.to_lowercase();
    let trimmed = if lower.ends_with(".mp3") {
        &stem[..stem.len() - 4]
    } else if lower.ends_with(".flac") {
        &stem[..stem.len() - 5]
    } else {
        &stem[..]
    };
    let cleaned = sanitize_name(trimmed);
    if cleaned.is_empty() {
        "未命名".to_string()
    } else {
        cleaned
    }
}

/// 在目标目录里挑一个不冲突的文件名（已存在或在 used 集合里就加序号）。
pub fn unique_path(dir: &Path, base: &str, ext: &str, used: &mut Vec<PathBuf>) -> PathBuf {
    let mut candidate = dir.join(format!("{base}.{ext}"));
    let mut index = 1;
    while candidate.exists() || used.iter().any(|p| p == &candidate) {
        index += 1;
        candidate = dir.join(format!("{base} ({index}).{ext}"));
        if index > 999 {
            break;
        }
    }
    used.push(candidate.clone());
    candidate
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_box_is_permutation() {
        let box_ = build_key_box(b"0123456789abcdef").unwrap();
        let mut sorted = box_.to_vec();
        sorted.sort_unstable();
        let expected: Vec<u8> = (0..=255u8).collect();
        assert_eq!(sorted, expected);
    }

    #[test]
    fn meta_key_is_16_bytes_with_backslash() {
        assert_eq!(META_KEY.len(), 16);
        assert!(META_KEY.contains(&b'\\'));
        assert!(META_KEY.contains(&b'!'));
    }

    #[test]
    fn sanitize_removes_illegal_chars() {
        assert_eq!(sanitize_name("歌名 / 歌手: A?").trim(), "歌名  歌手 A");
        assert_eq!(sanitize_name("名字...  "), "名字");
    }

    #[test]
    fn base_name_uses_meta() {
        let meta = Meta {
            music_name: Some("测试歌曲".into()),
            artist: "A、B".into(),
            ..Default::default()
        };
        let p = Path::new("C:/x/song.mp3.ncm");
        assert_eq!(build_base_name(p, Some(&meta), true), "测试歌曲 - A、B");
        assert_eq!(build_base_name(p, Some(&meta), false), "song");
    }

    #[test]
    fn artist_join_handles_nested_arrays() {
        let v: serde_json::Value = serde_json::from_str(r#"[["歌手A","别名"],["歌手B"]]"#).unwrap();
        assert_eq!(join_artist(&v), "歌手A、歌手B");
    }
}
