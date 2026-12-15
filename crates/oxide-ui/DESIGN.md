# Oxide-UI Design System Contract (`DESIGN.md`)

## 1. Color System (60-30-10 Perceptual `oklch()`)
- **60% Canvas & Surfaces**:
  - `--bg-canvas`: `oklch(0.115 0.012 265)` (Obsidian void)
  - `--bg-surface`: `oklch(0.145 0.014 265)` (Primary cards, sidebar, header)
  - `--bg-elevation-1`..`3`: `color-mix(in oklch, var(--bg-surface) ..., white ...)`
- **30% Typography & Structural Borders**:
  - `--text-primary`: `oklch(0.965 0.005 265)` (WCAG AAA on canvas)
  - `--text-secondary`: `oklch(0.755 0.015 265)` (WCAG AA+ on elevation-2)
  - `--text-muted`: `oklch(0.670 0.018 265)` (WCAG 2.2 AA >= 4.5:1 on surface)
  - `--border-subtle` / `--border-strong`: `color-mix(in oklch, var(--text-primary) 8%, transparent)` / `15%`
- **10% Semantic Telemetry Accents**:
  - `--accent-cyan`: `oklch(0.84 0.145 205)` (Active mesh / primary interactive)
  - `--accent-emerald`: `oklch(0.76 0.165 158)` (Direct UDP / healthy / verified)
  - `--accent-amber`: `oklch(0.80 0.160 75)` (MASQUE relay / reconnecting / warning)
  - `--accent-rose`: `oklch(0.68 0.195 18)` (Dropped / error / revoked)
  - `--accent-violet`: `oklch(0.70 0.175 292)` (Emergency WSS / PQC obfuscation)

## 2. Spacing & Grid (4pt / 8pt Rhythm)
- `--space-1`: `4px`, `--space-2`: `8px`, `--space-3`: `12px`, `--space-4`: `16px`, `--space-5`: `20px`, `--space-6`: `24px`, `--space-8`: `32px`.
- Minimum interactive hit target: `44px × 44px` for toggles, mobile nav, and icon actions.

## 3. Typography
- UI Sans: `Inter, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif`
- Telemetry Mono: `"JetBrains Mono", "Fira Code", ui-monospace, monospace` with `font-variant-numeric: tabular-nums` on all live counters.
- Fluid metric scale: `clamp(1.25rem, 1.1rem + 0.8vw, 1.625rem)` for KPI readouts.

## 4. Motion Physics
- `--ease-spring`: `cubic-bezier(0.22, 1, 0.36, 1)`
- `--ease-snappy`: `cubic-bezier(0.16, 1, 0.3, 1)`
- Tactile press: `transform: scale(0.98)` on `:active` for buttons, nav items, and interactive cells.
- Gated strictly by `@media (prefers-reduced-motion: reduce)` which collapses durations to `0.01ms`.

## 5. Forbidden Anti-Patterns
- Zero emoji icons (use `components/icons.rs` SVG primitives).
- Zero fabricated vanity metrics or hardcoded `"PASSED"` badges in production.
- Zero `user-select: none` on global body or readable telemetry/keys.
