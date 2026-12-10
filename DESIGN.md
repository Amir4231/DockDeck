# DockDeck — Design System (`21st.dev Darkmatter`)

## Visual Direction
**Architectural Darkmatter Cloud Control Plane (`Obsidian Carbon · Terracotta Copper · Mineral Teal`)**
Powered by the [21st.dev Darkmatter](https://21st.dev/community/themes/darkmatter) palette paired with `KVDigitalID`-style dynamic collapsible sliding sidebar navigation inside an inset rounded workspace panel. Warm carbon hardware rails (`#0c0b0d`), copper accent indicators (`#e78a53` dark / `#d87943` light), and mineral teal secondary metrics (`#5f8787` dark / `#486c6c` light) give DockDeck a distinctive non-generic infrastructure identity in both Dark (default) and Warm Stone Light modes.

## Signature 21st.dev Components
- **[Progress Metric Card](https://21st.dev/@makviesainte/components/progress-metric-card)** (`web/src/components/ProgressMetricCard.tsx`): Right-aligned dot-matrix SVG plot stage with smooth Bezier curve & bar toggle, interactive hover inspection crosshair, timeframe filter pills, giant tabular headline, and `peak · low · avg` footer.
- **[AI Agent Pipeline → Deploy Pipeline Visualizer](https://21st.dev/@monolythdev/components/ai-agent-pipeline)** (`web/src/components/DeployPipelineVisualizer.tsx`): Live SVG delivery pipeline (`OverviewPipelineCard` on `/` and `LiveDeployPipelineCard` on `/projects/:slug`) with flowing SMIL particles, active center node pulse, live execution ticker, and compact operational counters.

## Color Tokens
| Token | Dark (`[data-theme="dark"]`, Default) | Light (`:root`) | Role |
|---|---|---|---|
| `--dd-rail` | `#0c0b0d` | `#121113` | Carbon sidebar rail & inset outer bezel |
| `--dd-canvas` | `#121113` | `#f2f1ee` | Inset workspace canvas with subtle dot matrix |
| `--dd-surface` | `#18171a` | `#ffffff` | Tier 1 elevated cards & sticky header |
| `--dd-surface-hover` | `#211f24` | `#faf9f7` | Nested container cards & hover surfaces |
| `--dd-well` | `#111013` | `#e9e7e2` | Tier 2 recessed wells & chart footers |
| `--dd-ink` | `#f1efed` | `#141316` | Primary foreground text |
| `--dd-muted` | `#8f8a84` | `#69656c` | Supporting labels & metadata |
| `--dd-primary` | `#e78a53` | `#d87943` | Terracotta copper primary CTAs & active indicators |
| `--dd-teal` | `#5f8787` | `#486c6c` | Mineral teal secondary telemetry & databases |
| `--dd-sand` | `#fbcb97` | `#f0b87d` | Warm sand micro-highlights |
| `--dd-emerald` | `#34d399` | `#10b981` | Live / healthy state |
| `--dd-amber` | `#f59e0b` | `#d97706` | Building / warning state |
| `--dd-crimson` | `#f87171` | `#dc2626` | Failed / critical state |

## Typography & Motion
- **Sans (`--nf-sans`)**: `"Geist", "Plus Jakarta Sans", -apple-system, BlinkMacSystemFont, sans-serif`
- **Mono (`--nf-mono`)**: `"JetBrains Mono", ui-monospace, SFMono-Regular, monospace` (`tabular-nums`)
- **Dynamic Collapsible Sidebar (`SlidingSidebarNav`)**: Measured `translateY` + height gliding active highlight (`250ms cubic-bezier(0.16, 1, 0.3, 1)` + `ResizeObserver` + persisted position across route transitions) with `#e78a53` copper left indicator bar, `pl-3` label indent, and `Ctrl+B` collapse-to-icon-rail mode inside an inset rounded desktop panel.
