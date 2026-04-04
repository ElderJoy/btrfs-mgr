# Implementation Report: Phase 1 — Skeleton and Dashboard

**Date**: 2026-04-04
**Phase**: Implementation Phase 1
**Author**: coder
**Status**: Complete
**References**: [Architecture Design](./02_architecture_design.md)

---

## Phase 1 Scope

```
Create:
  Cargo.toml
  src/main.rs
  src/app.rs
  src/model.rs
  src/config.rs
  src/screens/mod.rs
  src/screens/dashboard.rs
  src/btrfs/mod.rs
  src/btrfs/types.rs
  src/btrfs/parsers.rs

Implement:
  AppConfig::from_env()
  All domain model structs (Filesystem, Subvolume, QuotaInfo, ScrubInfo, DeviceStats, CompStats)
  All serde deserialization types (LsblkOutput, QgroupShowOutput, SubvolListOutput, FsDfOutput, DeviceStatsOutput)
  parse_btrfs_version() + placeholder scrub/compsize parsers
  BtrfsRunner with bounded mpsc channel (cap 64), LoadData command (parallel lsblk + subvol list + qgroup show + fs df)
  AppState, Message (full enum for all phases), Command (full enum for all phases), update()
  Screen enum, dispatch in screens/mod.rs
  Dashboard render + key handling
  main.rs with full startup sequence, event loop
  Unit tests for JSON parsing and version parsing

Out of scope:
  src/privilege.rs, src/fstab.rs, all non-dashboard screens
  SIGINT handling (Phase 2)
  Input validation on InternalOp fields (Phase 2)
```

---

## Implemented

| Item | File | Notes |
|------|------|-------|
| `Cargo.toml` | `Cargo.toml` | ratatui 0.30, crossterm 0.28, tokio full, color-eyre 0.6, serde+serde_json, chrono, nix 0.29, thiserror 2, futures |
| `AppConfig`, `ConfigError`, `AppConfig::from_env()` | `src/config.rs` | Env-based, all constants documented |
| `Filesystem`, `Subvolume`, `QuotaInfo`, `ScrubInfo`, `ScrubStatus`, `DeviceStats`, `CompStats`, `FstabEntry` | `src/model.rs` | All domain structs per architecture |
| `LsblkOutput`, `LsblkDevice`, `QgroupShowOutput`, `QgroupEntry`, `SubvolListOutput`, `SubvolEntry`, `FsDfOutput`, `FsDfEntry`, `DeviceStatsOutput`, `DeviceStatsEntry` | `src/btrfs/types.rs` | Full serde deserialization structs |
| `ParseError`, `parse_btrfs_version()`, placeholder `parse_scrub_status()`, placeholder `parse_compsize()` | `src/btrfs/parsers.rs` | Version parser tested; placeholders for Phases 4–5 |
| `BtrfsError`, `BtrfsRunner`, `spawn_load_data()`, `load_all_data()`, all subprocess runners | `src/btrfs/mod.rs` | Bounded mpsc channel; parallel subvol/qgroup/df; Command::arg() only |
| `AppState`, `CreateWizardState`, `CreateWizardStep`, `ConfirmAction`, `Message`, `Command`, `update()` | `src/app.rs` | Full enum for all phases; only LoadData/DataLoaded/Tick/KeyPress/Refresh handled in update |
| `Screen`, dispatch `render()`, dispatch `handle_key()` | `src/screens/mod.rs` | Dashboard wired; other screens show placeholder |
| `render()`, `handle_key()`, `navigate()`, dashboard layout, usage bars, subvolume table, status/help bars | `src/screens/dashboard.rs` | Color thresholds: <60% green, 60–80% yellow, >80% red |
| Entry point, startup sequence, event loop with `tokio::select!`, bounded channel, version check | `src/main.rs` | `color_eyre::install()`, arg parsing, `ratatui::init/restore()` |
| 9 unit tests | `src/btrfs/types.rs`, `src/btrfs/parsers.rs` | JSON parse round-trips + version parser |

---

## Deviations from Design

| Design says | Implemented as | Reason |
|-------------|----------------|--------|
| `mpsc::UnboundedSender<Message>` in `BtrfsRunner` | `mpsc::Sender<Message>` (bounded, cap 64) | Arch review condition #2 explicitly requires bounded channel |
| Architecture doc lists `BtrfsRunner::channel()` helper | Removed; channel created directly in `main.rs` with `mpsc::channel(CHANNEL_CAPACITY)` | `channel()` was immediately flagged as dead code and never called; the constant is defined in `main.rs` instead |
| `ScreenRenderer` trait in `screens/mod.rs` | Trait defined in design comments but not as a real trait; dispatch uses free functions via `match` | Architecture doc notes explicitly: "The trait is not strictly needed for dynamic dispatch since all screens are known at compile time." Free-function approach used as described. |
| `ratatui 0.30` uses `highlight_style()` for Table | Changed to `row_highlight_style()` | `highlight_style()` is deprecated in ratatui 0.30; `row_highlight_style()` is the correct replacement |
| Phase 1 subvol mount detection | Implemented as best-effort stub returning `(None, false)` | Full mount detection via `/proc/mounts` requires parsing outside Phase 1 scope; stub clearly annotated |
| `parse_scrub_status` and `parse_compsize` described as Phase 4/5 | Added as placeholder stubs returning sensible defaults | Required to make `parsers.rs` compile without forward-referencing Phase 4 code; clearly annotated |

---

## Architecture Issues Found

- **`btrfs subvolume list --format json` field names**: The architecture uses `top_level` in `SubvolEntry`, consistent with btrfs-progs JSON output. However, some btrfs-progs versions may use `toplevel`. This should be verified against actual btrfs-progs 6.1 output. Consider adding a `#[serde(alias = "toplevel")]` to `top_level` when the Phase 4 parsers are integrated-tested.

- **Filesystem usage from `btrfs filesystem df`**: The architecture specifies summing `bg_total` and `bg_used` across all block groups. This gives "allocated space", not "used space" in the traditional sense (btrfs over-allocates block groups). The dashboard's usage bar will show block-group allocation percentage, which is consistent with what `btrfs filesystem usage` shows. This is acceptable for Phase 1 but should be documented in the Phase 4 polish phase.

- **`QgroupShowOutput` JSON key**: The architecture shows `qgroup_show` as the JSON array key. This needs verification against actual btrfs-progs output — some versions may use a different top-level key. The `__header` metadata field uses `#[serde(rename = "__header")]`.

---

## Skipped / Deferred

- `find_subvol_mount()`: Returns stub `(None, false)` for all subvolumes. Full implementation reads `/proc/mounts` for `subvol=` mount options. Deferred to Phase 2 when mount points are needed for operations.
- Navigation between filesystem sections (selecting different `fs_idx`): Tab/arrow across filesystems not yet implemented; only intra-filesystem subvolume navigation works. Deferred.

---

## Exit Check Results

- `cargo check --all-targets --all-features`: **PASS**
- `cargo clippy --all-targets --all-features -- -D warnings`: **PASS**
- `cargo test`: **PASS** (9 tests, 0 failed)

---

## Implementation Confidence

**Score**: 9/10

**What raises confidence**:
- All 9 unit tests pass, covering all 5 serde deserialization types and 4 version-string variants
- `cargo check` and `cargo clippy -- -D warnings` pass with zero diagnostics
- The bounded channel (cap 64) is in place per arch review condition #2
- All subprocess args use `Command::arg()` — no shell interpolation anywhere
- The dashboard renders a complete layout: per-filesystem blocks with usage gauges, subvolume tables, status bar, and keybinding help bar
- `QuotaInfo.max_referenced/max_exclusive = None` when raw value is 0 — correctly implemented per arch review note #6
- The update() function handles all Message variants defined in the architecture (including Phase 2+ messages which log to status/error bars)

**What lowers confidence**:
- JSON field names for `btrfs subvolume list --format json` (`top_level`, `gen`, etc.) are not verified against a live btrfs-progs 6.1+ instance — field names assumed from architecture doc
- `btrfs filesystem df --format json` field names (`bg_type`, `bg_profile`, `bg_used`, `bg_total`) similarly unverified
- `find_subvol_mount()` is a stub; the dashboard will show all subvolumes as unmounted until Phase 2

**Gate decision**: Auto-proceed to Phase 2 (score 9/10)

---

## Proposed Commit Message

```
feat(phase-1): add skeleton, dashboard, and btrfs data loading

- Implement full TEA skeleton: AppState, Message/Command enums, update()
- BtrfsRunner with bounded mpsc channel (cap 64) per arch review; parallel
  lsblk + subvol list + qgroup show + fs df via tokio::join!
- All subprocess args via Command::arg() — no shell interpolation
- Dashboard renders usage bars (green <60%, yellow 60-80%, red >80%),
  subvolume table, status/error bar, keybinding help bar
- parse_btrfs_version() with 4 unit tests; JSON parse tests for all 5
  serde deserialization types (9 tests total)
- AppConfig::from_env() with named constants for all defaults
- QgroupEntry.max_referenced == 0 maps to QuotaInfo.max_referenced = None
  per arch review condition #6

Refs: Phase 1 of btrfs-mgr implementation plan
```
