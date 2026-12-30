//! Headings are set in the Semibold of the menu font, and neither face of it leaves a letter of
//! the menus to the build machine.

use super::*;

const REGULAR: &[u8] = include_bytes!("../../../../wolf-ui/fonts/EasyWolfUI-Japanese-Regular.ttf");
const SEMIBOLD: &[u8] =
    include_bytes!("../../../../wolf-ui/fonts/EasyWolfUI-Japanese-Semibold.ttf");

/// The width of an upright of a capital "I", in ems: 0.08 in the Regular, 0.13 in the Semibold.
const BETWEEN_THE_STEMS: f32 = 0.105;

#[test]
fn every_letter_of_the_menu_face_is_in_both_faces() {
    let faces =
        [REGULAR, SEMIBOLD].map(|bytes| wolf_render::FontFace::from_bytes(bytes, 0).unwrap());
    let menu: Vec<char> = (' '..=char::MAX)
        .filter(|&c| !c.is_control() && wolf_ui::family_for(c.encode_utf8(&mut [0; 4])).is_empty())
        .collect();
    assert!(menu.len() > 90, "{} letters", menu.len());
    for c in menu {
        assert!(faces.iter().all(|face| face.has_glyph(c)), "{c:?}");
    }
}

#[test]
fn a_heading_is_drawn_with_the_semibold_face() {
    let mut launcher = launcher(0, (1060, 2376));
    launcher.set_games(&[descriptor("IIIIIIIIIIII", false)], vec![String::new()]);
    launcher.set_focused_index(0);
    assert!(launcher.open_focused_actions());
    launcher.refresh();
    let (close_x, close_y) = launcher.spot(LauncherSpot::Close);
    let scale = launcher.scale();
    let (width, height) = launcher.size();
    let mut frame = vec![0u32; width as usize * height as usize];
    launcher.render(&mut frame, width, height);
    #[allow(clippy::cast_possible_truncation)]
    let at = |length: f32| (length * scale) as i32;
    // The uprights of the title, the only white text beside the cross: the lengths of its runs.
    let mut runs = Vec::new();
    for y in close_y - at(40.0)..close_y + at(30.0) {
        let mut run = 0u16;
        for x in close_x - at(275.0)..close_x - at(25.0) {
            #[allow(clippy::cast_sign_loss)]
            let pixel = frame[y as usize * width as usize + x as usize].to_be_bytes();
            if pixel[1..].iter().all(|&part| part > 150) {
                run += 1;
            } else if run > 0 {
                runs.push(run);
                run = 0;
            }
        }
    }
    runs.sort_unstable();
    let stem = f32::from(runs[runs.len() / 2]) / (17.0 * scale);
    assert!(stem > BETWEEN_THE_STEMS, "a stem of {stem} em: the Regular");
}
