import React from 'react';
import { Activity, AlertTriangle, Cpu, Radio, Volume2, X } from 'lucide-react';
import type { E2eeTelemetryStats } from '../lib/session';

export interface StreamCapabilityStatus {
  videoBackend: string;
  audioBackend: string;
  hwH264Available: boolean;
  audioAvailable: boolean;
  note?: string | null;
}

interface SessionTelemetryOverlayProps {
  open: boolean;
  onClose: () => void;
  telemetry: E2eeTelemetryStats | null;
  streamStatus: StreamCapabilityStatus | null;
  fps: number;
  bitrateKbps: number;
  latencyHistory: number[];
  resolution: { w: number; h: number };
  preferH264: boolean;
  audioEnabled: boolean;
  pointerLocked: boolean;
}

export const SessionTelemetryOverlay: React.FC<SessionTelemetryOverlayProps> = ({
  open,
  onClose,
  telemetry,
  streamStatus,
  fps,
  bitrateKbps,
  latencyHistory,
  resolution,
  preferH264,
  audioEnabled,
  pointerLocked,
}) => {
  if (!open) return null;

  const rtt = telemetry?.rttMs ?? null;
  const relayRtt = telemetry?.relayRttMs ?? null;
  const maxSpark = Math.max(40, ...latencyHistory);

  const showH264Warn = preferH264 && streamStatus && !streamStatus.hwH264Available;
  const showAudioWarn = audioEnabled && streamStatus && !streamStatus.audioAvailable;

  return (
    <div className="fixed bottom-4 left-4 z-[65] w-80 rounded-xl bg-[#0b0e14]/92 backdrop-blur-md border border-white/12 shadow-2xl p-3.5 text-[11px] font-mono text-slate-200 select-none">
      <div className="flex items-center justify-between mb-2.5">
        <div className="flex items-center gap-1.5 text-cyan-400 font-semibold tracking-wide uppercase text-[10px]">
          <Activity className="w-3.5 h-3.5" />
          E2EE Pipeline Telemetry
        </div>
        <button
          onClick={onClose}
          className="p-0.5 rounded hover:bg-white/10 text-slate-400 hover:text-white"
          title="Hide Telemetry (Ctrl+Shift+I)"
        >
          <X className="w-3.5 h-3.5" />
        </button>
      </div>

      <div className="grid grid-cols-3 gap-2 mb-2.5">
        <div className="rounded-lg bg-white/5 px-2 py-1.5">
          <div className="text-[9px] text-slate-400 uppercase">Host RTT</div>
          <div className="text-xs font-semibold text-emerald-400 tabular-nums">
            {rtt !== null ? `${rtt} ms` : '—'}
          </div>
          {relayRtt !== null && (
            <div className="text-[9px] text-slate-500">Relay {relayRtt}ms</div>
          )}
        </div>
        <div className="rounded-lg bg-white/5 px-2 py-1.5">
          <div className="text-[9px] text-slate-400 uppercase">FPS / Res</div>
          <div className="text-xs font-semibold text-white tabular-nums">{fps} fps</div>
          <div className="text-[9px] text-slate-500">
            {resolution.w}×{resolution.h}
          </div>
        </div>
        <div className="rounded-lg bg-white/5 px-2 py-1.5">
          <div className="text-[9px] text-slate-400 uppercase">Bitrate</div>
          <div className="text-xs font-semibold text-amber-300 tabular-nums">
            {bitrateKbps >= 1000 ? `${(bitrateKbps / 1000).toFixed(1)} Mbps` : `${bitrateKbps} kbps`}
          </div>
          <div className="text-[9px] text-slate-500">
            Drop {telemetry?.droppedFrames ?? 0}
          </div>
        </div>
      </div>

      {/* Per-stage timing breakdown */}
      <div className="space-y-1 text-[10px] border-t border-white/10 pt-2">
        <div className="flex items-center justify-between">
          <span className="text-slate-400 flex items-center gap-1">
            <Cpu className="w-3 h-3 text-cyan-400" /> Video
          </span>
          <span className="text-slate-100 truncate max-w-[185px]">
            {telemetry?.videoBackend || streamStatus?.videoBackend || 'Dirty-Tile Delta'}
          </span>
        </div>
        <div className="flex items-center justify-between">
          <span className="text-slate-400">Capture / Encode</span>
          <span className="text-slate-200 tabular-nums">
            {telemetry ? `${telemetry.captureMs} ms / ${telemetry.encodeMs} ms` : '—'}
          </span>
        </div>
        <div className="flex items-center justify-between">
          <span className="text-slate-400 flex items-center gap-1">
            <Volume2 className="w-3 h-3 text-emerald-400" /> Audio
          </span>
          <span className="text-slate-100 truncate max-w-[185px]">
            {telemetry?.audioBackend || streamStatus?.audioBackend || 'Standby'}
          </span>
        </div>
        <div className="flex items-center justify-between">
          <span className="text-slate-400 flex items-center gap-1">
            <Radio className="w-3 h-3 text-orange-400" /> Input Mode
          </span>
          <span className="text-slate-200">
            {pointerLocked ? 'Pointer Lock (Relative Binary)' : 'Binary Fast-Path + HW Cursor'}
          </span>
        </div>
      </div>

      {/* RTT Sparkline */}
      {latencyHistory.length > 1 && (
        <div className="mt-2.5 pt-2 border-t border-white/10">
          <div className="flex items-end gap-[2px] h-7">
            {latencyHistory.slice(-28).map((val, idx) => {
              const pct = Math.max(12, Math.min(100, Math.round((val / maxSpark) * 100)));
              const color =
                val < 50 ? 'bg-emerald-400/80' : val < 120 ? 'bg-amber-400/80' : 'bg-rose-400/80';
              return (
                <div
                  key={idx}
                  style={{ height: `${pct}%` }}
                  className={`flex-1 rounded-t-sm ${color}`}
                />
              );
            })}
          </div>
        </div>
      )}

      {(showH264Warn || showAudioWarn) && (
        <div className="mt-2.5 rounded-lg bg-amber-500/15 border border-amber-400/30 p-2 text-[10px] text-amber-200 flex items-start gap-1.5">
          <AlertTriangle className="w-3.5 h-3.5 shrink-0 mt-0.5 text-amber-400" />
          <span>
            {showH264Warn
              ? 'HW H.264 unavailable on host (using Dirty-Tile Delta). Place ffmpeg next to kestrel-agent to enable 60 FPS H.264.'
              : `Audio loopback unavailable: ${streamStatus?.audioBackend}`}
          </span>
        </div>
      )}
    </div>
  );
};
