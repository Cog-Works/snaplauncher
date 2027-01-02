//! The branded pieces of the setup window: the SnapLauncher mark and the dark
//! backdrop with its orange glow and halftone dots.
use zgx::svg::SvgData;

/// The SnapLauncher magnifier mark, matching the application icon.
pub const MARK: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><defs><linearGradient id="lens" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#ffa07a"/><stop offset="1" stop-color="#ff6f43"/></linearGradient></defs><circle cx="26" cy="25" r="15.5" fill="none" stroke="url(#lens)" stroke-width="8.5"/><path d="M38 37L53 52" fill="none" stroke="url(#lens)" stroke-width="8.5" stroke-linecap="round"/><circle cx="21" cy="19.5" r="4.2" fill="#ffd0b5"/></svg>"##;

/// A backdrop `width` by `height`: near-black, warm orange light in the bottom
/// corners and top right, and halftone dots that fade toward the middle.
pub fn backdrop(width: f32, height: f32) -> String {
    use std::fmt::Write;
    const STEP: usize = 7;
    const BAYER: [[f32; 4]; 4] = [
        [0., 8., 2., 10.],
        [12., 4., 14., 6.],
        [3., 11., 1., 9.],
        [15., 7., 13., 5.],
    ];
    let mut paths = [String::new(), String::new(), String::new()];
    for (row, y) in (4..height as usize).step_by(STEP).enumerate() {
        for (column, x) in (4..width as usize).step_by(STEP).enumerate() {
            let (fx, fy) = (x as f32, y as f32);
            // SnapLauncher's panel puts its halftone dots in the bottom corners.
            let left = 1. - (fx / 330.).hypot((height - fy) / 235.);
            let right = 1. - ((width - fx) / 330.).hypot((height - fy) / 235.);
            let top = 0.42 * (1. - ((width - fx) / 240.).hypot(fy / 150.));
            let strength = left.max(right).max(top);
            let cut = BAYER[row % 4][column % 4] / 16. * 0.78;
            if strength <= cut {
                continue;
            }
            let path = if strength > 0.68 {
                2
            } else if strength > 0.42 {
                1
            } else {
                0
            };
            let _ = write!(paths[path], "M{x} {y}h2.4v2.4h-2.4z");
        }
    }
    let [faint, middling, bright] = paths;
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}"><defs><radialGradient id="a" cx="50%" cy="50%" r="50%"><stop offset="0" stop-color="#ff8054" stop-opacity=".26"/><stop offset=".5" stop-color="#ff8054" stop-opacity=".09"/><stop offset="1" stop-color="#ff8054" stop-opacity="0"/></radialGradient><radialGradient id="b" cx="50%" cy="50%" r="50%"><stop offset="0" stop-color="#ff8054" stop-opacity=".12"/><stop offset="1" stop-color="#ff8054" stop-opacity="0"/></radialGradient></defs><rect width="{width}" height="{height}" fill="#101115"/><ellipse cx="0" cy="{height}" rx="430" ry="330" fill="url(#a)"/><ellipse cx="{width}" cy="{height}" rx="380" ry="280" fill="url(#a)" opacity=".55"/><ellipse cx="{width}" cy="0" rx="420" ry="260" fill="url(#b)"/><g fill="#ffb59a"><path d="{faint}" opacity=".09"/><path d="{middling}" opacity=".16"/><path d="{bright}" opacity=".3"/></g></svg>"##
    )
}

pub fn mark() -> Option<std::sync::Arc<SvgData>> {
    SvgData::new(MARK.as_bytes()).ok().map(std::sync::Arc::new)
}

pub fn backdrop_svg(width: f32, height: f32) -> Option<std::sync::Arc<SvgData>> {
    SvgData::new(backdrop(width, height).into_bytes())
        .ok()
        .map(std::sync::Arc::new)
}
