# Code Review: Phase 3 — Core Operations Screens (FR-2, FR-3, FR-4)

**Date**: 2026-04-05
**Phase**: Code Review
**Author**: code-reviewer
**Focus**: comprehensive
**Status**: Complete
**References**: [Architecture Design](./02_architecture_design.md) | [Implementation Report](./12_phase_3_implementation_report.md) | [Testing Report](./13_phase_3_testing_report.md)

---

## Red Flags

- [ ] f64 for financial values
- [ ] unwrap in production paths
- [ ] unsafe blocks
- [ ] functions exceeding 100 lines
- [ ] circular dependencies
- [ ] service code bypassing DAL
- [ ] hardcoded secrets

No red flags found.

---

## Critical (must fix before merge)

1. `src/app.rs:689-700` — **SetQuotaBelowUsage confirmation is unreachable from UI**. When `QuotaSubmit` detects the new limit is below usage, it sets `state.confirm_action = Some(ConfirmAction::SetQuotaBelowUsage { ... })` and returns `Command::None`. The user stays on the ChangeQuota screen. But the ChangeQuota screen's `handle_key` has no path to emit `Message::Confirm(true)` — pressing Enter triggers `QuotaSubmit` again, which re-detects below-usage, re-sets the same `confirm_action`, and returns `Command::None` in an infinite loop. The `Confirm(true/false)` message is only emitted by `remove_subvol::handle_key`. There is no UI path to actually execute a below-usage quota change.

   **Fix options**: (a) Add a check in `QuotaSubmit` handler: if `state.confirm_action` is already `SetQuotaBelowUsage` for the same values, treat the second Enter as confirmation and proceed. (b) Switch to the RemoveSubvolume-style confirm screen (or a shared confirm overlay) when below-usage is detected. (c) Have `change_quota::handle_key` check for a pending `SetQuotaBelowUsage` confirm_action and emit `Confirm(true)` on Enter/Y.

---

## Major (should fix before merge)

1. `src/app.rs:606-611` — **SetQuotaBelowUsage mount-point fallback silently produces empty PathBuf**. When `state.filesystems.iter().find(|fs| fs.uuid == fs_uuid)` returns `None`, `unwrap_or_default()` yields an empty `PathBuf("")`. This empty path is passed to `Command::ChangeQuota`, which the privilege layer will attempt to execute against an empty mount point. The impl report acknowledges this as "benign" but an empty path passed to `btrfs qgroup limit` is a real command injection / failure risk. At minimum, this should return an error message to the user instead of dispatching a command with known-bad data. The same pattern appears at line 632 for `DeleteSnapshot`.

2. `src/screens/create_subvol.rs:59,80,144,156` — **Full CreateWizardState clone on every key press**. `state.create_wizard.clone()` copies three `String` fields, one `Option<String>`, and the step enum on every single keystroke — even when the key will not be consumed (e.g., `Char('x')` in the TargetFilesystem step clones the wizard at line 80 before returning `None` at line 125). For the `Down`/`Up` branches (lines 144, 156), the clone happens unconditionally even when the step is not `TargetFilesystem`. Move the clone inside the branch that actually modifies the wizard, or check the step first.

3. `src/screens/change_quota.rs`, `src/screens/create_subvol.rs`, `src/screens/remove_subvol.rs` — **`render_status_bar` is duplicated verbatim across 4 modules** (including `dashboard.rs`). The `render_help_bar` pattern is also near-identical across three screens. These should be extracted into a shared `screens::common` module or a free function in `screens/mod.rs`. This is not a nitpick — adding Phase 4/5 screens will compound the duplication to 6-7 copies.

4. `src/app.rs:90,103,116` — **Stale `#[allow(dead_code)]` annotations**. `CreateWizardState`, `CreateWizardStep`, and `ConfirmAction` are all actively used in Phase 3 code. The comments say "Used in Phase 3" — now that Phase 3 is implemented, these are stale suppressions. Remove them and verify clippy is clean.

---

## Minor (consider)

1. `src/screens/change_quota.rs:143` — **f64 for display-only percentage**. `sv.quota.referenced as f64 / limit as f64 * 100.0` is used to compute a display percentage. This is not a financial calculation (it is display-only and does not feed back into any quota command), so it is acceptable, but worth a brief inline comment noting it is display-only to prevent future confusion.

2. `src/screens/change_quota.rs:300-311` — **`render_help_bar` creates a `Vec<Span>` without `with_capacity`**. The number of spans is known at compile time (4 spans for 2 key/desc pairs). Use `Vec::with_capacity(4)` or a fixed array. Same in `remove_subvol.rs:334` and `create_subvol.rs:647`. Low impact given the small counts.

3. `src/screens/create_subvol.rs:209` — **`Vec<Span>` without `with_capacity`** in `render_breadcrumb`. There are always 11 spans (6 labels + 5 separators). Known at compile time.

4. `src/screens/mod.rs:15` — **`#[allow(dead_code)]` on `Screen` enum is overly broad**. `Snapshots`, `Compression`, and `Health` are genuinely unused, but `ChangeQuota`, `CreateSubvolume`, `RemoveSubvolume` are now active. Consider `#[allow(dead_code)]` on individual variants instead of the whole enum, or remove it if clippy passes without it.

5. `src/app.rs:751` — **Unnecessary `.clone()` on `state.create_wizard.step`**. `CreateWizardStep` derives `Clone` but is a C-like enum (no data). The `match` should take a reference: `match &state.create_wizard.step` instead of `match state.create_wizard.step.clone()`. The clone is essentially free for a fieldless enum, but the `.clone()` call implies there's data worth copying.

6. `src/screens/create_subvol.rs:443` — **String concatenation in format argument**. `format_bytes(fs.free_bytes) + " free"` allocates an intermediate String. Use `format!("{} free", format_bytes(fs.free_bytes))` or nest the format directly.

7. `src/app.rs:23` — **Stale `#[allow(dead_code)]` on `AppState`**. The comment says "Fields used in Phase 2+ screens" but all fields are now actively used across Phases 1-3. Remove unless specific fields are still unused.

---

## Positive Observations

- TEA pattern is followed correctly throughout: all three screen modules expose pure `render(&AppState, &mut Frame, Rect)` and `handle_key(&AppState, KeyEvent) -> Option<Message>` functions. No screen mutates state directly.
- `parse_size` is well-designed with comprehensive validation: handles whitespace, empty input, negative values, overflow, and all common size suffixes. The test suite of 30 cases is thorough.
- Wizard step progression is clean and linear. Each `WizardBack` step maps to exactly one predecessor. Validation is centralized in the `WizardNext` handler, not duplicated in render or `handle_key`.
- The `format_limit_bytes` function correctly uses bit-shift constants and the largest-unit-first approach to produce clean round-trip strings.
- Error handling is consistent: every validation failure sets `state.create_wizard.error` or `state.error_message` and returns `Command::None`.
- The RemoveSubvolume confirmation dialog is well-structured with clear destructive-action warnings and explicit Enter/Y vs Esc/N bindings.
- Test coverage is excellent: 94 new tests covering all message handlers, key bindings, validation branches, edge cases (empty filesystems, unknown UUIDs, saturating arithmetic).
- All tests are synchronous and pure — no mocks, no I/O, no shared state. Test helpers are clean and minimal.

---

## Quality Scorecard

| Dimension | Score | Notes |
|-----------|-------|-------|
| Readability | 4/5 | Clear structure, good names; status/help bar duplication slightly harms scan-ability |
| Robustness | 3/5 | One unreachable confirmation flow (Critical); empty-PathBuf fallback dispatches bad commands |
| Testability | 5/5 | Pure functions throughout; 94 focused tests with no setup complexity |
| Maintainability | 3/5 | Quadrupled render_status_bar; stale dead_code suppressions; will worsen with Phase 4-5 |
| Performance | 4/5 | Unnecessary full-struct clones on every keystroke; otherwise fine for UI event frequency |

---

## Conclusion

**Requires rework**

One critical issue must be resolved before merge:

1. The `SetQuotaBelowUsage` confirmation flow is unreachable — a user can never actually confirm a below-usage quota change because the ChangeQuota screen has no path to emit `Confirm(true)` (Critical #1).

Additionally, the empty-PathBuf fallback (Major #1) should be fixed to avoid dispatching privilege-escalated commands with known-bad arguments, and the render helper duplication (Major #3) should be addressed before it compounds in Phase 4-5.

Re-review required after fixes.
