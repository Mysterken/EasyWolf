//! RGBA color and Porter-Duff source-over compositing.

/// An 8-bit-per-channel RGBA color with straight (non-premultiplied) alpha.
///
/// `repr(C)` with four bytes, so a slice of colors is a slice of RGBA texels (`bytemuck::cast_slice`)
/// a presenter uploads as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const TRANSPARENT: Self = Self::rgba(0, 0, 0, 0);
    pub const BLACK: Self = Self::rgb(0, 0, 0);
    pub const WHITE: Self = Self::rgb(255, 255, 255);
    pub const RED: Self = Self::rgb(255, 0, 0);
    pub const GREEN: Self = Self::rgb(0, 255, 0);
    pub const BLUE: Self = Self::rgb(0, 0, 255);

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self::rgba(r, g, b, 255)
    }

    /// Packed `0xAARRGGBB`, the layout of most desktop framebuffers.
    pub const fn to_u32_argb(self) -> u32 {
        u32::from_be_bytes([self.a, self.r, self.g, self.b])
    }

    /// Packed `0xRRGGBBAA`.
    pub const fn to_u32_rgba(self) -> u32 {
        u32::from_be_bytes([self.r, self.g, self.b, self.a])
    }

    /// Composites `self` over `bg` (source-over), in rounded integer arithmetic:
    /// `a_out = a_src + a_bg * (255 - a_src) / 255` and
    /// `c_out = (c_src * a_src + c_bg * a_bg * (255 - a_src) / 255) / a_out`.
    pub fn blend_over(self, bg: Self) -> Self {
        match self.a {
            255 => return self,
            0 => return bg,
            _ => {}
        }
        let src_a = u32::from(self.a);
        let inv_a = 255 - src_a;
        // Background alpha that shows through the source, scaled to 0..=255.
        let bg_weight = (u32::from(bg.a) * inv_a + 127) / 255;
        let out_a = src_a + bg_weight;

        let channel = |src: u8, dst: u8| {
            let num = u32::from(src) * src_a + u32::from(dst) * bg_weight;
            to_u8((num + out_a / 2) / out_a)
        };

        Self {
            r: channel(self.r, bg.r),
            g: channel(self.g, bg.g),
            b: channel(self.b, bg.b),
            a: to_u8(out_a),
        }
    }
}

fn to_u8(value: u32) -> u8 {
    u8::try_from(value).unwrap_or(u8::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn packs_integers() {
        let c = Color::rgba(0x12, 0x34, 0x56, 0x78);
        assert_eq!(c.to_u32_argb(), 0x7812_3456);
        assert_eq!(c.to_u32_rgba(), 0x1234_5678);
        assert_eq!(Color::WHITE.to_u32_argb(), 0xFFFF_FFFF);
        assert_eq!(Color::BLACK.to_u32_argb(), 0xFF00_0000);
        assert_eq!(Color::RED.to_u32_argb(), 0xFFFF_0000);
        assert_eq!(Color::GREEN.to_u32_rgba(), 0x00FF_00FF);
        assert_eq!(Color::BLUE.to_u32_rgba(), 0x0000_FFFF);
        assert_eq!(Color::TRANSPARENT.to_u32_argb(), 0);
        assert_eq!(Color::default(), Color::TRANSPARENT);
    }

    #[test]
    fn opaque_source_replaces() {
        assert_eq!(Color::RED.blend_over(Color::BLUE), Color::RED);
        assert_eq!(Color::RED.blend_over(Color::TRANSPARENT), Color::RED);
    }

    #[test]
    fn transparent_source_is_a_no_op() {
        let bg = Color::rgba(10, 20, 30, 40);
        assert_eq!(Color::TRANSPARENT.blend_over(bg), bg);
        assert_eq!(Color::rgba(255, 255, 255, 0).blend_over(bg), bg);
    }

    #[test]
    fn semi_transparent_over_opaque_background() {
        // 50% white over black: mid grey, opaque.
        let half_white = Color::rgba(255, 255, 255, 128);
        assert_eq!(
            half_white.blend_over(Color::BLACK),
            Color::rgb(128, 128, 128)
        );
        // 25% red over opaque blue.
        let quarter_red = Color::rgba(255, 0, 0, 64);
        assert_eq!(quarter_red.blend_over(Color::BLUE), Color::rgb(64, 0, 191));
    }

    #[test]
    fn semi_transparent_over_transparent_keeps_color() {
        // Nothing underneath: the source color survives with its own alpha.
        let src = Color::rgba(200, 100, 50, 128);
        assert_eq!(src.blend_over(Color::TRANSPARENT), src);
    }

    #[test]
    fn semi_transparent_over_semi_transparent() {
        let out = Color::rgba(255, 0, 0, 128).blend_over(Color::rgba(0, 0, 255, 128));
        // a_out = 128 + 128 * 127 / 255 = 192.
        assert_eq!(out, Color::rgba(170, 0, 85, 192));
    }
}
