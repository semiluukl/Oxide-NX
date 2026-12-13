#!/usr/bin/env bash
# Oxide-NX v0.5.2 portable builder (place in Oxide/switch-build/).
set -euo pipefail
HERE=$(cd -- "$(dirname -- "$0")" && pwd -P)
OXIDE=$(cd "$HERE/.." && pwd -P)
mode=${1:-thin}
case "$mode" in
  thin) lto=thin; units=4 ;;
  cpu-only) lto=false; units=4 ;;
  baseline) lto=false; units=16 ;;
  -h|--help) echo 'Usage: switch-build/build-switch.sh [thin|cpu-only|baseline]'; exit 0 ;;
  *) echo "Unknown profile: $mode" >&2; exit 2 ;;
esac
if [[ ! -f "$OXIDE/Cargo.toml" || ! -f "$OXIDE/crates/oxide-client/src/main.rs" ]]; then
  echo 'Place this script in the Oxide checkout under switch-build/.' >&2; exit 1
fi
HORIZON="$OXIDE/../horizon-switch"
if [[ ! -f "$HORIZON/switch/scripts/env.sh" ]]; then
  echo 'Missing sibling horizon-switch checkout. Clone Oxide-NX-Horizon as horizon-switch.' >&2; exit 1
fi
HORIZON=$(cd "$HORIZON" && pwd -P)
for file in src/nx_audio.c src/nx_keyboard.c icon.jpg launch-args.example.txt; do
  [[ -f "$HERE/$file" ]] || { echo "Missing switch-build/$file" >&2; exit 1; }
done
export RUST_TOOLCHAIN=${RUST_TOOLCHAIN:-nightly-2026-10-25}
export DEVKITPRO=${DEVKITPRO:-/opt/devkitpro}
export SWITCH_BUILD="$OXIDE/target/oxide-nx-platform"
export CARGO_PROFILE_RELEASE_OPT_LEVEL=3
export CARGO_PROFILE_RELEASE_LTO="$lto"
export CARGO_PROFILE_RELEASE_CODEGEN_UNITS="$units"
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-2}
# Use Horizon's native toolchain environment, as in the original working builder.
source "$HORIZON/switch/scripts/env.sh"
for cmd in cargo rustc make patch elf2nro nacptool aarch64-none-elf-gcc aarch64-none-elf-ar; do
  command -v "$cmd" >/dev/null || { echo "Missing required tool: $cmd" >&2; exit 1; }
done
if ! grep -Fq 'target-cpu=cortex-a57' "$SWITCH_DIR/cargo-config.toml"; then
  echo 'Missing expected Cortex-A57 configuration; verify Horizon patches.' >&2; exit 1
fi
mkdir -p "$SWITCH_BUILD/nxshim"
# Do not silently substitute the older upstream Mesa build on a fresh machine.
NVK="$SWITCH_BUILD/nvk/lib/libvulkan_bh.a"
if [[ ! -s "$NVK" ]]; then
  echo "Missing NVK archive: $NVK" >&2
  echo 'The optimized NVK source revision and build recipe must be verified before a clean build.' >&2
  echo 'For now, use the known working archive in your existing build tree.' >&2
  exit 1
fi
bash "$SWITCH_DIR/scripts/prepare-std.sh"
sed 's|sdmc:/switch/horizon|sdmc:/switch/Oxide-NX|g' "$SWITCH_DIR/nxshim/nxshim.c" > "$SWITCH_BUILD/nxshim/nxshim.c"
cp "$HERE/src/nx_audio.c" "$SWITCH_BUILD/nxshim/nx_audio.c"
cp "$HERE/src/nx_keyboard.c" "$SWITCH_BUILD/nxshim/nx_keyboard.c"
for name in nxshim nx_audio nx_keyboard; do
  aarch64-none-elf-gcc -O2 -fno-omit-frame-pointer -march=armv8-a+crc+crypto -mtp=soft -fPIE -D__SWITCH__ -I"$DEVKITPRO/libnx/include" -c "$SWITCH_BUILD/nxshim/$name.c" -o "$SWITCH_BUILD/nxshim/$name.o"
done
aarch64-none-elf-ar rcs "$SWITCH_BUILD/nxshim/libnxshim.a" "$SWITCH_BUILD/nxshim/nxshim.o" "$SWITCH_BUILD/nxshim/nx_audio.o" "$SWITCH_BUILD/nxshim/nx_keyboard.o"
sed -e "s|@SWITCH_DIR@|$SWITCH_DIR|g" -e "s|@SWITCH_BUILD@|$SWITCH_BUILD|g" -e "s|@DEVKITPRO@|$DEVKITPRO|g" "$SWITCH_DIR/cargo-config.toml" > "$SWITCH_BUILD/cargo-config.toml"
cd "$OXIDE"
LOCK=(); [[ ${LOCKED:-1} != 1 ]] || LOCK+=(--locked)
# The native archive is passed through linker args, so force a relink.
touch crates/oxide-client/src/main.rs
cargo +"$RUST_TOOLCHAIN" build --release --config "$SWITCH_BUILD/cargo-config.toml" -p oxide-client "${LOCK[@]}" 2>&1 | tee "$SWITCH_BUILD/build.log"
ELF="$OXIDE/target/aarch64-nintendo-switch-newlib/release/oxide-client.elf"
[[ -s "$ELF" ]] || { echo "Missing ELF: $ELF" >&2; exit 1; }
OUT="$OXIDE/dist/switch/Oxide-NX"; mkdir -p "$OUT/config"
# Package to a temporary directory, preserving the previous NRO on failure.
TMP=$(mktemp -d "$OUT/.package.XXXXXXXX")
trap 'rm -rf -- "$TMP"' EXIT
nacptool --create 'Oxide-NX' 'Oxide-NX contributors' '0.5.2' "$TMP/Oxide-NX.nacp"
elf2nro "$ELF" "$TMP/Oxide-NX.nro" --icon="$HERE/icon.jpg" --nacp="$TMP/Oxide-NX.nacp"
[[ -s "$TMP/Oxide-NX.nro" ]]
if [[ ! -e "$OUT/config/launch-args.txt" ]]; then
  cp "$HERE/launch-args.example.txt" "$OUT/config/launch-args.txt"
fi
cp Cargo.lock "$SWITCH_BUILD/Cargo.lock"
# Retain the prior builder's native thread-reaper check when replacing a known-good NRO.
if command -v strings >/dev/null && [[ -s "$OUT/Oxide-NX.nro" ]]; then
  strings "$OUT/Oxide-NX.nro" > "$TMP/before.strings"
  strings "$TMP/Oxide-NX.nro" > "$TMP/after.strings"
  if grep -Fq '[THREAD REAPER] Started' "$TMP/before.strings" && ! grep -Fq '[THREAD REAPER] Started' "$TMP/after.strings"; then
    echo 'Thread reaper marker disappeared. Previous NRO retained.' >&2; exit 1
  fi
fi
mv -f -- "$TMP/Oxide-NX.nro" "$OUT/Oxide-NX.nro"
printf 'Build completed (%s): %s\n' "$mode" "$OUT/Oxide-NX.nro"
ls -lh "$OUT/Oxide-NX.nro"
