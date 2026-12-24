//! The Phase 3 tables: `[branding]` and `[[branding.links]]`, `[controls.touch_layout]`,
//! `[platform.android.features]` and `[runtime]`, how they read, write and resolve, and that a
//! Phase 1 or 2 manifest is unchanged by them. Synthetic manifests only (Tier 1); the behaviour
//! is the specification's (section 10), so every case is universal and era-independent.

use pretty_assertions::assert_eq;

use super::*;

const DESKTOP: TargetPlatform = TargetPlatform::Desktop;
const ANDROID: TargetPlatform = TargetPlatform::Android;
const WEB: TargetPlatform = TargetPlatform::Web;

/// The example of the specification, section 10.1.
const EXAMPLE: &str = r##"
schema = 1
preset = "commercial"

[branding]
accent_color = "#e11d48"
window_title = "My Commercial RPG"
save_folder = "MyCommercialRPG"
description = "A dark pixel RPG."
author = "Studio Name"
package_id = "com.studio.mygame"
version = "1.0.0"
version_code = 1
show_engine_credit = true
splash_image = "splash.png"
splash_background = "#08090c"
splash_duration_ms = 1200

[[branding.links]]
label = "Official Website"
url = "https://example.com"

[[branding.links]]
label = "Privacy Policy"
url = "https://example.com/privacy"

[controls.touch_layout]
dpad_offset = [0.02, 0.04]
buttons_offset = [0.02, 0.04]
button_arrangement = "diamond"

[platform.android.features]
internet = false
vibrate = true
keep_screen_on = true
orientation = "sensor_landscape"

[runtime]
mute_on_unfocus = true
pause_on_unfocus = false
confirm_on_exit = false
"##;

fn round_trips(config: &PackConfig) {
    let text = config.to_toml();
    let again = PackConfig::parse(&text);
    assert_eq!(&again, config, "reading the written manifest back:\n{text}");
    assert_eq!(again.to_toml(), text, "writing it twice");
}

// --- colours ------------------------------------------------------------------------------------

#[test]
fn hex_colours_read_in_any_case_and_write_in_lower_case() {
    assert_eq!(
        RgbColor::parse_hex("#E11D48"),
        Some(RgbColor::new(225, 29, 72))
    );
    assert_eq!(
        RgbColor::parse_hex(" #e11d48 "),
        Some(RgbColor::new(225, 29, 72))
    );
    assert_eq!(RgbColor::parse_hex("#000000"), Some(RgbColor::new(0, 0, 0)));
    assert_eq!(RgbColor::new(225, 29, 72).to_hex(), "#e11d48");
    assert_eq!(RgbColor::new(0, 9, 255).to_hex(), "#0009ff");
}

#[test]
fn hex_colours_of_any_other_shape_are_refused() {
    for text in [
        "",
        "#",
        "e11d48",
        "#fff",
        "#e11d4",
        "#e11d488",
        "#e11d48ff",
        "#e11d4g",
        "#+11d48",
        "#é1d48",
        "red",
        "rgb(1,2,3)",
        "0xe1_1d48",
        "# e11d48",
    ] {
        assert_eq!(RgbColor::parse_hex(text), None, "{text:?}");
    }
}

#[test]
fn the_foreground_on_an_accent_is_the_one_that_contrasts_more() {
    let dark = RgbColor::DARK_FOREGROUND;
    let light = RgbColor::LIGHT_FOREGROUND;
    assert_eq!(
        (dark.to_hex(), light.to_hex()),
        ("#08090c".into(), "#f8fafc".into())
    );
    for (hex, expected) in [
        ("#ffffff", dark),
        ("#facc15", dark),
        ("#a3e635", dark),
        ("#22d3ee", dark),
        ("#000000", light),
        ("#08090c", light),
        ("#e11d48", light),
        ("#1e3a8a", light),
        ("#7c3aed", light),
    ] {
        let accent = RgbColor::parse_hex(hex).unwrap();
        assert_eq!(accent.contrast_foreground(), expected, "{hex}");
        // Whatever it picks reads at least as well as the other.
        let picked = accent.contrast_ratio(&expected);
        let other = accent.contrast_ratio(if expected == dark { &light } else { &dark });
        assert!(picked >= other, "{hex}");
    }
}

#[test]
fn luminance_follows_wcag() {
    let white = RgbColor::new(255, 255, 255);
    let black = RgbColor::new(0, 0, 0);
    assert!((white.relative_luminance() - 1.0).abs() < 1e-9);
    assert!(black.relative_luminance().abs() < 1e-9);
    assert!((white.contrast_ratio(&black) - 21.0).abs() < 1e-6);
    // A pure red is 0.2126 (the coefficient), a pure green 0.7152 and a pure blue 0.0722.
    assert!((RgbColor::new(255, 0, 0).relative_luminance() - 0.2126).abs() < 1e-9);
    assert!((RgbColor::new(0, 255, 0).relative_luminance() - 0.7152).abs() < 1e-9);
    assert!((RgbColor::new(0, 0, 255).relative_luminance() - 0.0722).abs() < 1e-9);
}

// --- links --------------------------------------------------------------------------------------

#[test]
fn only_http_and_https_addresses_are_links() {
    for url in [
        "https://example.com",
        "http://example.com/a?b=c#d",
        "HTTPS://Example.com",
        "  https://example.com  ",
    ] {
        let link = CreatorLink::new("Site", url).unwrap_or_else(|| panic!("{url:?}"));
        assert_eq!(link.url, url.trim());
    }
    for url in [
        "javascript:alert(1)",
        "JavaScript:alert(1)",
        "file:///etc/passwd",
        "intent://scan/#Intent;scheme=zxing;end",
        "data:text/html,<b>x</b>",
        "ftp://example.com",
        "//example.com",
        "example.com",
        "https:/example.com",
        "https:example.com",
        "https://",
        "http://",
        "",
        "https://exa mple.com",
        "https://example.com/a\tb",
        "https://example.com/\nx",
        "https://example.com/\u{7}",
        "https://example.com/\u{a0}x",
        "xhttps://example.com",
    ] {
        assert_eq!(CreatorLink::new("Site", url), None, "{url:?}");
    }
}

#[test]
fn a_label_is_trimmed_cut_to_32_characters_and_never_empty() {
    assert_eq!(
        CreatorLink::sanitize_label("  Home \t").as_deref(),
        Some("Home")
    );
    assert_eq!(CreatorLink::sanitize_label("A\nB").as_deref(), Some("AB"));
    let long = "é".repeat(40);
    let cut = CreatorLink::sanitize_label(&long).unwrap();
    assert_eq!(cut.chars().count(), MAX_LINK_LABEL_CHARS);
    assert_eq!(MAX_LINK_LABEL_CHARS, 32);
    assert_eq!(CreatorLink::sanitize_label("   "), None);
    assert_eq!(CreatorLink::sanitize_label("\n\t"), None);
    assert_eq!(CreatorLink::new("", "https://example.com"), None);
}

#[test]
fn links_are_read_in_order_and_the_bad_ones_are_dropped() {
    let config = PackConfig::parse(
        "[[branding.links]]\nlabel = \"One\"\nurl = \"https://one.example\"\n\
         [[branding.links]]\nlabel = \"Evil\"\nurl = \"javascript:alert(1)\"\n\
         [[branding.links]]\nlabel = \"No url\"\n\
         [[branding.links]]\nurl = \"https://nolabel.example\"\n\
         [[branding.links]]\nlabel = \"Two\"\nurl = \"http://two.example\"\n",
    );
    let links: Vec<(&str, &str)> = (config.branding.links.iter())
        .map(|l| (l.label.as_str(), l.url.as_str()))
        .collect();
    assert_eq!(
        links,
        [
            ("One", "https://one.example"),
            ("Two", "http://two.example")
        ]
    );
}

#[test]
fn a_manifest_keeps_at_most_eight_links() {
    let text: String = (0..12)
        .map(|n| format!("[[branding.links]]\nlabel = \"L{n}\"\nurl = \"https://e.example/{n}\"\n"))
        .collect();
    let config = PackConfig::parse(&text);
    assert_eq!(MAX_LINKS, 8);
    assert_eq!(config.branding.links.len(), 8);
    assert_eq!(config.branding.links[7].label, "L7");
    round_trips(&config);

    // A config built by hand is cut and checked when it resolves.
    let mut by_hand = PackConfig::default();
    by_hand.branding.links = (0..12)
        .map(|n| CreatorLink {
            label: format!("L{n}"),
            url: format!("https://e.example/{n}"),
        })
        .collect();
    by_hand.branding.links.insert(
        0,
        CreatorLink {
            label: "x".into(),
            url: "javascript:1".into(),
        },
    );
    let policy = by_hand.resolve(DESKTOP);
    assert_eq!(policy.branding().links.len(), 8);
    assert_eq!(policy.branding().links[0].label, "L0");
}

#[test]
fn keys_of_a_link_do_not_leak_into_the_tables_around_it() {
    let config = PackConfig::parse(
        "[runtime]\nconfirm_on_exit = true\n\
         [[branding.links]]\nlabel = \"A\"\nurl = \"https://a.example\"\nconfirm_on_exit = false\n\
         [branding]\nversion = \"2\"\n\
         [[branding.links]]\nlabel = \"B\"\nurl = \"https://b.example\"\n",
    );
    assert_eq!(config.runtime.confirm_on_exit, Some(true));
    assert_eq!(config.branding.version.as_deref(), Some("2"));
    assert_eq!(config.branding.links.len(), 2);
}

#[test]
fn a_broken_array_header_skips_its_keys() {
    let config = PackConfig::parse(
        "[[branding.links]\nlabel = \"A\"\nurl = \"https://a.example\"\n\
         [branding]\nauthor = \"Me\"\n",
    );
    assert!(config.branding.links.is_empty());
    assert_eq!(config.branding.author.as_deref(), Some("Me"));
}

#[test]
fn an_array_of_tables_reads_one_table_per_element() {
    let entries = toml::parse("[[a.b]]\nk = 1\n[[a.b]]\nk = 2\n[c]\nk = 9\n[[a.b]]\nk = 3\n");
    let paths: Vec<String> = entries.iter().map(|e| e.path.join(".")).collect();
    assert_eq!(paths, ["a.b.0.k", "a.b.1.k", "c.k", "a.b.2.k"]);
}

// --- sanitizing -----------------------------------------------------------------------------------

#[test]
fn package_ids_are_reverse_domain_names() {
    for id in [
        "com.studio.mygame",
        "a.b",
        "com.Studio_1.game9",
        "org.x_y.Z",
    ] {
        assert!(validate_package_id(id), "{id}");
        assert!(BrandingConfig::validate_package_id(id));
    }
    for id in [
        "",
        "mygame",
        "com.",
        ".com",
        "com..game",
        "com.1game",
        "com.my-game",
        "com.my game",
        "com._game",
        "com.gamé",
        "com.game.",
        "_com.game",
        " com.game",
        "com.game\n",
    ] {
        assert!(!validate_package_id(id), "{id:?}");
    }
}

#[test]
fn a_save_folder_is_one_plain_name() {
    assert_eq!(
        sanitize_save_folder("MyCommercialRPG").as_deref(),
        Some("MyCommercialRPG")
    );
    assert_eq!(
        sanitize_save_folder("  My Game 2 ").as_deref(),
        Some("My Game 2")
    );
    assert_eq!(
        sanitize_save_folder("日本語のゲーム").as_deref(),
        Some("日本語のゲーム")
    );
    assert_eq!(
        sanitize_save_folder(&"x".repeat(64)).map(|n| n.len()),
        Some(64)
    );
    assert_eq!(
        BrandingConfig::sanitize_save_folder("ok").as_deref(),
        Some("ok")
    );
    for name in [
        "",
        "   ",
        ".",
        "..",
        "a/b",
        "a\\b",
        "/abs",
        "..\\x",
        "a..b",
        "C:",
        "C:\\x",
        "a:b",
        "bad?name",
        "bad*name",
        "a<b",
        "a|b",
        "a\"b",
        "dot.",
        "tab\there",
        "CON",
        "con",
        "Nul.txt",
        "com1",
        "LPT9.log",
    ] {
        assert_eq!(sanitize_save_folder(name), None, "{name:?}");
    }
    assert_eq!(sanitize_save_folder(&"x".repeat(65)), None);
    assert_eq!(sanitize_save_folder(&"é".repeat(65)), None);
    assert!(sanitize_save_folder(&"é".repeat(64)).is_some());
    // A name that only starts like a device is fine.
    assert!(sanitize_save_folder("console").is_some());
}

#[test]
fn a_splash_path_stays_inside_the_game_folder() {
    for (path, expected) in [
        ("splash.png", "splash.png"),
        ("img/splash.jpg", "img/splash.jpg"),
        ("img\\splash.png", "img/splash.png"),
        ("./img//splash.png", "img/splash.png"),
        ("  splash.png ", "splash.png"),
        ("a..b/c.png", "a..b/c.png"),
    ] {
        assert_eq!(
            sanitize_splash_path(path).as_deref(),
            Some(expected),
            "{path:?}"
        );
        assert_eq!(
            SplashConfig::sanitize_image(path).as_deref(),
            Some(expected)
        );
    }
    for path in [
        "",
        "  ",
        ".",
        "./",
        "/",
        "/etc/passwd",
        "\\windows\\x.png",
        "\\\\server\\share\\x.png",
        "C:\\x.png",
        "C:/x.png",
        "c:x.png",
        "http://example.com/x.png",
        "..",
        "../x.png",
        "a/../../x.png",
        "a/..",
        "a\\..\\..\\x.png",
        "a/b\0.png",
        "a\nb.png",
    ] {
        assert_eq!(sanitize_splash_path(path), None, "{path:?}");
    }
}

#[test]
fn the_splash_duration_is_held_within_zero_and_five_seconds() {
    let read = |value: &str| {
        let config = PackConfig::parse(&format!("[branding]\nsplash_duration_ms = {value}\n"));
        config.branding.splash.duration_ms
    };
    assert_eq!(read("1200"), Some(1200));
    assert_eq!(read("1_200"), Some(1200));
    assert_eq!(read("0"), Some(0));
    assert_eq!(read("5000"), Some(5000));
    assert_eq!(read("5001"), Some(5000));
    assert_eq!(read("99999999999"), Some(5000));
    assert_eq!(read("-7"), Some(0));
    assert_eq!(read("\"abc\""), None);
    assert_eq!(read("1.5"), None);
    assert_eq!(MAX_SPLASH_MS, 5000);

    let splash = SplashConfig::default();
    assert_eq!(splash.duration_or_default(), 0);
    assert_eq!(splash.background_or_default().to_hex(), "#08090c");
    let by_hand = SplashConfig {
        duration_ms: Some(60_000),
        ..SplashConfig::default()
    };
    assert_eq!(by_hand.duration_or_default(), 5000);
    let mut config = PackConfig::default();
    config.branding.splash = by_hand;
    assert_eq!(
        config.resolve(WEB).branding().splash.duration_ms,
        Some(5000)
    );
}

// --- [branding] ---------------------------------------------------------------------------------

#[test]
fn the_example_manifest_reads_and_round_trips() {
    let config = PackConfig::parse(EXAMPLE);
    let branding = &config.branding;
    assert_eq!(branding.accent_color, Some(RgbColor::new(0xe1, 0x1d, 0x48)));
    assert_eq!(branding.window_title.as_deref(), Some("My Commercial RPG"));
    assert_eq!(branding.save_folder.as_deref(), Some("MyCommercialRPG"));
    assert_eq!(branding.description.as_deref(), Some("A dark pixel RPG."));
    assert_eq!(branding.author.as_deref(), Some("Studio Name"));
    assert_eq!(branding.package_id.as_deref(), Some("com.studio.mygame"));
    assert_eq!(branding.version.as_deref(), Some("1.0.0"));
    assert_eq!(branding.version_code, Some(1));
    assert_eq!(branding.show_engine_credit, Some(true));
    assert_eq!(branding.splash.image.as_deref(), Some("splash.png"));
    assert_eq!(branding.splash.background, Some(RgbColor::new(8, 9, 12)));
    assert_eq!(branding.splash.duration_ms, Some(1200));
    assert_eq!(branding.links.len(), 2);
    assert_eq!(branding.links[1].label, "Privacy Policy");
    assert_eq!(branding.links[1].url, "https://example.com/privacy");
    assert!(!branding.is_empty());
    round_trips(&config);
}

#[test]
fn a_branding_value_that_makes_no_sense_is_dropped_and_what_was_said_stays() {
    let config = PackConfig::parse(
        "[branding]\n\
         accent_color = \"#112233\"\naccent_color = \"teal\"\n\
         save_folder = \"Good\"\nsave_folder = \"../Evil\"\n\
         package_id = \"com.good.game\"\npackage_id = \"nodots\"\n\
         version_code = 5\nversion_code = 0\nversion_code = -3\nversion_code = \"x\"\n\
         show_engine_credit = false\nshow_engine_credit = \"maybe\"\n\
         splash_image = \"a.png\"\nsplash_image = \"../b.png\"\n\
         splash_background = \"#010203\"\nsplash_background = \"#12\"\n\
         window_title = \"Title\"\nwindow_title = \"   \"\n\
         author = [\"a\", \"b\"]\nversion = { x = 1 }\n\
         unknown_key = \"x\"\n",
    );
    let b = &config.branding;
    assert_eq!(b.accent_color, Some(RgbColor::new(0x11, 0x22, 0x33)));
    assert_eq!(b.save_folder.as_deref(), Some("Good"));
    assert_eq!(b.package_id.as_deref(), Some("com.good.game"));
    assert_eq!(b.version_code, Some(5));
    assert_eq!(b.show_engine_credit, Some(false));
    assert_eq!(b.splash.image.as_deref(), Some("a.png"));
    assert_eq!(b.splash.background, Some(RgbColor::new(1, 2, 3)));
    assert_eq!(b.window_title.as_deref(), Some("Title"));
    assert_eq!((b.author.clone(), b.version.clone()), (None, None));
}

#[test]
fn a_version_code_is_a_positive_integer() {
    let read = |value: &str| {
        PackConfig::parse(&format!("[branding]\nversion_code = {value}\n"))
            .branding
            .version_code
    };
    assert_eq!(read("1"), Some(1));
    assert_eq!(read("4_000_000"), Some(4_000_000));
    assert_eq!(read("4294967295"), Some(u32::MAX));
    for bad in ["0", "-1", "4294967296", "1.0", "\"two\"", "true"] {
        assert_eq!(read(bad), None, "{bad}");
    }
}

#[test]
fn free_text_is_one_line() {
    let config = PackConfig::parse(
        "[branding]\ndescription = \"Line one.\\nLine two.\\tTabbed\"\nwindow_title = \"  Spaced  \"\n",
    );
    assert_eq!(
        config.branding.description.as_deref(),
        Some("Line one. Line two. Tabbed")
    );
    assert_eq!(config.branding.window_title.as_deref(), Some("Spaced"));
    round_trips(&config);
}

#[test]
fn text_with_quotes_and_unicode_round_trips() {
    let mut config = PackConfig::default();
    config.branding.window_title = Some("The \"Wolf\" \\ 狼 🐺".into());
    config.branding.description = Some("It's # not a comment".into());
    config.branding.links = vec![CreatorLink {
        label: "A \"quoted\" label".into(),
        url: "https://example.com/?a=\"b\"&c=#d".into(),
    }];
    // The url has a quote in it: valid (no blank or control character), and kept exactly.
    round_trips(&config);
    let again = PackConfig::parse(&config.to_toml());
    assert_eq!(
        again.branding.links[0].url,
        "https://example.com/?a=\"b\"&c=#d"
    );
}

#[test]
fn the_policy_hands_out_checked_branding() {
    let mut config = PackConfig::default();
    config.branding.window_title = Some("  Title\nTwo ".into());
    config.branding.save_folder = Some("../escape".into());
    config.branding.package_id = Some("nodots".into());
    config.branding.version_code = Some(0);
    config.branding.splash.image = Some("/etc/passwd".into());
    config.branding.accent_color = Some(RgbColor::new(1, 2, 3));
    let policy = config.resolve(ANDROID);
    let branding = policy.branding();
    assert_eq!(branding.window_title.as_deref(), Some("Title Two"));
    assert_eq!(branding.save_folder, None);
    assert_eq!(branding.package_id, None);
    assert_eq!(branding.version_code, None);
    assert_eq!(branding.splash.image, None);
    assert_eq!(branding.accent_color, Some(RgbColor::new(1, 2, 3)));
    assert_eq!(policy.branding(), config.resolve(WEB).branding());
}

#[test]
fn the_engine_credit_shows_unless_the_preset_is_kiosk_or_the_manifest_says_so() {
    for (preset, expected) in [
        (PackPreset::Full, true),
        (PackPreset::Commercial, true),
        (PackPreset::Minimal, true),
        (PackPreset::Kiosk, false),
    ] {
        let config = PackConfig::from_preset(preset);
        for platform in TargetPlatform::ALL {
            assert_eq!(
                config.resolve(platform).show_engine_credit(),
                expected,
                "{preset:?}"
            );
        }
        let hidden = PackConfig::parse(&format!(
            "preset = \"{}\"\n[branding]\nshow_engine_credit = false\n",
            preset.name()
        ));
        assert!(!hidden.resolve(DESKTOP).show_engine_credit());
        let shown = PackConfig::parse(&format!(
            "preset = \"{}\"\n[branding]\nshow_engine_credit = true\n",
            preset.name()
        ));
        assert!(shown.resolve(DESKTOP).show_engine_credit());
    }
    assert!(SettingsPolicy::unpackaged(DESKTOP).show_engine_credit());
}

// --- [controls.touch_layout] ------------------------------------------------------------------

#[test]
fn no_touch_layout_is_no_offset_and_a_diamond() {
    for platform in TargetPlatform::ALL {
        let layout = *PackConfig::default()
            .resolve(platform)
            .controls()
            .touch_layout();
        assert_eq!(layout, TouchLayoutConfig::default());
        assert_eq!(layout.dpad_offset, [0.0, 0.0]);
        assert_eq!(layout.buttons_offset, [0.0, 0.0]);
        assert_eq!(layout.button_arrangement, ButtonArrangement::Diamond);
    }
}

#[test]
fn the_touch_layout_reads_from_the_controls_table() {
    let config = PackConfig::parse(EXAMPLE);
    let layout = config.resolve(ANDROID).controls().touch_layout().to_owned();
    assert_eq!(layout.dpad_offset, [0.02, 0.04]);
    assert_eq!(layout.buttons_offset, [0.02, 0.04]);
    assert_eq!(layout.button_arrangement, ButtonArrangement::Diamond);
    assert_eq!(config.resolve(DESKTOP).controls().touch_layout(), &layout);
    round_trips(&config);
}

#[test]
fn touch_offsets_are_clamped_and_finite() {
    let read = |value: &str| {
        let text = format!("[controls.touch_layout]\ndpad_offset = {value}\n");
        *PackConfig::parse(&text)
            .resolve(ANDROID)
            .controls()
            .touch_layout()
    };
    assert_eq!(read("[0.5, -0.9]").dpad_offset, [0.2, -0.2]);
    assert_eq!(read("[0.2, -0.2]").dpad_offset, [0.2, -0.2]);
    assert_eq!(read("[1, -1]").dpad_offset, [0.2, -0.2]);
    assert_eq!(read("[-0.0, 0.0]").dpad_offset, [0.0, 0.0]);
    assert_eq!(read("[1_0e-3, \"0.05\"]").dpad_offset, [0.01, 0.05]);
    assert_eq!(MAX_TOUCH_OFFSET, 0.2);
    // Not two finite numbers: the whole pair is dropped.
    for bad in [
        "[nan, 0.1]",
        "[0.1, inf]",
        "[0.1, -inf]",
        "[0.1]",
        "[]",
        "[0.1, 0.2, 0.3]",
        "0.1",
        "\"0.1, 0.2\"",
        "[0.1, [0.2]]",
        "[0.1, \"x\"]",
        "[0.1, true]",
    ] {
        assert_eq!(read(bad).dpad_offset, [0.0, 0.0], "{bad}");
    }
    // A bad pair does not undo an earlier good one.
    let config = PackConfig::parse(
        "[controls.touch_layout]\ndpad_offset = [0.05, 0.06]\ndpad_offset = [nan, 0.0]\n",
    );
    assert_eq!(
        config.base.controls.touch_layout.dpad_offset,
        Some([0.05, 0.06])
    );
}

#[test]
fn a_layout_made_by_hand_is_checked_when_it_resolves() {
    let sane = TouchLayoutConfig {
        dpad_offset: [f32::NAN, 9.0],
        buttons_offset: [f32::NEG_INFINITY, -0.0],
        button_arrangement: ButtonArrangement::Row,
    }
    .sanitized();
    assert_eq!(sane.dpad_offset, [0.0, 0.2]);
    assert_eq!(sane.buttons_offset, [0.0, 0.0]);

    let mut config = PackConfig::default();
    config.base.controls.touch_layout.dpad_offset = Some([f32::NAN, 3.0]);
    let policy = config.resolve(WEB);
    assert_eq!(policy.controls().touch_layout().dpad_offset, [0.0, 0.2]);
    assert_eq!(policy, policy.clone());
}

#[test]
fn button_arrangements_read_in_any_letter_case() {
    for arrangement in ButtonArrangement::ALL {
        assert_eq!(
            ButtonArrangement::from_name(arrangement.name()),
            Some(arrangement)
        );
    }
    assert_eq!(
        ButtonArrangement::from_name(" ARC "),
        Some(ButtonArrangement::Arc)
    );
    assert_eq!(ButtonArrangement::from_name("ring"), None);
    assert_eq!(ButtonArrangement::default(), ButtonArrangement::Diamond);
    let config = PackConfig::parse("[controls.touch_layout]\nbutton_arrangement = \"Row\"\n");
    let layout = config.resolve(DESKTOP);
    assert_eq!(
        layout.controls().touch_layout().button_arrangement,
        ButtonArrangement::Row
    );
    let bad = PackConfig::parse(
        "[controls.touch_layout]\nbutton_arrangement = \"arc\"\nbutton_arrangement = \"ring\"\n",
    );
    assert_eq!(
        bad.base.controls.touch_layout.button_arrangement,
        Some(ButtonArrangement::Arc)
    );
}

#[test]
fn a_platform_touch_layout_overrides_the_base_field_by_field() {
    let config = PackConfig::parse(
        "[controls.touch_layout]\n\
         dpad_offset = [0.02, 0.04]\nbuttons_offset = [0.05, 0.06]\nbutton_arrangement = \"arc\"\n\
         [platform.android.controls.touch_layout]\n\
         dpad_offset = [-0.1, 0.0]\n\
         [platform.web.controls.touch_layout]\n\
         button_arrangement = \"row\"\n",
    );
    let desktop = *config.resolve(DESKTOP).controls().touch_layout();
    assert_eq!(desktop.dpad_offset, [0.02, 0.04]);
    assert_eq!(desktop.button_arrangement, ButtonArrangement::Arc);

    let android = *config.resolve(ANDROID).controls().touch_layout();
    assert_eq!(android.dpad_offset, [-0.1, 0.0]);
    assert_eq!(android.buttons_offset, [0.05, 0.06]);
    assert_eq!(android.button_arrangement, ButtonArrangement::Arc);

    let web = *config.resolve(WEB).controls().touch_layout();
    assert_eq!(web.dpad_offset, [0.02, 0.04]);
    assert_eq!(web.buttons_offset, [0.05, 0.06]);
    assert_eq!(web.button_arrangement, ButtonArrangement::Row);
    round_trips(&config);
    let text = config.to_toml();
    assert!(text.contains("[platform.android.controls.touch_layout]\ndpad_offset = [-0.1, 0.0]\n"));
    assert!(text.contains("[platform.web.controls.touch_layout]\nbutton_arrangement = \"row\"\n"));
}

#[test]
fn a_platform_alone_can_set_a_touch_layout() {
    let config = PackConfig::parse(
        "[platform.android.controls.touch_layout]\nbuttons_offset = [0.1, 0.1]\n",
    );
    assert_eq!(
        config
            .resolve(ANDROID)
            .controls()
            .touch_layout()
            .buttons_offset,
        [0.1, 0.1]
    );
    assert_eq!(
        config
            .resolve(DESKTOP)
            .controls()
            .touch_layout()
            .buttons_offset,
        [0.0, 0.0]
    );
    // It is not a `[controls]` key or a settings table.
    assert!(!config.android.controls.is_empty());
    assert!(config.base.controls.is_empty());
    round_trips(&config);
}

// --- [platform.android.features] --------------------------------------------------------------

#[test]
fn android_feature_defaults_depend_on_the_preset() {
    for preset in PackPreset::ALL {
        let features = PackConfig::from_preset(preset)
            .resolve(ANDROID)
            .android_features();
        assert_eq!(features.internet, preset == PackPreset::Full, "{preset:?}");
        assert!(features.vibrate, "{preset:?}");
        assert!(features.keep_screen_on, "{preset:?}");
        assert_eq!(features.orientation, AndroidOrientation::SensorLandscape);
    }
    // No manifest at all is `full`: the network stays.
    assert!(
        SettingsPolicy::unpackaged(ANDROID)
            .android_features()
            .internet
    );
    // A manifest with no preset is `commercial`: it goes.
    assert!(
        !PackConfig::parse("")
            .resolve(ANDROID)
            .android_features()
            .internet
    );
}

#[test]
fn android_features_read_and_override_the_preset() {
    let config = PackConfig::parse(
        "preset = \"kiosk\"\n[platform.android.features]\n\
         internet = true\nvibrate = false\nkeep_screen_on = false\norientation = \"Portrait\"\n",
    );
    let features = config.resolve(ANDROID).android_features();
    assert_eq!(
        features,
        AndroidFeaturesPolicy {
            internet: true,
            vibrate: false,
            keep_screen_on: false,
            orientation: AndroidOrientation::Portrait,
        }
    );
    round_trips(&config);

    let full =
        PackConfig::parse("preset = \"full\"\n[platform.android.features]\ninternet = false\n");
    assert!(!full.resolve(ANDROID).android_features().internet);
}

#[test]
fn android_features_drop_what_makes_no_sense() {
    let config = PackConfig::parse(
        "[platform.android.features]\n\
         internet = true\ninternet = \"maybe\"\n\
         orientation = \"portrait\"\norientation = \"upside_down\"\n\
         vibrate = [true]\nunknown = 1\n",
    );
    assert_eq!(config.android_features.internet, Some(true));
    assert_eq!(
        config.android_features.orientation,
        Some(AndroidOrientation::Portrait)
    );
    assert_eq!(config.android_features.vibrate, None);
}

#[test]
fn the_orientations_have_their_android_codes() {
    assert_eq!(AndroidOrientation::SensorLandscape.manifest_code(), 6);
    assert_eq!(AndroidOrientation::Landscape.manifest_code(), 0);
    assert_eq!(AndroidOrientation::Portrait.manifest_code(), 1);
    assert_eq!(AndroidOrientation::Auto.manifest_code(), 10);
    for orientation in AndroidOrientation::ALL {
        // 11 (`userLandscape`) is the blank app's alone: its activity follows the phone's
        // auto-rotate there, and a packaged game keeps what its pack asks for.
        assert_ne!(orientation.manifest_code(), 11);
        assert_eq!(
            AndroidOrientation::from_name(orientation.name()),
            Some(orientation)
        );
    }
    assert_eq!(
        AndroidOrientation::from_name(" SENSOR_LANDSCAPE "),
        Some(AndroidOrientation::SensorLandscape)
    );
    assert_eq!(AndroidOrientation::from_name("sensor landscape"), None);
    assert_eq!(
        AndroidOrientation::default(),
        AndroidOrientation::SensorLandscape
    );
}

#[test]
fn no_vibrate_permission_locks_haptics_off_on_android_only() {
    let config = PackConfig::parse("[platform.android.features]\nvibrate = false\n");
    let android = config.resolve(ANDROID);
    assert_eq!(android.locked_value("haptics"), Some("0"));
    assert!(android.is_locked("haptics"));
    assert!(!android.is_setting_visible("haptics"));
    assert!(!android.resolve_settings(Some("haptics=1\n")).haptics);
    assert!(!android.resolve_settings(None).haptics);

    for platform in [DESKTOP, WEB] {
        let policy = config.resolve(platform);
        assert!(!policy.is_locked("haptics"), "{platform:?}");
        assert!(policy.resolve_settings(Some("haptics=1\n")).haptics);
    }

    // The default (vibrate on) leaves haptics to the player, and shows it in the touch set.
    let on = PackConfig::parse("[platform.android.features]\nvibrate = true\n").resolve(ANDROID);
    assert!(!on.is_locked("haptics"));
    assert!(on.is_setting_visible("haptics"));
    assert!(!PackConfig::default().resolve(ANDROID).is_locked("haptics"));
}

#[test]
fn a_manifest_can_still_override_the_haptics_lock() {
    // A default of its own lifts the lock, as it does a preset's.
    let defaulted = PackConfig::parse(
        "[defaults]\nhaptics = true\n[platform.android.features]\nvibrate = false\n",
    )
    .resolve(ANDROID);
    assert!(!defaulted.is_locked("haptics"));
    assert!(defaulted.resolve_settings(None).haptics);

    // A platform's default does too.
    let platform_default = PackConfig::parse(
        "[platform.android.defaults]\nhaptics = false\n[platform.android.features]\nvibrate = false\n",
    )
    .resolve(ANDROID);
    assert!(!platform_default.is_locked("haptics"));

    // An explicit lock wins over the feature's.
    let locked_on = PackConfig::parse(
        "[locked]\nhaptics = true\n[platform.android.features]\nvibrate = false\n",
    )
    .resolve(ANDROID);
    assert_eq!(locked_on.locked_value("haptics"), Some("1"));
    let locked_off = PackConfig::parse(
        "[platform.android.locked]\nhaptics = false\n[platform.android.features]\nvibrate = false\n",
    )
    .resolve(ANDROID);
    assert_eq!(locked_off.locked_value("haptics"), Some("0"));
}

// --- [runtime] ----------------------------------------------------------------------------------

#[test]
fn runtime_defaults_depend_on_the_preset() {
    for preset in PackPreset::ALL {
        let behavior = PackConfig::from_preset(preset)
            .resolve(DESKTOP)
            .runtime_behavior();
        assert_eq!(
            behavior,
            RuntimeBehaviorPolicy {
                mute_on_unfocus: preset != PackPreset::Full,
                pause_on_unfocus: false,
                confirm_on_exit: false,
            },
            "{preset:?}"
        );
    }
    let none = SettingsPolicy::unpackaged(WEB).runtime_behavior();
    assert!(!none.mute_on_unfocus);
}

#[test]
fn runtime_values_override_and_round_trip() {
    let config = PackConfig::parse(
        "preset = \"full\"\n[runtime]\nmute_on_unfocus = true\npause_on_unfocus = true\nconfirm_on_exit = true\n",
    );
    for platform in TargetPlatform::ALL {
        assert_eq!(
            config.resolve(platform).runtime_behavior(),
            RuntimeBehaviorPolicy {
                mute_on_unfocus: true,
                pause_on_unfocus: true,
                confirm_on_exit: true,
            }
        );
    }
    round_trips(&config);

    let quiet = PackConfig::parse(
        "preset = \"kiosk\"\n[runtime]\nmute_on_unfocus = false\nconfirm_on_exit = \"sure\"\n",
    );
    let behavior = quiet.resolve(DESKTOP).runtime_behavior();
    assert!(!behavior.mute_on_unfocus);
    assert!(!behavior.confirm_on_exit);
    assert_eq!(quiet.runtime.confirm_on_exit, None);
}

// --- backward compatibility ---------------------------------------------------------------------

/// A manifest of Phase 1 and 2 tables alone.
const OLD: &str = r##"
schema = 1
preset = "minimal"

[ui]
settings_menu = true
visible_settings = ["master_volume", "pad_layout"]

[defaults]
master_volume = 80

[locked]
no_clip = false

[controls]
mode = "hybrid"
wasd_movement = true
pad_buttons = "three"

[controls.labels]
confirm = "Interact"

[controls.keys]
E = "confirm"

[platform.desktop.window]
fullscreen = true

[platform.android.ui]
quick_bar = false

[platform.android.controls]
pad_buttons = "classic"
"##;

#[test]
fn old_manifests_write_no_phase_3_tables() {
    for text in [OLD, "", "preset = \"kiosk\"\n", "preset = \"full\"\n"] {
        let config = PackConfig::parse(text);
        let written = config.to_toml();
        for absent in ["branding", "runtime", "features", "touch_layout", "[["] {
            assert!(!written.contains(absent), "{absent} in:\n{written}");
        }
        assert!(config.branding.is_empty());
        assert_eq!(config.android_features, AndroidFeaturesConfig::default());
        assert_eq!(config.runtime, RuntimeBehaviorConfig::default());
        round_trips(&config);
    }
    assert_eq!(
        PackConfig::default().to_toml(),
        "schema = 1\npreset = \"full\"\n"
    );
}

#[test]
fn old_manifests_resolve_as_before() {
    let config = PackConfig::parse(OLD);
    for platform in TargetPlatform::ALL {
        let policy = config.resolve(platform);
        assert_eq!(policy.branding(), &BrandingConfig::default());
        assert_eq!(
            policy.controls().touch_layout(),
            &TouchLayoutConfig::default()
        );
        assert_eq!(policy.controls().mode(), Some(ControlMode::Hybrid));
        assert!(!policy.is_locked("haptics"), "{platform:?}");
        assert!(!policy.runtime_behavior().pause_on_unfocus);
    }
    assert!(config.resolve(DESKTOP).window().fullscreen);
    assert_eq!(config.resolve(DESKTOP).locked_value("no_clip"), Some("0"));
}

#[test]
fn tables_of_every_phase_written_together_stay_in_a_stable_order() {
    let config = PackConfig::parse(
        &format!("{OLD}{EXAMPLE}").replace("schema = 1\npreset = \"commercial\"", ""),
    );
    let text = config.to_toml();
    let at = |needle: &str| {
        text.find(needle)
            .unwrap_or_else(|| panic!("{needle} in\n{text}"))
    };
    assert!(at("[controls.keys]") < at("[controls.touch_layout]"));
    assert!(at("[controls.touch_layout]") < at("[branding]"));
    assert!(at("[branding]") < at("[[branding.links]]"));
    assert!(at("[[branding.links]]") < at("[runtime]"));
    assert!(at("[runtime]") < at("[platform.desktop.window]"));
    assert!(at("[platform.android.controls]") < at("[platform.android.features]"));
    assert_eq!(text.matches("[[branding.links]]").count(), 2);
    round_trips(&config);
}

#[test]
fn the_phase_3_tables_do_not_disturb_the_settings() {
    let plain = PackConfig::parse(OLD);
    let both = PackConfig::parse(
        &format!("{OLD}{EXAMPLE}").replace("schema = 1\npreset = \"commercial\"", ""),
    );
    for platform in [DESKTOP, WEB] {
        assert_eq!(
            plain.resolve(platform).resolve_settings(None),
            both.resolve(platform).resolve_settings(None)
        );
    }
    // Android differs only in what Phase 3 says; this manifest keeps vibrate on.
    assert_eq!(
        plain.resolve(ANDROID).resolve_settings(None),
        both.resolve(ANDROID).resolve_settings(None)
    );
    assert_eq!(
        plain.resolve(ANDROID).controls().mode(),
        both.resolve(ANDROID).controls().mode()
    );
}
