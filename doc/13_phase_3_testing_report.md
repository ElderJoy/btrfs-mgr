# Testing Report: Phase 3 — Core Operations Screens (FR-2, FR-3, FR-4)

**Date**: 2026-04-05
**Phase**: Implementation Phase 3
**Author**: tester
**Status**: Complete — all tests pass
**References**: [Architecture Design](./02_architecture_design.md), [Phase 3 Implementation Report](./12_phase_3_implementation_report.md)

---

## Coverage Plan

Before writing any test, each item below was checked against the existing test suite
(246 tests already passing from Phases 1–2) to avoid duplication.

```
Public / pub(crate) API:
  ✓ parse_size: overflow, zero, "0G", whitespace-only, suffix-only, negative,
                extended suffixes (KB/MB/GB/TB/KIB/MIB/GIB/TIB), bare "B", "." alone
  ✓ change_quota::handle_key: Esc, Enter-empty, Enter-non-empty, digit, valid suffix
                               chars, invalid char, Backspace, Backspace-on-empty,
                               Ctrl modifier, Alt modifier, decimal point
  ✓ create_subvol::handle_key: Esc, Enter, Name char (valid/invalid), Name backspace,
                                MountPoint char, MountPoint space, Quota digit/suffix/invalid,
                                TargetFS j/k/Down/Up (increment, decrement, clamp, saturate,
                                empty-fs), Compression Y/N/uppercase, Confirm char,
                                Backspace in non-text steps, Ctrl modifier
  ✓ remove_subvol::handle_key: Enter/Y/y/Esc/N/n with action, other key with action,
                                Esc without action, Enter without action, Ctrl modifier

update() new message handlers:
  ✓ QuotaInputChanged: updates quota_input, clears error_message
  ✓ QuotaSubmit: no-fs error, invalid-input error, valid→ChangeQuota+dashboard,
                 empty→ChangeQuota(limit=None), below-usage→SetQuotaBelowUsage confirm_action
  ✓ ChangeScreen(ChangeQuota): pre-populates 500G, 2T, 256M, 512K, non-multiple,
                                no limit→empty, clears error
  ✓ ChangeScreen(CreateSubvolume): resets wizard, clears error
  ✓ ChangeScreen(RemoveSubvolume): sets confirm_action (mounted/unmounted/no-fs cases)
  ✓ Confirm(true) RemoveSubvolume: returns Command::RemoveSubvolume, dashboard, clears action
  ✓ Confirm(false) RemoveSubvolume: returns Command::None, clears action
  ✓ Confirm(true) SetQuotaBelowUsage: mount-point lookup by uuid, fallback empty PathBuf
  ✓ Confirm(true) DeleteSnapshot: returns Command::DeleteSnapshot
  ✓ Confirm(true) with None action: returns Command::None
  ✓ WizardInput: replaces wizard state
  ✓ WizardBack from each of 6 steps (Name exits to GoBack; others step backwards; clears error)
  ✓ WizardNext Name: empty error, slash error, valid → MountPoint
  ✓ WizardNext MountPoint: empty error, relative error, valid → Quota
  ✓ WizardNext Quota: empty → TargetFilesystem, invalid error, valid → TargetFilesystem
  ✓ WizardNext TargetFilesystem: no-fs error, valid → Compression;
                                  compression default detected from subvolumes;
                                  "off" subvolume → compress=false;
                                  user-set compress not overridden
  ✓ WizardNext Compression: None error, set → Confirm
  ✓ WizardNext Confirm: Command::CreateSubvolume (name/mount/quota/compress fields),
                        resets wizard + dashboard; no-fs error; invalid-quota error; empty-quota

format_limit_bytes (private, tested via ChangeScreen(ChangeQuota) round-trips):
  ✓ exact TiB multiple → "NNT"
  ✓ exact GiB multiple → "NNNG"
  ✓ exact MiB multiple → "NNNNM"
  ✓ exact KiB multiple → "NNNK"
  ✓ non-multiple-of-KiB → bare bytes string

Mocks needed: none (all functions are pure or take &AppState by value)
Property tests: none (parse_size already has 13 existing unit tests; new cases are precise)
Benchmarks: none (no latency targets for these paths in architecture)

Explicitly NOT tested:
  ✗ render functions in change_quota / create_subvol / remove_subvol — pure presentation
    over &AppState with no logic worth unit-testing; require a ratatui Frame which cannot
    be constructed in unit tests without a real terminal backend
  ✗ validate_name / validate_mount_point (private helpers in create_subvol) — fully
    exercised through WizardNext tests which call the same error paths
  ✗ step_name / step_ordinal / is_step_before — trivial dispatch tables
  ✗ AppState::new / Default derives — already covered by Phase 1/2 tests
```

---

## Test Coverage

### `src/screens/change_quota.rs` — added to existing `#[cfg(test)] mod tests`

| Function | Test Name | Scenario | Type |
|---|---|---|---|
| `parse_size` | `test_parse_size_zero_returns_zero_bytes` | "0" → 0 | unit |
| `parse_size` | `test_parse_size_zero_with_suffix_returns_zero` | "0G"/"0T" → 0 | unit |
| `parse_size` | `test_parse_size_one_byte` | "1" → 1 | unit |
| `parse_size` | `test_parse_size_whitespace_only_returns_error` | "   " is empty after trim | unit |
| `parse_size` | `test_parse_size_suffix_only_no_number_returns_error` | "G" alone — num part empty | unit |
| `parse_size` | `test_parse_size_negative_returns_error` | "-1G" | unit |
| `parse_size` | `test_parse_size_overflow_huge_number_returns_error` | "20000000T" > u64::MAX | unit |
| `parse_size` | `test_parse_size_kb_suffix_accepted` | "1KB" → 1024 | unit |
| `parse_size` | `test_parse_size_mb_suffix_accepted` | "1MB" | unit |
| `parse_size` | `test_parse_size_gb_suffix_accepted` | "1GB" | unit |
| `parse_size` | `test_parse_size_tb_suffix_accepted` | "1TB" | unit |
| `parse_size` | `test_parse_size_kib_suffix_accepted` | "2KIB" | unit |
| `parse_size` | `test_parse_size_mib_suffix_accepted` | "2MIB" | unit |
| `parse_size` | `test_parse_size_gib_suffix_accepted` | "2GIB" | unit |
| `parse_size` | `test_parse_size_tib_suffix_accepted` | "2TIB" | unit |
| `parse_size` | `test_parse_size_bare_b_suffix_means_bytes` | "512B" → 512 | unit |
| `parse_size` | `test_parse_size_dot_only_number_returns_error` | ".G" — invalid f64 | unit |
| `handle_key` | `test_change_quota_handle_key_esc_returns_go_back` | Esc | unit |
| `handle_key` | `test_change_quota_handle_key_enter_with_empty_input_returns_none` | Enter + empty quota_input | unit |
| `handle_key` | `test_change_quota_handle_key_enter_with_nonempty_input_returns_quota_submit` | Enter + "100G" | unit |
| `handle_key` | `test_change_quota_handle_key_digit_appends_to_input` | Char('0') appends | unit |
| `handle_key` | `test_change_quota_handle_key_valid_suffix_char_accepted` | k/K/m/M/g/G/t/T accepted | unit |
| `handle_key` | `test_change_quota_handle_key_invalid_char_returns_none` | a/b/z/!/space/slash → None | unit |
| `handle_key` | `test_change_quota_handle_key_backspace_pops_last_char` | Backspace on "500G" | unit |
| `handle_key` | `test_change_quota_handle_key_backspace_on_empty_produces_empty` | Backspace on empty | unit |
| `handle_key` | `test_change_quota_handle_key_ctrl_modifier_returns_none` | Ctrl+c ignored | unit |
| `handle_key` | `test_change_quota_handle_key_alt_modifier_returns_none` | Alt+g ignored | unit |
| `handle_key` | `test_change_quota_handle_key_decimal_point_accepted` | '.' accepted | unit |

### `src/screens/create_subvol.rs` — new `#[cfg(test)] mod tests`

| Function | Test Name | Scenario | Type |
|---|---|---|---|
| `handle_key` | `test_create_subvol_handle_key_esc_returns_wizard_back` | Esc → WizardBack | unit |
| `handle_key` | `test_create_subvol_handle_key_enter_returns_wizard_next` | Enter → WizardNext | unit |
| `handle_key` | `test_create_subvol_handle_key_valid_char_in_name_step_appends` | '-' appended to name | unit |
| `handle_key` | `test_create_subvol_handle_key_invalid_char_in_name_step_returns_none` | '/'/' '/'!'/'#' rejected | unit |
| `handle_key` | `test_create_subvol_handle_key_backspace_in_name_step_pops_char` | Backspace pops | unit |
| `handle_key` | `test_create_subvol_handle_key_printable_char_in_mount_step_appends` | 'e' appended to mount_point | unit |
| `handle_key` | `test_create_subvol_handle_key_space_in_mount_step_returns_none` | space rejected in mount | unit |
| `handle_key` | `test_create_subvol_handle_key_digit_in_quota_step_appends` | '0' appended to quota | unit |
| `handle_key` | `test_create_subvol_handle_key_suffix_in_quota_step_appends` | 'G' appended | unit |
| `handle_key` | `test_create_subvol_handle_key_invalid_char_in_quota_step_returns_none` | 'x' rejected | unit |
| `handle_key` | `test_create_subvol_handle_key_j_in_fs_step_increments_idx` | j moves down | unit |
| `handle_key` | `test_create_subvol_handle_key_k_in_fs_step_decrements_idx` | k moves up | unit |
| `handle_key` | `test_create_subvol_handle_key_j_in_fs_step_clamped_at_max` | j at last entry stays | unit |
| `handle_key` | `test_create_subvol_handle_key_k_in_fs_step_saturates_at_zero` | k at 0 stays at 0 | unit |
| `handle_key` | `test_create_subvol_handle_key_j_in_fs_step_empty_filesystems_returns_none` | j with no filesystems | unit |
| `handle_key` | `test_create_subvol_handle_key_y_in_compression_step_sets_compress_true` | y → compress=Some(true) | unit |
| `handle_key` | `test_create_subvol_handle_key_n_in_compression_step_sets_compress_false` | n → compress=Some(false) | unit |
| `handle_key` | `test_create_subvol_handle_key_uppercase_y_sets_compress_true` | Y accepted | unit |
| `handle_key` | `test_create_subvol_handle_key_char_in_confirm_step_returns_none` | any char at Confirm step | unit |
| `handle_key` | `test_create_subvol_handle_key_backspace_in_fs_step_returns_none` | Backspace in FS step | unit |
| `handle_key` | `test_create_subvol_handle_key_backspace_in_compression_step_returns_none` | Backspace in Compression | unit |
| `handle_key` | `test_create_subvol_handle_key_backspace_in_confirm_step_returns_none` | Backspace in Confirm | unit |
| `handle_key` | `test_create_subvol_handle_key_ctrl_modifier_returns_none` | Ctrl+c ignored | unit |

### `src/screens/remove_subvol.rs` — new `#[cfg(test)] mod tests`

| Function | Test Name | Scenario | Type |
|---|---|---|---|
| `handle_key` | `test_remove_subvol_handle_key_enter_with_action_confirms_true` | Enter → Confirm(true) | unit |
| `handle_key` | `test_remove_subvol_handle_key_y_with_action_confirms_true` | 'y' → Confirm(true) | unit |
| `handle_key` | `test_remove_subvol_handle_key_uppercase_y_with_action_confirms_true` | 'Y' → Confirm(true) | unit |
| `handle_key` | `test_remove_subvol_handle_key_esc_with_action_confirms_false` | Esc → Confirm(false) | unit |
| `handle_key` | `test_remove_subvol_handle_key_n_with_action_confirms_false` | 'n' → Confirm(false) | unit |
| `handle_key` | `test_remove_subvol_handle_key_uppercase_n_with_action_confirms_false` | 'N' → Confirm(false) | unit |
| `handle_key` | `test_remove_subvol_handle_key_other_key_with_action_returns_none` | 'r' → None | unit |
| `handle_key` | `test_remove_subvol_handle_key_esc_without_action_returns_go_back` | Esc + no action → GoBack | unit |
| `handle_key` | `test_remove_subvol_handle_key_enter_without_action_returns_none` | Enter + no action → None | unit |
| `handle_key` | `test_remove_subvol_handle_key_ctrl_modifier_returns_none` | Ctrl+y ignored | unit |

### `src/app.rs` — added to existing `#[cfg(test)] mod tests`

| Function | Test Name | Scenario | Type |
|---|---|---|---|
| `format_limit_bytes` (via ChangeScreen) | `test_format_limit_bytes_round_trip_exact_gib` | 500 GiB → "500G" | unit |
| `format_limit_bytes` (via ChangeScreen) | `test_format_limit_bytes_round_trip_exact_tib` | 2 TiB → "2T" | unit |
| `format_limit_bytes` (via ChangeScreen) | `test_format_limit_bytes_round_trip_exact_mib` | 256 MiB → "256M" | unit |
| `format_limit_bytes` (via ChangeScreen) | `test_format_limit_bytes_non_multiple_uses_byte_representation` | 1025 bytes → "1025" | unit |
| `format_limit_bytes` (via ChangeScreen) | `test_format_limit_bytes_exact_kib` | 512 KiB → "512K" | unit |
| `update` | `test_update_change_screen_quota_prepopulates_with_current_limit` | round-trip via parse_size | unit |
| `update` | `test_update_change_screen_quota_no_limit_leaves_input_empty` | max_referenced=None | unit |
| `update` | `test_update_change_screen_quota_clears_error_message` | pre-existing error cleared | unit |
| `update` | `test_update_change_screen_create_subvol_resets_wizard` | stale wizard state cleared | unit |
| `update` | `test_update_change_screen_create_subvol_clears_error` | error cleared on entry | unit |
| `update` | `test_update_change_screen_remove_subvol_sets_confirm_action_with_subvol_details` | mounted subvol | unit |
| `update` | `test_update_change_screen_remove_subvol_uses_sv_path_when_not_mounted` | unmounted fallback | unit |
| `update` | `test_update_change_screen_remove_subvol_no_filesystems_sets_none` | no filesystems | unit |
| `update` | `test_update_quota_input_changed_updates_quota_input` | field updated | unit |
| `update` | `test_update_quota_input_changed_clears_error_message` | error cleared | unit |
| `update` | `test_update_quota_submit_no_fs_sets_error_and_returns_none` | missing context | unit |
| `update` | `test_update_quota_submit_invalid_input_sets_error_and_returns_none` | bad parse | unit |
| `update` | `test_update_quota_submit_valid_input_returns_change_quota_and_navigates_to_dashboard` | happy path | unit |
| `update` | `test_update_quota_submit_empty_input_removes_limit` | limit=None | unit |
| `update` | `test_update_quota_submit_below_usage_sets_confirm_action_and_returns_none` | below-usage gate | unit |
| `update` | `test_update_confirm_true_remove_subvolume_returns_remove_command` | Command fields | unit |
| `update` | `test_update_confirm_true_remove_subvolume_transitions_to_dashboard` | screen transition | unit |
| `update` | `test_update_confirm_true_clears_confirm_action` | action consumed | unit |
| `update` | `test_update_confirm_false_returns_none_and_clears_confirm_action` | cancel path | unit |
| `update` | `test_update_confirm_true_no_action_returns_none` | None action | unit |
| `update` | `test_update_confirm_true_set_quota_below_usage_returns_change_quota` | uuid lookup found | unit |
| `update` | `test_update_confirm_true_set_quota_below_usage_unknown_uuid_uses_empty_path` | uuid not found fallback | unit |
| `update` | `test_update_confirm_true_delete_snapshot_returns_delete_snapshot_command` | DeleteSnapshot path | unit |
| `update` | `test_update_wizard_input_replaces_wizard_state` | WizardInput replaces | unit |
| `update` | `test_update_wizard_back_from_name_exits_wizard_and_goes_back` | Name → exit | unit |
| `update` | `test_update_wizard_back_from_mount_point_goes_to_name` | MountPoint → Name | unit |
| `update` | `test_update_wizard_back_from_quota_goes_to_mount_point` | Quota → MountPoint | unit |
| `update` | `test_update_wizard_back_from_target_fs_goes_to_quota` | TargetFS → Quota | unit |
| `update` | `test_update_wizard_back_from_compression_goes_to_target_fs` | Compression → TargetFS | unit |
| `update` | `test_update_wizard_back_from_confirm_goes_to_compression` | Confirm → Compression | unit |
| `update` | `test_update_wizard_back_clears_error` | error cleared on back | unit |
| `update` | `test_update_wizard_next_name_empty_sets_error_and_stays` | empty name | unit |
| `update` | `test_update_wizard_next_name_with_slash_sets_error_and_stays` | slash in name | unit |
| `update` | `test_update_wizard_next_name_valid_advances_to_mount_point` | valid name | unit |
| `update` | `test_update_wizard_next_mount_point_empty_sets_error` | empty mount | unit |
| `update` | `test_update_wizard_next_mount_point_not_absolute_sets_error` | relative path | unit |
| `update` | `test_update_wizard_next_mount_point_valid_advances_to_quota` | valid absolute path | unit |
| `update` | `test_update_wizard_next_quota_empty_advances_no_error` | optional quota | unit |
| `update` | `test_update_wizard_next_quota_invalid_sets_error` | bad parse | unit |
| `update` | `test_update_wizard_next_quota_valid_advances_to_target_fs` | valid quota | unit |
| `update` | `test_update_wizard_next_target_fs_no_filesystems_sets_error` | no filesystems | unit |
| `update` | `test_update_wizard_next_target_fs_with_filesystems_advances_to_compression` | has filesystems | unit |
| `update` | `test_update_wizard_next_target_fs_detects_compression_from_subvolumes` | subvol with zstd:3 | unit |
| `update` | `test_update_wizard_next_target_fs_defaults_compress_off_when_no_compression` | no compressed subvol | unit |
| `update` | `test_update_wizard_next_target_fs_does_not_override_user_set_compress` | user already chose | unit |
| `update` | `test_update_wizard_next_compression_none_sets_error` | compress not chosen | unit |
| `update` | `test_update_wizard_next_compression_set_advances_to_confirm` | compress chosen | unit |
| `update` | `test_update_wizard_next_confirm_returns_create_subvolume_command` | all fields verified | unit |
| `update` | `test_update_wizard_next_confirm_resets_wizard_and_goes_to_dashboard` | post-submit cleanup | unit |
| `update` | `test_update_wizard_next_confirm_no_fs_sets_error` | missing filesystem | unit |
| `update` | `test_update_wizard_next_confirm_invalid_quota_sets_error` | bad quota string at submit | unit |
| `update` | `test_update_wizard_next_confirm_empty_quota_means_no_quota` | quota=None | unit |

---

## Mocks Implemented

None. All code under test is pure (takes `&AppState` or `&str`, returns `Message`/`Command`). No external I/O is involved in any tested path.

---

## Property Tests

Not written. The `parse_size` function already has 13 precise unit tests and 17 new edge-case unit tests covering every branch. A proptest for "no panic on arbitrary input" would add no new information beyond what the existing `test_parse_size_invalid_number_returns_error` and `test_parse_size_unknown_suffix_returns_error` already protect.

---

## Benchmarks

Not written. No latency targets are specified in the architecture for these UI-event-handling paths. They are all synchronous, O(1), and run at human interaction frequency.

---

## Failing Tests

None.

| Test Name | Failure | Root Cause | Resolution |
|---|---|---|---|
| `test_parse_size_overflow_huge_number_returns_error` (initial) | assertion failed | "100000T" ≈ 1.1e17 bytes < u64::MAX ≈ 1.84e19 bytes — does not overflow | Changed to "20000000T" ≈ 2.2e19 bytes which does exceed u64::MAX |

---

## Known Gaps

| Item | Reason Not Tested |
|---|---|
| `render()` in change_quota / create_subvol / remove_subvol | Pure presentation functions; require a ratatui `Frame` backed by a real terminal backend. No logic to protect — correctness is visually verified. |
| `validate_name` / `validate_mount_point` (private, create_subvol) | Fully exercised through `WizardNext` test paths which invoke all error and success branches. |
| `step_name` / `step_ordinal` / `is_step_before` (private) | Trivial static dispatch tables with no branching logic beyond match arms. |
| Dashboard `'e'`/`'c'`/`'d'` keybindings added in this phase | Dashboard's `handle_key` is tested at the `KeyPress` integration level in the existing Phase 1/2 suite; the new bindings produce `ChangeScreen(...)` which is fully tested in the `update()` layer above. |

---

## Exit Check Results

```
cargo nextest run --all-features
Summary: 340 tests run: 340 passed, 0 skipped
```

The test suite grew from 246 tests (Phases 1–2) to 340 tests (+94 new tests from Phase 3).
No warnings in the final run.

---

## Testing Confidence

**Score**: 9/10

**What raises confidence**:
- Every `update()` message handler added in Phase 3 has full branch coverage: happy path, all validation error branches, and edge cases (no-filesystem, empty string, unknown UUID).
- `ConfirmAction` handling is tested for all three variants (`RemoveSubvolume`, `SetQuotaBelowUsage`, `DeleteSnapshot`) and for `Confirm(false)` cancel.
- `format_limit_bytes` is tested indirectly via the five unit-size round-trips (KiB/MiB/GiB/TiB multiples and a non-multiple), covering all four branches of the function.
- `parse_size` extended with 17 new tests: overflow boundary, zero, negative, whitespace-only, suffix-only, all extended suffixes (KB/MB/GB/TB/KiB/MiB/GiB/TiB), bare "B", and invalid "." alone.
- The wizard step progression (all six WizardBack transitions, all six WizardNext validations) is fully covered with single-responsibility tests.
- `handle_key` for all three new screens: every key binding is tested, including modifier rejection, empty-state fallback (no `confirm_action`), and boundary navigation (clamp/saturate in TargetFilesystem step).
- All 340 tests pass deterministically with zero warnings.

**What lowers confidence**:
- Render functions are not tested (unavoidable without a headless terminal backend). Visual regressions in the layout, breadcrumb highlighting, or warning text would not be caught by these tests.
- The `SetQuotaBelowUsage` fragility noted in the implementation report (mount point reconstructed from `filesystems` at confirm time) is tested for both the found and not-found cases, but a real race (filesystem reloaded between submit and confirm) cannot be tested in unit tests.

**Gate decision**: Auto-proceed to Phase 4
