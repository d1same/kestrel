import React, { Suspense, lazy, useCallback, useEffect, useState } from 'react';
import { api } from './lib/api';
import { AuthStatus, BrandingConfig } from './lib/types';
import { AuthGate } from './components/AuthGate';

const Dashboard = lazy(() =>
  import('./components/Dashboard').then((m) => ({ default: m.Dashboard }))
);
const PublicHelpPortal = lazy(() =>
  import('./components/PublicHelpPortal').then((m) => ({ default: m.PublicHelpPortal }))
);

export const App: React.FC = () => {
  const [status, setStatus] = useState<AuthStatus | null>(null);
  const [branding, setBranding] = useState<BrandingConfig | undefined>(undefined);
  const [err, setErr] = useState<string | null>(null);
  const [theme, setTheme] = useState<'dark' | 'light'>(() => {
    try {
      return localStorage.getItem('kestrel_theme') === 'light' ? 'light' : 'dark';
    } catch {
      return 'dark';
    }
  });

  const helpToken = window.location.pathname.match(/^\/help\/([A-Za-z0-9_-]+)/)?.[1] ?? null;

  useEffect(() => {
    const root = document.documentElement;
    if (theme === 'light') {
      root.classList.remove('dark');
      root.classList.add('light');
    } else {
      root.classList.remove('light');
      root.classList.add('dark');
    }
    try {
      localStorage.setItem('kestrel_theme', theme);
    } catch {
      // ignore
    }
  }, [theme]);

  const loadStatus = useCallback(() => {
    api
      .authStatus()
      .then((s) => {
        setStatus(s);
        setErr(null);
      })
      .catch((e) => setErr(e instanceof Error ? e.message : 'Unable to reach kestrel-server'));
  }, []);

  useEffect(() => {
    const hex = branding?.accent_color?.trim();
    const root = document.documentElement.style;
    if (hex && /^#[0-9a-fA-F]{6}$/.test(hex)) {
      const r = parseInt(hex.slice(1, 3), 16);
      const g = parseInt(hex.slice(3, 5), 16);
      const b = parseInt(hex.slice(5, 7), 16);
      root.setProperty('--k-accent', hex);
      root.setProperty('--k-accent-hover', `rgb(${Math.min(255, r + 18)}, ${Math.min(255, g + 18)}, ${Math.min(255, b + 18)})`);
      root.setProperty('--k-accent-soft', `rgba(${r}, ${g}, ${b}, 0.14)`);
      root.setProperty('--k-accent-border', `rgba(${r}, ${g}, ${b}, 0.38)`);
    } else {
      root.removeProperty('--k-accent');
      root.removeProperty('--k-accent-hover');
      root.removeProperty('--k-accent-soft');
      root.removeProperty('--k-accent-border');
    }
  }, [branding?.accent_color]);

  useEffect(() => {
    api
      .getPublicBranding()
      .then((b) => {
        setBranding(b);
        if (b.brand_name) document.title = b.brand_name;
      })
      .catch(() => {});
  }, []);

  useEffect(() => {
    if (!helpToken) {
      loadStatus();
    }
  }, [helpToken, loadStatus]);

  const handleAuthenticated = useCallback(
    (
      username: string,
      ephemeral: boolean,
      enrollToken?: string | null,
      publicUrl?: string | null,
      role?: 'admin' | 'technician' | 'viewer'
    ) => {
      setStatus((prev) =>
        prev
          ? {
              ...prev,
              initialized: true,
              authenticated: true,
              username,
              role: role ?? prev.role ?? 'viewer',
              ephemeral,
              enroll_token: enrollToken ?? prev.enroll_token,
              public_url: publicUrl ?? prev.public_url,
            }
          : prev
      );
      // Hydrate full server auth metadata (totp_enabled, enroll_token) right after login/QR approval
      loadStatus();
    },
    [loadStatus]
  );

  if (helpToken) {
    return (
      <Suspense fallback={<div className="min-h-screen bg-[var(--k-bg)]" />}>
        <PublicHelpPortal token={helpToken} branding={branding} />
      </Suspense>
    );
  }

  if (err) {
    return (
      <div className="min-h-screen bg-[var(--k-bg)] text-[var(--k-text)] flex items-center justify-center p-4 text-center">
        <div className="max-w-sm w-full p-6 rounded-xl k-panel space-y-3">
          <div className="text-sm font-semibold text-red-400">Server Unreachable</div>
          <p className="text-xs text-[var(--k-text-muted)] leading-relaxed">{err}</p>
          <button
            onClick={loadStatus}
            className="px-4 py-2 rounded-lg k-btn-primary text-xs font-medium"
          >
            Retry Connection
          </button>
        </div>
      </div>
    );
  }

  if (!status) {
    return (
      <div className="min-h-screen bg-[var(--k-bg)] text-[var(--k-text-muted)] flex items-center justify-center gap-2.5 text-xs">
        <span className="w-2 h-2 rounded-full bg-[var(--k-accent)] animate-pulse" />
        Connecting to Kestrel…
      </div>
    );
  }

  if (!status.authenticated || !status.username) {
    return (
      <AuthGate
        initialized={status.initialized}
        publicUrl={status.public_url}
        branding={branding}
        onAuthenticated={handleAuthenticated}
      />
    );
  }

  return (
    <Suspense
      fallback={
        <div className="min-h-screen bg-[var(--k-bg)] text-[var(--k-text-muted)] flex items-center justify-center gap-2.5 text-xs">
          <span className="w-2 h-2 rounded-full bg-[var(--k-accent)] animate-pulse" />
          Loading workspace…
        </div>
      }
    >
      <Dashboard
        username={status.username}
        role={status.role ?? 'viewer'}
        branding={branding}
        ephemeral={status.ephemeral}
        totpEnabled={status.totp_enabled}
        pangolinDetected={status.pangolin_proxy_detected}
        publicUrl={status.public_url}
        enrollToken={status.enroll_token ?? null}
        serverVersion={status.server_version}
        theme={theme}
        onToggleTheme={() => setTheme((t) => (t === 'dark' ? 'light' : 'dark'))}
        onTotpChange={(enabled) => setStatus((prev) => (prev ? { ...prev, totp_enabled: enabled } : prev))}
        onEnrollTokenChange={(next) => setStatus((prev) => (prev ? { ...prev, enroll_token: next } : prev))}
        onBrandingUpdated={(cfg) => {
          setBranding(cfg);
          if (cfg.brand_name) document.title = cfg.brand_name;
        }}
        onLogout={() => loadStatus()}
      />
    </Suspense>
  );
};

export default App;
