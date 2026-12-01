// 品牌字形：菜单栏模板图标与应用图标共用同一套 QR 字形，保证“正/反白”两个版本完全同构。
// 字形 = 三个 7 模块定位角（互相隔 1 模块）+ 右下 7×7 区域里的“>”箭头（接力/传过去）。
use image::{Rgba, RgbaImage};

/// 字形总宽 = 7 + 1 + 7 = 15 个模块。
pub const GLYPH_MODULES: u32 = 15;

/// 右下 7×7 区域的“>”箭头（行优先；三模块粗的折线，尖端贴右缘，指向右侧）。
/// 每个模块画成带间隙的小方块，读起来像二维码的数据点。
pub const CHEVRON: [[bool; 7]; 7] = [
    [true, true, true, false, false, false, false],
    [false, true, true, true, false, false, false],
    [false, false, true, true, true, true, false],
    [false, false, true, true, true, true, true],
    [false, false, true, true, true, true, true],
    [false, true, true, true, false, false, false],
    [true, true, true, false, false, false, false],
];

fn rect(img: &mut RgbaImage, x0: u32, y0: u32, w: u32, h: u32, c: Rgba<u8>) {
    let (iw, ih) = (img.width(), img.height());
    for y in y0..y0 + h {
        for x in x0..x0 + w {
            if x < iw && y < ih {
                img.put_pixel(x, y, c);
            }
        }
    }
}

fn finder(img: &mut RgbaImage, ox: u32, oy: u32, m: u32, c: Rgba<u8>) {
    rect(img, ox, oy, 7 * m, m, c);
    rect(img, ox, oy + 6 * m, 7 * m, m, c);
    rect(img, ox, oy, m, 7 * m, c);
    rect(img, ox + 6 * m, oy, m, 7 * m, c);
    rect(img, ox + 2 * m, oy + 2 * m, 3 * m, 3 * m, c);
}

/// 在 (ox, oy) 处按模块边长 m 画完整字形；调用方保证画布放得下 15m。
pub fn draw_glyph(img: &mut RgbaImage, ox: u32, oy: u32, m: u32, c: Rgba<u8>) {
    finder(img, ox, oy, m, c);
    finder(img, ox, oy + 8 * m, m, c);
    finder(img, ox + 8 * m, oy, m, c);
    let bx = ox + 8 * m;
    let by = oy + 8 * m;
    // 每个模块内缩 12%，模块之间留出缝，远看是箭头，近看是一颗颗小方块。
    let inset = (m * 12 / 100).max(if m > 2 { 1 } else { 0 });
    let side = m - inset * 2;
    for (j, row) in CHEVRON.iter().enumerate() {
        for (i, on) in row.iter().enumerate() {
            if *on {
                rect(
                    img,
                    bx + i as u32 * m + inset,
                    by + j as u32 * m + inset,
                    side,
                    side,
                    c,
                );
            }
        }
    }
}
