//! 下载选项：链接归一化、清晰度/格式选择器、文件名模板翻译。

use std::path::Path;

use regex::Regex;

pub const DEFAULT_FILENAME_TEMPLATE: &str = "{title} [{bvid}].{format}";
pub const QUALITY_HEIGHTS: [i32; 7] = [360, 480, 720, 1080, 1440, 2160, 4320];

fn template_fields(name: &str) -> Option<&'static str> {
    Some(match name {
        "original" => "title",
        "title" => "title",
        "part" => "section_title",
        "page" => "playlist_index",
        "bvid" => "id",
        "aid" => "aid",
        "cid" => "cid",
        "owner" => "uploader",
        "format" => "ext",
        _ => return None,
    })
}

/// 把用户粘贴的文本归一化成可下载的链接。
pub fn normalized_media_url(raw: &str) -> String {
    let text = raw.trim();
    if text.is_empty() {
        return String::new();
    }
    let url_re = Regex::new(
        r#"(?i)https?://[^\s"'<>【】「」，。！？；：（）《》\x{3000}-\x{303F}\x{FF00}-\x{FFEF}]+"#,
    )
    .unwrap();
    if let Some(m) = url_re.find(text) {
        let trailing = Regex::new(r#"[。，！？；：、）\]\}"']+$"#).unwrap();
        return trailing.replace(m.as_str(), "").trim().to_string();
    }
    let bv_re = Regex::new(r"(?i)\b(BV[0-9A-Za-z]{8,12})\b").unwrap();
    if let Some(caps) = bv_re.captures(text) {
        let bvid = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        return format!("https://www.bilibili.com/video/BV{}", &bvid[2..]);
    }
    let av_re = Regex::new(r"(?i)\bav(\d{2,})\b").unwrap();
    if let Some(caps) = av_re.captures(text) {
        let aid = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        return format!("https://www.bilibili.com/video/av{aid}");
    }
    let b23_re = Regex::new(r"(?i)\bb23\.tv/[0-9A-Za-z]+").unwrap();
    if let Some(m) = b23_re.find(text) {
        return format!("https://{}", m.as_str());
    }
    text.to_string()
}

pub fn clamp_height(value: i64) -> i32 {
    if QUALITY_HEIGHTS.contains(&(value as i32)) {
        value as i32
    } else {
        2160
    }
}

pub fn clamp_concurrent(value: i64) -> i32 {
    let rounded = (value as f64).round() as i64;
    rounded.clamp(1, 10) as i32
}

pub fn video_selector(height: i64) -> String {
    let h = clamp_height(if height == 0 { 1080 } else { height });
    format!(
        "bv*[height<={h}][vcodec^=avc1][ext=mp4]+ba[ext=m4a]/bv*[height<={h}][ext=mp4]+ba[ext=m4a]/bv*[height<={h}]+ba/b[height<={h}]/b"
    )
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct AudioChoice {
    pub format: String,
    pub selector: String,
    pub label: String,
}

pub fn audio_choice(format: &str) -> AudioChoice {
    let fmt = match format {
        "original" | "m4a" | "mp3" | "wav" => format,
        _ => "m4a",
    };
    let selector = match fmt {
        "m4a" => "ba[ext=m4a]/ba",
        _ => "ba/bestaudio",
    };
    let label = match fmt {
        "original" => "仅音频 · 原始格式",
        "m4a" => "仅音频 · M4A",
        "mp3" => "仅音频 · MP3 320k",
        _ => "仅音频 · WAV",
    };
    AudioChoice {
        format: fmt.to_string(),
        selector: selector.to_string(),
        label: label.to_string(),
    }
}

fn literal_template_part(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '%' => out.push_str("%%"),
            '<' | '>' | ':' | '"' | '|' | '?' | '*' => out.push('_'),
            c if (c as u32) < 0x20 => out.push('_'),
            c => out.push(c),
        }
    }
    out
}

/// 把界面上的 `{title} [{bvid}].{format}` 翻译成 yt-dlp 的 `%(...)s` 模板。
pub fn translate_filename_template(output_dir: &str, raw_template: &str) -> Result<String, String> {
    let template = if raw_template.trim().is_empty() {
        DEFAULT_FILENAME_TEMPLATE
    } else {
        raw_template.trim()
    };
    if template.is_empty() {
        return Err("文件名模板不能为空".into());
    }
    if template.chars().count() > 180 {
        return Err("文件名模板不能超过 180 个字符".into());
    }
    if template.contains('\\') || template.contains('/') {
        return Err("文件名模板只能包含文件名，不能包含路径分隔符".into());
    }

    let re = Regex::new(r"(?i)\{([a-z]+)\}").unwrap();
    let mut result = String::new();
    let mut cursor = 0usize;
    for caps in re.captures_iter(template) {
        let whole = caps.get(0).unwrap();
        result.push_str(&literal_template_part(&template[cursor..whole.start()]));
        let name = caps.get(1).unwrap().as_str().to_lowercase();
        match template_fields(&name) {
            Some(field) => result.push_str(&format!("%({field})s")),
            None => return Err(format!("不支持的模板变量：{}", whole.as_str())),
        }
        cursor = whole.end();
    }
    result.push_str(&literal_template_part(&template[cursor..]));

    if result.contains('{') || result.contains('}') {
        return Err("文件名模板的花括号不完整".into());
    }
    if !Regex::new(r"(?i)\{format\}").unwrap().is_match(template) {
        result.push_str(".%(ext)s");
    }
    if result.is_empty() || result == ".%(ext)s" {
        return Err("文件名模板需要包含标题或其他名称变量".into());
    }
    Ok(Path::new(output_dir)
        .join(result)
        .to_string_lossy()
        .to_string())
}

/// 合集名做文件名安全化。
pub fn sanitize_folder(name: &str) -> String {
    let bad = Regex::new(r#"[<>:"/\\|?*\x00-\x1F]"#).unwrap();
    let trailing = Regex::new(r"[. ]+$").unwrap();
    let base = if name.trim().is_empty() {
        "合集"
    } else {
        name
    };
    let cleaned = bad.replace_all(base, "_");
    let cleaned = trailing.replace_all(&cleaned, "");
    let cleaned: String = cleaned.trim().chars().take(80).collect();
    if cleaned.is_empty() {
        "合集".to_string()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_normalization() {
        assert_eq!(
            normalized_media_url("看这个 BV1xx411c7mD 不错"),
            "https://www.bilibili.com/video/BV1xx411c7mD"
        );
        assert_eq!(
            normalized_media_url("https://www.bilibili.com/video/BV1xx411c7mD?p=2，"),
            "https://www.bilibili.com/video/BV1xx411c7mD?p=2"
        );
        assert_eq!(
            normalized_media_url("av12345"),
            "https://www.bilibili.com/video/av12345"
        );
        assert_eq!(normalized_media_url("  "), "");
    }

    #[test]
    fn template_translation() {
        let out = translate_filename_template("D:/videos", "{title} [{bvid}].{format}").unwrap();
        assert!(out.ends_with("%(title)s [%(id)s].%(ext)s"));
        let out = translate_filename_template("D:/videos", "只有标题 {title}").unwrap();
        assert!(out.ends_with("%(title)s.%(ext)s"));
        assert!(translate_filename_template("D:/v", "{nope}").is_err());
        assert!(translate_filename_template("D:/v", "a/b").is_err());
        assert!(translate_filename_template("D:/v", "{title}{").is_err());
    }

    #[test]
    fn selectors_and_clamps() {
        assert_eq!(clamp_height(1080), 1080);
        assert_eq!(clamp_height(999), 2160);
        assert_eq!(clamp_concurrent(0), 1);
        assert_eq!(clamp_concurrent(99), 10);
        assert!(video_selector(720).contains("height<=720"));
        assert_eq!(audio_choice("mp3").format, "mp3");
        assert_eq!(audio_choice("weird").format, "m4a");
    }

    #[test]
    fn folder_sanitizing() {
        assert_eq!(sanitize_folder("合集:第一季"), "合集_第一季");
        assert_eq!(sanitize_folder(""), "合集");
        assert_eq!(sanitize_folder("名字... "), "名字");
    }
}
