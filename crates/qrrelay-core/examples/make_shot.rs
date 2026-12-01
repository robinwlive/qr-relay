//! 造一张“手机截图”：大画布上放一个二维码，用来验证桌面端识别与裁剪。
//!
//! cargo run -p qrrelay-core --example make_shot -- "https://example.com" /tmp/shot.png

use image::{GrayImage, Luma};

fn main() {
    let text = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "https://example.com/login".into());
    let out = std::env::args()
        .nth(2)
        .unwrap_or_else(|| "/tmp/qrrelay-shot.png".into());
    let qr = qrrelay_core::qr_png(&text, 320).expect("生成二维码");
    let qr_img = image::load_from_memory(&qr).expect("加载二维码").to_luma8();
    let mut canvas = GrayImage::from_pixel(1170, 2532, Luma([250]));
    // 二维码压在屏幕中央偏下，模拟公众号助手的登录页
    image::imageops::overlay(&mut canvas, &qr_img, 360, 1100);
    for i in 0..6 {
        let y = 300 + i * 46;
        for x in 320..850 {
            canvas.put_pixel(x, y, Luma([80 + (i as u8) * 10]));
            canvas.put_pixel(x, y + 1, Luma([80]));
        }
    }
    canvas.save(&out).expect("保存截图");
    println!("已生成 {out}（{}x{}）", canvas.width(), canvas.height());
}
