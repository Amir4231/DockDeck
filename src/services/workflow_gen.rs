use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackPreset {
    GenericDockerfile,
    LaravelViteReverb,
    Rust,
    Node,
    StaticSite,
}

impl StackPreset {
    pub fn from_str(s: &str) -> Self {
        match s {
            "laravel" => Self::LaravelViteReverb,
            "rust" => Self::Rust,
            "node" => Self::Node,
            "static" => Self::StaticSite,
            _ => Self::GenericDockerfile,
        }
    }

    #[allow(dead_code)]
    pub fn key(self) -> &'static str {
        match self {
            Self::GenericDockerfile => "generic",
            Self::LaravelViteReverb => "laravel",
            Self::Rust => "rust",
            Self::Node => "node",
            Self::StaticSite => "static",
        }
    }

    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            Self::GenericDockerfile => "Generic Dockerfile",
            Self::LaravelViteReverb => "Laravel + Vite / Reverb",
            Self::Rust => "Rust Binary",
            Self::Node => "Node.js / Next.js",
            Self::StaticSite => "Static Site (Nginx/Caddy)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerMode {
    ZeroSecretsPoll,
    TailscaleWebhook,
}

impl TriggerMode {
    pub fn from_str(s: &str, default_poll: bool) -> Self {
        match s {
            "webhook" => Self::TailscaleWebhook,
            "poll" => Self::ZeroSecretsPoll,
            _ => {
                if default_poll {
                    Self::ZeroSecretsPoll
                } else {
                    Self::TailscaleWebhook
                }
            }
        }
    }

    #[allow(dead_code)]
    pub fn key(self) -> &'static str {
        match self {
            Self::ZeroSecretsPoll => "poll",
            Self::TailscaleWebhook => "webhook",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SecretChecklistItem {
    pub kind: String, // "Secret" or "Variable"
    pub name: String,
    pub description: String,
    pub suggested_value: String,
}

#[derive(Debug, Clone)]
pub struct GeneratedWorkflow {
    pub yaml: String,
    pub checklist: Vec<SecretChecklistItem>,
}

pub fn generate_github_workflow(
    project_name: &str,
    slug: &str,
    image_ref: &str,
    panel_url: &str,
    webhook_token: &str,
    preset: StackPreset,
    trigger_mode: TriggerMode,
    build_arg_keys: &[String],
) -> GeneratedWorkflow {
    let clean_image = if image_ref.trim().is_empty() {
        format!("ghcr.io/${{{{ github.repository_owner }}}}/{}", slug)
    } else {
        image_ref.trim().to_ascii_lowercase()
    };

    let build_args_block = if build_arg_keys.is_empty() {
        String::new()
    } else {
        let mut lines = String::from("          build-args: |\n");
        for key in build_arg_keys {
            lines.push_str(&format!("            {}=${{{{ vars.{} }}}}\n", key, key));
        }
        lines
    };

    let preset_note = match preset {
        StackPreset::GenericDockerfile => {
            "# Generic Dockerfile build & deploy workflow"
        }
        StackPreset::LaravelViteReverb => {
            "# Laravel + Vite / Reverb workflow (builds PHP + frontend assets on GitHub Actions)"
        }
        StackPreset::Rust => {
            "# Rust release workflow (compiles binary on GitHub runner to keep ThinkPad CPU cool)"
        }
        StackPreset::Node => {
            "# Node.js / Next.js workflow (runs npm/pnpm build on GitHub runner)"
        }
        StackPreset::StaticSite => {
            "# Static site workflow (bundles static assets into lightweight container)"
        }
    };

    let cache_hint = match preset {
        StackPreset::Rust => {
            "          cache-from: type=gha\n          cache-to: type=gha,mode=max\n"
        }
        StackPreset::LaravelViteReverb | StackPreset::Node => {
            "          cache-from: type=gha\n          cache-to: type=gha,mode=max\n"
        }
        StackPreset::GenericDockerfile | StackPreset::StaticSite => {
            "          cache-from: type=gha\n          cache-to: type=gha,mode=max\n"
        }
    };

    let tailscale_steps = if trigger_mode == TriggerMode::TailscaleWebhook {
        format!(
            r#"
      - name: Connect to homelab Tailscale network
        uses: tailscale/github-action@v4
        with:
          oauth-client-id: ${{{{ secrets.TS_OAUTH_CLIENT_ID }}}}
          oauth-secret: ${{{{ secrets.TS_OAUTH_SECRET }}}}
          tags: tag:ci

      - name: Trigger DockDeck deployment webhook
        run: |
          curl --fail-with-body -sS -X POST \
            "${{{{ secrets.DOCKDECK_URL }}}}/api/hooks/deploy/{slug}" \
            -H "Authorization: Bearer ${{{{ secrets.DOCKDECK_DEPLOY_TOKEN }}}}" \
            -H "Content-Type: application/json" \
            -d '{{"image_tag": "sha-'"$GITHUB_SHA"'"}}'
"#
        )
    } else {
        String::from(
            "\n      # Zero-Secrets mode: DockDeck automatically detects the new :latest image on ghcr.io and redeploys.\n",
        )
    };

    let yaml = format!(
        r#"{preset_note}
# Generated by DockDeck for project: {project_name} ({slug})
# Save to: .github/workflows/deploy.yml

name: Build & Deploy ({slug})

on:
  push:
    branches: ["main"]
  workflow_dispatch:

concurrency:
  group: deploy-{slug}
  cancel-in-progress: false

permissions:
  contents: read
  packages: write

jobs:
  build-and-deploy:
    runs-on: ubuntu-latest
    steps:
      - name: Checkout repository
        uses: actions/checkout@v4

      - name: Set up Docker Buildx
        uses: docker/setup-buildx-action@v3

      - name: Log in to GitHub Container Registry
        uses: docker/login-action@v3
        with:
          registry: ghcr.io
          username: ${{{{ github.actor }}}}
          password: ${{{{ secrets.GITHUB_TOKEN }}}}

      - name: Build and push container image
        uses: docker/build-push-action@v6
        with:
          context: .
          push: true
          platforms: linux/amd64
          tags: |
            {clean_image}:latest
            {clean_image}:sha-${{{{ github.sha }}}}
{cache_hint}{build_args_block}{tailscale_steps}"#
    );

    let mut checklist = if trigger_mode == TriggerMode::TailscaleWebhook {
        vec![
            SecretChecklistItem {
                kind: "Secret".into(),
                name: "TS_OAUTH_CLIENT_ID".into(),
                description: "Tailscale OAuth client ID with tag:ci permission".into(),
                suggested_value: "Create in Tailscale Admin -> Settings -> OAuth clients".into(),
            },
            SecretChecklistItem {
                kind: "Secret".into(),
                name: "TS_OAUTH_SECRET".into(),
                description: "Tailscale OAuth client secret".into(),
                suggested_value: "tskey-client-...".into(),
            },
            SecretChecklistItem {
                kind: "Secret".into(),
                name: "DOCKDECK_URL".into(),
                description: "Private Tailscale URL of your DockDeck panel".into(),
                suggested_value: panel_url.trim_end_matches('/').to_string(),
            },
            SecretChecklistItem {
                kind: "Secret".into(),
                name: "DOCKDECK_DEPLOY_TOKEN".into(),
                description: "Project-specific webhook bearer token".into(),
                suggested_value: webhook_token.to_string(),
            },
        ]
    } else {
        Vec::new()
    };

    for key in build_arg_keys {
        checklist.push(SecretChecklistItem {
            kind: "Variable".into(),
            name: key.clone(),
            description: format!("Docker build argument passed during image build ({})", key),
            suggested_value: "Configured in GitHub Actions -> Variables".into(),
        });
    }

    GeneratedWorkflow { yaml, checklist }
}
