//! Measurements on golden frames, for the text-rendering diagnostics.
//!
//! ```text
//! frame_stats ink FILE X0 Y0 X1 Y1 [THRESHOLD]   bright pixels (min(r, g, b) > THRESHOLD, default 200)
//! frame_stats px FILE X Y                        one pixel
//! frame_stats blocks FILE [X0 Y0 X1 Y1]          share of aligned 2x2 blocks of equal pixels
//! frame_stats stems FILE X0 Y0 X1 Y1 [THRESHOLD] horizontal runs of bright pixels per row (stem widths)
//! frame_stats diff FILE OTHER [X0 Y0 X1 Y1]      pixels that differ, and the rows holding most of them
//! frame_stats bbox FILE X0 Y0 X1 Y1 [THRESHOLD]  bounding box of the bright pixels
//! frame_stats cols FILE X0 Y0 X1 Y1 [THRESHOLD [GAP]]  runs of columns holding pixels whose brightest channel exceeds THRESHOLD (glyph ink widths, coloured text too), and the word starts after GAP (default 4) empty columns, from the first ink column
//! frame_stats crop FILE OUT X0 Y0 X1 Y1 SCALE    crop enlarged SCALE times
//! ```

use std::process::ExitCode;

fn number(args: &[String], at: usize) -> Result<u32, String> {
    args.get(at)
        .and_then(|a| a.parse().ok())
        .ok_or_else(|| format!("argument {at} is not a number"))
}

fn run(args: &[String]) -> Result<(), String> {
    let command = args.first().ok_or("no command")?;
    let file = args.get(1).ok_or("no file")?;
    let image = image::open(file)
        .map_err(|error| format!("{file}: {error}"))?
        .to_rgba8();
    let (w, h) = image.dimensions();
    let rect = |at: usize| -> Result<(u32, u32, u32, u32), String> {
        if args.len() > at + 3 {
            Ok((
                number(args, at)?,
                number(args, at + 1)?,
                number(args, at + 2)?.min(w),
                number(args, at + 3)?.min(h),
            ))
        } else {
            Ok((0, 0, w, h))
        }
    };
    let bright = |x: u32, y: u32, threshold: u8| {
        image.get_pixel(x, y).0[..3].iter().min().copied() > Some(threshold)
    };
    match command.as_str() {
        "ink" => {
            let (x0, y0, x1, y1) = rect(2)?;
            let threshold = u8::try_from(number(args, 6).unwrap_or(200)).unwrap_or(200);
            let count = (y0..y1)
                .flat_map(|y| (x0..x1).map(move |x| (x, y)))
                .filter(|&(x, y)| bright(x, y, threshold))
                .count();
            println!("{count}");
        }
        "diff" => {
            let other_file = args.get(2).ok_or("no second file")?;
            let other = image::open(other_file)
                .map_err(|error| format!("{other_file}: {error}"))?
                .to_rgba8();
            let (x0, y0, x1, y1) = rect(3)?;
            let mut rows = vec![0u32; h as usize];
            let mut total = 0u32;
            for y in y0..y1 {
                for x in x0..x1 {
                    if image.get_pixel(x, y) != other.get_pixel(x, y) {
                        rows[y as usize] += 1;
                        total += 1;
                    }
                }
            }
            println!("{total} differing pixels");
            for (band, chunk) in rows.chunks(32).enumerate() {
                println!(
                    "  y {:3}..{:3}: {}",
                    band * 32,
                    band * 32 + 31,
                    chunk.iter().sum::<u32>()
                );
            }
        }
        "bbox" => {
            let (x0, y0, x1, y1) = rect(2)?;
            let threshold = u8::try_from(number(args, 6).unwrap_or(200)).unwrap_or(200);
            let lit: Vec<(u32, u32)> = (y0..y1)
                .flat_map(|y| (x0..x1).map(move |x| (x, y)))
                .filter(|&(x, y)| bright(x, y, threshold))
                .collect();
            let min = |f: fn(&(u32, u32)) -> u32| lit.iter().map(f).min();
            let max = |f: fn(&(u32, u32)) -> u32| lit.iter().map(f).max();
            match (min(|p| p.0), min(|p| p.1), max(|p| p.0), max(|p| p.1)) {
                (Some(a), Some(b), Some(c), Some(d)) => {
                    println!(
                        "x {a}..={c} ({}) y {b}..={d} ({}) px {}",
                        c - a + 1,
                        d - b + 1,
                        lit.len()
                    );
                }
                _ => println!("none"),
            }
        }
        "px" => {
            let (x, y) = (number(args, 2)?, number(args, 3)?);
            println!("{:?}", image.get_pixel(x, y).0);
        }
        "blocks" => {
            let (x0, y0, x1, y1) = rect(2)?;
            let (mut same, mut total) = (0u32, 0u32);
            for y in (y0 + y0 % 2..y1 - 1).step_by(2) {
                for x in (x0 + x0 % 2..x1 - 1).step_by(2) {
                    let p = image.get_pixel(x, y);
                    total += 1;
                    same += u32::from(
                        image.get_pixel(x + 1, y) == p
                            && image.get_pixel(x, y + 1) == p
                            && image.get_pixel(x + 1, y + 1) == p,
                    );
                }
            }
            println!(
                "{same}/{total} = {:.1}%",
                f64::from(same) * 100.0 / f64::from(total.max(1))
            );
        }
        "stems" => {
            let (x0, y0, x1, y1) = rect(2)?;
            let threshold = u8::try_from(number(args, 6).unwrap_or(128)).unwrap_or(128);
            for y in y0..y1 {
                let mut runs = Vec::new();
                let mut start = None;
                for x in x0..=x1 {
                    let on = x < x1 && bright(x, y, threshold);
                    match (on, start) {
                        (true, None) => start = Some(x),
                        (false, Some(s)) => {
                            runs.push((s, x - s));
                            start = None;
                        }
                        _ => {}
                    }
                }
                println!("y {y}: {runs:?}");
            }
        }
        "cols" => {
            let (x0, y0, x1, y1) = rect(2)?;
            let threshold = u8::try_from(number(args, 6).unwrap_or(128)).unwrap_or(128);
            let gap = number(args, 7).unwrap_or(4);
            let lit = |x: u32| {
                (y0..y1)
                    .any(|y| image.get_pixel(x, y).0[..3].iter().max().copied() > Some(threshold))
            };
            let mut runs: Vec<(u32, u32)> = Vec::new();
            let mut start = None;
            for x in x0..=x1 {
                match (x < x1 && lit(x), start) {
                    (true, None) => start = Some(x),
                    (false, Some(s)) => {
                        runs.push((s, x - s));
                        start = None;
                    }
                    _ => {}
                }
            }
            let first = runs.first().map_or(0, |run| run.0);
            let mut words = Vec::new();
            let mut previous_end = None;
            for &(s, w) in &runs {
                if previous_end.is_none_or(|end| s - end >= gap) {
                    words.push(s - first);
                }
                previous_end = Some(s + w);
            }
            println!("runs (start, width): {runs:?}");
            println!("word starts from the first ink: {words:?}");
        }
        "crop" => {
            let out = args.get(2).ok_or("no output")?;
            let (x0, y0, x1, y1) = rect(3)?;
            let scale = number(args, 7)?;
            let crop = image::imageops::crop_imm(&image, x0, y0, x1 - x0, y1 - y0).to_image();
            image::imageops::resize(
                &crop,
                (x1 - x0) * scale,
                (y1 - y0) * scale,
                image::imageops::FilterType::Nearest,
            )
            .save(out)
            .map_err(|error| error.to_string())?;
        }
        other => return Err(format!("unknown command {other:?}")),
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("frame_stats: {error}");
            ExitCode::FAILURE
        }
    }
}
