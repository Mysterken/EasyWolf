// crates/wolf-host/build.rs
use slint_build::{CompilerConfiguration, EmbedResourcesKind};

fn main() {
    let config = CompilerConfiguration::new()
        .with_style("material".into())
        .embed_resources(EmbedResourcesKind::EmbedForSoftwareRenderer);
    slint_build::compile_with_config("ui/settings.slint", config)
        .expect("slint compilation failed");
}
