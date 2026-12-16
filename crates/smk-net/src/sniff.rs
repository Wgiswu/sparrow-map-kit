//! 瓦片图像格式 magic bytes 嗅探。

use serde::{Deserialize, Serialize};

/// 支持的瓦片图像格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImgFmt {
    /// PNG
    Png,
    /// JPEG
    Jpeg,
    /// WebP
    Webp,
    /// GIF
    Gif,
}

impl ImgFmt {
    /// 文件扩展名（不含点）。
    #[must_use]
    pub const fn ext(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
            Self::Gif => "gif",
        }
    }

    /// 标准 MIME 类型。
    #[must_use]
    pub const fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
            Self::Gif => "image/gif",
        }
    }
}

/// 根据 magic bytes 识别图像格式。
#[must_use]
pub fn sniff(bytes: &[u8]) -> Option<ImgFmt> {
    if bytes.len() >= 4 && bytes[0..4] == [0x89, b'P', b'N', b'G'] {
        return Some(ImgFmt::Png);
    }
    if bytes.len() >= 3 && bytes[0..3] == [0xFF, 0xD8, 0xFF] {
        return Some(ImgFmt::Jpeg);
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(ImgFmt::Webp);
    }
    if bytes.len() >= 4 && &bytes[0..4] == b"GIF8" {
        return Some(ImgFmt::Gif);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniff_formats_and_non_image() {
        assert_eq!(
            sniff(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A]),
            Some(ImgFmt::Png)
        );
        assert_eq!(sniff(&[0xFF, 0xD8, 0xFF, 0xE0]), Some(ImgFmt::Jpeg));
        assert_eq!(sniff(b"RIFF\x00\x00\x00\x00WEBP"), Some(ImgFmt::Webp));
        assert_eq!(sniff(b"GIF89a"), Some(ImgFmt::Gif));
        assert_eq!(sniff(b"<html>error</html>"), None);
        assert_eq!(sniff(b""), None);
    }
}
