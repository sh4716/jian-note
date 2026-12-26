//! Procedural crisp RGBA & ARGB32 sticky-note app icon generator (zero external assets).

/// Render a 64x64 RGBA sticky-note icon matching the Qt `create_app_icon` design.
pub fn render_app_icon_rgba(paused: bool, size: u32) -> Vec<u8> {
    let w = size as usize;
    let h = size as usize;
    let mut rgba = vec![0u8; w * h * 4];
    let s = size as f32;

    let margin = s * 0.08;
    let bw = s - margin * 2.0;
    let bh = s - margin * 2.0;
    let fold = s * 0.24;
    let radius = s * 0.14;
    let border_w = (s * 0.045).max(1.5);

    let bg = if paused {
        [0xE2u8, 0xE8, 0xF0, 0xFF]
    } else {
        [0xFD, 0xE6, 0x8A, 0xFF]
    };
    let border = if paused {
        [0x64u8, 0x74, 0x8B, 0xFF]
    } else {
        [0xD9, 0x77, 0x06, 0xFF]
    };
    let fold_col = if paused {
        [0xCBu8, 0xD5, 0xE1, 0xFF]
    } else {
        [0xF5, 0x9E, 0x0B, 0xFF]
    };
    let bar_top = if paused {
        [0x94u8, 0xA3, 0xB8, 0xFF]
    } else {
        [0xF5, 0x9E, 0x0B, 0xFF]
    };
    let line_col = if paused {
        [0x64u8, 0x74, 0x8B, 0xFF]
    } else {
        [0x92, 0x40, 0x0E, 0xFF]
    };
    let dot_col = if paused {
        [0xEFu8, 0x44, 0x44, 0xFF]
    } else {
        [0x16, 0xA3, 0x4A, 0xFF]
    };
    let white = [0xFFu8, 0xFF, 0xFF, 0xFF];

    let x0 = margin;
    let y0 = margin;
    let x1 = margin + bw;
    let y1 = margin + bh;

    let dot_r = s * 0.15;
    let dot_cx = s - dot_r - margin * 0.3;
    let dot_cy = dot_r + margin * 0.3;

    let inside_rounded_rect = |px: f32, py: f32, rx0: f32, ry0: f32, rx1: f32, ry1: f32, r: f32| -> bool {
        if px < rx0 || px > rx1 || py < ry0 || py > ry1 {
            return false;
        }
        let r_safe = r
            .min((rx1 - rx0) * 0.5)
            .min((ry1 - ry0) * 0.5)
            .max(0.0);
        let x_lo = rx0 + r_safe;
        let x_hi = (rx1 - r_safe).max(x_lo);
        let y_lo = ry0 + r_safe;
        let y_hi = (ry1 - r_safe).max(y_lo);
        let cx = px.clamp(x_lo, x_hi);
        let cy = py.clamp(y_lo, y_hi);
        let dx = px - cx;
        let dy = py - cy;
        dx * dx + dy * dy <= r_safe * r_safe
    };

    for y in 0..h {
        for x in 0..w {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let mut col = [0u8, 0, 0, 0];

            // Note body minus folded bottom-right triangle
            let in_rect = inside_rounded_rect(px, py, x0, y0, x1, y1, radius);
            let cut_diag = (px - (x1 - fold)) + (py - (y1 - fold)) > fold;
            if in_rect && !cut_diag {
                let in_inner = inside_rounded_rect(
                    px,
                    py,
                    x0 + border_w,
                    y0 + border_w,
                    x1 - border_w,
                    y1 - border_w,
                    (radius - border_w).max(1.0),
                );
                let near_diag = (px - (x1 - fold)) + (py - (y1 - fold)) > fold - border_w * 1.3;
                col = if in_inner && !near_diag { bg } else { border };

                // Fold triangle
                if px >= x1 - fold && py >= y1 - fold && !cut_diag {
                    col = fold_col;
                }

                // Header accent bar
                if inside_rounded_rect(
                    px,
                    py,
                    margin + s * 0.14,
                    margin + s * 0.17,
                    margin + s * 0.14 + bw * 0.58,
                    margin + s * 0.25,
                    s * 0.04,
                ) {
                    col = bar_top;
                }

                // Two text lines
                for (idx, ratio) in [0.68f32, 0.52].iter().enumerate() {
                    let ly = margin + s * (0.36 + idx as f32 * 0.16);
                    if inside_rounded_rect(
                        px,
                        py,
                        margin + s * 0.14,
                        ly,
                        margin + s * 0.14 + bw * ratio,
                        ly + s * 0.07,
                        s * 0.035,
                    ) {
                        col = line_col;
                    }
                }
            }

            // Status dot top-right
            let ddx = px - dot_cx;
            let ddy = py - dot_cy;
            let dist_sq = ddx * ddx + ddy * ddy;
            if dist_sq <= (dot_r * 1.15).powi(2) {
                col = white;
            }
            if dist_sq <= (dot_r * 0.82).powi(2) {
                col = dot_col;
            }

            let idx = (y * w + x) * 4;
            rgba[idx..idx + 4].copy_from_slice(&col);
        }
    }

    rgba
}

/// Convert RGBA pixels to ARGB32 network byte order (required by Linux StatusNotifierItem / ksni).
#[cfg(target_os = "linux")]
pub fn rgba_to_argb_network(rgba: &[u8]) -> Vec<u8> {
    let mut argb = Vec::with_capacity(rgba.len());
    for px in rgba.chunks_exact(4) {
        argb.push(px[3]); // A
        argb.push(px[0]); // R
        argb.push(px[1]); // G
        argb.push(px[2]); // B
    }
    argb
}
