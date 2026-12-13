# Building Oxide-NX for Nintendo Switch

## Current status

The v0.5.2 builder has compiled successfully on the existing Debian development machine. It uses a prebuilt NVK static archive. Its exact source and build provenance have not yet been established, so a fresh clone alone is not sufficient to reproduce that build. Do not silently substitute another graphics driver and assume equivalent performance.

## Requirements

Use a 64-bit Linux host with adequate disk space (the upstream NVK recipe estimates around 20 GB for the driver build), Git, Python 3, make, patch, a host C compiler, Rustup and devkitPro. Docker or Podman is needed for the upstream container-based NVK recipe when that recipe is finalized.

Follow the [devkitPro setup documentation](https://devkitpro.org/wiki/Getting_Started). The development kit used devkitA64, libnx, switch-mesa, switch-libexpat, switch-zlib, switch-libzstd and Switch packaging tools. The original port kit used the following package installation commands after configuring the devkitPro package manager:

```sh
sudo dkp-pacman -Syu
sudo dkp-pacman -S devkitA64 libnx switch-mesa switch-libexpat switch-zlib switch-zstd switch-tools
rustup toolchain install nightly-2026-10-25 --component rust-src
```

The builder defaults to `nightly-2026-10-25`; the existing development environment used that configuration. Host package versions and the container image are not fully pinned. If the standard-library patch fails, investigate the toolchain compatibility rather than ignoring the failure.

## Source checkout

Both repositories must be accessible to your GitHub account while they are private. Their directory names matter because Cargo uses relative dependency paths.

```sh
mkdir -p Oxide-NX-port/work
cd Oxide-NX-port/work
git clone https://github.com/semiluukl/Oxide-NX.git Oxide
git clone https://github.com/semiluukl/Oxide-NX-Horizon.git horizon-switch
git -C horizon-switch checkout --detach 2272b7a3
cd Oxide
```

The platform revision above is the reported commit for the v0.5.2 port. The client source snapshot was committed as `71bd31f`; subsequent documentation commits may follow it. Keep the two checkouts as siblings. Do not run the old source-overlay installer against these already-patched repositories.

## Graphics archive — current blocker

The builder requires a compatible archive at:

```text
target/oxide-nx-platform/nvk/lib/libvulkan_bh.a
```

The existing tested development archive was reported with SHA-256:

```text
3096c417b0c53b3ccc49e1d4c569762f2801816dc5f8c9d2dc2e7d35631712e8
```

This hash identifies that artifact, not its source revision or a guaranteed reproducible build. The local Mesa checkout reported `606441c90e459028a50fca352daebfc20211f890` from danfromtico/mesa-switch, and the bevy-horizon checkout reported `3eac779b232ee47cd0eb957676c64386ac7b0f1d`. Those checkout revisions alone do not prove which sources produced the archive. The optimized driver recipe is still under investigation.

For developers who already possess the known working archive, preserve a backup outside `target/` and copy it to the path above. Do not download or distribute an unverified binary archive. Resolve the corresponding source, build recipe and license obligations before any binary release.

## Compile

From the `Oxide` directory, once the required archive and toolchain are available:

```sh
./switch-build/build-switch.sh
```

The script prepares the patched Rust standard library, compiles the native platform shim, audio and keyboard sources, builds the Rust client and packages the ELF into an NRO. It defaults to locked Cargo dependencies and preserves an existing NRO if packaging fails.

Alternative compiler profiles:

```sh
./switch-build/build-switch.sh cpu-only
./switch-build/build-switch.sh baseline
```

Default `thin` uses ThinLTO and four codegen units. `cpu-only` disables LTO with four units. `baseline` disables LTO with sixteen units. `CARGO_BUILD_JOBS` defaults to 2; `DEVKITPRO` defaults to `/opt/devkitpro`. `RUST_TOOLCHAIN` can be overridden when necessary. Use `LOCKED=0` only when intentionally resolving dependency changes, and review the resulting Cargo.lock diff.

Build output:

```text
dist/switch/Oxide-NX/Oxide-NX.nro
```

Cargo log:

```text
target/oxide-nx-platform/build.log
```

## Installation and assets

Copy the generated NRO and the example configuration for a new installation into `sdmc:/switch/Oxide-NX/`. For existing installations, preserve configuration, assets and worlds. Use full application-memory Homebrew Menu rather than Album applet mode.

The original port kit documented placing a legally obtained Beta 1.7.3 JAR or compatible texture pack under `assets/` and setting `--assets` in `config/launch-args.txt`. Legacy sound resources can be supplied under `assets/resources/` with `--sounds` and the path in that configuration file. See `switch-build/launch-args.example.txt` and the upstream asset documentation for supported arguments. `--offline` prevents automatic resource downloads. Do not include proprietary assets in commits or release packages.

## Before publishing binaries

- Identify the exact NVK build sources, patches, tools and license notices.
- Verify the source and build scripts on a clean checkout without the original developer's caches or absolute paths.
- Confirm the native shim and all required dependencies are included.
- Test the generated NRO in handheld mode, with singleplayer and multiplayer, controller navigation, audio after HOME and restart, HUD modes and world saving.
- Provide corresponding source and required notices for the binary and incorporated dependencies.

This guide describes the existing build process and its known limitations; it is not a claim that clean-machine reproduction has already passed.
