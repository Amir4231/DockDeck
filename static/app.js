(function () {
  "use strict";

  // 1. Measured sliding sidebar active indicator
  function initSidebarIndicator() {
    const nav = document.getElementById("sidebar-nav");
    const indicator = document.getElementById("sidebar-indicator");
    if (!nav || !indicator) return;

    const active = nav.querySelector('[data-nav-active="true"]');
    if (!active) {
      indicator.style.opacity = "0";
      return;
    }

    const storageKey = "dockdeck_sidebar_y";
    const prevY = sessionStorage.getItem(storageKey);

    const measure = (instant) => {
      const navRect = nav.getBoundingClientRect();
      const itemRect = active.getBoundingClientRect();
      const targetY = itemRect.top - navRect.top + nav.scrollTop;
      const targetH = itemRect.height;

      indicator.style.transition = instant ? "none" : "";
      indicator.style.height = targetH + "px";
      indicator.style.transform = `translateY(${targetY}px)`;
      indicator.style.opacity = "1";
      sessionStorage.setItem(storageKey, String(targetY));
    };

    if (prevY !== null) {
      indicator.style.transition = "none";
      indicator.style.transform = `translateY(${prevY}px)`;
      indicator.style.opacity = "1";
      requestAnimationFrame(() => requestAnimationFrame(() => measure(false)));
    } else {
      measure(true);
    }

    if (window.ResizeObserver && !nav.dataset.roBound) {
      nav.dataset.roBound = "1";
      const ro = new ResizeObserver(() => measure(true));
      ro.observe(nav);
    }
  }

  // 2. Sliding segmented controls
  function initSegmentedControls() {
    document.querySelectorAll("[data-segmented]").forEach((track) => {
      const pill = track.querySelector(".segmented-pill");
      const active = track.querySelector('[data-active="true"]');
      if (!pill || !active) return;

      const update = () => {
        const trackRect = track.getBoundingClientRect();
        const itemRect = active.getBoundingClientRect();
        const x = itemRect.left - trackRect.left + track.scrollLeft;
        pill.style.width = itemRect.width + "px";
        pill.style.transform = `translateX(${x}px)`;
        pill.style.opacity = "1";
      };

      update();
      if (!track.dataset.resizeBound) {
        track.dataset.resizeBound = "1";
        window.addEventListener("resize", update);
      }
    });
  }

  // 3. Mobile drawer toggle (RoleShell isolated drawer root + Escape key + scroll lock)
  function initMobileDrawer() {
    const openBtn = document.getElementById("mobile-menu-open");
    const closeBtn = document.getElementById("mobile-menu-close");
    const root = document.getElementById("mobile-drawer-root");
    const drawer = document.getElementById("mobile-drawer");
    const backdrop = document.getElementById("mobile-backdrop");
    if (!root || !drawer || !backdrop || root.dataset.bound) return;
    root.dataset.bound = "1";

    const open = () => {
      root.classList.remove("opacity-0", "pointer-events-none");
      root.classList.add("opacity-100", "pointer-events-auto");
      drawer.classList.remove("-translate-x-full");
      drawer.classList.add("translate-x-0");
      document.body.style.overflow = "hidden";
    };
    const close = () => {
      root.classList.add("opacity-0", "pointer-events-none");
      root.classList.remove("opacity-100", "pointer-events-auto");
      drawer.classList.add("-translate-x-full");
      drawer.classList.remove("translate-x-0");
      document.body.style.overflow = "";
    };

    if (openBtn) openBtn.addEventListener("click", open);
    if (closeBtn) closeBtn.addEventListener("click", close);
    backdrop.addEventListener("click", close);
    drawer.querySelectorAll("a").forEach((a) => a.addEventListener("click", close));
    document.addEventListener("keydown", (e) => {
      if (e.key === "Escape" && root.classList.contains("opacity-100")) {
        close();
      }
    });
  }

  // 4. Interactive SVG Telemetry Chart Hover Scrubber
  function initChartScrubbers() {
    document.querySelectorAll("[data-trend-svg]").forEach((svg) => {
      if (svg.dataset.scrubBound) return;
      svg.dataset.scrubBound = "1";

      const poly = svg.querySelector("polyline");
      const guide = svg.querySelector("[data-scrub-line]");
      const dot = svg.querySelector("[data-scrub-dot]");
      const readout = svg.closest("section")?.querySelector("[data-scrub-readout]");
      if (!poly || !guide || !dot || !readout) return;

      const defaultText = readout.textContent;
      const points = (poly.getAttribute("points") || "")
        .trim()
        .split(/\s+/)
        .map((pair) => {
          const [x, y] = pair.split(",").map(Number);
          return { x, y };
        })
        .filter((p) => !Number.isNaN(p.x) && !Number.isNaN(p.y));

      if (points.length === 0) return;

      svg.addEventListener("mousemove", (e) => {
        const rect = svg.getBoundingClientRect();
        const relX = ((e.clientX - rect.left) / rect.width) * 420;
        let closest = points[0];
        let minDist = Math.abs(points[0].x - relX);
        for (const p of points) {
          const d = Math.abs(p.x - relX);
          if (d < minDist) {
            minDist = d;
            closest = p;
          }
        }
        const pct = Math.max(0, Math.min(100, ((90 - closest.y) / 84) * 100));
        guide.setAttribute("x1", closest.x.toFixed(1));
        guide.setAttribute("x2", closest.x.toFixed(1));
        guide.style.opacity = "1";
        dot.setAttribute("cx", closest.x.toFixed(1));
        dot.setAttribute("cy", closest.y.toFixed(1));
        dot.style.opacity = "1";
        readout.textContent = `Point ${pct.toFixed(1)}%`;
      });

      svg.addEventListener("mouseleave", () => {
        guide.style.opacity = "0";
        dot.style.opacity = "0";
        readout.textContent = defaultText;
      });
    });
  }

  // 5. Command Palette (Ctrl+K / Cmd+K) — zero server overhead
  function initCommandPalette() {
    if (window.__dockdeckCmdkBound) return;
    window.__dockdeckCmdkBound = true;

    let overlay = null;
    let selectedIdx = 0;
    let currentItems = [];

    function collectCommands() {
      const items = [
        { label: "Overview (Deployments)", hint: "/", href: "/" },
        { label: "New Project", hint: "/projects/new", href: "/projects/new" },
        { label: "Node Telemetry (CPU / RAM / Disk)", hint: "/telemetry", href: "/telemetry" },
        { label: "Activity Audit Log", hint: "/activity", href: "/activity" },
        { label: "Domain & Registry (GHCR Settings)", hint: "/settings", href: "/settings" },
      ];
      document.querySelectorAll("#sidebar-nav a[href^='/projects/']").forEach((a) => {
        const href = a.getAttribute("href");
        if (!href || href === "/projects/new") return;
        const name = a.querySelector("span")?.textContent?.trim() || href;
        const slug = href.replace("/projects/", "");
        items.push({ label: `${name} — Overview`, hint: href, href });
        items.push({ label: `${name} — Env Vars`, hint: `${href}/env`, href: `${href}/env` });
        items.push({ label: `${name} — GitHub Workflow`, hint: `${href}/workflow`, href: `${href}/workflow` });
        items.push({ label: `${name} — Live Logs`, hint: `${href}/logs`, href: `${href}/logs` });
      });
      return items;
    }

    function closePalette() {
      if (overlay) {
        overlay.remove();
        overlay = null;
      }
    }

    function navigateTo(href) {
      closePalette();
      if (window.dockdeckNavigate) {
        window.dockdeckNavigate(href, true);
      } else {
        window.location.href = href;
      }
    }

    function openPalette() {
      if (overlay) {
        closePalette();
        return;
      }
      const all = collectCommands();
      selectedIdx = 0;

      overlay = document.createElement("div");
      overlay.className = "cmdk-backdrop";
      overlay.innerHTML = `
        <div class="cmdk-panel" role="dialog" aria-label="Quick command palette">
          <div class="flex items-center border-b border-zinc-200 px-3.5 py-2.5 gap-2.5">
            <svg class="h-4 w-4 text-zinc-400 shrink-0" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><circle cx="11" cy="11" r="8"/><line x1="21" y1="21" x2="16.65" y2="16.65"/></svg>
            <input id="cmdk-input" type="text" placeholder="Jump to project, telemetry, logs, settings..." class="w-full bg-transparent text-sm text-zinc-900 placeholder-zinc-400 focus:outline-none" />
            <kbd class="rounded border border-zinc-200 bg-zinc-100 px-1.5 py-0.5 font-mono text-[10px] text-zinc-500">ESC</kbd>
          </div>
          <div id="cmdk-list" class="max-h-72 overflow-y-auto divide-y divide-zinc-100"></div>
        </div>
      `;

      overlay.addEventListener("click", (e) => {
        if (e.target === overlay) closePalette();
      });
      document.body.appendChild(overlay);

      const input = overlay.querySelector("#cmdk-input");
      const list = overlay.querySelector("#cmdk-list");

      function render(q) {
        const query = q.trim().toLowerCase();
        currentItems = all.filter(
          (it) => it.label.toLowerCase().includes(query) || it.hint.toLowerCase().includes(query)
        );
        if (selectedIdx >= currentItems.length) selectedIdx = 0;

        if (currentItems.length === 0) {
          list.innerHTML = '<div class="px-4 py-6 text-xs text-zinc-500">No matching destinations.</div>';
          return;
        }

        list.innerHTML = currentItems
          .map(
            (it, idx) => `
            <button type="button" data-cmd-idx="${idx}" class="flex w-full items-center justify-between px-4 py-2.5 text-left text-xs transition-colors ${
              idx === selectedIdx ? "bg-[#14171D] text-white" : "text-zinc-800 hover:bg-zinc-50"
            }">
              <span class="font-medium">${it.label}</span>
              <span class="font-mono text-[11px] ${idx === selectedIdx ? "text-zinc-300" : "text-zinc-400"}">${it.hint}</span>
            </button>
          `
          )
          .join("");

        list.querySelectorAll("[data-cmd-idx]").forEach((btn) => {
          btn.addEventListener("click", () => {
            const item = currentItems[Number(btn.dataset.cmdIdx)];
            if (item) navigateTo(item.href);
          });
        });
      }

      input.addEventListener("input", () => {
        selectedIdx = 0;
        render(input.value);
      });

      input.addEventListener("keydown", (e) => {
        if (e.key === "ArrowDown") {
          e.preventDefault();
          if (currentItems.length) selectedIdx = (selectedIdx + 1) % currentItems.length;
          render(input.value);
        } else if (e.key === "ArrowUp") {
          e.preventDefault();
          if (currentItems.length) selectedIdx = (selectedIdx - 1 + currentItems.length) % currentItems.length;
          render(input.value);
        } else if (e.key === "Enter") {
          e.preventDefault();
          if (currentItems[selectedIdx]) navigateTo(currentItems[selectedIdx].href);
        } else if (e.key === "Escape") {
          e.preventDefault();
          closePalette();
        }
      });

      render("");
      input.focus();
    }

    window.dockdeckOpenCmdk = openPalette;

    document.addEventListener("keydown", (e) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        openPalette();
      } else if (e.key === "Escape" && overlay) {
        closePalette();
      }
    });
  }

  // 6. Top Navigation Progress Bar (ignores background polling)
  function initProgressBar() {
    if (window.__dockdeckProgressBound) return;
    window.__dockdeckProgressBound = true;

    document.addEventListener("htmx:beforeRequest", (evt) => {
      const path = evt.detail?.pathInfo?.requestPath || "";
      if (path.startsWith("/partials/telemetry")) return;
      const bar = document.getElementById("nav-progress");
      if (!bar) return;
      bar.classList.remove("done");
      bar.classList.add("active");
    });

    document.addEventListener("htmx:afterRequest", () => {
      const bar = document.getElementById("nav-progress");
      if (!bar || !bar.classList.contains("active")) return;
      bar.classList.remove("active");
      bar.classList.add("done");
      setTimeout(() => bar.classList.remove("done"), 240);
    });
  }

  // 7. Copy-to-clipboard with self-drawing SVG checkmark
  window.dockdeckCopy = function (text, btn) {
    if (!navigator.clipboard) return;
    navigator.clipboard.writeText(text).then(() => {
      if (!btn) {
        window.dockdeckToast("Copied to clipboard");
        return;
      }
      const orig = btn.innerHTML;
      btn.innerHTML =
        '<svg class="w-3.5 h-3.5 text-emerald-600" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><path class="check-draw" d="M5 13l4 4L19 7"/></svg><span>Copied</span>';
      setTimeout(() => {
        btn.innerHTML = orig;
      }, 1500);
    });
  };

  window.dockdeckCopyById = function (elId, btn) {
    const el = document.getElementById(elId);
    if (!el) return;
    const text = el.value !== undefined ? el.value : el.textContent;
    window.dockdeckCopy(text, btn);
  };

  // 8. Toast notifications
  window.dockdeckToast = function (message, isError) {
    const host = document.getElementById("toast-host");
    if (!host) return;
    const el = document.createElement("div");
    el.className =
      "pointer-events-auto flex items-center gap-2.5 rounded-lg border px-3.5 py-2.5 text-sm shadow-lg transition-all " +
      (isError
        ? "bg-red-50 border-red-300 text-red-900"
        : "bg-[#14171d] border-zinc-700 text-white");
    el.innerHTML = isError
      ? '<svg class="w-4 h-4 shrink-0 text-red-600" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2"><circle cx="12" cy="12" r="10"/><line x1="12" y1="8" x2="12" y2="12"/><line x1="12" y1="16" x2="12.01" y2="16"/></svg>'
      : '<svg class="w-4 h-4 shrink-0 text-emerald-400" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><path class="check-draw" d="M5 13l4 4L19 7"/></svg>';
    const span = document.createElement("span");
    span.textContent = message;
    el.appendChild(span);
    host.appendChild(el);
    setTimeout(() => {
      el.style.opacity = "0";
      setTimeout(() => el.remove(), 220);
    }, 3600);
  };

  // 9. Persistent-Shell Smooth Router (swaps ONLY #main-content; sidebar & header never refresh!)
  function syncSidebarActiveState(pathname) {
    const nav = document.getElementById("sidebar-nav");
    if (!nav) return;

    const links = Array.from(nav.querySelectorAll("a[href]"));
    let matched = null;
    for (const a of links) {
      const href = a.getAttribute("href") || "";
      if (href === "/" && pathname === "/") {
        matched = a;
        break;
      }
      if (href !== "/" && (pathname === href || pathname.startsWith(href + "/"))) {
        matched = a;
        break;
      }
    }

    for (const a of links) {
      const isAct = a === matched;
      a.setAttribute("data-nav-active", isAct ? "true" : "false");
      a.classList.toggle("text-white", isAct);
      a.classList.toggle("font-medium", isAct);
      a.classList.toggle("text-zinc-300/85", !isAct);

      const inner = a.querySelector("span");
      if (inner) {
        inner.classList.toggle("pl-3", isAct);
      }
      const icon = a.querySelector("svg");
      if (icon) {
        icon.classList.toggle("text-[#D92D20]", isAct);
        icon.classList.toggle("text-zinc-400", !isAct);
      }
    }

    initSidebarIndicator();
  }

  function initShellRouter() {
    if (window.__dockdeckRouterBound) return;
    window.__dockdeckRouterBound = true;

    let activeFetch = null;

    async function navigate(urlStr, pushHistory) {
      const targetUrl = new URL(urlStr, window.location.origin);
      if (targetUrl.origin !== window.location.origin) {
        window.location.href = urlStr;
        return;
      }

      if (activeFetch) activeFetch.abort();
      activeFetch = new AbortController();

      // Immediately glide the sidebar pill before network even finishes!
      syncSidebarActiveState(targetUrl.pathname);

      const bar = document.getElementById("nav-progress");
      if (bar) {
        bar.classList.remove("done");
        bar.classList.add("active");
      }

      try {
        const res = await fetch(targetUrl.href, {
          signal: activeFetch.signal,
          headers: { "X-DockDeck-Shell": "1" },
        });
        if (!res.ok) {
          window.location.href = targetUrl.href;
          return;
        }
        const html = await res.text();
        const doc = new DOMParser().parseFromString(html, "text/html");
        const nextMain = doc.getElementById("main-content");
        const curMain = document.getElementById("main-content");
        if (!nextMain || !curMain) {
          window.location.href = targetUrl.href;
          return;
        }

        // Notify active page scripts (like SSE log viewers) to clean up
        window.dispatchEvent(new CustomEvent("dockdeck:beforeNavigate"));

        curMain.innerHTML = nextMain.innerHTML;
        curMain.classList.remove("page-settle");
        void curMain.offsetWidth;
        curMain.classList.add("page-settle");

        if (doc.title) document.title = doc.title;
        if (pushHistory) {
          window.history.pushState({ url: targetUrl.href }, "", targetUrl.href);
        }

        // Re-execute page-specific scripts
        const nextScripts = doc.getElementById("page-scripts");
        const curScripts = document.getElementById("page-scripts");
        if (nextScripts && curScripts) {
          curScripts.innerHTML = "";
          nextScripts.querySelectorAll("script").forEach((oldScript) => {
            const s = document.createElement("script");
            if (oldScript.src) {
              s.src = oldScript.src;
            } else {
              s.textContent = oldScript.textContent;
            }
            curScripts.appendChild(s);
          });
        }

        if (window.htmx) {
          window.htmx.process(curMain);
        }

        initSegmentedControls();
        initChartScrubbers();
        window.scrollTo({ top: 0, behavior: "instant" });
      } catch (err) {
        if (err && err.name !== "AbortError") {
          window.location.href = targetUrl.href;
        }
      } finally {
        if (bar) {
          bar.classList.remove("active");
          bar.classList.add("done");
          setTimeout(() => bar.classList.remove("done"), 220);
        }
      }
    }

    window.dockdeckNavigate = navigate;

    document.addEventListener("click", (e) => {
      if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) {
        return;
      }
      const a = e.target.closest("a[href]");
      if (!a) return;
      if (a.hasAttribute("download") || a.getAttribute("target") === "_blank" || a.hasAttribute("data-no-spa")) {
        return;
      }
      const href = a.getAttribute("href") || "";
      if (!href || href.startsWith("#") || href.startsWith("mailto:") || href.startsWith("javascript:")) {
        return;
      }
      const url = new URL(href, window.location.origin);
      if (url.origin !== window.location.origin) return;
      if (url.pathname.startsWith("/api/") || url.pathname.startsWith("/static/")) return;

      e.preventDefault();
      navigate(url.href, true);
    });

    window.addEventListener("popstate", () => {
      navigate(window.location.href, false);
    });
  }

  function bootPage() {
    initSidebarIndicator();
    initSegmentedControls();
    initMobileDrawer();
    initChartScrubbers();
    initCommandPalette();
    initProgressBar();
    initShellRouter();
  }

  document.addEventListener("DOMContentLoaded", bootPage);
  document.addEventListener("htmx:afterSettle", function (evt) {
    const targetId = evt.detail?.target?.id || "";
    if (targetId === "toast-host") {
      evt.detail.target.querySelectorAll("[data-toast-item]").forEach((item) => {
        setTimeout(() => {
          item.style.opacity = "0";
          setTimeout(() => item.remove(), 240);
        }, 3800);
      });
      return;
    }
    if (targetId === "telemetry-full-container") {
      initChartScrubbers();
    }
  });
})();
