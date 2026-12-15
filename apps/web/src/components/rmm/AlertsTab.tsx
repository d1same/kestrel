import React, { useEffect, useState } from 'react';
import {
  BellRing,
  Check,
  CheckCircle2,
  AlertTriangle,
  Plus,
  Trash2,
  RefreshCw,
  Wrench,
} from 'lucide-react';
import { api } from '../../lib/api';
import {
  AlertEventRecord,
  AlertRuleRecord,
  DeviceSummary,
  SavedScriptRecord,
} from '../../lib/types';

interface AlertsTabProps {
  devices: DeviceSummary[];
  scripts: SavedScriptRecord[];
  canOperate: boolean;
  onToast: (msg: string) => void;
}

const METRIC_OPTIONS: Array<{
  value: AlertRuleRecord['metric'];
  label: string;
  unit: string;
  defaultThreshold: number;
}> = [
  { value: 'offline_mins', label: 'Device Offline Duration', unit: 'min', defaultThreshold: 15 },
  { value: 'disk_percent', label: 'Disk Space Used', unit: '%', defaultThreshold: 90 },
  { value: 'cpu_percent', label: 'CPU Usage', unit: '%', defaultThreshold: 90 },
  { value: 'ram_percent', label: 'RAM Usage', unit: '%', defaultThreshold: 90 },
  { value: 'pending_patches', label: 'Pending Patches', unit: 'updates', defaultThreshold: 10 },
  { value: 'reboot_required', label: 'Reboot Required', unit: '', defaultThreshold: 1 },
];

export const AlertsTab: React.FC<AlertsTabProps> = ({
  devices,
  scripts,
  canOperate,
  onToast,
}) => {
  const [rules, setRules] = useState<AlertRuleRecord[]>([]);
  const [events, setEvents] = useState<AlertEventRecord[]>([]);
  const [loading, setLoading] = useState(false);
  const [creating, setCreating] = useState(false);

  const [name, setName] = useState('');
  const [metric, setMetric] = useState<AlertRuleRecord['metric']>('disk_percent');
  const [operator, setOperator] = useState<AlertRuleRecord['operator']>('gt');
  const [threshold, setThreshold] = useState(90);
  const [durationSecs, setDurationSecs] = useState(60);
  const [cooldownMins, setCooldownMins] = useState(30);
  const [groupFilter, setGroupFilter] = useState('');
  const [remediateAction, setRemediateAction] =
    useState<AlertRuleRecord['auto_remediate_action']>('');
  const [remediateTarget, setRemediateTarget] = useState('');

  const groups = Array.from(
    new Set(devices.map((d) => (d.group || '').trim()).filter(Boolean))
  ).sort();

  const load = async () => {
    setLoading(true);
    try {
      const [r, ev] = await Promise.all([api.listAlertRules(), api.listAlertEvents()]);
      setRules(r);
      setEvents(ev);
    } catch (e) {
      onToast(e instanceof Error ? e.message : 'Failed to load alerts');
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const handleCreate = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!name.trim()) return;
    setCreating(true);
    try {
      const created = await api.createAlertRule({
        name: name.trim(),
        metric,
        operator,
        threshold: metric === 'reboot_required' ? 1 : Number(threshold) || 0,
        duration_secs: Number(durationSecs) || 0,
        group_filter: groupFilter.trim(),
        enabled: true,
        cooldown_mins: Number(cooldownMins) || 30,
        auto_remediate_action: remediateAction,
        auto_remediate_target: remediateTarget.trim(),
      });
      setRules((prev) => [...prev, created]);
      setName('');
      setRemediateAction('');
      setRemediateTarget('');
      onToast(`Alert rule "${created.name}" created`);
    } catch (err) {
      onToast(err instanceof Error ? err.message : 'Failed to create alert rule');
    } finally {
      setCreating(false);
    }
  };

  const handleToggleRule = async (rule: AlertRuleRecord) => {
    try {
      const updated = await api.updateAlertRule(rule.id, {
        name: rule.name,
        metric: rule.metric,
        operator: rule.operator,
        threshold: rule.threshold,
        duration_secs: rule.duration_secs,
        group_filter: rule.group_filter,
        enabled: !rule.enabled,
        cooldown_mins: rule.cooldown_mins,
        auto_remediate_action: rule.auto_remediate_action,
        auto_remediate_target: rule.auto_remediate_target,
      });
      setRules((prev) => prev.map((r) => (r.id === rule.id ? updated : r)));
    } catch (err) {
      onToast(err instanceof Error ? err.message : 'Failed to update rule');
    }
  };

  const handleDeleteRule = async (id: string) => {
    try {
      await api.deleteAlertRule(id);
      setRules((prev) => prev.filter((r) => r.id !== id));
      onToast('Alert rule deleted');
    } catch (err) {
      onToast(err instanceof Error ? err.message : 'Failed to delete rule');
    }
  };

  const handleAck = async (id: string) => {
    try {
      await api.ackAlertEvent(id);
      setEvents((prev) => prev.map((e) => (e.id === id ? { ...e, acknowledged: true } : e)));
    } catch (err) {
      onToast(err instanceof Error ? err.message : 'Failed to acknowledge alert');
    }
  };

  const firingCount = events.filter((e) => e.state === 'firing').length;

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2 text-xs text-slate-400">
          <BellRing className="w-4 h-4 text-orange-400" />
          <span>
            {rules.filter((r) => r.enabled).length} active rule(s) ·{' '}
            <span className={firingCount > 0 ? 'text-red-400 font-semibold' : 'text-emerald-400'}>
              {firingCount} firing
            </span>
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
        <form
          onSubmit={handleCreate}
          className="rounded-xl border border-slate-800 bg-slate-900/70 p-4 space-y-3"
        >
          <div className="text-xs font-semibold text-slate-200 uppercase tracking-wider">
            New Alert &amp; Auto-Remediation Rule
          </div>
          <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-2.5">
            <input
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder="Rule name (e.g. Disk > 90%)"
              className="px-3 py-2 rounded-lg text-xs bg-slate-950 border border-slate-800 text-slate-100"
              required
            />
            <select
              value={metric}
              onChange={(e) => {
                const m = e.target.value as AlertRuleRecord['metric'];
                setMetric(m);
                const def = METRIC_OPTIONS.find((o) => o.value === m);
                if (def) setThreshold(def.defaultThreshold);
              }}
              className="px-3 py-2 rounded-lg text-xs bg-slate-950 border border-slate-800 text-slate-100"
            >
              {METRIC_OPTIONS.map((o) => (
                <option key={o.value} value={o.value}>
                  {o.label}
                </option>
              ))}
            </select>
            <div className="flex gap-1.5">
              <select
                value={operator}
                onChange={(e) => setOperator(e.target.value as AlertRuleRecord['operator'])}
                className="px-2 py-2 rounded-lg text-xs bg-slate-950 border border-slate-800 text-slate-100"
              >
                <option value="gt">&gt;</option>
                <option value="gte">&gt;=</option>
                <option value="eq">=</option>
              </select>
              <input
                type="number"
                value={threshold}
                onChange={(e) => setThreshold(Number(e.target.value))}
                disabled={metric === 'reboot_required'}
                className="w-full px-2.5 py-2 rounded-lg text-xs bg-slate-950 border border-slate-800 text-slate-100"
                placeholder="Threshold"
              />
            </div>
            <select
              value={groupFilter}
              onChange={(e) => setGroupFilter(e.target.value)}
              className="px-3 py-2 rounded-lg text-xs bg-slate-950 border border-slate-800 text-slate-100"
            >
              <option value="">All Device Groups</option>
              {groups.map((g) => (
                <option key={g} value={g}>
                  Group: {g}
                </option>
              ))}
            </select>
          </div>
          <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-2.5">
            <label className="flex items-center gap-2 text-xs text-slate-400">
              <span>Sustain (s)</span>
              <input
                type="number"
                min={0}
                max={3600}
                value={durationSecs}
                onChange={(e) => setDurationSecs(Number(e.target.value))}
                className="w-20 px-2 py-1.5 rounded-lg text-xs bg-slate-950 border border-slate-800 text-slate-100"
              />
            </label>
            <label className="flex items-center gap-2 text-xs text-slate-400">
              <span>Cooldown (m)</span>
              <input
                type="number"
                min={1}
                max={1440}
                value={cooldownMins}
                onChange={(e) => setCooldownMins(Number(e.target.value))}
                className="w-20 px-2 py-1.5 rounded-lg text-xs bg-slate-950 border border-slate-800 text-slate-100"
              />
            </label>
            <select
              value={remediateAction}
              onChange={(e) =>
                setRemediateAction(e.target.value as AlertRuleRecord['auto_remediate_action'])
              }
              className="px-3 py-2 rounded-lg text-xs bg-slate-950 border border-slate-800 text-slate-100"
            >
              <option value="">Auto-Remediation: None</option>
              <option value="restart_service">Auto-Restart OS Service</option>
              <option value="run_script">Auto-Run Saved Script</option>
              <option value="wol">Auto-Send Wake-on-LAN</option>
            </select>
            {remediateAction === 'run_script' ? (
              <select
                value={remediateTarget}
                onChange={(e) => setRemediateTarget(e.target.value)}
                className="px-3 py-2 rounded-lg text-xs bg-slate-950 border border-slate-800 text-slate-100"
              >
                <option value="">Select Script...</option>
                {scripts.map((s) => (
                  <option key={s.id} value={s.id}>
                    {s.name}
                  </option>
                ))}
              </select>
            ) : remediateAction === 'restart_service' ? (
              <input
                value={remediateTarget}
                onChange={(e) => setRemediateTarget(e.target.value)}
                placeholder="Service name (e.g. Spooler)"
                className="px-3 py-2 rounded-lg text-xs bg-slate-950 border border-slate-800 text-slate-100"
              />
            ) : (
              <button
                type="submit"
                disabled={creating}
                className="inline-flex items-center justify-center gap-1.5 px-3 py-2 rounded-lg text-xs font-medium bg-orange-600 hover:bg-orange-500 text-white"
              >
                <Plus className="w-3.5 h-3.5" />
                Add Alert Rule
              </button>
            )}
          </div>
          {(remediateAction === 'run_script' || remediateAction === 'restart_service') && (
            <div className="flex justify-end">
              <button
                type="submit"
                disabled={creating}
                className="inline-flex items-center gap-1.5 px-3 py-2 rounded-lg text-xs font-medium bg-orange-600 hover:bg-orange-500 text-white"
              >
                <Plus className="w-3.5 h-3.5" />
                Add Alert Rule
              </button>
            </div>
          )}
        </form>
      )}

      {/* Rules List */}
      <div className="rounded-xl border border-slate-800 bg-slate-900/50 divide-y divide-slate-800/80">
        {rules.length === 0 ? (
          <div className="p-6 text-center text-xs text-slate-500">
            No alert rules configured yet. Alerts fire to your configured Discord / Slack / ntfy webhook and resolve automatically when healthy.
          </div>
        ) : (
          rules.map((r) => (
            <div key={r.id} className="p-3 flex flex-wrap items-center justify-between gap-2">
              <div className="min-w-0">
                <div className="flex items-center gap-2">
                  <span className="text-sm font-medium text-slate-100">{r.name}</span>
                  <span className="text-[11px] font-mono px-1.5 py-0.5 rounded bg-slate-800 text-slate-300">
                    {r.metric} {r.operator} {r.threshold}
                  </span>
                  {r.group_filter && (
                    <span className="text-[11px] px-1.5 py-0.5 rounded bg-slate-800 text-slate-400">
                      {r.group_filter}
                    </span>
                  )}
                  {r.auto_remediate_action && (
                    <span className="inline-flex items-center gap-1 text-[11px] px-1.5 py-0.5 rounded bg-orange-500/15 text-orange-300">
                      <Wrench className="w-3 h-3" />
                      {r.auto_remediate_action}
                      {r.auto_remediate_target ? `: ${r.auto_remediate_target}` : ''}
                    </span>
                  )}
                </div>
                <div className="text-[11px] text-slate-500 mt-0.5">
                  Sustain {r.duration_secs}s · Cooldown {r.cooldown_mins}m
                </div>
              </div>
              {canOperate && (
                <div className="flex items-center gap-2">
                  <button
                    onClick={() => handleToggleRule(r)}
                    className={`px-2.5 py-1 rounded-md text-xs border ${
                      r.enabled
                        ? 'bg-emerald-500/15 text-emerald-300 border-emerald-500/30'
                        : 'bg-slate-800 text-slate-400 border-slate-700'
                    }`}
                  >
                    {r.enabled ? 'Enabled' : 'Paused'}
                  </button>
                  <button
                    onClick={() => handleDeleteRule(r.id)}
                    className="p-1.5 rounded-md text-slate-400 hover:text-red-400 hover:bg-slate-800"
                    title="Delete rule"
                  >
                    <Trash2 className="w-3.5 h-3.5" />
                  </button>
                </div>
              )}
            </div>
          ))
        )}
      </div>

      {/* Alert History Feed */}
      <div className="rounded-xl border border-slate-800 bg-slate-900/50">
        <div className="px-4 py-2.5 border-b border-slate-800 text-xs font-semibold text-slate-300 uppercase tracking-wider">
          Recent Alert Events ({events.length})
        </div>
        <div className="divide-y divide-slate-800/70 max-h-80 overflow-y-auto">
          {events.length === 0 ? (
            <div className="p-5 text-center text-xs text-slate-500">
              All clear — no alerts triggered.
            </div>
          ) : (
            events.map((ev) => (
              <div key={ev.id} className="p-3 flex items-start justify-between gap-3">
                <div className="flex items-start gap-2.5 min-w-0">
                  {ev.state === 'firing' ? (
                    <AlertTriangle className="w-4 h-4 text-red-400 shrink-0 mt-0.5" />
                  ) : (
                    <CheckCircle2 className="w-4 h-4 text-emerald-400 shrink-0 mt-0.5" />
                  )}
                  <div className="min-w-0">
                    <div className="text-xs font-medium text-slate-100">
                      {ev.rule_name} · <span className="text-slate-300">{ev.device_name}</span>
                      <span
                        className={`ml-2 text-[10px] uppercase px-1.5 py-0.5 rounded ${
                          ev.state === 'firing'
                            ? 'bg-red-500/20 text-red-300'
                            : 'bg-emerald-500/20 text-emerald-300'
                        }`}
                      >
                        {ev.state}
                      </span>
                    </div>
                    <div className="text-xs text-slate-400 mt-0.5">{ev.message}</div>
                    <div className="text-[11px] text-slate-500 mt-0.5">
                      Triggered {new Date(ev.triggered_at).toLocaleString()}
                      {ev.resolved_at
                        ? ` · Resolved ${new Date(ev.resolved_at).toLocaleString()}`
                        : ''}
                    </div>
                  </div>
                </div>
                {canOperate && !ev.acknowledged && (
                  <button
                    onClick={() => handleAck(ev.id)}
                    className="inline-flex items-center gap-1 px-2 py-1 rounded text-[11px] bg-slate-800 hover:bg-slate-700 text-slate-200 border border-slate-700 shrink-0"
                  >
                    <Check className="w-3 h-3" />
                    Ack
                  </button>
                )}
              </div>
            ))
          )}
        </div>
      </div>
    </div>
  );
};
