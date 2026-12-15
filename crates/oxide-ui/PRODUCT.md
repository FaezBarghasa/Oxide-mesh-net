# Oxide-UI Product Specification (`PRODUCT.md`)

## Core Purpose
`oxide-ui` is the zero-mock, keyboard-first (`Cmd+K`) control plane and forensic telemetry cockpit for `oxide-daemon`, communicating over an authenticated local WebSocket (`postcard` binary frames with JSON fallback).

## Non-Negotiable Product Invariants
1. **Honest Disconnected State**: Without `demo-mock` feature, `AppState` starts in `NodeState::Connecting` with empty peer/telemetry lists and displays a `DaemonConnectionBanner` + `Skeleton` / `EmptyState` until `oxide-daemon` delivers a `DaemonStateDelta`.
2. **Real Mutations Only**: Every toggle, exit-node switch, subnet advertisement, ACL cell change, DNS lookup, file drop, and Merkle proof check dispatches a `ControlCommand` to `oxide-daemon` and reconciles against daemon state.
3. **Keyboard-First & Accessible**: `Cmd+K` / `Ctrl+K` command palette, `Escape` modal/drawer dismissal hierarchy, WCAG 2.2 AA contrast, and `CLS = 0` across `375×812` mobile and `1440×900` desktop.
