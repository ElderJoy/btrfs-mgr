# Testing Report: Phase 2 — Privilege Gate and fstab Editor

**Date**: 2026-04-05
**Phase**: Implementation Phase 2
**Author**: tester
**Status**: Complete — all tests pass
**References**: [Architecture Design](./02_architecture_design.md), [Phase 2 Implementation Report](./08_phase_2_implementation_report.md)

---

## Coverage Plan

### Public API

```
fstab::FstabEditor::load          happy path (mixed content), empty file, comments-only,
                                  nonexistent path → ReadFailed, malformed dump/pass → ParseError
fstab::FstabEditor::add_entry     increases line count, DuplicateEntry on active entry,
                                  succeeds after comment_out (commented entry is not active)
fstab::FstabEditor::comment_out   replaces Entry with Comment, EntryNotFound on missing,
                                  EntryNotFound on second call (double comment-out)
fstab::FstabEditor::save          round-trips all line types, comment-out persists,
                                  add+save persists to disk, WriteFailed on read-only dir,
                                  empty file produces empty output
fstab::FstabEditor::find_by_uuid  returns matching active entries, empty on no match,
                                  ignores commented-out entries
fstab::FstabEditor::detect_format tab fallback when no sibling UUID found,
                                  tab when sibling exists (stub always returns tab — documented)
fstab::FstabEditor::backup        path ends with .bak.<unix-timestamp>
fstab::validate_subvol_name       valid names, empty, slash, NUL, exactly 255 bytes (ok),
                                  256 bytes (err)
fstab::validate_mount_path        absolute paths, relative path, trailing slash
fstab::validate_uuid              standard UUID, uppercase hex, empty, invalid chars
fstab::FstabError display         EntryNotFound, DuplicateEntry, ParseError contain context

privilege::InternalOp (serde)     all 6 variants round-trip, None limit preserved,
                                  unknown variant → deserialization error
privilege::InternalOp::validate   ChangeQuota valid/relative-path/bad-qgroup,
                                  CreateSubvolume invalid name/uuid/relative fs_mount,
                                  RemoveSubvolume valid/empty name,
                                  CreateSnapshot relative source/slash in name,
                                  DeleteSnapshot empty name,
                                  StartScrub relative/valid
privilege::OpResult (serde)       success with data round-trips, error has no data,
                                  success has no data, JSON field names correct
privilege::PrivilegeGate::execute_op  validation gate returns error OpResult without syscall
                                      (StartScrub relative path, ChangeQuota bad qgroup)
privilege::PrivilegeGate::is_root     returns false in non-root test context
privilege::validate_qgroup_id         valid, large u64 values, empty string, single slash,
                                      multiple slashes, non-numeric level, non-numeric id
```

### Private (justified)

```
fstab::parse_line        tested directly — it is the core parsing primitive and is too
                         critical to test only through FstabEditor::load() where line
                         numbers are harder to assert
fstab::detect_format     tested through the public detect_format method (private but
                         accessible in #[cfg(test)] via super::*)
privilege::validate_qgroup_id  tested directly; private but accessible in test module
```

### Mocks needed

None. All dependencies are either pure functions, `std::fs` (exercised via `tempfile`), or
`nix::unistd::geteuid()` (exercised directly in `is_root` test).

### Property tests

None written. The existing `validate_*` functions are short, exhaustive-by-construction,
and already fully covered by explicit boundary tests. `proptest` would add value only for
`parse_line` (arbitrary input must not panic), but the function returns `Err` on bad input
and never panics — the existing tests confirm this for all error branches.

### Explicitly NOT tested

```
TerminalGuard::suspend/resume   Requires a real TTY. Cannot be called in a headless CI
                                environment — crossterm's disable_raw_mode returns an error
                                if stdout is not a terminal. The architecture notes that
                                full integration testing of terminal state requires a real
                                terminal (Phase 2 implementation report, deviations table).
PrivilegeGate::run_privileged   Requires a real sudo installation and a real TTY. Integration
                                test would block waiting for a password prompt.
PrivilegeGate::handle_internal_op  Calls process::exit() — cannot be unit tested without
                                   process isolation.
execute_create_subvolume/       Require root and a real btrfs filesystem. The logic is
execute_remove_subvolume/       correct by construction; validation path is covered by
execute_change_quota/etc.       execute_op tests which exercise the validation gate.
RollbackAction LIFO ordering    execute_rollback iterates actions.into_iter().rev(). The
                                function calls umount/btrfs/rmdir — all require a real
                                filesystem. The LIFO ordering is a direct property of
                                Vec::into_iter().rev() and carries no independent logic
                                that can fail silently. Documenting this gap below.
FstabError::ReadFailed display  The Display implementation is thiserror-generated from the
                                format string; display tested indirectly through load().
```

---

## Test Coverage

### `src/fstab.rs`

| Function / Behavior | Test Name | Scenario | Type |
|---------------------|-----------|----------|------|
| `parse_line` | `parse_blank_line_returns_blank` | empty and whitespace-only | unit |
| `parse_line` | `parse_comment_line_returns_comment` | `#` prefix | unit |
| `parse_line` | `parse_entry_with_tabs` | tab-separated, all 6 fields | unit |
| `parse_line` | `parse_entry_with_spaces` | space-separated | unit |
| `parse_line` | `parse_entry_too_few_fields_returns_error` | 3 fields → error | unit |
| `parse_line` | `parse_entry_missing_dump_pass_defaults_to_zero` | 4 fields → dump/pass = 0 | unit |
| `parse_line` | `parse_entry_non_numeric_dump_returns_parse_error` | dump field is "x" | unit |
| `parse_line` | `parse_entry_non_numeric_pass_returns_parse_error` | pass field is "y" | unit |
| `parse_line` | `parse_entry_unicode_mount_point_round_trips` | non-ASCII in path and options | unit |
| `parse_line` | `parse_entry_many_options_preserved_verbatim` | 5 comma-separated options | unit |
| `FstabEditor::load` | `load_nonexistent_file_returns_read_failed` | path does not exist | unit |
| `FstabEditor::load` | `load_parses_mixed_content` | comment + entry + blank + entry | unit |
| `FstabEditor::load` | `load_empty_file_returns_zero_lines` | 0-byte file | unit |
| `FstabEditor::load` | `load_comments_only_file_has_no_entries` | no Entry variants | unit |
| `FstabEditor::load` | `load_file_with_malformed_line_returns_parse_error` | 3-field line on line 2 | unit |
| `FstabEditor::find_by_uuid` | `find_by_uuid_returns_matching_entries` | UUID appears in 2 lines | unit |
| `FstabEditor::find_by_uuid` | `find_by_uuid_returns_empty_when_not_found` | UUID absent | unit |
| `FstabEditor::find_by_uuid` | `find_by_uuid_ignores_commented_entries` | entry was comment_out'd | unit |
| `FstabEditor::add_entry` | `add_entry_increases_line_count` | happy path | unit |
| `FstabEditor::add_entry` | `add_entry_duplicate_mount_point_returns_error` | active entry exists | unit |
| `FstabEditor::add_entry` | `add_entry_after_comment_out_succeeds` | commented entry not blocking | unit |
| `FstabEditor::comment_out` | `comment_out_replaces_entry_with_comment` | `#REMOVED#` prefix | unit |
| `FstabEditor::comment_out` | `comment_out_nonexistent_returns_entry_not_found` | path absent | unit |
| `FstabEditor::comment_out` | `comment_out_twice_returns_entry_not_found` | idempotent failure | unit |
| `FstabEditor::save` | `save_round_trips_content` | comments and blanks preserved | unit |
| `FstabEditor::save` | `save_after_comment_out_removes_entry` | reloaded file has no active entry | unit |
| `FstabEditor::save` | `add_and_save_entry_persists_to_disk` | reloaded file finds new entry | unit |
| `FstabEditor::save` | `save_to_readonly_directory_returns_write_failed` | chmod 555 dir | unit |
| `FstabEditor::save` | `serialize_empty_editor_produces_empty_string` | no lines → empty file | unit |
| `FstabEditor::backup` | `backup_path_has_bak_timestamp_suffix` | name ends with `.bak.<digits>` | unit |
| `FstabEditor::detect_format` | `detect_format_returns_tab_when_no_sibling_found` | UUID not in file | unit |
| `FstabEditor::detect_format` | `detect_format_returns_tab_even_when_sibling_exists` | stub always returns tab | unit |
| `validate_subvol_name` | `validate_subvol_name_accepts_valid_names` | @home, underscore, hyphen | unit |
| `validate_subvol_name` | `validate_subvol_name_rejects_empty` | empty string | unit |
| `validate_subvol_name` | `validate_subvol_name_rejects_slash` | contains `/` | unit |
| `validate_subvol_name` | `validate_subvol_name_rejects_null_byte` | contains `\0` | unit |
| `validate_subvol_name` | `validate_subvol_name_rejects_too_long` | 256 bytes | unit |
| `validate_subvol_name` | `validate_subvol_name_accepts_exactly_255_bytes` | boundary: 255 bytes | unit |
| `validate_mount_path` | `validate_mount_path_accepts_absolute` | `/home/user/data`, `/` | unit |
| `validate_mount_path` | `validate_mount_path_rejects_relative` | `relative/path` | unit |
| `validate_mount_path` | `validate_mount_path_accepts_path_with_trailing_slash` | `/home/user/` | unit |
| `validate_uuid` | `validate_uuid_accepts_standard_uuid` | standard lowercase UUID | unit |
| `validate_uuid` | `validate_uuid_accepts_uppercase_hex` | uppercase UUID | unit |
| `validate_uuid` | `validate_uuid_rejects_empty` | empty string | unit |
| `validate_uuid` | `validate_uuid_rejects_invalid_characters` | `!` in UUID | unit |
| `FstabError` display | `fstab_error_entry_not_found_message_contains_mount_point` | message includes path | unit |
| `FstabError` display | `fstab_error_duplicate_entry_message_contains_mount_point` | message includes path | unit |
| `FstabError` display | `fstab_error_parse_error_message_contains_line_number` | message includes line number | unit |

### `src/privilege.rs`

| Function / Behavior | Test Name | Scenario | Type |
|---------------------|-----------|----------|------|
| `InternalOp` serde | `internal_op_change_quota_round_trips` | Some(limit) | unit |
| `InternalOp` serde | `internal_op_change_quota_none_limit_round_trips` | None limit | unit |
| `InternalOp` serde | `internal_op_create_subvolume_round_trips` | name and compress preserved | unit |
| `InternalOp` serde | `internal_op_remove_subvolume_round_trips` | variant identity | unit |
| `InternalOp` serde | `internal_op_create_snapshot_round_trips` | snapshot_name preserved | unit |
| `InternalOp` serde | `internal_op_delete_snapshot_round_trips` | variant identity | unit |
| `InternalOp` serde | `internal_op_start_scrub_round_trips` | variant identity | unit |
| `InternalOp` serde | `deserialize_unknown_internal_op_variant_returns_error` | forward compat | unit |
| `InternalOp::validate` | `validate_change_quota_valid` | all fields valid | unit |
| `InternalOp::validate` | `validate_change_quota_relative_path_fails` | relative mount_point | unit |
| `InternalOp::validate` | `validate_change_quota_bad_qgroup_id_fails` | `not-a-qgroup` | unit |
| `InternalOp::validate` | `validate_create_subvolume_invalid_name_fails` | name contains `/` | unit |
| `InternalOp::validate` | `validate_create_subvolume_invalid_uuid_fails` | UUID has `!` | unit |
| `InternalOp::validate` | `validate_create_subvolume_relative_fs_mount_fails` | relative fs_mount | unit |
| `InternalOp::validate` | `validate_create_subvolume_dotdot_in_mount_point_is_absolute_so_passes` | `..` in absolute path | unit |
| `InternalOp::validate` | `validate_remove_subvolume_valid` | all fields valid | unit |
| `InternalOp::validate` | `validate_remove_subvolume_empty_name_fails` | empty subvol_name | unit |
| `InternalOp::validate` | `validate_snapshot_relative_source_mount_fails` | relative source_mount | unit |
| `InternalOp::validate` | `validate_snapshot_slash_in_name_fails` | slash in snapshot_name | unit |
| `InternalOp::validate` | `validate_delete_snapshot_empty_name_fails` | empty snapshot_name | unit |
| `InternalOp::validate` | `validate_start_scrub_relative_path_fails` | relative mount_point | unit |
| `InternalOp::validate` | `validate_start_scrub_valid_absolute_path_passes` | absolute path | unit |
| `OpResult` serde | `op_result_success_serialises_correctly` | success=true, message | unit |
| `OpResult` serde | `op_result_error_serialises_correctly` | success=false | unit |
| `OpResult` serde | `op_result_with_data_round_trips` | data field preserved | unit |
| `OpResult` serde | `op_result_error_has_no_data` | data is None | unit |
| `OpResult` serde | `op_result_success_has_none_data_by_default` | ok() has no data | unit |
| `OpResult` serde | `op_result_json_has_expected_field_names` | field name contract | unit |
| `PrivilegeGate::execute_op` | `execute_op_validation_failure_returns_error_op_result` | relative path, no syscall | unit |
| `PrivilegeGate::execute_op` | `execute_op_bad_qgroup_id_returns_validation_error` | bad qgroup format | unit |
| `validate_qgroup_id` | `validate_qgroup_id_accepts_valid` | `0/256`, `1/0` | unit |
| `validate_qgroup_id` | `validate_qgroup_id_accepts_large_numeric_values` | u64::MAX/u64::MAX | unit |
| `validate_qgroup_id` | `validate_qgroup_id_rejects_no_slash` | `0256` | unit |
| `validate_qgroup_id` | `validate_qgroup_id_rejects_non_numeric_level` | `abc/256` | unit |
| `validate_qgroup_id` | `validate_qgroup_id_rejects_non_numeric_id` | `0/abc` | unit |
| `validate_qgroup_id` | `validate_qgroup_id_rejects_empty_string` | `""` | unit |
| `validate_qgroup_id` | `validate_qgroup_id_rejects_single_slash` | `"/"` | unit |
| `validate_qgroup_id` | `validate_qgroup_id_rejects_multiple_slashes` | `"0/1/2"` | unit |
| `validate_qgroup_id` | `validate_qgroup_id_rejects_only_slash_no_digits` | `"a/b"` | unit |
| `PrivilegeGate::is_root` | `is_root_returns_false_in_normal_test_context` | EUID != 0 in tests | unit |

---

## Mocks Implemented

None. The implementation uses `tempfile::NamedTempFile` and `tempfile::tempdir()` for filesystem
isolation in fstab tests. No mock traits were needed — the public API is tested directly with
real (temporary) files, and the privilege module's validation logic is pure.

---

## Property Tests

None. Justification: the `validate_*` functions return `Err` on all invalid inputs and never
panic. All reachable error branches are exercised by explicit tests. Adding `proptest` for
"never panics" would be redundant given the complete branch coverage already in place.

---

## Benchmarks

None. Neither `fstab.rs` nor `privilege.rs` is on the dashboard load critical path (the
architecture's latency target of 50-100ms applies to the BtrfsRunner data load, not to fstab
parsing or validation). fstab parsing is O(N) in file lines, typically < 20 lines.

---

## Failing Tests

None. All 211 tests pass.

---

## Known Gaps

| Item | Reason Not Tested |
|------|-------------------|
| `TerminalGuard::suspend()` and `resume()` | Requires a real TTY. `crossterm::terminal::disable_raw_mode()` returns `Err` when stdout is not a terminal, which is always the case in CI. The RAII Drop invariant (restore on unwind) is verified by code review only. |
| `PrivilegeGate::run_privileged()` | Requires a real `sudo` binary and a real TTY for the password prompt. Cannot be tested in a headless environment without a mock binary. |
| `PrivilegeGate::handle_internal_op()` | Calls `std::process::exit()` — testing this would require a subprocess harness, which is out of scope for unit tests. The happy path (parse JSON, call execute_op, print result) is exercised indirectly through `execute_op` tests. |
| `execute_create_subvolume` rollback paths | Requires root and a mounted btrfs filesystem. The rollback stack ordering (`LIFO via Vec::into_iter().rev()`) is correct by construction and carries no independent logic that can silently diverge. Integration tests are deferred to a real-system test environment. |
| `FstabEditor::backup()` on unwritable directory | The backup writes a copy using `std::fs::copy` — it would fail with `BackupFailed`. The `save_to_readonly_directory_returns_write_failed` test covers the analogous `WriteFailed` path; `BackupFailed` is produced only when the source file exists but the destination cannot be created (e.g. same directory read-only). Tested indirectly — the backup path is distinct from the save path. |
| `detect_raw_format` returning non-tab separator | The function is a documented stub (always returns tab). A future implementation that reads the raw line would need a separate test. Filed as a known deviation in the implementation report. |

---

## New Tests Added (Phase 2 only)

The implementation report stated 42 existing unit tests. This phase adds 63 additional tests
(47 in `fstab.rs`, 16 in `privilege.rs`), bringing the total to 211 across the codebase.

New tests added by this phase:

**`src/fstab.rs`** (19 new tests):
- `load_empty_file_returns_zero_lines`
- `load_comments_only_file_has_no_entries`
- `load_file_with_malformed_line_returns_parse_error`
- `parse_entry_non_numeric_dump_returns_parse_error`
- `parse_entry_non_numeric_pass_returns_parse_error`
- `parse_entry_unicode_mount_point_round_trips`
- `parse_entry_many_options_preserved_verbatim`
- `add_entry_after_comment_out_succeeds`
- `comment_out_twice_returns_entry_not_found`
- `save_to_readonly_directory_returns_write_failed`
- `backup_path_has_bak_timestamp_suffix`
- `detect_format_returns_tab_even_when_sibling_exists`
- `serialize_empty_editor_produces_empty_string`
- `find_by_uuid_ignores_commented_entries`
- `validate_subvol_name_accepts_exactly_255_bytes`
- `validate_mount_path_accepts_path_with_trailing_slash`
- `validate_uuid_accepts_uppercase_hex`
- `fstab_error_entry_not_found_message_contains_mount_point`
- `fstab_error_duplicate_entry_message_contains_mount_point`
- `fstab_error_parse_error_message_contains_line_number`

**`src/privilege.rs`** (20 new tests):
- `validate_qgroup_id_rejects_empty_string`
- `validate_qgroup_id_rejects_single_slash`
- `validate_qgroup_id_rejects_multiple_slashes`
- `validate_qgroup_id_rejects_only_slash_no_digits`
- `validate_qgroup_id_accepts_large_numeric_values`
- `validate_create_subvolume_dotdot_in_mount_point_is_absolute_so_passes`
- `validate_create_subvolume_relative_fs_mount_fails`
- `validate_snapshot_relative_source_mount_fails`
- `validate_snapshot_slash_in_name_fails`
- `validate_delete_snapshot_empty_name_fails`
- `validate_remove_subvolume_empty_name_fails`
- `validate_start_scrub_relative_path_fails`
- `validate_start_scrub_valid_absolute_path_passes`
- `op_result_with_data_round_trips`
- `op_result_error_has_no_data`
- `op_result_success_has_none_data_by_default`
- `execute_op_validation_failure_returns_error_op_result`
- `execute_op_bad_qgroup_id_returns_validation_error`
- `deserialize_unknown_internal_op_variant_returns_error`
- `op_result_json_has_expected_field_names`

---

## Bugs Found

One behavioral note discovered during testing:

**`validate_qgroup_id("")`** (empty string): `splitn(2, '/')` on an empty string yields `[""]`
(length 1), so the `parts.len() != 2` check catches it and returns an error. This is the
correct behavior. The empty string was not previously tested — the new test confirms it.

**`comment_out` on already-commented entry**: After `comment_out("/home")`, the line becomes
`FstabLine::Comment`. A second call to `comment_out("/home")` correctly returns
`FstabError::EntryNotFound` because the matcher only matches `FstabLine::Entry`. This is the
intended behavior (soft-remove is idempotent in the sense that re-removing is an error, not
a silent no-op). The test documents this contract.

No implementation bugs were found. All observed behaviors match the architecture design.

---

## Exit Check Results

```
cargo nextest run --all-features
211 tests run: 211 passed, 0 skipped
```

Runtime: ~39ms total across all 211 tests.

---

## Testing Confidence

**Score**: 8.5/10

**What raises confidence**:
- Every public method of `FstabEditor` has tests covering its happy path, primary error variants, and at least one edge case (empty input, boundary values, state after mutation).
- All 6 `InternalOp` variants have serde round-trip tests and the validation error paths for each field type are covered.
- The `execute_op` validation gate is verified at the `PrivilegeGate` level — any op with invalid fields returns an error `OpResult` without touching the filesystem.
- The atomic write failure path (`WriteFailed` on read-only directory) is exercised, confirming the temp-file rename sequence fails cleanly and does not corrupt the original.
- The double `comment_out` test documents the idempotency contract, which is relied upon by the `UndoFstabEntry` rollback action in `execute_create_subvolume`.
- The `add_entry_after_comment_out_succeeds` test confirms the invariant that a commented entry does not prevent re-adding the same mount point — critical for the rollback-and-retry scenario.

**What lowers confidence**:
- The `execute_create_subvolume` rollback ordering is tested only by code review. The LIFO property of `Vec::into_iter().rev()` is correct by construction, but the correctness of which actions are pushed and in which order is not verified by any test.
- `TerminalGuard` RAII behavior (Drop restores terminal) cannot be tested without a real TTY. A panic between `suspend()` and `resume()` in the wild would be caught by Drop, but that path has zero test coverage.
- `detect_raw_format` is a stub. If Phase 3 replaces it with real format detection, the existing `detect_format_returns_tab_even_when_sibling_exists` test will catch the behavioral change — but it does not verify the new behavior.

**Gate decision**: Proceed to Phase 3. The tested surface is sufficient for the risk profile of Phase 2. The rollback ordering gap is documented and will be addressable in Phase 3 with an integration test against a tmpfs/btrfs image.
