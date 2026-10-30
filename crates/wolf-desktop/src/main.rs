//! The `wolf-desktop` binary: the desktop player with the built-in container
//! formats. See [`wolf_desktop::run`].

fn main() -> Result<(), Box<dyn std::error::Error>> {
    wolf_desktop::run(std::env::args_os(), wolf_host::ContainerRegistry::builtin())
}
