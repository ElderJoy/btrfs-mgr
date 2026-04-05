# btrfs-mgr

Interactive terminal UI for managing btrfs subvolumes on Linux.

Built with [ratatui](https://ratatui.rs/) and Rust.

## Features

- **Dashboard** — overview of all btrfs filesystems with usage bars, subvolume table, quota limits, compression ratios (via compsize), and mount status
- **Quota management** — edit qgroup limits with human-readable input (`500G`, `1.5T`), below-usage warnings
- **Subvolume creation** — guided wizard: name, mount point, quota, filesystem, compression
- **Two-step lifecycle** — unmount (soft remove) then purge (permanent delete with type-name confirmation)
- **Mount/unmount** — mount unmounted subvolumes with fstab integration, pre-filled from previous mount points
- **Health** — scrub status with live polling, device error counters, start scrub
- **Compression** — inline compression ratios on dashboard via background compsize

## Requirements

- Linux with btrfs filesystem(s)
- btrfs-progs >= 6.1
- Rust 1.70+ (to build)
- Optional: `compsize` for compression ratio display

## Install

```
cargo build --release
sudo cp target/release/btrfs-mgr /usr/local/bin/
```

## Usage

```
sudo btrfs-mgr
```

Root is required for subvolume discovery and write operations. Read-only dashboard works without root but only shows mounted subvolumes.

### Keys

| Key | Action |
|-----|--------|
| Up/Down | Navigate subvolumes |
| Tab | Switch filesystem |
| `e` | Edit quota (mounted only) |
| `c` | Create subvolume |
| `d` | Unmount subvolume |
| `m` | Mount subvolume (unmounted only) |
| `p` | Purge subvolume (unmounted only) |
| `h` | Filesystem health / scrub |
| `r` | Refresh |
| `q` | Quit |

## License

MIT
