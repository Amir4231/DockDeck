#!/usr/bin/env bash
set -euo pipefail

# DockDeck Detached Root Full-VPS Migration Worker
# Installed to /usr/local/sbin/dockdeck-migrate-worker (root:root, 0755)
# Invoked exclusively by /usr/local/sbin/dockdeck-sysctl-helper.

if ! command -v python3 >/dev/null 2>&1; then
  echo "python3 is required for dockdeck-migrate-worker" >&2
  exit 3
fi

exec python3 - "$@" <<'PYEOF'
import datetime
import fcntl
import json
import os
import pty
import re
import select
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

DATA_DIR = Path("/srv/dockdeck")
MIG_DIR = DATA_DIR / "migration"
STATUS_FILE = MIG_DIR / "status.json"
LOG_FILE = MIG_DIR / "migrate.log"
STANDBY_FLAG = MIG_DIR / "standby.flag"
ROLLBACK_FILE = MIG_DIR / "rollback-state.json"
RUN_ROOT = Path("/run/dockdeck-migrate")
LOCK_FILE = RUN_ROOT / "lock"
ACTIVE_JOB_FILE = RUN_ROOT / "active-job"
SERVICE_FILE = Path("/etc/systemd/system/homelab-panel.service")
ENV_FILE = DATA_DIR / ".env"

EXCLUDED_AUTO = [
    "ThinkPad/laptop hardware units (dockdeck-battery-thresholds.service, lid/backlight configs)",
    "OS kernel, bootloader, network interfaces, and MAC identities",
    "SSH host keys (/etc/ssh/ssh_host_*)",
    "Tailscale node identity state (/var/lib/tailscale) — installed fresh on target",
]

STAGES_TEMPLATE = [
    ("bootstrap_ssh", "Bootstrap temp SSH key"),
    ("install_base", "Install Docker, Traefik deps & Tailscale"),
    ("preseed_images", "Pre-pull & stream Docker images"),
    ("stop_and_snapshot", "Stop old apps & snapshot SQLite"),
    ("stream_transfer", "Stream data, compose & volumes over SSH"),
    ("apply_domain_and_tailscale", "Apply domain, Cloudflare & Tailscale"),
    ("start_and_verify", "Start target stacks & verify health"),
    ("finalize_cutover", "Finalize cutover & lock standby"),
]

ALLOWED_VOL_NAME = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$")
ALLOWED_UNIT_NAME = re.compile(r"^[A-Za-z0-9@._-]{1,120}\.(service|timer)$")


def utc_now():
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def read_panel_owner():
    user = "root"
    group = "root"
    if SERVICE_FILE.exists():
        text = SERVICE_FILE.read_text(errors="ignore")
        m_u = re.search(r"^User=(\S+)", text, re.M)
        m_g = re.search(r"^Group=(\S+)", text, re.M)
        if m_u:
            user = m_u.group(1)
        if m_g:
            group = m_g.group(1)
        else:
            group = user
    return user, group


def chown_panel(path, mode=None):
    user, group = read_panel_owner()
    try:
        shutil.chown(str(path), user=user, group=group)
    except Exception:
        pass
    if mode is not None:
        try:
            os.chmod(str(path), mode)
        except Exception:
            pass


def atomic_write_json(path, data, mode=0o644):
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(path.suffix + ".tmp")
    tmp.write_text(json.dumps(data, indent=2))
    chown_panel(tmp, mode=mode)
    tmp.replace(path)


def ensure_mig_dir():
    MIG_DIR.mkdir(parents=True, exist_ok=True)
    chown_panel(MIG_DIR, mode=0o750)


def write_standby(active, reason=""):
    ensure_mig_dir()
    if active:
        atomic_write_json(
            STANDBY_FLAG,
            {"active": True, "reason": reason, "updated_at": utc_now()},
            mode=0o644,
        )
    else:
        try:
            STANDBY_FLAG.unlink()
        except FileNotFoundError:
            pass


def read_env_value(key, default=""):
    if not ENV_FILE.exists():
        return default
    for line in ENV_FILE.read_text(errors="ignore").splitlines():
        s = line.strip()
        if not s or s.startswith("#"):
            continue
        if s.startswith(f"{key}="):
            return s.split("=", 1)[1].strip().strip('"').strip("'")
    return default


def is_allowed_extra_dir(raw_path):
    if not raw_path or ".." in raw_path or "\x00" in raw_path:
        return False
    p = Path(raw_path)
    if not p.is_absolute() or p.is_symlink() or not p.is_dir():
        return False
    try:
        resolved = str(p.resolve(strict=True))
    except Exception:
        return False
    for prefix, excluded in [("/srv/", {"/srv/dockdeck", "/srv/apps"}), ("/opt/", {"/opt/containerd"})]:
        if resolved.startswith(prefix):
            rest = resolved[len(prefix):]
            if rest and "/" not in rest and resolved not in excluded:
                return True
    return False


def is_allowed_unit_name(name):
    if not name or "/" in name or ".." in name:
        return False
    if name in ("homelab-panel.service", "dockdeck-battery-thresholds.service"):
        return False
    return bool(ALLOWED_UNIT_NAME.match(name))


def dir_size_bytes(path_str):
    p = Path(path_str)
    if not p.exists():
        return 0
    try:
        out = subprocess.check_output(
            ["du", "-sx", "--block-size=1", "--", str(p)],
            stderr=subprocess.DEVNULL,
            text=True,
            timeout=15,
        ).strip()
        return int(out.split()[0])
    except Exception:
        return 0


def run_cmd(args, check=False, timeout=None, stdin_bytes=None):
    return subprocess.run(
        args,
        input=stdin_bytes,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=timeout,
        check=check,
    )


def docker_available():
    try:
        return run_cmd(["docker", "info"], timeout=8).returncode == 0
    except Exception:
        return False


def list_containers(all_containers=True):
    if not docker_available():
        return []
    args = ["docker", "ps", "--format", "{{json .}}"]
    if all_containers:
        args.insert(2, "-a")
    r = run_cmd(args, timeout=15)
    if r.returncode != 0:
        return []
    out = []
    for line in r.stdout.decode(errors="ignore").splitlines():
        line = line.strip()
        if line:
            try:
                out.append(json.loads(line))
            except Exception:
                pass
    return out


def inspect_container(cid):
    r = run_cmd(["docker", "inspect", cid], timeout=15)
    if r.returncode != 0:
        return None
    try:
        arr = json.loads(r.stdout.decode(errors="ignore"))
        return arr[0] if arr else None
    except Exception:
        return None


def list_custom_networks():
    if not docker_available():
        return []
    r = run_cmd(["docker", "network", "ls", "--format", "{{.Name}}"], timeout=10)
    if r.returncode != 0:
        return []
    nets = []
    for name in [x.strip() for x in r.stdout.decode(errors="ignore").splitlines() if x.strip()]:
        if name in ("bridge", "host", "none"):
            continue
        ir = run_cmd(["docker", "network", "inspect", name], timeout=10)
        if ir.returncode != 0:
            continue
        try:
            info = json.loads(ir.stdout.decode(errors="ignore"))[0]
            nets.append({
                "name": name,
                "driver": info.get("Driver") or "bridge",
                "internal": bool(info.get("Internal", False)),
            })
        except Exception:
            pass
    return nets


def is_dockdeck_managed_inspect(info):
    labels = (info.get("Config") or {}).get("Labels") or {}
    wd = labels.get("com.docker.compose.project.working_dir", "")
    if wd.startswith("/srv/apps/"):
        return True
    if "dockdeck.project" in labels or "dockdeck.managed" in labels:
        return True
    return False


def detect_local_images(containers):
    local = {}
    for c in containers:
        img = c.get("Image", "").strip()
        if not img or img.startswith("sha256:"):
            continue
        is_local = img.startswith("dockdeck/")
        if not is_local:
            r = run_cmd(["docker", "image", "inspect", "--format", "{{json .RepoDigests}}", img], timeout=8)
            if r.returncode == 0:
                try:
                    digests = json.loads(r.stdout.decode(errors="ignore").strip() or "[]")
                    if not digests:
                        is_local = True
                except Exception:
                    pass
        if is_local:
            sr = run_cmd(["docker", "image", "inspect", "--format", "{{.Size}}", img], timeout=8)
            size = 0
            if sr.returncode == 0:
                try:
                    size = int(sr.stdout.decode(errors="ignore").strip())
                except Exception:
                    size = 0
            local[img] = size
    return local


def detect_hermes_paths():
    found = []
    candidates = [Path("/root/.hermes")]
    home_root = Path("/home")
    if home_root.is_dir():
        for entry in home_root.iterdir():
            h = entry / ".hermes"
            if h.is_dir():
                candidates.append(h)
    for c in candidates:
        if c.is_dir():
            found.append(str(c))
    return found


def detect_hermes_units():
    units = []
    sys_dir = Path("/etc/systemd/system")
    if sys_dir.is_dir():
        for f in sys_dir.iterdir():
            if f.is_file() and "hermes" in f.name.lower() and f.name.endswith(".service"):
                units.append(str(f))
    return units


def detect_custom_systemd_units():
    units = []
    sys_dir = Path("/etc/systemd/system")
    if not sys_dir.is_dir():
        return units
    skip_exact = {
        "homelab-panel.service",
        "dockdeck-battery-thresholds.service",
        "docker.service",
        "containerd.service",
        "tailscaled.service",
        "ssh.service",
        "sshd.service",
        "cloudflared.service",
    }
    for f in sorted(sys_dir.iterdir()):
        if not f.is_file() or f.is_symlink():
            continue
        if not (f.name.endswith(".service") or f.name.endswith(".timer")):
            continue
        if f.name in skip_exact or f.name.startswith("dockdeck-migrate-") or "hermes" in f.name.lower():
            continue
        txt = f.read_text(errors="ignore")
        if "dockdeck-sysctl-helper" in txt or "battery" in f.name.lower() or "thinkpad" in f.name.lower():
            continue
        units.append(str(f))
    return units


def detect_cloudflared():
    res = {"container": None, "systemd": False, "config_paths": []}
    for c in list_containers(all_containers=True):
        name = (c.get("Names") or "").lower()
        img = (c.get("Image") or "").lower()
        if "cloudflared" in name or "cloudflared" in img:
            res["container"] = c.get("Names", "")
    r = run_cmd(["systemctl", "is-enabled", "cloudflared.service"], timeout=5)
    if r.returncode == 0:
        res["systemd"] = True
    for p in ["/etc/cloudflared", "/root/.cloudflared"]:
        if Path(p).exists():
            res["config_paths"].append(p)
    if Path("/home").is_dir():
        for entry in Path("/home").iterdir():
            cp = entry / ".cloudflared"
            if cp.exists():
                res["config_paths"].append(str(cp))
    return res


def generate_standalone_compose(info):
    """Generates a deterministic docker-compose.yml (JSON-in-YAML compatible) from docker inspect for pure docker-run containers."""
    name = (info.get("Name") or "app").lstrip("/")
    cfg = info.get("Config") or {}
    hcfg = info.get("HostConfig") or {}
    net_settings = (info.get("NetworkSettings") or {}).get("Networks") or {}

    svc = {
        "image": cfg.get("Image", ""),
        "container_name": name,
        "restart": ((hcfg.get("RestartPolicy") or {}).get("Name") or "unless-stopped"),
    }
    if cfg.get("Env"):
        svc["environment"] = list(cfg["Env"])
    if cfg.get("User"):
        svc["user"] = cfg["User"]
    if cfg.get("WorkingDir"):
        svc["working_dir"] = cfg["WorkingDir"]
    if cfg.get("Entrypoint"):
        svc["entrypoint"] = cfg["Entrypoint"]
    if cfg.get("Cmd"):
        svc["command"] = cfg["Cmd"]
    if cfg.get("Labels"):
        svc["labels"] = dict(cfg["Labels"])

    ports = []
    for cport, bindings in (hcfg.get("PortBindings") or {}).items():
        if not bindings:
            continue
        for b in bindings:
            hip = b.get("HostIp") or ""
            hp = b.get("HostPort") or ""
            if hp:
                ports.append(f"{hip}:{hp}:{cport}" if hip else f"{hp}:{cport}")
    if ports:
        svc["ports"] = ports

    volumes = []
    for m in info.get("Mounts") or []:
        mtype = m.get("Type")
        dst = m.get("Destination")
        rw = bool(m.get("RW", True))
        suffix = "" if rw else ":ro"
        if mtype == "volume" and m.get("Name"):
            volumes.append(f"{m['Name']}:{dst}{suffix}")
        elif mtype == "bind" and m.get("Source"):
            volumes.append(f"{m['Source']}:{dst}{suffix}")
    if volumes:
        svc["volumes"] = volumes

    networks_top = {}
    svc_nets = []
    for nname in sorted(net_settings.keys()):
        if nname in ("bridge", "host", "none"):
            if nname == "host":
                svc["network_mode"] = "host"
            continue
        svc_nets.append(nname)
        networks_top[nname] = {"external": True}
    if svc_nets and "network_mode" not in svc:
        svc["networks"] = svc_nets

    compose_obj = {"services": {re.sub(r"[^a-zA-Z0-9_-]", "_", name): svc}}
    if networks_top:
        compose_obj["networks"] = networks_top
    # Valid JSON is valid YAML 1.2 for Docker Compose v2 — zero escaping bugs!
    return json.dumps(compose_obj, indent=2) + "\n"


def rewrite_domain_text(text, old_domain, new_domain):
    old_n = old_domain.strip().strip(".").lower()
    new_n = new_domain.strip().strip(".").lower()
    if not old_n or not new_n or old_n == new_n:
        return text, False
    pattern = re.compile(r"(?<![A-Za-z0-9-])" + re.escape(old_n) + r"(?![A-Za-z0-9.-])", re.I)
    new_text, count = pattern.subn(new_n, text)
    return new_text, count > 0


def rewrite_traefik_hosts_text(text, old_domain, new_domain, dual_host):
    old_n = old_domain.strip().strip(".").lower()
    new_n = new_domain.strip().strip(".").lower()
    if not old_n or not new_n or old_n == new_n:
        return text, []
    mappings = []
    host_re = re.compile(r"Host\(`([A-Za-z0-9._-]+)`\)")
    out_lines = []
    for line in text.splitlines(keepends=True):
        if "Host(`" not in line:
            out_lines.append(line)
            continue
        def _rep(m):
            host = m.group(1)
            hl = host.lower()
            if hl != old_n and not hl.endswith("." + old_n):
                return m.group(0)
            nh, changed = rewrite_domain_text(host, old_n, new_n)
            if not changed:
                return m.group(0)
            if dual_host and f"Host(`{nh}`)" in line:
                return m.group(0)
            pair = (hl, nh)
            if pair not in mappings:
                mappings.append(pair)
            return f"Host(`{nh}`) || Host(`{host}`)" if dual_host else f"Host(`{nh}`)"
        out_lines.append(host_re.sub(_rep, line))
    return "".join(out_lines), mappings


def cmd_scan():
    items = []
    total = 0

    core_size = dir_size_bytes("/srv/dockdeck")
    items.append({
        "id": "dockdeck_core",
        "category": "core",
        "label": "DockDeck Core, SQLite DB & MASTER_KEY",
        "detail": "/srv/dockdeck (.env, dockdeck.db snapshot, traefik rules), binary, systemd & helpers",
        "size_bytes": core_size,
        "locked": True,
        "selected_by_default": True,
    })
    total += core_size

    apps_size = dir_size_bytes("/srv/apps")
    if Path("/srv/apps").exists():
        items.append({
            "id": "dockdeck_apps",
            "category": "apps",
            "label": "DockDeck Apps & Bind Mounts (/srv/apps)",
            "detail": "All compose stacks, 0600 .env files, app data, and registry auth",
            "size_bytes": apps_size,
            "locked": False,
            "selected_by_default": True,
        })
        total += apps_size

    containers = list_containers(all_containers=True)
    if docker_available():
        vr = run_cmd(["docker", "volume", "ls", "--format", "{{.Name}}"], timeout=10)
        if vr.returncode == 0:
            for vname in [x.strip() for x in vr.stdout.decode(errors="ignore").splitlines() if x.strip()]:
                if re.fullmatch(r"[0-9a-f]{64}", vname) or not ALLOWED_VOL_NAME.match(vname):
                    continue
                mp = f"/var/lib/docker/volumes/{vname}/_data"
                vsize = dir_size_bytes(mp)
                items.append({
                    "id": f"vol:{vname}",
                    "category": "volumes",
                    "label": f"Volume: {vname}",
                    "detail": "Docker named volume (stopped cleanly before stream)",
                    "size_bytes": vsize,
                    "locked": False,
                    "selected_by_default": True,
                })
                total += vsize

    for c in containers:
        cid = c.get("ID", "")
        name = c.get("Names", "")
        if not ALLOWED_VOL_NAME.match(name):
            continue
        info = inspect_container(cid)
        if not info or is_dockdeck_managed_inspect(info):
            continue
        labels = (info.get("Config") or {}).get("Labels") or {}
        wd = labels.get("com.docker.compose.project.working_dir", "")
        detail = f"Compose: {wd}" if wd else f"Image: {c.get('Image', '')} (Compose spec reconstructed)"
        extra_size = dir_size_bytes(wd) if (wd and not wd.startswith("/srv/apps") and not wd.startswith("/srv/dockdeck")) else 0
        items.append({
            "id": f"ctr:{name}",
            "category": "standalone",
            "label": f"Container: {name}",
            "detail": detail,
            "size_bytes": extra_size,
            "locked": False,
            "selected_by_default": True,
        })
        total += extra_size

    local_imgs = detect_local_images(containers)
    local_imgs_bytes = sum(local_imgs.values())
    if local_imgs:
        items.append({
            "id": "local_images",
            "category": "images",
            "label": f"Local-only Docker images ({len(local_imgs)})",
            "detail": "Streamed via docker save before downtime: " + ", ".join(sorted(local_imgs.keys())[:5]),
            "size_bytes": local_imgs_bytes,
            "locked": False,
            "selected_by_default": True,
        })
        total += local_imgs_bytes

    cfd = detect_cloudflared()
    if cfd["systemd"] or cfd["config_paths"]:
        cf_size = sum(dir_size_bytes(p) for p in cfd["config_paths"])
        items.append({
            "id": "cloudflared_host",
            "category": "ingress",
            "label": "Cloudflare Tunnel (host service & credentials)",
            "detail": ", ".join(cfd["config_paths"]) or "systemd cloudflared.service",
            "size_bytes": cf_size,
            "locked": False,
            "selected_by_default": True,
        })
        total += cf_size

    hermes_paths = detect_hermes_paths()
    hermes_units = detect_hermes_units()
    if hermes_paths or hermes_units:
        hsize = sum(dir_size_bytes(p) for p in hermes_paths)
        items.append({
            "id": "hermes_agent",
            "category": "extras",
            "label": "Hermes Agent & service unit",
            "detail": ", ".join(hermes_paths + hermes_units),
            "size_bytes": hsize,
            "locked": False,
            "selected_by_default": True,
        })
        total += hsize

    cron_spool = Path("/var/spool/cron/crontabs")
    if cron_spool.is_dir() and any(cron_spool.iterdir()):
        items.append({
            "id": "extra:crontabs",
            "category": "extras",
            "label": "User crontabs (/var/spool/cron/crontabs)",
            "detail": "Scheduled cron jobs",
            "size_bytes": dir_size_bytes(str(cron_spool)),
            "locked": False,
            "selected_by_default": True,
        })
    for base in [Path("/srv"), Path("/opt")]:
        if not base.is_dir():
            continue
        for entry in sorted(base.iterdir()):
            if not is_allowed_extra_dir(str(entry)):
                continue
            items.append({
                "id": f"dir:{entry}",
                "category": "extras",
                "label": f"Directory: {entry}",
                "detail": "Custom host directory",
                "size_bytes": dir_size_bytes(str(entry)),
                "locked": False,
                "selected_by_default": False,
            })
    for unit_path in detect_custom_systemd_units():
        name = Path(unit_path).name
        if not is_allowed_unit_name(name):
            continue
        items.append({
            "id": f"unit:{name}",
            "category": "extras",
            "label": f"Systemd unit: {name}",
            "detail": unit_path,
            "size_bytes": 0,
            "locked": False,
            "selected_by_default": False,
        })

    print(json.dumps({
        "helper_ready": True,
        "current_domain": read_env_value("DEFAULT_BASE_DOMAIN", ""),
        "total_estimated_bytes": total,
        "local_images_bytes": local_imgs_bytes,
        "items": items,
        "excluded_auto": EXCLUDED_AUTO,
    }))


def ssh_with_password_pty(cmd, password, timeout=45):
    pid, fd = pty.fork()
    if pid == 0:
        os.execvp(cmd[0], cmd)
    buf = b""
    sent = False
    deadline = time.time() + timeout
    timed_out = False
    try:
        while time.time() < deadline:
            r, _, _ = select.select([fd], [], [], 0.25)
            if fd in r:
                try:
                    chunk = os.read(fd, 4096)
                except OSError:
                    break
                if not chunk:
                    break
                buf += chunk
                low = buf.lower()
                if not sent and (b"password:" in low or b"passphrase" in low):
                    os.write(fd, (password + "\n").encode())
                    sent = True
                    buf = b""
        else:
            timed_out = True
    finally:
        try:
            os.close(fd)
        except OSError:
            pass

    if timed_out:
        try:
            os.kill(pid, signal.SIGTERM)
            time.sleep(0.5)
            wp, status = os.waitpid(pid, os.WNOHANG)
            if wp == 0:
                os.kill(pid, signal.SIGKILL)
                _, status = os.waitpid(pid, 0)
        except Exception:
            status = 124 << 8
        return 124, "SSH password prompt timed out"

    _, status = os.waitpid(pid, 0)
    code = os.waitstatus_to_exitcode(status)
    return code, buf.decode(errors="ignore")


def bootstrap_temp_key(host, port, user, password, work_dir):
    key_path = work_dir / "id_ed25519"
    known_hosts = work_dir / "known_hosts"
    tag = f"dockdeck-migrate-{work_dir.name}"
    run_cmd(["ssh-keygen", "-t", "ed25519", "-N", "", "-C", tag, "-f", str(key_path)], check=True, timeout=15)
    pub = (work_dir / "id_ed25519.pub").read_text().strip()
    remote_script = (
        "umask 077; mkdir -p ~/.ssh; touch ~/.ssh/authorized_keys; chmod 600 ~/.ssh/authorized_keys; "
        f"grep -qF {shlex.quote(tag)} ~/.ssh/authorized_keys || printf '%s\\n' {shlex.quote(pub)} >> ~/.ssh/authorized_keys; echo KEY_OK"
    )
    ssh_cmd = [
        "ssh",
        "-p", str(port),
        "-o", "StrictHostKeyChecking=accept-new",
        "-o", f"UserKnownHostsFile={known_hosts}",
        "-o", "PubkeyAuthentication=no",
        "-o", "ConnectTimeout=12",
        "-o", "NumberOfPasswordPrompts=1",
        f"{user}@{host}",
        remote_script,
    ]
    code, out = ssh_with_password_pty(ssh_cmd, password, timeout=35)
    if code != 0 or "KEY_OK" not in out:
        raise RuntimeError(f"SSH password login failed (code {code}). Check IP, port, username, and password.")
    fp = ""
    if known_hosts.exists():
        fr = run_cmd(["ssh-keygen", "-lf", str(known_hosts)], timeout=5)
        if fr.returncode == 0 and fr.stdout.strip():
            fp = fr.stdout.decode(errors="ignore").strip().splitlines()[0]
    return key_path, known_hosts, tag, fp


def ssh_base_args(host, port, user, key_path, known_hosts, connect_timeout=15):
    return [
        "ssh",
        "-i", str(key_path),
        "-p", str(port),
        "-o", "BatchMode=yes",
        "-o", "StrictHostKeyChecking=accept-new",
        "-o", f"UserKnownHostsFile={known_hosts}",
        "-o", f"ConnectTimeout={connect_timeout}",
        "-o", "ServerAliveInterval=15",
        "-o", "ServerAliveCountMax=3",
        f"{user}@{host}",
    ]


def ssh_exec(host, port, user, key_path, known_hosts, remote_cmd, timeout=300, stdin_bytes=None):
    return run_cmd(
        ssh_base_args(host, port, user, key_path, known_hosts) + [remote_cmd],
        timeout=timeout,
        stdin_bytes=stdin_bytes,
    )


def remove_temp_key(host, port, user, key_path, known_hosts, tag):
    if not key_path or not key_path.exists() or not tag:
        return
    qtag = shlex.quote(tag)
    cmd = (
        f"if [ -f ~/.ssh/authorized_keys ]; then "
        f"(grep -vF {qtag} ~/.ssh/authorized_keys > ~/.ssh/authorized_keys.tmp || [ $? -eq 1 ]) "
        f"&& chmod 600 ~/.ssh/authorized_keys.tmp "
        f"&& mv -f ~/.ssh/authorized_keys.tmp ~/.ssh/authorized_keys; fi"
    )
    try:
        ssh_exec(host, port, user, key_path, known_hosts, cmd, timeout=15)
    except Exception:
        pass


def gather_target_facts(host, port, user, key_path, known_hosts):
    probe_script = r"""set -e
OS_ID=$(. /etc/os-release 2>/dev/null && echo "$ID" || echo "unknown")
OS_NAME=$(. /etc/os-release 2>/dev/null && echo "$PRETTY_NAME" || uname -s)
ARCH=$(uname -m)
CPU=$(nproc 2>/dev/null || echo 1)
RAM_MB=$(awk '/MemTotal/{print int($2/1024)}' /proc/meminfo 2>/dev/null || echo 0)
DISK_FREE=$(df -B1 / | awk 'NR==2{print $4}')
HAS_DOCKER=$(command -v docker >/dev/null 2>&1 && echo true || echo false)
HAS_DOCKDECK=$( [ -f /srv/dockdeck/dockdeck.db ] || [ -f /usr/local/bin/dockdeck ] && echo true || echo false )
NET_OK=$(curl -fsS --max-time 6 https://get.docker.com >/dev/null 2>&1 && echo true || echo false)
SUDO_OK=$( [ "$(id -u)" -eq 0 ] || sudo -n true 2>/dev/null && echo true || echo false )
printf '{"os_id":"%s","os_name":"%s","arch":"%s","cpu_cores":%s,"ram_total_mb":%s,"disk_free_bytes":%s,"docker_installed":%s,"dockdeck_exists":%s,"internet_ok":%s,"sudo_nopass":%s}\n' \
  "$OS_ID" "$OS_NAME" "$ARCH" "$CPU" "$RAM_MB" "$DISK_FREE" "$HAS_DOCKER" "$HAS_DOCKDECK" "$NET_OK" "$SUDO_OK"
"""
    r = ssh_exec(host, port, user, key_path, known_hosts, "sh -s", timeout=30, stdin_bytes=probe_script.encode())
    if r.returncode != 0:
        raise RuntimeError("Target system probe failed: " + r.stderr.decode(errors="ignore").strip())
    facts = json.loads(r.stdout.decode(errors="ignore").strip().splitlines()[-1])
    if user != "root" and not facts.get("sudo_nopass"):
        raise RuntimeError(
            f"User '{user}' requires a sudo password. Use SSH user 'root' or temporarily grant NOPASSWD sudo for migration."
        )
    return facts


def cmd_preflight():
    req = json.loads(sys.stdin.read() or "{}")
    host = req.get("target_host", "").strip()
    port = int(req.get("ssh_port", 22))
    user = req.get("ssh_user", "root").strip()
    password = req.get("ssh_password", "")
    required_bytes = int(req.get("required_bytes", 0))
    required_with_headroom = int(required_bytes * 1.5) + (2 * 1024 * 1024 * 1024)

    def _redact(s):
        return s.replace(password, "[REDACTED]") if (password and len(password) >= 4) else s

    with tempfile.TemporaryDirectory(prefix="dd-pf-", dir="/run" if Path("/run").is_dir() else None) as td:
        wd = Path(td)
        os.chmod(wd, 0o700)
        key_path = None
        known_hosts = wd / "known_hosts"
        tag = ""
        try:
            key_path, known_hosts, tag, fp = bootstrap_temp_key(host, port, user, password, wd)
            facts = gather_target_facts(host, port, user, key_path, known_hosts)
            warnings = []
            ok = True
            if facts["os_id"] not in ("debian", "ubuntu"):
                ok = False
                warnings.append(f"Unsupported OS '{facts['os_name']}' — Debian or Ubuntu is required.")
            if facts["arch"] != "x86_64":
                ok = False
                warnings.append(f"Target architecture is '{facts['arch']}' — prebuilt DockDeck binaries target x86_64.")
            if facts["disk_free_bytes"] < required_with_headroom:
                ok = False
                warnings.append(
                    f"Low free disk on target: {facts['disk_free_bytes'] // (1024**3)} GiB free vs "
                    f"{required_with_headroom // (1024**3)} GiB recommended (1.5x transfer + 2 GiB headroom)."
                )
            if facts["ram_total_mb"] < 900:
                warnings.append(f"Target RAM is {facts['ram_total_mb']} MB — 1 GB+ recommended for Docker workloads.")
            if facts["dockdeck_exists"]:
                warnings.append("An existing DockDeck installation was detected on the target VPS (overwrite confirmation required).")
            if not facts["internet_ok"]:
                warnings.append("Could not reach https://get.docker.com from target VPS; package install may fail.")
            print(json.dumps({
                "ok": ok,
                "os_name": facts["os_name"],
                "os_id": facts["os_id"],
                "arch": facts["arch"],
                "cpu_cores": facts["cpu_cores"],
                "ram_total_mb": facts["ram_total_mb"],
                "disk_free_bytes": facts["disk_free_bytes"],
                "required_bytes": required_with_headroom,
                "docker_installed": facts["docker_installed"],
                "dockdeck_exists": facts["dockdeck_exists"],
                "internet_ok": facts["internet_ok"],
                "host_fingerprint": fp,
                "warnings": warnings,
                "error": None if ok else "; ".join(warnings),
            }))
        except Exception as e:
            print(json.dumps({"ok": False, "error": _redact(str(e)), "warnings": []}))
        finally:
            remove_temp_key(host, port, user, key_path, known_hosts, tag)


def cf_request(method, path, token, payload=None):
    url = f"https://api.cloudflare.com/client/v4{path}"
    headers = {
        "Authorization": f"Bearer {token}",
        "Content-Type": "application/json",
    }
    data = json.dumps(payload).encode() if payload is not None else None
    req = urllib.request.Request(url, data=data, headers=headers, method=method)
    try:
        with urllib.request.urlopen(req, timeout=20) as resp:
            return json.loads(resp.read().decode(errors="ignore"))
    except urllib.error.HTTPError as e:
        body = e.read().decode(errors="ignore")
        try:
            return json.loads(body)
        except Exception:
            return {"success": False, "errors": [{"message": f"HTTP {e.code}: {body[:200]}"}]}
    except (urllib.error.URLError, TimeoutError, OSError) as e:
        return {"success": False, "errors": [{"message": f"Network error talking to Cloudflare API: {e}"}]}


def find_local_tunnel_id():
    bases = ["/etc/cloudflared", "/root/.cloudflared"]
    if Path("/home").is_dir():
        bases += [str(p / ".cloudflared") for p in Path("/home").iterdir() if p.is_dir()]
    for base in bases:
        bp = Path(base)
        if not bp.is_dir():
            continue
        for f in bp.glob("*.json"):
            if re.fullmatch(r"[0-9a-f-]{36}", f.stem):
                return f.stem
    return ""


def sync_cloudflare_dns(new_domain, old_domain, dual_host, token, hostnames):
    if not token:
        return {"zone_status": "error", "nameservers": [], "updated_records": [], "tunnel_updated": False, "message": "No Cloudflare token provided."}
    zr = cf_request("GET", f"/zones?name={urllib.parse.quote(new_domain)}", token)
    if not zr.get("success"):
        err = (zr.get("errors") or [{}])[0].get("message", "Cloudflare API rejected the token.")
        return {"zone_status": "error", "nameservers": [], "updated_records": [], "tunnel_updated": False, "message": err}
    zones = zr.get("result") or []
    if not zones:
        cr = cf_request("POST", "/zones", token, {"name": new_domain, "jump_start": False})
        if not cr.get("success"):
            err = (cr.get("errors") or [{}])[0].get("message", "Zone not found and could not be created (check Zone:Edit permission).")
            return {"zone_status": "error", "nameservers": [], "updated_records": [], "tunnel_updated": False, "message": err}
        zone = cr.get("result") or {}
    else:
        zone = zones[0]
    zone_id = zone.get("id", "")
    status = zone.get("status", "pending")
    nameservers = zone.get("name_servers") or []
    account_id = (zone.get("account") or {}).get("id", "")
    if status != "active":
        return {
            "zone_status": "pending",
            "nameservers": nameservers,
            "updated_records": [],
            "tunnel_updated": False,
            "message": "Set these 2 nameservers in Exabytes Client Area, then click Re-check / Sync DNS once active.",
        }
    tunnel_id = find_local_tunnel_id()
    updated = []
    tunnel_updated = False
    clean_new_hosts = sorted({
        h.strip().lower() for h in hostnames
        if h.strip() and (h.strip().lower() == new_domain or h.strip().lower().endswith(f".{new_domain}"))
    })
    if tunnel_id:
        cname_target = f"{tunnel_id}.cfargotunnel.com"
        for hn in clean_new_hosts:
            existing = cf_request("GET", f"/zones/{zone_id}/dns_records?type=CNAME&name={urllib.parse.quote(hn)}", token)
            recs = (existing.get("result") or []) if existing.get("success") else []
            body = {"type": "CNAME", "name": hn, "content": cname_target, "proxied": True, "ttl": 1}
            if recs:
                rr = cf_request("PUT", f"/zones/{zone_id}/dns_records/{recs[0]['id']}", token, body)
            else:
                rr = cf_request("POST", f"/zones/{zone_id}/dns_records", token, body)
            if rr.get("success"):
                updated.append(hn)
        if account_id:
            cfg = cf_request("GET", f"/accounts/{account_id}/cfd_tunnel/{tunnel_id}/configurations", token)
            if cfg.get("success"):
                ingress = ((cfg.get("result") or {}).get("config") or {}).get("ingress") or []
                catch_all = [r for r in ingress if not r.get("hostname")]
                named = [r for r in ingress if r.get("hostname")]
                existing_hosts = {r["hostname"].lower() for r in named}
                for hn in clean_new_hosts:
                    if hn not in existing_hosts:
                        named.append({"hostname": hn, "service": "http://traefik:80"})
                if not dual_host and old_domain:
                    named = [
                        r for r in named
                        if not (r["hostname"].lower() == old_domain or r["hostname"].lower().endswith(f".{old_domain}"))
                    ]
                if not catch_all:
                    catch_all = [{"service": "http_status:404"}]
                up = cf_request(
                    "PUT",
                    f"/accounts/{account_id}/cfd_tunnel/{tunnel_id}/configurations",
                    token,
                    {"config": {"ingress": named + catch_all}},
                )
                tunnel_updated = bool(up.get("success"))
    return {
        "zone_status": "active",
        "nameservers": nameservers,
        "updated_records": updated,
        "tunnel_updated": tunnel_updated,
        "message": f"Synced {len(updated)} proxied CNAME record(s) on Cloudflare." if updated else "Zone is active on Cloudflare. Verify tunnel hostnames manually if tunnel ID uses TUNNEL_TOKEN.",
    }


def cmd_sync_dns():
    req = json.loads(sys.stdin.read() or "{}")
    res = sync_cloudflare_dns(
        req.get("new_domain", "").strip().lower(),
        req.get("old_domain", "").strip().lower(),
        bool(req.get("dual_host", True)),
        req.get("cloudflare_token", "").strip(),
        req.get("hostnames") or [],
    )
    print(json.dumps(res))


def order_stack_priority(label):
    low = label.lower()
    if any(k in low for k in ("postgres", "mariadb", "mysql", "mongo", "redis", "-db", "database")):
        return 0
    if "traefik" in low:
        return 1
    if "cloudflared" in low:
        return 3
    return 2


class MigrationRunner:
    def __init__(self, job_id):
        self.job_id = job_id
        self.job_dir = RUN_ROOT / job_id
        self.job_file = self.job_dir / "job.json"
        self.cancel_flag = self.job_dir / "cancel.flag"
        self.job = json.loads(self.job_file.read_text())
        # Delete job.json immediately so secrets exist only in RAM after load
        try:
            self.job_file.unlink()
        except FileNotFoundError:
            pass
        self.secrets = [
            s for s in [
                self.job.get("ssh_password", ""),
                self.job.get("cloudflare_token", ""),
                self.job.get("tailscale_auth_key", ""),
            ] if s
        ]
        self.host = self.job["target_host"]
        self.port = int(self.job.get("ssh_port", 22))
        self.user = self.job.get("ssh_user", "root")
        self.password = self.job["ssh_password"]
        self.selected = set(self.job.get("selected_ids") or [])
        self.domain_mode = self.job.get("domain_mode", "keep")
        self.old_domain = (self.job.get("old_domain") or read_env_value("DEFAULT_BASE_DOMAIN", "")).strip().lower()
        self.new_domain = (self.job.get("new_domain") or "").strip().lower()
        self.dual_host = bool(self.job.get("dual_host", True))
        self.rewrite_env_urls = bool(self.job.get("rewrite_env_urls", True))
        self.cf_token = (self.job.get("cloudflare_token") or "").strip()
        self.ts_key = (self.job.get("tailscale_auth_key") or "").strip()
        self.overwrite_existing = bool(self.job.get("overwrite_existing", False))
        self.key_path = None
        self.known_hosts = self.job_dir / "known_hosts"
        self.key_tag = ""
        self.target_started_services = False
        self.state = {
            "status": "running",
            "job_id": job_id,
            "target_host": self.host,
            "started_at": utc_now(),
            "updated_at": utc_now(),
            "current_stage": "bootstrap_ssh",
            "past_downtime": False,
            "target_panel_url": "",
            "tailscale_ip": "",
            "tailscale_login_hint": "",
            "stages": [{"id": sid, "label": lbl, "status": "pending", "detail": ""} for sid, lbl in STAGES_TEMPLATE],
            "error": None,
            "dns": None,
            "skipped_items": EXCLUDED_AUTO,
            "changed_env_keys": [],
            "health_summary": [],
        }

    def redact(self, msg):
        out = str(msg)
        for sec in self.secrets:
            if len(sec) >= 4:
                out = out.replace(sec, "[REDACTED]")
        return out

    def log(self, msg):
        ensure_mig_dir()
        line = f"[{utc_now()}] {self.redact(msg)}\n"
        with open(LOG_FILE, "a") as f:
            f.write(line)
        chown_panel(LOG_FILE, mode=0o644)

    def save_status(self):
        ensure_mig_dir()
        self.state["updated_at"] = utc_now()
        atomic_write_json(STATUS_FILE, self.state, mode=0o644)

    def set_stage(self, stage_id, status, detail=""):
        self.state["current_stage"] = stage_id
        for st in self.state["stages"]:
            if st["id"] == stage_id:
                st["status"] = status
                if detail:
                    st["detail"] = self.redact(detail)
        self.save_status()

    def sudo_prefix(self):
        return "" if self.user == "root" else "sudo -n "

    def ssh(self, cmd, timeout=600, stdin_bytes=None):
        return ssh_exec(self.host, self.port, self.user, self.key_path, self.known_hosts, cmd, timeout=timeout, stdin_bytes=stdin_bytes)

    def stream_tar_to_target(self, tar_args, remote_dest="/", label="files"):
        ssh_cmd = ssh_base_args(self.host, self.port, self.user, self.key_path, self.known_hosts)
        comp = "zstd" if shutil.which("zstd") else "gzip"
        comp_args = [comp, "-T0", "-q"] if comp == "zstd" else [comp, "-1"]
        decomp = "zstd -d -q" if comp == "zstd" else "gzip -d"
        qdest = shlex.quote(remote_dest)
        # Preserve numeric owner for Docker volumes; allow name-based mapping for home/crontab dirs
        extract_flag = "--numeric-owner " if "--numeric-owner" in tar_args else ""
        remote_inner = f"mkdir -p {qdest} && {decomp} | tar {extract_flag}-xpf - -C {qdest}"
        remote_cmd = f"{self.sudo_prefix()}sh -c {shlex.quote(remote_inner)}"
        self.log(f"Streaming {label} via tar | {comp} | ssh...")
        tar_p = subprocess.Popen(tar_args, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        comp_p = subprocess.Popen(comp_args, stdin=tar_p.stdout, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        tar_p.stdout.close()
        ssh_p = subprocess.Popen(ssh_cmd + [remote_cmd], stdin=comp_p.stdout, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        comp_p.stdout.close()
        _, ssh_err = ssh_p.communicate(timeout=3600)
        _, comp_err = comp_p.communicate(timeout=30)
        _, tar_err = tar_p.communicate(timeout=30)
        if tar_p.returncode not in (0, 1):
            raise RuntimeError(f"Local tar failed for {label}: {tar_err.decode(errors='ignore').strip()}")
        if comp_p.returncode != 0:
            raise RuntimeError(f"Compression failed for {label}: {comp_err.decode(errors='ignore').strip()}")
        if ssh_p.returncode != 0:
            raise RuntimeError(f"SSH stream failed for {label}: {ssh_err.decode(errors='ignore').strip()}")

    def stream_file_to_target(self, local_path, remote_path, mode="0644"):
        ssh_cmd = ssh_base_args(self.host, self.port, self.user, self.key_path, self.known_hosts)
        qremote = shlex.quote(remote_path)
        qdir = shlex.quote(str(Path(remote_path).parent))
        remote_inner = f"mkdir -p {qdir} && cat > {qremote} && chmod {shlex.quote(mode)} {qremote}"
        remote_cmd = f"{self.sudo_prefix()}sh -c {shlex.quote(remote_inner)}"
        with open(local_path, "rb") as f:
            proc = subprocess.run(ssh_cmd + [remote_cmd], stdin=f, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=600)
        if proc.returncode != 0:
            raise RuntimeError(f"Failed streaming file {local_path}: {proc.stderr.decode(errors='ignore').strip()}")

    def stop_target_safely(self):
        script = """set -e
systemctl stop cloudflared.service 2>/dev/null || true
for u in /etc/systemd/system/*hermes*.service; do [ -f "$u" ] && systemctl stop "$(basename "$u")" 2>/dev/null || true; done
systemctl stop homelab-panel.service 2>/dev/null || true
if command -v docker >/dev/null 2>&1; then
  docker info >/dev/null 2>&1
  RUNNING=$(docker ps -q)
  if [ -n "$RUNNING" ]; then
    docker stop -t 20 $RUNNING >/dev/null
  fi
  [ -z "$(docker ps -q)" ]
fi
echo TARGET_STOPPED_OK
"""
        try:
            r = self.ssh(f"{self.sudo_prefix()}sh -s", timeout=90, stdin_bytes=script.encode())
            return r.returncode == 0 and b"TARGET_STOPPED_OK" in r.stdout
        except Exception:
            return False

    def check_cancelled(self):
        if self.cancel_flag.exists():
            try:
                self.cancel_flag.unlink()
            except Exception:
                pass
            raise RuntimeError("CANCELLED_BY_OPERATOR")

    def rewrite_target_files_domain(self, target_compose_dirs):
        py_script = """
import json, pathlib, re, sys
cfg = json.loads(sys.stdin.read())
old_n = cfg["old_domain"].strip().strip(".").lower()
new_n = cfg["new_domain"].strip().strip(".").lower()
dual = bool(cfg["dual_host"])
host_re = re.compile(r"Host\\(`([A-Za-z0-9._-]+)`\\)")
dom_re = re.compile(r"(?<![A-Za-z0-9-])" + re.escape(old_n) + r"(?![A-Za-z0-9.-])", re.I)

def rewrite_traefik(text):
    out = []
    for line in text.splitlines(keepends=True):
        if "Host(`" not in line:
            out.append(line)
            continue
        def _rep(m):
            h = m.group(1)
            hl = h.lower()
            if hl != old_n and not hl.endswith("." + old_n):
                return m.group(0)
            nh = dom_re.sub(new_n, h)
            if dual and f"Host(`{nh}`)" in line:
                return m.group(0)
            return f"Host(`{nh}`) || Host(`{h}`)" if dual else f"Host(`{nh}`)"
        out.append(host_re.sub(_rep, line))
    return "".join(out)

# Update .env DEFAULT_BASE_DOMAIN & PUBLIC_URL
env_p = pathlib.Path("/srv/dockdeck/.env")
if env_p.exists():
    lines = env_p.read_text(errors="ignore").splitlines()
    new_lines = []
    for ln in lines:
        if ln.startswith("DEFAULT_BASE_DOMAIN="):
            new_lines.append(f"DEFAULT_BASE_DOMAIN={new_n}")
        elif ln.startswith("PUBLIC_URL="):
            val = ln.split("=", 1)[1]
            new_lines.append("PUBLIC_URL=" + dom_re.sub(new_n, val))
        else:
            new_lines.append(ln)
    env_p.write_text("\\n".join(new_lines) + "\\n")

# Rewrite compose files & Traefik dynamic YAMLs
yaml_files = []
for d in cfg.get("compose_dirs", []):
    dp = pathlib.Path(d)
    for fn in ("compose.yml", "compose.yaml", "docker-compose.yml", "docker-compose.yaml"):
        fp = dp / fn
        if fp.is_file():
            yaml_files.append(fp)
traefik_dir = pathlib.Path("/srv/dockdeck/traefik")
if traefik_dir.is_dir():
    yaml_files.extend(traefik_dir.glob("*.yml"))
    yaml_files.extend(traefik_dir.glob("*.yaml"))
for fp in yaml_files:
    txt = fp.read_text(errors="ignore")
    updated = rewrite_traefik(txt)
    if updated != txt:
        fp.write_text(updated)

# Rewrite local cloudflared config.yml ingress hostnames (keep old alongside new if dual_host)
for cf_base in ["/etc/cloudflared", "/root/.cloudflared"] + ([str(p / ".cloudflared") for p in pathlib.Path("/home").iterdir() if p.is_dir()] if pathlib.Path("/home").is_dir() else []):
    cf_cfg = pathlib.Path(cf_base) / "config.yml"
    if not cf_cfg.is_file():
        continue
    raw = cf_cfg.read_text(errors="ignore")
    if old_n not in raw.lower():
        continue
    lines = raw.splitlines()
    out = []
    i = 0
    while i < len(lines):
        ln = lines[i]
        m = re.match(r"^(\\s*-\\s*hostname:\\s*)(\\S+)\\s*$", ln)
        if m and (m.group(2).lower() == old_n or m.group(2).lower().endswith("." + old_n)):
            nh = dom_re.sub(new_n, m.group(2))
            out.append(f"{m.group(1)}{nh}")
            if dual and i + 1 < len(lines):
                out.append(lines[i + 1])
                out.append(ln)
                out.append(lines[i + 1])
                i += 2
                continue
        else:
            out.append(ln)
        i += 1
    cf_cfg.write_text("\\n".join(out) + "\\n")
print("REWRITE_FILES_OK")
"""
        payload = json.dumps({
            "old_domain": self.old_domain,
            "new_domain": self.new_domain,
            "dual_host": self.dual_host,
            "compose_dirs": target_compose_dirs,
        })
        cmd = f"{self.sudo_prefix()}python3 -c {shlex.quote(py_script)}"
        r = self.ssh(cmd, timeout=60, stdin_bytes=payload.encode())
        if r.returncode != 0 or b"REWRITE_FILES_OK" not in r.stdout:
            raise RuntimeError("Target file domain rewrite failed: " + r.stderr.decode(errors="ignore"))

    def run(self):
        ensure_mig_dir()
        try:
            LOG_FILE.write_text("")
            chown_panel(LOG_FILE, mode=0o644)
        except Exception:
            pass

        try:
            # Stage 1: bootstrap_ssh
            self.set_stage("bootstrap_ssh", "running", f"Connecting to {self.user}@{self.host}:{self.port}")
            self.log(f"Bootstrapping temporary Ed25519 SSH key on {self.host}:{self.port}")
            self.key_path, self.known_hosts, self.key_tag, fp = bootstrap_temp_key(
                self.host, self.port, self.user, self.password, self.job_dir
            )
            self.log(f"SSH key verified (fingerprint: {fp})")
            facts = gather_target_facts(self.host, self.port, self.user, self.key_path, self.known_hosts)
            if facts["os_id"] not in ("debian", "ubuntu"):
                raise RuntimeError(f"Unsupported OS '{facts['os_name']}' — Debian or Ubuntu is required.")
            if facts["arch"] != "x86_64":
                raise RuntimeError(f"Target architecture '{facts['arch']}' unsupported (requires x86_64).")
            if facts["dockdeck_exists"] and not self.overwrite_existing:
                raise RuntimeError("Existing DockDeck detected on target VPS. Confirm overwrite in Step 2 preflight.")
            self.set_stage("bootstrap_ssh", "done", "Temp SSH key & target facts verified")
            self.check_cancelled()

            # Stage 2: install_base
            self.set_stage("install_base", "running", "Installing Docker, base tools, Tailscale & networks")
            panel_user, panel_group = read_panel_owner()
            cfd = detect_cloudflared()
            need_cf = "true" if cfd["systemd"] else "false"
            custom_nets = list_custom_networks()
            net_cmds = "\n".join(
                f"docker network inspect {shlex.quote(n['name'])} >/dev/null 2>&1 || "
                f"docker network create --driver {shlex.quote(n['driver'])} "
                f"{'--internal ' if n['internal'] else ''}{shlex.quote(n['name'])} >/dev/null"
                for n in custom_nets
            )
            base_script = f"""set -e
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq curl tar gzip zstd sqlite3 jq rsync ca-certificates openssl >/dev/null
if ! id -u {shlex.quote(panel_user)} >/dev/null 2>&1; then
  useradd -m -s /bin/bash {shlex.quote(panel_user)}
fi
if ! command -v docker >/dev/null 2>&1; then
  curl -fsSL https://get.docker.com | sh >/dev/null
fi
usermod -aG docker {shlex.quote(panel_user)} 2>/dev/null || true
if getent group systemd-journal >/dev/null 2>&1; then
  usermod -aG systemd-journal {shlex.quote(panel_user)} 2>/dev/null || true
fi
if ! command -v tailscale >/dev/null 2>&1; then
  curl -fsSL https://tailscale.com/install.sh | sh >/dev/null
fi
if [ "{need_cf}" = "true" ] && ! command -v cloudflared >/dev/null 2>&1; then
  curl -fsSL https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-linux-amd64 -o /usr/local/bin/cloudflared
  chmod 0755 /usr/local/bin/cloudflared
fi
docker network inspect proxy >/dev/null 2>&1 || docker network create proxy >/dev/null
{net_cmds}
echo BASE_OK
"""
            r = self.ssh(f"{self.sudo_prefix()}sh -s", timeout=900, stdin_bytes=base_script.encode())
            if r.returncode != 0 or b"BASE_OK" not in r.stdout:
                raise RuntimeError("Target base install failed: " + r.stderr.decode(errors="ignore")[-400:])
            self.log(f"Base stack ready ({len(custom_nets)} custom Docker network(s) ensured)")
            self.set_stage("install_base", "done", "Docker & base stack ready")
            self.check_cancelled()

            # Stage 3: preseed_images
            self.set_stage("preseed_images", "running", "Pre-pulling & streaming Docker images")
            containers = list_containers(all_containers=True)
            local_imgs = detect_local_images(containers)
            pull_imgs = sorted({
                c.get("Image", "").strip() for c in containers
                if c.get("Image", "").strip()
                and c.get("Image", "").strip() not in local_imgs
                and not c.get("Image", "").startswith("sha256:")
            })
            if pull_imgs:
                self.log(f"Pre-pulling {len(pull_imgs)} registry image(s) on target before downtime...")
                pull_script = "\n".join(f"docker pull {shlex.quote(img)} || true" for img in pull_imgs)
                self.ssh(f"{self.sudo_prefix()}sh -s", timeout=1200, stdin_bytes=pull_script.encode())
            if local_imgs and ("local_images" in self.selected or not self.selected):
                img_list = sorted(local_imgs.keys())
                self.log(f"Streaming {len(img_list)} local-only image(s) via docker save | ssh docker load...")
                ssh_cmd = ssh_base_args(self.host, self.port, self.user, self.key_path, self.known_hosts)
                comp = "zstd" if shutil.which("zstd") else "gzip"
                comp_args = [comp, "-T0", "-q"] if comp == "zstd" else [comp, "-1"]
                decomp = "zstd -d -q" if comp == "zstd" else "gzip -d"
                p1 = subprocess.Popen(["docker", "save"] + img_list, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                p2 = subprocess.Popen(comp_args, stdin=p1.stdout, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                p1.stdout.close()
                remote_inner = f"{decomp} | docker load"
                p3 = subprocess.Popen(
                    ssh_cmd + [f"{self.sudo_prefix()}sh -c {shlex.quote(remote_inner)}"],
                    stdin=p2.stdout,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                )
                p2.stdout.close()
                _, err3 = p3.communicate(timeout=2400)
                _, err2 = p2.communicate(timeout=30)
                _, err1 = p1.communicate(timeout=30)
                if p1.returncode != 0:
                    raise RuntimeError("docker save failed: " + err1.decode(errors="ignore"))
                if p2.returncode != 0:
                    raise RuntimeError("Image compression failed: " + err2.decode(errors="ignore"))
                if p3.returncode != 0:
                    raise RuntimeError("Target docker load failed: " + err3.decode(errors="ignore"))
            self.set_stage("preseed_images", "done", f"Pre-seeded {len(pull_imgs)} pulled + {len(local_imgs)} local image(s)")
            self.check_cancelled()

            # Stage 4: stop_and_snapshot
            self.set_stage("stop_and_snapshot", "running", "Entering standby & stopping old services")
            self.state["past_downtime"] = True
            write_standby(True, f"migration-{self.job_id}")
            running = list_containers(all_containers=False)
            running_names = [c.get("Names", "") for c in running if c.get("Names", "")]
            hermes_units = detect_hermes_units()
            hermes_active = [Path(u).name for u in hermes_units if run_cmd(["systemctl", "is-active", Path(u).name]).returncode == 0]
            cfd_active = run_cmd(["systemctl", "is-active", "cloudflared.service"]).returncode == 0

            restart_policies = {}
            compose_dirs_to_start = set()
            standalone_compose_dirs = set()
            standalone_reconstructed = {}
            standalone_binds = set()

            for cname in running_names:
                info = inspect_container(cname)
                if not info:
                    continue
                pol = ((info.get("HostConfig") or {}).get("RestartPolicy") or {}).get("Name", "")
                if pol:
                    restart_policies[cname] = pol
                labels = (info.get("Config") or {}).get("Labels") or {}
                wd = labels.get("com.docker.compose.project.working_dir", "")
                if is_dockdeck_managed_inspect(info):
                    if wd and Path(wd).is_dir() and "dockdeck_apps" in self.selected:
                        compose_dirs_to_start.add(wd)
                elif f"ctr:{cname}" in self.selected:
                    if wd and Path(wd).is_dir():
                        compose_dirs_to_start.add(wd)
                        if not wd.startswith("/srv/apps") and not wd.startswith("/srv/dockdeck"):
                            standalone_compose_dirs.add(wd)
                    else:
                        gen_dir = f"/srv/dockdeck/migrated-standalone/{cname}"
                        standalone_reconstructed[cname] = (gen_dir, generate_standalone_compose(info))
                        compose_dirs_to_start.add(gen_dir)
                    for m in info.get("Mounts") or []:
                        if m.get("Type") == "bind" and m.get("Source"):
                            src = m["Source"]
                            if (
                                src not in ("/var/run/docker.sock", "/etc/localtime", "/etc/timezone")
                                and not src.startswith("/srv/apps")
                                and not src.startswith("/srv/dockdeck")
                                and not src.startswith("/var/lib/tailscale")
                                and Path(src).exists()
                            ):
                                standalone_binds.add(src)

            atomic_write_json(
                ROLLBACK_FILE,
                {
                    "job_id": self.job_id,
                    "running_containers": running_names,
                    "restart_policies": restart_policies,
                    "hermes_active": hermes_active,
                    "cloudflared_active": cfd_active,
                    "created_at": utc_now(),
                },
                mode=0o644,
            )

            # Stop cloudflared -> hermes -> apps/standalone -> DBs
            if cfd_active:
                run_cmd(["systemctl", "stop", "cloudflared.service"], timeout=20)
            cf_ctr = cfd.get("container")
            if cf_ctr and cf_ctr in running_names:
                run_cmd(["docker", "stop", "-t", "20", cf_ctr], timeout=40)
            for hu in hermes_active:
                run_cmd(["systemctl", "stop", hu], timeout=20)
            remaining = [n for n in running_names if n != cf_ctr]
            if remaining:
                self.log(f"Stopping {len(remaining)} running container(s) cleanly (timeout 30s)...")
                sr_stop = run_cmd(["docker", "stop", "-t", "30"] + remaining, timeout=180)
                if sr_stop.returncode != 0:
                    raise RuntimeError("Failed stopping source containers cleanly: " + sr_stop.stderr.decode(errors="ignore"))

            snap_db = self.job_dir / "dockdeck-snapshot.db"
            sr = run_cmd(["sqlite3", str(DATA_DIR / "dockdeck.db"), f"VACUUM INTO {shlex.quote(str(snap_db))}"], timeout=120)
            if sr.returncode != 0:
                raise RuntimeError("SQLite VACUUM INTO snapshot failed: " + sr.stderr.decode(errors="ignore"))
            ic = run_cmd(["sqlite3", str(snap_db), "PRAGMA integrity_check;"], timeout=60)
            if ic.returncode != 0 or b"ok" not in ic.stdout.lower():
                raise RuntimeError("Snapshot SQLite integrity check failed!")
            self.log("Consistent SQLite snapshot created and passed integrity check")
            self.set_stage("stop_and_snapshot", "done", f"Stopped {len(running_names)} containers & verified SQLite")
            self.check_cancelled()

            # Stage 5: stream_transfer
            self.set_stage("stream_transfer", "running", "Streaming DockDeck, compose stacks, volumes & extras")
            core_paths = [
                "/usr/local/bin/dockdeck",
                "/usr/local/bin/dockdeck-doctor",
                "/usr/local/sbin/dockdeck-sysctl-helper",
                "/usr/local/sbin/dockdeck-migrate-worker",
                "/etc/systemd/system/homelab-panel.service",
                "/etc/sudoers.d/dockdeck-sysctl",
                "/srv/dockdeck/.env",
            ]
            if (DATA_DIR / "traefik").exists():
                core_paths.append("/srv/dockdeck/traefik")
            existing_core = [p for p in core_paths if Path(p).exists()]
            self.stream_tar_to_target(["tar", "-cf", "-"] + existing_core, "/", "DockDeck core")

            # Remove stale target WAL/SHM before streaming consistent snapshot DB
            self.ssh(f"{self.sudo_prefix()}rm -f /srv/dockdeck/dockdeck.db-wal /srv/dockdeck/dockdeck.db-shm", timeout=15)
            self.stream_file_to_target(snap_db, "/srv/dockdeck/dockdeck.db", mode="0644")

            if "dockdeck_apps" in self.selected and Path("/srv/apps").exists():
                self.stream_tar_to_target(["tar", "--numeric-owner", "-cf", "-", "/srv/apps"], "/", "/srv/apps")

            # Standalone Compose dirs & external bind mounts
            if standalone_compose_dirs:
                self.stream_tar_to_target(["tar", "--numeric-owner", "-cf", "-"] + sorted(standalone_compose_dirs), "/", "standalone compose dirs")
            if standalone_binds:
                self.stream_tar_to_target(["tar", "--numeric-owner", "-cf", "-"] + sorted(standalone_binds), "/", "standalone bind mounts")
            for cname, (gen_dir, yaml_text) in standalone_reconstructed.items():
                tmp_yaml = self.job_dir / f"standalone-{cname}.yml"
                tmp_yaml.write_text(yaml_text)
                self.stream_file_to_target(tmp_yaml, f"{gen_dir}/docker-compose.yml", mode="0644")

            # Named volumes (validated!)
            selected_vols = [s[4:] for s in self.selected if s.startswith("vol:") and ALLOWED_VOL_NAME.match(s[4:])]
            for vname in selected_vols:
                mp = f"/var/lib/docker/volumes/{vname}/_data"
                if Path(mp).exists():
                    self.ssh(f"{self.sudo_prefix()}docker volume create {shlex.quote(vname)} >/dev/null", timeout=20)
                    self.stream_tar_to_target(["tar", "--numeric-owner", "-cf", "-", "-C", mp, "."], mp, f"volume {vname}")

            # Host cloudflared
            if "cloudflared_host" in self.selected:
                cf_paths = [p for p in cfd["config_paths"] if Path(p).exists()]
                if cfd["systemd"] and Path("/etc/systemd/system/cloudflared.service").exists():
                    cf_paths.append("/etc/systemd/system/cloudflared.service")
                if cf_paths:
                    self.stream_tar_to_target(["tar", "-cf", "-"] + cf_paths, "/", "cloudflared")

            # Hermes Agent (name-based ownership to avoid Ubuntu UID 1000 collision!)
            hermes_dirs = []
            if "hermes_agent" in self.selected:
                hermes_dirs = [p for p in detect_hermes_paths() if Path(p).exists()]
                hp = hermes_dirs + [p for p in detect_hermes_units() if Path(p).exists()]
                if hp:
                    self.stream_tar_to_target(["tar", "-cf", "-"] + hp, "/", "Hermes Agent")
                for hd in hermes_dirs:
                    if hd.startswith(f"/home/{panel_user}/"):
                        self.ssh(f"{self.sudo_prefix()}chown -R {shlex.quote(panel_user)}:{shlex.quote(panel_group)} {shlex.quote(hd)}", timeout=60)

            # Host extras (strict allowlist!)
            if "extra:crontabs" in self.selected and Path("/var/spool/cron/crontabs").exists():
                self.stream_tar_to_target(["tar", "-cf", "-", "/var/spool/cron/crontabs"], "/", "crontabs")
            extra_dirs = [s[4:] for s in self.selected if s.startswith("dir:") and is_allowed_extra_dir(s[4:])]
            if extra_dirs:
                self.stream_tar_to_target(["tar", "--numeric-owner", "-cf", "-"] + extra_dirs, "/", "extra directories")
            extra_units = [
                f"/etc/systemd/system/{s[5:]}"
                for s in self.selected
                if s.startswith("unit:") and is_allowed_unit_name(s[5:]) and Path(f"/etc/systemd/system/{s[5:]}").is_file()
            ]
            if extra_units:
                self.stream_tar_to_target(["tar", "-cf", "-"] + extra_units, "/", "custom systemd units")

            # Ensure DockDeck ownership on target
            self.ssh(
                f"{self.sudo_prefix()}chown -R {shlex.quote(panel_user)}:{shlex.quote(panel_group)} /srv/dockdeck /srv/apps",
                timeout=120,
            )
            self.set_stage("stream_transfer", "done", "All selected files, compose stacks & volumes streamed")
            self.check_cancelled()

            # Stage 6: apply_domain_and_tailscale
            self.set_stage("apply_domain_and_tailscale", "running", "Applying domain rewrite, DNS & Tailscale")
            dns_state = {
                "mode": "keep",
                "domain": self.old_domain,
                "old_domain": self.old_domain,
                "dual_host": self.dual_host,
                "nameservers": [],
                "tunnel_id": find_local_tunnel_id(),
                "host_mappings": [],
                "updated_records": [],
                "message": "Kept existing domain and Cloudflare Tunnel unchanged.",
            }
            if self.domain_mode == "new" and self.new_domain:
                flags = [
                    "--db", "/srv/dockdeck/dockdeck.db",
                    "--env", "/srv/dockdeck/.env",
                    "--old", self.old_domain,
                    "--new", self.new_domain,
                ]
                if self.dual_host:
                    flags.append("--dual-host")
                if self.rewrite_env_urls:
                    flags.append("--rewrite-env-urls")
                rw = self.ssh(
                    f"{self.sudo_prefix()}/usr/local/bin/dockdeck migrate-rewrite-domain "
                    + " ".join(shlex.quote(x) for x in flags),
                    timeout=60,
                )
                if rw.returncode != 0:
                    raise RuntimeError("Target DB domain rewrite failed: " + rw.stderr.decode(errors="ignore"))
                report = json.loads(rw.stdout.decode(errors="ignore").strip().splitlines()[-1])
                self.state["changed_env_keys"] = report.get("changed_env_keys") or []
                mappings = report.get("host_mappings") or []

                # File-level rewrite: .env, compose.yml, Traefik dynamic YAML, local cloudflared config.yml
                self.rewrite_target_files_domain(sorted(compose_dirs_to_start))

                new_hosts = [m[1] for m in mappings if len(m) == 2]
                if self.cf_token:
                    try:
                        cf_res = sync_cloudflare_dns(self.new_domain, self.old_domain, self.dual_host, self.cf_token, new_hosts)
                        dns_state = {
                            "mode": "synced" if cf_res["zone_status"] == "active" else ("pending_nameservers" if cf_res["zone_status"] == "pending" else "error"),
                            "domain": self.new_domain,
                            "old_domain": self.old_domain,
                            "dual_host": self.dual_host,
                            "nameservers": cf_res.get("nameservers") or [],
                            "tunnel_id": find_local_tunnel_id(),
                            "host_mappings": mappings,
                            "updated_records": cf_res.get("updated_records") or [],
                            "message": cf_res.get("message", ""),
                        }
                    except Exception as cf_err:
                        dns_state = {
                            "mode": "error",
                            "domain": self.new_domain,
                            "old_domain": self.old_domain,
                            "dual_host": self.dual_host,
                            "nameservers": [],
                            "tunnel_id": find_local_tunnel_id(),
                            "host_mappings": mappings,
                            "updated_records": [],
                            "message": f"Cloudflare sync skipped (cutover continued): {self.redact(cf_err)}",
                        }
                else:
                    dns_state = {
                        "mode": "manual_checklist",
                        "domain": self.new_domain,
                        "old_domain": self.old_domain,
                        "dual_host": self.dual_host,
                        "nameservers": [],
                        "tunnel_id": find_local_tunnel_id(),
                        "host_mappings": mappings,
                        "updated_records": [],
                        "message": "Domain rewritten. Add the Exabytes domain to Cloudflare and point the listed hostnames to your tunnel.",
                    }
            self.state["dns"] = dns_state

            # Tailscale auth key passed via 0600 temp file (never argv!)
            ts_ip = ""
            if self.ts_key:
                tmp_ts = self.job_dir / "ts.key"
                tmp_ts.write_text(self.ts_key)
                self.stream_file_to_target(tmp_ts, "/run/dockdeck-ts.key", mode="0600")
                try:
                    tmp_ts.unlink()
                except FileNotFoundError:
                    pass
                tr = self.ssh(
                    f"{self.sudo_prefix()}sh -c 'trap \"rm -f /run/dockdeck-ts.key\" EXIT; "
                    f"tailscale up --authkey=file:/run/dockdeck-ts.key --ssh=false >/dev/null 2>&1 && "
                    f"tailscale ip -4 | head -n1'",
                    timeout=60,
                )
                if tr.returncode == 0:
                    ts_ip = tr.stdout.decode(errors="ignore").strip()
            bind_val = f"{ts_ip}:9000" if ts_ip else "127.0.0.1:9000"
            bind_py = (
                "import pathlib, re, sys\n"
                "bv = sys.stdin.read().strip()\n"
                "p = pathlib.Path('/srv/dockdeck/.env')\n"
                "s = p.read_text(errors='ignore')\n"
                "s = re.sub(r'^BIND_ADDR=.*$', f'BIND_ADDR={bv}', s, flags=re.M)\n"
                "s = re.sub(r'^PANEL_TAILSCALE_URL=.*$', f'PANEL_TAILSCALE_URL=http://{bv}', s, flags=re.M)\n"
                "p.write_text(s)\n"
            )
            br = self.ssh(
                f"{self.sudo_prefix()}python3 -c {shlex.quote(bind_py)}",
                timeout=20,
                stdin_bytes=bind_val.encode(),
            )
            if br.returncode != 0:
                raise RuntimeError("Failed updating target BIND_ADDR: " + br.stderr.decode(errors="ignore"))
            self.state["tailscale_ip"] = ts_ip
            self.state["target_panel_url"] = f"http://{bind_val}"
            if not ts_ip:
                self.state["tailscale_login_hint"] = f"ssh -L 9000:127.0.0.1:9000 {self.user}@{self.host}  # then run: sudo tailscale up"
            self.set_stage("apply_domain_and_tailscale", "done", f"Panel bound to {bind_val}")
            self.check_cancelled()

            # Stage 7: start_and_verify (REAL docker compose up -d + container checks!)
            self.set_stage("start_and_verify", "running", "Starting target stacks & verifying health")
            self.target_started_services = True
            ordered_dirs = sorted(compose_dirs_to_start, key=order_stack_priority)
            up_lines = ["set -e", "systemctl daemon-reload"]
            for d in ordered_dirs:
                up_lines.append(
                    f"if [ -d {shlex.quote(d)} ]; then "
                    f"(cd {shlex.quote(d)} && docker compose up -d --remove-orphans) || "
                    f"(cd {shlex.quote(d)} && docker compose up -d); fi"
                )
            up_lines.append("systemctl enable homelab-panel.service >/dev/null 2>&1 || true")
            up_lines.append("systemctl restart homelab-panel.service")
            for hu in hermes_active:
                up_lines.append(f"systemctl enable {shlex.quote(hu)} >/dev/null 2>&1 || true")
                up_lines.append(f"systemctl start {shlex.quote(hu)}")
            if cfd_active:
                up_lines.append("systemctl enable cloudflared.service >/dev/null 2>&1 || true")
                up_lines.append("systemctl start cloudflared.service")

            sr_up = self.ssh(f"{self.sudo_prefix()}sh -s", timeout=420, stdin_bytes=("\n".join(up_lines) + "\n").encode())
            if sr_up.returncode != 0:
                raise RuntimeError("Target stack startup failed: " + sr_up.stderr.decode(errors="ignore")[-400:])

            # Health check DockDeck API on its REAL bind address (fixes Tailscale IP mismatch!)
            health_url = f"http://{bind_val}/api/v1/health"
            healthy = False
            for _ in range(18):
                hc = self.ssh(f"curl -fsS --max-time 3 {shlex.quote(health_url)} || true", timeout=10)
                if b'"ok":true' in hc.stdout:
                    healthy = True
                    break
                time.sleep(2)
            if not healthy:
                raise RuntimeError(f"Target DockDeck health check ({health_url}) failed after 36 seconds.")
            self.state["health_summary"].append(f"DockDeck API healthy ({health_url})")

            # Verify migrated containers are actually running
            expected_ctrs = [
                n for n in running_names
                if (
                    "dockdeck_apps" in self.selected
                    or f"ctr:{n}" in self.selected
                    or n in standalone_reconstructed
                )
            ]
            if expected_ctrs:
                verify_py = (
                    "import json, subprocess, sys\n"
                    "names = json.loads(sys.stdin.read())\n"
                    "bad = []\n"
                    "for n in names:\n"
                    "  r = subprocess.run(['docker','inspect','--format','{{.State.Running}}|{{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}}', n], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)\n"
                    "  if r.returncode != 0:\n"
                    "    bad.append(f'{n}:missing'); continue\n"
                    "  running, hs = (r.stdout.strip().split('|',1)+['none'])[:2]\n"
                    "  if running != 'true' or hs == 'unhealthy':\n"
                    "    bad.append(f'{n}:{running}/{hs}')\n"
                    "print(json.dumps(bad))\n"
                )
                vr = self.ssh(
                    f"{self.sudo_prefix()}python3 -c {shlex.quote(verify_py)}",
                    timeout=30,
                    stdin_bytes=json.dumps(expected_ctrs).encode(),
                )
                if vr.returncode == 0 and vr.stdout.strip():
                    bad = json.loads(vr.stdout.decode(errors="ignore").strip().splitlines()[-1])
                    if bad:
                        raise RuntimeError("Target container verification failed: " + ", ".join(bad))
                self.state["health_summary"].append(f"Verified {len(expected_ctrs)} container(s) running on target")

            for hu in hermes_active:
                hr = self.ssh(f"systemctl is-active {shlex.quote(hu)}", timeout=10)
                if hr.returncode != 0:
                    raise RuntimeError(f"Hermes unit '{hu}' failed to reach active state on target.")
                self.state["health_summary"].append(f"Hermes unit active ({hu})")

            self.set_stage("start_and_verify", "done", "Target health checks passed")

            # Stage 8: finalize_cutover
            self.set_stage("finalize_cutover", "running", "Locking source standby & disabling autostart")
            if running_names:
                run_cmd(["docker", "update", "--restart=no"] + running_names, timeout=60)
            for hu in hermes_active:
                run_cmd(["systemctl", "disable", hu], timeout=15)
            if cfd_active:
                run_cmd(["systemctl", "disable", "cloudflared.service"], timeout=15)
            self.state["status"] = "completed"
            self.set_stage("finalize_cutover", "done", "Migration completed — source kept paused as cold backup")
            self.log("Migration completed successfully! Source data preserved intact.")

        except Exception as e:
            err_msg = self.redact(str(e))
            self.log(f"ERROR: {err_msg}")
            for st in self.state["stages"]:
                if st["status"] == "running":
                    st["status"] = "failed"
                    st["detail"] = err_msg
            if self.state.get("past_downtime"):
                if self.target_started_services:
                    if self.stop_target_safely():
                        self.log("Target services confirmed stopped; rolling back source server automatically.")
                        try:
                            do_rollback(force=True)
                            self.state["status"] = "rolled_back"
                            self.state["error"] = f"{err_msg} (target stopped safely; source restored)"
                        except Exception as rb_err:
                            self.state["status"] = "manual_intervention_required"
                            self.state["error"] = f"{err_msg}; rollback error: {self.redact(rb_err)}"
                    else:
                        self.log("SAFE FENCE: Could not confirm target stopped! Halting in manual_intervention_required.")
                        self.state["status"] = "manual_intervention_required"
                        self.state["error"] = f"{err_msg} — Could not confirm target VPS stopped. Verify target is offline before forcing rollback."
                else:
                    self.log("Target services were not started yet; rolling back source automatically.")
                    try:
                        do_rollback(force=True)
                        self.state["status"] = "rolled_back"
                        self.state["error"] = f"{err_msg} (source restored automatically)"
                    except Exception as rb_err:
                        self.state["status"] = "manual_intervention_required"
                        self.state["error"] = f"{err_msg}; rollback error: {self.redact(rb_err)}"
            else:
                self.state["status"] = "failed"
                self.state["error"] = err_msg
            self.save_status()
        finally:
            remove_temp_key(self.host, self.port, self.user, self.key_path, self.known_hosts, self.key_tag)
            shutil.rmtree(self.job_dir, ignore_errors=True)
            try:
                if ACTIVE_JOB_FILE.exists() and ACTIVE_JOB_FILE.read_text().strip() == self.job_id:
                    ACTIVE_JOB_FILE.unlink()
            except Exception:
                pass


def do_rollback(force=False):
    ensure_mig_dir()
    cur = {}
    if STATUS_FILE.exists():
        try:
            cur = json.loads(STATUS_FILE.read_text())
        except Exception:
            cur = {}
    if cur.get("status") == "manual_intervention_required" and not force:
        raise RuntimeError("Target VPS state is uncertain (manual_intervention_required). Confirm it is offline and use --force.")
    errors = []
    if ROLLBACK_FILE.exists():
        rb = json.loads(ROLLBACK_FILE.read_text())
        policies = rb.get("restart_policies") or {}
        for cname, pol in policies.items():
            run_cmd(["docker", "update", f"--restart={pol}", cname], timeout=15)
        running = sorted(rb.get("running_containers") or [], key=order_stack_priority)
        for cname in running:
            sr = run_cmd(["docker", "start", cname], timeout=60)
            if sr.returncode != 0:
                errors.append(f"container {cname}: {sr.stderr.decode(errors='ignore').strip()}")
        for hu in rb.get("hermes_active") or []:
            run_cmd(["systemctl", "enable", hu], timeout=15)
            hr = run_cmd(["systemctl", "start", hu], timeout=20)
            if hr.returncode != 0:
                errors.append(f"service {hu}: {hr.stderr.decode(errors='ignore').strip()}")
        if rb.get("cloudflared_active"):
            run_cmd(["systemctl", "enable", "cloudflared.service"], timeout=15)
            cr = run_cmd(["systemctl", "start", "cloudflared.service"], timeout=20)
            if cr.returncode != 0:
                errors.append(f"cloudflared: {cr.stderr.decode(errors='ignore').strip()}")
    if errors:
        raise RuntimeError("Partial rollback failure: " + "; ".join(errors))
    write_standby(False, "rollback")
    cur["status"] = "rolled_back"
    cur["standby_active"] = False
    cur["updated_at"] = utc_now()
    atomic_write_json(STATUS_FILE, cur, mode=0o644)


def cmd_run(job_id):
    # flock is held continuously by /usr/bin/flock wrapping this process in dockdeck-sysctl-helper
    RUN_ROOT.mkdir(parents=True, exist_ok=True)
    MigrationRunner(job_id).run()


def cmd_cancel():
    if ACTIVE_JOB_FILE.exists():
        jid = ACTIVE_JOB_FILE.read_text().strip()
        jdir = RUN_ROOT / jid
        if jdir.is_dir():
            (jdir / "cancel.flag").write_text(utc_now())
    print(json.dumps({"ok": True}))


def cmd_rollback(args):
    force = "--force" in args
    try:
        do_rollback(force=force)
        print(json.dumps({"ok": True}))
    except Exception as e:
        print(str(e), file=sys.stderr)
        sys.exit(1)


def main():
    if len(sys.argv) < 2:
        print("Usage: dockdeck-migrate-worker <scan|preflight|run|cancel|rollback|sync-dns>", file=sys.stderr)
        sys.exit(2)
    cmd = sys.argv[1]
    if cmd == "scan":
        cmd_scan()
    elif cmd == "preflight":
        cmd_preflight()
    elif cmd == "run":
        if len(sys.argv) < 3:
            sys.exit(2)
        cmd_run(sys.argv[2])
    elif cmd == "cancel":
        cmd_cancel()
    elif cmd == "rollback":
        cmd_rollback(sys.argv[2:])
    elif cmd == "sync-dns":
        cmd_sync_dns()
    else:
        print(f"Unknown command: {cmd}", file=sys.stderr)
        sys.exit(2)


if __name__ == "__main__":
    main()
PYEOF
