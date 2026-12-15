use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DetectedFramework {
    NextJs,
    Vite,
    Node,
    Rust,
    Laravel,
    Php,
    Python,
    Go,
    Static,
    Docker,
}

impl DetectedFramework {
    pub fn from_key(key: &str) -> Self {
        match key.trim().to_ascii_lowercase().as_str() {
            "nextjs" | "next" => Self::NextJs,
            "vite" => Self::Vite,
            "node" | "nodejs" => Self::Node,
            "rust" => Self::Rust,
            "laravel" => Self::Laravel,
            "php" => Self::Php,
            "python" => Self::Python,
            "go" | "golang" => Self::Go,
            "static" => Self::Static,
            _ => Self::Docker,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::NextJs => "nextjs",
            Self::Vite => "vite",
            Self::Node => "node",
            Self::Rust => "rust",
            Self::Laravel => "laravel",
            Self::Php => "php",
            Self::Python => "python",
            Self::Go => "go",
            Self::Static => "static",
            Self::Docker => "docker",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::NextJs => "Next.js",
            Self::Vite => "Vite SPA",
            Self::Node => "Node.js",
            Self::Rust => "Rust",
            Self::Laravel => "Laravel / PHP",
            Self::Php => "PHP",
            Self::Python => "Python",
            Self::Go => "Go",
            Self::Static => "Static HTML",
            Self::Docker => "Dockerfile",
        }
    }

    pub fn default_port(self) -> u16 {
        match self {
            Self::NextJs | Self::Node => 3000,
            Self::Vite | Self::Static | Self::Php => 80,
            Self::Rust | Self::Go => 8080,
            Self::Laravel | Self::Python => 8000,
            Self::Docker => 8000,
        }
    }
}

pub fn detect_framework(file_names: &[String], package_json: Option<&str>) -> DetectedFramework {
    let has = |name: &str| file_names.iter().any(|f| f.eq_ignore_ascii_case(name));

    if has("Dockerfile") {
        // Still try to infer semantic framework for UI display if package.json/Cargo.toml exists,
        // unless nothing else matches.
        if let Some(pkg) = package_json {
            let fw = detect_node_framework(pkg);
            return fw;
        }
        if has("Cargo.toml") {
            return DetectedFramework::Rust;
        }
        if has("artisan") || has("composer.json") {
            return DetectedFramework::Laravel;
        }
        if has("go.mod") {
            return DetectedFramework::Go;
        }
        if has("requirements.txt") || has("pyproject.toml") {
            return DetectedFramework::Python;
        }
        if has("index.php") {
            return DetectedFramework::Php;
        }
        return DetectedFramework::Docker;
    }

    if let Some(pkg) = package_json {
        return detect_node_framework(pkg);
    }

    if has("package.json") {
        return DetectedFramework::Node;
    }
    if has("Cargo.toml") {
        return DetectedFramework::Rust;
    }
    if has("artisan") || has("composer.json") {
        return DetectedFramework::Laravel;
    }
    if has("go.mod") {
        return DetectedFramework::Go;
    }
    if has("requirements.txt") || has("pyproject.toml") {
        return DetectedFramework::Python;
    }
    if has("index.php") {
        return DetectedFramework::Php;
    }
    if has("index.html")
        || file_names
            .iter()
            .any(|f| f.to_ascii_lowercase().ends_with(".html"))
    {
        return DetectedFramework::Static;
    }

    DetectedFramework::Docker
}

fn detect_node_framework(package_json: &str) -> DetectedFramework {
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(package_json) {
        let has_dep = |name: &str| {
            val.get("dependencies").and_then(|d| d.get(name)).is_some()
                || val
                    .get("devDependencies")
                    .and_then(|d| d.get(name))
                    .is_some()
        };
        if has_dep("next") {
            return DetectedFramework::NextJs;
        }
        if has_dep("vite") {
            return DetectedFramework::Vite;
        }
    } else {
        let lower = package_json.to_ascii_lowercase();
        if lower.contains("\"next\"") {
            return DetectedFramework::NextJs;
        }
        if lower.contains("\"vite\"") {
            return DetectedFramework::Vite;
        }
    }
    DetectedFramework::Node
}

pub fn parse_dockerfile_expose(dockerfile: &str) -> Option<u16> {
    for line in dockerfile.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(cmd) = parts.next() else { continue };
        if cmd.eq_ignore_ascii_case("EXPOSE") {
            for token in parts {
                let port_part = token.split('/').next().unwrap_or(token);
                if let Ok(p) = port_part.parse::<u16>() {
                    if p > 0 {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

pub fn parse_env_example_keys(raw: &str) -> Vec<String> {
    let mut keys = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let clean = trimmed.strip_prefix("export ").unwrap_or(trimmed).trim();
        if let Some((k, _)) = clean.split_once('=') {
            let key = k.trim();
            if !key.is_empty()
                && key
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
                && !keys.iter().any(|existing: &String| existing == key)
            {
                keys.push(key.to_string());
            }
        }
    }
    keys
}

pub fn sanitize_repo_slug(repo_name: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in repo_name.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.len() > 48 {
        out.truncate(48);
        while out.ends_with('-') {
            out.pop();
        }
    }
    if out.is_empty() {
        "app".to_string()
    } else {
        out
    }
}

pub fn generate_dockerfile(framework: DetectedFramework, port: u16) -> Option<String> {
    generate_dockerfile_for_pm(framework, port, "npm")
}

pub fn generate_dockerfile_for_pm(
    framework: DetectedFramework,
    port: u16,
    package_manager: &str,
) -> Option<String> {
    let p = if port == 0 {
        framework.default_port()
    } else {
        port
    };
    let pm = package_manager.trim().to_ascii_lowercase();

    let content = match framework {
        DetectedFramework::NextJs => match pm.as_str() {
            "pnpm" => format!(
                r#"# syntax=docker/dockerfile:1
# Generated by DockDeck — Next.js (pnpm + BuildKit Cache)
FROM node:22-alpine AS base
RUN corepack enable

FROM base AS deps
WORKDIR /app
COPY package.json pnpm-lock.yaml* ./
RUN --mount=type=cache,id=pnpm-store,target=/root/.local/share/pnpm/store pnpm install --frozen-lockfile || pnpm install

FROM base AS builder
WORKDIR /app
COPY --from=deps /app/node_modules ./node_modules
COPY . .
RUN mkdir -p /app/public
ENV NEXT_TELEMETRY_DISABLED=1
RUN --mount=type=cache,id=next-cache,target=/app/.next/cache pnpm run build

FROM base AS runner
WORKDIR /app
ENV NODE_ENV=production
ENV PORT={p}
COPY --from=builder /app/package.json ./package.json
COPY --from=builder /app/node_modules ./node_modules
COPY --from=builder /app/.next ./.next
COPY --from=builder /app/public ./public
EXPOSE {p}
CMD ["pnpm", "run", "start"]
"#
            ),
            "yarn" => format!(
                r#"# syntax=docker/dockerfile:1
# Generated by DockDeck — Next.js (Yarn + BuildKit Cache)
FROM node:22-alpine AS base
RUN corepack enable

FROM base AS deps
WORKDIR /app
COPY package.json yarn.lock* ./
RUN --mount=type=cache,id=yarn-cache,target=/usr/local/share/.cache/yarn yarn install --frozen-lockfile || yarn install

FROM base AS builder
WORKDIR /app
COPY --from=deps /app/node_modules ./node_modules
COPY . .
RUN mkdir -p /app/public
ENV NEXT_TELEMETRY_DISABLED=1
RUN --mount=type=cache,id=next-cache,target=/app/.next/cache yarn build

FROM base AS runner
WORKDIR /app
ENV NODE_ENV=production
ENV PORT={p}
COPY --from=builder /app/package.json ./package.json
COPY --from=builder /app/node_modules ./node_modules
COPY --from=builder /app/.next ./.next
COPY --from=builder /app/public ./public
EXPOSE {p}
CMD ["yarn", "start"]
"#
            ),
            "bun" => format!(
                r#"# syntax=docker/dockerfile:1
# Generated by DockDeck — Next.js (Bun + BuildKit Cache)
FROM oven/bun:1-alpine AS deps
WORKDIR /app
COPY package.json bun.lock* bun.lockb* ./
RUN --mount=type=cache,id=bun-cache,target=/root/.bun/install/cache bun install --frozen-lockfile || bun install

FROM oven/bun:1-alpine AS builder
WORKDIR /app
COPY --from=deps /app/node_modules ./node_modules
COPY . .
RUN mkdir -p /app/public
ENV NEXT_TELEMETRY_DISABLED=1
RUN --mount=type=cache,id=next-cache,target=/app/.next/cache bun run build

FROM oven/bun:1-alpine AS runner
WORKDIR /app
ENV NODE_ENV=production
ENV PORT={p}
COPY --from=builder /app/package.json ./package.json
COPY --from=builder /app/node_modules ./node_modules
COPY --from=builder /app/.next ./.next
COPY --from=builder /app/public ./public
EXPOSE {p}
CMD ["bun", "run", "start"]
"#
            ),
            _ => format!(
                r#"# syntax=docker/dockerfile:1
# Generated by DockDeck — Next.js (npm + BuildKit Cache)
FROM node:22-alpine AS deps
WORKDIR /app
COPY package*.json ./
RUN --mount=type=cache,id=npm-cache,target=/root/.npm npm ci || npm install

FROM node:22-alpine AS builder
WORKDIR /app
COPY --from=deps /app/node_modules ./node_modules
COPY . .
RUN mkdir -p /app/public
ENV NEXT_TELEMETRY_DISABLED=1
RUN --mount=type=cache,id=next-cache,target=/app/.next/cache npm run build

FROM node:22-alpine AS runner
WORKDIR /app
ENV NODE_ENV=production
ENV PORT={p}
COPY --from=builder /app/package.json ./package.json
COPY --from=builder /app/node_modules ./node_modules
COPY --from=builder /app/.next ./.next
COPY --from=builder /app/public ./public
EXPOSE {p}
CMD ["npm", "run", "start"]
"#
            ),
        },
        DetectedFramework::Vite => {
            let build_stage = match pm.as_str() {
                "pnpm" => r#"# syntax=docker/dockerfile:1
# Generated by DockDeck — Vite SPA (pnpm + BuildKit Cache) + Nginx
FROM node:22-alpine AS builder
RUN corepack enable
WORKDIR /app
COPY package.json pnpm-lock.yaml* ./
RUN --mount=type=cache,id=pnpm-store,target=/root/.local/share/pnpm/store pnpm install --frozen-lockfile || pnpm install
COPY . .
RUN pnpm run build"#,
                "yarn" => r#"# syntax=docker/dockerfile:1
# Generated by DockDeck — Vite SPA (Yarn + BuildKit Cache) + Nginx
FROM node:22-alpine AS builder
RUN corepack enable
WORKDIR /app
COPY package.json yarn.lock* ./
RUN --mount=type=cache,id=yarn-cache,target=/usr/local/share/.cache/yarn yarn install --frozen-lockfile || yarn install
COPY . .
RUN yarn build"#,
                "bun" => r#"# syntax=docker/dockerfile:1
# Generated by DockDeck — Vite SPA (Bun + BuildKit Cache) + Nginx
FROM oven/bun:1-alpine AS builder
WORKDIR /app
COPY package.json bun.lock* bun.lockb* ./
RUN --mount=type=cache,id=bun-cache,target=/root/.bun/install/cache bun install --frozen-lockfile || bun install
COPY . .
RUN bun run build"#,
                _ => r#"# syntax=docker/dockerfile:1
# Generated by DockDeck — Vite SPA (npm + BuildKit Cache) + Nginx
FROM node:22-alpine AS builder
WORKDIR /app
COPY package*.json ./
RUN --mount=type=cache,id=npm-cache,target=/root/.npm npm ci || npm install
COPY . .
RUN npm run build"#,
            };
            format!(
                r#"{build_stage}

FROM nginx:1.27-alpine
COPY --from=builder /app/dist /usr/share/nginx/html
RUN printf 'server {{\n  listen {p};\n  gzip on;\n  gzip_types text/plain text/css application/javascript application/json image/svg+xml;\n  root /usr/share/nginx/html;\n  index index.html;\n  location /assets/ {{ expires 1y; add_header Cache-Control "public, immutable"; }}\n  location / {{ try_files $uri $uri/ /index.html; }}\n}}\n' > /etc/nginx/conf.d/default.conf
EXPOSE {p}
CMD ["nginx", "-g", "daemon off;"]
"#
            )
        }
        DetectedFramework::Node => match pm.as_str() {
            "pnpm" => format!(
                r#"# syntax=docker/dockerfile:1
# Generated by DockDeck — Node.js (pnpm + BuildKit Cache)
FROM node:22-alpine
RUN corepack enable
WORKDIR /app
COPY package.json pnpm-lock.yaml* ./
RUN --mount=type=cache,id=pnpm-store,target=/root/.local/share/pnpm/store pnpm install --prod --frozen-lockfile || pnpm install --prod
COPY . .
ENV NODE_ENV=production
ENV PORT={p}
EXPOSE {p}
CMD ["pnpm", "start"]
"#
            ),
            "yarn" => format!(
                r#"# syntax=docker/dockerfile:1
# Generated by DockDeck — Node.js (Yarn + BuildKit Cache)
FROM node:22-alpine
RUN corepack enable
WORKDIR /app
COPY package.json yarn.lock* ./
RUN --mount=type=cache,id=yarn-cache,target=/usr/local/share/.cache/yarn yarn install --production --frozen-lockfile || yarn install --production
COPY . .
ENV NODE_ENV=production
ENV PORT={p}
EXPOSE {p}
CMD ["yarn", "start"]
"#
            ),
            "bun" => format!(
                r#"# syntax=docker/dockerfile:1
# Generated by DockDeck — Node.js/Bun (BuildKit Cache)
FROM oven/bun:1-alpine
WORKDIR /app
COPY package.json bun.lock* bun.lockb* ./
RUN --mount=type=cache,id=bun-cache,target=/root/.bun/install/cache bun install --production --frozen-lockfile || bun install --production
COPY . .
ENV NODE_ENV=production
ENV PORT={p}
EXPOSE {p}
CMD ["bun", "run", "start"]
"#
            ),
            _ => format!(
                r#"# syntax=docker/dockerfile:1
# Generated by DockDeck — Node.js (npm + BuildKit Cache)
FROM node:22-alpine
WORKDIR /app
COPY package*.json ./
RUN --mount=type=cache,id=npm-cache,target=/root/.npm npm ci --omit=dev || npm install --omit=dev
COPY . .
ENV NODE_ENV=production
ENV PORT={p}
EXPOSE {p}
CMD ["npm", "start"]
"#
            ),
        },
        DetectedFramework::Rust => format!(
            r#"# syntax=docker/dockerfile:1
# Generated by DockDeck — Rust Multi-Stage Release (BuildKit Cargo & Target Cache)
FROM rust:1-bookworm AS builder
WORKDIR /app
COPY . .
RUN --mount=type=cache,id=cargo-registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=cargo-git,target=/usr/local/cargo/git \
    --mount=type=cache,id=cargo-target,target=/app/target \
    cargo build --release \
    && mkdir -p /out \
    && find /app/target/release -maxdepth 1 -type f -executable -not -name '*.so' -not -name '*.d' | head -n1 | xargs -I{{}} cp {{}} /out/app

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY --from=builder /out/app /usr/local/bin/app
ENV PORT={p}
EXPOSE {p}
CMD ["/usr/local/bin/app"]
"#
        ),
        DetectedFramework::Laravel => format!(
            r#"# syntax=docker/dockerfile:1
# Generated by DockDeck — Laravel PHP Production (BuildKit Composer Cache)
FROM php:8.3-apache
RUN apt-get update && apt-get install -y --no-install-recommends git unzip libzip-dev libpq-dev \
    && docker-php-ext-install pdo pdo_mysql pdo_pgsql zip \
    && a2enmod rewrite && rm -rf /var/lib/apt/lists/*
COPY --from=composer:2 /usr/bin/composer /usr/bin/composer
WORKDIR /var/www/html
COPY composer.* ./
RUN --mount=type=cache,id=composer-cache,target=/tmp/composer-cache \
    COMPOSER_CACHE_DIR=/tmp/composer-cache composer install --no-dev --optimize-autoloader --no-interaction --no-scripts
COPY . .
RUN composer dump-autoload --optimize --no-dev --no-interaction || true
ENV APACHE_DOCUMENT_ROOT=/var/www/html/public
RUN sed -ri -e 's!/var/www/html!${{APACHE_DOCUMENT_ROOT}}!g' /etc/apache2/sites-available/*.conf \
    && sed -ri -e 's!/var/www/!${{APACHE_DOCUMENT_ROOT}}!g' /etc/apache2/apache2.conf /etc/apache2/conf-available/*.conf
EXPOSE {p}
"#
        ),
        DetectedFramework::Php => format!(
            r#"# syntax=docker/dockerfile:1
# Generated by DockDeck — PHP Apache
FROM php:8.3-apache
RUN docker-php-ext-install pdo pdo_mysql \
    && a2enmod rewrite \
    && sed -ri -e 's/Listen 80/Listen {p}/g' /etc/apache2/ports.conf \
    && sed -ri -e 's/:80>/:{p}>/g' /etc/apache2/sites-available/*.conf
WORKDIR /var/www/html
COPY . /var/www/html
EXPOSE {p}
"#
        ),
        DetectedFramework::Python => format!(
            r#"# syntax=docker/dockerfile:1
# Generated by DockDeck — Python Production (BuildKit Pip Cache)
FROM python:3.12-slim
WORKDIR /app
COPY requirements*.txt ./
RUN --mount=type=cache,id=pip-cache,target=/root/.cache/pip pip install -r requirements.txt
COPY . .
ENV PORT={p}
EXPOSE {p}
CMD ["sh", "-c", "python -m uvicorn main:app --host 0.0.0.0 --port $PORT || python app.py"]
"#
        ),
        DetectedFramework::Go => format!(
            r#"# syntax=docker/dockerfile:1
# Generated by DockDeck — Go Multi-Stage (BuildKit Module & Build Cache)
FROM golang:1.23-alpine AS builder
WORKDIR /app
COPY go.* ./
RUN --mount=type=cache,id=go-mod,target=/go/pkg/mod go mod download
COPY . .
RUN --mount=type=cache,id=go-mod,target=/go/pkg/mod \
    --mount=type=cache,id=go-build,target=/root/.cache/go-build \
    CGO_ENABLED=0 go build -o /server .

FROM alpine:3.20
RUN apk add --no-cache ca-certificates
COPY --from=builder /server /usr/local/bin/server
ENV PORT={p}
EXPOSE {p}
CMD ["/usr/local/bin/server"]
"#
        ),
        DetectedFramework::Static => format!(
            r#"# syntax=docker/dockerfile:1
# Generated by DockDeck — Static Site Nginx
FROM nginx:1.27-alpine
COPY . /usr/share/nginx/html
RUN printf 'server {{\n  listen {p};\n  gzip on;\n  gzip_types text/plain text/css application/javascript application/json image/svg+xml;\n  root /usr/share/nginx/html;\n  index index.html;\n  location / {{ try_files $uri $uri/ /index.html; }}\n}}\n' > /etc/nginx/conf.d/default.conf
EXPOSE {p}
CMD ["nginx", "-g", "daemon off;"]
"#
        ),
        DetectedFramework::Docker => return None,
    };

    Some(content)
}

pub fn default_dockerignore_for(framework: DetectedFramework) -> &'static str {
    match framework {
        DetectedFramework::Static => {
            ".git\n.gitignore\n.env\n.env.*\n.DS_Store\nThumbs.db\nnode_modules\n"
        }
        _ => {
            ".git\n.gitignore\nnode_modules\ntarget\n.next\n.nuxt\ndist\n.venv\n__pycache__\n.env\n.env.*\n.DS_Store\nThumbs.db\n"
        }
    }
}

pub fn generate_dockdeck_workflow(
    owner: &str,
    repo: &str,
    branch: &str,
    root_dir: &str,
    build_arg_keys: &[String],
) -> String {
    let owner_lower = owner.trim().to_ascii_lowercase();
    let repo_lower = repo.trim().to_ascii_lowercase();
    let clean_branch = if branch.trim().is_empty() {
        "main"
    } else {
        branch.trim()
    };
    let clean_root = root_dir.trim().trim_matches('/');
    let context_path = if clean_root.is_empty() {
        ".".to_string()
    } else {
        format!("./{}", clean_root)
    };
    let dockerfile_line = if clean_root.is_empty() {
        String::new()
    } else {
        format!("          file: ./{}/Dockerfile\n", clean_root)
    };

    let build_args_block = if build_arg_keys.is_empty() {
        String::new()
    } else {
        let mut s = String::from("          build-args: |\n");
        for k in build_arg_keys {
            s.push_str(&format!("            {}=${{{{ vars.{} }}}}\n", k, k));
        }
        s
    };

    format!(
        r#"# Managed by DockDeck — automated GitHub Actions build -> GHCR deploy pipeline
name: DockDeck Build & Push

on:
  push:
    branches: ["{clean_branch}"]
  workflow_dispatch:

permissions:
  contents: read
  packages: write

jobs:
  build:
    runs-on: ubuntu-latest
    steps:
      - name: Checkout repository
        uses: actions/checkout@v4

      - name: Set short commit SHA
        id: meta
        run: echo "short_sha=${{GITHUB_SHA::7}}" >> "$GITHUB_OUTPUT"

      - name: Set up Docker Buildx
        uses: docker/setup-buildx-action@v3

      - name: Log in to GitHub Container Registry
        uses: docker/login-action@v3
        with:
          registry: ghcr.io
          username: ${{{{ github.actor }}}}
          password: ${{{{ secrets.GITHUB_TOKEN }}}}

      - name: Build and push Docker image
        uses: docker/build-push-action@v6
        with:
          context: {context_path}
{dockerfile_line}          push: true
          tags: |
            ghcr.io/{owner_lower}/{repo_lower}:latest
            ghcr.io/{owner_lower}/{repo_lower}:sha-${{{{ steps.meta.outputs.short_sha }}}}
          cache-from: type=gha
          cache-to: type=gha,mode=max
{build_args_block}"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_detect_frameworks() {
        assert_eq!(
            detect_framework(
                &["package.json".into()],
                Some(r#"{"dependencies":{"next":"15.0.0","react":"19.0.0"}}"#)
            ),
            DetectedFramework::NextJs
        );
        assert_eq!(
            detect_framework(
                &["package.json".into()],
                Some(r#"{"devDependencies":{"vite":"6.0.0"}}"#)
            ),
            DetectedFramework::Vite
        );
        assert_eq!(
            detect_framework(&["package.json".into()], Some(r#"{"dependencies":{"express":"4.19.0"}}"#)),
            DetectedFramework::Node
        );
        assert_eq!(detect_framework(&["Cargo.toml".into()], None), DetectedFramework::Rust);
        assert_eq!(detect_framework(&["artisan".into(), "composer.json".into()], None), DetectedFramework::Laravel);
        assert_eq!(detect_framework(&["requirements.txt".into()], None), DetectedFramework::Python);
        assert_eq!(detect_framework(&["index.php".into()], None), DetectedFramework::Php);
        assert_eq!(detect_framework(&["go.mod".into()], None), DetectedFramework::Go);
        assert_eq!(detect_framework(&["index.html".into()], None), DetectedFramework::Static);
        assert_eq!(detect_framework(&["home.html".into()], None), DetectedFramework::Static);
        assert_eq!(detect_framework(&["Dockerfile".into()], None), DetectedFramework::Docker);
    }

    #[test]
    fn test_parse_dockerfile_expose_and_env_example() {
        let df = "FROM node:22-alpine\n# EXPOSE 9999\nEXPOSE 4321/tcp\n";
        assert_eq!(parse_dockerfile_expose(df), Some(4321));

        let env = "# comment\nPORT=3000\nexport DATABASE_URL=postgres://localhost/app\nPORT=4000\n";
        assert_eq!(
            parse_env_example_keys(env),
            vec!["PORT".to_string(), "DATABASE_URL".to_string()]
        );
    }

    #[test]
    fn test_sanitize_slug_and_workflow_lowercase_image() {
        assert_eq!(sanitize_repo_slug("My_Cool.App!!"), "my-cool-app");
        let wf = generate_dockdeck_workflow(
            "Amir4231",
            "MyApp",
            "main",
            "apps/web",
            &["VITE_API_URL".into()],
        );
        assert!(wf.contains("ghcr.io/amir4231/myapp:latest"));
        assert!(wf.contains("ghcr.io/amir4231/myapp:sha-${{ steps.meta.outputs.short_sha }}"));
        assert!(wf.contains("context: ./apps/web"));
        assert!(wf.contains("file: ./apps/web/Dockerfile"));
        assert!(wf.contains("VITE_API_URL=${{ vars.VITE_API_URL }}"));
        assert!(generate_dockerfile(DetectedFramework::NextJs, 3000).is_some());
        assert!(generate_dockerfile(DetectedFramework::Docker, 8000).is_none());

        let next_pnpm = generate_dockerfile_for_pm(DetectedFramework::NextJs, 3000, "pnpm").unwrap();
        assert!(next_pnpm.contains("# syntax=docker/dockerfile:1"));
        assert!(next_pnpm.contains("--mount=type=cache,id=pnpm-store"));
        assert!(next_pnpm.contains("--mount=type=cache,id=next-cache"));

        let rust_df = generate_dockerfile(DetectedFramework::Rust, 8080).unwrap();
        assert!(rust_df.contains("--mount=type=cache,id=cargo-target"));
        assert!(rust_df.contains("/out/app"));

        assert!(!default_dockerignore_for(DetectedFramework::Static).contains("\ndist\n"));
        assert!(default_dockerignore_for(DetectedFramework::Vite).contains("\ndist\n"));
    }
}
