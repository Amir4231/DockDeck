# DockDeck — Design System (`Precision Signal Control Plane`)

## Discovery & Strategy (Phase 0)
- **Artifact Type**: Self-hosted cloud deployment & infrastructure control plane (`dashboard` + `app-component` profile).
- **Audience & Primary Job**: Solo developer / homelab operator deploying GitHub repos, Drag & Drop bundles, Docker stacks, and managed databases on a single Debian + Traefik v3 host.
- **Brand Adjectives**: Precise, Authoritative, Tactile, Uncluttered, Fast.
- **Aesthetic Essence**: **Achromatic Carbon & Registration Hairline**. Pure matte neutrality for structure; calibrated signal hues reserved strictly for state and telemetry.

## Aesthetic Commitment & Signature Move
- **References Transposed**:
  - `21st.dev` Laravel Cloud (`laravel.com/06-section`): 1px architectural grid framing, Signal Vermilion (`#e5381b` / `#f25438`) corner registration pins, asymmetric `7fr / 5fr` dock rhythm.
  - `21st.dev` Dashboard Shell (`#43212`): Collapsible navigation rail, compact micro-sparkline strip above the fold, unified hairline-divided metric cells.
  - Dribbble NOC / Infrastructure layouts: High-contrast monochrome primary ink CTAs paired with disciplined operational color signals.
- **Signature Move**: **Precision Registration-Pin Hairline Frame (`.dd-stage-frame`)** — the primary focal workspace on each main view is framed by a 1px hairline border anchored at top-left and bottom-right by 6px Signal Vermilion registration pins.

## Typography
- **Display & Headings (`--nf-display`)**: `"Instrument Sans"`, `-0.02em` tracking, weights 500–700.
- **Body & UI Controls (`--nf-sans`)**: `"Plus Jakarta Sans"`, weights 400–600.
- **Technical Data (`--nf-mono`)**: `"JetBrains Mono"` (`tabular-nums`) — restricted strictly to hostnames, git SHAs, ports, environment keys, Docker image refs, and streaming terminal logs (never used for UI labels or section headers).

## Color Grammar (Zero Decoration, Strict Semantic Roles)
| Token | Dark (`[data-theme="dark"]`, Default) | Light (`:root`) | Strict Semantic Role |
|---|---|---|---|
| `--dd-rail` | `#141416` | `#141416` | Pure carbon hardware sidebar rail |
| `--dd-canvas` | `#19191b` | `#f3f3f4` | Matte workspace ground (zero wallpaper grids/dots) |
| `--dd-surface` | `#202023` | `#ffffff` | Tier 1 elevated cards & sticky header |
| `--dd-surface-hover` | `#27272b` | `#f8f8f9` | Interactive rows & nested cards |
| `--dd-well` | `#161618` | `#eaeaec` | Tier 2 recessed data wells & drop zone |
| `--dd-primary` | `#f4f4f5` (ink `#111113`) | `#141416` (ink `#ffffff`) | Authoritative primary operator CTAs |
| `--dd-accent` | `#f25438` | `#e5381b` | Signal Vermilion: active nav pip, focus ring, registration pins, drop lock, CPU load |
| `--dd-teal` | `#38bdf8` | `#0369a1` | Steel Cyan: Managed databases, Memory/Disk telemetry, Local BuildKit cache |
| `--dd-emerald` | `#2ec27e` | `#15803d` | Forest Jade: Verified live containers, healthy checks, Start controls |
| `--dd-amber` | `#eab308` | `#b45309` | Ochre Signal: Active build transition, Restart controls, anomaly warnings |
| `--dd-crimson` | `#fb7185` | `#be123c` | Rose Crimson: Failures, Stop/Delete/Cancel controls |

## Craft & Anti-Slop Audit
- **Removed AI Tells**: Eliminated dot/grid hero wallpaper (`L10`), beam marquees (`M9`), dark blue-slate grounds (`SD9`), reflex emerald accents (`SD8`), modal backdrop-blur (`K3`), tracked ALL-CAPS eyebrows (`SD4`), middle-dot metadata strings (`SD4d`), decorative monospace labels (`SD4m`), worn icon stereotypes (`I3`), and passive empty states (`A2`).
- **Accessibility**: WCAG 2.2 AA contrast across Light and Dark surfaces, `:focus-visible` Vermilion outlines, `prefers-reduced-motion` compliance, `tabular-nums` alignment on all numeric readouts.
