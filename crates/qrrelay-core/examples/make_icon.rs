// 生成 macOS 风格应用图标：透明画布 + 圆角深色底 + 白色 QR 字形（与菜单栏图标同构）。
use image::{ImageBuffer, Rgba};
use qrrelay_core::branding::draw_glyph;

fn main() {
    let s = 1024u32;
    let mut img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_pixel(s, s, Rgba([0, 0, 0, 0]));
    let inset = 96u32;
    let radius = 210.0f32;
    let (x0, y0, x1, y1) = (
        inset as f32,
        inset as f32,
        (s - inset) as f32,
        (s - inset) as f32,
    );
    for y in 0..s {
        for x in 0..s {
            let cx = x as f32 + 0.5;
            let cy = y as f32 + 0.5;
            let qx = cx.clamp(x0 + radius, x1 - radius);
            let qy = cy.clamp(y0 + radius, y1 - radius);
            let inside = cx >= x0
                && cx <= x1
                && cy >= y0
                && cy <= y1
                && ((cx - qx).powi(2) + (cy - qy).powi(2)) <= radius * radius;
            if inside {
                let t = (cy - y0) / (y1 - y0);
                let v = 0.16 + 0.06 * (1.0 - t);
                img.put_pixel(
                    x,
                    y,
                    Rgba([
                        (v * 255.0) as u8,
                        (v * 0.92 * 255.0) as u8,
                        (v * 0.78 * 255.0) as u8,
                        255,
                    ]),
                );
            }
        }
    }
    let m = 30u32;
    let glyph = 15 * m; // 450
    let off = (s - glyph) / 2; // 287
    draw_glyph(&mut img, off, off, m, Rgba([245, 243, 236, 255]));
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "crates/qrrelay-desktop/icons/icon.png".into());
    img.save(&out).expect("save icon");
    println!("wrote {out}");
}
