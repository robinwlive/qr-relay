// 生成 macOS 菜单栏模板图标：透明底 + 黑色 QR 字形（模板图标只看 alpha）。
// 44x44 = 22pt @2x；字形 15 模块，模块 2px → 30px，居中留 7px 边距。
use image::{ImageBuffer, Rgba};
use qrrelay_core::branding::draw_glyph;

fn main() {
    let s = 44u32;
    let m = 2u32;
    let mut img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_pixel(s, s, Rgba([0, 0, 0, 0]));
    let glyph = 15 * m;
    let off = (s - glyph) / 2;
    draw_glyph(&mut img, off, off, m, Rgba([0, 0, 0, 255]));
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "crates/qrrelay-desktop/icons/tray.png".into());
    img.save(&out).expect("save tray icon");
    println!("wrote {out}");
}
