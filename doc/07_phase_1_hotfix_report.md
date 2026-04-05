# Implementation Report: Phase 1 Hotfix — Replace JSON btrfs commands with mountinfo + text parsing

**Date**: 2026-04-04
**Phase**: Phase 1 Hotfix
**Author**: coder
**Status**: Complete
**References**: [Architecture Design](./02_architecture_design.md)

---

## Implemented

| Item | File | Notes |
|------|------|-------|
| `MountInfo` struct | `src/btrfs/types.rs` | New; replaces `SubvolEntry`+`QgroupEntry` for mount data |
| `FsDfEntry` (plain struct) | `src/btrfs/types.rs` | Removed `Deserialize` derive; now populated by text parser |
| `FsDfOutput` (plain struct) | `src/btrfs/types.rs` | Removed `Deserialize` derive; wrapper for text-parsed entries |
| `parse_mountinfo()` | `src/btrfs/parsers.rs` | Parses `/proc/self/mountinfo`, filters btrfs, extracts subvol_id/subvol_path/compress |
| `parse_mountinfo_line()` (private) | `src/btrfs/parsers.rs` | Per-line parser for mountinfo format |
| `extract_option_value()` (private) | `src/btrfs/parsers.rs` | Extracts `key=value` from comma-separated options string |
| `parse_fs_df_raw()` | `src/btrfs/parsers.rs` | Parses `btrfs filesystem df --raw` text output |
| `parse_fs_df_line()` (private) | `src/btrfs/parsers.rs` | Per-line parser for `btrfs filesystem df --raw` format |
| `extract_kv_u64()` (private) | `src/btrfs/parsers.rs` | Extracts `key=<integer>` from comma-separated string |
| `load_all_data()` rewrite | `src/btrfs/mod.rs` | Reads `/proc/self/mountinfo` instead of running root-only subvol list/qgroup show |
| `merge_subvolumes()` rewrite | `src/btrfs/mod.rs` | Now takes `&[&MountInfo]` instead of `SubvolListOutput`+`QgroupEntry` |
| `run_fs_df()` rewrite | `src/btrfs/mod.rs` | Uses `--raw` flag and `parse_fs_df_raw()` instead of `--format json` |
| Removed `run_subvol_list()` | `src/btrfs/mod.rs` | Deleted; `btrfs subvolume list --format json` does not exist |
| Removed `run_qgroup_show()` | `src/btrfs/mod.rs` | Deleted; `btrfs qgroup show --format json` does not exist; requires root |
| Updated tests in parsers.rs | `src/btrfs/parsers.rs` | 15 new tests for `parse_mountinfo` and `parse_fs_df_raw` |
| Updated tests in mod.rs | `src/btrfs/mod.rs` | Replaced old `SubvolEntry`/`QgroupEntry`-based merge tests with `MountInfo`-based tests |
| Removed stale types from types.rs | `src/btrfs/types.rs` | Removed `QgroupShowOutput`, `QgroupEntry`, `SubvolListOutput`, `SubvolEntry`; removed their JSON tests |

---

## Deviations from Design

| Design says | Implemented as | Reason |
|-------------|----------------|--------|
| "Keep types but mark `#[allow(dead_code)]` OR remove them" | Removed `QgroupShowOutput`, `QgroupEntry`, `SubvolListOutput`, `SubvolEntry` entirely | The hotfix brief explicitly recommended removal over dead-code accumulation; these types were JSON-only and the JSON format does not exist in btrfs-progs |
| Device matching via `first_mount_point` from lsblk | Matching `MountInfo.device` against `/dev/<lsblk_name>` | lsblk still provides UUID/label/model metadata; device path is used to correlate with mountinfo entries |
| `merge_subvolumes` takes `fs_mount: &Path` | `merge_subvolumes` takes `device_mounts: &[&MountInfo]` | Mountinfo already contains all mount data; no separate mount-point parameter needed |

---

## Architecture Issues Found

- **Snapshot and readonly detection is now unavailable without root.** The original design planned to detect snapshots via `btrfs subvolume list` (which requires root). With mountinfo-only data, `is_snapshot`, `is_readonly`, `parent_uuid`, `uuid`, and `generation` are all defaulted to zero/false/None. These will be populated in a future phase that handles optional root escalation. The dashboard already handles these absent values gracefully.

- **Generation field is 0 (sentinel).** `Subvolume.generation` is set to `0` as a sentinel value indicating "not yet known". This is technically valid in the model (`u64`) but could be confused with an actual generation-0 subvolume. A future phase should introduce `Option<u64>` for generation, or document the sentinel in the model. For now a comment is in place.

- **Pre-existing test isolation bug in `config.rs`.** The test `config_min_btrfs_version_is_always_6_1` intermittently fails when the full suite runs due to `config_invalid_tick_ms_returns_error` leaking `BTRFS_MGR_TICK_MS=not-a-number` into the process environment. This test passes in isolation and is unrelated to this hotfix. The bug exists on the `main` branch before these changes.

---

## Skipped / Deferred

- **Quota information (qgroup)**: Requires root via `btrfs qgroup show`. Deferred; all subvolumes get `QuotaInfo::default()`. Dashboard shows "—" for quota limits, which is correct per NFR-2.
- **Snapshot detection**: Requires `btrfs subvolume list` (root-only). Deferred; all `is_snapshot` values are `false`.
- **Readonly state per subvolume**: Requires root. Deferred.
- **Subvolume UUID and parent UUID**: Not available from mountinfo. Deferred.

---

## Exit Check Results

- `cargo check --package btrfs-mgr --all-targets --all-features`: **PASS**
- `cargo clippy --package btrfs-mgr --all-targets --all-features -- -D warnings`: **PASS**
- `cargo test --package btrfs-mgr`: **120 passed, 0 failed** (1 pre-existing flaky test in config.rs unrelated to this hotfix — confirmed present on main branch before changes)

---

## Test Summary

**New tests added: 22**

In `src/btrfs/parsers.rs`:
- `parse_mountinfo_returns_only_btrfs_entries`
- `parse_mountinfo_empty_input_returns_empty`
- `parse_mountinfo_extracts_mount_points`
- `parse_mountinfo_extracts_devices`
- `parse_mountinfo_extracts_subvol_path`
- `parse_mountinfo_extracts_subvol_id`
- `parse_mountinfo_extracts_compress_option`
- `parse_mountinfo_no_compress_returns_none`
- `parse_mountinfo_skips_malformed_lines`
- `parse_fs_df_raw_parses_all_lines`
- `parse_fs_df_raw_data_single_entry`
- `parse_fs_df_raw_dup_profile`
- `parse_fs_df_raw_global_reserve_used_zero`
- `parse_fs_df_raw_empty_input_returns_empty`
- `parse_fs_df_raw_skips_malformed_lines`

In `src/btrfs/mod.rs` (replacing old merge_subvolumes tests):
- `test_merge_subvolumes_empty_list_returns_empty`
- `test_merge_subvolumes_skips_entry_without_subvol_id`
- `test_merge_subvolumes_populates_id_and_mount_point`
- `test_merge_subvolumes_name_extracted_from_subvol_path`
- `test_merge_subvolumes_fs_uuid_propagated`
- `test_merge_subvolumes_default_quota_info`
- `test_merge_subvolumes_all_non_snapshot_and_writable`
- `test_merge_subvolumes_uuid_empty_string`
- `test_merge_subvolumes_generation_zero_sentinel`
- `test_merge_subvolumes_fallback_name_from_mount_point`

**Tests removed: 12** (stale JSON deserialization tests for removed types in types.rs: qgroup, subvol list, fs df JSON; stale merge_subvolumes tests that used SubvolEntry/QgroupEntry)

---

## Implementation Confidence

**Score**: 9/10

**What raises confidence**:
- All 120 tests pass
- `cargo check` and `cargo clippy -- -D warnings` both clean
- Parsers are tested against real sample data from the actual system
- The `parse_mountinfo` format is well-specified by the Linux kernel (`/proc/self/mountinfo` format is stable)
- `btrfs filesystem df --raw` text format is stable across btrfs-progs versions (it predates JSON support)

**What lowers confidence**:
- Snapshot/readonly/UUID fields are all defaulted — the dashboard will show incomplete information until a root-mode phase is implemented
- The generation=0 sentinel is a semantic hack; `Option<u64>` would be cleaner but requires a model change
- Device path matching uses `/dev/<lsblk_name>` string construction — could fail for unusual device paths (e.g., device mapper paths like `/dev/mapper/...`), but this matches what lsblk reports

**Gate decision**: Auto-proceed to next phase

---

## Proposed Commit Message

```
fix(btrfs): replace non-existent JSON btrfs commands with mountinfo + text parsing

- btrfs-progs v6.6.3 does not have --format json for subvolume list,
  qgroup show, or filesystem df; remove all JSON-based runners for those
- Add parse_mountinfo() to read /proc/self/mountinfo for btrfs mounts
  (no root required); extracts subvol_id, subvol_path, compress options
- Add parse_fs_df_raw() to parse `btrfs filesystem df --raw` text output
- Rewrite load_all_data() to use mountinfo + fs df text instead of
  root-only subvol list / qgroup show commands
- Remove SubvolEntry, SubvolListOutput, QgroupEntry, QgroupShowOutput
  types that were JSON-only and have no real data source
- Quota info (QuotaInfo::default()) and snapshot detection deferred to
  a future root-escalation phase; dashboard already handles absent data

Refs: hotfix/btrfs-json-format-does-not-exist
```
