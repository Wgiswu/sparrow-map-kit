//! 缩放级别规格字符串解析（如 `"10-15"`、`"8,10,12"`、`"10-12,15"`）。

use smk_core::{AppError, ErrorCode};

/// 解析缩放级别字符串，返回升序去重的级别列表。
pub fn parse_zoom_spec(spec: &str) -> Result<Vec<u8>, AppError> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Err(AppError::new(
            ErrorCode::InvalidArgument,
            "缩放级别规格不能为空",
        ));
    }

    let mut zooms = Vec::new();
    for part in trimmed.split(',') {
        let part = part.trim();
        if part.is_empty() {
            return Err(AppError::new(
                ErrorCode::InvalidArgument,
                format!("无效的缩放级别片段: {spec}"),
            ));
        }
        if let Some((a_str, b_str)) = part.split_once('-') {
            let a: u8 = a_str.trim().parse().map_err(|_| {
                AppError::new(ErrorCode::InvalidArgument, format!("无效起始级别: {a_str}"))
            })?;
            let b: u8 = b_str.trim().parse().map_err(|_| {
                AppError::new(ErrorCode::InvalidArgument, format!("无效结束级别: {b_str}"))
            })?;
            if a > b || b > 24 {
                return Err(AppError::new(
                    ErrorCode::InvalidArgument,
                    format!("缩放级别范围非法: {part}（有效范围 0..=24）"),
                ));
            }
            zooms.extend(a..=b);
        } else {
            let z: u8 = part.parse().map_err(|_| {
                AppError::new(ErrorCode::InvalidArgument, format!("无效缩放级别: {part}"))
            })?;
            if z > 24 {
                return Err(AppError::new(
                    ErrorCode::InvalidArgument,
                    format!("缩放级别 {z} 超出范围 0..=24"),
                ));
            }
            zooms.push(z);
        }
    }

    zooms.sort_unstable();
    zooms.dedup();
    Ok(zooms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ranges_and_lists() {
        assert_eq!(
            parse_zoom_spec("10-12,15,11").expect("parse"),
            vec![10, 11, 12, 15]
        );
        assert_eq!(
            parse_zoom_spec("8, 10, 12").expect("parse"),
            vec![8, 10, 12]
        );
        assert!(parse_zoom_spec("15-10").is_err());
        assert!(parse_zoom_spec("0-25").is_err());
        assert!(parse_zoom_spec("").is_err());
    }
}
