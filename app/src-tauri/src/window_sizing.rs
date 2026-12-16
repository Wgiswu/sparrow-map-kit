//! 按当前显示器物理分辨率自动降一档设置主窗口初始尺寸并居中。
//!
//! 典型映射（物理像素）：
//! - 8K (7680×4320) / 5K (5120×2880) → 4K (3840×2160)
//! - 4K (3840×2160)                  → 2K (2560×1440)
//! - 2K (2560×1440) / 3440×1440      → 1080p (1920×1080)
//! - 1080p (1920×1080)               → 900p (1600×900)
//! - 900p (1600×900)                 → 720p (1280×720)

use tauri::{PhysicalPosition, PhysicalSize, Position, Size, WebviewWindow};

/// 标准桌面分辨率阶梯（物理像素，从高到低）。
const RESOLUTION_TIERS: &[(u32, u32)] = &[
    (3840, 2160), // 4K UHD
    (2560, 1440), // 2K QHD
    (1920, 1080), // 1080p FHD
    (1600, 900),  // 900p HD+
    (1280, 720),  // 720p HD
];

const MIN_LOGICAL_WIDTH: f64 = 1024.0;
const MIN_LOGICAL_HEIGHT: f64 = 680.0;
const FRAME_MARGIN_X_LOGICAL: f64 = 8.0;
const FRAME_MARGIN_Y_LOGICAL: f64 = 8.0;

/// 计算后的主窗口物理尺寸与左上角物理坐标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdaptiveWindowRect {
    /// 窗口客户区物理宽度
    pub width: u32,
    /// 窗口客户区物理高度
    pub height: u32,
    /// 窗口左上角物理 X 坐标
    pub x: i32,
    /// 窗口左上角物理 Y 坐标
    pub y: i32,
}

/// 根据显示器物理分辨率、可用工作区（已排除任务栏）与 DPI 缩放比计算「低一档」窗口尺寸并居中。
#[must_use]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn compute_adaptive_window_rect(
    monitor_size: (u32, u32),
    work_pos: (i32, i32),
    work_size: (u32, u32),
    scale_factor: f64,
) -> AdaptiveWindowRect {
    let scale = if scale_factor.is_finite() && scale_factor > 0.25 {
        scale_factor
    } else {
        1.0
    };

    let (mon_w, mon_h) = monitor_size;
    let (work_w, work_h) = work_size;

    // 挑选第一个严格小于当前显示器物理宽高的标准分辨率档位
    let (raw_w, raw_h) = RESOLUTION_TIERS
        .iter()
        .copied()
        .find(|&(tw, th)| tw < mon_w && th < mon_h)
        .unwrap_or_else(|| ((work_w * 90) / 100, (work_h * 90) / 100));

    // 为原生标题栏与边框预留安全边距，防止遮挡任务栏或超出屏幕工作区
    let frame_x = (FRAME_MARGIN_X_LOGICAL * scale).round() as u32;
    let frame_y = (FRAME_MARGIN_Y_LOGICAL * scale).round() as u32;
    let max_w = work_w.saturating_sub(frame_x).max(640);
    let max_h = work_h.saturating_sub(frame_y).max(480);

    // 保障最小逻辑尺寸，防止高 DPI 屏幕下侧栏与画布过窄
    let min_w = ((MIN_LOGICAL_WIDTH * scale).round() as u32).min(max_w);
    let min_h = ((MIN_LOGICAL_HEIGHT * scale).round() as u32).min(max_h);

    let width = raw_w.clamp(min_w, max_w);
    let height = raw_h.clamp(min_h, max_h);

    let outer_w = width.saturating_add(frame_x).min(work_w);
    let outer_h = height.saturating_add(frame_y).min(work_h);

    let offset_x = i32::try_from(work_w.saturating_sub(outer_w) / 2).unwrap_or(0);
    let offset_y = i32::try_from(work_h.saturating_sub(outer_h) / 2).unwrap_or(0);

    AdaptiveWindowRect {
        width,
        height,
        x: work_pos.0.saturating_add(offset_x),
        y: work_pos.1.saturating_add(offset_y),
    }
}

/// 在启动阶段将主窗口按当前显示器分辨率自动设为「低一档」尺寸并居中。
pub fn apply_adaptive_window_size(window: &WebviewWindow) {
    let monitor = window
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| window.primary_monitor().ok().flatten());

    let Some(mon) = monitor else {
        tracing::warn!("startup: 无法获取显示器信息，保持默认窗口尺寸");
        return;
    };

    let mon_size = mon.size();
    let work = mon.work_area();
    let scale = mon.scale_factor();

    let rect = compute_adaptive_window_rect(
        (mon_size.width, mon_size.height),
        (work.position.x, work.position.y),
        (work.size.width, work.size.height),
        scale,
    );

    let _ = window.set_size(Size::Physical(PhysicalSize::new(rect.width, rect.height)));
    let _ = window.set_position(Position::Physical(PhysicalPosition::new(rect.x, rect.y)));

    tracing::info!(
        monitor_w = mon_size.width,
        monitor_h = mon_size.height,
        work_w = work.size.width,
        work_h = work.size.height,
        scale,
        window_w = rect.width,
        window_h = rect.height,
        window_x = rect.x,
        window_y = rect.y,
        "startup: adaptive window size applied"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_down_one_tier_for_common_desktop_resolutions() {
        // 4K -> 2K
        let r4k = compute_adaptive_window_rect((3840, 2160), (0, 0), (3840, 2100), 1.5);
        assert_eq!((r4k.width, r4k.height), (2560, 1440));

        // 2K (100% DPI) -> 1080p
        let r2k = compute_adaptive_window_rect((2560, 1440), (0, 0), (2560, 1400), 1.0);
        assert_eq!((r2k.width, r2k.height), (1920, 1080));

        // 2K (125% DPI) -> 1080p (物理 1920×1080 = 逻辑 1536×864)
        let r2k_125 = compute_adaptive_window_rect((2560, 1440), (0, 0), (2560, 1390), 1.25);
        assert_eq!((r2k_125.width, r2k_125.height), (1920, 1080));

        // 2K 带鱼屏 (3440×1440) -> 1080p
        let r_uw = compute_adaptive_window_rect((3440, 1440), (0, 0), (3440, 1400), 1.0);
        assert_eq!((r_uw.width, r_uw.height), (1920, 1080));

        // 1080p -> 900p
        let r1080 = compute_adaptive_window_rect((1920, 1080), (0, 0), (1920, 1040), 1.0);
        assert_eq!((r1080.width, r1080.height), (1600, 900));

        // 900p -> 720p
        let r900 = compute_adaptive_window_rect((1600, 900), (0, 0), (1600, 860), 1.0);
        assert_eq!((r900.width, r900.height), (1280, 720));

        // 8K -> 4K
        let r8k = compute_adaptive_window_rect((7680, 4320), (0, 0), (7680, 4240), 2.0);
        assert_eq!((r8k.width, r8k.height), (3840, 2160));
    }

    #[test]
    fn clamps_safely_on_small_or_high_dpi_screens_and_centers_on_secondary_monitor() {
        // 小屏幕 1366×768 不会超出工作区
        let small = compute_adaptive_window_rect((1366, 768), (0, 0), (1366, 728), 1.0);
        assert!(small.width <= 1366 - 8);
        assert!(small.height <= 728 - 8);
        assert!(small.x >= 0 && small.y >= 0);

        // 副屏偏移坐标（如右侧 2K 屏起点 x=1920）居中计算正确
        let sec = compute_adaptive_window_rect((2560, 1440), (1920, 0), (2560, 1400), 1.0);
        assert_eq!((sec.width, sec.height), (1920, 1080));
        assert!(sec.x > 1920);
        assert!(sec.y > 0);
    }
}
