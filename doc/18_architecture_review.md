# Architecture Review: Two-Step Subvolume Lifecycle

**Date**: 2026-04-05
**Phase**: Architecture Review
**Author**: sceptic
**Status**: Complete
**References**: [Architecture Design](./17_architecture_design.md)

---

## Critical Issues (must resolve before implementation)

### 1. Purge fails when all subvolumes on a filesystem are unmounted

**Component**: `PurgeSubvolume { any_mount_point }` / `execute_purge_subvol()`
**Problem**: The purge command `btrfs subvolume delete --subvolid <id> <any_mount_point>` requires a live mount point on the same filesystem. The `any_mount_point` comes from `Filesystem::any_mount_point`, which is derived from `device_mounts[0].mount_point` in `load_all_data()` (line 282 of `btrfs/mod.rs`). If the user unmounts all subvolumes on a filesystem using the `d` key, the next `load_all_data()` refresh will skip the entire filesystem (the `if device_mounts.is_empty() { continue; }` guard at line 277). The filesystem and its unmounted subvolumes disappear from the dashboard entirely, making purge unreachable.

Even before a refresh, if the user unmounts the subvolume whose mount path was stored as `any_mount_point`, the stale path will cause the purge command to fail.

**Evidence**: `btrfs/mod.rs` lines 276-278 skip filesystems with no mounted subvolumes. The architecture design Section "Data Flow Diagram" acknowledges the conditional `btrfs subvol list` call but does not address the case where `device_mounts` is empty yet unmounted subvolumes exist. The investigation report Finding 4 notes: "In practice for the target use case (always at least one mounted subvolume per filesystem), this is not a problem." This is an assumption, not a guarantee.

**Impact**: User unmounts all subvolumes via the app, then cannot purge any of them. The filesystem vanishes from the dashboard. Data is not lost, but the app becomes unable to manage the filesystem until the user manually mounts something outside the app.

**Recommendation**: The design must explicitly document this limitation and either (a) prevent unmounting the last mounted subvolume on a filesystem (show error: "Cannot unmount the last mounted subvolume -- purge or mount another first"), or (b) when running as root, use `btrfs subvol list` output + lsblk UUID to synthesize `Filesystem` entries even for fully-unmounted filesystems by temporarily mounting the toplevel. Option (a) is simpler and sufficient.

### 2. `InternalOp` rename breaks cross-version wire compatibility during rolling upgrades

**Component**: `InternalOp::RemoveSubvolume` -> `InternalOp::UnmountSubvolume` rename (Phase 2)
**Problem**: `InternalOp` derives `Serialize, Deserialize` without `#[serde(tag = ...)]` or `#[serde(rename = ...)]` attributes (confirmed: no serde attributes on the enum). Serde's default externally-tagged representation uses the variant name as the JSON key. When `RemoveSubvolume` is renamed to `UnmountSubvolume`, the JSON wire format changes from `{"RemoveSubvolume": {...}}` to `{"UnmountSubvolume": {...}}`.

The `run_privileged()` flow (line 385-437 of `privilege.rs`) serializes the `InternalOp` in the parent process and deserializes it in a child process spawned via `sudo btrfs-mgr --internal-op=<json>`. If a user runs the old binary as the TUI but the `sudo` path resolves to a new binary (or vice versa -- e.g., during a package upgrade), the child will fail to deserialize the parent's JSON.

**Evidence**: The architecture design states (Section "Serialization"): "The new variants will automatically participate in serde via the existing derive." This is correct for new variants but ignores the rename of an existing variant. The design also states (Decision #5): "Safe. Screen is not serialized." -- this is true for `Screen`, but the review did not address `InternalOp` serialization.

**Impact**: During any scenario where the parent and child binaries are different versions (partial upgrade, development builds, cached sudo binary), the unmount operation silently fails with a serde parse error. The `OpResult` will report the error, so it is not truly silent, but it is confusing and avoidable.

**Recommendation**: Add `#[serde(rename = "RemoveSubvolume")]` to the renamed `InternalOp::UnmountSubvolume` variant to preserve wire compatibility. This is a one-line fix. Alternatively, keep the variant name as `RemoveSubvolume` in `InternalOp` only (separating internal naming from wire format), but the `serde(rename)` approach is cleaner.

---

## Warnings (should resolve before implementation)

### 1. TOCTOU race between dashboard state and privileged operation execution

**Component**: All three operations (unmount, mount, purge)
**Problem**: The dashboard refreshes subvolume state asynchronously. Between the user pressing `d`/`m`/`p` and the privileged operation executing, the subvolume's mount state may have changed (e.g., another admin unmounted it, or an external `mount -a` ran). The design does not validate current state before executing the operation.

- Unmount on an already-unmounted subvolume: `umount` fails (acceptable -- error propagates).
- Mount on an already-mounted subvolume: `mount` might fail or double-mount (kernel may reject, or fstab entry gets uncommented for a path already active).
- Purge on a now-mounted subvolume: `btrfs subvolume delete` will fail because the kernel refuses to delete a mounted subvolume (safe).

**Risk**: The mount case is the most concerning: if the subvolume was externally mounted between the user pressing `m` and `execute_mount_subvol()` running, `uncomment_entry()` or `add_entry()` modifies fstab, then `mount` either fails (leaving fstab in an inconsistent state with an uncommented entry for something already mounted at a different path) or succeeds with a double-mount.

**Recommendation**: In `execute_mount_subvol()`, check if the subvolume is already mounted (read `/proc/self/mountinfo` and check for the subvolid) before modifying fstab. If already mounted, return success with a note. This follows the existing defensive pattern in `execute_create_subvolume()`.

### 2. `merge_subvolumes_with_list()` join key normalization is underspecified

**Component**: `merge_subvolumes_with_list()` in `btrfs/mod.rs`
**Problem**: The design states the join key between mountinfo and `btrfs subvol list` is the subvolume path, normalized by stripping the leading `/` from mountinfo's `subvol_path`. But the investigation report (Finding 2) shows mountinfo produces `/@dev` and `btrfs subvol list` produces `@dev`. Stripping the leading `/` from `/@dev` gives `@dev` -- this works for simple cases. But:

- Nested subvolumes (e.g., mountinfo `/@data/snapshots/snap1` vs subvol list `@data/snapshots/snap1`) -- works.
- Toplevel subvol (mountinfo subvol_path `/ ` or empty vs subvol list path `<FS_TREE>` or absent) -- will not match. The design's "Out-of-Scope" section defers toplevel, but the merge function needs to explicitly handle it to avoid creating a duplicate entry.
- Subvolume paths with spaces: `btrfs subvol list` puts `path` at the end of the line, so the parser takes "rest of line" -- correct. But mountinfo encodes spaces as `\040` (octal escape). The join will fail for subvolumes with spaces in their names unless the normalization decodes octal escapes.

**Risk**: Subvolumes with spaces in names appear as both mounted and unmounted simultaneously (duplicate entries in the dashboard). Toplevel subvol (id=5) mounted directly appears as both a mounted entry from mountinfo and an unmounted entry from `btrfs subvol list`.

**Recommendation**: (a) Document that subvolume names with spaces are not supported (or decode `\040` from mountinfo). (b) Filter out id=5 from `btrfs subvol list` results before merging (it represents the filesystem root, not a user subvolume). (c) Add test cases for these edge cases in Phase 1.

### 3. Mount operation rollback is incomplete on fstab write failure

**Component**: `execute_mount_subvol()` Phase 4
**Problem**: The design describes a rollback sequence for the mount operation: "On any failure after fstab edit: rollback (re-comment the entry, rmdir if created)." But the `uncomment_entry()` operation modifies the in-memory fstab representation. If `editor.save()` succeeds but `mount` subsequently fails, the rollback must re-comment the entry in fstab. This means loading fstab again, finding the entry, and commenting it out -- essentially calling `comment_out()` on the restored entry. The design does not specify whether rollback re-loads fstab or reuses the in-memory editor.

Additionally, if `uncomment_entry()` + `save()` succeed but the `mkdir -p` or `mount` fails, and then the rollback `comment_out()` also fails (disk full, permissions), the fstab is left in an inconsistent state with an active entry for a non-mounted path.

**Risk**: Failed mount leaves an uncommented fstab entry pointing to a non-functional mount point. On next reboot, `mount -a` will fail for that entry, potentially blocking boot.

**Recommendation**: Follow the `execute_create_subvolume()` pattern exactly: use `RollbackAction` enum with a variant like `CommentOutFstab { mount_point }`. The rollback handler should re-load fstab and comment out the entry. Document that fstab rollback failure is logged but non-fatal (same as the existing chown warning pattern).

### 4. `find_commented_by_subvol_name()` may match the wrong entry

**Component**: `FstabEditor::find_commented_by_subvol_name()` in `fstab.rs`
**Problem**: The method searches for `#REMOVED#` comments containing `subvol=<name>` or `subvol=/<name>`. If a user has multiple filesystems with identically-named subvolumes (e.g., both SSDs have a `@home` subvolume), the method returns the first match. The pre-filled mount point could be from the wrong filesystem's subvolume.

**Risk**: User sees a pre-filled mount point that belongs to a different filesystem's `@home`. If they accept without checking, the mount operation would either fail (UUID mismatch in fstab entry) or succeed but point to the wrong filesystem. Since the fstab entry includes `UUID=<fs_uuid>`, the `mount` command would likely fail -- low severity but confusing UX.

**Recommendation**: Add `fs_uuid` as a parameter to `find_commented_by_subvol_name()` and match on both the subvol name in the options and the `UUID=` device field. This is a small change that eliminates the ambiguity.

### 5. No protection against purging the last subvolume on a filesystem

**Component**: `PurgeSubvolume` / purge screen
**Problem**: If a user purges all subvolumes on a filesystem, the filesystem still exists but has no subvolumes. This is a valid btrfs state but means the filesystem is effectively empty and unusable without creating a new subvolume (which requires a toplevel mount). The app currently cannot create subvolumes without at least one existing mount point.

**Risk**: User purges all subvolumes, rendering the filesystem unmanageable by the app. Unlike the "unmount all" scenario (Critical Issue 1), this is data-destructive -- the purged data is gone.

**Recommendation**: Show a stronger warning when the subvolume being purged is the last one on the filesystem. Consider blocking it with an explanation, or at minimum make the warning text in the purge screen explicitly state "This is the last subvolume on this filesystem. Purging it will make the filesystem empty."

---

## Suggestions (consider)

1. **Use `subvol_id` as the merge join key instead of path**: The mountinfo `subvolid=<N>` and `btrfs subvol list` `ID <N>` are both numeric and unambiguous. Path-based joining has the normalization issues described in Warning 2. A numeric join on `id` is simpler and more robust. Both sources provide the subvolume ID.

2. **Add a `Message::SetError(String)` variant**: The design notes (Phase 3, dashboard `e` key guard) that there is no clean way to set an error message from `handle_key()`. Adding `Message::SetError(String)` as a general-purpose variant avoids the workaround discussion in the design and is reusable across all screens.

3. **Consider `#[serde(tag = "op")]` for `InternalOp`**: Internally-tagged enums produce cleaner JSON (`{"op": "PurgeSubvolume", "subvol_id": 256, ...}` instead of `{"PurgeSubvolume": {"subvol_id": 256, ...}}`). This also future-proofs against variant rename issues like Critical Issue 2.

4. **Validate `subvol_id > 5` in `PurgeSubvolume`**: The toplevel subvolume (id=5) must never be purged. The design mentions `subvol_id > 0` validation but id=5 is the filesystem root. Deleting it would destroy the filesystem. Add `subvol_id > 5` (or `subvol_id >= 256`, since user subvolumes start at 256).

5. **Status column terminal compatibility**: Decision #7 scores 7/10 for unicode dots. Consider having a `--ascii` flag or detecting `$TERM` to fall back to `*`/`-` for terminals without unicode support. Low priority since BMP characters are widely supported.

---

## Strengths

- **Model reuse is excellent**: The `Subvolume` struct already has `is_mounted`, `mount_point: Option<PathBuf>`, and `id` -- no model changes needed. This avoids migration risk entirely.

- **Existing `execute_remove_subvolume()` already implements the correct unmount behavior**: The investigation correctly identified that the current code does not call `btrfs subvolume delete` despite its name. The rename is a semantic correction, not a behavior change. This significantly reduces risk for the `d` key path.

- **Purge via `--subvolid` avoids toplevel mount complexity**: This is the right call. The alternative (temporary toplevel mount + path-based delete) would require rollback logic similar to `execute_create_subvolume()` -- the `--subvolid` approach eliminates ~30 lines of complexity.

- **FstabEditor is well-designed for extension**: The `comment_out()` / future `uncomment_entry()` symmetry is clean. The `#REMOVED#` prefix as a shared constant is a good coupling-reduction move.

- **Single-crate architecture avoids dependency direction issues**: No cross-crate concerns, no DAL boundary violations to worry about. The single-crate TUI model is appropriate for this project size.

- **Phase 1 and Phase 2 are genuinely parallelizable**: They touch different code paths with no data dependency. The 4-phase plan is well-structured.

---

## Conclusion

**Approved with conditions**

The design is fundamentally sound and extends existing patterns cleanly. The two critical issues must be resolved before implementation begins:

1. **Add a guard preventing unmount of the last mounted subvolume on a filesystem** (or document an alternative approach that ensures purge remains reachable). This is a one-line check in the unmount screen's `ChangeScreen` handler.

2. **Add `#[serde(rename = "RemoveSubvolume")]` to `InternalOp::UnmountSubvolume`** to preserve JSON wire compatibility. This is a one-line annotation.

Both conditions are verifiable: condition 1 can be verified by attempting to unmount the sole mounted subvolume in a test; condition 2 can be verified by a unit test that serializes `InternalOp::UnmountSubvolume` and asserts the JSON contains `"RemoveSubvolume"`.
