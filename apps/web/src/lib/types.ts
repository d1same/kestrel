export interface Capabilities {
  view_screen: boolean;
  input_control: boolean;
  clipboard: boolean;
  file_transfer: boolean;
  shell: boolean;
  audio: boolean;
  privacy_curtain: boolean;
  annotation: boolean;
}

export const FULL_CAPABILITIES: Capabilities = {
  view_screen: true,
  input_control: true,
  clipboard: true,
  file_transfer: true,
  shell: true,
  audio: true,
  privacy_curtain: true,
  annotation: true,
};

export const BACKSTAGE_CAPABILITIES: Capabilities = {
  view_screen: false,
  input_control: false,
  clipboard: false,
  file_transfer: true,
  shell: true,
  audio: false,
  privacy_curtain: false,
  annotation: false,
};

export function capabilitiesBitmask(caps: Capabilities): number {
  let mask = 0;
  if (caps.view_screen) mask |= 1 << 0;
  if (caps.input_control) mask |= 1 << 1;
  if (caps.clipboard) mask |= 1 << 2;
  if (caps.file_transfer) mask |= 1 << 3;
  if (caps.shell) mask |= 1 << 4;
  if (caps.audio) mask |= 1 << 5;
  if (caps.privacy_curtain) mask |= 1 << 6;
  if (caps.annotation) mask |= 1 << 7;
  return mask;
}

export const ChannelId = {
  Control: 0x00,
  Video: 0x01,
  Input: 0x02,
  Clipboard: 0x03,
  Files: 0x04,
  Shell: 0x05,
  Audio: 0x06,
  Telemetry: 0x07,
  Annotation: 0x08,
  Chat: 0x09,
  Cursor: 0x0a,
  Plugin: 0x80,
} as const;

export interface MonitorInfo {
  id: number;
  name: string;
  width: number;
  height: number;
  is_primary: boolean;
}

export interface DeviceTelemetry {
  cpu_percent: number;
  ram_used_mb: number;
  ram_total_mb: number;
  uptime_secs: number;
  monitors: MonitorInfo[];
  mac_addresses: string[];
  preview_jpeg_b64?: string | null;
  agent_build?: string | null;
  input_ready?: boolean | null;
  screen_ready?: boolean | null;
  disk_percent?: number | null;
  disk_free_gb?: number | null;
}

export interface DeviceSummary {
  device_id: string;
  name: string;
  os: 'windows' | 'macos' | 'linux' | 'other';
  os_version: string;
  arch: string;
  public_key_b64: string;
  access_mode: 'permanent' | 'quick_one_time';
  online: boolean;
  latency_ms?: number | null;
  connection_path: string;
  capabilities: Capabilities;
  last_seen: string;
  telemetry?: DeviceTelemetry | null;
  pairing_code_active: boolean;
  notes?: string;
  tags?: string[];
  group?: string;
  pinned?: boolean;
  auto_curtain?: boolean;
  auto_block_input?: boolean;
  auto_lock_on_disconnect?: boolean;
  rollout_channel?: 'stable' | 'canary' | 'pinned' | string;
}

export interface PendingPatch {
  id: string;
  name: string;
  current_version: string;
  available_version: string;
  source: string;
  is_security: boolean;
}

export interface PatchScanReport {
  checked_at: string;
  package_manager: string;
  updates: PendingPatch[];
  reboot_required: boolean;
  note?: string | null;
}

export interface DevicePatchCacheEntry {
  device_id: string;
  checked_at: string;
  pending_count: number;
  security_count: number;
  reboot_required: boolean;
  report?: PatchScanReport | null;
}

export interface PatchInstallResult {
  ok: boolean;
  installed_count: number;
  reboot_required: boolean;
  summary: string;
  output: string;
}

export interface ServiceInfo {
  name: string;
  display_name: string;
  status: string;
  start_type: string;
}

export interface SavedScriptRecord {
  id: string;
  name: string;
  description: string;
  shell: string;
  os_target: string;
  body: string;
  created_at: string;
  updated_at: string;
}

export interface ScriptRunResult {
  ok: boolean;
  exit_code: number;
  stdout: string;
  stderr: string;
  duration_ms: number;
  timed_out: boolean;
}

export interface BulkDeviceOutcome {
  device_id: string;
  device_name: string;
  ok: boolean;
  message: string;
  data?: unknown;
}

export interface WebhookConfig {
  enabled: boolean;
  url: string;
  events: {
    agent_online: boolean;
    agent_offline: boolean;
    session_started: boolean;
    login_failed: boolean;
    patch_completed: boolean;
    alert_triggered?: boolean;
    alert_resolved?: boolean;
    job_failed?: boolean;
  };
}

export type UserRole = 'admin' | 'technician' | 'viewer';

export interface UserAccountRecord {
  username: string;
  role: UserRole;
  allowed_groups: string[];
  totp_enabled: boolean;
  created_at: string;
}

export interface BrandingConfig {
  brand_name: string;
  tagline: string;
  accent_color: string;
  logo_data_url?: string | null;
}

export interface AlertRuleRecord {
  id: string;
  name: string;
  metric:
    | 'offline_mins'
    | 'cpu_percent'
    | 'ram_percent'
    | 'disk_percent'
    | 'reboot_required'
    | 'pending_patches';
  operator: 'gt' | 'gte' | 'eq' | 'lt' | 'lte';
  threshold: number;
  duration_secs: number;
  group_filter: string;
  enabled: boolean;
  cooldown_mins: number;
  auto_remediate_action: '' | 'restart_service' | 'run_script' | 'wol';
  auto_remediate_target: string;
  created_at: string;
  updated_at: string;
}

export interface AlertEventRecord {
  id: string;
  rule_id: string;
  rule_name: string;
  device_id: string;
  device_name: string;
  severity: string;
  state: 'firing' | 'resolved';
  message: string;
  triggered_at: string;
  resolved_at?: string | null;
  acknowledged: boolean;
}

export interface ScheduledJobRecord {
  id: string;
  name: string;
  cron_expr: string;
  action:
    | 'patch_scan'
    | 'patch_install'
    | 'run_script'
    | 'update_agent'
    | 'wol'
    | 'reboot'
    | 'sleep'
    | 'software_scan';
  target_type: 'all' | 'group' | 'device';
  target_value: string;
  payload_json: string;
  queue_if_offline: boolean;
  enabled: boolean;
  last_run_at?: string | null;
  next_run_at?: string | null;
  created_at: string;
  updated_at: string;
}

export interface JobRunRecord {
  id: string;
  job_id?: string | null;
  job_name: string;
  device_id: string;
  device_name: string;
  action: string;
  payload_json: string;
  status: 'queued' | 'running' | 'ok' | 'failed';
  exit_code?: number | null;
  summary: string;
  output: string;
  created_by: string;
  created_at: string;
  started_at?: string | null;
  finished_at?: string | null;
}

export interface InstalledSoftwareItem {
  name: string;
  version: string;
  publisher: string;
  package_id: string;
  source: string;
  install_date: string;
}

export interface SoftwareInventoryReport {
  collected_at: string;
  package_manager: string;
  items: InstalledSoftwareItem[];
  note?: string | null;
}

export interface FleetSoftwareCacheEntry {
  device_id: string;
  collected_at: string;
  package_manager: string;
  item_count: number;
  matched_count: number;
  report?: SoftwareInventoryReport | null;
}

export interface SoftwareActionResult {
  ok: boolean;
  action: string;
  package_id: string;
  summary: string;
  output: string;
}

export interface TelemetryPoint {
  ts_unix: number;
  cpu_percent: number;
  ram_percent: number;
  disk_percent: number;
  online: boolean;
}

export interface DeviceMetricsResponse {
  device_id: string;
  hours: number;
  uptime_percent: number;
  avg_cpu_percent: number;
  avg_ram_percent: number;
  points: TelemetryPoint[];
}

export interface SystemEventEntry {
  timestamp: string;
  level: string;
  source: string;
  event_id?: string | null;
  message: string;
}

export interface EventLogsReport {
  collected_at: string;
  log_source: string;
  entries: SystemEventEntry[];
  note?: string | null;
}

export interface DiskHealthItem {
  name: string;
  model: string;
  media_type: string;
  health_status: string;
  size_gb: number;
  temperature_c?: number | null;
  wear_percent?: number | null;
  power_on_hours?: number | null;
}

export interface DiskHealthReport {
  collected_at: string;
  encryption_status: string;
  encryption_details: string;
  disks: DiskHealthItem[];
  note?: string | null;
}

export interface FullDiagnosticsReport {
  hardware: {
    manufacturer: string;
    model: string;
    serial_number: string;
    bios_version: string;
    gpus: string[];
    hw_encoder?: string | null;
  };
  hostname: string;
  os_name: string;
  os_version: string;
  kernel_version: string;
  arch: string;
  uptime_secs: number;
  cpu_brand: string;
  physical_cores: number;
  logical_cores: number;
  cpu_freq_mhz: number;
  cpu_usage_percent: number;
  ram_used_mb: number;
  ram_total_mb: number;
  swap_used_mb: number;
  swap_total_mb: number;
  disks: Array<{
    name: string;
    mount_point: string;
    file_system: string;
    used_gb: number;
    total_gb: number;
    is_removable: boolean;
  }>;
  networks: Array<{
    name: string;
    mac: string;
    ips: string[];
    rx_mb: number;
    tx_mb: number;
  }>;
  processes: Array<{
    pid: number;
    name: string;
    memory_mb: number;
    cpu_percent: number;
  }>;
}

export interface SupportLinkRecord {
  token: string;
  label: string;
  allow_permanent: boolean;
  created_at: string;
  expires_at: string;
  used_count: number;
}

export interface AuditChainReport {
  valid: boolean;
  total_entries: number;
  chained_entries: number;
  first_broken_id?: number | null;
  head_hash?: string | null;
}

export interface ApiTokenRecord {
  id: string;
  name: string;
  role: UserRole;
  allowed_groups: string[];
  scopes: string[];
  created_by: string;
  created_at: string;
  expires_at?: string | null;
  last_used_at?: string | null;
}

export interface ApprovalRequestRecord {
  id: string;
  requester: string;
  action: string;
  device_id: string;
  device_name: string;
  payload_json: string;
  reason: string;
  status: 'pending' | 'executed' | 'rejected' | 'failed' | string;
  created_at: string;
  decided_by?: string | null;
  decided_at?: string | null;
  result_json?: string | null;
}

export interface OidcConfig {
  enabled: boolean;
  issuer_url: string;
  client_id: string;
  auto_provision_role: string;
  passkeys_enabled: boolean;
}

export interface AuditLogEntry {
  id: number;
  timestamp: string;
  actor: string;
  event_type: string;
  device_id?: string | null;
  remote_ip?: string | null;
  details: string;
  prev_hash?: string | null;
  entry_hash?: string | null;
}

export interface FileEntry {
  name: string;
  path: string;
  is_dir: boolean;
  size: number;
  modified?: number | null;
}

export interface ClipboardFileEntry {
  name: string;
  path: string;
  size: number;
}

export interface AuthStatus {
  initialized: boolean;
  authenticated: boolean;
  username?: string | null;
  role?: UserRole | null;
  allowed_groups?: string[];
  ephemeral: boolean;
  totp_enabled: boolean;
  pangolin_proxy_detected: boolean;
  public_url?: string | null;
  enroll_token?: string | null;
  server_version: string;
}

export interface AuthSessionView {
  session_id: string;
  username: string;
  ephemeral: boolean;
  ip: string;
  user_agent: string;
  created_at: string;
  expires_at: string;
  is_current: boolean;
}

export interface FleetPolicies {
  default_capabilities: Capabilities;
  system_inspector_enabled: boolean;
  require_6digit_for_quick_support: boolean;
  idle_lock_minutes: number;
}

export interface DownloadArtifact {
  id: string;
  label: string;
  platform: string;
  filename: string;
  description: string;
  available: boolean;
  size_bytes?: number | null;
  sha256?: string | null;
  source?: string | null;
  bundled_update_available?: boolean;
  download_url: string;
}

export type E2eePayload =
  | {
      kind: 'stream_config';
      monitor_id: number;
      fps: number;
      quality: number;
      scale: number;
      paused: boolean;
      lossless_sharpen?: boolean;
      native_res?: boolean;
      prefer_hw_h264?: boolean;
      audio_enabled?: boolean;
    }
  | { kind: 'request_keyframe' }
  | { kind: 'privacy_curtain'; enabled: boolean }
  | { kind: 'block_remote_input'; enabled: boolean }
  | { kind: 'special_action'; action: 'ctrl_alt_del' | 'lock_screen' | 'win_key' | 'alt_tab' | 'task_manager' }
  | { kind: 'e2ee_ping'; nonce: number; client_ts_ms: number }
  | {
      kind: 'e2ee_pong';
      nonce: number;
      client_ts_ms: number;
      capture_ms: number;
      encode_ms: number;
      bitrate_kbps: number;
      video_backend: string;
      audio_backend: string;
      fps_actual: number;
    }
  | {
      kind: 'viewer_feedback';
      last_frame_id: number;
      decode_queue_depth: number;
      fps_received: number;
      rtt_ms: number;
      dropped_frames: number;
    }
  | {
      kind: 'stream_status';
      video_backend: string;
      audio_backend: string;
      hw_h264_available: boolean;
      audio_available: boolean;
      note?: string | null;
    }
  | { kind: 'pairing_verify'; proof_hex: string }
  | { kind: 'pairing_verified'; ok: boolean; reason?: string | null }
  | {
      kind: 'cursor_update';
      cursor_id: number;
      css_kind: string;
      hotspot_x: number;
      hotspot_y: number;
      width: number;
      height: number;
      rgba_png_b64?: string | null;
      visible: boolean;
    }
  | { kind: 'mouse_delta'; dx: number; dy: number }
  | {
      kind: 'audio_pcm';
      sample_rate: number;
      channels: number;
      format?: number; // 0 = s16le PCM, 1 = IMA-ADPCM 4:1
      pcm_bytes: Uint8Array<ArrayBuffer>;
    }
  | {
      kind: 'video_frame';
      frame_id: number;
      monitor_id: number;
      width: number;
      height: number;
      codec: 'jpeg' | 'png_lossless' | 'webp' | 'h264' | 'av1' | 'tile_delta';
      is_keyframe: boolean;
      is_lossless_sharpen?: boolean;
      data_b64?: string;
      raw_bytes?: Uint8Array<ArrayBuffer>;
      capture_ms: number;
    }
  | { kind: 'mouse_move'; x: number; y: number }
  | { kind: 'mouse_button'; button: 'left' | 'right' | 'middle'; pressed: boolean; x: number; y: number }
  | { kind: 'mouse_wheel'; dx: number; dy: number }
  | {
      kind: 'key_event';
      code: string;
      key: string;
      pressed: boolean;
      ctrl: boolean;
      alt: boolean;
      shift: boolean;
      meta: boolean;
    }
  | { kind: 'text_input'; text: string }
  | { kind: 'clipboard_sync'; text: string }
  | { kind: 'clipboard_image'; png_b64: string; width: number; height: number }
  | { kind: 'clipboard_files_offer'; batch_id: string; files: ClipboardFileEntry[] }
  | { kind: 'clipboard_files_stage'; batch_id: string; filenames: string[] }
  | { kind: 'file_list_req'; req_id: string; path: string }
  | { kind: 'file_list_resp'; req_id: string; path: string; entries: FileEntry[]; error?: string | null }
  | { kind: 'file_download_req'; transfer_id: string; path: string }
  | {
      kind: 'file_chunk';
      transfer_id: string;
      filename: string;
      offset: number;
      total_size: number;
      data_b64: string;
      blake3_hex?: string | null;
      is_last: boolean;
    }
  | { kind: 'file_upload_start'; transfer_id: string; dest_dir: string; filename: string; total_size: number }
  | { kind: 'file_transfer_ack'; transfer_id: string; ok: boolean; message: string }
  | { kind: 'shell_open'; shell_id: string; cols: number; rows: number }
  | { kind: 'shell_input'; shell_id: string; data_b64: string }
  | { kind: 'shell_output'; shell_id: string; data_b64: string }
  | { kind: 'shell_resize'; shell_id: string; cols: number; rows: number }
  | { kind: 'shell_close'; shell_id: string }
  | { kind: 'chat_message'; sender: string; text: string; timestamp: number }
  | { kind: 'annotation_point'; x: number; y: number; color: string; clear: boolean }
  | { kind: 'plugin_message'; plugin_id: string; action: string; payload_json: string };
