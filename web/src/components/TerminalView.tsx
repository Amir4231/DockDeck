import { useEffect, useRef, useState } from "react";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import "@xterm/xterm/css/xterm.css";
import { RotateCw, TerminalSquare } from "lucide-react";
import { Button, LedgerTag } from "./InkPrimitives";

export function TerminalView({
  containerId,
  containerName,
}: {
  containerId: string;
  containerName?: string;
}) {
  const hostRef = useRef<HTMLDivElement>(null);
  const [status, setStatus] = useState<"connecting" | "connected" | "closed" | "error">("connecting");
  const [reconnectSeq, setReconnectSeq] = useState(0);

  useEffect(() => {
    const el = hostRef.current;
    if (!el || !containerId) return;

    setStatus("connecting");

    const term = new Terminal({
      cursorBlink: true,
      fontSize: 13,
      fontFamily: '"JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace',
      theme: {
        background: "#141416",
        foreground: "#f4f4f5",
        cursor: "#f25438",
        selectionBackground: "rgba(242, 84, 56, 0.25)",
      },
      convertEol: false,
      scrollback: 2500,
    });

    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(el);
    setTimeout(() => fit.fit(), 30);

    const proto = window.location.protocol === "https:" ? "wss:" : "ws:";
    const wsUrl = `${proto}//${window.location.host}/api/v1/containers/${encodeURIComponent(containerId)}/terminal`;
    const ws = new WebSocket(wsUrl);

    const sendResize = () => {
      if (ws.readyState === WebSocket.OPEN) {
        ws.send(JSON.stringify({ type: "resize", cols: term.cols, rows: term.rows }));
      }
    };

    ws.onopen = () => {
      setStatus("connected");
      fit.fit();
      sendResize();
      term.focus();
    };

    ws.onmessage = (ev) => {
      if (typeof ev.data === "string") {
        term.write(ev.data);
      }
    };

    ws.onerror = () => {
      setStatus("error");
    };

    ws.onclose = () => {
      setStatus((prev) => (prev === "error" ? "error" : "closed"));
      term.write("\r\n\x1b[90m[DockDeck] Shell session closed.\x1b[0m\r\n");
    };

    const dataSub = term.onData((data) => {
      if (ws.readyState === WebSocket.OPEN) {
        ws.send(data);
      }
    });

    const onResize = () => {
      fit.fit();
      sendResize();
    };
    window.addEventListener("resize", onResize);

    return () => {
      window.removeEventListener("resize", onResize);
      dataSub.dispose();
      ws.close();
      term.dispose();
    };
  }, [containerId, reconnectSeq]);

  return (
    <div className="rounded-xl overflow-hidden border border-[var(--dd-border)] bg-[#16161b]">
      <div className="flex flex-wrap items-center justify-between gap-2 px-3.5 py-2.5 border-b border-[var(--dd-border)] bg-[var(--dd-surface)]">
        <div className="flex items-center gap-2 min-w-0">
          <TerminalSquare size={14} className="text-[var(--dd-accent)] shrink-0" />
          <span className="font-mono text-xs font-medium text-[var(--dd-ink)] truncate">
            {containerName || containerId.slice(0, 12)}
          </span>
          <LedgerTag
            variant={
              status === "connected"
                ? "emerald"
                : status === "connecting"
                  ? "amber"
                  : status === "error"
                    ? "crimson"
                    : "slate"
            }
            dot
          >
            {status === "connected"
              ? "Connected"
              : status === "connecting"
                ? "Connecting"
                : status === "error"
                  ? "Error"
                  : "Closed"}
          </LedgerTag>
        </div>
        <Button size="sm" onClick={() => setReconnectSeq((s) => s + 1)}>
          <RotateCw size={12} />
          <span>Reconnect</span>
        </Button>
      </div>
      <div ref={hostRef} className="h-[380px] w-full p-2" />
    </div>
  );
}
