//! Writes `assets/hearth.ico` and `assets/hearth-icon.png` from the mark.

use std::path::Path;

fn main() -> std::io::Result<()> {
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    hearth_icon::write_ico(&assets.join("hearth.ico"))?;
    std::fs::write(assets.join("hearth-icon.png"), hearth_icon::png_bytes(512, &hearth_icon::raster(512)))
}
