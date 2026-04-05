# Feature: Privilege Gate and fstab Editor

**Date**: 2026-04-05
**Crates affected**: `btrfs-mgr`
**References**: [Architecture Design](./02_architecture_design.md) | [Implementation Report](./08_phase_2_implementation_report.md)

---

## Overview

Phase 2 wires all write operations (quota changes, subvolume creation/removal, snapshots, scrub) through a privilege escalation mechanism called `PrivilegeGate`. Because btrfs mutations require root, the TUI process re-executes itself under `sudo` for each operation, communicating via JSON on stdin/stdout. A companion `FstabEditor` handles safe, atomic modifications to `/etc/fstab` inside the root child.

## Background / Why

The investigation report established that all read operations (mountinfo, sysfs qgroups, statvfs) can run without root, but btrfs write operations — `subvolume create/delete`, `qgroup limit`, `scrub start`, and any `mount` or `fstab` change — require EUID 0.

Two escalation strategies were considered: running the entire TUI as root (poor UX, dangerous), or escalating only for specific operations. The architecture chose the narrower approach: the TUI stays unprivileged; a root child process performs exactly one operation and exits. This shrinks the root attack surface to a fixed, validated set of `InternalOp` variants.

The re-exec approach (calling `sudo btrfs-mgr --internal-op=...`) was chosen over `sudo btrfs ...` subcommands because it keeps all validation and fstab logic in the same binary and avoids shelling out to multiple unrelated programs as root.

The fstab crate available on crates.io (`cholcombe973/fstab`) was rejected: it is minimally maintained (last meaningful commit 2017) and its write-back behavior is undocumented. A bespoke parser and atomic-write implementation in `src/fstab.rs` is safer for a safety-critical operation.

## How It Works

### Privilege escalation lifecycle

When `BtrfsRunner::execute()` receives a privileged `Command` variant, it calls `spawn_privileged()`, which spawns a Tokio task. Inside that task, if the process is not already root, `PrivilegeGate::run_privileged()` takes over:

1. `TerminalGuard::suspend()` disables crossterm raw mode and sends `LeaveAlternateScreen`. This returns the terminal to the user so the sudo password prompt is readable.
2. A child process is spawned: `sudo btrfs-mgr --internal-op=<json> --internal-fstab=<json>`. The operation is serialized as JSON and passed as a single argument; the fstab path is passed separately so the child honors `BTRFS_MGR_FSTAB_PATH`. The child is placed in a new process group (`process_group(0)`) so that Ctrl+C during the password prompt reaches the sudo child without killing the parent TUI.
3. The parent awaits the child's exit, then calls `TerminalGuard::resume()` to re-enter the alternate screen and re-enable raw mode. The `Drop` implementation on `TerminalGuard` is a safety net: if `run_privileged` returns early or panics between suspend and resume, the terminal is still restored.
4. The child's stdout is read and parsed as `OpResult` JSON. This struct carries `success`, `message`, and an optional `data` string (e.g. the snapshot name created).

On the child side, `main()` detects `--internal-op` before any TUI initialization (before ratatui init, before color-eyre's terminal hooks). It calls `handle_internal_op()`, which deserializes the `InternalOp`, validates all fields, runs `execute_op()`, prints the `OpResult` JSON to stdout, and calls `process::exit()`.

**Diagram — privilege escalation data flow:**

![Privilege escalation data flow](/tmp/phase2_privilege.svg)

### Input validation

`InternalOp::validate()` runs before any system call inside `execute_op()`. Three validators are applied depending on the operation:

- `validate_mount_path` — rejects non-absolute paths and paths containing NUL bytes.
- `validate_subvol_name` — rejects names containing `/`, `..`, NUL, or other shell metacharacters that could be used for injection.
- `validate_uuid` — allows only hex characters and hyphens.

All subprocess arguments are passed via `tokio::process::Command::arg()` — never interpolated into a shell string — so even a validation bypass could not produce shell injection.

### CreateSubvolume and the rollback stack

`CreateSubvolume` is the only multi-step operation. It must: mount the btrfs toplevel (subvolid=5) at a temporary path, create the subvolume, optionally set a qgroup limit, unmount the toplevel, add a fstab entry, mount at the final path, and chown the mount point to the invoking user. Any of these steps can fail.

Each successful step pushes a `RollbackAction` onto a `Vec`. On failure, `execute_rollback()` pops and executes those actions in reverse order (LIFO), best-effort. The rollback actions are `Unmount`, `RemoveDir`, `DeleteSubvolume`, `DeleteSubvolRemount` (for the case where the toplevel was already unmounted when the subvolume needs to be removed), and `UndoFstabEntry`.

**Diagram — CreateSubvolume steps and rollback:**

![CreateSubvolume steps and rollback stack](/tmp/phase2_create_subvol.svg)

### FstabEditor atomic write

`FstabEditor` loads `/etc/fstab` into a `Vec<FstabLine>` (each line is `Entry`, `Comment`, or `Blank`). Mutations happen in memory. `save()` writes to `<path>.new.<pid>` in the same directory as fstab (guaranteed same filesystem, no `EXDEV` on `rename()`), then renames it over the original. The original is untouched if the write fails.

`comment_out()` replaces an `Entry` with a `Comment` prefixed `#REMOVED# `, preserving the original field text. This is a soft remove: the line is still present for human inspection and can be re-enabled manually.

`backup()` copies the current fstab to `<path>.bak.<unix_timestamp>` before any modification.

## Key Components

| Component | Location | Purpose |
|-----------|----------|---------|
| `PrivilegeGate` | `src/privilege.rs` | Static struct; entry point for all privilege escalation. Holds no state. |
| `InternalOp` | `src/privilege.rs` | Serde-serializable enum of all root operations. Passed as JSON in `--internal-op` argument to the sudo child. |
| `OpResult` | `src/privilege.rs` | JSON-serializable result returned by the child on stdout: `success`, `message`, optional `data`. |
| `TerminalGuard` | `src/privilege.rs` | RAII struct. `suspend()` disables raw mode; `resume()` re-enables. `Drop` restores the terminal on panic. |
| `RollbackAction` | `src/privilege.rs` | Enum of undo steps pushed during `CreateSubvolume`. Executed LIFO by `execute_rollback()`. |
| `FstabEditor` | `src/fstab.rs` | Parses fstab into `Vec<FstabLine>`, supports `add_entry`, `comment_out`, and atomic `save` via rename. |
| `FstabLine` | `src/fstab.rs` | Discriminated union: `Entry(FstabEntry)`, `Comment(String)`, or `Blank`. Preserves comments and blank lines across a round-trip. |
| `FstabEntry` | `src/fstab.rs` | Six-field parsed data line: `device`, `mount_point`, `fs_type`, `options`, `dump`, `pass`. |
| `BtrfsRunner::spawn_privileged` | `src/btrfs/mod.rs` | Generic helper that runs `PrivilegeGate::run_privileged` (or `execute_op` when already root) and maps the `OpResult` to a `Message` using a caller-supplied closure. |
| `--internal-op` detection | `src/main.rs` | The first check in `main()`, before any TUI initialization. Calls `handle_internal_op()` which never returns. |

## Configuration

No new configuration fields were added in Phase 2. The existing `fstab_path` field in `AppConfig` (env: `BTRFS_MGR_FSTAB_PATH`, default: `/etc/fstab`) is now actively used: it is passed to the sudo child via `--internal-fstab=<json>` so the child writes to the same path the user configured.

## Operational Notes

**Terminal state on interrupt.** If the user presses Ctrl+C while the sudo password prompt is visible, the signal is delivered to the sudo child (which is in a separate process group). The parent TUI process is not killed. `TerminalGuard::resume()` still runs after the child exits, restoring the TUI. The operation is reported as failed via `PrivilegeError::AuthFailed`.

**Running the entire app as root.** `spawn_privileged` checks `PrivilegeGate::is_root()` before attempting sudo. If the app is started as root (e.g. in a recovery shell), `execute_op` is called directly in the spawned Tokio task without going through sudo or touching the terminal state.

**Sudo stdin.** The child inherits the parent's stdin. If stdin is redirected (e.g. in a CI script), sudo cannot prompt for a password and will fail. This is expected and consistent with how sudo works in non-interactive environments.

**fstab backup files.** Each `CreateSubvolume` or `RemoveSubvolume` call creates a timestamped backup at `/etc/fstab.bak.<unix_timestamp>`. These are not cleaned up automatically. On a busy system, old backups should be pruned periodically.

**Observability.** Rollback failures are printed to stderr of the sudo child process, which inherits the parent's stderr. In normal TUI operation these messages appear on the terminal briefly during the suspend window and may scroll off. If a rollback step fails silently in the field, the user may need to inspect the filesystem manually.

## Known Limitations

**`detect_raw_format` is a stub.** The fstab format detector always falls back to a single tab as the field separator. If an existing fstab uses spaces or aligned columns, newly added entries will use tabs and break visual alignment. Fixing this requires storing the original raw line for each `FstabEntry` — deferred to Phase 3.

**`model.rs` has a duplicate `FstabEntry`.** `src/model.rs` defines its own `FstabEntry` (with `raw_line` and `is_commented` fields) that is not used by `FstabEditor`. The canonical type is `fstab::FstabEntry`. Phase 3 should consolidate to one type once the operation screens import fstab types directly.

**`CreateSubvolume` rollback is not integration-tested.** The 7-step sequence and its 5 rollback actions have been verified by code review but not exercised against a real btrfs filesystem in CI. The `DeleteSubvolRemount` rollback path (which re-mounts the toplevel to delete a subvolume after the original toplevel mount was already torn down) is the most complex and least-tested path.

**No `SudoNotFound` detection.** `PrivilegeError::SudoNotFound` is defined but the code does not check whether `sudo` is installed before spawning. A missing sudo binary surfaces as an `io::Error`. Detection is deferred to Phase 3.
