import React, { useEffect, useState } from 'react';
import {
  CalendarClock,
  Clock,
  Play,
  Plus,
  RefreshCw,
  Trash2,
  XCircle,
  CheckCircle2,
  Loader2,
  ChevronDown,
  ChevronRight,
} from 'lucide-react';
import { api } from '../../lib/api';
import {
  DeviceSummary,
  JobRunRecord,
  SavedScriptRecord,
  ScheduledJobRecord,
} from '../../lib/types';

interface SchedulesJobsTabProps {
  devices: DeviceSummary[];
  scripts: SavedScriptRecord[];
  canOperate: boolean;
  onToast: (msg: string) => void;
}

const CRON_PRESETS = [
  { label: 'Sundays 03:00 UTC', value: '0 3 * * 0' },
  { label: 'Daily 04:00 UTC', value: '0 4 * * *' },
  { label: 'Weekdays 08:00 UTC (WoL)', value: '0 8 * * 1-5' },
  { label: 'Every 6 Hours', value: '0 */6 * * *' },
  { label: '1st of Month 02:00 UTC', value: '0 2 1 * *' },
];

export const SchedulesJobsTab: React.FC<SchedulesJobsTabProps> = ({
  devices,
  scripts,
  canOperate,
  onToast,
}) => {
  const [schedules, setSchedules] = useState<ScheduledJobRecord[]>([]);
  const [runs, setRuns] = useState<JobRunRecord[]>([]);
  const [loading, setLoading] = useState(false);
  const [expandedRunId, setExpandedRunId] = useState<string | null>(null);

  // New schedule state
  const [schedName, setSchedName] = useState('');
  const [cronExpr, setCronExpr] = useState('0 3 * * 0');
  const [schedAction, setSchedAction] = useState<ScheduledJobRecord['action']>('patch_install');
  const [targetType, setTargetType] = useState<'all' | 'group' | 'device'>('all');
  const [targetValue, setTargetValue] = useState('');
  const [scriptId, setScriptId] = useState('');
  const [rebootIfReq, setRebootIfReq] = useState(false);
  const [queueIfOffline, setQueueIfOffline] = useState(true);

  // Offline / Manual Queue Composer
  const [queueDeviceId, setQueueDeviceId] = useState('');
  const [queueAction, setQueueAction] = useState('patch_scan');
  const [queueScriptId, setQueueScriptId] = useState('');

  const permanentDevices = devices.filter((d) => d.access_mode === 'permanent');
  const groups = Array.from(
    new Set(permanentDevices.map((d) => (d.group || '').trim()).filter(Boolean))
  ).sort();

  const load = async () => {
    setLoading(true);
    try {
      const [s, r] = await Promise.all([api.listSchedules(), api.listJobRuns()]);
      setSchedules(s);
      setRuns(r);
    } catch (e) {
      onToast(e instanceof Error ? e.message : 'Failed to load schedules & jobs');
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const handleCreateSchedule = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!schedName.trim()) return;
    try {
      const payload: Record<string, unknown> = {};
      if (schedAction === 'run_script' && scriptId) payload.script_id = scriptId;
      if (schedAction === 'patch_install') {
        payload.include_os = true;
        payload.reboot_if_required = rebootIfReq;
      }
      const created = await api.createSchedule({
        name: schedName.trim(),
        cron_expr: cronExpr.trim(),
        action: schedAction,
        target_type: targetType,
        target_value: targetType === 'all' ? '' : targetValue,
        payload,
        queue_if_offline: queueIfOffline,
        enabled: true,
      });
      setSchedules((prev) => [...prev, created]);
      setSchedName('');
      onToast(`Scheduled "${created.name}"`);
    } catch (err) {
      onToast(err instanceof Error ? err.message : 'Invalid cron or schedule');
    }
  };

  const handleRunNow = async (s: ScheduledJobRecord) => {
    try {
      const res = await api.runScheduleNow(s.id);
      onToast(`Dispatched "${s.name}" to ${res.dispatched} host(s)`);
      load();
    } catch (err) {
      onToast(err instanceof Error ? err.message : 'Failed to run schedule');
    }
  };

  const handleDeleteSchedule = async (id: string) => {
    try {
      await api.deleteSchedule(id);
      setSchedules((prev) => prev.filter((s) => s.id !== id));
      onToast('Schedule deleted');
    } catch (err) {
      onToast(err instanceof Error ? err.message : 'Delete failed');
    }
  };

  const handleQueueManual = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!queueDeviceId) return;
    try {
      const payload: Record<string, unknown> = {};
      if (queueAction === 'run_script' && queueScriptId) payload.script_id = queueScriptId;
      if (queueAction === 'patch_install') payload.include_os = true;
      const run = await api.queueJobRun({
        device_id: queueDeviceId,
        action: queueAction,
        payload,
      });
      setRuns((prev) => [run, ...prev]);
      onToast(
        run.status === 'queued'
          ? `Queued "${run.action}" for ${run.device_name} (runs when back online)`
          : `Dispatched "${run.action}" to ${run.device_name}`
      );
    } catch (err) {
      onToast(err instanceof Error ? err.message : 'Failed to queue job');
    }
  };

  const handleCancelQueued = async (id: string) => {
    try {
      await api.cancelQueuedJob(id);
      setRuns((prev) => prev.filter((r) => r.id !== id));
      onToast('Queued job cancelled');
    } catch (err) {
      onToast(err instanceof Error ? err.message : 'Cancel failed');
    }
  };

  const queuedCount = runs.filter((r) => r.status === 'queued').length;

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2 text-xs text-slate-400">
          <CalendarClock className="w-4 h-4 text-orange-400" />
          <span>
            {schedules.filter((s) => s.enabled).length} active schedule(s) ·{' '}
            <span className="text-amber-300 font-medium">{queuedCount} queued for offline hosts</span>
          </span>
        </div>
        <button
          onClick={load}
          disabled={loading}
          className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-xs bg-slate-800 hover:bg-slate-700 text-slate-200 border border-slate-700"
        >
          <RefreshCw className={`w-3.5 h-3.5 ${loading ? 'animate-spin' : ''}`} />
          Refresh
        </button>
      </div>

      {canOperate && (
        <div className="grid grid-cols-1 lg:grid-cols-2 gap-4">
          {/* Scheduled Cron Maintenance / Power / WoL */}
          <form
            onSubmit={handleCreateSchedule}
            className="rounded-xl border border-slate-800 bg-slate-900/70 p-4 space-y-3"
          >
            <div className="text-xs font-semibold text-slate-200 uppercase tracking-wider">
              New Maintenance / Power / WoL Schedule (UTC Cron)
            </div>
            <div className="grid grid-cols-1 sm:grid-cols-2 gap-2">
              <input
                value={schedName}
                onChange={(e) => setSchedName(e.target.value)}
                placeholder="e.g. Sunday Patch Window"
                className="px-3 py-2 rounded-lg text-xs bg-slate-950 border border-slate-800 text-slate-100"
                required
              />
              <select
                value={schedAction}
                onChange={(e) => setSchedAction(e.target.value as ScheduledJobRecord['action'])}
                className="px-3 py-2 rounded-lg text-xs bg-slate-950 border border-slate-800 text-slate-100"
              >
                <option value="patch_scan">Scan Pending Patches</option>
                <option value="patch_install">Install All Patches</option>
                <option value="run_script">Run Saved Script</option>
                <option value="software_scan">Scan Software Inventory</option>
                <option value="update_agent">Update Host Agent</option>
                <option value="wol">Wake-on-LAN (Power On)</option>
                <option value="reboot">Scheduled Reboot</option>
                <option value="sleep">Scheduled Sleep / Suspend</option>
              </select>
            </div>
            <div className="grid grid-cols-1 sm:grid-cols-2 gap-2">
              <input
                value={cronExpr}
                onChange={(e) => setCronExpr(e.target.value)}
                placeholder="min hr dom mon dow (e.g. 0 3 * * 0)"
                className="px-3 py-2 rounded-lg text-xs font-mono bg-slate-950 border border-slate-800 text-slate-100"
                required
              />
              <select
                onChange={(e) => {
                  if (e.target.value) setCronExpr(e.target.value);
                }}
                value=""
                className="px-3 py-2 rounded-lg text-xs bg-slate-950 border border-slate-800 text-slate-300"
              >
                <option value="">Pick a preset...</option>
                {CRON_PRESETS.map((p) => (
                  <option key={p.value} value={p.value}>
                    {p.label} ({p.value})
                  </option>
                ))}
              </select>
            </div>
            <div className="grid grid-cols-1 sm:grid-cols-2 gap-2">
              <select
                value={targetType}
                onChange={(e) => {
                  setTargetType(e.target.value as 'all' | 'group' | 'device');
                  setTargetValue('');
                }}
                className="px-3 py-2 rounded-lg text-xs bg-slate-950 border border-slate-800 text-slate-100"
              >
                <option value="all">Target: All Permanent Hosts</option>
                <option value="group">Target: Device Group</option>
                <option value="device">Target: Single Device</option>
              </select>
              {targetType === 'group' ? (
                <select
                  value={targetValue}
                  onChange={(e) => setTargetValue(e.target.value)}
                  className="px-3 py-2 rounded-lg text-xs bg-slate-950 border border-slate-800 text-slate-100"
                  required
                >
                  <option value="">Choose group...</option>
                  {groups.map((g) => (
                    <option key={g} value={g}>
                      {g}
                    </option>
                  ))}
                </select>
              ) : targetType === 'device' ? (
                <select
                  value={targetValue}
                  onChange={(e) => setTargetValue(e.target.value)}
                  className="px-3 py-2 rounded-lg text-xs bg-slate-950 border border-slate-800 text-slate-100"
                  required
                >
                  <option value="">Choose device...</option>
                  {permanentDevices.map((d) => (
                    <option key={d.device_id} value={d.device_id}>
                      {d.name}
                    </option>
                  ))}
                </select>
              ) : schedAction === 'run_script' ? (
                <select
                  value={scriptId}
                  onChange={(e) => setScriptId(e.target.value)}
                  className="px-3 py-2 rounded-lg text-xs bg-slate-950 border border-slate-800 text-slate-100"
                  required
                >
                  <option value="">Choose saved script...</option>
                  {scripts.map((s) => (
                    <option key={s.id} value={s.id}>
                      {s.name}
                    </option>
                  ))}
                </select>
              ) : (
                <div />
              )}
            </div>
            {schedAction === 'run_script' && targetType !== 'all' && (
              <select
                value={scriptId}
                onChange={(e) => setScriptId(e.target.value)}
                className="w-full px-3 py-2 rounded-lg text-xs bg-slate-950 border border-slate-800 text-slate-100"
                required
              >
                <option value="">Choose saved script...</option>
                {scripts.map((s) => (
                  <option key={s.id} value={s.id}>
                    {s.name}
                  </option>
                ))}
              </select>
            )}
            <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
              <div className="flex flex-wrap items-center gap-3 text-xs text-slate-300">
                <label className="inline-flex items-center gap-1.5">
                  <input
                    type="checkbox"
                    checked={queueIfOffline}
                    onChange={(e) => setQueueIfOffline(e.target.checked)}
                  />
                  Queue if offline
                </label>
                {schedAction === 'patch_install' && (
                  <label className="inline-flex items-center gap-1.5">
                    <input
                      type="checkbox"
                      checked={rebootIfReq}
                      onChange={(e) => setRebootIfReq(e.target.checked)}
                    />
                    Auto-reboot if required
                  </label>
                )}
              </div>
              <button
                type="submit"
                className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-medium bg-orange-600 hover:bg-orange-500 text-white"
              >
                <Plus className="w-3.5 h-3.5" />
                Save Schedule
              </button>
            </div>
          </form>

          {/* Offline Job Queue Composer */}
          <form
            onSubmit={handleQueueManual}
            className="rounded-xl border border-slate-800 bg-slate-900/70 p-4 space-y-3"
          >
            <div className="text-xs font-semibold text-slate-200 uppercase tracking-wider">
              Queue Job (&ldquo;Run When Back Online&rdquo;)
            </div>
            <p className="text-xs text-slate-400">
              Select any offline laptop or online PC. Offline devices run queued tasks automatically the moment they reconnect.
            </p>
            <div className="grid grid-cols-1 sm:grid-cols-2 gap-2">
              <select
                value={queueDeviceId}
                onChange={(e) => setQueueDeviceId(e.target.value)}
                className="px-3 py-2 rounded-lg text-xs bg-slate-950 border border-slate-800 text-slate-100"
                required
              >
                <option value="">Select device...</option>
                {permanentDevices.map((d) => (
                  <option key={d.device_id} value={d.device_id}>
                    {d.name} ({d.online ? 'Online' : 'Offline — will queue'})
                  </option>
                ))}
              </select>
              <select
                value={queueAction}
                onChange={(e) => setQueueAction(e.target.value)}
                className="px-3 py-2 rounded-lg text-xs bg-slate-950 border border-slate-800 text-slate-100"
              >
                <option value="patch_scan">Patch Scan</option>
                <option value="patch_install">Install All Patches</option>
                <option value="run_script">Run Saved Script</option>
                <option value="software_scan">Scan Software Inventory</option>
                <option value="update_agent">Update Host Agent</option>
                <option value="reboot">Reboot Host</option>
                <option value="sleep">Sleep / Suspend</option>
              </select>
            </div>
            {queueAction === 'run_script' && (
              <select
                value={queueScriptId}
                onChange={(e) => setQueueScriptId(e.target.value)}
                className="w-full px-3 py-2 rounded-lg text-xs bg-slate-950 border border-slate-800 text-slate-100"
                required
              >
                <option value="">Select saved script...</option>
                {scripts.map((s) => (
                  <option key={s.id} value={s.id}>
                    {s.name}
                  </option>
                ))}
              </select>
            )}
            <div className="flex justify-end">
              <button
                type="submit"
                className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-medium bg-slate-800 hover:bg-slate-700 text-slate-100 border border-slate-700"
              >
                <Clock className="w-3.5 h-3.5 text-amber-400" />
                Queue / Dispatch Job
              </button>
            </div>
          </form>
        </div>
      )}

      {/* Active Schedules Table */}
      <div className="rounded-xl border border-slate-800 bg-slate-900/50 divide-y divide-slate-800/80">
        <div className="px-4 py-2.5 text-xs font-semibold text-slate-300 uppercase tracking-wider">
          Scheduled Jobs ({schedules.length})
        </div>
        {schedules.length === 0 ? (
          <div className="p-5 text-center text-xs text-slate-500">
            No recurring maintenance or power schedules yet.
          </div>
        ) : (
          schedules.map((s) => (
            <div key={s.id} className="p-3 flex flex-wrap items-center justify-between gap-2">
              <div className="min-w-0">
                <div className="flex flex-wrap items-center gap-2">
                  <span className="text-sm font-medium text-slate-100">{s.name}</span>
                  <span className="text-[11px] font-mono px-1.5 py-0.5 rounded bg-slate-800 text-orange-300">
                    {s.cron_expr}
                  </span>
                  <span className="text-[11px] px-1.5 py-0.5 rounded bg-slate-800 text-slate-300">
                    {s.action}
                  </span>
                  <span className="text-[11px] text-slate-400">
                    → {s.target_type === 'all' ? 'All Hosts' : `${s.target_type}: ${s.target_value}`}
                  </span>
                </div>
                <div className="text-[11px] text-slate-500 mt-0.5">
                  Next: {s.next_run_at ? new Date(s.next_run_at).toLocaleString() : '—'}
                  {s.last_run_at ? ` · Last: ${new Date(s.last_run_at).toLocaleString()}` : ''}
                </div>
              </div>
              {canOperate && (
                <div className="flex items-center gap-1.5">
                  <button
                    onClick={() => handleRunNow(s)}
                    className="inline-flex items-center gap-1 px-2.5 py-1 rounded text-xs bg-slate-800 hover:bg-slate-700 text-slate-200 border border-slate-700"
                  >
                    <Play className="w-3 h-3 text-emerald-400" />
                    Run Now
                  </button>
                  <button
                    onClick={() => handleDeleteSchedule(s.id)}
                    className="p-1.5 rounded text-slate-400 hover:text-red-400 hover:bg-slate-800"
                    title="Delete schedule"
                  >
                    <Trash2 className="w-3.5 h-3.5" />
                  </button>
                </div>
              )}
            </div>
          ))
        )}
      </div>

      {/* Job Run History & Offline Queue */}
      <div className="rounded-xl border border-slate-800 bg-slate-900/50">
        <div className="px-4 py-2.5 border-b border-slate-800 text-xs font-semibold text-slate-300 uppercase tracking-wider">
          Job Queue &amp; Run History ({runs.length})
        </div>
        <div className="divide-y divide-slate-800/70 max-h-96 overflow-y-auto">
          {runs.length === 0 ? (
            <div className="p-5 text-center text-xs text-slate-500">No job runs recorded yet.</div>
          ) : (
            runs.map((r) => {
              const expanded = expandedRunId === r.id;
              return (
                <div key={r.id} className="p-3">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <button
                      type="button"
                      onClick={() => setExpandedRunId(expanded ? null : r.id)}
                      className="flex items-center gap-2 text-left min-w-0"
                    >
                      {r.output ? (
                        expanded ? (
                          <ChevronDown className="w-3.5 h-3.5 text-slate-500 shrink-0" />
                        ) : (
                          <ChevronRight className="w-3.5 h-3.5 text-slate-500 shrink-0" />
                        )
                      ) : (
                        <span className="w-3.5" />
                      )}
                      {r.status === 'ok' ? (
                        <CheckCircle2 className="w-3.5 h-3.5 text-emerald-400 shrink-0" />
                      ) : r.status === 'failed' ? (
                        <XCircle className="w-3.5 h-3.5 text-red-400 shrink-0" />
                      ) : r.status === 'running' ? (
                        <Loader2 className="w-3.5 h-3.5 text-orange-400 animate-spin shrink-0" />
                      ) : (
                        <Clock className="w-3.5 h-3.5 text-amber-400 shrink-0" />
                      )}
                      <span className="text-xs font-medium text-slate-100 truncate">
                        {r.job_name}
                      </span>
                      <span className="text-xs text-slate-400">· {r.device_name}</span>
                      <span className="text-[10px] uppercase px-1.5 py-0.5 rounded bg-slate-800 text-slate-300">
                        {r.status}
                      </span>
                    </button>
                    <div className="flex items-center gap-2 text-[11px] text-slate-500">
                      <span>{r.summary}</span>
                      {canOperate && r.status === 'queued' && (
                        <button
                          onClick={() => handleCancelQueued(r.id)}
                          className="px-2 py-0.5 rounded bg-red-500/15 text-red-300 hover:bg-red-500/25"
                        >
                          Cancel
                        </button>
                      )}
                    </div>
                  </div>
                  {expanded && r.output && (
                    <pre className="mt-2 p-2.5 rounded-lg bg-slate-950 border border-slate-800 text-[11px] font-mono text-slate-300 overflow-x-auto max-h-48 whitespace-pre-wrap">
                      {r.output}
                    </pre>
                  )}
                </div>
              );
            })
          )}
        </div>
      </div>
    </div>
  );
};
