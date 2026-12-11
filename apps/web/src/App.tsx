import React, { useEffect, useState } from 'react';
import { api } from './lib/api';
import { AuthStatus } from './lib/types';
import { AuthGate } from './components/AuthGate';
import { Dashboard } from './components/Dashboard';
import { PublicHelpPortal } from './components/PublicHelpPortal';

export const App: React.FC = () => {
  const [status, setStatus] = useState<AuthStatus | null>(null);
  const [err, setErr] = useState<string | null>(null);

  // Public Friends & Family invite route: /help/:token
  const helpMatch = window.location.pathname.match(/^\/help\/([A-Za-z0-9_-]+)/);
  if (helpMatch) {
    return <PublicHelpPortal token={helpMatch[1]} />;
  }

  const loadStatus = () => {
    api
      .authStatus()
      .then((s) => {
        setStatus(s);
        setErr(null);
      })
      .catch((e) => setErr(e instanceof Error ? e.message : 'Unable to reach kestrel-server'));
  };

  useEffect(() => {
    loadStatus();
  }, []);

  if (err) {
    return (
      <div className="min-h-screen bg-[#0B0E14] flex items-center justify-center p-4 text-center">
        <div className="max-w-sm p-6 rounded-2xl bg-[#131822] border border-red-500/30 space-y-3">
          <div className="text-sm font-semibold text-red-400">Server Unreachable</div>
          <p className="text-xs text-slate-400">{err}</p>
          <button
            onClick={loadStatus}
            className="px-4 py-2 rounded-xl bg-cyan-400 text-[#0B0E14] text-xs font-semibold"
          >
            Retry
          </button>
        </div>
      </div>
    );
  }

  if (!status) {
    return (
      <div className="min-h-screen bg-[#0B0E14] flex items-center justify-center text-xs text-slate-400">
        Connecting to Kestrel...
      </div>
    );
  }

  if (!status.authenticated || !status.username) {
    return (
      <AuthGate
        initialized={status.initialized}
        pangolinDetected={status.pangolin_proxy_detected}
        onAuthenticated={(username, ephemeral, enrollToken) => {
          setStatus({
            ...status,
            initialized: true,
            authenticated: true,
            username,
            ephemeral,
            enroll_token: enrollToken ?? status.enroll_token,
          });
        }}
      />
    );
  }

  return (
    <Dashboard
      username={status.username}
      ephemeral={status.ephemeral}
      pangolinDetected={status.pangolin_proxy_detected}
      enrollToken={status.enroll_token ?? null}
      serverVersion={status.server_version}
      onLogout={() => loadStatus()}
    />
  );
};

export default App;
