# AGENTS.md

Notes for coding agents and fresh sessions working on Glasspane.

## What this is

An Overwolf-style in-game overlay for Linux. Rust. First target: KDE Plasma 6, Wayland.

## Design rules

- **No injection into games.** No Vulkan/OpenGL layers, no LD_PRELOAD, no reading game memory. The overlay is its own Wayland layer-shell surface on the `overlay` layer. This keeps anti-cheat games (EAC, BattlEye) safe.
- Click-through by default (empty input region). A global hotkey (XDG GlobalShortcuts portal) toggles interactive mode.
- Panels are HTML/JS pages rendered in a webview.
- Game detection: read `/proc`. For Proton/Wine games the real `.exe` is in the command line, and Wine rewrites argv after start, so re-read it on every poll.
- No Python. Podman, never Docker.

## Branches

`dev` is the default branch and every PR goes into it. `main` is prod; a release is a PR from `dev` into `main`. Squash or merge commits are both fine.

## Status

- 2026-12-02: repo created. Milestone 1 (proof of concept) not started.
