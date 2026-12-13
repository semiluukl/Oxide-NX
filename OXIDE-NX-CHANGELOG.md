# Oxide-NX changelog

## 0.5.2 — Console HUD

- Added a console-oriented HUD with controller button glyphs and contextual action hints.
- Added held-item names and Full, Compact and Off HUD modes.
- Added persistent HUD preferences and layout adjustments for the existing hotbar, chat and minimap.
- Added a portable Switch builder with versioned NRO metadata and locked dependency support; clean NVK setup remains outstanding.

## 0.5.1 — Graphical controller guide

- Added the illustrated Switch controls screen with labeled button callouts.
- Added Gameplay, Menus, Quick Actions and Keyboard pages.
- Preserved keyboard bindings on their own page.

## 0.5.0 — Quick Action Wheel

- Added tap/hold Minus gestures for regular chat and the radial menu.
- Added vote commands, quick chat phrases and eight built-in Oxide emotes.
- Added right-stick selection, L/R paging, A confirmation and B cancellation.
- Suppressed competing controller gameplay actions while the wheel is active.

## 0.4.x — Controller menus

- Expanded native keyboard support to existing text fields.
- Added controller focus, selection outlines and directional menu navigation.
- Improved multiplayer server-list navigation and scrolling.
- Prevented unintended diagonal jumps during horizontal menu navigation.

## 0.3.x — Performance and stability

- Added dynamic render resolution and Switch-oriented graphics presets.
- Reduced unnecessary chunk meshing work and prioritized useful mesh uploads.
- Added frame-time diagnostics and heap counters.
- Reduced rendering overhead and added compiler optimization profiles.
- Improved movement timing and multiplayer stability.
- Fixed saved server login persistence and audio resume handling.

## Initial native port

- Added Horizon-Switch integration, native ARM64 compilation and NRO packaging.
- Added native controller input, audio and platform shims.
- Adapted networking and dependencies for Horizon.
- Added thread cleanup workarounds and native graphics integration.

## Known limitations

The port remains experimental. Clean-machine build reproducibility, exact NVK provenance, broader hardware compatibility and long-duration stability still require verification. This history summarizes development patches; it is not a record of separately tagged public releases.
