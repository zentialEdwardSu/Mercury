use crate::{err, selection::TILES, Result};
use hayro::{
    hayro_syntax::Pdf, vello_cpu::color::palette::css::WHITE, PixmapSettings, RenderCache,
};
use std::{fs, io::Write, path::Path};

// Render the exact subset just converted, including the printable ink
// appearances. Slot numbers are local to the current screen.
pub fn render(path: &Path, expected: usize) -> Result<()> {
    let pdf = Pdf::new(crate::read_input(path)?).map_err(|_| err("PREVIEW_PDF"))?;
    if pdf.pages().len() != expected || !(1..=TILES).contains(&expected) {
        return Err(err("PREVIEW_COUNT"));
    }
    let cache = RenderCache::new();
    for (slot, page) in pdf.pages().iter().enumerate() {
        let (w, h) = page.render_dimensions();
        let scale = (432.0 / w).min(560.0 / h);
        if !scale.is_finite() || !(w * scale >= 1.0 && h * scale >= 1.0) {
            continue;
        }
        let pixmap = hayro::render(
            page,
            &cache,
            &Default::default(),
            &Default::default(),
            &PixmapSettings {
                x_scale: scale,
                y_scale: scale,
                bg_color: WHITE,
            },
        );
        let png = pixmap.into_png().map_err(|_| err("PREVIEW_PNG"))?;
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(path.with_file_name(format!("{slot}.png")))?
            .write_all(&png)?;
    }
    Ok(())
}
