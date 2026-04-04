# Architecture Review: btrfs-mgr TUI Application

**Date**: 2026-04-04
**Phase**: Architecture Review
**Author**: sceptic
**Status**: Complete
**References**: [Architecture Design](./02_architecture_design.md)

---

## Critical Issues (must resolve before implementation)

### 1. Command injection via subvolume names and mount paths in InternalOp

**Component**: `PrivilegeGate`, `InternalOp` (privilege.rs)
**Problem**: The `InternalOp` enum is serialized as JSON and passed via `--internal-op=<json>` to a sudo-elevated child process. The child process then uses fields like `name`, `mount_point`, `snapshot_name`, and `subvol_name` to construct btrfs CLI commands and filesystem paths. None of these fields have documented validation constraints. A subvolume name containing shell metacharacters, path traversal sequences (`../`), or embedded newlines could:
- Escape the intended directory when used in `btrfs subvolume create /tmp/xxx/<name>`
- Inject arguments if command construction uses string interpolation rather than `Command::arg()`
- Write fstab entries with malformed mount points that cause boot failures

**Evidence**: The `InternalOp::CreateSubvolume` variant accepts a raw `String` for `name` and a raw `PathBuf` for `mount_point`. The design specifies no validation at the `InternalOp` deserialization boundary. The `FstabEditor::add_entry()` accepts an `FstabEntry` with a raw `String` for `mount_point` -- no path canonicalization or character validation.

**Impact**: A malformed input (either from a bug in the TUI or a crafted `--internal-op` payload) running as root could write arbitrary paths into fstab or create subvolumes in unintended locations. Since `--internal-op` is a CLI flag, any local user who can run `sudo btrfs-mgr` can pass arbitrary JSON.

**Recommendation**:
1. Validate all `InternalOp` fields immediately after deserialization in `handle_internal_op()`: subvolume names must match `^@?[a-zA-Z0-9_.-]+$`, mount points must be absolute paths with no `..` components, `fs_uuid` must match UUID format.
2. Always use `tokio::process::Command::arg()` (not shell interpolation) for all subprocess calls -- state this as an invariant in the design.
3. Document these validation rules as preconditions on `InternalOp`.

### 2. Unbounded mpsc channel is an uncontrolled growth vector

**Component**: `BtrfsRunner`, Communication Patterns table (btrfs/mod.rs, app.rs)
**Problem**: The design specifies `mpsc::UnboundedSender<Message>` for command results. The rationale is "multiple concurrent tasks can complete independently." However, an unbounded channel means if the event loop stalls (e.g., during a blocking terminal suspend/resume for sudo), all completed tasks queue without limit. More critically, if a scrub poll fires every 2 seconds and results are not consumed (because the user is in a sudo password prompt with the terminal suspended), messages accumulate.

**Evidence**: Communication Patterns table: "`mpsc::UnboundedSender<CommandResult>` -- Multiple concurrent tasks can complete independently." Key Metrics: "N = 1-3 concurrent" tasks. But scrub polling is an interval timer that keeps producing regardless of consumption.

**Impact**: Under normal operation with <20 subvolumes this is unlikely to cause OOM. However, if a sudo prompt hangs for minutes (user walks away), scrub poll messages accumulate. More importantly, unbounded channels are a design smell that masks backpressure bugs.

**Recommendation**: Use a bounded channel with capacity 64 (generous for this use case). Scrub polling should skip sending if the channel is full (try_send), since stale scrub status is harmless -- the next poll will have fresher data. This is a one-line change in the design but prevents an entire class of bugs.

### 3. Terminal state not restored if sudo child process is killed or user sends SIGINT

**Component**: `PrivilegeGate::run_privileged()` (privilege.rs), High-Risk Components table
**Problem**: The design says "Always wrap in a guard: `disable_raw_mode` + `LeaveAlternateScreen` before spawn; `enable_raw_mode` + `EnterAlternateScreen` in a finally/drop block." This is necessary but insufficient. The specific failure mode: user presses Ctrl+C during the sudo password prompt. This sends SIGINT to the foreground process group, which includes both the parent (btrfs-mgr) and the child (sudo). The parent's default SIGINT handler will terminate it before the drop guard runs, leaving the terminal in normal mode but with the TUI's alternate screen content lost and no cleanup.

**Evidence**: High-Risk Components table: "Terminal state management during sudo re-exec -- High severity." The mitigation mentions a guard but does not address signal handling.

**Impact**: User presses Ctrl+C during sudo prompt, terminal is left in an inconsistent state. Not data-corrupting, but the user sees garbled output and must `reset` their terminal. This will happen frequently in practice since Ctrl+C is the natural way to cancel a sudo prompt.

**Recommendation**: Install a SIGINT handler (or mask SIGINT in the parent) before spawning the sudo child. After the child exits (including via signal), restore the handler. Alternatively, spawn the sudo child in a new process group so SIGINT from the terminal only reaches the child. Document whichever approach is chosen.

---

## Warnings (should resolve before implementation)

### 1. `compression_ratio` uses f64 in CompStats

**Component**: `CompStats` (model.rs, line 206)
**Problem**: The `compression_ratio: f64` field represents a ratio derived from disk usage / uncompressed size. While this is not a financial value (so the usual Decimal argument is weaker), f64 division can produce NaN or Infinity when uncompressed size is zero (empty subvolume, compsize error). The design does not document handling of these degenerate cases.

**Risk**: A NaN or Infinity value reaches the TUI rendering code and produces garbage output (e.g., "NaN%" or "inf%") in the compression stats screen.

**Recommendation**: Either guard the division at parse time (return 0.0 or 1.0 when uncompressed is zero) or use `Option<f64>` with `None` for degenerate cases. Document the invariant.

### 2. Errors converted to String at module boundary loses recoverability

**Component**: Cross-Cutting Concerns: Error Propagation (line 832)
**Problem**: All errors are converted to `String` at the module boundary. The design states "no call site needs variant matching." This is mostly true but consider: `PrivilegeError::AuthFailed` (user cancelled sudo) should navigate back to the previous screen without showing a scary error message. `PrivilegeError::SudoNotFound` should show a different message than `PrivilegeError::OpFailed`. When both become `String`, the `update()` function cannot distinguish them.

Decision confidence: 7/10 (item 13).

**Risk**: The TUI shows "Failed: sudo authentication failed" when the user intentionally pressed Ctrl+C on the sudo prompt. This is poor UX -- it should silently return to the previous screen. With String errors, the only way to distinguish is string matching, which is fragile.

**Recommendation**: For `PrivilegeGate` results specifically, use an enum with at least `Cancelled`, `Failed(String)` variants at the Message level. Other modules (btrfs parsers, fstab) can remain as String.

### 3. fstab sibling format detection edge cases

**Component**: `FstabEditor::detect_format()` (fstab.rs), Decision #7 (score 7/10)
**Problem**: The design says "Detect and match sibling entries on the same filesystem (indentation, option order)." What happens when: (a) there are no existing entries for this UUID (new filesystem, first subvolume), (b) existing entries use inconsistent formatting, (c) the fstab uses non-standard separators or comments between fields?

**Risk**: Format detection produces incorrect output for edge cases, writing a malformed fstab line that causes mount failure at boot. While `nofail` prevents boot failure, the subvolume won't mount.

**Recommendation**: Define a canonical fallback format (tab-separated, standard option order) used when no siblings exist or when sibling formats are inconsistent. Document this as the default and only attempt sibling matching when exactly one format is detected.

### 4. No concurrent operation guard

**Component**: `BtrfsRunner::execute()`, `PrivilegeGate::run_privileged()` (btrfs/mod.rs, privilege.rs)
**Problem**: Nothing in the design prevents the user from triggering two privileged operations simultaneously. For example: user starts a quota change, and while the sudo prompt is showing, the event loop processes a queued keypress that starts another operation. Or: user navigates to health screen and starts a scrub, then switches to snapshot screen and creates a snapshot -- both require sudo re-exec.

**Evidence**: `BtrfsRunner::execute()` has no guard. `run_privileged()` takes `&mut Terminal` which provides some compile-time protection (can't borrow mutably twice), but if two commands are dispatched in quick succession before the first `run_privileged` call, both could be queued.

**Risk**: Two sudo prompts appearing, or a second operation executing while a first is mid-rollback. In the worst case, two operations modify fstab concurrently.

**Recommendation**: Add an `operation_in_progress: bool` flag to `AppState`. The `update()` function should refuse to return privileged `Command` variants while this flag is set, showing a "please wait" message instead. Set it to true when dispatching a privileged command, clear it on result.

### 5. RollbackAction for CreateSubvolume does not handle fstab backup restore

**Component**: High-Risk Components table, rollback stack design (line 897)
**Problem**: The rollback actions listed are `Unmount(PathBuf)`, `RemoveDir(PathBuf)`, `UndoFstab(String)`, `UnmountToplevel(PathBuf)`. The `UndoFstab` action is vaguely defined. If the fstab was already saved (atomic rename completed) and a subsequent step fails (e.g., mount fails), what does `UndoFstab` do? Re-read the backup and restore it? Remove the line that was added? The design does not specify.

**Risk**: A failure after fstab write but before mount leaves a fstab entry pointing to an unmounted subvolume. With `nofail` this is not boot-breaking, but it's an inconsistent state that the user must manually clean up.

**Recommendation**: Define `UndoFstab` as "comment out the entry that was just added using `FstabEditor::comment_out()`." This is safe, idempotent, and reuses existing logic. The backup file remains as an additional safety net.

### 6. `QgroupEntry.max_referenced` is u64, but btrfs uses 0 or "none" for no limit

**Component**: `QgroupEntry` (btrfs/types.rs, line 519)
**Problem**: The serde struct has `max_referenced: u64`. In btrfs JSON output, when no quota limit is set, `max_referenced` is `0` (meaning "no limit", not "zero bytes"). The design's `QuotaInfo.max_referenced` is `Option<u64>`, which is the correct domain representation. But the mapping from `QgroupEntry.max_referenced == 0` to `QuotaInfo.max_referenced = None` is not documented anywhere.

**Risk**: If the mapping is forgotten during implementation, subvolumes without quota limits will show "0 bytes" instead of "no limit," which is alarming and incorrect.

**Recommendation**: Document the mapping explicitly: `QgroupEntry.max_referenced == 0 -> QuotaInfo.max_referenced = None`. Consider adding a `#[serde(deserialize_with = "...")]` annotation or a conversion method.

---

## Suggestions (consider)

1. **Scrub polling lifecycle**: The design says "tokio::time::interval that sends LoadScrubStatus periodically while a scrub is running" but does not specify how the interval is started and stopped. Consider making scrub polling a spawned task that is cancelled (via a `CancellationToken` or `JoinHandle::abort()`) when the health screen is exited or the scrub completes.

2. **`--internal-op` discoverability and safety**: Since `--internal-op` accepts JSON that drives root operations, consider adding a `--internal-op-version` field to the JSON payload. This lets the child process verify it was spawned by the same binary version, preventing mismatches after an upgrade where the parent is running an old version.

3. **`parse_size()` utility placement**: The human-readable size parsing function (`"500G" -> u64`) is mentioned in Phase 3 but has no module assignment. It logically belongs in a small `src/util.rs` or directly in `app.rs`. This is a pure function and an excellent unit test target -- worth calling out in the design.

4. **`AppState` screen-specific state**: `AppState` has fields like `quota_input`, `create_wizard`, `snapshot_list` that are only relevant for specific screens. As more screens are added, this struct grows. Consider grouping screen-specific state into an enum or nested structs to make it clear which fields are live on which screen.

5. **Startup version check error UX**: The design checks btrfs-progs version before `ratatui::init()`. If the version check fails, the error prints to stderr (correct). But if btrfs-progs is not installed at all, `Command::new("btrfs")` returns an io::Error that should produce a friendlier message than a raw IO error.

---

## Strengths

1. **TEA architecture is the right choice**: For a 7-screen TUI with modest state, the Elm Architecture provides clear unidirectional data flow. The `Message -> update() -> Command -> BtrfsRunner -> Message` loop is easy to reason about and debug.

2. **Privilege separation is well-designed**: Running the TUI as the user and only elevating for specific operations via sudo re-exec is the correct approach. The `InternalOp` / `OpResult` serialization boundary creates a clean privilege boundary.

3. **fstab atomic write via rename**: Writing to a temp file in `/etc/` and renaming avoids the EXDEV trap. The explicit callout that `/tmp/` would fail across filesystems shows careful thinking.

4. **Rollback stack for multi-step create**: The `Vec<RollbackAction>` pattern is simple, predictable, and testable. Each step's undo is defined at the step, not reconstructed after the fact.

5. **No unnecessary dependencies**: Rejecting the `fstab` crate (unmaintained), `clap` (3 flags), `tui-realm` (wrong abstraction level), and `nom`/`pest` (line-oriented parsing) shows disciplined dependency management.

6. **Configurable timeouts**: `cmd_timeout_secs`, `compsize_timeout_secs`, and `scrub_poll_secs` as configurable values prevents hard-to-debug timeout issues on slow systems.

7. **Explicit handling of text-only commands**: The design clearly identifies which btrfs commands have JSON output and which require text parsing, and chooses the appropriate strategy for each.

---

## Conclusion

**Approved with conditions**

The architecture is sound for a single-user TUI tool. The TEA pattern, privilege separation, and atomic fstab writes are well-chosen. However, the following conditions must be resolved before implementation begins:

1. **Input validation on InternalOp fields** (Critical #1): Define and document validation rules for subvolume names, mount paths, and UUIDs. Implement validation in `handle_internal_op()` before any field is used in a command or filesystem operation.

2. **Bounded mpsc channel** (Critical #2): Replace `mpsc::UnboundedSender` with a bounded channel (capacity 64). Use `try_send` for non-critical periodic messages (scrub polls).

3. **SIGINT handling during sudo** (Critical #3): Document the signal handling strategy for the sudo password prompt. Either mask SIGINT in the parent during the sudo spawn, or spawn the child in a new process group.

Each condition is verifiable in the implementation: #1 by the presence of a validation function, #2 by the channel type in the code, #3 by the signal handling code or process group setup.
