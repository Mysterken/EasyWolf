//! Where two frames differ: clusters, shifts and the other pixel diagnostics.

use crate::game::Character;
use crate::script::{Region, is_masked};
use std::path::Path;
use wolf_tools::golden_support;
use wolf_tools::golden_support::diff_images;

/// The most clusters a checkpoint's JSON row lists, and the fewest pixels a listed one has.
pub(crate) const JSON_CLUSTERS: usize = 8;

pub(crate) const JSON_CLUSTER_MIN_PX: usize = 20;

/// Side of the grid cells [`diff_clusters`] groups the differing pixels by.
pub(crate) const CLUSTER_CELL: u32 = 8;

/// The missed (red) pixels of `mask` grouped into clusters of touching
/// [`CLUSTER_CELL`]-sized cells: `N px in (x0,y0)-(x1,y1)` per cluster, the
/// largest first.
pub(crate) fn diff_clusters(mask: &image::RgbaImage) -> Vec<String> {
    cluster_boxes(mask)
        .into_iter()
        .map(|(pixels, b)| format!("{pixels} px in ({},{})-({},{})", b.0, b.1, b.2, b.3))
        .collect()
}

/// The clusters of [`diff_clusters`] as `(pixels, (x0, y0, x1, y1))`, the largest first.
pub(crate) fn cluster_boxes(mask: &image::RgbaImage) -> Vec<(usize, (u32, u32, u32, u32))> {
    let is_diff = |x: u32, y: u32| mask.get_pixel(x, y).0 == golden_support::MISS_COLOR;
    let (cols, rows) = (
        mask.width().div_ceil(CLUSTER_CELL),
        mask.height().div_ceil(CLUSTER_CELL),
    );
    let index = |cx: u32, cy: u32| (cy * cols + cx) as usize;
    let mut counts = vec![0usize; (cols * rows) as usize];
    for (x, y, _) in mask.enumerate_pixels().filter(|&(x, y, _)| is_diff(x, y)) {
        counts[index(x / CLUSTER_CELL, y / CLUSTER_CELL)] += 1;
    }
    let mut seen = vec![false; counts.len()];
    let mut clusters = Vec::new();
    for (start_y, start_x) in (0..rows).flat_map(|y| (0..cols).map(move |x| (y, x))) {
        if counts[index(start_x, start_y)] == 0 || seen[index(start_x, start_y)] {
            continue;
        }
        let (mut pixels, mut min, mut max) = (0, (u32::MAX, u32::MAX), (0, 0));
        let mut stack = vec![(start_x, start_y)];
        seen[index(start_x, start_y)] = true;
        while let Some((cx, cy)) = stack.pop() {
            pixels += counts[index(cx, cy)];
            min = (min.0.min(cx), min.1.min(cy));
            max = (max.0.max(cx), max.1.max(cy));
            for (nx, ny) in (cy.saturating_sub(1)..=(cy + 1).min(rows - 1)).flat_map(|ny| {
                (cx.saturating_sub(1)..=(cx + 1).min(cols - 1)).map(move |nx| (nx, ny))
            }) {
                if counts[index(nx, ny)] > 0 && !seen[index(nx, ny)] {
                    seen[index(nx, ny)] = true;
                    stack.push((nx, ny));
                }
            }
        }
        // Tight pixel bounds of the cluster's cells.
        let (x0, y0) = (min.0 * CLUSTER_CELL, min.1 * CLUSTER_CELL);
        let (x1, y1) = (
            ((max.0 + 1) * CLUSTER_CELL).min(mask.width()),
            ((max.1 + 1) * CLUSTER_CELL).min(mask.height()),
        );
        let bounds = (x0..x1)
            .flat_map(|x| (y0..y1).map(move |y| (x, y)))
            .filter(|&(x, y)| is_diff(x, y))
            .fold((u32::MAX, u32::MAX, 0, 0), |b, (x, y)| {
                (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y))
            });
        clusters.push((pixels, bounds));
    }
    clusters.sort_by_key(|cluster| std::cmp::Reverse(cluster.0));
    clusters
}

// ---------------------------------------------------------------------------
// Replay
// ---------------------------------------------------------------------------

/// Where the diff of `actual` against `golden` is dense and whether a plain shift explains it.
pub(crate) fn layout_probe(actual: &image::RgbaImage, golden: &image::RgbaImage) -> Option<String> {
    golden_support::shift_probe(actual, golden).map(|probe| {
        let shift = if probe.shifted_before == 0 {
            "no shift of +-4 px helps".to_owned()
        } else {
            format!(
                "native offset ({},{}) cuts {} -> {} px",
                probe.best_shift.0, probe.best_shift.1, probe.shifted_before, probe.shifted_after
            )
        };
        format!(
            "{} dense tile(s), {} px in ({},{})-({},{}); {shift}",
            probe.dense_tiles,
            probe.dense_pixels,
            probe.bbox.0,
            probe.bbox.1,
            probe.bbox.2,
            probe.bbox.3
        )
    })
}

/// Lists the pixel clusters of checkpoint `name` per native run: the engine against
/// each run, then each pair of runs (the native game's own jitter).
pub(crate) fn print_run_clusters(
    alias: &str,
    goldens: &Path,
    name: &str,
    actual: &image::RgbaImage,
) {
    let mut runs: Vec<_> = std::fs::read_dir(goldens.join("runs"))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|run| {
            let label = run.file_name().to_string_lossy().into_owned();
            let image = image::open(run.path().join(format!("{name}.png"))).ok()?;
            Some((label, image.to_rgba8()))
        })
        .collect();
    runs.sort_by(|a, b| a.0.cmp(&b.0));
    let list = |title: String, first: &image::RgbaImage, second: &image::RgbaImage| {
        let (px, mask) = diff_images(first, second);
        println!("  [{alias}] {name}: {title}: {px} px");
        for cluster in diff_clusters(&mask) {
            println!("      {cluster}");
        }
    };
    for (label, native) in &runs {
        list(format!("engine vs {label}"), actual, native);
    }
    for (i, (first, a)) in runs.iter().enumerate() {
        for (second, b) in &runs[i + 1..] {
            list(format!("{first} vs {second}"), a, b);
        }
    }
}

/// Smallest cluster [`print_shift_clusters`] lists.
pub(crate) const SHIFT_CLUSTER_MIN_PX: usize = 100;

/// Largest shift of the native content [`print_shift_clusters`] tries, in frame pixels.
pub(crate) const SHIFT_CLUSTER_RANGE: i32 = 12;

/// The native run of checkpoint `name` closest to `actual`: its label and image.
pub(crate) fn closest_run(
    goldens: &Path,
    name: &str,
    actual: &image::RgbaImage,
) -> Option<(String, image::RgbaImage)> {
    std::fs::read_dir(goldens.join("runs"))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|run| {
            let label = run.file_name().to_string_lossy().into_owned();
            let image = image::open(run.path().join(format!("{name}.png"))).ok()?;
            Some((label, image.to_rgba8()))
        })
        .min_by_key(|(_, image)| diff_images(actual, image).0)
}

/// Pixels of `actual` inside `bbox` that differ from `native` at `(x + dx, y + dy)`.
pub(crate) fn differing_in(
    actual: &image::RgbaImage,
    native: &image::RgbaImage,
    bbox: (u32, u32, u32, u32),
    (dx, dy): (i32, i32),
) -> usize {
    let mut count = 0;
    for y in bbox.1..=bbox.3.min(actual.height().saturating_sub(1)) {
        for x in bbox.0..=bbox.2.min(actual.width().saturating_sub(1)) {
            let other = x
                .checked_add_signed(dx)
                .zip(y.checked_add_signed(dy))
                .filter(|&(nx, ny)| nx < native.width() && ny < native.height());
            count += usize::from(other.is_none_or(|(nx, ny)| {
                let (a, n) = (actual.get_pixel(x, y), native.get_pixel(nx, ny));
                (0..3).any(|c| a[c].abs_diff(n[c]) > golden_support::CHANNEL_TOLERANCE)
            }));
        }
    }
    count
}

/// Lists the clusters of 100 px or more of the engine against the closest native run of
/// checkpoint `name`: the box, the pixels inside it at shift (0, 0), the shift of the native
/// content within +-12 px that leaves the fewest, and the engine characters whose sprite
/// overlaps the box.
pub(crate) fn print_shift_clusters(
    alias: &str,
    goldens: &Path,
    name: &str,
    actual: &image::RgbaImage,
    characters: &[Character],
) {
    let Some((label, native)) = closest_run(goldens, name, actual) else {
        println!("  [{alias}] {name}: shift clusters: no native run");
        return;
    };
    let (total, mask) = diff_images(actual, &native);
    println!("  [{alias}] {name}: shift clusters against {label} ({total} px):");
    for (pixels, bbox) in cluster_boxes(&mask)
        .into_iter()
        .filter(|&(pixels, _)| pixels >= SHIFT_CLUSTER_MIN_PX)
    {
        let here = differing_in(actual, &native, bbox, (0, 0));
        let (best, there) = (-SHIFT_CLUSTER_RANGE..=SHIFT_CLUSTER_RANGE)
            .flat_map(|dy| (-SHIFT_CLUSTER_RANGE..=SHIFT_CLUSTER_RANGE).map(move |dx| (dx, dy)))
            .map(|shift| (shift, differing_in(actual, &native, bbox, shift)))
            .min_by_key(|&((dx, dy), px)| (px, dx.abs() + dy.abs()))
            .unwrap_or_default();
        println!(
            "      {pixels} px in ({},{})-({},{}): {here} px at (0,0); best native offset ({},{}) {there} px",
            bbox.0, bbox.1, bbox.2, bbox.3, best.0, best.1
        );
        let overlapping = characters.iter().filter(|c| {
            let (l, t, r, b) = c.bounds;
            i64::from(l) <= i64::from(bbox.2)
                && i64::from(r) >= i64::from(bbox.0)
                && i64::from(t) <= i64::from(bbox.3)
                && i64::from(b) >= i64::from(bbox.1)
        });
        for character in overlapping {
            println!("          {}", character.text);
        }
    }
}

/// The smallest diff of `actual` against any captured native run of checkpoint `name`.
pub(crate) fn best_run_diff(
    goldens: &Path,
    name: &str,
    actual: &image::RgbaImage,
) -> Option<usize> {
    let runs = std::fs::read_dir(goldens.join("runs")).ok()?;
    runs.filter_map(Result::ok)
        .filter_map(|run| image::open(run.path().join(format!("{name}.png"))).ok())
        .map(|golden| diff_images(actual, &golden.to_rgba8()).0)
        .min()
}

/// The pixels of `image` in the message window's band (rows 340 to 445 of a 480-row frame) that
/// are bright in every channel: the window's text ink.
pub(crate) fn message_band_ink(image: &image::RgbaImage) -> usize {
    let (top, bottom) = (image.height() * 340 / 480, image.height() * 445 / 480);
    image
        .enumerate_pixels()
        .filter(|(_, y, p)| {
            (top..bottom).contains(y) && p.0[..3].iter().min().is_some_and(|&m| m > 200)
        })
        .count()
}

/// The pixels of the diff `mask` that miss inside the volatile `masks`.
pub(crate) fn masked_misses(mask: &image::RgbaImage, masks: &[Region]) -> usize {
    mask.enumerate_pixels()
        .filter(|&(x, y, p)| p.0 == golden_support::MISS_COLOR && is_masked(masks, x, y))
        .count()
}
