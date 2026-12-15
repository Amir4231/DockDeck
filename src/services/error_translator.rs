/// Translates raw Docker, GHCR, GitHub Actions, and Compose errors into plain-English fix hints.
pub fn translate_deploy_error(raw: &str) -> Option<String> {
    let lower = raw.to_ascii_lowercase();

    if lower.contains("resource not accessible by personal access token")
        || (lower.contains("403") && lower.contains("workflow"))
    {
        return Some(
            "GitHub token is missing the `workflow` or `repo` scope required to commit `.github/workflows/dockdeck.yml` and trigger builds. Reconnect GitHub with `repo`, `workflow`, `read:packages`, and `write:packages` scopes."
                .into(),
        );
    }

    if lower.contains("protected branch") || lower.contains("branch protection") {
        return Some(
            "GitHub blocked committing `.github/workflows/dockdeck.yml` because the target branch is protected. Either allow bypass or add the workflow file manually from the Settings tab."
                .into(),
        );
    }

    if lower.contains("workflow does not have 'workflow_dispatch'")
        || lower.contains("workflow disabled")
    {
        return Some(
            "GitHub Actions workflows are disabled on this repository or missing `workflow_dispatch`. Enable GitHub Actions in the repository's Settings -> Actions."
                .into(),
        );
    }

    if (lower.contains(".docker/config.json") || lower.contains("error saving credentials"))
        && lower.contains("permission denied")
    {
        return Some(
            "Docker could not write its registry credentials file under `$HOME/.docker/config.json` (often blocked when systemd `ProtectHome=true` is enabled). Set `DOCKER_CONFIG=/srv/apps/.docker` in `/srv/dockdeck/.env` and restart `homelab-panel`, or upgrade to the latest DockDeck binary which automatically uses `{APPS_DIR}/.docker`."
                .into(),
        );
    }

    if lower.contains("denied")
        && (lower.contains("ghcr.io")
            || lower.contains("unauthorized")
            || lower.contains("permission_denied"))
    {
        return Some(
            "GHCR authentication failed: either the package is private or your token is missing the `read:packages` scope. Check your GitHub / Registry credentials in Settings."
                .into(),
        );
    }

    if lower.contains("manifest unknown")
        || (lower.contains("not found") && lower.contains("ghcr.io"))
    {
        return Some(
            "Image tag not found in registry: verify the image name is all lowercase (e.g. `ghcr.io/owner/repo`) and that the GitHub Actions build pushed successfully."
                .into(),
        );
    }

    if lower.contains("network proxy declared as external")
        || (lower.contains("network") && lower.contains("proxy") && lower.contains("not found"))
    {
        return Some(
            "External Docker network `proxy` does not exist yet. Create it once in Settings -> Infrastructure or run `docker network create proxy`."
                .into(),
        );
    }

    if lower.contains("cannot connect to the docker daemon")
        || lower.contains("permission denied while trying to connect to the docker daemon")
    {
        return Some(
            "Docker daemon is unreachable or permission was denied on `/var/run/docker.sock`. Ensure Docker is running and your user is in the `docker` group."
                .into(),
        );
    }

    if lower.contains("no space left on device") {
        return Some(
            "Host disk is full. Check Telemetry and reclaim space with `docker system prune -af`."
                .into(),
        );
    }

    if lower.contains("port is already allocated") || lower.contains("address already in use") {
        return Some(
            "A host port conflict occurred. In Simple Image mode, Traefik routes traffic over the internal `proxy` network without binding host ports."
                .into(),
        );
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_translates_ghcr_denied_and_missing_network() {
        let ghcr = translate_deploy_error(
            "Error response from daemon: Head https://ghcr.io/v2/amir/app/manifests/latest: denied",
        )
        .expect("should translate ghcr denied");
        assert!(ghcr.contains("read:packages"));

        let net = translate_deploy_error("network proxy declared as external, but could not be found")
            .expect("should translate missing proxy network");
        assert!(net.contains("docker network create proxy"));

        let wf = translate_deploy_error("Resource not accessible by personal access token (403)")
            .expect("should translate PAT workflow scope");
        assert!(wf.contains("workflow"));

        let cfg_perm = translate_deploy_error(
            "docker login ghcr.io failed: WARNING: Error loading config file: open /home/amir/.docker/config.json: permission denied error saving credentials: mkdir /home/amir: permission denied",
        )
        .expect("should translate ProtectHome docker config permission error");
        assert!(cfg_perm.contains("DOCKER_CONFIG"));
        assert!(!cfg_perm.contains("read:packages"));
    }
}
