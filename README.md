# Skiff

A native, lightweight Kubernetes desktop client built with Rust and [GPUI](https://www.gpui.rs/).

## Features

- **Multi-cluster management** — Connect to and inspect multiple kubeconfig contexts simultaneously, organize clusters with workspaces, tags, aliases, favorites, and read-only locks.
- **Resource explorer & CRDs** — Browse built-in Kubernetes resources and Custom Resource Definitions with live watchers, filtering, and multi-tab navigation.
- **Cluster health & operations** — View cluster health at a glance, edit/apply YAML, scale workloads, restart rollouts, trigger CronJobs, cordon/uncordon nodes, and inspect logs & events.
- **Built-in terminal & port forwarding** — Integrated PTY terminal dock (local shell with `SKIFF_CONTEXT`, pod `exec`, and node debug shell) plus a port-forward manager.
- **Keyboard-first workflow** — Command palette (`⌘K`), tab switching (`⌘1`–`⌘9`), history navigation (`⌘[` / `⌘]`), and adaptive Light/Dark/Auto themes.

## Getting Started

### Prerequisites

- Rust toolchain (Edition 2024)
- Access to one or more Kubernetes clusters via `~/.kube/config` (or configured kubeconfig paths)
- `kubectl` in `PATH` (for pod `exec` and node debug shells)

### Build & Run

```bash
cargo run
```

For an optimized release build:

```bash
cargo build --release
```

## Configuration

Preferences are stored at `~/.config/skiff/preferences.json`.
