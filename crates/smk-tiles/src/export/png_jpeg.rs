//! 流式 PNG / JPEG 拼接写出，以及地理参考坐标文件（`.pgw`/`.jgw`）与 EPSG:3857 `.prj`。

use image::codecs::jpeg::JpegEncoder;
use smk_core::{AppError, ErrorCode};
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

/// 与 GDAL 导出的 EPSG:3857 一致的标准 ESRI WKT 字符串。
pub const EPSG_3857_ESRI_WKT: &str = r#"PROJCS["WGS_1984_Web_Mercator_Auxiliary_Sphere",GEOGCS["GCS_WGS_1984",DATUM["D_WGS_1984",SPHEROID["WGS_1984",6378137.0,298.257223563]],PRIMEM["Greenwich",0.0],UNIT["Degree",0.0174532925199433]],PROJECTION["Mercator_Auxiliary_Sphere"],PARAMETER["False_Easting",0.0],PARAMETER["False_Northing",0.0],PARAMETER["Central_Meridian",0.0],PARAMETER["Standard_Parallel_1",0.0],PARAMETER["Auxiliary_Sphere_Type",0.0],UNIT["Meter",1.0]]"#;

/// 写出 `.pgw` / `.jgw` 世界文件与同名 `.prj` 投影文件。
pub fn write_world_and_prj(
    image_path: &Path,
    world_ext: &str,
    res: f64,
    minx: f64,
    maxy: f64,
) -> Result<(PathBuf, PathBuf), AppError> {
    let world_path = image_path.with_extension(world_ext);
    let prj_path = image_path.with_extension("prj");

    let world_content = format!(
        "{res:.12}\n0.000000000000\n0.000000000000\n{neg_res:.12}\n{cx:.12}\n{cy:.12}\n",
        neg_res = -res,
        cx = minx + res * 0.5,
        cy = maxy - res * 0.5,
    );
    std::fs::write(&world_path, world_content).map_err(|e| {
        AppError::new(ErrorCode::Io, "写入坐标世界文件失败").with_detail(e.to_string())
    })?;
    std::fs::write(&prj_path, EPSG_3857_ESRI_WKT).map_err(|e| {
        AppError::new(ErrorCode::Io, "写入 .prj 投影文件失败").with_detail(e.to_string())
    })?;

    Ok((world_path, prj_path))
}

/// 恒定低内存流式 PNG 写出器（每次接收一个 256px 高的 RGBA8 读带）。
pub struct StreamingPngWriter {
    writer: png::StreamWriter<'static, BufWriter<File>>,
}

impl StreamingPngWriter {
    /// 创建并写入 PNG 文件头。
    pub fn create(path: &Path, width: u32, height: u32) -> Result<Self, AppError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                AppError::new(ErrorCode::Io, "创建输出目录失败").with_detail(e.to_string())
            })?;
        }
        let file = File::create(path).map_err(|e| {
            AppError::new(ErrorCode::Io, "创建 PNG 输出文件失败").with_detail(e.to_string())
        })?;
        let buf = BufWriter::with_capacity(256 * 1024, file);
        let mut encoder = png::Encoder::new(buf, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        encoder.set_filter(png::Filter::Adaptive);

        let header_writer = encoder.write_header().map_err(|e| {
            AppError::new(ErrorCode::Io, "写入 PNG 头失败").with_detail(e.to_string())
        })?;
        let writer = header_writer.into_stream_writer().map_err(|e| {
            AppError::new(ErrorCode::Io, "初始化流式 PNG 写入器失败").with_detail(e.to_string())
        })?;
        Ok(Self { writer })
    }

    /// 顺序写入一个读带的 RGBA 字节流。
    pub fn write_band(&mut self, rgba: &[u8]) -> Result<(), AppError> {
        use std::io::Write;
        self.writer.write_all(rgba).map_err(|e| {
            AppError::new(ErrorCode::Io, "写入 PNG 像素带失败").with_detail(e.to_string())
        })
    }

    /// 完成并刷盘关闭 PNG 文件。
    pub fn finish(self) -> Result<(), AppError> {
        self.writer.finish().map_err(|e| {
            AppError::new(ErrorCode::Io, "收尾 PNG 文件失败").with_detail(e.to_string())
        })?;
        Ok(())
    }
}

/// 整图 RGB 缓冲写出 JPEG（调用前必须通过 `export_check` 内存与 65535 尺寸检查）。
pub struct BufferedJpegWriter {
    width: u32,
    height: u32,
    quality: u8,
    bg_rgb: [u8; 3],
    rgb: Vec<u8>,
}

impl BufferedJpegWriter {
    /// 按尺寸预分配整图 RGB 缓冲。
    pub fn new(width: u32, height: u32, quality: u8, bg_rgb: [u8; 3]) -> Result<Self, AppError> {
        let cap = usize::try_from(width)
            .ok()
            .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)))
            .and_then(|px| px.checked_mul(3))
            .ok_or_else(|| AppError::new(ErrorCode::TooLarge, "JPEG 输出尺寸溢出"))?;
        Ok(Self {
            width,
            height,
            quality: quality.clamp(50, 100),
            bg_rgb,
            rgb: Vec::with_capacity(cap),
        })
    }

    /// 将 RGBA8 读带按背景色混合后追加至 RGB 缓冲。
    pub fn push_band(&mut self, rgba: &[u8]) {
        let [br, bg, bb] = self.bg_rgb;
        for px in rgba.as_chunks::<4>().0 {
            let a = u16::from(px[3]);
            if a == 255 {
                self.rgb.push(px[0]);
                self.rgb.push(px[1]);
                self.rgb.push(px[2]);
            } else if a == 0 {
                self.rgb.push(br);
                self.rgb.push(bg);
                self.rgb.push(bb);
            } else {
                let inv = 255 - a;
                let r = ((u16::from(px[0]) * a + u16::from(br) * inv + 127) / 255) as u8;
                let g = ((u16::from(px[1]) * a + u16::from(bg) * inv + 127) / 255) as u8;
                let b = ((u16::from(px[2]) * a + u16::from(bb) * inv + 127) / 255) as u8;
                self.rgb.push(r);
                self.rgb.push(g);
                self.rgb.push(b);
            }
        }
    }

    /// 编码并写出 JPEG 文件。
    pub fn finish(self, path: &Path) -> Result<(), AppError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                AppError::new(ErrorCode::Io, "创建输出目录失败").with_detail(e.to_string())
            })?;
        }
        let file = File::create(path).map_err(|e| {
            AppError::new(ErrorCode::Io, "创建 JPEG 输出文件失败").with_detail(e.to_string())
        })?;
        let mut buf = BufWriter::with_capacity(256 * 1024, file);
        let mut enc = JpegEncoder::new_with_quality(&mut buf, self.quality);
        enc.encode(
            &self.rgb,
            self.width,
            self.height,
            image::ExtendedColorType::Rgb8,
        )
        .map_err(|e| AppError::new(ErrorCode::Io, "编码 JPEG 失败").with_detail(e.to_string()))?;
        Ok(())
    }
}
