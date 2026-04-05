# Investigation Report: btrfs-mgr TUI Application

**Date**: 2026-04-04
**Phase**: Investigation
**Author**: investigator
**Status**: Draft
**References**: [PRD](./00_PRD.md)

---

## Task

Build `btrfs-mgr`: an interactive TUI application in Rust for managing btrfs subvolumes with
simple quotas (squota) on a multi-SSD Linux desktop. The application must provide a dashboard
view of all subvolumes, allow quota changes, guided subvolume creation and removal, snapshot
management, compression statistics via `compsize`, and basic filesystem health reporting.

**Goals:**
- Single static binary; no runtime dependencies beyond `btrfs-progs` and optional `compsize`
- Full keyboard-driven TUI with immediate-mode rendering
- Safe fstab modification with automatic backup
- Privilege escalation for write operations (read-only operations work without root)
- Works on any Linux system with btrfs (dynamic discovery, no hardcoded paths/usernames)

**Non-goals (per PRD):** RAID, balance, defragmentation, send/receive, multi-user quotas,
remote filesystems, automated scheduling.

---

## Current Architecture

This is a greenfield project. There is no existing codebase. The project directory
The project directory contains only the `doc/` folder with the PRD.

### Relevant External Commands and Their JSON/Text Output

The application drives five external tools:

| Command | Output format | JSON support |
|---|---|---|
| `btrfs subvolume list` | text (ID, gen, top level, path) / `--format json` | JSON since btrfs-progs 6.1 |
| `btrfs subvolume show` | text key-value / `--format json` | JSON since btrfs-progs 6.1 |
| `btrfs qgroup show` | text table / `--format json` | JSON since btrfs-progs 6.1 (fields: `qgroupid`, `referenced`, `max_referenced`, `exclusive`, `max_exclusive`, `path`, `parents`, `children`) |
| `btrfs filesystem df` | text table / `--format json` | JSON since btrfs-progs 6.1 |
| `btrfs device stats` | text / `--format json` | JSON (fields: `device`, `write_io_errs`, `read_io_errs`, `flush_io_errs`, `corruption_errs`, `generation_errs`) |
| `btrfs scrub status` | text only (human-readable key-value) | No JSON support |
| `btrfs filesystem show` | text only | No JSON support |
| `lsblk -J` | JSON (fields: `name`, `model`, `size`, `type`, `mountpoints`, children) | Native JSON |
| `compsize <path>` | text table only (Type, Perc, Disk Usage, Uncompressed, Referenced) | No JSON support |

**Critical finding:** `btrfs scrub status`, `btrfs filesystem show`, and `compsize` require
text parsing. `btrfs filesystem show` is needed for the filesystem label. `btrfs scrub status`
output format is fixed key-value lines (`Scrub started: Wed Apr 10 12:34:56 2023`). These will
be parsed with `str::lines()` and `split(':')` — no parser combinator library is needed.

**`btrfs subvolume list` JSON note:** The `--format json` flag is confirmed in the official JSON
output spec but not yet reflected in all man pages. The text output format is stable and well-known
(per-line: `ID <n> gen <n> top level <n> path <name>`). Given potential version variability in the
field, a text parser for this command is safer than depending on `--format json`. Use JSON only for
`qgroup show` and `device stats` where the JSON output is clearly documented and motivated by
external tool compatibility.

### Key External Crates Available

| Crate | Version | Purpose | Notes |
|---|---|---|---|
| `ratatui` | 0.30.0 | TUI framework | Latest stable, modularized; `ratatui-widgets` is now a separate crate |
| `crossterm` | 0.28 | Terminal backend for ratatui | Standard pairing with ratatui |
| `tokio` | 1.x | Async runtime | For non-blocking subprocess calls and event streaming |
| `serde` + `serde_json` | 1.x | JSON deserialization | For `btrfs qgroup show --format json` and `lsblk -J` |
| `color-eyre` | 0.6 | Error handling + panic hooks | Ratatui officially recommends it; auto-restores terminal on panic |
| `chrono` | 0.4 | Date/time parsing | For scrub timestamps and snapshot names |
| `fstab` | 0.x | fstab parsing | Potentially useful but minimally maintained (12 commits, 2017) |

**`fstab` crate verdict:** The `cholcombe973/fstab` crate was last meaningfully developed in
2017 and has minimal documentation on write-back behavior. Given that fstab modification is a
safety-critical operation in this project (requiring atomic write with backup), manual parsing
and writing is the safer choice. The fstab format is simple enough (whitespace-separated fields,
comment lines with `#`) to implement a bespoke parser in ~100 lines.

---

## Data Flow

Data flow diagram rendered at: `/tmp/btrfs_mgr_flow.svg`

```
User keyboard
    │ KeyEvent (crossterm::EventStream)
    ▼
┌─────────────────────────────────────────────────────────────────┐
│  TUI Event Loop  (ratatui + crossterm, ~60fps immediate-mode)   │
│  terminal.draw(|f| active_screen.render(f, &state))             │
│  tokio::select! { event = events.next(), result = rx.recv() }   │
└──────────┬──────────────────────────────┬───────────────────────┘
           │ dispatch(Message)             │ CommandResult
           │ (sync fn call)                │ (mpsc::Receiver<T>)
           ▼                               │
┌─────────────────────┐          ┌─────────┴─────────────────────┐
│  AppState           │          │  BtrfsRunner                  │
│  active_screen      │          │  tokio::spawn per command     │
│  filesystem_list    │          │  returns via mpsc::Sender     │
│  selected_subvol    │          └──────┬──────────┬─────────────┘
│  operation_status   │                 │          │
└──────┬──────────────┘                 │          │
       │ FstabOp (sync)                 │          │ (if needs_root &&
       ▼                                │          │  EUID != 0 → sudo)
┌────────────────────┐          ┌───────┴──┐  ┌───┴──────────────┐
│  FstabEditor       │          │ btrfs    │  │  PrivilegeGate   │
│  read /etc/fstab   │          │ subvol   │  │  re-exec with    │
│  write .bak.<ts>   │          │ list/    │  │  sudo btrfs-mgr  │
│  atomic write back │          │ show/    │  │  --op=<name>     │
└────────┬───────────┘          │ qgroup   │  └──────────────────┘
         │ std::fs::write        │ scrub    │
         ▼                      │ create   │
    /etc/fstab                  │ snapshot │
                                │ mount    │
                                │ lsblk    │
                                │ compsize │
                                └──────────┘
                                     │
                                     ▼
                           btrfs filesystems
                           /var/lib/btrfs/scrub.status.*
```

**Event loop detail:** `crossterm::event::EventStream` (requires feature `event-stream` +
`futures`) streams key events as an async iterator. A `tokio::select!` branch handles both
keyboard events and completed command results from the `BtrfsRunner` channel, keeping the
UI non-blocking during long operations (compsize scan, scrub).

---

## Approaches Considered

### Approach A: Single-crate binary with TEA (Elm Architecture) state machine

**Description:** A single Rust binary crate with modules organized as:
```
src/
  main.rs           — entry, ratatui::init/restore, run loop
  app.rs            — AppState, Message enum, update() function
  screens/
    mod.rs          — Screen enum dispatch
    dashboard.rs    — FR-1 rendering
    change_quota.rs — FR-2 form
    create_subvol.rs — FR-3 multi-step wizard
    remove_subvol.rs — FR-4
    snapshots.rs    — FR-5
    compression.rs  — FR-6
    health.rs       — FR-7
  btrfs/
    mod.rs          — BtrfsRunner, command dispatch
    subvolume.rs    — subvolume listing and operations
    qgroup.rs       — quota reading and modification
    scrub.rs        — scrub start/status
    snapshot.rs     — snapshot create/delete
  fstab.rs          — FstabEditor (manual parser)
  privilege.rs      — PrivilegeGate (EUID check, sudo re-exec)
  model.rs          — Filesystem, Subvolume, Qgroup, ScrubStatus structs
```

Uses the TEA pattern: `Message` enum variants flow through a single `update(&mut AppState,
Message) -> Option<Message>` function. Screen rendering is pure: each screen module gets
`&AppState` and `&mut Frame`.

**Pros:**
- Matches ratatui's canonical architecture examples (officially documented TEA pattern)
- No cross-crate compilation overhead for a project of this size
- Single binary output trivially satisfies NFR-5
- `color-eyre` + `ratatui::init()` handle panic recovery automatically since ratatui 0.28.1
- Easy to add screens without touching other modules
- `tokio::process::Command` with `output().await` covers all subprocess calls cleanly

**Cons:**
- `app.rs` update function may grow large if all Message variants are handled there; requires
  discipline to delegate to per-screen update helpers
- No compile-time isolation between screens (wrong state access would compile)

**Fit with existing architecture:** Native fit — this is the canonical ratatui pattern.

**Simplicity score:** 5/5 — All logic lives in one crate, leverages existing ratatui patterns,
no new cross-service protocols.

**Estimated complexity:** Medium (single crate, 3000–4500 LOC estimate)

---

### Approach B: Single-crate binary with tui-realm component framework

**Description:** Use `veeso/tui-realm` (built on ratatui) which provides React/Elm-inspired
reusable components with props, state, and message passing automatically managed by the
framework's `Application` and `View` objects.

**Pros:**
- Automatic focus management between components
- Built-in event routing between components
- Component library (`tui-realm-stdlib`) provides pre-built widgets

**Cons:**
- Extra abstraction layer above ratatui adds learning curve and indirection
- tui-realm is a smaller ecosystem (fewer examples, less Stack Overflow coverage)
- Latest version (3.3.0 as of Dec 2025) uses Rust 2024 edition — no blocker, but means
  tracking a secondary framework's release cycle
- The PRD describes screen-level views (dashboard, wizard, etc.) more naturally than
  reactive components — tui-realm's component model is better suited to form-heavy UIs
  with many interactive fields, not dashboards with occasional modal operations
- Does not eliminate any complexity from the btrfs/fstab/privilege logic

**Anti-over-engineering check:** tui-realm does not reduce the number of btrfs commands to
parse, fstab operations to perform, or privilege escalation logic to implement. It adds an
abstraction that solves a problem (reactive component trees) not present in this project.

**Fit with existing architecture:** Partial — adds abstraction where the PRD's screen structure
is already simple.

**Simplicity score:** 3/5 — Introduces a framework dependency with its own patterns on top
of ratatui, without eliminating any domain logic.

**Estimated complexity:** Medium-High (same domain code, but wrapped in framework patterns)

---

### Approach C: Workspace with separate `btrfs-core` library crate

**Description:** Split into a Cargo workspace: `btrfs-core` (library: btrfs command wrappers,
fstab parsing, data model) and `btrfs-mgr` (binary: TUI only). The library could theoretically
be reused by other tools or tested without a terminal.

**Pros:**
- Clean separation of concerns between domain logic and UI
- The `btrfs-core` library can be unit-tested without a terminal
- Future CLI mode could share the library

**Cons:**
- Workspace adds build configuration overhead for a solo project
- The btrfs command wrappers are tightly coupled to the TUI's async model (tokio channels,
  progress reporting) — extracting them into a library without the async context adds
  interface complexity
- The PRD specifies a single static binary; a workspace still produces one binary, but the
  split creates maintenance friction without a real second consumer
- Over-engineering for a personal tool: the "reusability" benefit exists on paper but has
  no concrete planned use case

**Anti-over-engineering check:** There is no second consumer of `btrfs-core` currently planned.
A workspace split optimizes for reuse that doesn't exist. Unit testing the btrfs module can be
accomplished with integration tests (running against a real or mock btrfs mount) or by keeping
command-construction logic pure and testing that separately within the single crate.

**Fit with existing architecture:** Partial — structurally sound but premature.

**Simplicity score:** 3/5 — Adds workspace overhead for a single-binary personal tool.

**Estimated complexity:** Medium (same code, plus workspace glue)

---

### Approach D: Privilege via setuid binary or polkit

**Description:** Instead of `sudo` re-exec, set the btrfs-mgr binary as setuid root, or
implement polkit integration via `zbus` and `zbus_polkit` for per-operation privilege prompts.

**Pros:**
- Polkit is the "proper" desktop Linux privilege escalation mechanism
- Setuid avoids the `sudo` password prompt entirely

**Cons:**
- Setuid binary means the entire TUI runs as root from the start — violates the PRD's
  explicit requirement (NFR-2) that dashboard/stats work without root
- Polkit requires a `.policy` XML file, a D-Bus service definition, and `zbus` + `zbus_polkit`
  dependencies — significant complexity for a personal desktop tool
- The PRD target user is a single-user Linux desktop owner running their own system; `sudo`
  is always available and the password is known
- `sudo` re-exec (spawn `sudo btrfs-mgr --sudo-op=<name> --args=<json>`) is battle-tested
  in tools like `btrbk`, `btrfsmaintenance`, and numerous CLI utilities

**Anti-over-engineering check:** Polkit integration solves a deployment problem (untrusted
multi-user system where the user shouldn't know root password). That problem does not exist
here. The implementation cost is disproportionate.

**Fit with existing architecture:** Poor for setuid, Poor for polkit — neither matches the
single-user desktop context.

**Simplicity score:** 1/5 for polkit, 2/5 for setuid.

**Estimated complexity:** High (polkit) / Medium with safety compromise (setuid)

---

## Proposed Solution

**Chosen approach:** Approach A — Single-crate binary with TEA (Elm Architecture) state machine

### Rationale

The TEA pattern is ratatui's officially documented and example-backed application architecture.
It maps directly to the PRD's feature set: each FR corresponds to one screen module; the
`Message` enum captures all user-initiated operations; `AppState` holds the observable data.

Approach B (tui-realm) adds a framework dependency that solves component reactivity, a problem
not present in a dashboard + wizard UI with 7 screens. The test for whether tui-realm adds
value is: "would the component re-use across screens justify the overhead?" — the answer is no,
since each screen has distinct state and layout.

Approach C (workspace) is rejected because there is no second consumer. A `src/btrfs/` module
with good internal structure delivers the same separation-of-concerns without the workspace
configuration tax.

Approach D (polkit/setuid) is rejected because `sudo` re-exec is simpler, already used by
comparable tools, and the target user is the machine owner with full sudo access.

### Key Implementation Notes

**TUI Stack (confirmed versions):**
- `ratatui = "0.30"` — latest stable; use `ratatui-widgets` feature or the modular workspace
  crates as needed
- `crossterm = "0.28"` — standard ratatui backend
- `tokio = { version = "1", features = ["full"] }` — for async subprocess execution and
  `EventStream`
- `color-eyre = "0.6"` — `color_eyre::install()` before `ratatui::init()` for panic-safe
  terminal restoration

**Event loop:** `tokio::select!` on `crossterm::event::EventStream::next()` and
`mpsc::Receiver::recv()` for command results. This handles long-running operations (compsize
scan, scrub) without blocking the UI. Show a spinner via `Gauge` or `Paragraph` with a tick
counter while background tasks run.

**btrfs command strategy:**
- Use `--format json` for: `btrfs qgroup show`, `btrfs device stats`, `btrfs filesystem df`
- Parse text output for: `btrfs subvolume list` (text is simple and version-stable),
  `btrfs scrub status` (no JSON support), `btrfs filesystem show` (no JSON support)
- Use `lsblk -J --output NAME,MODEL,SIZE,TYPE,MOUNTPOINTS` for disk model names
- Parse `compsize` text output with `str::lines()` + column splitting
- All parsing done with `serde_json` (JSON commands) or simple string manipulation (text
  commands). No `nom`/`pest` needed — the text formats are line-oriented key-value or
  fixed-column tables.

**Privilege escalation pattern:**
```
if std::os::unix::process::CommandExt::uid() == 0 {
    // already root, run directly
} else {
    // spawn: sudo btrfs-mgr --internal-op=<json-encoded-args>
    // the re-exec detects --internal-op, runs the operation as root, exits
}
```
The `nix` crate (`nix::unistd::getuid()`) provides a clean EUID check. The re-exec pattern
keeps the TUI running as the normal user; only the forked subprocess is root. This is the
pattern used by `btrfsmaintenance` and similar tools.

**fstab handling:** Manual parser (~80 lines). Rules:
1. Before any write: `std::fs::copy("/etc/fstab", format!("/etc/fstab.bak.{}", timestamp))`
2. Parse lines preserving comments and blank lines
3. Add new entry as a formatted line matching existing entries on that filesystem
4. Remove entry by prefixing with `#REMOVED# ` (soft remove per FR-4)
5. Atomic write: write to `/etc/fstab.new.<pid>`, then `std::fs::rename` to `/etc/fstab`

**Snapshot naming:** `@{subvol_name}-snap-{YYYYMMDD}-{HHMM}` using `chrono::Local::now()`

**Compression stats loading:** Spawn `compsize -x {mount_point}` in a background tokio task.
While running, show "Scanning..." in the compression stats screen. Parse the output table by
splitting on whitespace. If `compsize` returns `ENOENT`, show installation hint.

**Scrub background:** `btrfs scrub start -B {mount_point}` spawns and streams stdout lines
into the app state. Poll `btrfs scrub status` every 2 seconds via `tokio::time::interval`.

### Estimated Lines of Code

| Module | Estimated LOC |
|---|---|
| `main.rs` + `app.rs` (event loop, state, messages) | 400–500 |
| `model.rs` (Filesystem, Subvolume, Qgroup, ScrubStatus) | 150–200 |
| `screens/` (7 screens × ~150 LOC each) | 900–1100 |
| `btrfs/` (command wrappers + parsers) | 700–900 |
| `fstab.rs` (parser + editor) | 150–200 |
| `privilege.rs` (EUID check + re-exec) | 80–120 |
| **Total** | **~2400–3100 LOC** |

### Implementation Phases

**Phase 1 — Foundation (600–700 LOC):** Cargo setup, ratatui skeleton, event loop, AppState
skeleton, dashboard screen with static mock data, `btrfs subvolume list` + `qgroup show`
parsers, `lsblk` parser, real data in dashboard.

**Phase 2 — Core Operations (800–900 LOC):** Change quota (FR-2), create subvolume wizard
(FR-3), remove subvolume (FR-4). Fstab editor. Privilege escalation gate.

**Phase 3 — Snapshots and Health (600–700 LOC):** Snapshot list/create/delete (FR-5),
filesystem health screen with scrub status and device stats (FR-7), background scrub
start/monitor.

**Phase 4 — Compression Stats and Polish (400–500 LOC):** Compression stats screen with
background compsize execution (FR-6), progress indicators, error messages per NFR-6,
edge cases (no compsize installed, empty filesystem, multiple SSDs with mixed btrfs versions).

---

## Trade-offs and Open Questions

> These must be resolved before or during architecture design.

| # | Question | Options | Recommendation |
|---|----------|---------|----------------|
| 1 | **btrfs-progs minimum version assumption.** JSON output for `qgroup show` was added in 6.1 (Jan 2023). Should the app require 6.1+ or fall back to text parsing? | A: Require 6.1+, fail with clear message. B: Detect version, fall back to text. | Option A: Ubuntu 24.04 ships btrfs-progs 6.6; Fedora 40 ships 6.9. Requiring 6.1+ is safe for any 2024+ distro. Add a startup version check with a user-friendly error. |
| 2 | **Privilege escalation UX.** When a root-required operation is triggered without root, show a message + re-exec OR just show a message requiring the user to restart with sudo? | A: Re-exec via `sudo btrfs-mgr --op=<>` transparently. B: Show "run with sudo" message. | Option A: More seamless UX. The sudo password prompt will appear in the terminal (crossterm must release raw mode first, then re-acquire after sudo completes). This requires careful terminal state management. Option B is simpler but breaks UX flow. Recommend Option A but note the terminal state transition as an arch decision point. |
| 3 | **btrfs subvolume list text parsing robustness.** The text format `ID 256 gen 34 top level 5 path home` is stable but path names containing spaces would need the `path` field to capture everything after `path `. | A: Parse with `split_whitespace()` taking tail as path. B: Use `--format json` if version ≥ 6.1. | Option B preferred if 6.1+ is required (see Q1). The JSON path field is unambiguous. |
| 4 | **Top-level subvolume mount point for create/delete operations.** The PRD requires temporarily mounting the top-level (ID 5) subvolume. Where should it be mounted? `/tmp/btrfs-mgr-toplevel-<uuid>`? | A: Fixed path under `/tmp`. B: Use `mkdtemp` for a unique path. | Option B: `mkdtemp` avoids collisions if two instances run. Use `tmpfs` or just `/tmp` since this is a momentary mount. |
| 5 | **fstab entry format matching.** FR-3 says the new entry should match the format of existing entries. Should the app detect indentation (tabs vs spaces) and options order from siblings? | A: Detect and match siblings. B: Use a canonical format. | Option A is friendlier to a manually-edited fstab. Read the existing entry for the same UUID and mirror its option order and whitespace style. |
| 6 | **`btrfs filesystem show` for label.** This command has no JSON output. The text format is `Label: 'data'  uuid: <...>`. Should we parse this or cross-reference with `lsblk -J --fs` which includes LABEL? | A: Parse `btrfs filesystem show` text. B: Use `lsblk -J --output NAME,LABEL,UUID,FSTYPE` | Option B: `lsblk -J` is already used for disk model; adding `LABEL,UUID,FSTYPE` to the same call consolidates filesystem discovery into one JSON-output command. |

---

## Confidence

**Score:** 8/10

**What raises confidence:**
- ratatui 0.30 is mature, well-documented, and has an established TEA pattern. The widget set
  (Gauge, Table, List, Paragraph, Tabs) directly covers all dashboard and form needs.
- btrfs JSON output for the key data-heavy commands (`qgroup show`, `device stats`) is
  confirmed implemented and stable since btrfs-progs 6.1 (Jan 2023), which is below the
  minimum version shipped by any major 2024 distro.
- The `tokio::process::Command` + `mpsc` channel pattern for background btrfs commands is
  well-documented and trivially composable with ratatui's event loop.
- `color-eyre` + `ratatui::init()`/`ratatui::restore()` since v0.28.1 handles terminal
  cleanup on panic automatically, resolving a historically tricky edge case.
- LOC estimate is well-bounded: this is a constrained problem domain with a clear feature set.

**What lowers confidence:**
- The privilege escalation + terminal state management interaction (Q2) is the single highest-
  risk implementation detail. Suspending crossterm raw mode before spawning a sudo subprocess
  that prompts for a password, then re-acquiring raw mode after, requires careful ordering.
  This has a known pattern (crossterm's `LeaveAlternateScreen` + `disable_raw_mode` before
  the sudo spawn) but is a non-trivial interaction that the architect must design explicitly.
- `btrfs scrub status` text format has no JSON equivalent. The timestamp format
  (`Wed Apr 10 12:34:56 2023`) requires careful parsing; `chrono`'s `strptime` equivalent
  is `DateTime::parse_from_str`. A wrong format string is a runtime error, not compile-time.
  This should be covered by integration tests with known output strings.
- The "top-level subvolume temporary mount" step in FR-3/FR-4 is the most operationally
  complex part — it requires root, involves the filesystem's subvolume ID 5, and any failure
  mid-operation must trigger rollback. The architect needs to define the rollback state machine
  explicitly.

**Gate decision:** Pause for human review — score 8/10 is below the auto-proceed threshold.
The open questions in items 2 (privilege escalation terminal handoff) and 4 (temporary mount
location) are implementation-affecting and should be resolved in the architecture document.

---

## Appendix: Key Reference URLs

- [ratatui documentation](https://docs.rs/ratatui/latest/ratatui/)
- [ratatui TEA pattern](https://ratatui.rs/concepts/application-patterns/the-elm-architecture/)
- [ratatui async event stream tutorial](https://ratatui.rs/tutorials/counter-async-app/async-event-stream/)
- [btrfs qgroup JSON issue (confirmed v6.1)](https://github.com/kdave/btrfs-progs/issues/555)
- [btrfs JSON output spec](https://btrfs.readthedocs.io/en/latest/dev/dev-json.html)
- [btrfs qgroup show documentation](https://btrfs.readthedocs.io/en/latest/btrfs-qgroup.html)
- [btrfs scrub status documentation](https://btrfs.readthedocs.io/en/latest/btrfs-scrub.html)
- [compsize GitHub](https://github.com/kilobyte/compsize)
- [ratatui v0.29 highlights](https://ratatui.rs/highlights/v029/)
- [tokio::process::Command docs](https://docs.rs/tokio/latest/tokio/process/struct.Command.html)
