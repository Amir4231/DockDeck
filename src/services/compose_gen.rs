use std::collections::BTreeMap;
use std::path::Path;

use regex::Regex;

use crate::error::{AppError, AppResult};
use crate::models::ProjectRoute;
use crate::services::validation::{
    format_route_fqdn, normalize_subdomain, validate_base_domain, validate_port,
    validate_service_name, validate_slug, validate_subdomain,
};

#[derive(Debug, Clone)]
pub struct RateLimitOptions {
    pub enabled: bool,
    pub avg: u32,
    pub burst: u32,
}

impl Default for RateLimitOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            avg: 20,
            burst: 60,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ResourceLimits {
    pub memory_limit_mb: Option<i64>,
    pub cpu_limit: String,
    pub proxy_network: String,
    pub traefik_entrypoint: String,
    pub rate_limit: Option<RateLimitOptions>,
}

impl Default for ResourceLimits {
    fn default() -> Self {
        Self {
            memory_limit_mb: None,
            cpu_limit: String::new(),
            proxy_network: "proxy".to_string(),
            traefik_entrypoint: "web".to_string(),
            rate_limit: None,
        }
    }
}

fn push_ratelimit_labels(yaml: &mut String, router_id: &str, rl: &RateLimitOptions) {
    if !rl.enabled {
        return;
    }
    let avg = rl.avg.clamp(1, 5000);
    let burst = rl.burst.clamp(avg, 10_000);
    yaml.push_str(&format!(
        "      - \"traefik.http.middlewares.{router_id}-rl.ratelimit.average={avg}\"\n"
    ));
    yaml.push_str(&format!(
        "      - \"traefik.http.middlewares.{router_id}-rl.ratelimit.burst={burst}\"\n"
    ));
    yaml.push_str(&format!(
        "      - \"traefik.http.middlewares.{router_id}-rl.ratelimit.sourcecriterion.requestheadername=CF-Connecting-IP\"\n"
    ));
    yaml.push_str(&format!(
        "      - \"traefik.http.routers.{router_id}.middlewares={router_id}-rl\"\n"
    ));
}

fn strip_yaml_inline_comment(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && in_double {
            i += 2;
            continue;
        }
        if b == b'\'' && !in_double {
            in_single = !in_single;
        } else if b == b'"' && !in_single {
            in_double = !in_double;
        } else if b == b'#' && !in_single && !in_double {
            if i == 0 || bytes[i - 1].is_ascii_whitespace() {
                return s[..i].trim_end();
            }
        }
        i += 1;
    }
    s.trim_end()
}

fn unquote_yaml_scalar(s: &str) -> String {
    let t = strip_yaml_inline_comment(s.trim()).trim();
    if t.len() >= 2
        && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')))
    {
        t[1..t.len() - 1].trim().to_string()
    } else {
        t.to_string()
    }
}

pub fn generate_ratelimit_override_yaml(
    compose_yaml: &str,
    rl: &RateLimitOptions,
) -> Option<String> {
    if !rl.enabled {
        return None;
    }
    let mut in_services = false;
    let mut service_indent: Option<usize> = None;
    let mut current_svc: Option<String> = None;
    let mut labels_indent: Option<usize> = None;
    let mut svc_routers: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();

    for line in compose_yaml.lines() {
        let no_comment = strip_yaml_inline_comment(line);
        let trimmed = no_comment.trim();
        if trimmed.is_empty() {
            continue;
        }
        let indent = no_comment.len() - no_comment.trim_start().len();

        if indent == 0 {
            in_services = trimmed == "services:";
            service_indent = None;
            current_svc = None;
            labels_indent = None;
            continue;
        }
        if !in_services {
            continue;
        }

        if let Some(lbl_ind) = labels_indent {
            if indent <= lbl_ind {
                labels_indent = None;
            }
        }

        if let Some(svc_ind) = service_indent {
            if indent == svc_ind && trimmed.ends_with(':') {
                let name = unquote_yaml_scalar(trimmed.trim_end_matches(':'));
                current_svc = if name.is_empty() { None } else { Some(name) };
                labels_indent = None;
                continue;
            }
            if indent < svc_ind {
                service_indent = None;
                current_svc = None;
                labels_indent = None;
            }
        } else if trimmed.ends_with(':') {
            service_indent = Some(indent);
            let name = unquote_yaml_scalar(trimmed.trim_end_matches(':'));
            current_svc = if name.is_empty() { None } else { Some(name) };
            labels_indent = None;
            continue;
        }

        if current_svc.is_some() && trimmed == "labels:" {
            labels_indent = Some(indent);
            continue;
        }

        if let (Some(svc), Some(_)) = (&current_svc, labels_indent) {
            // Support both sequence "- key=val" and map "key: val"
            let (key, val) = if let Some(rest) = trimmed.strip_prefix("- ") {
                let inner = unquote_yaml_scalar(rest);
                if let Some((k, v)) = inner.split_once('=') {
                    (k.trim().to_string(), v.trim().to_string())
                } else {
                    continue;
                }
            } else if let Some((k, v)) = trimmed.split_once(':') {
                (unquote_yaml_scalar(k), unquote_yaml_scalar(v))
            } else {
                continue;
            };

            if let Some(after) = key.strip_prefix("traefik.http.routers.") {
                let mut parts = after.splitn(2, '.');
                let router_id = parts.next().unwrap_or("");
                let prop = parts.next().unwrap_or("");
                if !router_id.is_empty()
                    && router_id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                {
                    let entry = svc_routers
                        .entry(svc.clone())
                        .or_default()
                        .entry(router_id.to_string())
                        .or_default();
                    if prop == "middlewares" && !val.is_empty() {
                        *entry = val;
                    }
                }
            }
        }
    }

    if svc_routers.is_empty() {
        return None;
    }

    let avg = rl.avg.clamp(1, 5000);
    let burst = rl.burst.clamp(avg, 10_000);
    let mut yaml = String::new();
    yaml.push_str("# Managed by DockDeck Traffic Watcher — auto-injected CF-Connecting-IP rate limits.\n");
    yaml.push_str("services:\n");
    for (svc, routers) in svc_routers {
        yaml.push_str(&format!("  {}:\n", svc));
        yaml.push_str("    labels:\n");
        for (router_id, existing_mw) in routers {
            let rl_name = format!("{}-rl", router_id);
            yaml.push_str(&format!(
                "      - \"traefik.http.middlewares.{rl_name}.ratelimit.average={avg}\"\n"
            ));
            yaml.push_str(&format!(
                "      - \"traefik.http.middlewares.{rl_name}.ratelimit.burst={burst}\"\n"
            ));
            yaml.push_str(&format!(
                "      - \"traefik.http.middlewares.{rl_name}.ratelimit.sourcecriterion.requestheadername=CF-Connecting-IP\"\n"
            ));
            let merged_mw = if existing_mw.is_empty() {
                rl_name
            } else if existing_mw.split(',').map(str::trim).any(|m| m == rl_name) {
                existing_mw
            } else {
                format!("{},{}", existing_mw, rl_name)
            };
            yaml.push_str(&format!(
                "      - \"traefik.http.routers.{router_id}.middlewares={merged_mw}\"\n"
            ));
        }
    }
    Some(yaml)
}

/// Generates a Traefik v3 compatible `compose.yml` for `Simple Image` mode.
///
/// Uses `image: ${IMAGE_NAME}:${IMAGE_TAG:-latest}`, `env_file: .env`,
/// `restart: unless-stopped`, optional `mem_limit` / `cpus`, attaches to the
/// existing external `proxy` network, and emits unique Traefik v3 router + service labels.
pub fn generate_simple_compose(
    slug: &str,
    base_domain: &str,
    routes: &[ProjectRoute],
    limits: &ResourceLimits,
) -> AppResult<String> {
    validate_slug(slug)?;
    validate_base_domain(base_domain)?;

    if routes.is_empty() {
        return Err(AppError::Validation(
            "At least one route is required to generate compose.yml".into(),
        ));
    }

    // Group routes by container_service (in Simple Image mode usually a single service like "app" or "web")
    let mut services: BTreeMap<String, Vec<&ProjectRoute>> = BTreeMap::new();
    for r in routes {
        validate_subdomain(&r.subdomain)?;
        validate_service_name(&r.container_service)?;
        validate_port(r.internal_port)?;
        services
            .entry(r.container_service.clone())
            .or_default()
            .push(r);
    }

    let domain = base_domain.trim().to_ascii_lowercase();
    let net_name = if limits.proxy_network.trim().is_empty() {
        "proxy"
    } else {
        limits.proxy_network.trim()
    };
    let entrypoint = if limits.traefik_entrypoint.trim().is_empty() {
        "web"
    } else {
        limits.traefik_entrypoint.trim()
    };
    let mut yaml = String::new();
    yaml.push_str("# Managed by DockDeck — do not edit manually in Simple Image mode.\n");
    yaml.push_str("services:\n");

    for (svc_name, svc_routes) in services {
        yaml.push_str(&format!("  {}:\n", svc_name));
        yaml.push_str("    image: ${IMAGE_NAME}:${IMAGE_TAG:-latest}\n");
        yaml.push_str("    env_file:\n");
        yaml.push_str("      - .env\n");
        yaml.push_str("    restart: unless-stopped\n");
        yaml.push_str("    stop_grace_period: 10s\n");
        if let Some(mem_mb) = limits.memory_limit_mb {
            yaml.push_str(&format!("    mem_limit: {}m\n", mem_mb));
        }
        if !limits.cpu_limit.trim().is_empty() {
            yaml.push_str(&format!("    cpus: {}\n", limits.cpu_limit.trim()));
        }
        yaml.push_str("    networks:\n");
        yaml.push_str(&format!("      - {}\n", net_name));
        yaml.push_str("    labels:\n");
        yaml.push_str("      - \"traefik.enable=true\"\n");
        yaml.push_str(&format!("      - \"traefik.docker.network={}\"\n", net_name));
        yaml.push_str(&format!("      - \"dockdeck.project={}\"\n", slug));

        let has_literal_root = svc_routes
            .iter()
            .any(|r| normalize_subdomain(&r.subdomain) == "root");
        for route in svc_routes {
            // Router & service names are globally unique because subdomain is globally unique
            let sub = normalize_subdomain(&route.subdomain);
            let router_id = if sub.is_empty() {
                if has_literal_root {
                    format!("{}-apex-root", slug)
                } else {
                    format!("{}-root", slug)
                }
            } else {
                format!("{}-{}", slug, sub)
            };
            let fqdn = format_route_fqdn(&sub, &domain);
            yaml.push_str(&format!(
                "      - \"traefik.http.routers.{router_id}.rule=Host(`{fqdn}`)\"\n"
            ));
            yaml.push_str(&format!(
                "      - \"traefik.http.routers.{router_id}.entrypoints={entrypoint}\"\n"
            ));
            yaml.push_str(&format!(
                "      - \"traefik.http.routers.{router_id}.service={router_id}\"\n"
            ));
            yaml.push_str(&format!(
                "      - \"traefik.http.services.{router_id}.loadbalancer.server.port={}\"\n",
                route.internal_port
            ));
            if let Some(rl) = &limits.rate_limit {
                push_ratelimit_labels(&mut yaml, &router_id, rl);
            }
        }
    }

    yaml.push_str("\nnetworks:\n");
    yaml.push_str(&format!("  {}:\n", net_name));
    yaml.push_str("    external: true\n");

    Ok(yaml)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposeServiceInfo {
    pub name: String,
    pub has_ports: bool,
}

/// Returns the first standard Docker Compose filename found at the root of `dir`.
pub fn find_compose_file(dir: &Path) -> Option<String> {
    const CANDIDATES: &[&str] = &[
        "compose.yml",
        "compose.yaml",
        "docker-compose.yml",
        "docker-compose.yaml",
    ];
    for candidate in CANDIDATES {
        if dir.join(candidate).is_file() {
            return Some((*candidate).to_string());
        }
    }
    None
}

/// Parses top-level service definitions under `services:` from a Docker Compose YAML file.
pub fn parse_compose_services(yaml: &str) -> Vec<ComposeServiceInfo> {
    let mut services = Vec::new();
    let mut in_services = false;
    let mut service_indent: Option<usize> = None;

    for raw_line in yaml.lines() {
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = line.chars().take_while(|c| *c == ' ').count();

        if !in_services {
            if indent == 0 && trimmed.starts_with("services:") {
                in_services = true;
            }
            continue;
        }

        // Left the top-level `services:` section.
        if indent == 0 {
            break;
        }

        if let Some(svc_ind) = service_indent {
            if indent == svc_ind {
                if let Some(name) = parse_yaml_map_key(trimmed) {
                    services.push(ComposeServiceInfo {
                        name,
                        has_ports: false,
                    });
                }
            } else if indent > svc_ind {
                if trimmed.starts_with("ports:") {
                    if let Some(last) = services.last_mut() {
                        last.has_ports = true;
                    }
                }
            }
        } else if let Some(name) = parse_yaml_map_key(trimmed) {
            service_indent = Some(indent);
            services.push(ComposeServiceInfo {
                name,
                has_ports: false,
            });
        }
    }

    services
}

fn parse_yaml_map_key(trimmed: &str) -> Option<String> {
    let (key, _) = trimmed.split_once(':')?;
    let clean = key.trim().trim_matches('"').trim_matches('\'');
    if clean.is_empty() || clean.starts_with('-') {
        return None;
    }
    if clean
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
    {
        Some(clean.to_string())
    } else {
        None
    }
}

/// Picks the best service to attach Traefik routes to in a multi-service Compose stack.
pub fn pick_routed_service(
    services: &[ComposeServiceInfo],
    preferred_names: &[&str],
) -> Option<String> {
    for pref in preferred_names {
        let p = pref.trim();
        if !p.is_empty() {
            if let Some(svc) = services.iter().find(|s| s.name.eq_ignore_ascii_case(p)) {
                return Some(svc.name.clone());
            }
        }
    }

    const COMMON_WEB: &[&str] = &["web", "app", "frontend", "api", "server", "client", "ui"];
    for candidate in COMMON_WEB {
        if let Some(svc) = services
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(candidate))
        {
            return Some(svc.name.clone());
        }
    }

    if let Some(svc) = services.iter().find(|s| s.has_ports) {
        return Some(svc.name.clone());
    }

    services.first().map(|s| s.name.clone())
}

/// Extracts unique required environment variable names using Compose `${VAR:?...}` syntax.
pub fn extract_required_compose_env_vars(yaml: &str) -> Vec<String> {
    let Ok(re) = Regex::new(r"\$\{([A-Za-z_][A-Za-z0-9_]*):\?[^}]*\}") else {
        return Vec::new();
    };
    let mut vars = Vec::new();
    for cap in re.captures_iter(yaml) {
        let name = cap[1].to_string();
        if !vars.contains(&name) {
            vars.push(name);
        }
    }
    vars
}

/// Generates a `compose.dockdeck.override.yml` that labels all services for DockDeck management
/// and attaches the routed service to the external Traefik proxy network with router labels.
pub fn generate_compose_override(
    slug: &str,
    base_domain: &str,
    services: &[ComposeServiceInfo],
    routed_service: Option<&str>,
    routes: &[ProjectRoute],
    limits: &ResourceLimits,
) -> AppResult<String> {
    validate_slug(slug)?;
    if !routes.is_empty() {
        validate_base_domain(base_domain)?;
    }

    let domain = base_domain.trim().to_ascii_lowercase();
    let net_name = if limits.proxy_network.trim().is_empty() {
        "proxy"
    } else {
        limits.proxy_network.trim()
    };
    let entrypoint = if limits.traefik_entrypoint.trim().is_empty() {
        "web"
    } else {
        limits.traefik_entrypoint.trim()
    };

    let mut yaml = String::new();
    yaml.push_str("# Managed by DockDeck — Compose stack routing & project label override.\n");
    yaml.push_str("services:\n");

    let has_literal_root = routes
        .iter()
        .any(|r| normalize_subdomain(&r.subdomain) == "root");

    for svc in services {
        yaml.push_str(&format!("  {}:\n", svc.name));
        let is_routed = routed_service.is_some_and(|r| r == svc.name) && !routes.is_empty();
        if is_routed {
            yaml.push_str("    networks:\n");
            yaml.push_str("      - default\n");
            yaml.push_str(&format!("      - {}\n", net_name));
        }
        yaml.push_str("    labels:\n");
        yaml.push_str(&format!("      - \"dockdeck.project={}\"\n", slug));
        if is_routed {
            yaml.push_str("      - \"traefik.enable=true\"\n");
            yaml.push_str(&format!("      - \"traefik.docker.network={}\"\n", net_name));
            for route in routes {
                validate_subdomain(&route.subdomain)?;
                validate_port(route.internal_port)?;
                let sub = normalize_subdomain(&route.subdomain);
                let router_id = if sub.is_empty() {
                    if has_literal_root {
                        format!("{}-apex-root", slug)
                    } else {
                        format!("{}-root", slug)
                    }
                } else {
                    format!("{}-{}", slug, sub)
                };
                let fqdn = format_route_fqdn(&sub, &domain);
                yaml.push_str(&format!(
                    "      - \"traefik.http.routers.{router_id}.rule=Host(`{fqdn}`)\"\n"
                ));
                yaml.push_str(&format!(
                    "      - \"traefik.http.routers.{router_id}.entrypoints={entrypoint}\"\n"
                ));
                yaml.push_str(&format!(
                    "      - \"traefik.http.routers.{router_id}.service={router_id}\"\n"
                ));
                yaml.push_str(&format!(
                    "      - \"traefik.http.services.{router_id}.loadbalancer.server.port={}\"\n",
                    route.internal_port
                ));
                if let Some(rl) = &limits.rate_limit {
                    push_ratelimit_labels(&mut yaml, &router_id, rl);
                }
            }
        }
    }

    if routed_service.is_some() && !routes.is_empty() {
        yaml.push_str("\nnetworks:\n");
        yaml.push_str(&format!("  {}:\n", net_name));
        yaml.push_str("    external: true\n");
    }

    Ok(yaml)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_route(sub: &str, svc: &str, port: i64) -> ProjectRoute {
        ProjectRoute {
            id: 1,
            project_id: 1,
            subdomain: sub.to_string(),
            container_service: svc.to_string(),
            internal_port: port,
        }
    }

    #[test]
    fn test_generate_multi_route_traefik_compose() {
        let routes = vec![
            sample_route("app", "web", 8000),
            sample_route("ws", "web", 8080),
        ];

        let limits = ResourceLimits {
            memory_limit_mb: Some(512),
            cpu_limit: "1.5".to_string(),
            ..Default::default()
        };
        let out = generate_simple_compose("kitarai", "amirdevs.org", &routes, &limits).unwrap();

        assert!(out.contains("image: ${IMAGE_NAME}:${IMAGE_TAG:-latest}"));
        assert!(!out.contains("container_name:"));
        assert!(out.contains("stop_grace_period: 10s"));
        assert!(out.contains("env_file:\n      - .env"));
        assert!(out.contains("restart: unless-stopped"));
        assert!(out.contains("mem_limit: 512m"));
        assert!(out.contains("cpus: 1.5"));
        assert!(out.contains("external: true"));
        assert!(out.contains("traefik.http.routers.kitarai-app.rule=Host(`app.amirdevs.org`)"));
        assert!(out.contains("traefik.http.routers.kitarai-app.entrypoints=web"));
        assert!(out.contains("traefik.http.services.kitarai-app.loadbalancer.server.port=8000"));
        assert!(out.contains("traefik.http.routers.kitarai-ws.rule=Host(`ws.amirdevs.org`)"));
        assert!(out.contains("traefik.http.services.kitarai-ws.loadbalancer.server.port=8080"));
    }

    #[test]
    fn test_generate_simple_compose_emits_cf_connecting_ip_ratelimit() {
        let routes = vec![sample_route("api", "app", 8000)];
        let limits = ResourceLimits {
            rate_limit: Some(RateLimitOptions {
                enabled: true,
                avg: 20,
                burst: 60,
            }),
            ..Default::default()
        };
        let out = generate_simple_compose("myapp", "example.com", &routes, &limits).unwrap();
        assert!(out.contains("traefik.http.middlewares.myapp-api-rl.ratelimit.average=20"));
        assert!(out.contains("traefik.http.middlewares.myapp-api-rl.ratelimit.burst=60"));
        assert!(out.contains("traefik.http.middlewares.myapp-api-rl.ratelimit.sourcecriterion.requestheadername=CF-Connecting-IP"));
        assert!(out.contains("traefik.http.routers.myapp-api.middlewares=myapp-api-rl"));
    }

    #[test]
    fn test_generate_ratelimit_override_preserves_existing_middlewares() {
        let custom = r#"services:
  web:
    image: nginx:alpine
    labels:
      - "traefik.enable=true"
      - "traefik.http.routers.myweb.rule=Host(`a.example.com`)"
      - "traefik.http.routers.myweb.middlewares=auth@file"
  worker:
    image: busybox
"#;
        let rl = RateLimitOptions {
            enabled: true,
            avg: 25,
            burst: 75,
        };
        let out = generate_ratelimit_override_yaml(custom, &rl).expect("override generated");
        assert!(out.contains("  web:"));
        assert!(!out.contains("  worker:"));
        assert!(out.contains("traefik.http.middlewares.myweb-rl.ratelimit.average=25"));
        assert!(out.contains("traefik.http.middlewares.myweb-rl.ratelimit.burst=75"));
        assert!(out.contains("traefik.http.middlewares.myweb-rl.ratelimit.sourcecriterion.requestheadername=CF-Connecting-IP"));
        assert!(out.contains("traefik.http.routers.myweb.middlewares=auth@file,myweb-rl"));

        assert!(generate_ratelimit_override_yaml(custom, &RateLimitOptions { enabled: false, avg: 25, burst: 75 }).is_none());
    }

    #[test]
    fn test_generate_ratelimit_override_map_style_comments_and_non_labels() {
        let custom = r#"services: # main services
    web: # frontend
      image: nginx:alpine
      environment:
        - "NOTE=traefik.http.routers.fake.rule=Host(`x`)"
      labels:
        traefik.http.routers.webmap.middlewares: "auth@file" # keep auth
        traefik.http.routers.webmap.rule: "Host(`b.example.com`)"
    api:
      image: node:20
      labels:
        - "traefik.http.routers.api.middlewares=cors@file" # require cors
"#;
        let rl = RateLimitOptions {
            enabled: true,
            avg: 15,
            burst: 45,
        };
        let out = generate_ratelimit_override_yaml(custom, &rl).expect("override");
        assert!(out.contains("traefik.http.routers.webmap.middlewares=auth@file,webmap-rl"));
        assert!(out.contains("traefik.http.routers.api.middlewares=cors@file,api-rl"));
        assert!(!out.contains("fake"));
        assert!(!out.contains("# keep auth"));
        assert!(!out.contains("# require cors"));
    }

    #[test]
    fn test_generate_root_domain_traefik_compose() {
        let routes = vec![sample_route("", "app", 5678)];
        let limits = ResourceLimits::default();
        let out = generate_simple_compose("n8n", "amirdevs.org", &routes, &limits).unwrap();

        assert!(out.contains("traefik.http.routers.n8n-root.rule=Host(`amirdevs.org`)"));
        assert!(out.contains("traefik.http.routers.n8n-root.service=n8n-root"));
        assert!(out.contains("traefik.http.services.n8n-root.loadbalancer.server.port=5678"));
        assert!(!out.contains("Host(`.amirdevs.org`)"));
    }

    #[test]
    fn test_rejects_empty_routes_and_invalid_slug() {
        let none = ResourceLimits::default();
        assert!(generate_simple_compose("kitarai", "amirdevs.org", &[], &none).is_err());
        let routes = vec![sample_route("app", "web", 8000)];
        assert!(generate_simple_compose("../bad", "amirdevs.org", &routes, &none).is_err());
        let unlimited = generate_simple_compose("kitarai", "amirdevs.org", &routes, &none).unwrap();
        assert!(!unlimited.contains("mem_limit:"));
        assert!(!unlimited.contains("cpus:"));
    }

    #[test]
    fn test_parse_compose_services_and_override_clipforge_style() {
        let compose = r#"
services:
  db:
    image: postgres:16-alpine
    restart: unless-stopped
  redis:
    image: redis:7-alpine
  web:
    build:
      context: ./apps/web
    ports:
      - "3000:3000"
    environment:
      INTERNAL_API_SECRET: ${INTERNAL_API_SECRET:?Set INTERNAL_API_SECRET in .env}
  worker:
    build:
      context: ./services/worker
    environment:
      INTERNAL_API_SECRET: ${INTERNAL_API_SECRET:?Set INTERNAL_API_SECRET in .env}

volumes:
  clipforge_pg:
"#;
        let svcs = parse_compose_services(compose);
        let names: Vec<&str> = svcs.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["db", "redis", "web", "worker"]);
        assert!(svcs[2].has_ports);
        assert!(!svcs[0].has_ports);

        let routed = pick_routed_service(&svcs, &["app"]);
        assert_eq!(routed.as_deref(), Some("web"));

        let required = extract_required_compose_env_vars(compose);
        assert_eq!(required, vec!["INTERNAL_API_SECRET".to_string()]);

        let routes = vec![sample_route("clip", "app", 3000)];
        let override_yml = generate_compose_override(
            "clipforge",
            "amirdevs.org",
            &svcs,
            routed.as_deref(),
            &routes,
            &ResourceLimits::default(),
        )
        .unwrap();

        assert!(override_yml.contains("dockdeck.project=clipforge"));
        assert!(override_yml.contains("traefik.http.routers.clipforge-clip.rule=Host(`clip.amirdevs.org`)"));
        assert!(override_yml.contains("traefik.http.services.clipforge-clip.loadbalancer.server.port=3000"));
        assert!(override_yml.contains("external: true"));
        // Only web joins default + proxy; db stays internal.
        let web_section = override_yml.split("  web:\n").nth(1).unwrap();
        assert!(web_section.contains("      - default\n      - proxy\n"));
        let db_section = override_yml
            .split("  db:\n")
            .nth(1)
            .unwrap()
            .split("  redis:\n")
            .next()
            .unwrap();
        assert!(!db_section.contains("traefik.enable=true"));
    }
}
