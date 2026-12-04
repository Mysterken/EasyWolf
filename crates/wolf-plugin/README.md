# wolf-plugin

The container readers the player front ends (`wolf-desktop`, `wolf-web`, `wolf-android`) ask
for: `wolf_plugin::container_registry()`. Built as it is, this crate gives the built-in readers
of `wolf-host`.

It is a swap point, not a workspace member. A plugin is a crate named `wolf-plugin` in
`plugins/<name>/` offering the same function; `just plug <name>` points every build of the
checkout at it through the git-ignored `.cargo/config.toml`, and `just unplug` points them back
here. See [`docs/public/guides/contrib_plugins.md`](../../docs/public/guides/contrib_plugins.md).
