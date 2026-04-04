# /dev Status — btrfs-mgr

## Task
Interactive TUI application for managing btrfs subvolumes with quotas on a multi-SSD Linux desktop.

## State

| Field | Value |
|---|---|
| investigation_report | doc/01_investigation_report.md |
| investigation_confidence | 8 |
| architecture_design | doc/02_architecture_design.md |
| architecture_confidence | 8 |
| arch_review_triggered | true |
| arch_review_result | Approved with conditions |
| impl_phase_count | 5 |
| code_review | doc/06_phase_1_code_review.md |
| code_review_conclusion | Approved with conditions → fixes applied |
| feature_doc | null |
| commit_prepared | false |

## Arch Review Conditions (must be addressed in implementation)

1. Input validation on InternalOp fields (subvol names, mount paths, UUIDs) — Phase 2
2. Bounded mpsc channel (capacity 64), try_send for scrub polls — DONE (Phase 1)
3. SIGINT handling during sudo (mask in parent or new process group for child) — Phase 2

## Phase Log

| NN | Phase | Status | Confidence | Artifact |
|---|---|---|---|---|
| 01 | Investigation | Complete | 8/10 | doc/01_investigation_report.md |
| 02 | Architecture | Complete | 8/10 | doc/02_architecture_design.md |
| 03 | Arch Review | Complete | Approved w/ conditions | doc/03_architecture_review.md |
| 04 | Phase 1 Implementation | Complete | 9/10 | doc/04_phase_1_implementation_report.md |
| 05 | Phase 1 Testing | Complete | 114 tests pass | doc/05_phase_1_testing_report.md |
| 06 | Phase 1 Code Review | Complete → fixes applied | Approved | doc/06_phase_1_code_review.md |

## Code Review Fixes Applied (Phase 1)

- **Critical #1 FIXED**: Removed infinite recursion in `dashboard::handle_key` — navigation now returns `Message::Navigate(NavDirection)` instead of `Message::KeyPress`
- **Major #1 FIXED**: 'q' no longer dead code in dashboard — removed from `handle_key`, handled as global key in `update()` (quit on Dashboard, GoBack on other screens)
- **Major #2 FIXED**: Navigation keys removed from main.rs event loop bypass — all keys flow through TEA `Message → update() → Command` pattern, multi-screen ready
- **Major #3 FIXED**: `&PathBuf` → `&Path` in all btrfs/mod.rs function signatures
- **Major #4 FIXED**: Clarified bounded channel `send().await` semantics in comment
- **Clippy fix**: Moved `run_fs_df` before test module (items_after_test_module)
