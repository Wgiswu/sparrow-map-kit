//! Bing Maps Quadkey 编解码。

use crate::error::GeoError;
use crate::types::TileCoord;

/// 将 XYZ 瓦片坐标编码为 Bing Quadkey。
#[must_use]
pub fn quadkey(t: TileCoord) -> String {
    if t.z == 0 {
        return String::new();
    }
    let mut out = String::with_capacity(usize::from(t.z));
    for i in (1..=t.z).rev() {
        let mask = 1u32 << (i - 1);
        let mut digit = 0u8;
        if (t.x & mask) != 0 {
            digit += 1;
        }
        if (t.y & mask) != 0 {
            digit += 2;
        }
        out.push(char::from(b'0' + digit));
    }
    out
}

/// 将 Bing Quadkey 解码为 XYZ 瓦片坐标。
pub fn from_quadkey(q: &str) -> Result<TileCoord, GeoError> {
    let z = u8::try_from(q.len())
        .map_err(|_| GeoError::InvalidArgument("Quadkey 长度超出限制".to_owned()))?;
    if z > 24 {
        return Err(GeoError::InvalidArgument(format!(
            "Quadkey 级别 {z} 超出支持范围 (0..=24)"
        )));
    }
    let mut x = 0u32;
    let mut y = 0u32;
    for (idx, ch) in q.bytes().enumerate() {
        let shift = usize::from(z) - 1 - idx;
        let mask = 1u32 << shift;
        match ch {
            b'0' => {}
            b'1' => x |= mask,
            b'2' => y |= mask,
            b'3' => {
                x |= mask;
                y |= mask;
            }
            _ => {
                return Err(GeoError::InvalidArgument(format!(
                    "Quadkey 包含非法字符: {}",
                    char::from(ch)
                )));
            }
        }
    }
    Ok(TileCoord { z, x, y })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bing_official_example() {
        let t = TileCoord { z: 3, x: 3, y: 5 };
        assert_eq!(quadkey(t), "213");
        assert_eq!(from_quadkey("213").expect("decode"), t);
    }
}
