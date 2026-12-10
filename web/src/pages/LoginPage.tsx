import React, { useState } from "react";
import { Lock } from "lucide-react";
import { apiFetch } from "../lib/api";
import { Button, Frame } from "../components/InkPrimitives";

export function LoginPage({ onSuccess }: { onSuccess: () => void }) {
  const [username, setUsername] = useState("admin");
  const [password, setPassword] = useState("");
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(false);

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    setError("");
    setLoading(true);
    try {
      await apiFetch("/api/v1/auth/login", {
        method: "POST",
        body: JSON.stringify({ username, password }),
      });
      onSuccess();
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : "Authentication failed");
    } finally {
      setLoading(false);
    }
  };

  return (
    <div className="min-h-screen bg-[var(--dd-canvas)] bg-canvas-dots flex items-center justify-center p-4">
      <Frame className="w-full max-w-md overflow-hidden">
        <div className="bg-rail-grid text-[#f1efed] px-6 py-5 border-b border-white/[0.08] space-y-1">
          <div className="flex items-center gap-2 text-[11px] font-mono uppercase tracking-wider text-[#e78a53]">
            <Lock size={13} />
            <span>DockDeck Control Plane</span>
          </div>
          <h1 className="text-xl font-semibold">Operator Sign In</h1>
          <p className="text-xs text-[#c8c4be]/85">
            Protected by scrypt hashing and sliding-window IP rate limiting.
          </p>
        </div>

        <div className="p-6 space-y-4">
          {error && (
            <div className="p-3 rounded-lg border border-red-300/70 border-l-[3px] border-l-[var(--dd-crimson)] bg-red-500/10 text-xs text-[var(--dd-crimson)] ux-shake">
              {error}
            </div>
          )}

          <form onSubmit={handleSubmit} className="space-y-3.5">
            <div>
              <label className="block text-xs font-medium text-[var(--dd-soft)] mb-1">
                Username
              </label>
              <input
                type="text"
                value={username}
                onChange={(e) => setUsername(e.target.value)}
                className="nf-input w-full font-mono"
                required
              />
            </div>
            <div>
              <label className="block text-xs font-medium text-[var(--dd-soft)] mb-1">
                Password
              </label>
              <input
                type="password"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                className="nf-input w-full font-mono"
                required
              />
            </div>
            <Button
              type="submit"
              variant="primary"
              disabled={!username.trim() || !password || loading}
              className="w-full"
            >
              {loading ? "Signing In..." : "Sign In"}
            </Button>
          </form>
        </div>
      </Frame>
    </div>
  );
}
