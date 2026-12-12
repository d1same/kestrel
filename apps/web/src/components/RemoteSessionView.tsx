import React, { useEffect, useRef, useState } from 'react';
import { Terminal as XTerm } from '@xterm/xterm';
import { FitAddon } from '@xterm/addon-fit';
import {
  ShieldCheck,
  Monitor,
  MonitorOff,
  MouseOff,
  Maximize2,
  Minimize2,
  Columns2,
  Mic,
  MicOff,
  ChevronUp,
  ChevronDown,
  Video,
  Volume2,
  VolumeX,
  ExternalLink,
  PanelRight,
  FolderOpen,
  Folder,
  File,
  Terminal,
  Wrench,
  MessageSquare,
  Upload,
  Download,
  Lock,
  Command,
  Clipboard,
  Send,
  Smartphone,
  Cpu,
  ArrowUp,
  RefreshCw,
  Camera,
  Crosshair,
  Keyboard,
  RotateCcw,
  Activity,
  Globe,
  Info,
  Power,
  SlidersHorizontal,
  AlertTriangle,
  X,
} from 'lucide-react';
import { E2eeRemoteSession } from '../lib/session';
import { blake3Hex, fromBase64, toBase64 } from '../lib/crypto';
import {
  isWebCodecsH264Supported,
  LowLatencyAudioPlayer,
  WebCodecsH264Player,
} from '../lib/media';
import { DeviceDiagnosticsTab } from './DeviceDiagnosticsTab';
import {
  BACKSTAGE_CAPABILITIES,
  Capabilities,
  ChannelId,
  DeviceSummary,
  E2eePayload,
  FileEntry,
  FULL_CAPABILITIES,
  FullDiagnosticsReport,
  MonitorInfo,
} from '../lib/types';

interface RemoteSessionViewProps {
  device: DeviceSummary;
  username: string;
  initialTab?: 'info' | 'files' | 'terminal' | 'tools' | 'chat';
  initialMonitor?: number;
  pairingCode?: string;
  backgroundOnly?: boolean;
  defaultCapabilities?: Capabilities;
  onSwitchToDesktop?: () => void;
  onExit: () => void;
}

const QUALITY_PRESETS = {
  smooth: {
    label: 'Smooth Auto (Recommended)',
    fps: 45,
    quality: 76,
    scale: 1.0,
    lossless_sharpen: true,
    native_res: false,
    prefer_hw_h264: false, // Uses freeze-proof 64x64 Dirty-Tile Delta + Dirty-Region 4:4:4 Sharpen!
  },
  video_60: {
    label: '60 FPS Video Edit (H.264 HW)',
    fps: 60,
    quality: 80,
    scale: 1.0,
    lossless_sharpen: false,
    native_res: true,
    prefer_hw_h264: true,
  },
  studio_lossless: {
    label: 'Studio 4:4:4 Lossless',
    fps: 24,
    quality: 90,
    scale: 1.0,
    lossless_sharpen: true,
    native_res: true,
    prefer_hw_h264: false,
  },
  crisp_4k: {
    label: 'Crisp Native',
    fps: 24,
    quality: 84,
    scale: 1.0,
    lossless_sharpen: true,
    native_res: true,
    prefer_hw_h264: false,
  },
  balanced: {
    label: 'Balanced',
    fps: 24,
    quality: 68,
    scale: 0.85,
    lossless_sharpen: false,
    native_res: false,
    prefer_hw_h264: false,
  },
  low: {
    label: 'Low Bandwidth',
    fps: 15,
    quality: 48,
    scale: 0.6,
    lossless_sharpen: false,
    native_res: false,
    prefer_hw_h264: false,
  },
} as const;

type QualityKey = keyof typeof QUALITY_PRESETS;

export const RemoteSessionView: React.FC<RemoteSessionViewProps> = ({
  device,
  username,
  initialTab,
  initialMonitor = 0,
  pairingCode,
  backgroundOnly = false,
  defaultCapabilities,
  onSwitchToDesktop,
  onExit,
}) => {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const sessionRef = useRef<E2eeRemoteSession | null>(null);
  const h264PlayerRef = useRef<WebCodecsH264Player | null>(null);
  const audioPlayerRef = useRef<LowLatencyAudioPlayer | null>(null);
  const termContainerRef = useRef<HTMLDivElement | null>(null);
  const termRef = useRef<XTerm | null>(null);
  const fitRef = useRef<FitAddon | null>(null);
  const shellIdRef = useRef<string>('sh_main');
  const shellOpenedRef = useRef<boolean>(false);
  const mediaRecorderRef = useRef<MediaRecorder | null>(null);
  const recordedChunksRef = useRef<Blob[]>([]);
  const downloadsRef = useRef<Map<string, { filename: string; chunks: Uint8Array[]; total: number }>>(
    new Map()
  );

  const [status, setStatus] = useState<'connecting' | 'connected' | 'reconnecting' | 'error'>('connecting');
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [reconnectAttempt, setReconnectAttempt] = useState<number>(0);
  const [reconnectInSec, setReconnectInSec] = useState<number>(0);
  const [reconnectNonce, setReconnectNonce] = useState<number>(0);
  const [grantedCaps, setGrantedCaps] = useState<Capabilities>(device.capabilities);
  const [monitors, setMonitors] = useState<MonitorInfo[]>(device.telemetry?.monitors || []);
  const [monitorIdx, setMonitorIdx] = useState<number>(initialMonitor);
  const [quality, setQuality] = useState<QualityKey>('smooth');
  const [fps, setFps] = useState<number>(0);
  const [bitrateKbps, setBitrateKbps] = useState<number>(0);
  const [latencyMs, setLatencyMs] = useState<number>(device.latency_ms ?? 12);
  const [showShortcuts, setShowShortcuts] = useState<boolean>(false);
  const [frameSize, setFrameSize] = useState<{ w: number; h: number }>({ w: 1920, h: 1080 });
  const [viewportSize, setViewportSize] = useState<{ w: number; h: number }>({ w: 1280, h: 720 });
  const [isLosslessFrame, setIsLosslessFrame] = useState<boolean>(false);
  const [activeCodecLabel, setActiveCodecLabel] = useState<string>('4:4:4');
  const [pixelMode, setPixelMode] = useState<'fit' | 'fill' | 'pan' | 'scroll'>(() => {
    try {
      const saved = localStorage.getItem('kestrel_pixel_mode');
      if (saved === 'fit' || saved === 'fill' || saved === 'pan' || saved === 'scroll') return saved;
    } catch {
      // ignore
    }
    return 'fit';
  });
  const [matchLocalRes, setMatchLocalRes] = useState<boolean>(false);
  const [audioEnabled, setAudioEnabled] = useState<boolean>(false);
  const [viewOnly, setViewOnly] = useState<boolean>(false);
  const [curtain, setCurtain] = useState<boolean>(false);
  const [blockRemoteInput, setBlockRemoteInput] = useState<boolean>(false);
  const [lockOnDisconnect, setLockOnDisconnect] = useState<boolean>(false);
  const [hudCollapsed, setHudCollapsed] = useState<boolean>(false);
  const [hudMenu, setHudMenu] = useState<'none' | 'display' | 'more'>('none');
  const [dismissPermBanner, setDismissPermBanner] = useState<boolean>(false);
  const [isFullscreen, setIsFullscreen] = useState<boolean>(false);
  const [dictating, setDictating] = useState<boolean>(false);
  const [dictationPreview, setDictationPreview] = useState<string>('');
  const isPopoutWindow =
    typeof window !== 'undefined' && new URLSearchParams(window.location.search).has('popout');
  const [clipboardSync, setClipboardSync] = useState<boolean>(!isPopoutWindow);
  const [recording, setRecording] = useState<boolean>(false);
  const [drawerOpen, setDrawerOpen] = useState<boolean>(Boolean(initialTab) || backgroundOnly);
  const [drawerTab, setDrawerTab] = useState<'info' | 'files' | 'terminal' | 'tools' | 'chat'>(
    initialTab || 'info'
  );
  const [laserMode, setLaserMode] = useState<boolean>(false);
  const [laserDot, setLaserDot] = useState<{ x: number; y: number } | null>(null);
  const [typeSecretText, setTypeSecretText] = useState<string>('');
  const [latencyHistory, setLatencyHistory] = useState<number[]>([]);
  const latencyHistoryRef = useRef<number[]>([]);
  const infoTabVisibleRef = useRef<boolean>(false);
  infoTabVisibleRef.current = drawerOpen && drawerTab === 'info';
  const [diagReport, setDiagReport] = useState<FullDiagnosticsReport | null>(null);
  const [diagLoading, setDiagLoading] = useState<boolean>(false);
  const [actionFeedback, setActionFeedback] = useState<string | null>(null);
  const [mobilePadOpen, setMobilePadOpen] = useState<boolean>(
    typeof window !== 'undefined' && window.innerWidth < 768
  );

  // Refs for bi-directional clipboard & speech-to-text dictation
  const clipboardSyncRef = useRef<boolean>(true);
  const lastSyncedClipboardRef = useRef<string>('');
  const speechRecRef = useRef<{ stop: () => void } | null>(null);
  const feedbackTimerRef = useRef<number | null>(null);

  const flashFeedback = (msg: string) => {
    setActionFeedback(msg);
    if (feedbackTimerRef.current) window.clearTimeout(feedbackTimerRef.current);
    feedbackTimerRef.current = window.setTimeout(() => setActionFeedback(null), 3200);
  };

  useEffect(() => {
    clipboardSyncRef.current = clipboardSync;
  }, [clipboardSync]);

  // Files state
  const [currentPath, setCurrentPath] = useState<string>('~');
  const currentPathRef = useRef<string>('~');
  currentPathRef.current = currentPath;
  const [files, setFiles] = useState<FileEntry[]>([]);
  const [fileStatus, setFileStatus] = useState<string | null>(null);
  const [dragActive, setDragActive] = useState<boolean>(false);

  // Chat state
  const [chatMessages, setChatMessages] = useState<Array<{ sender: string; text: string }>>([]);
  const [chatInput, setChatInput] = useState<string>('');

  // Mobile trackpad cursor & zero-jank frame/input coalescing refs
  const cursorPosRef = useRef<{ x: number; y: number }>({ x: 0.5, y: 0.5 });
  const lastTouchRef = useRef<{ x: number; y: number } | null>(null);
  const frameCounterRef = useRef<number>(0);
  const bytesCounterRef = useRef<number>(0);
  const frameSizeRef = useRef<{ w: number; h: number }>({ w: 1920, h: 1080 });
  const isLosslessRef = useRef<boolean>(false);
  const activeCodecRef = useRef<string>('4:4:4');
  const canvasCtxRef = useRef<CanvasRenderingContext2D | null>(null);
  const decodingRef = useRef<boolean>(false);
  const pendingImageFrameRef = useRef<{ bytes: Uint8Array<ArrayBuffer>; mime: string } | null>(
    null
  );
  const paintChainRef = useRef<Promise<void>>(Promise.resolve());
  const frameEpochRef = useRef<number>(0);
  const pendingMouseRef = useRef<{ x: number; y: number } | null>(null);
  const lastMouseSendRef = useRef<number>(0);
  const mouseTimerRef = useRef<number | null>(null);
  const manualExitRef = useRef<boolean>(false);
  const hasConnectedOnceRef = useRef<boolean>(false);
  const reconnectAttemptRef = useRef<number>(0);
  const reconnectTimerRef = useRef<number | null>(null);
  const countdownTimerRef = useRef<number | null>(null);
  const streamPrefsRef = useRef<{
    monitorIdx: number;
    quality: QualityKey;
    audioEnabled: boolean;
    matchLocalRes: boolean;
    pixelMode: 'fit' | 'fill' | 'pan' | 'scroll';
  }>({
    monitorIdx: initialMonitor,
    quality: 'smooth',
    audioEnabled: false,
    matchLocalRes: false,
    pixelMode,
  });

  useEffect(() => {
    streamPrefsRef.current = { monitorIdx, quality, audioEnabled, matchLocalRes, pixelMode };
    try {
      localStorage.setItem('kestrel_pixel_mode', pixelMode);
    } catch {
      // ignore
    }
  }, [monitorIdx, quality, audioEnabled, matchLocalRes, pixelMode]);

  const clearReconnectTimers = () => {
    if (reconnectTimerRef.current !== null) {
      window.clearTimeout(reconnectTimerRef.current);
      reconnectTimerRef.current = null;
    }
    if (countdownTimerRef.current !== null) {
      window.clearInterval(countdownTimerRef.current);
      countdownTimerRef.current = null;
    }
  };

  const triggerReconnectNow = () => {
    clearReconnectTimers();
    setStatus('connecting');
    setErrorMsg(null);
    setReconnectInSec(0);
    setReconnectNonce((n) => n + 1);
  };

  // Track live viewport dimensions edge-to-edge (0px dead margins — HUD pill floats cleanly over top)
  useEffect(() => {
    const el = viewportRef.current;
    if (!el || backgroundOnly) return;
    const update = () => {
      setViewportSize({
        w: Math.max(240, el.clientWidth),
        h: Math.max(180, el.clientHeight),
      });
    };
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, [backgroundOnly, drawerOpen]);

  // Compute exact display CSS dimensions for edge-to-edge Fit, zero-bar Fill, or 1:1 native pixels
  const displayDims = (() => {
    const fw = Math.max(16, frameSize.w);
    const fh = Math.max(16, frameSize.h);
    const vw = Math.max(240, viewportSize.w);
    const vh = Math.max(180, viewportSize.h);
    if (pixelMode === 'fill') {
      return {
        w: Math.floor(vw),
        h: Math.floor(vh),
        overflows: false,
      };
    }
    if (pixelMode === 'fit') {
      const s = Math.min(vw / fw, vh / fh);
      return {
        w: Math.max(16, Math.floor(fw * s)),
        h: Math.max(16, Math.floor(fh * s)),
        overflows: false,
      };
    }
    const dpr = typeof window !== 'undefined' ? window.devicePixelRatio || 1 : 1;
    const nw = Math.max(16, Math.round(fw / dpr));
    const nh = Math.max(16, Math.round(fh / dpr));
    return {
      w: nw,
      h: nh,
      overflows: nw > vw + 2 || nh > vh + 2,
    };
  })();

  // FPS & live bitrate counter tick
  useEffect(() => {
    const t = window.setInterval(() => {
      setFps(frameCounterRef.current);
      setBitrateKbps(Math.round((bytesCounterRef.current * 8) / 1000));
      frameCounterRef.current = 0;
      bytesCounterRef.current = 0;
    }, 1000);
    return () => clearInterval(t);
  }, []);

  // Multi-monitor hotkeys (Ctrl+Alt+1..4) & Hide/Show HUD hotkey (Ctrl+Shift+H)
  useEffect(() => {
    const onGlobalKey = (e: KeyboardEvent) => {
      if (e.ctrlKey && e.altKey && ['1', '2', '3', '4'].includes(e.key)) {
        const idx = Number(e.key) - 1;
        if (idx >= 0 && idx < monitors.length) {
          e.preventDefault();
          applyStreamSettings(idx, quality);
        }
      } else if (e.ctrlKey && e.shiftKey && e.key.toLowerCase() === 'h' && !backgroundOnly) {
        e.preventDefault();
        setHudCollapsed((v) => !v);
      }
    };
    const onFsChange = () => setIsFullscreen(Boolean(document.fullscreenElement));
    const onWindowFocus = () => {
      if (clipboardSyncRef.current && grantedCaps.clipboard && status === 'connected') {
        void syncLocalClipboardToRemote();
      }
    };
    window.addEventListener('keydown', onGlobalKey);
    document.addEventListener('fullscreenchange', onFsChange);
    window.addEventListener('focus', onWindowFocus);
    return () => {
      window.removeEventListener('keydown', onGlobalKey);
      document.removeEventListener('fullscreenchange', onFsChange);
      window.removeEventListener('focus', onWindowFocus);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [monitors.length, quality, backgroundOnly, grantedCaps.clipboard, status]);

  // Stop speech recognition, MediaRecorder, terminal & mouse throttle timer cleanly on unmount
  useEffect(() => {
    return () => {
      if (mouseTimerRef.current !== null) {
        window.clearTimeout(mouseTimerRef.current);
        mouseTimerRef.current = null;
      }
      if (feedbackTimerRef.current !== null) {
        window.clearTimeout(feedbackTimerRef.current);
        feedbackTimerRef.current = null;
      }
      try {
        speechRecRef.current?.stop();
      } catch {
        // ignore
      }
      try {
        if (mediaRecorderRef.current && mediaRecorderRef.current.state !== 'inactive') {
          mediaRecorderRef.current.stop();
        }
      } catch {
        // ignore
      }
      try {
        termRef.current?.dispose();
        termRef.current = null;
      } catch {
        // ignore
      }
    };
  }, []);

  // Connect E2EE session + initialize WebCodecs H.264 & Audio engines
  useEffect(() => {
    const h264Player = new WebCodecsH264Player(
      (vframe) => {
        const canvas = canvasRef.current;
        if (canvas) {
          if (canvas.width !== vframe.displayWidth || canvas.height !== vframe.displayHeight) {
            canvas.width = vframe.displayWidth;
            canvas.height = vframe.displayHeight;
            canvasCtxRef.current = null;
          }
          const ctx =
            canvasCtxRef.current ||
            (canvasCtxRef.current = canvas.getContext('2d', {
              alpha: false,
              desynchronized: true,
            }));
          ctx?.drawImage(vframe, 0, 0);
        }
        vframe.close();
      },
      () => {
        sessionRef.current?.requestKeyframe();
      }
    );
    const audioPlayer = new LowLatencyAudioPlayer();
    h264PlayerRef.current = h264Player;
    audioPlayerRef.current = audioPlayer;

    const baseCaps = backgroundOnly ? BACKSTAGE_CAPABILITIES : FULL_CAPABILITIES;
    const requestedCaps: Capabilities = defaultCapabilities
      ? {
          view_screen: baseCaps.view_screen && defaultCapabilities.view_screen,
          input_control: baseCaps.input_control && defaultCapabilities.input_control,
          clipboard: baseCaps.clipboard && defaultCapabilities.clipboard,
          file_transfer: baseCaps.file_transfer && defaultCapabilities.file_transfer,
          shell: baseCaps.shell && defaultCapabilities.shell,
          audio: baseCaps.audio && defaultCapabilities.audio,
          privacy_curtain: baseCaps.privacy_curtain && defaultCapabilities.privacy_curtain,
          annotation: baseCaps.annotation && defaultCapabilities.annotation,
        }
      : baseCaps;

    let cancelled = false;
    const isPermanentDisconnect = (reason: string) =>
      /rejected|denied|invalid pairing|pairing code|unauthorized|401|forbidden|403|revoked|fingerprint|signature|user_disconnect|component_unmount|switch_to_desktop/i.test(
        reason
      );

    const scheduleReconnect = (rawReason: string) => {
      if (cancelled || manualExitRef.current) return;
      clearReconnectTimers();
      if (isPermanentDisconnect(rawReason)) {
        setStatus('error');
        setErrorMsg(rawReason);
        return;
      }
      const nextAttempt = reconnectAttemptRef.current + 1;
      if (nextAttempt > 60) {
        setStatus('error');
        setErrorMsg(`${rawReason} (host did not come back online after 60 attempts)`);
        return;
      }
      reconnectAttemptRef.current = nextAttempt;
      const delaySec = Math.min(5, nextAttempt + 1);
      const friendly =
        /host agent disconnected/i.test(rawReason)
          ? 'Host disconnected (rebooting or updating?)'
          : rawReason;
      setStatus('reconnecting');
      setErrorMsg(friendly);
      setReconnectAttempt(nextAttempt);
      setReconnectInSec(delaySec);
      let remaining = delaySec;
      countdownTimerRef.current = window.setInterval(() => {
        remaining = Math.max(0, remaining - 1);
        setReconnectInSec(remaining);
      }, 1000);
      reconnectTimerRef.current = window.setTimeout(() => {
        clearReconnectTimers();
        if (!cancelled && !manualExitRef.current) {
          setStatus('connecting');
          setReconnectNonce((n) => n + 1);
        }
      }, delaySec * 1000);
    };

    const sess = new E2eeRemoteSession(
      device,
      username,
      {
        onAccepted: ({ grantedCaps: caps, monitors: mons }) => {
          if (cancelled) return;
          clearReconnectTimers();
          reconnectAttemptRef.current = 0;
          hasConnectedOnceRef.current = true;
          setReconnectAttempt(0);
          setReconnectInSec(0);
          setErrorMsg(null);
          setGrantedCaps(caps);
          if (mons.length > 0) setMonitors(mons);
          setStatus('connected');
          const prefs = streamPrefsRef.current;
          if (!backgroundOnly && caps.view_screen) {
            const preset = QUALITY_PRESETS[prefs.quality];
            const isScaledFit = prefs.pixelMode === 'fit' || prefs.pixelMode === 'fill';
            sess.sendPayload(ChannelId.Control, {
              kind: 'stream_config',
              monitor_id: prefs.monitorIdx,
              fps: preset.fps,
              quality: preset.quality,
              scale: preset.scale,
              paused: false,
              lossless_sharpen: preset.lossless_sharpen,
              native_res: preset.native_res || !isScaledFit,
              prefer_hw_h264: preset.prefer_hw_h264 && isWebCodecsH264Supported(),
              audio_enabled: prefs.audioEnabled && caps.audio,
            });
          }
          if (caps.file_transfer) {
            sess.sendPayload(ChannelId.Files, {
              kind: 'file_list_req',
              req_id: 'init',
              path: '~',
            });
          }
        },
        onLatency: (ms) => {
          if (cancelled) return;
          setLatencyMs(ms);
          const nextHist = [...latencyHistoryRef.current.slice(-29), ms];
          latencyHistoryRef.current = nextHist;
          // Avoid re-rendering the entire session view every 3s unless the Info sparkline is visible
          if (infoTabVisibleRef.current) {
            setLatencyHistory(nextHist);
          }
        },
        onPayload: (_channel, payload) => {
          if (!cancelled) handleIncomingPayload(payload);
        },
        onClosed: (reason) => {
          scheduleReconnect(reason || 'host agent disconnected');
        },
        onError: (msg) => {
          scheduleReconnect(msg || 'connection lost');
        },
      },
      pairingCode,
      requestedCaps
    );
    sessionRef.current = sess;
    sess.connect();

    return () => {
      cancelled = true;
      clearReconnectTimers();
      if (shellOpenedRef.current) {
        sess.sendPayload(ChannelId.Shell, { kind: 'shell_close', shell_id: shellIdRef.current });
      }
      sess.close('component_unmount');
      sessionRef.current = null;
      h264Player.close();
      audioPlayer.close();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [device.device_id, reconnectNonce]);

  // Auto-fetch deep hardware & serial report when Info tab is opened
  const fetchDiagnostics = () => {
    setDiagLoading(true);
    sessionRef.current?.sendPayload(ChannelId.Plugin, {
      kind: 'plugin_message',
      plugin_id: 'system-inspector',
      action: 'full_report',
      payload_json: '{}',
    });
  };

  useEffect(() => {
    if (drawerOpen && drawerTab === 'info') {
      setLatencyHistory(latencyHistoryRef.current);
      if (status === 'connected' && !diagReport) {
        fetchDiagnostics();
      }
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [drawerOpen, drawerTab, status]);

  // Initialize xterm.js when Terminal tab is opened
  useEffect(() => {
    if (!drawerOpen || drawerTab !== 'terminal' || status !== 'connected') return;
    if (!termContainerRef.current) return;

    if (!termRef.current) {
      const term = new XTerm({
        cursorBlink: true,
        fontSize: 12,
        fontFamily: 'JetBrains Mono, Consolas, monospace',
        theme: {
          background: '#0B0E14',
          foreground: '#E2E8F0',
          cursor: '#22D3EE',
          selectionBackground: '#22D3EE44',
        },
      });
      const fit = new FitAddon();
      term.loadAddon(fit);
      term.open(termContainerRef.current);
      fit.fit();
      termRef.current = term;
      fitRef.current = fit;

      term.onData((data) => {
        const bytes = new TextEncoder().encode(data);
        sessionRef.current?.sendPayload(ChannelId.Shell, {
          kind: 'shell_input',
          shell_id: shellIdRef.current,
          data_b64: toBase64(bytes),
        });
      });

      if (!shellOpenedRef.current && grantedCaps.shell) {
        shellOpenedRef.current = true;
        sessionRef.current?.sendPayload(ChannelId.Shell, {
          kind: 'shell_open',
          shell_id: shellIdRef.current,
          cols: term.cols || 80,
          rows: term.rows || 24,
        });
      }
    } else {
      setTimeout(() => fitRef.current?.fit(), 50);
    }

    const container = termContainerRef.current;
    const ro = new ResizeObserver(() => {
      if (!fitRef.current || !termRef.current) return;
      try {
        fitRef.current.fit();
        if (shellOpenedRef.current) {
          sessionRef.current?.sendPayload(ChannelId.Shell, {
            kind: 'shell_resize',
            shell_id: shellIdRef.current,
            cols: termRef.current.cols || 80,
            rows: termRef.current.rows || 24,
          });
        }
      } catch {
        // ignore resize errors when hidden
      }
    });
    ro.observe(container);
    return () => ro.disconnect();
  }, [drawerOpen, drawerTab, status, grantedCaps.shell]);

  const applyTileDelta = (
    frameW: number,
    frameH: number,
    bytes: Uint8Array<ArrayBuffer>
  ) => {
    if (bytes.byteLength < 2) return;
    const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    const rectCount = view.getUint16(0, false);
    if (rectCount === 0) return;

    const rects: Array<{ x: number; y: number; mime: string; slice: Uint8Array<ArrayBuffer> }> = [];
    let off = 2;
    for (let i = 0; i < rectCount && off + 13 <= bytes.byteLength; i++) {
      const x = view.getUint16(off, false);
      const y = view.getUint16(off + 2, false);
      const fmt = bytes[off + 8];
      const len = view.getUint32(off + 9, false);
      off += 13;
      if (off + len > bytes.byteLength) break;
      rects.push({
        x,
        y,
        mime: fmt === 1 ? 'image/png' : 'image/jpeg',
        slice: bytes.subarray(off, off + len),
      });
      off += len;
    }
    if (rects.length === 0) return;

    // If a full base frame is waiting in the latest-frame slot, flush it onto paintChain FIRST
    // so it paints BEFORE this tile delta and can never overwrite a newer delta!
    const pendingFull = pendingImageFrameRef.current;
    if (pendingFull) {
      pendingImageFrameRef.current = null;
      const baseEpoch = frameEpochRef.current;
      const basePromise = createImageBitmap(new Blob([pendingFull.bytes], { type: pendingFull.mime }));
      paintChainRef.current = paintChainRef.current
        .then(async () => {
          const bmp = await basePromise;
          if (frameEpochRef.current === baseEpoch) {
            const canvas = canvasRef.current;
            if (canvas) {
              if (canvas.width !== bmp.width || canvas.height !== bmp.height) {
                canvas.width = bmp.width;
                canvas.height = bmp.height;
                canvasCtxRef.current = null;
              }
              const ctx =
                canvasCtxRef.current ||
                (canvasCtxRef.current = canvas.getContext('2d', {
                  alpha: false,
                  desynchronized: true,
                }));
              ctx?.drawImage(bmp, 0, 0);
            }
          }
          bmp.close();
        })
        .catch(() => {});
    }

    // Decode all dirty rects in parallel, then paint onto the canvas in strict arrival order
    const deltaEpoch = frameEpochRef.current;
    const decodedPromise = Promise.all(
      rects.map(async (r) => ({
        x: r.x,
        y: r.y,
        bmp: await createImageBitmap(new Blob([r.slice], { type: r.mime })),
      }))
    );

    paintChainRef.current = paintChainRef.current
      .then(async () => {
        const items = await decodedPromise;
        // Skip painting stale tiles if a newer full keyframe superseded this epoch
        if (frameEpochRef.current === deltaEpoch) {
          const canvas = canvasRef.current;
          if (canvas) {
            if (canvas.width !== frameW || canvas.height !== frameH) {
              canvas.width = frameW;
              canvas.height = frameH;
              canvasCtxRef.current = null;
            }
            const ctx =
              canvasCtxRef.current ||
              (canvasCtxRef.current = canvas.getContext('2d', {
                alpha: false,
                desynchronized: true,
              }));
            if (ctx) {
              for (const item of items) {
                ctx.drawImage(item.bmp, item.x, item.y);
              }
            }
          }
        }
        for (const item of items) {
          item.bmp.close();
        }
      })
      .catch(() => {});
  };

  const drainImageDecoder = () => {
    if (decodingRef.current) return;
    const next = pendingImageFrameRef.current;
    if (!next) return;
    pendingImageFrameRef.current = null;
    decodingRef.current = true;
    const myEpoch = frameEpochRef.current;

    const blob = new Blob([next.bytes], { type: next.mime });
    const bmpPromise = createImageBitmap(blob);
    paintChainRef.current = paintChainRef.current
      .then(async () => {
        const bmp = await bmpPromise;
        if (frameEpochRef.current === myEpoch) {
          const canvas = canvasRef.current;
          if (canvas) {
            if (canvas.width !== bmp.width || canvas.height !== bmp.height) {
              canvas.width = bmp.width;
              canvas.height = bmp.height;
              canvasCtxRef.current = null;
            }
            const ctx =
              canvasCtxRef.current ||
              (canvasCtxRef.current = canvas.getContext('2d', {
                alpha: false,
                desynchronized: true,
              }));
            if (ctx) {
              ctx.drawImage(bmp, 0, 0);
            }
          }
        }
        bmp.close();
      })
      .catch(() => {})
      .finally(() => {
        decodingRef.current = false;
        if (pendingImageFrameRef.current) {
          drainImageDecoder();
        }
      });
  };

  const handleIncomingPayload = (payload: E2eePayload) => {
    switch (payload.kind) {
      case 'video_frame': {
        frameCounterRef.current += 1;
        if (
          frameSizeRef.current.w !== payload.width ||
          frameSizeRef.current.h !== payload.height
        ) {
          frameSizeRef.current = { w: payload.width, h: payload.height };
          setFrameSize({ w: payload.width, h: payload.height });
        }
        const nextLossless = Boolean(payload.is_lossless_sharpen || payload.codec === 'png_lossless');
        if (isLosslessRef.current !== nextLossless) {
          isLosslessRef.current = nextLossless;
          setIsLosslessFrame(nextLossless);
        }
        const bytes =
          payload.raw_bytes ?? (payload.data_b64 ? fromBase64(payload.data_b64) : null);
        if (!bytes) break;
        bytesCounterRef.current += bytes.byteLength;

        if (payload.codec === 'h264') {
          if (activeCodecRef.current !== 'H264 HW') {
            activeCodecRef.current = 'H264 HW';
            setActiveCodecLabel('H264 HW');
          }
          h264PlayerRef.current?.decodeAnnexB(bytes, payload.is_keyframe);
          break;
        }

        if (payload.codec === 'tile_delta') {
          const nextLabel = nextLossless ? '4:4:4 LOSSLESS' : 'TILE DELTA';
          if (activeCodecRef.current !== nextLabel) {
            activeCodecRef.current = nextLabel;
            setActiveCodecLabel(nextLabel);
          }
          applyTileDelta(payload.width, payload.height, bytes);
          break;
        }

        const nextLabel = payload.codec === 'png_lossless' ? '4:4:4 LOSSLESS' : 'BIN-E2EE';
        if (activeCodecRef.current !== nextLabel) {
          activeCodecRef.current = nextLabel;
          setActiveCodecLabel(nextLabel);
        }
        const mime = payload.codec === 'png_lossless' ? 'image/png' : 'image/jpeg';
        // Full frame supersedes any stale queued deltas/base frames (zero queue lag!)
        frameEpochRef.current += 1;
        pendingImageFrameRef.current = { bytes, mime };
        drainImageDecoder();
        break;
      }
      case 'audio_pcm': {
        audioPlayerRef.current?.playPcm16(
          payload.pcm_bytes,
          payload.sample_rate,
          payload.channels
        );
        break;
      }
      case 'file_list_resp': {
        setCurrentPath(payload.path);
        setFiles(payload.entries);
        if (payload.error) setFileStatus(`Error: ${payload.error}`);
        else setFileStatus(null);
        break;
      }
      case 'file_chunk': {
        const map = downloadsRef.current;
        let rec = map.get(payload.transfer_id);
        if (!rec) {
          rec = { filename: payload.filename, chunks: [], total: payload.total_size };
          map.set(payload.transfer_id, rec);
        }
        const chunkBytes = payload.data_b64 ? fromBase64(payload.data_b64) : new Uint8Array(0);
        rec.chunks.push(chunkBytes);
        setFileStatus(`Downloading ${payload.filename}...`);
        if (payload.is_last) {
          const totalLen = rec.chunks.reduce((acc, c) => acc + c.length, 0);
          const merged = new Uint8Array(totalLen);
          let off = 0;
          for (const c of rec.chunks) {
            merged.set(c, off);
            off += c.length;
          }
          const verified = !payload.blake3_hex || blake3Hex(merged) === payload.blake3_hex;
          map.delete(payload.transfer_id);
          if (!verified) {
            setFileStatus(`Integrity error (BLAKE3 mismatch) on ${payload.filename}`);
            return;
          }
          const url = URL.createObjectURL(new Blob([merged]));
          const a = document.createElement('a');
          a.href = url;
          a.download = rec.filename;
          a.click();
          window.setTimeout(() => URL.revokeObjectURL(url), 10_000);
          setFileStatus(`Downloaded ${rec.filename} (BLAKE3 verified)`);
        }
        break;
      }
      case 'file_transfer_ack': {
        setFileStatus(payload.ok ? `OK: ${payload.message}` : `Failed: ${payload.message}`);
        if (payload.ok) {
          sessionRef.current?.sendPayload(ChannelId.Files, {
            kind: 'file_list_req',
            req_id: `refresh_${Date.now()}`,
            path: currentPathRef.current,
          });
        }
        break;
      }
      case 'shell_output': {
        const bytes = fromBase64(payload.data_b64);
        termRef.current?.write(bytes);
        break;
      }
      case 'clipboard_sync': {
        if (clipboardSyncRef.current && payload.text && payload.text !== lastSyncedClipboardRef.current) {
          lastSyncedClipboardRef.current = payload.text;
          navigator.clipboard?.writeText(payload.text).catch(() => {
            flashFeedback('Remote clipboard ready — click canvas to sync');
          });
        }
        break;
      }
      case 'chat_message': {
        setChatMessages((prev) => [...prev, { sender: payload.sender, text: payload.text }]);
        break;
      }
      case 'plugin_message': {
        if (payload.plugin_id === 'system-inspector') {
          try {
            const parsed = JSON.parse(payload.payload_json);
            if (payload.action === 'full_report_result') {
              setDiagReport(parsed as FullDiagnosticsReport);
              setDiagLoading(false);
            } else if (payload.action === 'action_result') {
              flashFeedback(parsed.message || (parsed.ok ? 'Done' : 'Failed'));
            }
          } catch {
            setDiagLoading(false);
          }
        }
        break;
      }
    }
  };

  const applyStreamSettings = (
    nextMon: number,
    nextQual: QualityKey,
    nextAudio: boolean = audioEnabled,
    nextMatchLocal: boolean = matchLocalRes,
    nextPixelMode: 'fit' | 'fill' | 'pan' | 'scroll' = pixelMode
  ) => {
    setMonitorIdx(nextMon);
    setQuality(nextQual);
    setAudioEnabled(nextAudio);
    setMatchLocalRes(nextMatchLocal);
    if (nextAudio) {
      audioPlayerRef.current?.enable();
    }
    const preset = QUALITY_PRESETS[nextQual];
    let effectiveScale: number = preset.scale;
    const isScaledFit = nextPixelMode === 'fit' || nextPixelMode === 'fill';
    // In 1:1 Pan or 1:1 Scroll mode, always stream true native remote pixels!
    let effectiveNative: boolean = preset.native_res || !isScaledFit;
    if (nextMatchLocal && isScaledFit && nextMon !== 999) {
      const mon = monitors[nextMon];
      const dpr = typeof window !== 'undefined' ? window.devicePixelRatio || 1 : 1;
      const localPhysicalW = Math.round(viewportSize.w * dpr);
      if (mon && mon.width > localPhysicalW && localPhysicalW >= 640) {
        effectiveScale = Math.max(0.35, Math.min(1.0, localPhysicalW / mon.width));
        effectiveNative = true;
      }
    }
    sessionRef.current?.sendPayload(ChannelId.Control, {
      kind: 'stream_config',
      monitor_id: nextMon,
      fps: preset.fps,
      quality: preset.quality,
      scale: effectiveScale,
      paused: false,
      lossless_sharpen: preset.lossless_sharpen,
      native_res: effectiveNative,
      prefer_hw_h264: preset.prefer_hw_h264 && isWebCodecsH264Supported(),
      audio_enabled: nextAudio,
    });
  };

  const normCoords = (e: React.MouseEvent<HTMLCanvasElement>) => {
    const rect = e.currentTarget.getBoundingClientRect();
    const x = Math.min(1, Math.max(0, (e.clientX - rect.left) / rect.width));
    const y = Math.min(1, Math.max(0, (e.clientY - rect.top) / rect.height));
    cursorPosRef.current = { x, y };
    return { x, y };
  };

  const mapMouseBtn = (btn: number): 'left' | 'right' | 'middle' =>
    btn === 2 ? 'right' : btn === 1 ? 'middle' : 'left';

  const handleViewportMouseMove = (e: React.MouseEvent<HTMLDivElement>) => {
    if (pixelMode !== 'pan') return;
    const vp = viewportRef.current;
    if (!vp) return;
    const maxX = vp.scrollWidth - vp.clientWidth;
    const maxY = vp.scrollHeight - vp.clientHeight;
    if (maxX <= 2 && maxY <= 2) return;
    const rect = vp.getBoundingClientRect();
    const vx = (e.clientX - rect.left) / Math.max(1, rect.width);
    const vy = (e.clientY - rect.top) / Math.max(1, rect.height);
    // Smooth proportional edge-to-edge pan with 8% margin so every corner & taskbar is effortlessly reachable
    const panX = Math.min(1, Math.max(0, (vx - 0.08) / 0.84));
    const panY = Math.min(1, Math.max(0, (vy - 0.08) / 0.84));
    if (maxX > 2) vp.scrollLeft = Math.round(panX * maxX);
    if (maxY > 2) vp.scrollTop = Math.round(panY * maxY);
  };

  const clearPendingMouseMove = () => {
    pendingMouseRef.current = null;
    if (mouseTimerRef.current !== null) {
      window.clearTimeout(mouseTimerRef.current);
      mouseTimerRef.current = null;
    }
  };

  const handleCanvasMouseMove = (e: React.MouseEvent<HTMLCanvasElement>) => {
    const { x, y } = normCoords(e);
    if (laserMode) {
      if (e.buttons === 1) {
        setLaserDot({ x, y });
        sessionRef.current?.sendPayload(ChannelId.Annotation, {
          kind: 'annotation_point',
          x,
          y,
          color: '#ef4444',
          clear: false,
        });
      }
      return;
    }
    if (viewOnly || !grantedCaps.input_control) return;
    const sess = sessionRef.current;
    if (!sess) return;

    // Coalesce high-frequency browser pointer events to ~83 Hz (12ms) with WebSocket backpressure guard
    const now = performance.now();
    const elapsed = now - lastMouseSendRef.current;
    if (elapsed >= 12 && sess.bufferedAmount < 64_000) {
      clearPendingMouseMove();
      lastMouseSendRef.current = now;
      sess.sendPayload(ChannelId.Input, { kind: 'mouse_move', x, y });
    } else {
      pendingMouseRef.current = { x, y };
      if (mouseTimerRef.current === null) {
        mouseTimerRef.current = window.setTimeout(() => {
          mouseTimerRef.current = null;
          const pt = pendingMouseRef.current;
          pendingMouseRef.current = null;
          const s = sessionRef.current;
          if (pt && s && s.bufferedAmount < 64_000) {
            lastMouseSendRef.current = performance.now();
            s.sendPayload(ChannelId.Input, { kind: 'mouse_move', x: pt.x, y: pt.y });
          }
        }, Math.max(4, 12 - elapsed));
      }
    }
  };

  const handleCanvasMouseDown = (e: React.MouseEvent<HTMLCanvasElement>) => {
    const { x, y } = normCoords(e);
    if (laserMode) {
      setLaserDot({ x, y });
      sessionRef.current?.sendPayload(ChannelId.Annotation, {
        kind: 'annotation_point',
        x,
        y,
        color: '#ef4444',
        clear: false,
      });
      setTimeout(() => setLaserDot(null), 1600);
      return;
    }
    if (viewOnly || !grantedCaps.input_control) return;
    clearPendingMouseMove();
    e.currentTarget.focus();
    sessionRef.current?.sendPayload(ChannelId.Input, {
      kind: 'mouse_button',
      button: mapMouseBtn(e.button),
      pressed: true,
      x,
      y,
    });
  };

  const handleTakeScreenshot = () => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const url = canvas.toDataURL('image/png');
    const a = document.createElement('a');
    a.href = url;
    a.download = `kestrel-${device.name}-${Date.now()}.png`;
    a.click();
  };

  const handleRunMaintenance = (cmd: string, confirmMsg?: string) => {
    if (confirmMsg && !window.confirm(confirmMsg)) return;
    sessionRef.current?.sendPayload(ChannelId.Plugin, {
      kind: 'plugin_message',
      plugin_id: 'system-inspector',
      action: 'maintenance',
      payload_json: JSON.stringify({ cmd }),
    });
  };

  const handleCanvasMouseUp = (e: React.MouseEvent<HTMLCanvasElement>) => {
    if (viewOnly || !grantedCaps.input_control) return;
    clearPendingMouseMove();
    const { x, y } = normCoords(e);
    sessionRef.current?.sendPayload(ChannelId.Input, {
      kind: 'mouse_button',
      button: mapMouseBtn(e.button),
      pressed: false,
      x,
      y,
    });
  };

  const handleCanvasWheel = (e: React.WheelEvent<HTMLCanvasElement>) => {
    if (viewOnly || !grantedCaps.input_control) return;
    sessionRef.current?.sendPayload(ChannelId.Input, {
      kind: 'mouse_wheel',
      dx: Math.sign(e.deltaX),
      dy: Math.sign(e.deltaY) * 2,
    });
  };

  const handleCanvasKey = (e: React.KeyboardEvent<HTMLCanvasElement>, pressed: boolean) => {
    if (viewOnly || !grantedCaps.input_control) return;
    // Do not forward Kestrel's own local hotkeys (Ctrl+Shift+H HUD toggle, Ctrl+Alt+1..4 monitor switch)
    if (e.ctrlKey && e.shiftKey && e.key.toLowerCase() === 'h') return;
    if (e.ctrlKey && e.altKey && ['1', '2', '3', '4'].includes(e.key)) return;
    // Before sending Ctrl+V / Cmd+V to the remote PC, push any updated local clipboard first
    if (pressed && (e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'v' && clipboardSyncRef.current) {
      void syncLocalClipboardToRemote();
    }
    e.preventDefault();
    sessionRef.current?.sendPayload(ChannelId.Input, {
      kind: 'key_event',
      code: e.code,
      key: e.key,
      pressed,
      ctrl: e.ctrlKey,
      alt: e.altKey,
      shift: e.shiftKey,
      meta: e.metaKey,
    });
  };

  const handleFileUpload = async (fileList: FileList | null) => {
    if (!fileList || fileList.length === 0 || !sessionRef.current) return;
    const file = fileList[0];
    const buf = new Uint8Array(await file.arrayBuffer());
    const transferId = `up_${Date.now()}`;
    const digest = blake3Hex(buf);
    setFileStatus(`Encrypting & uploading ${file.name}...`);
    sessionRef.current.sendPayload(ChannelId.Files, {
      kind: 'file_upload_start',
      transfer_id: transferId,
      dest_dir: currentPathRef.current,
      filename: file.name,
      total_size: buf.length,
    });

    const chunkSize = 160 * 1024;
    for (let off = 0; off < buf.length || (buf.length === 0 && off === 0); off += chunkSize) {
      const sess: E2eeRemoteSession | null = sessionRef.current;
      if (!sess) break;
      // Pace chunks against WebSocket backpressure so large uploads never freeze the UI or drop the WS
      while (sess.bufferedAmount > 1_500_000 && sessionRef.current === sess) {
        await new Promise((r) => window.setTimeout(r, 25));
      }
      if (sessionRef.current !== sess) break;
      const slice = buf.subarray(off, Math.min(buf.length, off + chunkSize));
      const isLast = off + chunkSize >= buf.length;
      sess.sendPayload(ChannelId.Files, {
        kind: 'file_chunk',
        transfer_id: transferId,
        filename: file.name,
        offset: off,
        total_size: buf.length,
        data_b64: toBase64(slice),
        blake3_hex: isLast ? digest : null,
        is_last: isLast,
      });
      if (buf.length > chunkSize && !isLast) {
        const pct = Math.min(99, Math.round(((off + slice.length) / buf.length) * 100));
        setFileStatus(`Uploading ${file.name} (${pct}%)...`);
        await new Promise((r) => window.setTimeout(r, 0));
      }
      if (buf.length === 0) break;
    }
  };

  const syncLocalClipboardToRemote = async (manual = false) => {
    try {
      const text = await navigator.clipboard.readText();
      if (text && (manual || text !== lastSyncedClipboardRef.current)) {
        lastSyncedClipboardRef.current = text;
        sessionRef.current?.sendPayload(ChannelId.Clipboard, { kind: 'clipboard_sync', text });
        if (manual) flashFeedback('Clipboard sent to remote PC');
      }
    } catch {
      if (manual) flashFeedback('Allow clipboard permission in browser to sync');
    }
  };

  const handlePushClipboard = () => void syncLocalClipboardToRemote(true);

  const toggleFullscreen = async () => {
    const win = window as unknown as {
      __KESTREL_DESKTOP__?: boolean;
      ipc?: { postMessage: (msg: string) => void };
    };
    if (win.__KESTREL_DESKTOP__ && win.ipc) {
      win.ipc.postMessage('toggle_fullscreen');
      setIsFullscreen((v) => !v);
      return;
    }
    try {
      if (!document.fullscreenElement) {
        await document.documentElement.requestFullscreen();
      } else {
        await document.exitFullscreen();
      }
    } catch {
      flashFeedback('Fullscreen blocked by browser');
    }
  };

  const handleSpreadMonitors = async () => {
    if (monitors.length <= 1) {
      flashFeedback('Remote PC has 1 display — use Pop Out to open a second window');
      return;
    }

    // Native Kestrel Console Desktop: use OS monitor layout directly (left-to-right, zero popup crashes!)
    const desktopWin = window as unknown as {
      __KESTREL_DESKTOP__?: boolean;
      ipc?: { postMessage: (msg: string) => void };
    };
    if (desktopWin.__KESTREL_DESKTOP__ && desktopWin.ipc) {
      // Main window shows leftmost Display 1 (index 0); native desktop opens Displays 2..N on Monitors 2..N
      if (monitorIdx !== 0) {
        applyStreamSettings(0, quality);
      }
      desktopWin.ipc.postMessage(
        `spread_monitors:${window.location.origin}|${device.device_id}|${monitors.length}`
      );
      flashFeedback(`Spreading ${monitors.length} displays left-to-right across your monitors`);
      return;
    }

    // Browser path: sort local screens left-to-right by (availLeft, availTop) so Monitor 1..N match Display 1..N
    type ScreenBounds = { availLeft: number; availTop: number; availWidth: number; availHeight: number };
    let sortedScreens: ScreenBounds[] = [];
    let currentLocalIdx = 0;
    try {
      const win = window as unknown as {
        getScreenDetails?: () => Promise<{
          screens: ScreenBounds[];
          currentScreen?: { availLeft: number; availTop: number };
        }>;
      };
      if (win.getScreenDetails) {
        const details = await win.getScreenDetails();
        sortedScreens = [...details.screens].sort(
          (a, b) => a.availLeft - b.availLeft || a.availTop - b.availTop
        );
        if (details.currentScreen) {
          const found = sortedScreens.findIndex(
            (s) =>
              s.availLeft === details.currentScreen?.availLeft &&
              s.availTop === details.currentScreen?.availTop
          );
          if (found >= 0) currentLocalIdx = found;
        }
      }
    } catch {
      // Permission declined or unsupported — fall back to offset popup placement
    }

    // Align THIS window with the remote display matching this physical monitor's left-to-right position
    const mainRemoteIdx = Math.min(currentLocalIdx, monitors.length - 1);
    if (monitorIdx !== mainRemoteIdx) {
      applyStreamSettings(mainRemoteIdx, quality);
    }

    const targets = monitors
      .map((_m, idx) => idx)
      .filter((idx) => idx !== mainRemoteIdx);

    // Open remaining displays staggered (250ms apart) so browser/WebView never crashes or drops popups
    let opened = 0;
    targets.forEach((remoteIdx, order) => {
      window.setTimeout(() => {
        const targetScreen = sortedScreens[remoteIdx];
        const features = targetScreen
          ? `left=${targetScreen.availLeft},top=${targetScreen.availTop},width=${targetScreen.availWidth},height=${targetScreen.availHeight}`
          : `left=${window.screenX + 60 * (order + 1)},top=${window.screenY + 40 * (order + 1)},width=1280,height=780`;
        const popup = window.open(
          `/?popout=${encodeURIComponent(device.device_id)}&monitor=${remoteIdx}`,
          `kestrel-mon-${device.device_id}-${remoteIdx}`,
          features
        );
        if (popup) opened += 1;
      }, order * 250);
    });
    flashFeedback(
      sortedScreens.length > 0
        ? `Spreading ${monitors.length} displays left-to-right across your monitors`
        : `Opening ${targets.length} additional display window(s)`
    );
  };

  const togglePrivacyCurtain = () => {
    if (!grantedCaps.privacy_curtain) {
      flashFeedback('Screen blanking is disabled on this device');
      return;
    }
    const next = !curtain;
    setCurtain(next);
    sessionRef.current?.sendPayload(ChannelId.Control, {
      kind: 'privacy_curtain',
      enabled: next,
    });
  };

  const toggleBlockRemoteInput = () => {
    if (!grantedCaps.privacy_curtain || !grantedCaps.input_control) {
      flashFeedback('Input blocking is disabled in Quick Support mode');
      return;
    }
    const next = !blockRemoteInput;
    setBlockRemoteInput(next);
    sessionRef.current?.sendPayload(ChannelId.Control, {
      kind: 'block_remote_input',
      enabled: next,
    });
  };

  const toggleVoiceDictation = () => {
    if (dictating) {
      try {
        speechRecRef.current?.stop();
      } catch {
        // ignore
      }
      speechRecRef.current = null;
      setDictating(false);
      setDictationPreview('');
      return;
    }
    if (!grantedCaps.input_control || viewOnly) {
      flashFeedback('Enable Full Control to use voice dictation');
      return;
    }
    type SpeechRecEvent = {
      resultIndex: number;
      results: ArrayLike<{ isFinal: boolean; 0: { transcript: string } }>;
    };
    type SpeechRecInstance = {
      continuous: boolean;
      interimResults: boolean;
      lang: string;
      onresult: ((e: SpeechRecEvent) => void) | null;
      onerror: ((e: { error: string }) => void) | null;
      onend: (() => void) | null;
      start: () => void;
      stop: () => void;
    };
    const w = window as unknown as {
      SpeechRecognition?: new () => SpeechRecInstance;
      webkitSpeechRecognition?: new () => SpeechRecInstance;
    };
    const Ctor = w.SpeechRecognition || w.webkitSpeechRecognition;
    if (!Ctor) {
      flashFeedback('Voice dictation requires Chrome, Edge, or Kestrel Console');
      return;
    }
    try {
      const rec = new Ctor();
      rec.continuous = true;
      rec.interimResults = true;
      rec.lang = navigator.language || 'en-US';
      rec.onresult = (ev) => {
        let interim = '';
        for (let i = ev.resultIndex; i < ev.results.length; i++) {
          const res = ev.results[i];
          const text = res[0]?.transcript || '';
          if (res.isFinal) {
            const cleaned = text.trim();
            if (cleaned) {
              sessionRef.current?.sendPayload(ChannelId.Input, {
                kind: 'text_input',
                text: `${cleaned} `,
              });
            }
          } else {
            interim += text;
          }
        }
        setDictationPreview(interim.trim());
      };
      rec.onerror = (ev) => {
        flashFeedback(`Mic error: ${ev.error}`);
        setDictating(false);
        setDictationPreview('');
        speechRecRef.current = null;
      };
      rec.onend = () => {
        setDictating(false);
        setDictationPreview('');
        speechRecRef.current = null;
      };
      rec.start();
      speechRecRef.current = rec;
      setDictating(true);
      flashFeedback('Voice dictation active — speak to type on remote PC');
    } catch {
      flashFeedback('Could not start microphone dictation');
    }
  };

  const handleDisconnect = () => {
    manualExitRef.current = true;
    clearReconnectTimers();
    if (lockOnDisconnect && grantedCaps.input_control) {
      sessionRef.current?.sendPayload(ChannelId.Control, {
        kind: 'special_action',
        action: 'lock_screen',
      });
    }
    try {
      speechRecRef.current?.stop();
    } catch {
      // ignore
    }
    sessionRef.current?.close('user_disconnect');
    onExit();
  };

  const toggleRecording = () => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    if (!recording) {
      try {
        const stream = canvas.captureStream(20);
        const preferredMime = ['video/webm;codecs=vp9', 'video/webm;codecs=vp8', 'video/webm'].find(
          (m) => typeof MediaRecorder !== 'undefined' && MediaRecorder.isTypeSupported(m)
        );
        const rec = preferredMime
          ? new MediaRecorder(stream, { mimeType: preferredMime })
          : new MediaRecorder(stream);
        recordedChunksRef.current = [];
        rec.ondataavailable = (ev) => {
          if (ev.data.size > 0) recordedChunksRef.current.push(ev.data);
        };
        rec.onstop = () => {
          const blob = new Blob(recordedChunksRef.current, { type: preferredMime || 'video/webm' });
          const url = URL.createObjectURL(blob);
          const a = document.createElement('a');
          a.href = url;
          a.download = `kestrel-${device.name}-${Date.now()}.webm`;
          a.click();
          window.setTimeout(() => URL.revokeObjectURL(url), 10_000);
        };
        rec.start();
        mediaRecorderRef.current = rec;
        setRecording(true);
      } catch {
        setRecording(false);
      }
    } else {
      mediaRecorderRef.current?.stop();
      mediaRecorderRef.current = null;
      setRecording(false);
    }
  };

  const sendChat = (e: React.FormEvent) => {
    e.preventDefault();
    if (!chatInput.trim()) return;
    const text = chatInput.trim();
    sessionRef.current?.sendPayload(ChannelId.Chat, {
      kind: 'chat_message',
      sender: username,
      text,
      timestamp: Math.floor(Date.now() / 1000),
    });
    setChatMessages((prev) => [...prev, { sender: 'You', text }]);
    setChatInput('');
  };

  const sendMobileQuickKey = (code: string, key: string) => {
    if (viewOnly || !grantedCaps.input_control) return;
    sessionRef.current?.sendPayload(ChannelId.Input, {
      kind: 'key_event',
      code,
      key,
      pressed: true,
      ctrl: false,
      alt: false,
      shift: false,
      meta: false,
    });
    sessionRef.current?.sendPayload(ChannelId.Input, {
      kind: 'key_event',
      code,
      key,
      pressed: false,
      ctrl: false,
      alt: false,
      shift: false,
      meta: false,
    });
  };

  return (
    <div className="fixed inset-0 z-40 bg-[#080B10] flex flex-col overflow-hidden select-none">
      {/* Top Bar: Background Backstage Header OR Floating Remote Desktop Pill */}
      {backgroundOnly ? (
        <header className="h-14 px-4 bg-[#11151E] border-b border-[#1F2937] flex items-center justify-between gap-3 shrink-0 z-30">
          <div className="flex items-center gap-2.5 min-w-0">
            <div className="flex items-center gap-1.5 px-2.5 py-1 rounded-lg bg-emerald-500/15 border border-emerald-500/30 text-emerald-300 text-xs font-semibold shrink-0">
              <ShieldCheck className="w-3.5 h-3.5" />
              <span>{device.name}</span>
            </div>
            <span className="text-[11px] font-mono px-2 py-0.5 rounded bg-zinc-800 border border-zinc-700 text-zinc-300 hidden sm:inline">
              Background Mode • 0 Video Bandwidth
            </span>
            <span className="text-[11px] font-mono text-slate-400 tabular-nums w-[48px]">
              {status === 'connected' ? `${latencyMs} ms` : '…'}
            </span>
          </div>
          <div className="flex items-center gap-2 shrink-0">
            {onSwitchToDesktop && (
              <button
                onClick={() => {
                  manualExitRef.current = true;
                  clearReconnectTimers();
                  sessionRef.current?.close('switch_to_desktop');
                  onSwitchToDesktop();
                }}
                className="px-3 py-1.5 rounded-lg bg-white hover:bg-zinc-200 text-zinc-950 text-xs font-semibold inline-flex items-center gap-1.5 transition"
              >
                <Monitor className="w-3.5 h-3.5" />
                Open Remote Desktop
              </button>
            )}
            <button
              onClick={handleDisconnect}
              className="px-3 py-1.5 rounded-lg bg-zinc-800 hover:bg-zinc-700 border border-zinc-700 text-zinc-100 text-xs font-medium transition"
            >
              Close
            </button>
          </div>
        </header>
      ) : hudCollapsed ? (
        <div className="absolute top-0 left-1/2 -translate-x-1/2 z-30">
          <button
            onClick={() => setHudCollapsed(false)}
            className="flex items-center gap-1.5 px-3 py-0.5 rounded-b-xl bg-[#131822]/85 hover:bg-[#131822] backdrop-blur-md border border-t-0 border-[#1F2937] text-slate-300 hover:text-white shadow-lg transition"
            title="Show Toolbar (Ctrl+Shift+H)"
            aria-label="Expand toolbar"
          >
            <ChevronDown className="w-4 h-4" />
            {(curtain || blockRemoteInput || dictating) && (
              <span className="w-1.5 h-1.5 rounded-full bg-amber-400" />
            )}
          </button>
        </div>
      ) : (
      <div className="absolute top-1.5 left-1/2 -translate-x-1/2 z-30 flex flex-col items-center">
        <div className="flex items-center gap-1.5 px-2 py-1 rounded-2xl bg-[#131822]/90 backdrop-blur-md border border-[#1F2937] shadow-2xl">
          {/* Device Pill -> Opens Display, Quality & Live Stats Popover */}
          <button
            onClick={() => setHudMenu((m) => (m === 'display' ? 'none' : 'display'))}
            className={`flex items-center gap-1.5 px-2.5 py-1 rounded-lg border text-xs font-semibold shrink-0 whitespace-nowrap transition ${
              hudMenu === 'display'
                ? 'bg-emerald-500/25 border-emerald-500/50 text-emerald-200'
                : 'bg-emerald-500/15 hover:bg-emerald-500/20 border-emerald-500/30 text-emerald-300'
            }`}
            title="Display, Quality & Connection Stats"
          >
            <ShieldCheck className="w-3.5 h-3.5 shrink-0" />
            <span>{device.name}</span>
            <ChevronDown className={`w-3.5 h-3.5 transition-transform ${hudMenu === 'display' ? 'rotate-180' : ''}`} />
          </button>

          {/* Show quick monitor cycle ONLY when remote PC actually has 2+ displays */}
          {monitors.length > 1 && (
            <button
              onClick={() => {
                const next = monitorIdx === 999 ? 0 : (monitorIdx + 1) % monitors.length;
                applyStreamSettings(next, quality);
              }}
              className="px-2 py-1 rounded-lg bg-[#0B0E14] hover:bg-zinc-900 border border-[#1F2937] text-[11px] font-mono text-slate-200 inline-flex items-center gap-1 shrink-0 transition"
              title="Switch Remote Display (Ctrl+Alt+1..4)"
            >
              <Monitor className="w-3.5 h-3.5 text-cyan-400" />
              <span>
                {monitorIdx === 999 ? 'All' : `${monitorIdx + 1}/${monitors.length}`}
              </span>
            </button>
          )}

          {/* Active Privacy / Recording indicators (1-click off) */}
          {curtain && (
            <button
              onClick={togglePrivacyCurtain}
              className="p-1.5 rounded-lg bg-amber-500/20 border border-amber-500/50 text-amber-300 shrink-0 transition"
              title="Remote Screen Blanked — Click to Restore"
              aria-label="Restore remote screen"
            >
              <MonitorOff className="w-3.5 h-3.5" />
            </button>
          )}
          {blockRemoteInput && (
            <button
              onClick={toggleBlockRemoteInput}
              className="p-1.5 rounded-lg bg-amber-500/20 border border-amber-500/50 text-amber-300 shrink-0 transition"
              title="Remote Mouse & Keyboard Blocked — Click to Unlock"
              aria-label="Unlock remote input"
            >
              <MouseOff className="w-3.5 h-3.5" />
            </button>
          )}
          {recording && (
            <button
              onClick={toggleRecording}
              className="p-1.5 rounded-lg bg-red-500/20 border border-red-500/50 text-red-400 animate-pulse shrink-0 transition"
              title="Recording Active — Click to Stop"
              aria-label="Stop recording"
            >
              <Video className="w-3.5 h-3.5" />
            </button>
          )}
          {laserMode && (
            <button
              onClick={() => setLaserMode(false)}
              className="p-1.5 rounded-lg bg-red-500/20 border border-red-500/50 text-red-400 shrink-0 transition"
              title="Laser Pointer Active — Click to Exit"
              aria-label="Exit laser pointer"
            >
              <Crosshair className="w-3.5 h-3.5" />
            </button>
          )}

          <div className="h-4 w-px bg-[#1F2937] shrink-0" />

          {/* Core Controls */}
          <button
            onClick={toggleFullscreen}
            className={`p-1.5 rounded-lg border shrink-0 transition ${
              isFullscreen
                ? 'bg-cyan-500/20 border-cyan-500/40 text-cyan-300'
                : 'bg-[#0B0E14] border-[#1F2937] text-slate-300 hover:text-white'
            }`}
            title={isFullscreen ? 'Exit Fullscreen (F11)' : 'Fullscreen (F11)'}
            aria-label="Toggle fullscreen"
          >
            {isFullscreen ? <Minimize2 className="w-3.5 h-3.5" /> : <Maximize2 className="w-3.5 h-3.5" />}
          </button>

          <button
            onClick={() => applyStreamSettings(monitorIdx, quality, !audioEnabled)}
            className={`p-1.5 rounded-lg border shrink-0 transition ${
              audioEnabled
                ? 'bg-emerald-500/20 border-emerald-500/40 text-emerald-300'
                : 'bg-[#0B0E14] border-[#1F2937] text-slate-300 hover:text-white'
            }`}
            title={audioEnabled ? 'Mute Remote Audio' : 'Remote Audio'}
            aria-label="Toggle remote audio"
          >
            {audioEnabled ? <Volume2 className="w-3.5 h-3.5" /> : <VolumeX className="w-3.5 h-3.5" />}
          </button>

          <button
            onClick={toggleVoiceDictation}
            className={`p-1.5 rounded-lg border shrink-0 transition ${
              dictating
                ? 'bg-red-500/20 border-red-500/50 text-red-400 animate-pulse'
                : 'bg-[#0B0E14] border-[#1F2937] text-slate-300 hover:text-white'
            }`}
            title={dictating ? 'Stop Voice Dictation' : 'Mic Speech-to-Text'}
            aria-label="Toggle voice dictation"
          >
            {dictating ? <Mic className="w-3.5 h-3.5" /> : <MicOff className="w-3.5 h-3.5" />}
          </button>

          {/* Controls & Security Dropdown (Privacy, Capture, Monitors, Shortcuts) */}
          <button
            onClick={() => setHudMenu((m) => (m === 'more' ? 'none' : 'more'))}
            className={`p-1.5 rounded-lg border shrink-0 transition ${
              hudMenu === 'more'
                ? 'bg-cyan-500/20 border-cyan-500/40 text-cyan-300'
                : 'bg-[#0B0E14] border-[#1F2937] text-slate-300 hover:text-white'
            }`}
            title="Privacy, Capture & Controls"
            aria-label="More controls"
          >
            <SlidersHorizontal className="w-3.5 h-3.5" />
          </button>

          <button
            onClick={() => setMobilePadOpen((v) => !v)}
            className={`p-1.5 rounded-lg border shrink-0 transition md:hidden ${
              mobilePadOpen
                ? 'bg-cyan-500/20 border-cyan-500/40 text-cyan-300'
                : 'bg-[#0B0E14] border-[#1F2937] text-slate-300 hover:text-white'
            }`}
            title="Touch Trackpad"
            aria-label="Toggle touch trackpad"
          >
            <Smartphone className="w-3.5 h-3.5" />
          </button>

          <button
            onClick={() => {
              setHudMenu('none');
              setDrawerOpen((v) => !v);
            }}
            className={`p-1.5 rounded-lg border shrink-0 transition ${
              drawerOpen
                ? 'bg-cyan-500/20 border-cyan-500/40 text-cyan-300'
                : 'bg-[#0B0E14] border-[#1F2937] text-slate-300 hover:text-white'
            }`}
            title="Info, Files, Shell & Tools"
            aria-label="Toggle side panel"
          >
            <PanelRight className="w-3.5 h-3.5" />
          </button>

          <button
            onClick={() => {
              setHudMenu('none');
              setHudCollapsed(true);
            }}
            className="p-1.5 rounded-lg border shrink-0 bg-[#0B0E14] border-[#1F2937] text-slate-300 hover:text-white transition"
            title="Hide Toolbar (Ctrl+Shift+H)"
            aria-label="Hide toolbar"
          >
            <ChevronUp className="w-3.5 h-3.5" />
          </button>

          <button
            onClick={handleDisconnect}
            className="p-1.5 sm:px-2.5 sm:py-1 rounded-lg bg-red-600 hover:bg-red-500 text-white text-xs font-semibold shrink-0 inline-flex items-center gap-1 transition"
            title={lockOnDisconnect ? 'Disconnect & Lock Remote PC' : 'Disconnect'}
            aria-label="Disconnect"
          >
            <Power className="w-3.5 h-3.5" />
            <span className="hidden sm:inline">Disconnect</span>
          </button>
        </div>

        {/* Popover 1: Display, Quality & Connection Stats */}
        {hudMenu === 'display' && (
          <div className="mt-2 w-72 p-3.5 rounded-2xl bg-[#131822]/98 backdrop-blur-md border border-[#1F2937] shadow-2xl space-y-3 text-xs">
            {/* Live Stats Grid */}
            <div className="grid grid-cols-4 gap-1.5 p-2 rounded-xl bg-[#0B0E14] border border-[#1F2937] text-center font-mono tabular-nums">
              <div>
                <div className="text-[10px] text-slate-500">FPS</div>
                <div className="text-slate-100 font-semibold">{fps}</div>
              </div>
              <div>
                <div className="text-[10px] text-slate-500">Ping</div>
                <div className="text-slate-100 font-semibold">{latencyMs}ms</div>
              </div>
              <div>
                <div className="text-[10px] text-slate-500">Rate</div>
                <div className="text-slate-100 font-semibold">
                  {bitrateKbps >= 1000 ? `${(bitrateKbps / 1000).toFixed(1)}M` : `${bitrateKbps}k`}
                </div>
              </div>
              <div>
                <div className="text-[10px] text-slate-500">Mode</div>
                <div className="text-emerald-400 font-semibold">
                  {isLosslessFrame
                    ? '4:4:4'
                    : activeCodecLabel === 'H264 HW'
                      ? 'H.264'
                      : activeCodecLabel === 'TILE DELTA'
                        ? 'DELTA'
                        : 'LIVE'}
                </div>
              </div>
            </div>

            {/* Display Selection & Multi-Monitor */}
            {monitors.length > 0 && (
              <div className="space-y-1.5">
                <div className="flex items-center justify-between text-[11px] text-slate-400">
                  <span>Display</span>
                  <span className="font-mono text-[10px] text-slate-500">
                    {frameSize.w}×{frameSize.h}
                  </span>
                </div>
                <select
                  value={monitorIdx}
                  onChange={(e) => applyStreamSettings(Number(e.target.value), quality)}
                  className="w-full bg-[#0B0E14] border border-[#1F2937] rounded-lg px-2.5 py-1.5 text-xs text-slate-200 focus:outline-none"
                >
                  {monitors.map((m, i) => (
                    <option key={m.id} value={i}>
                      Display {i + 1}/{monitors.length} ({m.width}×{m.height})
                    </option>
                  ))}
                  {monitors.length > 1 && (
                    <option value={999}>
                      All Displays Combined ({monitors.length} screens)
                    </option>
                  )}
                </select>
                <div className="grid grid-cols-2 gap-1.5">
                  {monitors.length > 1 && (
                    <button
                      onClick={() => {
                        setHudMenu('none');
                        void handleSpreadMonitors();
                      }}
                      className="py-1.5 px-2 rounded-lg bg-[#0B0E14] hover:bg-zinc-900 border border-[#1F2937] text-[11px] text-slate-200 inline-flex items-center justify-center gap-1.5"
                    >
                      <Columns2 className="w-3.5 h-3.5 text-cyan-400" />
                      Spread All
                    </button>
                  )}
                  <button
                    onClick={() => {
                      setHudMenu('none');
                      const nextMon = monitors.length > 1 ? (monitorIdx + 1) % monitors.length : monitorIdx;
                      const url = `${window.location.origin}/?popout=${encodeURIComponent(device.device_id)}&monitor=${nextMon}`;
                      const desktopWin = window as unknown as {
                        __KESTREL_DESKTOP__?: boolean;
                        ipc?: { postMessage: (msg: string) => void };
                      };
                      if (desktopWin.__KESTREL_DESKTOP__ && desktopWin.ipc) {
                        desktopWin.ipc.postMessage(`popout_monitor:${url}|${nextMon}`);
                      } else {
                        window.open(
                          url,
                          `kestrel-mon-${device.device_id}-${nextMon}`,
                          'width=1280,height=780'
                        );
                      }
                    }}
                    className={`${monitors.length > 1 ? '' : 'col-span-2'} py-1.5 px-2 rounded-lg bg-[#0B0E14] hover:bg-zinc-900 border border-[#1F2937] text-[11px] text-slate-200 inline-flex items-center justify-center gap-1.5`}
                  >
                    <ExternalLink className="w-3.5 h-3.5 text-slate-400" />
                    Pop Out Window
                  </button>
                </div>
              </div>
            )}

            {/* Stream Quality & Fit / 1:1 */}
            <div className="space-y-1.5">
              <span className="text-[11px] text-slate-400 block">Quality &amp; Scaling</span>
              <select
                value={quality}
                onChange={(e) => applyStreamSettings(monitorIdx, e.target.value as QualityKey)}
                className="w-full bg-[#0B0E14] border border-[#1F2937] rounded-lg px-2.5 py-1.5 text-xs text-slate-200 focus:outline-none"
              >
                {Object.entries(QUALITY_PRESETS).map(([k, v]) => (
                  <option key={k} value={k}>
                    {v.label}
                  </option>
                ))}
              </select>
              <div className="grid grid-cols-4 p-0.5 rounded-lg bg-[#0B0E14] border border-[#1F2937] text-[11px]">
                <button
                  onClick={() => {
                    setPixelMode('fit');
                    applyStreamSettings(monitorIdx, quality, audioEnabled, matchLocalRes, 'fit');
                  }}
                  className={`py-1 rounded-md font-medium transition ${
                    pixelMode === 'fit' ? 'bg-zinc-800 text-white' : 'text-slate-400 hover:text-slate-200'
                  }`}
                  title="Edge-to-edge fit keeping original aspect ratio"
                >
                  Fit
                </button>
                <button
                  onClick={() => {
                    setPixelMode('fill');
                    applyStreamSettings(monitorIdx, quality, audioEnabled, matchLocalRes, 'fill');
                  }}
                  className={`py-1 rounded-md font-medium transition ${
                    pixelMode === 'fill' ? 'bg-zinc-800 text-white' : 'text-slate-400 hover:text-slate-200'
                  }`}
                  title="Fill 100% of window width & height with zero black bars"
                >
                  Fill
                </button>
                <button
                  onClick={() => {
                    setPixelMode('pan');
                    applyStreamSettings(monitorIdx, quality, audioEnabled, false, 'pan');
                  }}
                  className={`py-1 rounded-md font-medium transition ${
                    pixelMode === 'pan' ? 'bg-zinc-800 text-white' : 'text-slate-400 hover:text-slate-200'
                  }`}
                  title="Full 1:1 native pixels — move mouse to pan smoothly across larger screens"
                >
                  1:1 Pan
                </button>
                <button
                  onClick={() => {
                    setPixelMode('scroll');
                    applyStreamSettings(monitorIdx, quality, audioEnabled, false, 'scroll');
                  }}
                  className={`py-1 rounded-md font-medium transition ${
                    pixelMode === 'scroll' ? 'bg-zinc-800 text-white' : 'text-slate-400 hover:text-slate-200'
                  }`}
                  title="Full 1:1 native pixels with manual scrollbars"
                >
                  1:1
                </button>
              </div>
              {(pixelMode === 'fit' || pixelMode === 'fill') && (
                <button
                  type="button"
                  onClick={() => applyStreamSettings(monitorIdx, quality, audioEnabled, !matchLocalRes)}
                  className="w-full px-2 py-1.5 rounded-lg bg-[#0B0E14] hover:bg-zinc-900 border border-[#1F2937] flex items-center justify-between text-[11px] text-slate-300 transition"
                  title="Downscale larger remote screens to your window resolution to save bandwidth"
                >
                  <span>Match My Window Size</span>
                  <span className={`text-[10px] font-semibold px-1.5 py-0.5 rounded ${matchLocalRes ? 'bg-emerald-500/20 text-emerald-300' : 'text-slate-500'}`}>
                    {matchLocalRes ? 'ON' : 'OFF'}
                  </span>
                </button>
              )}
            </div>
          </div>
        )}

        {/* Popover 2: Privacy, Capture & Session Controls */}
        {hudMenu === 'more' && (
          <div className="mt-2 w-64 p-2 rounded-2xl bg-[#131822]/98 backdrop-blur-md border border-[#1F2937] shadow-2xl space-y-1 text-xs">
            {grantedCaps.privacy_curtain && (
              <>
                <button
                  onClick={togglePrivacyCurtain}
                  className="w-full px-2.5 py-2 rounded-xl hover:bg-zinc-800/80 flex items-center justify-between text-slate-200 transition"
                >
                  <span className="inline-flex items-center gap-2">
                    <MonitorOff className={`w-3.5 h-3.5 ${curtain ? 'text-amber-400' : 'text-slate-400'}`} />
                    Blank Remote Screen
                  </span>
                  <span className={`text-[10px] font-semibold px-1.5 py-0.5 rounded ${curtain ? 'bg-amber-500/20 text-amber-300' : 'text-slate-500'}`}>
                    {curtain ? 'ON' : 'OFF'}
                  </span>
                </button>

                <button
                  onClick={toggleBlockRemoteInput}
                  className="w-full px-2.5 py-2 rounded-xl hover:bg-zinc-800/80 flex items-center justify-between text-slate-200 transition"
                >
                  <span className="inline-flex items-center gap-2">
                    <MouseOff className={`w-3.5 h-3.5 ${blockRemoteInput ? 'text-amber-400' : 'text-slate-400'}`} />
                    Block Remote Input
                  </span>
                  <span className={`text-[10px] font-semibold px-1.5 py-0.5 rounded ${blockRemoteInput ? 'bg-amber-500/20 text-amber-300' : 'text-slate-500'}`}>
                    {blockRemoteInput ? 'ON' : 'OFF'}
                  </span>
                </button>
              </>
            )}

            <button
              onClick={() => setLockOnDisconnect((v) => !v)}
              className="w-full px-2.5 py-2 rounded-xl hover:bg-zinc-800/80 flex items-center justify-between text-slate-200 transition"
            >
              <span className="inline-flex items-center gap-2">
                <Lock className={`w-3.5 h-3.5 ${lockOnDisconnect ? 'text-emerald-400' : 'text-slate-400'}`} />
                Lock on Disconnect
              </span>
              <span className={`text-[10px] font-semibold px-1.5 py-0.5 rounded ${lockOnDisconnect ? 'bg-emerald-500/20 text-emerald-300' : 'text-slate-500'}`}>
                {lockOnDisconnect ? 'ON' : 'OFF'}
              </span>
            </button>

            <div className="h-px bg-[#1F2937] my-1" />

            <button
              onClick={() => {
                setHudMenu('none');
                handleTakeScreenshot();
              }}
              className="w-full px-2.5 py-2 rounded-xl hover:bg-zinc-800/80 flex items-center gap-2 text-slate-200 transition"
            >
              <Camera className="w-3.5 h-3.5 text-slate-400" />
              Save Screenshot (PNG)
            </button>

            <button
              onClick={() => {
                setHudMenu('none');
                setLaserMode((v) => !v);
              }}
              className="w-full px-2.5 py-2 rounded-xl hover:bg-zinc-800/80 flex items-center justify-between text-slate-200 transition"
            >
              <span className="inline-flex items-center gap-2">
                <Crosshair className={`w-3.5 h-3.5 ${laserMode ? 'text-red-400' : 'text-slate-400'}`} />
                Laser Pointer
              </span>
              <span className={`text-[10px] font-semibold px-1.5 py-0.5 rounded ${laserMode ? 'bg-red-500/20 text-red-300' : 'text-slate-500'}`}>
                {laserMode ? 'ON' : 'OFF'}
              </span>
            </button>

            <button
              onClick={() => {
                setHudMenu('none');
                toggleRecording();
              }}
              className="w-full px-2.5 py-2 rounded-xl hover:bg-zinc-800/80 flex items-center justify-between text-slate-200 transition"
            >
              <span className="inline-flex items-center gap-2">
                <Video className={`w-3.5 h-3.5 ${recording ? 'text-red-400' : 'text-slate-400'}`} />
                Record Session
              </span>
              <span className={`text-[10px] font-semibold px-1.5 py-0.5 rounded ${recording ? 'bg-red-500/20 text-red-300' : 'text-slate-500'}`}>
                {recording ? 'REC' : 'OFF'}
              </span>
            </button>

            <button
              onClick={() => {
                setHudMenu('none');
                setShowShortcuts(true);
              }}
              className="w-full px-2.5 py-2 rounded-xl hover:bg-zinc-800/80 flex items-center gap-2 text-slate-200 transition"
            >
              <Keyboard className="w-3.5 h-3.5 text-slate-400" />
              Keyboard Shortcuts
            </button>
          </div>
        )}
      </div>
      )}

      {/* Subtle Floating Action Toast & Live Voice Dictation Pill */}
      {!backgroundOnly &&
        !dismissPermBanner &&
        device.os === 'macos' &&
        (device.telemetry?.input_ready === false || device.telemetry?.screen_ready === false) && (
          <div className="absolute top-16 left-1/2 -translate-x-1/2 z-30 flex items-center gap-2.5 px-3.5 py-2 rounded-xl bg-amber-950/95 border border-amber-500/50 text-amber-100 text-xs shadow-xl max-w-xl">
            <AlertTriangle className="w-4 h-4 text-amber-400 shrink-0" />
            <span className="leading-snug">
              {device.telemetry?.input_ready === false && device.telemetry?.screen_ready === false
                ? 'macOS Screen Recording & Control permissions are missing — enable Kestrel Host Agent in System Settings → Privacy & Security.'
                : device.telemetry?.input_ready === false
                  ? 'macOS blocked mouse/keyboard control — enable Kestrel Host Agent in System Settings → Privacy & Security → Device Control and Data Access (Accessibility).'
                  : 'macOS Screen Recording permission is missing — enable Kestrel Host Agent in System Settings → Privacy & Security → Screen & System Audio Recording.'}
            </span>
            <button
              onClick={() => setDismissPermBanner(true)}
              className="text-amber-300 hover:text-white shrink-0"
              aria-label="Dismiss permission notice"
            >
              <X className="w-3.5 h-3.5" />
            </button>
          </div>
        )}
      {!backgroundOnly && actionFeedback && (
        <div className="absolute top-16 left-1/2 -translate-x-1/2 z-30 pointer-events-none px-3.5 py-1.5 rounded-xl bg-[#131822]/95 border border-emerald-500/30 text-emerald-300 text-xs shadow-xl">
          {actionFeedback}
        </div>
      )}
      {!backgroundOnly && dictating && (
        <div className="absolute bottom-4 left-1/2 -translate-x-1/2 z-30 flex items-center gap-2 px-3.5 py-1.5 rounded-xl bg-[#131822]/95 border border-red-500/40 text-xs text-zinc-100 shadow-xl max-w-md">
          <Mic className="w-3.5 h-3.5 text-red-400 animate-pulse shrink-0" />
          <span className="truncate">{dictationPreview || 'Listening — speak to type on remote PC…'}</span>
          <button
            onClick={toggleVoiceDictation}
            className="text-zinc-400 hover:text-white shrink-0"
            aria-label="Stop dictation"
          >
            <X className="w-3.5 h-3.5" />
          </button>
        </div>
      )}

      {/* Main Content Area: Remote Desktop Canvas + Collapsible Glass Drawer (or Full-Width Backstage) */}
      <div className="flex-1 flex min-h-0 relative">
        {!backgroundOnly && (
        <div
          ref={viewportRef}
          onMouseMove={handleViewportMouseMove}
          className={`flex-1 flex bg-[#06080D] relative p-0 ${
            displayDims.overflows
              ? 'items-start justify-start overflow-auto'
              : 'items-center justify-center overflow-hidden'
          }`}
        >
          {status === 'connecting' && !hasConnectedOnceRef.current && (
            <div className="text-center space-y-3 z-20">
              <div className="w-10 h-10 border-2 border-cyan-400 border-t-transparent rounded-full animate-spin mx-auto" />
              <div className="text-sm font-medium text-white">
                Negotiating X25519 + Ed25519 E2EE Handshake...
              </div>
              <div className="text-xs text-slate-400">
                Verifying host public key fingerprint (Relay-Blind)
              </div>
            </div>
          )}

          {(status === 'reconnecting' || (status === 'connecting' && hasConnectedOnceRef.current)) && (
            <div className="absolute inset-0 z-20 flex items-center justify-center bg-[#06080D]/75 backdrop-blur-[2px] p-4">
              <div className="max-w-md w-full p-6 rounded-2xl bg-[#131822]/95 border border-cyan-500/30 text-center space-y-3 shadow-2xl">
                <div className="w-8 h-8 border-2 border-cyan-400 border-t-transparent rounded-full animate-spin mx-auto" />
                <div className="text-sm font-semibold text-white">
                  {status === 'connecting'
                    ? `Reconnecting to ${device.name}…`
                    : `Waiting for ${device.name} to come back online…`}
                </div>
                <div className="text-xs text-slate-400 space-y-1">
                  <div>{errorMsg || 'Connection interrupted'}</div>
                  <div className="font-mono text-cyan-300">
                    {status === 'connecting'
                      ? `Attempt ${Math.max(1, reconnectAttempt)}/60 — connecting…`
                      : `Retrying in ${reconnectInSec}s • Attempt ${reconnectAttempt}/60`}
                  </div>
                </div>
                <div className="flex items-center justify-center gap-2 pt-1">
                  <button
                    onClick={triggerReconnectNow}
                    className="px-4 py-2 rounded-xl bg-cyan-400 hover:bg-cyan-300 text-[#0B0E14] text-xs font-semibold transition"
                  >
                    Reconnect Now
                  </button>
                  <button
                    onClick={handleDisconnect}
                    className="px-4 py-2 rounded-xl bg-zinc-800 hover:bg-zinc-700 border border-zinc-700 text-zinc-200 text-xs font-medium transition"
                  >
                    Return to Dashboard
                  </button>
                </div>
              </div>
            </div>
          )}

          {status === 'error' && (
            <div className="max-w-md p-6 rounded-2xl bg-[#131822] border border-red-500/30 text-center space-y-3 z-20">
              <div className="text-red-400 font-semibold">{errorMsg || 'Connection closed'}</div>
              <div className="flex items-center justify-center gap-2 pt-1">
                <button
                  onClick={() => {
                    reconnectAttemptRef.current = 0;
                    setReconnectAttempt(0);
                    triggerReconnectNow();
                  }}
                  className="px-4 py-2 rounded-xl bg-cyan-400 hover:bg-cyan-300 text-[#0B0E14] text-xs font-semibold transition"
                >
                  Try Again
                </button>
                <button
                  onClick={handleDisconnect}
                  className="px-4 py-2 rounded-xl bg-zinc-800 hover:bg-zinc-700 border border-zinc-700 text-zinc-200 text-xs font-medium transition"
                >
                  Return to Fleet Dashboard
                </button>
              </div>
            </div>
          )}

          <div
            className={`relative shrink-0 ${
              status === 'connected' || (hasConnectedOnceRef.current && status !== 'error')
                ? 'block'
                : 'hidden'
            }`}
            style={{ width: `${displayDims.w}px`, height: `${displayDims.h}px` }}
          >
            <canvas
              ref={canvasRef}
              tabIndex={0}
              onContextMenu={(e) => e.preventDefault()}
              onMouseMove={handleCanvasMouseMove}
              onMouseDown={(e) => {
                if (hudMenu !== 'none') setHudMenu('none');
                handleCanvasMouseDown(e);
              }}
              onMouseUp={handleCanvasMouseUp}
              onWheel={handleCanvasWheel}
              onKeyDown={(e) => handleCanvasKey(e, true)}
              onKeyUp={(e) => handleCanvasKey(e, false)}
              style={{ width: `${displayDims.w}px`, height: `${displayDims.h}px` }}
              className={`block border-0 rounded-none focus:outline-none ${
                laserMode ? 'cursor-crosshair' : ''
              } ${
                status === 'connected' || (hasConnectedOnceRef.current && status !== 'error')
                  ? 'block'
                  : 'hidden'
              }`}
            />
            {laserDot && (
              <div
                className="pointer-events-none absolute w-7 h-7 -ml-3.5 -mt-3.5 rounded-full border-2 border-red-500 bg-red-500/30 animate-ping"
                style={{ left: `${laserDot.x * 100}%`, top: `${laserDot.y * 100}%` }}
              />
            )}
          </div>
        </div>
        )}

        {/* Right-Edge Collapsible Glass Drawer OR Full-Width Background Backstage Workspace */}
        {(drawerOpen || backgroundOnly) && (
          <aside
            className={
              backgroundOnly
                ? 'flex-1 w-full max-w-5xl mx-auto bg-[#0D1119] border-x border-[#1F2937] flex flex-col z-20 select-text'
                : 'w-80 max-w-[90vw] bg-[#131822] border-l border-[#1F2937] flex flex-col pt-2 z-20'
            }
          >
            {backgroundOnly && status === 'connecting' && (
              <div className="px-4 py-2 bg-cyan-500/10 border-b border-cyan-500/20 text-xs text-cyan-200 flex items-center gap-2">
                <div className="w-3 h-3 border-2 border-cyan-400 border-t-transparent rounded-full animate-spin" />
                Establishing encrypted background channel (no screen capture)…
              </div>
            )}
            {backgroundOnly && status === 'reconnecting' && (
              <div className="px-4 py-2 bg-cyan-500/10 border-b border-cyan-500/20 text-xs text-cyan-200 flex items-center justify-between gap-2">
                <span className="flex items-center gap-2">
                  <div className="w-3 h-3 border-2 border-cyan-400 border-t-transparent rounded-full animate-spin" />
                  {errorMsg || 'Host disconnected'} — retrying in {reconnectInSec}s ({reconnectAttempt}/60)
                </span>
                <button
                  onClick={triggerReconnectNow}
                  className="px-2.5 py-1 rounded bg-cyan-400 text-[#0B0E14] text-[11px] font-semibold"
                >
                  Reconnect Now
                </button>
              </div>
            )}
            {backgroundOnly && status === 'error' && (
              <div className="px-4 py-2 bg-red-500/10 border-b border-red-500/20 text-xs text-red-300 flex items-center justify-between gap-2">
                <span>{errorMsg || 'Background session closed'}</span>
                <div className="flex items-center gap-1.5">
                  <button
                    onClick={() => {
                      reconnectAttemptRef.current = 0;
                      setReconnectAttempt(0);
                      triggerReconnectNow();
                    }}
                    className="px-2.5 py-1 rounded bg-cyan-400 text-[#0B0E14] text-[11px] font-semibold"
                  >
                    Retry
                  </button>
                  <button
                    onClick={handleDisconnect}
                    className="px-2.5 py-1 rounded bg-red-600 text-white text-[11px] font-medium"
                  >
                    Back to Devices
                  </button>
                </div>
              </div>
            )}
            <div className="grid grid-cols-5 gap-1 p-2 border-b border-zinc-800">
              {(
                [
                  { id: 'info', label: 'Info', icon: Cpu },
                  { id: 'files', label: 'Files', icon: FolderOpen },
                  { id: 'terminal', label: 'Shell', icon: Terminal },
                  { id: 'tools', label: 'Tools', icon: Wrench },
                  { id: 'chat', label: 'Chat', icon: MessageSquare },
                ] as const
              ).map(({ id, label, icon: Icon }) => (
                <button
                  key={id}
                  onClick={() => setDrawerTab(id)}
                  className={`flex flex-col items-center gap-1 py-1.5 rounded-lg text-[10px] font-medium transition ${
                    drawerTab === id
                      ? 'bg-zinc-800 text-zinc-100 border border-zinc-700'
                      : 'text-zinc-400 hover:text-white'
                  }`}
                >
                  <Icon className="w-3.5 h-3.5" />
                  {label}
                </button>
              ))}
            </div>

            <div className="flex-1 overflow-y-auto p-3">
              {drawerTab === 'info' && (
                <DeviceDiagnosticsTab
                  report={diagReport}
                  loading={diagLoading}
                  latencyHistory={latencyHistory}
                  actionFeedback={actionFeedback}
                  onRefresh={fetchDiagnostics}
                  onKillProcess={(pid, name) => {
                    if (!window.confirm(`End process ${name} (PID ${pid}) on ${device.name}?`)) return;
                    sessionRef.current?.sendPayload(ChannelId.Plugin, {
                      kind: 'plugin_message',
                      plugin_id: 'system-inspector',
                      action: 'kill_process',
                      payload_json: JSON.stringify({ pid }),
                    });
                    setTimeout(fetchDiagnostics, 600);
                  }}
                />
              )}
              {drawerTab === 'files' && (
                <div className="space-y-3">
                  <div className="text-[11px] uppercase tracking-wider text-slate-400 font-semibold">
                    Encrypted File Transfer
                  </div>
                  <label
                    onDragOver={(e) => {
                      e.preventDefault();
                      setDragActive(true);
                    }}
                    onDragLeave={() => setDragActive(false)}
                    onDrop={(e) => {
                      e.preventDefault();
                      setDragActive(false);
                      void handleFileUpload(e.dataTransfer.files);
                    }}
                    className={`block p-4 rounded-xl border border-dashed bg-[#0B0E14] text-center cursor-pointer transition ${
                      dragActive
                        ? 'border-cyan-400 bg-cyan-500/10'
                        : 'border-[#334155] hover:border-cyan-400/60'
                    }`}
                  >
                    <Upload className="w-5 h-5 text-cyan-400 mx-auto mb-1" />
                    <span className="text-xs text-slate-300 block">Drop or click for E2EE upload</span>
                    <span className="text-[10px] text-slate-500">BLAKE3 verified chunked transfer</span>
                    <input
                      type="file"
                      className="hidden"
                      onChange={(e) => {
                        void handleFileUpload(e.target.files);
                        e.target.value = '';
                      }}
                    />
                  </label>

                  {fileStatus && (
                    <div className="p-2 rounded-lg bg-cyan-500/10 border border-cyan-500/20 text-[11px] text-cyan-200 break-words">
                      {fileStatus}
                    </div>
                  )}

                  <div className="flex items-center gap-1.5">
                    <button
                      onClick={() => {
                        let parent = currentPath.replace(/[\\/][^\\/]+[\\/]?$/, '');
                        if (/^[A-Za-z]:$/.test(parent)) {
                          parent = `${parent}\\`;
                        } else if (!parent) {
                          parent = currentPath.startsWith('/') ? '/' : '~';
                        }
                        sessionRef.current?.sendPayload(ChannelId.Files, {
                          kind: 'file_list_req',
                          req_id: `up_${Date.now()}`,
                          path: parent,
                        });
                      }}
                      className="p-1.5 rounded-lg bg-[#0B0E14] border border-[#1F2937] text-slate-300 hover:text-white"
                      title="Parent Directory"
                    >
                      <ArrowUp className="w-3.5 h-3.5" />
                    </button>
                    <input
                      value={currentPath}
                      onChange={(e) => setCurrentPath(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter') {
                          sessionRef.current?.sendPayload(ChannelId.Files, {
                            kind: 'file_list_req',
                            req_id: `go_${Date.now()}`,
                            path: currentPath,
                          });
                        }
                      }}
                      className="flex-1 min-w-0 px-2 py-1 rounded-lg bg-[#0B0E14] border border-[#1F2937] font-mono text-[11px] text-slate-200"
                    />
                    <button
                      onClick={() =>
                        sessionRef.current?.sendPayload(ChannelId.Files, {
                          kind: 'file_list_req',
                          req_id: `ref_${Date.now()}`,
                          path: currentPath,
                        })
                      }
                      className="p-1.5 rounded-lg bg-[#0B0E14] border border-[#1F2937] text-slate-300 hover:text-white"
                    >
                      <RefreshCw className="w-3.5 h-3.5" />
                    </button>
                  </div>

                  <div className="space-y-1 max-h-80 overflow-y-auto">
                    {files.map((f) => (
                      <div
                        key={f.path}
                        className="flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-lg bg-[#0B0E14] hover:bg-slate-800/70 border border-[#1F2937]/60 text-xs"
                      >
                        <button
                          onClick={() => {
                            if (f.is_dir) {
                              sessionRef.current?.sendPayload(ChannelId.Files, {
                                kind: 'file_list_req',
                                req_id: `nav_${Date.now()}`,
                                path: f.path,
                              });
                            }
                          }}
                          className="flex items-center gap-1.5 truncate text-left text-slate-200"
                        >
                          {f.is_dir ? (
                            <Folder className="w-3.5 h-3.5 text-cyan-400 shrink-0" />
                          ) : (
                            <File className="w-3.5 h-3.5 text-slate-400 shrink-0" />
                          )}
                          <span className="truncate">{f.name}</span>
                        </button>
                        {!f.is_dir && (
                          <button
                            onClick={() =>
                              sessionRef.current?.sendPayload(ChannelId.Files, {
                                kind: 'file_download_req',
                                transfer_id: `dl_${Date.now()}`,
                                path: f.path,
                              })
                            }
                            className="p-1 rounded text-cyan-400 hover:bg-cyan-500/15 shrink-0"
                            title="Download Encrypted"
                          >
                            <Download className="w-3.5 h-3.5" />
                          </button>
                        )}
                      </div>
                    ))}
                    {files.length === 0 && (
                      <div className="text-xs text-slate-500 text-center py-4">
                        {grantedCaps.file_transfer
                          ? 'Empty folder or loading...'
                          : 'File Transfer disabled by host consent toggle'}
                      </div>
                    )}
                  </div>
                </div>
              )}

              {drawerTab === 'terminal' && (
                <div className="h-full flex flex-col">
                  <div className="text-[11px] uppercase tracking-wider text-slate-400 font-semibold mb-2">
                    Headless E2EE PTY Shell
                  </div>
                  {!grantedCaps.shell ? (
                    <div className="p-3 rounded-xl bg-amber-500/10 border border-amber-500/25 text-xs text-amber-200">
                      Remote Shell is disabled in Quick One-Time mode for safety.
                    </div>
                  ) : (
                    <div
                      ref={termContainerRef}
                      className="flex-1 min-h-[360px] rounded-xl overflow-hidden border border-[#1F2937] bg-[#0B0E14] p-1"
                    />
                  )}
                </div>
              )}

              {drawerTab === 'tools' && (
                <div className="space-y-4">
                  <div className="text-[11px] uppercase tracking-wider text-slate-400 font-semibold">
                    Quick Tools
                  </div>
                  <div className="grid grid-cols-2 gap-2">
                    <button
                      onClick={() =>
                        sessionRef.current?.sendPayload(ChannelId.Control, {
                          kind: 'special_action',
                          action: 'ctrl_alt_del',
                        })
                      }
                      className="p-2.5 rounded-xl bg-[#0B0E14] hover:bg-slate-800 border border-[#1F2937] text-xs text-slate-200 flex flex-col items-center gap-1.5"
                    >
                      <Command className="w-4 h-4 text-cyan-400" />
                      Ctrl+Alt+Del
                    </button>
                    <button
                      onClick={() =>
                        sessionRef.current?.sendPayload(ChannelId.Control, {
                          kind: 'special_action',
                          action: 'lock_screen',
                        })
                      }
                      className="p-2.5 rounded-xl bg-[#0B0E14] hover:bg-slate-800 border border-[#1F2937] text-xs text-slate-200 flex flex-col items-center gap-1.5"
                    >
                      <Lock className="w-4 h-4 text-cyan-400" />
                      Lock Screen
                    </button>
                    <button
                      onClick={() =>
                        sessionRef.current?.sendPayload(ChannelId.Control, {
                          kind: 'special_action',
                          action: 'task_manager',
                        })
                      }
                      className="p-2.5 rounded-xl bg-[#0B0E14] hover:bg-slate-800 border border-[#1F2937] text-xs text-slate-200 flex flex-col items-center gap-1.5"
                    >
                      <Activity className="w-4 h-4 text-cyan-400" />
                      Task Manager
                    </button>
                    <button
                      onClick={handlePushClipboard}
                      className="p-2.5 rounded-xl bg-[#0B0E14] hover:bg-slate-800 border border-[#1F2937] text-xs text-slate-200 flex flex-col items-center gap-1.5"
                    >
                      <Clipboard className="w-4 h-4 text-cyan-400" />
                      Send Clipboard
                    </button>
                  </div>

                  {/* Privacy & Security Toggles */}
                  <div className="space-y-1.5">
                    {grantedCaps.privacy_curtain && (
                      <>
                        <div className="flex items-center justify-between p-2.5 rounded-xl bg-[#0B0E14] border border-[#1F2937] text-xs">
                          <span className="text-slate-200 flex items-center gap-2">
                            <MonitorOff className="w-3.5 h-3.5 text-slate-400" />
                            Blank Remote Screen
                          </span>
                          <button
                            onClick={togglePrivacyCurtain}
                            className={`px-2.5 py-0.5 rounded-full font-semibold ${
                              curtain
                                ? 'bg-amber-500/20 text-amber-300 border border-amber-500/30'
                                : 'bg-slate-800 text-slate-400'
                            }`}
                          >
                            {curtain ? 'ON' : 'OFF'}
                          </button>
                        </div>

                        <div className="flex items-center justify-between p-2.5 rounded-xl bg-[#0B0E14] border border-[#1F2937] text-xs">
                          <span className="text-slate-200 flex items-center gap-2">
                            <MouseOff className="w-3.5 h-3.5 text-slate-400" />
                            Block Remote Input
                          </span>
                          <button
                            onClick={toggleBlockRemoteInput}
                            className={`px-2.5 py-0.5 rounded-full font-semibold ${
                              blockRemoteInput
                                ? 'bg-amber-500/20 text-amber-300 border border-amber-500/30'
                                : 'bg-slate-800 text-slate-400'
                            }`}
                          >
                            {blockRemoteInput ? 'ON' : 'OFF'}
                          </button>
                        </div>
                      </>
                    )}

                    <div className="flex items-center justify-between p-2.5 rounded-xl bg-[#0B0E14] border border-[#1F2937] text-xs">
                      <span className="text-slate-200 flex items-center gap-2">
                        <Lock className="w-3.5 h-3.5 text-slate-400" />
                        Lock on Disconnect
                      </span>
                      <button
                        onClick={() => setLockOnDisconnect((v) => !v)}
                        className={`px-2.5 py-0.5 rounded-full font-semibold ${
                          lockOnDisconnect
                            ? 'bg-emerald-500/20 text-emerald-300 border border-emerald-500/30'
                            : 'bg-slate-800 text-slate-400'
                        }`}
                      >
                        {lockOnDisconnect ? 'ON' : 'OFF'}
                      </button>
                    </div>

                    <div className="flex items-center justify-between p-2.5 rounded-xl bg-[#0B0E14] border border-[#1F2937] text-xs">
                      <span className="text-slate-200 flex items-center gap-2">
                        <Clipboard className="w-3.5 h-3.5 text-slate-400" />
                        Two-Way Clipboard
                      </span>
                      <button
                        onClick={() => setClipboardSync((v) => !v)}
                        className={`px-2.5 py-0.5 rounded-full font-semibold ${
                          clipboardSync
                            ? 'bg-emerald-500/20 text-emerald-300 border border-emerald-500/30'
                            : 'bg-slate-800 text-slate-400'
                        }`}
                      >
                        {clipboardSync ? 'ON' : 'OFF'}
                      </button>
                    </div>
                  </div>

                  <div className="grid grid-cols-2 p-1 rounded-xl bg-[#0B0E14] border border-[#1F2937] text-xs">
                    <button
                      onClick={() => setViewOnly(true)}
                      className={`py-1.5 rounded-lg font-medium ${
                        viewOnly ? 'bg-cyan-500/20 text-cyan-300' : 'text-slate-400'
                      }`}
                    >
                      View-Only
                    </button>
                    <button
                      onClick={() => setViewOnly(false)}
                      className={`py-1.5 rounded-lg font-medium ${
                        !viewOnly ? 'bg-cyan-500/20 text-cyan-300' : 'text-slate-400'
                      }`}
                    >
                      Full Control
                    </button>
                  </div>

                  {/* Paste-Bypass: Type Secret Directly as Keystrokes (Never touches remote clipboard!) */}
                  <div className="pt-2 border-t border-zinc-800 space-y-2">
                    <div className="text-[11px] uppercase tracking-wider text-zinc-400 font-semibold flex items-center gap-1.5">
                      <Keyboard className="w-3.5 h-3.5" />
                      Type Secret (Bypass Paste-Block)
                    </div>
                    <form
                      onSubmit={(e) => {
                        e.preventDefault();
                        if (!typeSecretText) return;
                        sessionRef.current?.sendPayload(ChannelId.Input, {
                          kind: 'text_input',
                          text: typeSecretText,
                        });
                        setTypeSecretText('');
                        setActionFeedback('Typed text directly as keystrokes');
                        setTimeout(() => setActionFeedback(null), 2500);
                      }}
                      className="flex gap-1.5"
                    >
                      <input
                        type="password"
                        value={typeSecretText}
                        onChange={(e) => setTypeSecretText(e.target.value)}
                        placeholder="Password / command to type..."
                        className="flex-1 px-2.5 py-1.5 rounded-lg bg-zinc-950 border border-zinc-800 text-xs text-white focus:outline-none"
                      />
                      <button
                        type="submit"
                        className="px-2.5 py-1.5 rounded-lg bg-zinc-100 text-zinc-950 text-xs font-medium shrink-0"
                      >
                        Type
                      </button>
                    </form>
                  </div>

                  {/* IT Quick Maintenance Actions */}
                  <div className="pt-2 border-t border-zinc-800 space-y-2">
                    <div className="text-[11px] uppercase tracking-wider text-zinc-400 font-semibold">
                      IT Support Actions
                    </div>
                    {actionFeedback && (
                      <div className="p-2 rounded-lg bg-emerald-500/10 border border-emerald-500/25 text-[11px] text-emerald-400">
                        {actionFeedback}
                      </div>
                    )}
                    <div className="grid grid-cols-2 gap-1.5 text-[11px]">
                      <button
                        onClick={() => handleRunMaintenance('flush_dns')}
                        className="py-2 px-2 rounded-lg bg-zinc-950 hover:bg-zinc-900 border border-zinc-800 text-zinc-200 inline-flex items-center justify-center gap-1.5"
                      >
                        <Globe className="w-3 h-3 text-zinc-400" />
                        Flush DNS
                      </button>
                      <button
                        onClick={() => handleRunMaintenance('open_device_manager')}
                        className="py-2 px-2 rounded-lg bg-zinc-950 hover:bg-zinc-900 border border-zinc-800 text-zinc-200 inline-flex items-center justify-center gap-1.5"
                      >
                        <Cpu className="w-3 h-3 text-zinc-400" />
                        Device Mgr
                      </button>
                      <button
                        onClick={() => handleRunMaintenance('open_system_info')}
                        className="py-2 px-2 rounded-lg bg-zinc-950 hover:bg-zinc-900 border border-zinc-800 text-zinc-200 inline-flex items-center justify-center gap-1.5"
                      >
                        <Info className="w-3 h-3 text-zinc-400" />
                        System Info
                      </button>
                      <button
                        onClick={() =>
                          handleRunMaintenance(
                            'reboot',
                            `Reboot ${device.name} in 5 seconds?`
                          )
                        }
                        className="py-2 px-2 rounded-lg bg-red-500/10 hover:bg-red-500/20 border border-red-500/25 text-red-400 inline-flex items-center justify-center gap-1.5"
                      >
                        <RotateCcw className="w-3 h-3" />
                        Reboot PC
                      </button>
                    </div>
                  </div>
                </div>
              )}

              {drawerTab === 'chat' && (
                <div className="h-full flex flex-col justify-between gap-2">
                  <div className="space-y-2 overflow-y-auto max-h-96">
                    {chatMessages.length === 0 && (
                      <div className="text-xs text-slate-500 text-center py-6">
                        End-to-end encrypted support chat with {device.name}.
                      </div>
                    )}
                    {chatMessages.map((m, idx) => (
                      <div
                        key={idx}
                        className={`p-2.5 rounded-xl text-xs ${
                          m.sender === 'You'
                            ? 'bg-cyan-500/15 border border-cyan-500/30 text-cyan-100 ml-6'
                            : 'bg-[#0B0E14] border border-[#1F2937] text-slate-200 mr-6'
                        }`}
                      >
                        <div className="text-[10px] text-slate-400 mb-0.5">{m.sender}</div>
                        <div>{m.text}</div>
                      </div>
                    ))}
                  </div>
                  <form onSubmit={sendChat} className="flex gap-1.5">
                    <input
                      value={chatInput}
                      onChange={(e) => setChatInput(e.target.value)}
                      placeholder="Message remote user..."
                      className="flex-1 px-3 py-2 rounded-xl bg-[#0B0E14] border border-[#1F2937] text-xs text-white focus:outline-none focus:border-cyan-400"
                    />
                    <button
                      type="submit"
                      className="p-2 rounded-xl bg-cyan-400 text-[#0B0E14] hover:bg-cyan-300"
                    >
                      <Send className="w-4 h-4" />
                    </button>
                  </form>
                </div>
              )}
            </div>
          </aside>
        )}
      </div>

      {/* Keyboard Shortcuts Cheat Sheet Modal */}
      {showShortcuts && (
        <div
          className="fixed inset-0 z-50 bg-black/70 flex items-center justify-center p-4"
          onClick={(e) => {
            if (e.target === e.currentTarget) setShowShortcuts(false);
          }}
        >
          <div
            role="dialog"
            aria-modal="true"
            className="w-full max-w-sm bg-zinc-950 border border-zinc-800 rounded-xl p-5 space-y-3 text-xs text-zinc-200"
          >
            <div className="flex items-center justify-between pb-2 border-b border-zinc-800">
              <span className="font-semibold text-sm">Pro Session Controls & Shortcuts</span>
              <button onClick={() => setShowShortcuts(false)} aria-label="Close shortcuts">
                <X className="w-4 h-4 text-zinc-400" />
              </button>
            </div>
            <div className="space-y-2">
              {[
                ['Ctrl + Shift + H', 'Hide / show top toolbar'],
                ['F11', 'Toggle fullscreen'],
                ['Ctrl + Alt + 1..4', 'Switch remote monitor'],
                ['Ctrl + Shift + L', 'Switch server (Desktop Console)'],
                ['Spread Monitors', 'Open each remote display on its own monitor'],
                ['Mic Icon', 'Dictate speech directly onto remote PC'],
                ['Blank / Input Icons', 'Black out screen & lock local mouse/keyboard'],
                ['Two-Way Clipboard', 'Copy & paste seamlessly in both directions'],
              ].map(([k, d]) => (
                <div key={k} className="flex items-center justify-between gap-3">
                  <span className="font-mono text-[11px] px-1.5 py-0.5 rounded bg-zinc-900 border border-zinc-800 text-zinc-100 shrink-0">
                    {k}
                  </span>
                  <span className="text-zinc-400 text-right">{d}</span>
                </div>
              ))}
            </div>
          </div>
        </div>
      )}

      {/* Responsive Android / Mobile Virtual Trackpad + Quick-Key Bar */}
      {mobilePadOpen && (
        <div className="bg-[#131822]/95 border-t border-[#1F2937] p-3 space-y-2.5 z-30">
          <div className="grid grid-cols-5 sm:grid-cols-8 gap-1.5 text-[11px]">
            {[
              { label: 'Esc', code: 'Escape', key: 'Escape' },
              { label: 'Ctrl', code: 'ControlLeft', key: 'Control' },
              { label: 'Alt', code: 'AltLeft', key: 'Alt' },
              { label: 'Win', code: 'MetaLeft', key: 'Meta' },
              { label: 'Tab', code: 'Tab', key: 'Tab' },
            ].map((k) => (
              <button
                key={k.label}
                onClick={() => sendMobileQuickKey(k.code, k.key)}
                className="py-1.5 rounded-lg bg-[#0B0E14] border border-[#1F2937] text-slate-200 font-medium active:bg-cyan-500/20"
              >
                {k.label}
              </button>
            ))}
            <button
              onClick={handlePushClipboard}
              className="py-1.5 rounded-lg bg-[#0B0E14] border border-[#1F2937] text-cyan-300 font-medium"
            >
              Paste
            </button>
            <button
              onClick={() => sessionRef.current?.requestKeyframe()}
              className="py-1.5 rounded-lg bg-[#0B0E14] border border-[#1F2937] text-slate-200 font-medium"
            >
              Sync
            </button>
            <button
              onClick={() => setMobilePadOpen(false)}
              className="py-1.5 rounded-lg bg-slate-800 text-slate-300 font-medium"
            >
              Hide
            </button>
          </div>

          <div
            onTouchStart={(e) => {
              const t = e.touches[0];
              lastTouchRef.current = { x: t.clientX, y: t.clientY };
            }}
            onTouchMove={(e) => {
              if (viewOnly || !grantedCaps.input_control) return;
              const t = e.touches[0];
              if (!lastTouchRef.current) return;
              const dx = (t.clientX - lastTouchRef.current.x) / 360;
              const dy = (t.clientY - lastTouchRef.current.y) / 240;
              lastTouchRef.current = { x: t.clientX, y: t.clientY };
              const nx = Math.min(1, Math.max(0, cursorPosRef.current.x + dx));
              const ny = Math.min(1, Math.max(0, cursorPosRef.current.y + dy));
              cursorPosRef.current = { x: nx, y: ny };
              const now = performance.now();
              const sess = sessionRef.current;
              if (sess && now - lastMouseSendRef.current >= 16 && sess.bufferedAmount < 64_000) {
                lastMouseSendRef.current = now;
                sess.sendPayload(ChannelId.Input, { kind: 'mouse_move', x: nx, y: ny });
              }
            }}
            onTouchEnd={() => {
              lastTouchRef.current = null;
            }}
            className="h-28 rounded-xl bg-[#0B0E14] border border-[#1F2937] flex flex-col justify-between overflow-hidden touch-none"
          >
            <div className="flex-1 flex items-center justify-center text-[11px] text-slate-500">
              Precision Virtual Trackpad — Slide to move cursor
            </div>
            <div className="grid grid-cols-2 border-t border-[#1F2937] h-9">
              <button
                onClick={() => {
                  if (viewOnly || !grantedCaps.input_control) return;
                  const { x, y } = cursorPosRef.current;
                  sessionRef.current?.sendPayload(ChannelId.Input, {
                    kind: 'mouse_button',
                    button: 'left',
                    pressed: true,
                    x,
                    y,
                  });
                  sessionRef.current?.sendPayload(ChannelId.Input, {
                    kind: 'mouse_button',
                    button: 'left',
                    pressed: false,
                    x,
                    y,
                  });
                }}
                className="border-r border-[#1F2937] text-xs text-slate-300 active:bg-cyan-500/20"
              >
                Left Click
              </button>
              <button
                onClick={() => {
                  if (viewOnly || !grantedCaps.input_control) return;
                  const { x, y } = cursorPosRef.current;
                  sessionRef.current?.sendPayload(ChannelId.Input, {
                    kind: 'mouse_button',
                    button: 'right',
                    pressed: true,
                    x,
                    y,
                  });
                  sessionRef.current?.sendPayload(ChannelId.Input, {
                    kind: 'mouse_button',
                    button: 'right',
                    pressed: false,
                    x,
                    y,
                  });
                }}
                className="text-xs text-slate-300 active:bg-cyan-500/20"
              >
                Right Click
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
};
