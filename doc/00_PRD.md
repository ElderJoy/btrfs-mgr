# btrfs-mgr — Product Requirements Document

## Overview

**btrfs-mgr** is an interactive terminal application for managing btrfs subvolumes with quotas on a multi-SSD Linux desktop. It provides a visual dashboard and guided operations, eliminating the need to remember `btrfs` CLI commands, fstab syntax, and qgroup IDs.

## Problem Statement

A desktop system with two SSDs uses btrfs subvolumes with squota (simple quotas) to organize data (dev, documents, media, ai, games) into quota-limited folders that share free space within each SSD's pool. Currently, managing these subvolumes requires:

- Multiple `btrfs` CLI commands with non-obvious arguments (`btrfs qgroup show -reF`, `btrfs qgroup limit 500G 0/256 /mnt`)
- Manually editing `/etc/fstab` with correct UUID, subvol name, and mount options
- Temporarily mounting top-level subvolumes for management operations
- Remembering qgroup IDs, subvolume IDs, and which filesystem a subvolume belongs to
- Using `compsize` separately for compression stats
- No single view across multiple btrfs filesystems

The user should be able to see all subvolumes, change quotas, create new subvolumes, and take snapshots through a single interactive interface.

## Target User

A single-user Linux desktop owner who manages their own storage. Not a sysadmin tool — optimized for one person's workflow on one machine. The user understands what subvolumes and quotas are but doesn't want to memorize btrfs CLI syntax.

## System Context

### Current Storage Layout

**SSD1 (Generic 2 TB):**
- btrfs filesystem labeled `data1` (~1.6 TB)
- Subvolume `@games` → `~/games` (quota: 1200 GB)

**SSD2 (Samsung 970 EVO Plus 2 TB):**
- btrfs filesystem labeled `data` (~1.6 TB)
- Subvolume `@dev` → `~/dev` (quota: 500 GB, zstd:3 compression)
- Subvolume `@documents` → `~/Documents` (quota: 300 GB, zstd:3 compression)
- Subvolume `@media` → `~/media` (quota: 500 GB, zstd:3 compression)
- Subvolume `@ai` → `~/ai` (quota: 500 GB, zstd:3 compression)

### Mount Convention

All subvolumes mount under `/home/user/` using these fstab options:
- `subvol=@name,defaults,noatime,discard=async,nofail`
- Plus `compress=zstd:3` for non-game data subvolumes

### Quota System

Uses btrfs simple quotas (squota, `btrfs quota enable -s`). Each subvolume has a qgroup (`0/<subvolid>`) with an optional `max_rfer` limit. Quotas are enforced by the kernel — writes fail with `EDQUOT` when the limit is reached.

## Functional Requirements

### FR-1: Dashboard View

The application opens to a dashboard showing all btrfs subvolumes across all SSDs.

**Information displayed per filesystem:**
- Filesystem label (e.g., `data`, `data1`)
- Physical disk model name
- Total pool size and free space

**Information displayed per subvolume:**
- Mount point path (shortened: `/home/user/dev` → `~/dev`)
- Current usage (in human-readable units: GB/TB)
- Quota limit (or "no limit" if unlimited)
- Usage percentage relative to quota
- Visual progress bar
- Compression status (on/off)

**Visual indicators:**
- Usage bar color: green (<60%), yellow (60-80%), red (>80%)
- Subvolumes without quota limits should be visually distinct (e.g., no bar, or different style)
- Currently selected subvolume should be highlighted

**Grouping:**
- Subvolumes grouped by filesystem (one section per SSD/btrfs pool)
- Filesystem sections show pool-level totals

### FR-2: Change Quota

The user selects a subvolume from the dashboard and changes its quota limit.

**Inputs:**
- New quota size (e.g., `600G`, `1.5T`) or "none" to remove the limit

**Behavior:**
- Show current usage and current limit before confirming
- Warn if new limit is smaller than current usage (data would exceed quota immediately)
- Apply the change immediately (`btrfs qgroup limit`)
- Refresh the dashboard to show updated values
- No confirmation dialog for non-destructive changes (increasing limit)
- Confirmation required only when setting a limit below current usage

### FR-3: Create Subvolume

The user creates a new quota-limited subvolume through a guided flow.

**Inputs collected (step by step):**
- Subvolume name (e.g., `projects`) — automatically prefixed with `@`
- Mount point path (e.g., `/home/user/projects`)
- Quota limit (e.g., `200G`) or "none"
- Target filesystem (if multiple btrfs pools exist — present a choice)
- Compression (yes/no — defaults to matching siblings on that filesystem)

**Operations performed:**
1. Validate: mount point doesn't already exist as a non-empty directory
2. Create mount point directory
3. Mount the top-level subvolume temporarily
4. Create the subvolume (`btrfs subvolume create`)
5. Set the quota limit
6. Unmount the top-level
7. Add an fstab entry (matching format and options of existing entries on that filesystem)
8. Mount the new subvolume
9. Set ownership to the user (`user:user`)
10. Refresh the dashboard

**Error handling:**
- If any step fails, undo all completed steps (unmount, remove fstab entry, remove directory)

### FR-4: Remove Subvolume

The user removes a subvolume from the active mounts. This is a **soft remove** — data is preserved on disk.

**Behavior:**
- Unmount the subvolume
- Comment out the fstab entry (prefix with `#REMOVED#`)
- Show confirmation message
- Do NOT delete the subvolume data from the btrfs filesystem

**Confirmation required:** Yes — show the subvolume name, mount point, and current usage before proceeding.

**Recovery:** The user can re-add the subvolume using FR-3 (create) with the same name — btrfs will find the existing subvolume.

### FR-5: Snapshots

#### FR-5a: Create Snapshot

The user selects a subvolume and creates a read-only snapshot.

**Behavior:**
- Snapshot name: `@<subvol>-snap-YYYYMMDD-HHMM` (auto-generated)
- Created as a sibling of the source subvolume (on the top-level)
- Read-only (`btrfs subvolume snapshot -r`)
- Show confirmation with snapshot name

#### FR-5b: List Snapshots

Show all snapshots across all filesystems.

**Information per snapshot:**
- Snapshot name
- Source subvolume
- Creation date
- Size (exclusive usage — space that would be freed if deleted)

#### FR-5c: Delete Snapshot

The user selects a snapshot and deletes it.

**Confirmation required:** Yes — show snapshot name and size.

### FR-6: Compression Statistics

Show per-subvolume compression stats.

**Information displayed:**
- Compression ratio (disk usage / uncompressed size)
- Disk usage vs uncompressed size
- Compression type (zstd, none)
- Whether compression is enabled for that subvolume

**Note:** Requires `compsize` tool. If not installed, show a message suggesting installation.

### FR-7: Filesystem Health

Show basic filesystem health information.

**Information displayed per filesystem:**
- Last scrub date and result
- Metadata usage (DUP profile)
- Device errors (if any)
- Generation number

**Action available:**
- Start a scrub (`btrfs scrub start`)

## Non-Functional Requirements

### NFR-1: Interactive TUI

The application uses a terminal user interface (not just printed output). The user navigates with keyboard:
- Arrow keys / j/k to select subvolumes
- Single-key shortcuts for operations (shown at the bottom)
- Escape to go back / cancel
- q to quit

### NFR-2: Privilege Escalation

- The dashboard (FR-1), compression stats (FR-6), and snapshot list (FR-5b) work without root
- Operations that modify state (FR-2, FR-3, FR-4, FR-5a, FR-5c, FR-7 scrub) require root
- When a root-requiring operation is invoked without root, the application should either:
  - Re-exec itself with `sudo` for just that operation, or
  - Show a message that root is required

### NFR-3: Safety

- Never delete subvolume data without explicit, separate confirmation
- Never modify fstab without creating a backup first (`/etc/fstab.bak.<timestamp>`)
- All mount/unmount operations use `nofail` to prevent boot issues
- If fstab modification fails, roll back and show the error
- Snapshot creation is always read-only

### NFR-4: Performance

- Dashboard should render in under 1 second
- Compression stats may take longer (compsize scans files) — show a progress indicator
- Scrub runs in the background — show status, don't block the UI

### NFR-5: Portability

- Works on any Linux system with btrfs-progs installed
- No hardcoded paths (discover mount points, UUIDs, and devices dynamically)
- No hardcoded username — detect from mount paths or environment
- Single static binary (Rust) — no runtime dependencies beyond btrfs-progs and optional compsize

### NFR-6: Error Messages

- All errors should be human-readable, not raw command output
- If a btrfs command fails, show what was attempted, what failed, and how to fix it
- Never leave the system in a half-modified state without explaining what happened

## Out of Scope

- RAID management (single-device btrfs only)
- Balance operations (can be done via CLI when needed)
- Defragmentation
- Send/receive operations
- Multi-user quota management (project quotas, user quotas)
- Remote filesystem management
- Automated scheduling (scrub cron, snapshot rotation)

## Glossary

| Term | Meaning |
|---|---|
| Subvolume | A btrfs directory tree with its own inode space, mountable independently |
| squota | Simple quotas — kernel 6.7+, avoids performance issues of traditional qgroups |
| qgroup | Quota group — identified as `0/<subvolid>`, each subvolume gets one automatically |
| max_rfer | Maximum referenced bytes — the quota limit for a qgroup |
| Top-level | The root subvolume (ID 5) of a btrfs filesystem, parent of all user subvolumes |
| CoW | Copy-on-Write — btrfs never overwrites data in place, writes to new location |
| compsize | Third-party tool that reports actual disk usage vs uncompressed size for btrfs |
