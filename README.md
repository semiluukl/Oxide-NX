# Oxide-NX

**Minecraft Beta 1.7.3, reimagined for Nintendo Switch.**

[![Version](https://img.shields.io/badge/version-0.5.2-38a9c5)](OXIDE-NX-CHANGELOG.md)
[![Platform](https://img.shields.io/badge/platform-Nintendo%20Switch-red)](BUILDING-SWITCH.md)
[![License](https://img.shields.io/badge/license-GPL--3.0-blue)](LICENSE)

Oxide-NX is an unofficial native Nintendo Switch port of [Oxide](https://github.com/OldSchoolMinecraft/Oxide), the Minecraft Beta 1.7.3 client from OldSchoolMinecraft. Its goal is to preserve classic Minecraft gameplay while delivering a controller-first experience inspired by Legacy Console Edition.

The client runs natively on ARM64 using Horizon-Switch and libnx. It does not require Java, Android, Linux or an emulator on the console.

## Features

- **Native rendering:** Vulkan through Mesa/NVK, adjustable render resolution, automatic resolution scaling and Switch-oriented graphics presets.
- **Classic gameplay:** Beta 1.7.3 singleplayer and multiplayer, based on the upstream Oxide client.
- **Controller-first menus:** Directional button navigation, server-list scrolling and native on-screen keyboard entry.
- **Quick Action Wheel:** Hold Minus to access server commands, quick chat and eight built-in Oxide emotes; tap Minus for regular chat.
- **Graphical controls guide:** A labeled Nintendo Switch diagram with separate Gameplay, Menus, Quick Actions and Keyboard pages.
- **Console HUD:** Context-sensitive button hints, held-item names and Full, Compact or Off modes.
- **Platform improvements:** Native audio, audio resume handling, networking compatibility, thread cleanup and performance diagnostics.

## Development status

**v0.5.2 — experimental homebrew.** The client has been built and tested during development on a modded original Nintendo Switch. A portable builder has successfully compiled in the existing development environment. A clean-machine build and the exact NVK archive provenance still need verification. Compatibility across all Switch models, firmware versions, servers and texture packs is not established.

## Installation

An NRO built from this source can be placed at:

```text
sdmc:/switch/Oxide-NX/Oxide-NX.nro
```

Launch Homebrew Menu with full application memory (typically by holding R while launching an installed game on Atmosphère), rather than using Album applet mode. Start Oxide-NX from Homebrew Menu.

Use your own legally obtained game assets where required. See [the build guide](BUILDING-SWITCH.md) for asset configuration and build output locations. Back up your worlds and configuration before upgrading. When updating an existing installation, replace only the NRO unless a release explicitly requires other files.

## Controller reference

| Input | Gameplay |
| --- | --- |
| Left stick / right stick | Move / look |
| ZL / ZR | Place or use / mine or attack |
| A / B | Jump / drop |
| X or Y | Inventory |
| L / R | Previous / next hotbar slot |
| Left stick click / right stick click | Perspective / toggle sneak |
| Plus | Pause |
| Tap Minus / hold Minus | Chat / Quick Action Wheel |
| D-pad up / down | Debug / toggle HUD |
| D-pad left / right | Screenshot / hold to zoom |

Open **Options → Controls** for the graphical guide. Set **Options → Console HUD** to Full, Compact or Off to choose your preferred HUD.

While the Quick Action Wheel is open, aim with the right stick, change pages with L/R, select with A or release Minus, and cancel with B. Returning the stick to its center clears the selection. Vote and quick-chat commands are multiplayer shortcuts; support for individual commands depends on the server. Remote emote visibility depends on compatible HydraProtocol support.

## Building from source

The project consists of two neighboring repositories:

- [Oxide-NX](https://github.com/semiluukl/Oxide-NX): client and native build glue.
- [Oxide-NX-Horizon](https://github.com/semiluukl/Oxide-NX-Horizon): patched platform dependencies.

See **[Building for Nintendo Switch](BUILDING-SWITCH.md)** for setup, pinned platform revision, compiler profiles and the current NVK limitation. The repository is not yet a verified one-command clean build.

## Contributing

Bug reports and contributions are welcome. Include the commit or version, console model, graphics settings, reproduction steps and relevant redacted logs. Do not upload saved login passwords, tokens, private server information or copyrighted assets.

## Credits and licensing

Oxide-NX builds on the work of [OldSchoolMinecraft/Oxide](https://github.com/OldSchoolMinecraft/Oxide), [MakrSas/horizon-switch](https://github.com/MakrSas/horizon-switch), [libnx](https://github.com/switchbrew/libnx), the Mesa/NVK community and [JohnUzoka/bevy-horizon](https://github.com/JohnUzoka/bevy-horizon).

The modified Oxide client retains its upstream GPL-3.0 license. Dependencies retain their respective licenses. See [LICENSE](LICENSE), [third-party notices](switch-build/THIRD_PARTY_NOTICES.md) and the original upstream documentation and license files.

This is an independent fan project and is not affiliated with Mojang, Microsoft or Nintendo. No proprietary Minecraft assets, Nintendo keys or proprietary SDK files are intended for distribution with this project.
