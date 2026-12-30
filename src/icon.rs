use std::io::Cursor;

use cpui::Bitmap;

/// Decodes the largest frame of the embedded `src/icon.ico` into a CPUI bitmap.
pub fn load_app_icon() -> Option<Bitmap> {
    let dir = ico::IconDir::read(Cursor::new(include_bytes!("icon.ico"))).ok()?;
    let entry = dir
        .entries()
        .iter()
        .max_by_key(|e| e.width().max(e.height()))?;
    let image = entry.decode().ok()?;
    Bitmap::from_rgba(image.width(), image.height(), image.rgba_data().to_vec())
}
