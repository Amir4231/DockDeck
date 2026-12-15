use std::collections::BTreeMap;

use crate::error::{AppError, AppResult};
use crate::models::ProjectRoute;
use crate::services::validation::{
    format_route_fqdn, normalize_subdomain, validate_base_domain, validate_port,
    validate_service_name, validate_slug, validate_subdomain,
};

#[derive(Debug, Clone)]
pub struct ResourceLimits {
    pub memory_limit_mb: Option<i64>,
    pub cpu_limit: String,
    pub proxy_network: String,
    pub traefik_entrypoint: String,
}

impl Default for ResourceLimits {
    fn default() -> Self {
        Self {
            memory_limit_mb: None,
            cpu_limit: String::new(),
            proxy_network: "proxy".to_string(),
            traefik_entrypoint: "web".to_string(),
        }
    }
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
        }
    }

    yaml.push_str("\nnetworks:\n");
    yaml.push_str(&format!("  {}:\n", net_name));
    yaml.push_str("    external: true\n");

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
}
