# Contributing to Glasspane

Glasspane is an in-game overlay for Linux: press a hotkey and see-through panels (stats, notes, timers, guides) show up on top of your game, without injecting anything into the game itself.

## Build and test

On Arch, install the system dependencies first:

```sh
sudo pacman -S --needed rust pkgconf gtk4 gtk4-layer-shell webkitgtk-6.0
```

Then build the project and run the same checks CI runs:

```sh
cargo build --release
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

CI (`.github/workflows/ci.yml`) runs `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` in an Arch Linux container on every pull request and every push to `dev` or `main`. The `ci-ok` check must pass before a PR can merge.

## Branches

`dev` is the default branch. Branch from `dev` and open your PRs into `dev`. `main` is prod: releases are a PR from `dev` into `main`. Please don't open other PRs into `main`.

## Commits

Keep commits and PRs small and focused. Say what changed and why in the commit message and the PR description.

AI-assisted PRs are welcome. Just say so in the PR description, and which tool or model you used.

## Reporting bugs

Open an issue at https://github.com/SusieeTheLinuxUser/glasspane/issues with:

- steps to reproduce,
- what you expected,
- what happened instead,
- your distro and version.

Security problems: open an issue without exploit details, or say in the issue that it is security-related and wait to be contacted.

## License

Contributions are under the repo's license, MIT. See [LICENSE](LICENSE).
