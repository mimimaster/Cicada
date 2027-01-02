# Third-Party Notices

This repository vendors `crates/tm-core` from [`Javis603/token-monitor`](https://github.com/Javis603/token-monitor) (`engine/crates/tm-core`, v4.29.0, commit `b15c41cb3a5ca4fce5f3077d96b8bf57eef6ba6e`).

## Licenses

- **`Javis603/token-monitor` (`crates/tm-core`)**: MIT License. See [`crates/tm-core/LICENSE`](crates/tm-core/LICENSE). Copyright (c) 2026 Javis.
- **`tokscale` lineage inside `crates/tm-core`**: MIT License. Copyright (c) 2025 Junho Yeo. See [`crates/tm-core/licenses/tokscale-MIT.txt`](crates/tm-core/licenses/tokscale-MIT.txt).
- **Claude Desktop V8 reader (`crates/tm-core/src/claude_desktop/v8.rs`)**: Adapted from `blob-decoder 0.2.2`, Apache License 2.0. See [`crates/tm-core/licenses/blob-decoder-Apache-2.0.txt`](crates/tm-core/licenses/blob-decoder-Apache-2.0.txt).
- **Vendor & tool brand icons (`assets/vendors/*.png`)**: Rasterized at 36×36 transparent PNG from [`modelicons`](https://github.com/modelicons/modelicons) (v0.1.3, MIT License) alongside Antigravity / Kiro / Piwin marks reused from the local `piwin` workspace.

Rust dependency licenses are resolved via `Cargo.lock` and remain governed by their respective upstream terms.

## Local Patches Applied to `crates/tm-core`

To keep future upstream syncs minimal, only two files are modified:

1. `crates/tm-core/src/paths.rs`: Added `set_app_data_dir(PathBuf)` using `std::sync::OnceLock<PathBuf>` so Cicada can isolate cache/config paths without mutating process environment variables; `is_config_dir_overridden()` returns `true` when set.
2. `crates/tm-core/src/lib.rs`: Added `scan_local_unified_messages_sync(...)` to stream deduplicated `UnifiedMessage` values synchronously with `pricing = None` and `FactorySubscriptionScope::Verified(None)`.
