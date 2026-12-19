#!/bin/sh
# HyperDrive X developer build helper (Unix-like hosts).
#
# This project targets a Windows host (HyperDrive Desktop + Windows service +
# optional Storport virtual disk driver) and an Android phone (HyperDrive
# Mobile). This script performs only local Cargo checks and builds; it does
# not download anything and does not modify the system.
#
# For the Windows installation use the elevated PowerShell installer:
#     .\install.ps1
set -eu

cd "$(dirname "$0")"

if ! command -v cargo >/dev/null 2>&1; then
    echo "error: cargo was not found. Install the Rust toolchain first (https://rustup.rs)." >&2
    exit 1
fi

echo "==> cargo fmt --all -- --check"
cargo fmt --all -- --check

echo "==> cargo clippy --workspace --all-targets -- -D warnings"
cargo clippy --workspace --all-targets -- -D warnings

echo "==> cargo test --workspace"
cargo test --workspace

echo "==> cargo build --release -p hyperdrive-service"
cargo build --release -p hyperdrive-service

cat <<'EOF'

Rust workspace checks/builds completed.

Windows installation (elevated PowerShell at the repository root):
    cargo build --release -p hyperdrive-service -p hyperdrive-desktop
    .\install.ps1                      # service + desktop
    .\install.ps1 -WithDriver          # also install HyperDriveVmd (WDK build required)

The Storport driver is built and tested only on a WDK-equipped, disposable
Windows 11 VM; see driver\vm-test-plan.md. HyperDriveXService and HyperDrive
Desktop can be used without the kernel driver for pairing, remote disk I/O,
and the encrypted vault.
EOF
