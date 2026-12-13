//! The WGSL sources of the GPU renderer, and their entry points.
//!
//! The tests parse and validate every module with `naga` (no GPU needed) and hold the WGSL
//! structs to the sizes of their Rust twins in [`super::layout`].

/// Textured quads of the atlases (`quad.wgsl` with `quad_rgba.wgsl`).
pub const QUAD: &str = concat!(
    include_str!("shaders/quad.wgsl"),
    include_str!("shaders/quad_rgba.wgsl")
);
/// Textured quads of a planar 4:2:0 picture (`quad.wgsl` with `quad_yuv.wgsl`).
pub const QUAD_YUV: &str = concat!(
    include_str!("shaders/quad.wgsl"),
    include_str!("shaders/quad_yuv.wgsl")
);
/// Full-screen effects (`effect.wgsl`).
pub const EFFECT: &str = include_str!("shaders/effect.wgsl");

/// The vertex entry point of every module.
pub const VERTEX: &str = "vs_main";
/// The quad modules' fragment entry point for normal blending.
pub const FS_NORMAL: &str = "fs_normal";
/// The quad modules' fragment entry point for additive and subtractive blending.
pub const FS_WEIGHTED: &str = "fs_weighted";
/// The quad modules' fragment entry point for multiplicative blending.
pub const FS_MULTIPLY: &str = "fs_multiply";
/// [`EFFECT`]'s screen tone.
pub const FS_TONE: &str = "fs_tone";
/// [`EFFECT`]'s screen flash.
pub const FS_FLASH: &str = "fs_flash";
/// [`EFFECT`]'s plain transition.
pub const FS_TRANSITION: &str = "fs_transition";
/// [`EFFECT`]'s rule-image wipe.
pub const FS_RULE: &str = "fs_rule";
/// [`EFFECT`]'s whole-factor nearest enlargement (the UI scale).
pub const FS_UPSCALE: &str = "fs_upscale";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::layout::{EffectParams, Globals, QuadInstance};

    fn validated(source: &str) -> (naga::Module, naga::valid::ModuleInfo) {
        let module = naga::front::wgsl::parse_str(source)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(source)));
        // Downlevel capabilities only: the shaders must run on WebGL2 and GLES 3.0 too.
        let info = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .unwrap_or_else(|e| panic!("{}", e.emit_to_string(source)));
        (module, info)
    }

    fn entry_points(module: &naga::Module) -> Vec<(&str, naga::ShaderStage)> {
        module
            .entry_points
            .iter()
            .map(|entry| (entry.name.as_str(), entry.stage))
            .collect()
    }

    fn struct_size(module: &naga::Module, name: &str) -> u32 {
        module
            .types
            .iter()
            .find_map(|(_, ty)| match ty.inner {
                naga::TypeInner::Struct { span, .. } if ty.name.as_deref() == Some(name) => {
                    Some(span)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("no struct {name}"))
    }

    fn assert_quad_entry_points(source: &str) {
        let (module, _) = validated(source);
        let entries = entry_points(&module);
        for (name, stage) in [
            (VERTEX, naga::ShaderStage::Vertex),
            (FS_NORMAL, naga::ShaderStage::Fragment),
            (FS_WEIGHTED, naga::ShaderStage::Fragment),
            (FS_MULTIPLY, naga::ShaderStage::Fragment),
        ] {
            assert!(
                entries.contains(&(name, stage)),
                "{name} missing: {entries:?}"
            );
        }
    }

    #[test]
    fn the_quad_shader_validates_with_its_entry_points() {
        assert_quad_entry_points(QUAD);
    }

    #[test]
    fn the_planar_quad_shader_validates_with_its_entry_points() {
        assert_quad_entry_points(QUAD_YUV);
    }

    #[test]
    fn the_effect_shader_validates_with_its_entry_points() {
        let (module, _) = validated(EFFECT);
        let entries = entry_points(&module);
        for name in [FS_TONE, FS_FLASH, FS_TRANSITION, FS_RULE, FS_UPSCALE] {
            assert!(
                entries.contains(&(name, naga::ShaderStage::Fragment)),
                "{name} missing: {entries:?}"
            );
        }
        assert!(entries.contains(&(VERTEX, naga::ShaderStage::Vertex)));
    }

    #[test]
    fn wgsl_structs_match_their_rust_layouts() {
        let (quad, _) = validated(QUAD);
        let (planar, _) = validated(QUAD_YUV);
        let (effect, _) = validated(EFFECT);
        assert_eq!(struct_size(&quad, "Globals") as usize, size_of::<Globals>());
        assert_eq!(
            struct_size(&planar, "Globals") as usize,
            size_of::<Globals>()
        );
        assert_eq!(
            struct_size(&effect, "Params") as usize,
            size_of::<EffectParams>()
        );
        // The vertex attributes of `VertexIn` (all but the vertex index) are the instance's rows.
        let rows = quad
            .types
            .iter()
            .find_map(|(_, ty)| match &ty.inner {
                naga::TypeInner::Struct { members, .. }
                    if ty.name.as_deref() == Some("VertexIn") =>
                {
                    Some(members.len() - 1)
                }
                _ => None,
            })
            .expect("VertexIn");
        assert_eq!(rows * 16, size_of::<QuadInstance>());
    }
}
