# Testing Report: Phase 1 — Skeleton and Dashboard

**Date**: 2026-04-04
**Phase**: 1
**Author**: tester
**Status**: Complete — all tests pass
**References**:
- [Architecture Design](./02_architecture_design.md)
- [Phase 1 Implementation Report](./04_phase_1_implementation_report.md)

---

## Pre-Test Reading Summary

Files read before writing any tests:
- `src/btrfs/types.rs` — 9 existing tests covering the happy-path parse of each JSON type
- `src/btrfs/parsers.rs` — 4 existing tests covering `parse_btrfs_version` (simple, patch, spaces, error)
- `src/config.rs` — no existing tests
- `src/btrfs/mod.rs` — no existing tests; private helper functions `collect_btrfs_devices`, `first_mount_point`, `compute_usage`, `merge_subvolumes` contain the data-merge logic
- `src/app.rs` — no existing tests; `update()` is the TEA state machine
- `src/screens/dashboard.rs` — no existing tests; `handle_key`, `navigate`, `format_bytes`, `usage_color` all have testable logic

Key findings:
- The crate is binary-only (`[[bin]]`), so integration tests cannot access `pub` items directly. All tests must be `#[cfg(test)]` modules in-source.
- `collect_btrfs_devices`, `first_mount_point`, `compute_usage`, `merge_subvolumes` are private — private module tests are the only way to reach them.
- The `with_env` helper in `config.rs` uses a process-local save/restore pattern; this is safe under nextest which runs each test in a separate process.

---

## Coverage Plan (produced before writing tests)

```
btrfs/types.rs — JSON deserialization:
  ✓ LsblkOutput: happy path (existing), empty blockdevices array, no children field,
      unicode label, multiple null mountpoints, missing required field (error)
  ✓ QgroupShowOutput: happy path (existing), empty array, with __header field,
      nonzero max_exclusive
  ✓ SubvolListOutput: happy path (existing), empty array, readonly defaults false
      when field absent, unicode path
  ✓ FsDfOutput: happy path (existing), empty array, all-zero entry
  ✓ DeviceStatsOutput: happy path (existing), empty array, nonzero error counters

btrfs/parsers.rs:
  ✓ parse_btrfs_version: simple (existing), patch (existing), spaces (existing),
      no token (existing), empty string, newline-only, v-prefix-without-dot,
      version token mid-line, patch level ignored, error variant is UnexpectedFormat
  ✓ parse_scrub_status: placeholder returns Ok for any input
  ✓ parse_compsize: placeholder returns Err (Phase 5 unimplemented)

config.rs — AppConfig::from_env():
  ✓ defaults when no env overrides (tick=250, cmd=30, compsize=120, scrub=2, fstab=/etc/fstab)
  ✓ BTRFS_MGR_TICK_MS override
  ✓ BTRFS_MGR_FSTAB_PATH override
  ✓ invalid tick_ms → ConfigError::InvalidInt
  ✓ missing USER and BTRFS_MGR_USER → ConfigError::Missing("USER")
  ✓ BTRFS_MGR_USER takes precedence over USER
  ✓ min_btrfs_version is always (6, 1) compile-time constant

btrfs/mod.rs — private merge helpers:
  ✓ collect_btrfs_devices: empty, no btrfs devices, flat btrfs device,
      nested partition, multiple btrfs partitions
  ✓ first_mount_point: no mountpoints field, all null, first non-null
  ✓ compute_usage: empty returns zero, single entry, sums all entries
  ✓ merge_subvolumes: empty list, quota zero→None, quota nonzero→Some,
      no qgroup match→default, snapshot detection (4 cases), name extraction,
      uuid defaults to empty string, fs_uuid propagated to all subvolumes

app.rs — AppState and update():
  ✓ AppState::new: initial state (empty fs, Dashboard screen, loading=false)
  ✓ AppState::selected_fs: empty→None, returns correct filesystem
  ✓ AppState::current_fs_subvol_count: empty→0, reflects selected filesystem
  ✓ update(Refresh): loading=true, status_message set, returns LoadData
  ✓ update(DataLoaded(Ok)): clears loading, populates fs, clears messages, resets sv_idx
  ✓ update(DataLoaded(Ok([]))): resets sv_idx to 0
  ✓ update(DataLoaded(Ok)) with shrinking list: clamps selected_fs_idx
  ✓ update(DataLoaded(Err)): loading=false, sets error_message, returns None
  ✓ update(Tick): returns None, no state change
  ✓ update(ChangeScreen): sets active/previous screen
  ✓ update(GoBack) with previous: restores, clears previous_screen
  ✓ update(GoBack) without previous: goes to Dashboard
  ✓ update(ClearError): clears error_message
  ✓ update(ClearStatus): clears status_message
  ✓ update(KeyPress Ctrl+C): returns Command::Quit
  ✓ update(QuotaChanged(Ok)): status set, returns LoadData
  ✓ update(QuotaChanged(Err)): error set, returns LoadData
  ✓ update(SubvolCreated(Ok)): returns LoadData
  ✓ update(SubvolRemoved(Ok)): returns LoadData
  ✓ update(SnapshotCreated(Ok)): snapshot name in status message, returns LoadData
  ✓ update(ScrubStarted(Ok)): returns None (not LoadData)

screens/dashboard.rs:
  ✓ format_bytes: 0 B, below KiB, exactly KiB, MiB, GiB, fractional GiB, just-below-MiB
  ✓ usage_color: below 0.60→Green, exactly 0.60→Yellow, 0.70→Yellow, 0.79→Yellow,
      exactly 0.80→Red, 0.95→Red, 1.0→Red
  ✓ handle_key 'q' / 'Q': returns ChangeScreen
  ✓ handle_key 'j' / Down: returns KeyPress
  ✓ handle_key 'k' / Up: returns KeyPress
  ✓ handle_key 'r' / 'R': returns Refresh
  ✓ handle_key unknown char: returns None
  ✓ handle_key with Ctrl modifier: returns None
  ✓ navigate j: increments, clamps at last
  ✓ navigate k: decrements, clamps at 0
  ✓ navigate Down / Up arrows
  ✓ navigate with empty subvolumes: noop
  ✓ navigate with no filesystems: noop
  ✓ navigate with single subvolume j: stays at 0

Explicitly NOT tested:
  ✗ dashboard::render: requires a real ratatui terminal backend — not testable without
      a headless backend (not a dependency in Phase 1). The function is exercised
      on a live btrfs system per the architecture exit criteria.
  ✗ BtrfsRunner::execute / spawn_load_data: spawns real subprocess tasks; requires
      a mock btrfs binary. Integration-tested manually on target system.
  ✗ AppConfig::home_dir default (/root fallback): env mutation would interfere with
      $HOME needed by the test runner itself. Tested indirectly via config_defaults.
  ✗ Default / Clone / Debug derives: no custom logic.
  ✗ CreateWizardState / ConfirmAction variants: no update() handling in Phase 1.
  ✗ parse_scrub_status / parse_compsize full parsing: deferred to Phase 4/5.
```

---

## Test Coverage Table

| Module / Function | Test Name | Scenario | Type |
|---|---|---|---|
| `btrfs/types.rs` | `parse_lsblk_output` (existing) | Happy path, child partition | unit |
| `btrfs/types.rs` | `parse_lsblk_output_empty_blockdevices` | Empty array | unit |
| `btrfs/types.rs` | `parse_lsblk_output_no_children_field` | Omitted optional field | unit |
| `btrfs/types.rs` | `parse_lsblk_output_unicode_label` | Unicode label and mount point | unit |
| `btrfs/types.rs` | `parse_lsblk_output_multiple_null_mountpoints` | Multiple null mountpoints | unit |
| `btrfs/types.rs` | `parse_lsblk_output_rejects_missing_required_field` | Missing required `name` | unit |
| `btrfs/types.rs` | `parse_qgroup_show_output` (existing) | Happy path, two entries | unit |
| `btrfs/types.rs` | `parse_qgroup_show_output_empty_array` | Empty qgroup array | unit |
| `btrfs/types.rs` | `parse_qgroup_show_output_with_header_field` | Optional `__header` present | unit |
| `btrfs/types.rs` | `parse_qgroup_entry_with_nonzero_max_exclusive` | max_exclusive nonzero | unit |
| `btrfs/types.rs` | `parse_subvol_list_output` (existing) | Happy path | unit |
| `btrfs/types.rs` | `parse_subvol_list_output_empty_array` | Empty list | unit |
| `btrfs/types.rs` | `parse_subvol_entry_readonly_defaults_to_false_when_absent` | `#[serde(default)]` | unit |
| `btrfs/types.rs` | `parse_subvol_entry_unicode_path` | Unicode path | unit |
| `btrfs/types.rs` | `parse_fs_df_output` (existing) | Happy path | unit |
| `btrfs/types.rs` | `parse_fs_df_output_empty_array` | Empty array | unit |
| `btrfs/types.rs` | `parse_fs_df_entry_all_zeros` | All-zero values | unit |
| `btrfs/types.rs` | `parse_device_stats_output` (existing) | Happy path | unit |
| `btrfs/types.rs` | `parse_device_stats_output_empty_array` | Empty array | unit |
| `btrfs/types.rs` | `parse_device_stats_entry_nonzero_errors` | Nonzero error counters | unit |
| `btrfs/parsers.rs` | `version_simple` (existing) | `v6.6` | unit |
| `btrfs/parsers.rs` | `version_with_patch` (existing) | `v6.1.3` | unit |
| `btrfs/parsers.rs` | `version_extra_spaces` (existing) | Extra whitespace | unit |
| `btrfs/parsers.rs` | `version_no_token_returns_error` (existing) | No version token | unit |
| `btrfs/parsers.rs` | `version_empty_string_returns_error` | Empty input | unit |
| `btrfs/parsers.rs` | `version_newline_only_returns_error` | Newline-only input | unit |
| `btrfs/parsers.rs` | `version_v_prefix_without_dot_returns_error` | `v66` (no dot) | unit |
| `btrfs/parsers.rs` | `version_token_mid_line_is_parsed` | Token preceded by extra text | unit |
| `btrfs/parsers.rs` | `version_patch_level_is_ignored` | `v5.15.2` → `(5, 15)` | unit |
| `btrfs/parsers.rs` | `version_error_variant_is_unexpected_format` | Error variant identity | unit |
| `btrfs/parsers.rs` | `parse_scrub_status_placeholder_returns_ok` | Phase 4 placeholder safe | unit |
| `btrfs/parsers.rs` | `parse_compsize_placeholder_returns_error` | Phase 5 placeholder returns Err | unit |
| `config.rs` | `config_defaults_when_no_env_overrides` | All defaults | unit |
| `config.rs` | `config_tick_ms_overridden_via_env` | BTRFS_MGR_TICK_MS override | unit |
| `config.rs` | `config_fstab_path_overridden_via_env` | BTRFS_MGR_FSTAB_PATH override | unit |
| `config.rs` | `config_invalid_tick_ms_returns_error` | ConfigError::InvalidInt | unit |
| `config.rs` | `config_missing_user_returns_error` | ConfigError::Missing | unit |
| `config.rs` | `config_btrfs_mgr_user_takes_precedence_over_user` | BTRFS_MGR_USER > USER | unit |
| `config.rs` | `config_min_btrfs_version_is_always_6_1` | Compile-time constant | unit |
| `btrfs/mod.rs` | `test_collect_btrfs_devices_empty_list_returns_empty` | Empty input | unit |
| `btrfs/mod.rs` | `test_collect_btrfs_devices_no_btrfs_returns_empty` | Only non-btrfs | unit |
| `btrfs/mod.rs` | `test_collect_btrfs_devices_flat_btrfs_device` | Flat btrfs device | unit |
| `btrfs/mod.rs` | `test_collect_btrfs_devices_nested_partition_is_found` | Child partition | unit |
| `btrfs/mod.rs` | `test_collect_btrfs_devices_multiple_btrfs_partitions` | Multiple children | unit |
| `btrfs/mod.rs` | `test_first_mount_point_none_when_mountpoints_absent` | No mountpoints field | unit |
| `btrfs/mod.rs` | `test_first_mount_point_none_when_all_null` | All null slots | unit |
| `btrfs/mod.rs` | `test_first_mount_point_returns_first_non_null` | Skips nulls | unit |
| `btrfs/mod.rs` | `test_compute_usage_empty_returns_zero` | Empty df | unit |
| `btrfs/mod.rs` | `test_compute_usage_single_entry` | Single block group | unit |
| `btrfs/mod.rs` | `test_compute_usage_sums_all_entries` | Multiple block groups | unit |
| `btrfs/mod.rs` | `test_merge_subvolumes_empty_list_returns_empty` | Empty subvol list | unit |
| `btrfs/mod.rs` | `test_merge_subvolumes_quota_zero_max_maps_to_none` | max=0 → None | unit |
| `btrfs/mod.rs` | `test_merge_subvolumes_quota_nonzero_max_maps_to_some` | max>0 → Some | unit |
| `btrfs/mod.rs` | `test_merge_subvolumes_no_matching_qgroup_uses_default_quota` | No qgroup → Default | unit |
| `btrfs/mod.rs` | `test_merge_subvolumes_snapshot_detection_requires_parent_uuid_and_readonly` | 4 cases of is_snapshot | unit |
| `btrfs/mod.rs` | `test_merge_subvolumes_name_extracted_from_last_path_component` | Path last component | unit |
| `btrfs/mod.rs` | `test_merge_subvolumes_uuid_defaults_to_empty_string_when_absent` | uuid=None → "" | unit |
| `btrfs/mod.rs` | `test_merge_subvolumes_fs_uuid_propagated_to_each_subvolume` | fs_uuid on all | unit |
| `app.rs` | `test_appstate_new_starts_with_empty_filesystems` | Initial state | unit |
| `app.rs` | `test_appstate_new_starts_on_dashboard_screen` | Initial screen | unit |
| `app.rs` | `test_appstate_new_loading_is_false` | Initial loading | unit |
| `app.rs` | `test_appstate_selected_fs_empty_returns_none` | No fs → None | unit |
| `app.rs` | `test_appstate_selected_fs_returns_correct_filesystem` | Returns by idx | unit |
| `app.rs` | `test_appstate_subvol_count_empty_filesystems_returns_zero` | 0 count | unit |
| `app.rs` | `test_appstate_subvol_count_reflects_selected_filesystem` | Count by selected fs | unit |
| `app.rs` | `test_update_refresh_sets_loading_true_and_returns_load_data` | Refresh → LoadData | unit |
| `app.rs` | `test_update_data_loaded_ok_populates_filesystems_and_clears_loading` | DataLoaded OK | unit |
| `app.rs` | `test_update_data_loaded_ok_resets_sv_idx_to_zero` | sv_idx reset | unit |
| `app.rs` | `test_update_data_loaded_ok_clamps_fs_idx_when_list_shrinks` | Boundary clamp | unit |
| `app.rs` | `test_update_data_loaded_err_sets_error_message` | DataLoaded Err | unit |
| `app.rs` | `test_update_tick_returns_none_and_changes_no_state` | Tick is no-op | unit |
| `app.rs` | `test_update_change_screen_updates_active_and_records_previous` | ChangeScreen | unit |
| `app.rs` | `test_update_go_back_with_previous_screen_restores_it` | GoBack with history | unit |
| `app.rs` | `test_update_go_back_without_previous_goes_to_dashboard` | GoBack, no history | unit |
| `app.rs` | `test_update_clear_error_removes_error_message` | ClearError | unit |
| `app.rs` | `test_update_clear_status_removes_status_message` | ClearStatus | unit |
| `app.rs` | `test_update_key_press_ctrl_c_returns_quit` | Ctrl+C → Quit | unit |
| `app.rs` | `test_update_quota_changed_ok_sets_status_and_returns_load_data` | QuotaChanged OK | unit |
| `app.rs` | `test_update_quota_changed_err_sets_error_and_returns_load_data` | QuotaChanged Err | unit |
| `app.rs` | `test_update_subvol_created_ok_triggers_reload` | SubvolCreated OK | unit |
| `app.rs` | `test_update_subvol_removed_ok_triggers_reload` | SubvolRemoved OK | unit |
| `app.rs` | `test_update_snapshot_created_ok_includes_name_in_status` | SnapshotCreated name | unit |
| `app.rs` | `test_update_scrub_started_ok_does_not_trigger_reload` | ScrubStarted→None | unit |
| `screens/dashboard.rs` | `test_format_bytes_zero` | 0 bytes | unit |
| `screens/dashboard.rs` | `test_format_bytes_below_kib` | 999 B | unit |
| `screens/dashboard.rs` | `test_format_bytes_exactly_kib` | 1024 = 1.0 KiB | unit |
| `screens/dashboard.rs` | `test_format_bytes_exactly_mib` | 1 MiB boundary | unit |
| `screens/dashboard.rs` | `test_format_bytes_exactly_gib` | 1 GiB boundary | unit |
| `screens/dashboard.rs` | `test_format_bytes_fractional_gib` | 1.5 GiB | unit |
| `screens/dashboard.rs` | `test_format_bytes_just_below_mib_uses_kib` | 1 MiB - 1 B | unit |
| `screens/dashboard.rs` | `test_usage_color_below_sixty_percent_is_green` | 0.0, 0.59 → Green | unit |
| `screens/dashboard.rs` | `test_usage_color_exactly_sixty_percent_is_yellow` | 0.60 → Yellow (boundary) | unit |
| `screens/dashboard.rs` | `test_usage_color_between_sixty_and_eighty_is_yellow` | 0.70, 0.79 → Yellow | unit |
| `screens/dashboard.rs` | `test_usage_color_exactly_eighty_percent_is_red` | 0.80 → Red (boundary) | unit |
| `screens/dashboard.rs` | `test_usage_color_above_eighty_percent_is_red` | 0.95, 1.0 → Red | unit |
| `screens/dashboard.rs` | `test_handle_key_q_lowercase_returns_change_screen` | 'q' | unit |
| `screens/dashboard.rs` | `test_handle_key_q_uppercase_returns_change_screen` | 'Q' + SHIFT | unit |
| `screens/dashboard.rs` | `test_handle_key_j_returns_key_press` | 'j' | unit |
| `screens/dashboard.rs` | `test_handle_key_down_arrow_returns_key_press` | Down arrow | unit |
| `screens/dashboard.rs` | `test_handle_key_k_returns_key_press` | 'k' | unit |
| `screens/dashboard.rs` | `test_handle_key_up_arrow_returns_key_press` | Up arrow | unit |
| `screens/dashboard.rs` | `test_handle_key_r_lowercase_returns_refresh` | 'r' | unit |
| `screens/dashboard.rs` | `test_handle_key_r_uppercase_returns_refresh` | 'R' + SHIFT | unit |
| `screens/dashboard.rs` | `test_handle_key_unrecognized_returns_none` | 'x' | unit |
| `screens/dashboard.rs` | `test_handle_key_ctrl_modifier_returns_none` | Ctrl+j (non-SHIFT modifier) | unit |
| `screens/dashboard.rs` | `test_navigate_j_increments_selection` | j increments | unit |
| `screens/dashboard.rs` | `test_navigate_j_clamps_at_last_subvolume` | j at max | unit |
| `screens/dashboard.rs` | `test_navigate_k_decrements_selection` | k decrements | unit |
| `screens/dashboard.rs` | `test_navigate_k_clamps_at_zero` | k at 0 | unit |
| `screens/dashboard.rs` | `test_navigate_down_arrow_increments_selection` | Down arrow | unit |
| `screens/dashboard.rs` | `test_navigate_up_arrow_decrements_selection` | Up arrow | unit |
| `screens/dashboard.rs` | `test_navigate_empty_subvolumes_is_noop` | 0 subvols | unit |
| `screens/dashboard.rs` | `test_navigate_no_filesystems_is_noop` | No fs | unit |
| `screens/dashboard.rs` | `test_navigate_single_subvolume_j_stays_at_zero` | Single subvol | unit |

---

## Mocks Implemented

None. The entire Phase 1 test suite operates on pure functions and value types. No external I/O occurs during tests:
- `btrfs/mod.rs` subprocess runners (`run_lsblk`, `run_subvol_list`, etc.) are not called — only the private helper functions they delegate to are tested.
- `BtrfsRunner::spawn_load_data` is not tested (documented in Known Gaps).

---

## Property Tests

None added. The parsing functions are straightforward format-decoders; the existing literal test cases cover the realistic input space adequately. Property tests would add value in Phase 4 when the text-output parsers for `btrfs scrub status` and `compsize` are implemented — those are natural targets for `proptest` (arbitrary input must not panic).

---

## Benchmarks

None. No hot-path latency targets are defined for Phase 1 code. The `merge_subvolumes` function runs at most once per interactive data load (triggered by user pressing 'r'), not on a tight loop.

---

## Failing Tests

None — all 114 tests pass.

---

## Known Gaps

| Item | Reason Not Tested |
|---|---|
| `dashboard::render()` | Requires a headless ratatui `TestBackend`. The backend is not added as a dev-dependency in Phase 1. Rendering is verified manually on a live btrfs system per the architecture exit criteria. |
| `BtrfsRunner::spawn_load_data` / subprocess runners | These call real `lsblk`/`btrfs` binaries; testing them requires either a mock binary on `$PATH` or a live btrfs system. Adding a mock binary layer is Phase 4+ scope. |
| `find_subvol_mount` | This is a known stub returning `(None, false)` for all inputs in Phase 1. The stub is tested indirectly — `merge_subvolumes` tests confirm `is_mounted=false` and `mount_point=None` are produced, which is the entire observable contract of the stub. |
| `AppConfig::home_dir` fallback to `/root` | Clearing `$HOME` in tests would affect the test runner itself. Covered by the defaults test which confirms `home_dir` is set. |
| `update(KeyPress)` routing for 'j' and 'k' navigation | `handle_key` returns `Message::KeyPress(key)` which is re-dispatched through `update`. The full chain was not tested because it requires the `screens::handle_key` → `dashboard::navigate` call path. The individual components (`handle_key` returning KeyPress, `navigate` mutating state) are both tested in isolation. The integration of the chain is exercised manually. |
| `screens/mod.rs` placeholder render | Trivial: renders a static string. No logic to test. |

---

## Exit Check Results

```
cargo nextest run --all-features

Nextest run ID 5e81aba3-... with nextest profile: default
    Starting 114 tests across 1 binary
    ... (all PASS) ...
     Summary [   0.026s] 114 tests run: 114 passed, 0 skipped
```

**Result: PASS** — 114 tests, 0 failures, 0 skipped.

The baseline was 9 tests. This phase adds 105 new tests.

---

## Testing Confidence

**Score: 9/10**

**What raises confidence:**
- All 114 tests pass cleanly with zero warnings.
- Every public API method with logic is covered: `AppConfig::from_env()`, `AppState::new/selected_fs/current_fs_subvol_count`, `update()` for every Message variant that has Phase 1 logic, `handle_key`, `navigate`, `format_bytes`, `usage_color`.
- The critical merge logic (`collect_btrfs_devices`, `first_mount_point`, `compute_usage`, `merge_subvolumes`) is tested via private-module tests, including the arch review condition #6 (`max_referenced/max_exclusive 0 → None`) and the snapshot detection logic (`parent_uuid && readonly`).
- Error variant identity is tested: `ConfigError::InvalidInt`, `ConfigError::Missing`, `ParseError::UnexpectedFormat`.
- Boundary conditions are tested: `usage_color` at exactly 0.60 and 0.80, `navigate` clamping at both ends, `format_bytes` at all unit boundaries.
- `#[serde(default)]` on `SubvolEntry.readonly` is verified (missing field → false).
- `__header` optional field in `QgroupShowOutput` is verified present or absent.

**What lowers confidence:**
- `dashboard::render()` is not tested. If a future change breaks the rendering logic (e.g., index-out-of-bounds on an empty subvolume list), no test will catch it until the binary is run. A `TestBackend` test would close this gap.
- The full `KeyPress → handle_key → navigate` dispatch chain in `update()` is not tested end-to-end; only the individual components are tested.
- `BtrfsRunner` subprocess integration is untested: the JSON field names assumed in the serde types are not verified against a real btrfs-progs binary (noted in the implementation report as a known risk).

**Gate decision**: Proceed to Phase 2.
