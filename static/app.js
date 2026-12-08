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

      if (instant) {
        indicator.style.transition = "none";
      } else {
        indicator.style.transition = "";
      }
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

    if (window.ResizeObserver) {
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
      window.addEventListener("resize", update);
    });
  }

  // 3. Mobile drawer toggle
  function initMobileDrawer() {
    const openBtn = document.getElementById("mobile-menu-open");
    const closeBtn = document.getElementById("mobile-menu-close");
    const drawer = document.getElementById("mobile-drawer");
    const backdrop = document.getElementById("mobile-backdrop");
    if (!drawer || !backdrop) return;

    const open = () => {
      drawer.classList.remove("-translate-x-full");
      backdrop.classList.remove("opacity-0", "pointer-events-none");
      backdrop.classList.add("opacity-100");
    };
    const close = () => {
      drawer.classList.add("-translate-x-full");
      backdrop.classList.add("opacity-0", "pointer-events-none");
      backdrop.classList.remove("opacity-100");
    };

    if (openBtn) openBtn.addEventListener("click", open);
    if (closeBtn) closeBtn.addEventListener("click", close);
    backdrop.addEventListener("click", close);
  }

  // 4. Copy-to-clipboard with self-drawing SVG checkmark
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

  // 5. Toast notifications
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

  // Auto-dismiss server-rendered HTMX toasts
  document.addEventListener("htmx:afterSwap", function (evt) {
    if (evt.detail && evt.detail.target && evt.detail.target.id === "toast-host") {
      const items = evt.detail.target.querySelectorAll("[data-toast-item]");
      items.forEach((item) => {
        setTimeout(() => {
          item.style.opacity = "0";
          setTimeout(() => item.remove(), 240);
        }, 3800);
      });
    }
  });

  document.addEventListener("DOMContentLoaded", function () {
    initSidebarIndicator();
    initSegmentedControls();
    initMobileDrawer();
  });
})();
