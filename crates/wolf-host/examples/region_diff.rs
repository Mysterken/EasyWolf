// crates/wolf-host/examples/region_diff.rs
//! Counts the pixels of a rectangle in which two same-sized PNG frames differ (any channel), and
//! optionally writes the rectangle of both frames side by side, enlarged. Tooling for the
//! golden residuals: it interprets nothing.
//!
//! ```text
//! region_diff A.png B.png X Y W H [--side-by-side OUT.png] [--scale N]
//! ```

use std::process::ExitCode;

use image::RgbaImage;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("region_diff: {why}");
            ExitCode::FAILURE
        }
    }
}

/// The pixels of `(x0, y0)..(x1, y1)` that differ in any channel between two frames of one size.
fn differing_pixels(a: &RgbaImage, b: &RgbaImage, (x0, y0, x1, y1): (u32, u32, u32, u32)) -> u32 {
    let mut differing = 0;
    for py in y0..y1 {
        for px in x0..x1 {
            if a.get_pixel(px, py) != b.get_pixel(px, py) {
                differing += 1;
            }
        }
    }
    differing
}

fn run() -> Result<(), String> {
    let mut positional = Vec::new();
    let mut side_by_side = None;
    let mut scale = 6u32;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--side-by-side" => {
                side_by_side = Some(args.next().ok_or("--side-by-side needs a path")?)
            }
            "--scale" => {
                scale = args
                    .next()
                    .and_then(|text| text.parse().ok())
                    .ok_or("--scale needs a number")?;
            }
            _ => positional.push(arg),
        }
    }
    let [a, b, x, y, w, h] = positional.as_slice() else {
        return Err(
            "usage: region_diff A.png B.png X Y W H [--side-by-side OUT.png] [--scale N]".into(),
        );
    };
    let number = |text: &String| {
        text.parse::<u32>()
            .map_err(|error| format!("{text}: {error}"))
    };
    let (x, y, w, h) = (number(x)?, number(y)?, number(w)?, number(h)?);
    let open = |path: &String| {
        image::open(path)
            .map(|frame| frame.to_rgba8())
            .map_err(|error| format!("{path}: {error}"))
    };
    let (a_frame, b_frame) = (open(a)?, open(b)?);
    if a_frame.dimensions() != b_frame.dimensions() {
        return Err("the frames differ in size".into());
    }
    let (fw, fh) = a_frame.dimensions();
    let (x1, y1) = ((x + w).min(fw), (y + h).min(fh));
    let differing = differing_pixels(&a_frame, &b_frame, (x, y, x1, y1));
    let total = (x1 - x) * (y1 - y);
    println!("{differing} of {total} pixels differ in ({x},{y}) {w}x{h}");
    if let Some(out) = side_by_side {
        let (rw, rh) = (x1 - x, y1 - y);
        let mut sheet = RgbaImage::new(rw * scale * 2 + scale, rh * scale);
        for (left, frame) in [(0, &a_frame), (rw * scale + scale, &b_frame)] {
            for py in 0..rh * scale {
                for px in 0..rw * scale {
                    sheet.put_pixel(
                        left + px,
                        py,
                        *frame.get_pixel(x + px / scale, y + py / scale),
                    );
                }
            }
        }
        sheet
            .save(&out)
            .map_err(|error| format!("{out}: {error}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    #[test]
    fn counts_only_the_pixels_inside_the_rectangle() {
        let a = RgbaImage::from_pixel(4, 4, Rgba([0, 0, 0, 255]));
        let mut b = a.clone();
        b.put_pixel(1, 1, Rgba([0, 0, 1, 255]));
        b.put_pixel(3, 3, Rgba([255, 0, 0, 255]));
        assert_eq!(differing_pixels(&a, &b, (0, 0, 4, 4)), 2);
        assert_eq!(differing_pixels(&a, &b, (0, 0, 2, 2)), 1);
        assert_eq!(differing_pixels(&a, &a, (0, 0, 4, 4)), 0);
    }
}
