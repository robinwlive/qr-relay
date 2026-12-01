//! 二维码处理：桌面端负责识别、裁剪、整数倍放大；以及配对二维码生成。

use image::{DynamicImage, ImageFormat, Luma};
use std::error::Error;
use std::io::Cursor;

pub struct Crop {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub text: String,
}

/// 把任意图片（PNG/JPEG）规整成 PNG，返回尺寸。手机端已经裁好时用这个。
pub fn ensure_png(bytes: &[u8]) -> Result<(Vec<u8>, u32, u32), Box<dyn Error + Send + Sync>> {
    let img = image::load_from_memory(bytes)?;
    let (width, height) = (img.width(), img.height());
    let png = encode_png(img)?;
    Ok((png, width, height))
}

/// 只读尺寸，不转码。
pub fn image_info(bytes: &[u8]) -> Result<(u32, u32), Box<dyn Error + Send + Sync>> {
    let img = image::load_from_memory(bytes)?;
    Ok((img.width(), img.height()))
}

/// 从任意截图里找二维码。找到就裁到二维码外框（含静区）并整数倍放大。
/// 返回 `Ok(None)` 表示图里没有二维码。
/// 单个候选定位格的排序键：面积、包围盒、位置索引。
type Candidate = (usize, (i32, i32, i32, i32), i64);

pub fn decode_and_crop(bytes: &[u8]) -> Result<Option<Crop>, Box<dyn Error + Send + Sync>> {
    let img = image::load_from_memory(bytes)?.to_luma8();
    let mut prepared = rqrr::PreparedImage::prepare(img.clone());
    let grids = prepared.detect_grids();
    if grids.is_empty() {
        return Ok(None);
    }

    let mut best: Option<Candidate> = None;
    for (index, grid) in grids.iter().enumerate() {
        let points = grid.bounds;
        let x0 = points.iter().map(|p| p.x).min().unwrap_or(0);
        let y0 = points.iter().map(|p| p.y).min().unwrap_or(0);
        let x1 = points.iter().map(|p| p.x).max().unwrap_or(0);
        let y1 = points.iter().map(|p| p.y).max().unwrap_or(0);
        let area = (x1.saturating_sub(x0) as i64) * (y1.saturating_sub(y0) as i64);
        if best.as_ref().map(|b| area > b.2).unwrap_or(true) {
            best = Some((index, (x0, y0, x1, y1), area));
        }
    }
    let Some((index, bounds, _)) = best else {
        return Ok(None);
    };
    let grid = &grids[index];
    let (_, text) = grid
        .decode()
        .map_err(|e| std::io::Error::other(format!("二维码解码失败：{e}")))?;

    let (x0i, y0i, x1i, y1i) = bounds;
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    let x0 = x0i.clamp(0, iw) as u32;
    let y0 = y0i.clamp(0, ih) as u32;
    let x1 = x1i.clamp(0, iw) as u32;
    let y1 = y1i.clamp(0, ih) as u32;
    let (iw, ih) = (img.width(), img.height());
    let w = x1.saturating_sub(x0).max(1);
    let h = y1.saturating_sub(y0).max(1);
    let margin = ((w.min(h) as f32) * 0.14).max(8.0) as u32;
    let cx0 = x0.saturating_sub(margin);
    let cy0 = y0.saturating_sub(margin);
    let cx1 = (x1 + margin).min(iw);
    let cy1 = (y1 + margin).min(ih);
    let cw = cx1.saturating_sub(cx0).max(1);
    let ch = cy1.saturating_sub(cy0).max(1);

    let cropped = image::imageops::crop_imm(&img, cx0, cy0, cw, ch).to_image();

    // 整数倍放大：模块边界保持像素对齐，扫起来更稳。
    let min_side = cw.min(ch).max(1);
    let factor = 760_u32.div_ceil(min_side).clamp(1, 4);
    let out = if factor > 1 {
        image::imageops::resize(
            &cropped,
            cw * factor,
            ch * factor,
            image::imageops::FilterType::Nearest,
        )
    } else {
        cropped
    };

    let (ow, oh) = (out.width(), out.height());
    let png = encode_png(DynamicImage::ImageLuma8(out))?;
    Ok(Some(Crop {
        png,
        width: ow,
        height: oh,
        text,
    }))
}

/// 生成配对二维码 PNG。`min_dim` 是最小边长（像素）。
pub fn qr_png(text: &str, min_dim: u32) -> Result<Vec<u8>, Box<dyn Error + Send + Sync>> {
    let code = qrcode::QrCode::new(text.as_bytes())?;
    let image = code
        .render::<Luma<u8>>()
        .min_dimensions(min_dim, min_dim)
        .quiet_zone(true)
        .build();
    encode_png(DynamicImage::ImageLuma8(image))
}

fn encode_png(img: DynamicImage) -> Result<Vec<u8>, Box<dyn Error + Send + Sync>> {
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qr_roundtrip() {
        let png = qr_png("hello qrrelay", 240).unwrap();
        let crop = decode_and_crop(&png).unwrap().expect("should find qr");
        assert_eq!(crop.text, "hello qrrelay");
        assert!(crop.width > 240);
    }
}
