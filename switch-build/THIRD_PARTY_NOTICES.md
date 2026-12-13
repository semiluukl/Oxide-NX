# Third-party notices and source references

This package contains new source glue and scripts written for the Oxide-NX port. GPL-3.0 license text is included for this overlay. Upstream code is fetched separately; retain all upstream notices, licenses, and source obligations when distributing a modified binary. Review the resolved transitive dependencies before any release.

- Oxide: https://github.com/OldSchoolMinecraft/Oxide — GPL-3.0 per repository. Source anchors inspected: Cargo.toml, crates/oxide-client/Cargo.toml, src/main.rs, src/settings.rs, src/app/gamepad.rs, src/visuals/effects.rs, src/audio/spatial_audio.rs, vendor/wgpu-hal/OXIDE_PATCH.md.
- Horizon-Switch: https://github.com/MakrSas/horizon-switch — Horizon MIT per workspace. Reused at build time: switch/README.md, switch/scripts, switch/cargo-config.toml, custom target, std patch, nxshim, crates/horizon-nx, patched crates and HAL. Keep the upstream license and third-party notices.
- libnx: https://github.com/switchbrew/libnx — canonical upstream; consult its license and devkitPro package notices. Audio APIs inspected in nx/include/switch/services/audout.h and nx/source/services/audout.c.
- Mesa/NVK: https://github.com/danfromtico/mesa-switch and https://github.com/JohnUzoka/bevy-horizon — retain their individual licenses and notices, including those for incorporated Mesa and allocator code. Horizon's NVK script pins revisions.
- Rodio: https://github.com/RustAudio/rodio — 0.21.1; inspect its included Apache-2.0/MIT license notices in the resolved package. Mixer API and decoder/output separation inspected.
- OxideLA: https://github.com/Karmatical/OxideLA — reference only; no code imported.

Minecraft and Nintendo Switch are trademarks of their respective owners. This is unofficial, not endorsed by Mojang, Microsoft or Nintendo. No Minecraft game assets, Nintendo keys or Nintendo SDK files are distributed. The package icon is original geometric artwork.
