import React, { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { flushSync } from 'react-dom';
import type { Terminal as XTerm } from '@xterm/xterm';
import type { FitAddon } from '@xterm/addon-fit';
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
  MousePointer2,
  Hand,
  Laptop,
  ScrollText,
  Minus,
  ArrowLeftRight,
} from 'lucide-react';
import { E2eeRemoteSession, E2eeTelemetryStats } from '../lib/session';
import {
  SessionTelemetryOverlay,
  StreamCapabilityStatus,
} from './SessionTelemetryOverlay';
import { api } from '../lib/api';
import {
  isLocalComputer,
  loadDevicePrefs,
  loadGlobalPrivacyDefaults,
  saveDevicePrefs,
} from '../lib/devicePrefs';
import { MobileFoldDeck, StickyModifiers } from './MobileFoldDeck';
import {
  MobileKeyboardBar,
  MobileLowerBar,
  RightEdgeScrollWheel,
} from './MobileOverlayControls';
import { blake3Hex, createBlake3Hasher, fromBase64, toBase64 } from '../lib/crypto';
import {
  ClipboardContent,
  NativeClipboardDetail,
  abortNativeClipboardBatch,
  clipboardSignature,
  commitNativeClipboardFiles,
  copyImagePngBase64,
  copyText,
  formatBytes,
  hasNativeDesktopClipboard,
  imageBlobToPngBase64,
  readLocalClipboard,
  readNativeClipboardFileChunk,
  setNativeClipboardWatch,
  stageNativeClipboardChunk,
  waitForNativeStageResult,
} from '../lib/clipboard';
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
  ClipboardFileEntry,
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
  allDevices?: DeviceSummary[];
  isActive?: boolean;
  initialTab?: 'info' | 'files' | 'terminal' | 'tools' | 'chat';
  initialMonitor?: number;
  pairingCode?: string;
  backgroundOnly?: boolean;
  defaultCapabilities?: Capabilities;
  onReturnToFleet?: () => void;
  onSwitchToDesktop?: () => void;
  onSwitchDevice?: (device: DeviceSummary) => void;
  onDeviceMetaUpdated?: (deviceId: string, patch: Partial<DeviceSummary>) => void;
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
  allDevices = [],
  isActive = true,
  initialTab,
  initialMonitor,
  pairingCode,
  backgroundOnly = false,
  defaultCapabilities,
  onReturnToFleet,
  onSwitchToDesktop,
  onSwitchDevice,
  onDeviceMetaUpdated,
  onExit,
}) => {
  const savedDevicePrefs = loadDevicePrefs(device.device_id);
  const globalPrivacyDefaults = loadGlobalPrivacyDefaults();
  const isDesktopConsole =
    typeof window !== 'undefined' &&
    Boolean((window as unknown as { __KESTREL_DESKTOP__?: boolean }).__KESTREL_DESKTOP__);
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
  const recordStreamRef = useRef<MediaStream | null>(null);
  const recordedChunksRef = useRef<Blob[]>([]);
  const downloadsRef = useRef<
    Map<
      string,
      {
        filename: string;
        chunks: Uint8Array[];
        received: number;
        total: number;
        lastStatusAt: number;
      }
    >
  >(new Map());

  const [status, setStatus] = useState<'connecting' | 'connected' | 'reconnecting' | 'error'>('connecting');
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [reconnectAttempt, setReconnectAttempt] = useState<number>(0);
  const [reconnectInSec, setReconnectInSec] = useState<number>(0);
  const [reconnectNonce, setReconnectNonce] = useState<number>(0);
  const [grantedCaps, setGrantedCaps] = useState<Capabilities>(device.capabilities);
  const grantedCapsRef = useRef<Capabilities>(grantedCaps);
  grantedCapsRef.current = grantedCaps;
  const [monitors, setMonitors] = useState<MonitorInfo[]>(device.telemetry?.monitors || []);
  const [monitorIdx, setMonitorIdx] = useState<number>(
    initialMonitor !== undefined ? initialMonitor : (savedDevicePrefs.monitorIdx ?? 0)
  );
  const [quality, setQuality] = useState<QualityKey>(savedDevicePrefs.quality ?? 'smooth');
  const [fps, setFps] = useState<number>(0);
  const [bitrateKbps, setBitrateKbps] = useState<number>(0);
  const [latencyMs, setLatencyMs] = useState<number | null>(device.latency_ms ?? null);
  const [e2eeTelemetry, setE2eeTelemetry] = useState<E2eeTelemetryStats | null>(null);
  const [streamStatus, setStreamStatus] = useState<StreamCapabilityStatus | null>(null);
  const [showTelemetry, setShowTelemetry] = useState<boolean>(false);
  const [remoteCursorCss, setRemoteCursorCss] = useState<string>('default');
  const [pointerLocked, setPointerLocked] = useState<boolean>(false);
  const lastFrameIdRef = useRef<number>(0);
  const fpsRef = useRef<number>(0);
  fpsRef.current = fps;
  const latencyMsRef = useRef<number>(0);

  // Sync Pointer Lock state, Ctrl+Shift+I telemetry overlay hotkey, and periodic ABR ViewerFeedback
  useEffect(() => {
    const onLockChange = () => {
      setPointerLocked(document.pointerLockElement === canvasRef.current);
    };
    const onKeyToggle = (e: KeyboardEvent) => {
      if (!isActive) return;
      if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.code === 'KeyI') {
        e.preventDefault();
        setShowTelemetry((v) => !v);
      }
    };
    document.addEventListener('pointerlockchange', onLockChange);
    window.addEventListener('keydown', onKeyToggle);
    const abrTimer = window.setInterval(() => {
      const s = sessionRef.current;
      if (!s || status !== 'connected') return;
      s.sendViewerFeedback(
        lastFrameIdRef.current,
        h264PlayerRef.current?.queueSize ?? 0,
        fpsRef.current,
        latencyMsRef.current
      );
    }, 1200);
    return () => {
      document.removeEventListener('pointerlockchange', onLockChange);
      window.removeEventListener('keydown', onKeyToggle);
      clearInterval(abrTimer);
    };
  }, [status, isActive]);
  const [showShortcuts, setShowShortcuts] = useState<boolean>(false);
  const [frameSize, setFrameSize] = useState<{ w: number; h: number }>({ w: 1920, h: 1080 });
  const [viewportSize, setViewportSize] = useState<{ w: number; h: number }>({ w: 1280, h: 720 });
  const [isLosslessFrame, setIsLosslessFrame] = useState<boolean>(false);
  const [activeCodecLabel, setActiveCodecLabel] = useState<string>('4:4:4');
  const [pixelMode, setPixelMode] = useState<'fit' | 'fill' | 'pan' | 'scroll'>(() => {
    if (savedDevicePrefs.pixelMode) return savedDevicePrefs.pixelMode;
    try {
      const saved = localStorage.getItem('kestrel_pixel_mode');
      if (saved === 'fit' || saved === 'fill' || saved === 'pan' || saved === 'scroll') return saved;
    } catch {
      // ignore
    }
    return 'fit';
  });
  const [matchLocalRes, setMatchLocalRes] = useState<boolean>(false);
  const [audioEnabled, setAudioEnabled] = useState<boolean>(Boolean(savedDevicePrefs.audioEnabled));
  const [viewOnly, setViewOnly] = useState<boolean>(false);
  const [curtain, setCurtain] = useState<boolean>(false);
  const [blockRemoteInput, setBlockRemoteInput] = useState<boolean>(false);
  const [lockOnDisconnect, setLockOnDisconnect] = useState<boolean>(
    Boolean(device.auto_lock_on_disconnect || globalPrivacyDefaults.autoLockOnDisconnect)
  );
  const [grabSystemKeys, setGrabSystemKeys] = useState<boolean>(
    Boolean(savedDevicePrefs.grabSystemKeys)
  );
  const [canvasFileDragActive, setCanvasFileDragActive] = useState<boolean>(false);
  const [savingPrivacyDefault, setSavingPrivacyDefault] = useState<boolean>(false);
  const [hudCollapsed, setHudCollapsed] = useState<boolean>(false);
  const [hudMenu, setHudMenu] = useState<'none' | 'display' | 'keys' | 'more'>('none');
  const [dismissPermBanner, setDismissPermBanner] = useState<boolean>(false);
  const [isFullscreen, setIsFullscreen] = useState<boolean>(() => {
    if (typeof window === 'undefined') return false;
    return Boolean(
      document.fullscreenElement ||
        (window as unknown as { __KESTREL_FULLSCREEN__?: boolean }).__KESTREL_FULLSCREEN__
    );
  });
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
  // Strictly enable mobile/touchpad/scroller/lower-bar UI ONLY on real phones, Fold phones, tablets, or Android APK —
  // NEVER on Kestrel Desktop Console or desktop browsers (even on touchscreen Windows laptops or narrow desktop windows!).
  const isTouchDevice =
    typeof window !== 'undefined' &&
    !isDesktopConsole &&
    (Boolean((window as unknown as { KestrelAndroid?: unknown }).KestrelAndroid) ||
      /Android|iPhone|iPad|iPod|Mobile|Tablet/i.test(navigator.userAgent) ||
      (Boolean(window.matchMedia?.('(pointer: coarse)').matches) &&
        !Boolean(window.matchMedia?.('(pointer: fine)').matches) &&
        window.innerWidth <= 1024));
  const [touchInputMode, setTouchInputMode] = useState<'mouse' | 'touch'>(() => {
    try {
      const saved = localStorage.getItem('kestrel_touch_mode');
      if (saved === 'mouse' || saved === 'touch') return saved;
    } catch {
      // ignore
    }
    return 'mouse';
  });
  const [pointerSpeed, setPointerSpeed] = useState<number>(() => {
    try {
      const n = Number(localStorage.getItem('kestrel_pointer_speed'));
      if (Number.isFinite(n) && n >= 0.3 && n <= 2.2) return n;
    } catch {
      // ignore
    }
    return 0.85;
  });
  const isInitialUnfoldedTouch =
    typeof window !== 'undefined' &&
    isTouchDevice &&
    window.innerWidth >= 600 &&
    window.innerWidth < 1100;
  const [foldMode, setFoldMode] = useState<boolean>(() => {
    if (typeof window === 'undefined') return false;
    return (
      Boolean(window.matchMedia?.('(vertical-viewport-segments: 2)').matches) ||
      isInitialUnfoldedTouch
    );
  });
  const [mobilePadOpen, setMobilePadOpen] = useState<boolean>(() => {
    if (typeof window === 'undefined') return false;
    const isHalfFolded = Boolean(window.matchMedia?.('(vertical-viewport-segments: 2)').matches);
    // Option C Auto-Adaptive Fold Layout:
    // - Closed/narrow cover screen (< 600px): full-screen + lower bar + draggable scroll wheel
    // - Unfolded Fold / tablet (600px..1100px) or half-folded Flex posture: resizable Laptop Trackpad Deck
    return isHalfFolded || isInitialUnfoldedTouch;
  });
  const lastUnfoldedRef = useRef<boolean>(isInitialUnfoldedTouch);
  const [lowerBarCollapsed, setLowerBarCollapsed] = useState<boolean>(false);
  const [scrollWheelPref, setScrollWheelPref] = useState<boolean | null>(() => {
    try {
      const saved = localStorage.getItem('kestrel_scroll_wheel');
      if (saved === '1') return true;
      if (saved === '0') return false;
    } catch {
      // ignore
    }
    return null;
  });
  const showScrollWheel = isTouchDevice && (scrollWheelPref !== null ? scrollWheelPref : true);
  const [kbViewportStyle, setKbViewportStyle] = useState<{ height: number; top: number } | null>(
    null
  );
  const [showSoftwareCursor, setShowSoftwareCursor] = useState<boolean>(isTouchDevice);
  const [virtualCursor, setVirtualCursor] = useState<{ x: number; y: number }>({ x: 0.5, y: 0.5 });
  const [cursorRipple, setCursorRipple] = useState<{
    x: number;
    y: number;
    kind: 'left' | 'right' | 'drag';
    seq: number;
  } | null>(null);
  const [touchZoom, setTouchZoom] = useState<number>(1);
  const [dragLocked, setDragLocked] = useState<boolean>(false);
  const [keyboardOpen, setKeyboardOpen] = useState<boolean>(false);
  const [stickyMods, setStickyMods] = useState<StickyModifiers>({
    ctrl: false,
    alt: false,
    shift: false,
    meta: false,
  });
  const mobileKbInputRef = useRef<HTMLInputElement | null>(null);
  const lastTouchTimeRef = useRef<number>(0);
  const rippleSeqRef = useRef<number>(0);
  const pinchAnchorRef = useRef<{
    anchorX: number;
    anchorY: number;
    relX: number;
    relY: number;
  } | null>(null);
  const canvasTouchRef = useRef<{
    count: number;
    startTime: number;
    lastX: number;
    lastY: number;
    moved: number;
    lastTapTime: number;
    isDoubleTapDrag: boolean;
    directDragging: boolean;
    longPressTimer: number | null;
    longPressFired: boolean;
    pinchStartDist: number;
    pinchEngagedDist: number;
    pinchStartZoom: number;
    twoFingerMode: 'none' | 'pinch' | 'scroll';
  }>({
    count: 0,
    startTime: 0,
    lastX: 0,
    lastY: 0,
    moved: 0,
    lastTapTime: 0,
    isDoubleTapDrag: false,
    directDragging: false,
    longPressTimer: null,
    longPressFired: false,
    pinchStartDist: 0,
    pinchEngagedDist: 0,
    pinchStartZoom: 1,
    twoFingerMode: 'none',
  });

  // Auto-engage Fold / Laptop Split Mode when a foldable phone bends into Flex / Tabletop posture
  // OR crosses the 600px cover-screen <-> unfolded-inner-display boundary (Option C Auto-Adaptive Fold Layout).
  useEffect(() => {
    if (typeof window === 'undefined') return;
    const mq = window.matchMedia?.('(vertical-viewport-segments: 2)');
    const onPostureChange = (e: MediaQueryListEvent) => {
      if (e.matches) {
        setFoldMode(true);
        setMobilePadOpen(true);
        setShowSoftwareCursor(true);
      }
    };
    mq?.addEventListener?.('change', onPostureChange);

    const onFoldResize = () => {
      if (!isTouchDevice) return;
      const w = window.innerWidth;
      const nowUnfolded = w >= 600 && w < 1100;
      if (nowUnfolded === lastUnfoldedRef.current) return;
      lastUnfoldedRef.current = nowUnfolded;
      if (nowUnfolded) {
        setFoldMode(true);
        setMobilePadOpen(true);
        setShowSoftwareCursor(true);
        flashFeedback('Unfolded — Resizable Trackpad & Scroll Rail ON');
      } else if (w < 600) {
        setFoldMode(false);
        setMobilePadOpen(false);
        flashFeedback('Cover Screen — Full-Screen Mode');
      }
    };
    window.addEventListener('resize', onFoldResize);
    return () => {
      mq?.removeEventListener?.('change', onPostureChange);
      window.removeEventListener('resize', onFoldResize);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isTouchDevice]);

  // Track Android / iOS soft keyboard via visualViewport so the live accessory bar & remote screen
  // always lift cleanly ABOVE the on-screen keyboard with zero overlap, and sync when OS dismisses keyboard.
  const softKbWasVisibleRef = useRef(false);
  useEffect(() => {
    if (!keyboardOpen) {
      softKbWasVisibleRef.current = false;
    }
    if (typeof window === 'undefined' || !window.visualViewport) return;
    const vv = window.visualViewport;
    const syncViewport = () => {
      const shrink = window.innerHeight - vv.height;
      if (shrink > 100) {
        softKbWasVisibleRef.current = true;
      } else if (keyboardOpen && softKbWasVisibleRef.current && shrink < 60) {
        softKbWasVisibleRef.current = false;
        setKeyboardOpen(false);
        setKbViewportStyle(null);
        return;
      }
      if (shrink > 90 || keyboardOpen) {
        setKbViewportStyle({
          height: Math.max(220, Math.round(vv.height)),
          top: Math.max(0, Math.round(vv.offsetTop)),
        });
      } else {
        setKbViewportStyle(null);
      }
    };
    syncViewport();
    vv.addEventListener('resize', syncViewport);
    vv.addEventListener('scroll', syncViewport);
    return () => {
      vv.removeEventListener('resize', syncViewport);
      vv.removeEventListener('scroll', syncViewport);
    };
  }, [keyboardOpen]);

  // Register native Android Back gesture handler ONLY while this session tab is active/visible
  useEffect(() => {
    if (!isActive) return;
    const win = window as unknown as { __KESTREL_ANDROID_BACK__?: () => boolean };
    const handler = () => {
      if (keyboardOpen) {
        mobileKbInputRef.current?.blur();
        setKeyboardOpen(false);
        return true;
      }
      if (hudMenu !== 'none') {
        setHudMenu('none');
        return true;
      }
      if (drawerOpen && !backgroundOnly) {
        setDrawerOpen(false);
        return true;
      }
      if (mobilePadOpen || foldMode) {
        setFoldMode(false);
        setMobilePadOpen(false);
        return true;
      }
      handleDisconnect();
      return true;
    };
    win.__KESTREL_ANDROID_BACK__ = handler;
    return () => {
      if (win.__KESTREL_ANDROID_BACK__ === handler) {
        delete win.__KESTREL_ANDROID_BACK__;
      }
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isActive, keyboardOpen, hudMenu, drawerOpen, backgroundOnly, mobilePadOpen, foldMode]);

  // Wake up canvas layout, focus, keyframe & reconnect cleanly whenever switching back to a kept-alive tab
  useEffect(() => {
    if (!isActive) return;
    const raf = window.requestAnimationFrame(() => {
      const el = viewportRef.current;
      if (el && el.clientWidth > 0 && el.clientHeight > 0) {
        setViewportSize({
          w: Math.max(240, el.clientWidth),
          h: Math.max(180, el.clientHeight),
        });
      }
      if (!isTouchDevice && !backgroundOnly) {
        canvasRef.current?.focus({ preventScroll: true });
      }
    });
    if (status === 'connected' && sessionRef.current) {
      sessionRef.current.requestKeyframe();
    } else if (!manualExitRef.current && (status === 'reconnecting' || status === 'error')) {
      clearReconnectTimers();
      reconnectAttemptRef.current = 0;
      setReconnectAttempt(0);
      setReconnectInSec(0);
      setReconnectNonce((n) => n + 1);
    }
    return () => window.cancelAnimationFrame(raf);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isActive]);

  // Auto-focus remote desktop canvas upon connect / post-reboot reconnect so typing
  // (e.g. macOS LoginWindow or Windows logon password) works immediately without an extra click.
  useEffect(() => {
    if (status !== 'connected' || isTouchDevice) return;
    const active = document.activeElement as HTMLElement | null;
    if (
      active &&
      (active.tagName === 'INPUT' ||
        active.tagName === 'TEXTAREA' ||
        active.isContentEditable)
    ) {
      return;
    }
    const raf = window.requestAnimationFrame(() => {
      canvasRef.current?.focus({ preventScroll: true });
    });
    return () => window.cancelAnimationFrame(raf);
  }, [status, isTouchDevice]);

  // Auto-focus mobile keyboard text field when opened and keep zoomed remote cursor visible above keyboard
  useEffect(() => {
    if (!keyboardOpen) return;
    const raf = window.requestAnimationFrame(() => {
      mobileKbInputRef.current?.focus();
      keepZoomedCursorInView(cursorPosRef.current.x, cursorPosRef.current.y);
    });
    return () => window.cancelAnimationFrame(raf);
  }, [keyboardOpen]);

  const toggleScrollWheel = () => {
    const next = !showScrollWheel;
    setScrollWheelPref(next);
    try {
      localStorage.setItem('kestrel_scroll_wheel', next ? '1' : '0');
    } catch {
      // ignore
    }
    flashFeedback(next ? 'Right-edge scroll wheel shown' : 'Right-edge scroll wheel hidden');
  };

  const updateTouchInputMode = (mode: 'mouse' | 'touch') => {
    setTouchInputMode(mode);
    try {
      localStorage.setItem('kestrel_touch_mode', mode);
    } catch {
      // ignore
    }
    if (mode === 'mouse') setShowSoftwareCursor(true);
    flashFeedback(mode === 'mouse' ? 'Mouse Mode (Trackpad Pointer)' : 'Touch Mode (Direct Tap)');
  };

  const updatePointerSpeed = (speed: number) => {
    const clamped = Math.round(Math.min(2.0, Math.max(0.3, speed)) * 20) / 20;
    setPointerSpeed(clamped);
    try {
      localStorage.setItem('kestrel_pointer_speed', String(clamped));
    } catch {
      // ignore
    }
  };

  const toggleFoldMode = () => {
    setFoldMode((prev) => {
      const next = !prev;
      if (next) {
        setMobilePadOpen(true);
        setShowSoftwareCursor(true);
        flashFeedback('Fold / Laptop Mode ON — top screen, bottom trackpad');
      } else {
        flashFeedback('Fold / Laptop Mode OFF');
      }
      return next;
    });
  };

  // Refs for bi-directional clipboard & speech-to-text dictation
  const clipboardSyncRef = useRef<boolean>(true);
  const lastSyncedClipboardRef = useRef<string>('');
  const lastRemoteFileOfferBatchRef = useRef<string>('');
  const pasteDispatchChainRef = useRef<Promise<void>>(Promise.resolve());
  const pasteInFlightRef = useRef<number>(0);
  const clipboardFileUploadRef = useRef<Promise<boolean> | null>(null);
  const clipUploadGenRef = useRef<number>(0);
  const pendingUploadAcksRef = useRef<
    Map<string, (ack: { ok: boolean; message: string }) => void>
  >(new Map());
  const [pendingRemoteClip, setPendingRemoteClip] = useState<ClipboardContent>(null);
  const pendingRemoteClipRef = useRef<ClipboardContent>(null);
  pendingRemoteClipRef.current = pendingRemoteClip;
  const [remoteOfferedFiles, setRemoteOfferedFiles] = useState<{
    batchId: string;
    files: ClipboardFileEntry[];
    totalBytes: number;
  } | null>(null);
  const clipDownloadsRef = useRef<
    Map<
      string,
      {
        batchId: string;
        expectedCount: number;
        totalBytes: number;
        receivedBytes: number;
        expectedTransfers: Map<string, string>;
        hashers: Map<string, { update: (chunk: Uint8Array) => void; digestHex: () => string }>;
        completedTransfers: Set<string>;
        completedNames: string[];
        seenTransfers: Set<string>;
        failed: boolean;
      }
    >
  >(new Map());
  const initiatedDownloadsRef = useRef<Set<string>>(new Set());
  const tileDeltaInFlightRef = useRef<number>(0);
  const lastKeyframeReqRef = useRef<number>(0);
  const speechRecRef = useRef<{ stop: () => void } | null>(null);
  const feedbackTimerRef = useRef<number | null>(null);

  const flashFeedback = (msg: string) => {
    setActionFeedback(msg);
    if (feedbackTimerRef.current) window.clearTimeout(feedbackTimerRef.current);
    feedbackTimerRef.current = window.setTimeout(() => setActionFeedback(null), 3500);
  };

  const waitForUploadAck = (
    transferId: string,
    timeoutMs = 20000
  ): Promise<{ ok: boolean; message: string }> =>
    new Promise((resolve) => {
      const timer = window.setTimeout(() => {
        pendingUploadAcksRef.current.delete(transferId);
        resolve({ ok: false, message: 'Timed out waiting for host confirmation' });
      }, timeoutMs);
      pendingUploadAcksRef.current.set(transferId, (ack) => {
        window.clearTimeout(timer);
        resolve(ack);
      });
    });

  const disambiguateFilenames = (names: string[]): string[] => {
    const used = new Set<string>();
    return names.map((raw) => {
      const base = raw.replace(/[\\/]/g, '_').trim() || 'file';
      const lower = base.toLowerCase();
      if (!used.has(lower)) {
        used.add(lower);
        return base;
      }
      const dot = base.lastIndexOf('.');
      const stem = dot > 0 ? base.slice(0, dot) : base;
      const ext = dot > 0 ? base.slice(dot) : '';
      for (let n = 2; n < 1000; n++) {
        const candidate = `${stem} (${n})${ext}`;
        if (!used.has(candidate.toLowerCase())) {
          used.add(candidate.toLowerCase());
          return candidate;
        }
      }
      return `${stem}_${Date.now()}${ext}`;
    });
  };

  const extractDroppedFiles = (dt: DataTransfer): { files: File[]; skippedDirs: number } => {
    const out: File[] = [];
    let skippedDirs = 0;
    if (dt.items && dt.items.length > 0) {
      for (let i = 0; i < dt.items.length; i++) {
        const item = dt.items[i];
        if (item.kind !== 'file') continue;
        try {
          const entry = (
            item as DataTransferItem & { webkitGetAsEntry?: () => { isDirectory?: boolean } | null }
          ).webkitGetAsEntry?.();
          if (entry?.isDirectory) {
            skippedDirs += 1;
            continue;
          }
        } catch {
          // ignore entry inspection failures
        }
        const f = item.getAsFile();
        if (f) out.push(f);
      }
    }
    if (out.length === 0 && skippedDirs === 0 && dt.files && dt.files.length > 0) {
      for (let i = 0; i < dt.files.length; i++) {
        out.push(dt.files[i]);
      }
    }
    return { files: out, skippedDirs };
  };

  const flushPendingRemoteClipboard = async () => {
    const item = pendingRemoteClipRef.current;
    if (!item) return;
    const ok =
      item.kind === 'text'
        ? await copyText(item.text)
        : item.kind === 'image'
          ? await copyImagePngBase64(item.png_b64)
          : false;
    if (ok) {
      setPendingRemoteClip(null);
      flashFeedback(
        item.kind === 'image'
          ? 'Copied remote image to clipboard'
          : 'Copied remote text to clipboard'
      );
    }
  };

  const startNativeClipboardBatchDownload = (
    batchId: string,
    offeredFiles: ClipboardFileEntry[],
    totalBytes: number
  ) => {
    const sess = sessionRef.current;
    if (!sess || offeredFiles.length === 0) return;
    if (clipDownloadsRef.current.size >= 4) {
      for (const staleBatchId of clipDownloadsRef.current.keys()) {
        abortNativeClipboardBatch(staleBatchId);
      }
      clipDownloadsRef.current.clear();
    }
    const uniqueNames = disambiguateFilenames(offeredFiles.map((f) => f.name));
    const expectedTransfers = new Map<string, string>();
    offeredFiles.forEach((_f, idx) => {
      expectedTransfers.set(`cbdl_${batchId}_${idx}`, uniqueNames[idx]);
    });
    clipDownloadsRef.current.set(batchId, {
      batchId,
      expectedCount: offeredFiles.length,
      totalBytes,
      receivedBytes: 0,
      expectedTransfers,
      hashers: new Map(),
      completedTransfers: new Set(),
      completedNames: [],
      seenTransfers: new Set(),
      failed: false,
    });
    flashFeedback(
      offeredFiles.length === 1
        ? `Syncing copied file ${offeredFiles[0].name} (${formatBytes(totalBytes)})…`
        : `Syncing ${offeredFiles.length} copied files (${formatBytes(totalBytes)})…`
    );
    offeredFiles.forEach((f, idx) => {
      sess.sendPayload(ChannelId.Files, {
        kind: 'file_download_req',
        transfer_id: `cbdl_${batchId}_${idx}`,
        path: f.path,
      });
    });
  };

  const triggerOfferedFilesDownload = (offer: {
    batchId: string;
    files: ClipboardFileEntry[];
    totalBytes: number;
  }) => {
    const sess = sessionRef.current;
    if (!sess) return;
    offer.files.forEach((f, idx) => {
      const tid = `dl_clip_${offer.batchId}_${idx}`;
      initiatedDownloadsRef.current.add(tid);
      sess.sendPayload(ChannelId.Files, {
        kind: 'file_download_req',
        transfer_id: tid,
        path: f.path,
      });
    });
    setRemoteOfferedFiles(null);
    flashFeedback(
      offer.files.length === 1
        ? `Downloading ${offer.files[0].name}…`
        : `Downloading ${offer.files.length} remote files…`
    );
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
  const [chatMessages, setChatMessages] = useState<Array<{ sender: string; text: string; ts: number }>>([]);
  const [chatInput, setChatInput] = useState<string>('');
  const [unreadChatCount, setUnreadChatCount] = useState<number>(0);
  const chatEndRef = useRef<HTMLDivElement | null>(null);
  const drawerViewRef = useRef<{ open: boolean; tab: string }>({
    open: drawerOpen,
    tab: drawerTab,
  });
  drawerViewRef.current = { open: drawerOpen, tab: drawerTab };

  useEffect(() => {
    if (drawerOpen && drawerTab === 'chat') {
      setUnreadChatCount(0);
      chatEndRef.current?.scrollIntoView({ behavior: 'smooth' });
    }
  }, [drawerOpen, drawerTab, chatMessages.length]);

  // Mobile trackpad cursor & zero-jank frame/input coalescing refs
  const cursorPosRef = useRef<{ x: number; y: number }>({ x: 0.5, y: 0.5 });
  const frameCounterRef = useRef<number>(0);
  const bytesCounterRef = useRef<number>(0);
  const frameSizeRef = useRef<{ w: number; h: number }>({ w: 1920, h: 1080 });
  const isLosslessRef = useRef<boolean>(false);
  const activeCodecRef = useRef<string>('4:4:4');
  const canvasCtxRef = useRef<CanvasRenderingContext2D | null>(null);
  const decodingRef = useRef<boolean>(false);
  const frameWorkerRef = useRef<Worker | null>(null);
  const frameWorkerSeqRef = useRef<number>(0);
  const frameWorkerPendingRef = useRef<Map<number, (bmp: ImageBitmap | null) => void>>(new Map());
  const pendingImageFrameRef = useRef<{ bytes: Uint8Array<ArrayBuffer>; mime: string } | null>(
    null
  );
  const paintChainRef = useRef<Promise<void>>(Promise.resolve());

  useEffect(() => {
    if (typeof Worker === 'undefined') return;
    let w: Worker | null = null;
    try {
      w = new Worker(new URL('../workers/frameDecoder.worker.ts', import.meta.url), {
        type: 'module',
      });
      w.onmessage = (ev: MessageEvent<{ id: number; bitmap: ImageBitmap | null }>) => {
        const cb = frameWorkerPendingRef.current.get(ev.data.id);
        if (cb) {
          frameWorkerPendingRef.current.delete(ev.data.id);
          cb(ev.data.bitmap);
        } else {
          ev.data.bitmap?.close();
        }
      };
      frameWorkerRef.current = w;
    } catch {
      frameWorkerRef.current = null;
    }
    return () => {
      for (const cb of frameWorkerPendingRef.current.values()) cb(null);
      frameWorkerPendingRef.current.clear();
      w?.terminate();
      frameWorkerRef.current = null;
    };
  }, []);

  const decodeBitmapOffThread = (bytes: Uint8Array<ArrayBuffer>, mime: string): Promise<ImageBitmap> => {
    const w = frameWorkerRef.current;
    if (w) {
      return new Promise<ImageBitmap>((resolve, reject) => {
        const id = ++frameWorkerSeqRef.current;
        const copy = bytes.slice().buffer;
        frameWorkerPendingRef.current.set(id, (bmp) => {
          if (bmp) resolve(bmp);
          else reject(new Error('worker decode failed'));
        });
        w.postMessage({ id, bytes: copy, mime }, [copy]);
      });
    }
    return createImageBitmap(new Blob([bytes], { type: mime }));
  };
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
    monitorIdx,
    quality,
    audioEnabled,
    matchLocalRes,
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
  }, [backgroundOnly, drawerOpen, mobilePadOpen, foldMode, keyboardOpen, lowerBarCollapsed]);

  // Compute exact display CSS dimensions for edge-to-edge Fit, zero-bar Fill, 1:1 native pixels, and pinch-zoom
  const displayDims = (() => {
    const fw = Math.max(16, frameSize.w);
    const fh = Math.max(16, frameSize.h);
    const vw = Math.max(240, viewportSize.w);
    const vh = Math.max(140, viewportSize.h);
    const zoom = Math.min(4, Math.max(1, touchZoom));
    if (pixelMode === 'fill') {
      const w = Math.floor(vw * zoom);
      const h = Math.floor(vh * zoom);
      return {
        w,
        h,
        overflows: zoom > 1.01,
      };
    }
    if (pixelMode === 'fit') {
      const s = Math.min(vw / fw, vh / fh) * zoom;
      const w = Math.max(16, Math.floor(fw * s));
      const h = Math.max(16, Math.floor(fh * s));
      return {
        w,
        h,
        overflows: w > vw + 2 || h > vh + 2,
      };
    }
    const dpr = typeof window !== 'undefined' ? window.devicePixelRatio || 1 : 1;
    const nw = Math.max(16, Math.round((fw / dpr) * zoom));
    const nh = Math.max(16, Math.round((fh / dpr) * zoom));
    return {
      w: nw,
      h: nh,
      overflows: nw > vw + 2 || nh > vh + 2,
    };
  })();

  // Keep exact focal point under the user's two fingers pinned in place during pinch-zoom (zero jump!)
  useLayoutEffect(() => {
    const anchor = pinchAnchorRef.current;
    const vp = viewportRef.current;
    if (!anchor || !vp) return;
    const maxX = Math.max(0, displayDims.w - vp.clientWidth);
    const maxY = Math.max(0, displayDims.h - vp.clientHeight);
    vp.scrollLeft = Math.min(maxX, Math.max(0, Math.round(anchor.anchorX * displayDims.w - anchor.relX)));
    vp.scrollTop = Math.min(maxY, Math.max(0, Math.round(anchor.anchorY * displayDims.h - anchor.relY)));
  }, [displayDims.w, displayDims.h]);

  // FPS & live bitrate counter tick (skip unnecessary root re-renders when tab is hidden or unchanged)
  useEffect(() => {
    const t = window.setInterval(() => {
      const nextFps = frameCounterRef.current;
      const nextKbps = Math.round((bytesCounterRef.current * 8) / 1000);
      frameCounterRef.current = 0;
      bytesCounterRef.current = 0;
      if (document.hidden || backgroundOnly) return;
      setFps((prev) => (prev === nextFps ? prev : nextFps));
      setBitrateKbps((prev) => (prev === nextKbps ? prev : nextKbps));
    }, 1000);
    return () => clearInterval(t);
  }, [backgroundOnly]);

  // Grab System Keys (Alt+Tab, Win, Win+E, Win+D) in fullscreen via Keyboard Lock API (Chrome / Edge / Console WebView2)
  useEffect(() => {
    const kb = (
      navigator as unknown as {
        keyboard?: { lock?: (keys: string[]) => Promise<void>; unlock?: () => void };
      }
    ).keyboard;
    if (!kb?.lock) return;
    if (grabSystemKeys && status === 'connected' && !backgroundOnly) {
      kb.lock(['AltLeft', 'AltRight', 'Tab', 'MetaLeft', 'MetaRight', 'Escape']).catch(() => {});
    } else {
      try {
        kb.unlock?.();
      } catch {
        // ignore
      }
    }
    return () => {
      try {
        kb.unlock?.();
      } catch {
        // ignore
      }
    };
  }, [grabSystemKeys, isFullscreen, status, backgroundOnly]);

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
    const onFsChange = () =>
      setIsFullscreen(
        Boolean(
          document.fullscreenElement ||
            (window as unknown as { __KESTREL_FULLSCREEN__?: boolean }).__KESTREL_FULLSCREEN__
        )
      );
    const onDesktopFsChange = (ev: Event) => {
      const detail = (ev as CustomEvent<{ fullscreen?: boolean }>).detail;
      if (typeof detail?.fullscreen === 'boolean') {
        setIsFullscreen(detail.fullscreen);
      }
    };
    const onWindowFocus = () => {
      if (clipboardSyncRef.current && grantedCapsRef.current.clipboard && status === 'connected') {
        void syncLocalClipboardToRemote(false);
      }
    };
    const onNativeClipboard = (ev: Event) => {
      const d = (ev as CustomEvent<NativeClipboardDetail>).detail;
      if (!d || ('req_id' in d && d.req_id) || d.kind === 'stage_result') return;
      if (!clipboardSyncRef.current || !grantedCapsRef.current.clipboard || status !== 'connected') {
        return;
      }
      if (d.kind === 'text' && d.text) {
        sendClipboardItemToRemote({ kind: 'text', text: d.text }, false);
      } else if (d.kind === 'image' && d.png_b64) {
        sendClipboardItemToRemote(
          { kind: 'image', png_b64: d.png_b64, width: d.width, height: d.height },
          false
        );
      } else if (d.kind === 'files' && d.files?.length && grantedCapsRef.current.file_transfer) {
        sendClipboardItemToRemote({ kind: 'files', files: d.files }, false);
      }
    };
    const onBrowserPaste = (ev: ClipboardEvent) => {
      if (!clipboardSyncRef.current || !grantedCapsRef.current.clipboard || status !== 'connected') {
        return;
      }
      const target = ev.target as HTMLElement | null;
      if (
        target &&
        (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA' || target.isContentEditable)
      ) {
        return;
      }
      const sendPasteAfterBrowserSync = () => {
        if (!hasNativeDesktopClipboard() && !window.isSecureContext && grantedCapsRef.current.input_control && !viewOnly) {
          const isMacHost = device.os === 'macos';
          const modCode = isMacHost ? 'MetaLeft' : 'ControlLeft';
          const modKey = isMacHost ? 'Meta' : 'Control';
          const sess = sessionRef.current;
          if (!sess) return;
          sess.sendPayload(ChannelId.Input, {
            kind: 'key_event',
            code: modCode,
            key: modKey,
            pressed: true,
            ctrl: !isMacHost,
            alt: false,
            shift: false,
            meta: isMacHost,
          });
          sess.sendPayload(ChannelId.Input, {
            kind: 'key_event',
            code: 'KeyV',
            key: 'v',
            pressed: true,
            ctrl: !isMacHost,
            alt: false,
            shift: false,
            meta: isMacHost,
          });
          sess.sendPayload(ChannelId.Input, {
            kind: 'key_event',
            code: 'KeyV',
            key: 'v',
            pressed: false,
            ctrl: !isMacHost,
            alt: false,
            shift: false,
            meta: isMacHost,
          });
          sess.sendPayload(ChannelId.Input, {
            kind: 'key_event',
            code: modCode,
            key: modKey,
            pressed: false,
            ctrl: false,
            alt: false,
            shift: false,
            meta: false,
          });
        }
      };
      const items = ev.clipboardData?.items;
      const pastedFiles = ev.clipboardData?.files ? Array.from(ev.clipboardData.files) : [];
      const nonImageFiles = pastedFiles.filter((f) => !f.type.startsWith('image/'));
      if (nonImageFiles.length > 0 && grantedCapsRef.current.file_transfer) {
        ev.preventDefault();
        void stageBrowserFilesToRemoteClipboard(nonImageFiles, true);
        return;
      }
      if (items) {
        for (let i = 0; i < items.length; i++) {
          const it = items[i];
          if (it.type.startsWith('image/')) {
            const blob = it.getAsFile();
            if (blob) {
              void imageBlobToPngBase64(blob).then((converted) => {
                if (converted) {
                  sendClipboardItemToRemote({ kind: 'image', ...converted }, false);
                  window.setTimeout(sendPasteAfterBrowserSync, 30);
                }
              });
              return;
            }
          }
        }
      }
      const text = ev.clipboardData?.getData('text/plain');
      if (text) {
        sendClipboardItemToRemote({ kind: 'text', text }, false);
        window.setTimeout(sendPasteAfterBrowserSync, 30);
      }
    };
    const onWindowDragOver = (e: DragEvent) => {
      if (e.dataTransfer && Array.from(e.dataTransfer.types).includes('Files')) {
        e.preventDefault();
      }
    };
    const onWindowDrop = (e: DragEvent) => {
      if (e.dataTransfer && Array.from(e.dataTransfer.types).includes('Files')) {
        e.preventDefault();
      }
      setCanvasFileDragActive(false);
      setDragActive(false);
    };
    const onWindowDragReset = () => {
      setCanvasFileDragActive(false);
      setDragActive(false);
    };
    if (!isActive) {
      return;
    }
    const watchActive = clipboardSync && grantedCaps.clipboard && status === 'connected';
    setNativeClipboardWatch(watchActive);
    window.addEventListener('keydown', onGlobalKey);
    document.addEventListener('fullscreenchange', onFsChange);
    window.addEventListener('kestrel-fullscreen-change', onDesktopFsChange);
    window.addEventListener('focus', onWindowFocus);
    window.addEventListener('kestrel-native-clipboard', onNativeClipboard);
    window.addEventListener('paste', onBrowserPaste);
    window.addEventListener('dragover', onWindowDragOver);
    window.addEventListener('drop', onWindowDrop);
    window.addEventListener('dragend', onWindowDragReset);
    window.addEventListener('blur', onWindowDragReset);
    return () => {
      setNativeClipboardWatch(false);
      window.removeEventListener('keydown', onGlobalKey);
      document.removeEventListener('fullscreenchange', onFsChange);
      window.removeEventListener('kestrel-fullscreen-change', onDesktopFsChange);
      window.removeEventListener('focus', onWindowFocus);
      window.removeEventListener('kestrel-native-clipboard', onNativeClipboard);
      window.removeEventListener('paste', onBrowserPaste);
      window.removeEventListener('dragover', onWindowDragOver);
      window.removeEventListener('drop', onWindowDrop);
      window.removeEventListener('dragend', onWindowDragReset);
      window.removeEventListener('blur', onWindowDragReset);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isActive, monitors.length, quality, backgroundOnly, grantedCaps.clipboard, status, clipboardSync]);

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
      if (canvasTouchRef.current.longPressTimer !== null) {
        window.clearTimeout(canvasTouchRef.current.longPressTimer);
        canvasTouchRef.current.longPressTimer = null;
      }
      try {
        speechRecRef.current?.stop();
      } catch {
        // ignore
      }
      try {
        const rec = mediaRecorderRef.current;
        if (rec) {
          rec.ondataavailable = null;
          rec.onstop = null;
          if (rec.state !== 'inactive') rec.stop();
          mediaRecorderRef.current = null;
        }
        recordStreamRef.current?.getTracks().forEach((tr) => tr.stop());
        recordStreamRef.current = null;
        recordedChunksRef.current = [];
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
        try {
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
        } finally {
          vframe.close();
        }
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
    let reconnectScheduledForSession = false;
    const isPermanentDisconnect = (reason: string) =>
      /rejected|denied|invalid pairing|pairing code|unauthorized|401|forbidden|403|revoked|fingerprint|signature|user_disconnect|component_unmount|switch_to_desktop/i.test(
        reason
      );

    const scheduleReconnect = (rawReason: string) => {
      if (cancelled || manualExitRef.current || reconnectScheduledForSession) return;
      reconnectScheduledForSession = true;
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
          // Reset shell flag & clipboard dedupe cache on fresh/reconnected E2EE session
          shellOpenedRef.current = false;
          lastSyncedClipboardRef.current = '';
          lastRemoteFileOfferBatchRef.current = '';
          setRemoteOfferedFiles(null);
          setReconnectAttempt(0);
          setReconnectInSec(0);
          setErrorMsg(null);
          grantedCapsRef.current = caps;
          setGrantedCaps(caps);
          if (mons.length > 0) setMonitors(mons);
          setStatus('connected');
          const prefs = streamPrefsRef.current;
          if (!backgroundOnly && caps.view_screen) {
            const preset = QUALITY_PRESETS[prefs.quality];
            const isScaledFit = prefs.pixelMode === 'fit' || prefs.pixelMode === 'fill';
            if (prefs.audioEnabled && caps.audio) {
              audioPlayerRef.current?.enable();
            }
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
            // Auto-Privacy: immediately blank physical screens and/or block local input if enabled per-PC or globally
            const gp = loadGlobalPrivacyDefaults();
            const wantCurtain = Boolean(device.auto_curtain || gp.autoCurtain);
            const wantBlock = Boolean(device.auto_block_input || gp.autoBlockInput);
            if (caps.privacy_curtain && wantCurtain) {
              sess.sendPayload(ChannelId.Control, { kind: 'privacy_curtain', enabled: true });
              setCurtain(true);
            }
            if (caps.privacy_curtain && wantBlock) {
              sess.sendPayload(ChannelId.Control, { kind: 'block_remote_input', enabled: true });
              setBlockRemoteInput(true);
            }
            if (caps.privacy_curtain && (wantCurtain || wantBlock)) {
              flashFeedback(
                wantCurtain && wantBlock
                  ? 'Auto-Privacy ON — remote screen blanked & local input locked'
                  : wantCurtain
                    ? 'Auto-Privacy ON — remote monitors blanked'
                    : 'Auto-Privacy ON — local mouse & keyboard locked'
              );
            }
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
          latencyMsRef.current = ms;
          setLatencyMs(ms);
          const nextHist = [...latencyHistoryRef.current.slice(-29), ms];
          latencyHistoryRef.current = nextHist;
          // Avoid re-rendering the entire session view unless Info sparkline or Telemetry HUD is visible
          if (infoTabVisibleRef.current || showTelemetry) {
            setLatencyHistory(nextHist);
          }
        },
        onTelemetry: (stats) => {
          if (cancelled) return;
          setE2eeTelemetry(stats);
          if (stats.videoBackend) {
            setActiveCodecLabel(stats.videoBackend);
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
      // Release any interrupted file/clipboard download buffers across reconnects
      clipUploadGenRef.current += 1;
      for (const resolve of pendingUploadAcksRef.current.values()) {
        resolve({ ok: false, message: 'Session closed' });
      }
      pendingUploadAcksRef.current.clear();
      downloadsRef.current.clear();
      initiatedDownloadsRef.current.clear();
      clipDownloadsRef.current.clear();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [device.device_id, reconnectNonce]);

  // Instant fold/unfold & foreground resume: if a phone folds/unfolds or briefly backgrounds,
  // immediately reconnect instead of waiting for countdown, or request a fresh keyframe on the new screen size.
  useEffect(() => {
    const onVisibility = () => {
      if (document.visibilityState !== 'visible' || manualExitRef.current) return;
      if (status === 'reconnecting') {
        clearReconnectTimers();
        reconnectAttemptRef.current = 0;
        setReconnectAttempt(0);
        setReconnectInSec(0);
        setReconnectNonce((n) => n + 1);
      } else if (status === 'connected' && sessionRef.current) {
        sessionRef.current.sendPayload(ChannelId.Control, { kind: 'request_keyframe' });
        if (clipboardSyncRef.current && grantedCapsRef.current.clipboard) {
          void syncLocalClipboardToRemote(false);
        }
      }
    };
    document.addEventListener('visibilitychange', onVisibility);
    return () => document.removeEventListener('visibilitychange', onVisibility);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [status]);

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

  // Lazily load & initialize xterm.js when Terminal tab is opened (saves 285 KB on initial load)
  useEffect(() => {
    if (!drawerOpen || drawerTab !== 'terminal' || status !== 'connected') return;
    if (!termContainerRef.current) return;

    let cancelled = false;
    let fitTimer: number | null = null;
    const container = termContainerRef.current;

    const ensureTerm = async () => {
      // If the side drawer was closed and reopened, the previous xterm DOM tree was unmounted:
      // dispose the detached instance and mount cleanly into the new container.
      if (
        termRef.current &&
        termContainerRef.current &&
        (!termRef.current.element || !termContainerRef.current.contains(termRef.current.element))
      ) {
        try {
          termRef.current.dispose();
        } catch {
          // ignore
        }
        termRef.current = null;
        fitRef.current = null;
      }
      if (!termRef.current) {
        const [{ Terminal: XTermCtor }, { FitAddon: FitAddonCtor }] = await Promise.all([
          import('@xterm/xterm'),
          import('@xterm/addon-fit'),
          import('@xterm/xterm/css/xterm.css'),
        ]);
        if (cancelled || !termContainerRef.current) return;
        const term = new XTermCtor({
          cursorBlink: true,
          fontSize: 12,
          fontFamily: 'JetBrains Mono, Consolas, monospace',
          theme: {
            background: '#0c0e13',
            foreground: '#eef1f6',
            cursor: '#e85d2a',
            selectionBackground: '#e85d2a44',
          },
        });
        const fit = new FitAddonCtor();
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
      } else {
        fitTimer = window.setTimeout(() => fitRef.current?.fit(), 50);
      }

      if (!cancelled && termRef.current && !shellOpenedRef.current && grantedCaps.shell) {
        shellOpenedRef.current = true;
        sessionRef.current?.sendPayload(ChannelId.Shell, {
          kind: 'shell_open',
          shell_id: shellIdRef.current,
          cols: termRef.current.cols || 80,
          rows: termRef.current.rows || 24,
        });
      }
    };

    void ensureTerm();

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
    return () => {
      cancelled = true;
      if (fitTimer !== null) window.clearTimeout(fitTimer);
      ro.disconnect();
    };
  }, [drawerOpen, drawerTab, status, grantedCaps.shell]);

  const applyTileDelta = (
    frameW: number,
    frameH: number,
    bytes: Uint8Array<ArrayBuffer>
  ) => {
    const MAX_FRAME_DIM = 8192;
    const MAX_TILE_RECTS = 64;
    if (
      bytes.byteLength < 2 ||
      frameW <= 0 ||
      frameH <= 0 ||
      frameW > MAX_FRAME_DIM ||
      frameH > MAX_FRAME_DIM
    ) {
      return;
    }
    // Bound queued tile deltas so an untrusted peer cannot accumulate unbounded paintChain promises;
    // when dropping a delta, request a throttled full keyframe so stale tiles heal immediately!
    if (tileDeltaInFlightRef.current >= 3) {
      const now = performance.now();
      if (now - lastKeyframeReqRef.current >= 400) {
        lastKeyframeReqRef.current = now;
        sessionRef.current?.requestKeyframe();
      }
      return;
    }
    const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    const rectCount = view.getUint16(0, false);
    if (rectCount === 0 || rectCount > MAX_TILE_RECTS) return;

    const rects: Array<{ x: number; y: number; mime: string; slice: Uint8Array<ArrayBuffer> }> = [];
    let off = 2;
    for (let i = 0; i < rectCount && off + 13 <= bytes.byteLength; i++) {
      const x = view.getUint16(off, false);
      const y = view.getUint16(off + 2, false);
      const fmt = bytes[off + 8];
      const len = view.getUint32(off + 9, false);
      off += 13;
      if (len === 0 || off + len > bytes.byteLength) break;
      if (x >= frameW || y >= frameH) {
        off += len;
        continue;
      }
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
          try {
            if (
              frameEpochRef.current === baseEpoch &&
              bmp.width > 0 &&
              bmp.height > 0 &&
              bmp.width <= MAX_FRAME_DIM &&
              bmp.height <= MAX_FRAME_DIM
            ) {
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
          } finally {
            bmp.close();
          }
        })
        .catch(() => {});
    }

    // Decode all dirty rects with allSettled so every resolved ImageBitmap is ALWAYS closed even if one tile fails!
    const deltaEpoch = frameEpochRef.current;
    tileDeltaInFlightRef.current += 1;
    const decodedPromise = Promise.allSettled(
      rects.map(async (r) => ({
        x: r.x,
        y: r.y,
        bmp: await createImageBitmap(new Blob([r.slice], { type: r.mime })),
      }))
    );

    paintChainRef.current = paintChainRef.current
      .then(async () => {
        const settled = await decodedPromise;
        const okItems: Array<{ x: number; y: number; bmp: ImageBitmap }> = [];
        for (const s of settled) {
          if (s.status === 'fulfilled') okItems.push(s.value);
        }
        try {
          if (frameEpochRef.current === deltaEpoch && okItems.length === rects.length) {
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
                for (const item of okItems) {
                  if (item.bmp.width <= MAX_FRAME_DIM && item.bmp.height <= MAX_FRAME_DIM) {
                    ctx.drawImage(item.bmp, item.x, item.y);
                  }
                }
              }
            }
          } else if (frameEpochRef.current === deltaEpoch && okItems.length !== rects.length) {
            const now = performance.now();
            if (now - lastKeyframeReqRef.current >= 400) {
              lastKeyframeReqRef.current = now;
              sessionRef.current?.requestKeyframe();
            }
          }
        } finally {
          for (const item of okItems) {
            item.bmp.close();
          }
        }
      })
      .catch(() => {})
      .finally(() => {
        tileDeltaInFlightRef.current = Math.max(0, tileDeltaInFlightRef.current - 1);
      });
  };

  const drainImageDecoder = () => {
    if (decodingRef.current) return;
    const next = pendingImageFrameRef.current;
    if (!next) return;
    pendingImageFrameRef.current = null;
    decodingRef.current = true;
    const myEpoch = frameEpochRef.current;

    const bmpPromise = decodeBitmapOffThread(next.bytes, next.mime);
    paintChainRef.current = paintChainRef.current
      .then(async () => {
        const bmp = await bmpPromise;
        try {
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
        } finally {
          bmp.close();
        }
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
        lastFrameIdRef.current = payload.frame_id;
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
          payload.channels,
          payload.format ?? 0
        );
        break;
      }
      case 'stream_status': {
        setStreamStatus({
          videoBackend: payload.video_backend,
          audioBackend: payload.audio_backend,
          hwH264Available: payload.hw_h264_available,
          audioAvailable: payload.audio_available,
          note: payload.note,
        });
        break;
      }
      case 'cursor_update': {
        if (!payload.visible || payload.css_kind === 'none') {
          // Never hide the viewer's local cursor on headless/no-mouse Windows desktops or
          // lock screens because GPU/DXGI capture does not composite hardware cursors.
          setRemoteCursorCss('default');
        } else if (
          payload.css_kind === 'custom' &&
          payload.rgba_png_b64 &&
          payload.width > 0 &&
          payload.width <= 32 &&
          payload.height > 0 &&
          payload.height <= 32
        ) {
          const hx = Math.max(0, Math.min(payload.width - 1, payload.hotspot_x));
          const hy = Math.max(0, Math.min(payload.height - 1, payload.hotspot_y));
          setRemoteCursorCss(`url(data:image/png;base64,${payload.rgba_png_b64}) ${hx} ${hy}, default`);
        } else {
          const allowedCss = new Set([
            'default',
            'text',
            'pointer',
            'wait',
            'progress',
            'crosshair',
            'ew-resize',
            'ns-resize',
            'nwse-resize',
            'nesw-resize',
            'move',
            'not-allowed',
            'help',
            'grab',
            'grabbing',
          ]);
          setRemoteCursorCss(allowedCss.has(payload.css_kind) ? payload.css_kind : 'default');
        }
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
        if (!grantedCapsRef.current.file_transfer) break;
        const MAX_CLIP_BATCH_BYTES = 100 * 1024 * 1024;
        const MAX_MANUAL_DOWNLOAD_BYTES = 256 * 1024 * 1024;
        if (payload.transfer_id.startsWith('cbdl_')) {
          const rest = payload.transfer_id.slice('cbdl_'.length);
          const sep = rest.lastIndexOf('_');
          const batchId = sep > 0 ? rest.slice(0, sep) : rest;
          const batch = clipDownloadsRef.current.get(batchId);
          // Only accept chunks for transfer_ids we explicitly requested for this batch and matching offered filename
          const expectedName = batch?.expectedTransfers.get(payload.transfer_id);
          if (batch && !batch.failed && expectedName) {
            const b64 = payload.data_b64 || '';
            const rawBytes = b64 ? fromBase64(b64) : new Uint8Array(0);
            batch.receivedBytes += rawBytes.byteLength;
            if (batch.receivedBytes > MAX_CLIP_BATCH_BYTES) {
              batch.failed = true;
              clipDownloadsRef.current.delete(batchId);
              abortNativeClipboardBatch(batchId);
              flashFeedback('Copied remote files exceeded 100 MiB safety limit');
              break;
            }
            const isFirst = !batch.seenTransfers.has(payload.transfer_id);
            if (isFirst) {
              batch.seenTransfers.add(payload.transfer_id);
              batch.hashers.set(payload.transfer_id, createBlake3Hasher());
            }
            const hasher = batch.hashers.get(payload.transfer_id);
            if (hasher && rawBytes.byteLength > 0) {
              hasher.update(rawBytes);
            }
            stageNativeClipboardChunk(batchId, expectedName, isFirst, b64);
            if (payload.is_last) {
              batch.expectedTransfers.delete(payload.transfer_id);
              const computed = hasher?.digestHex();
              batch.hashers.delete(payload.transfer_id);
              if (!payload.blake3_hex || computed !== payload.blake3_hex) {
                batch.failed = true;
                clipDownloadsRef.current.delete(batchId);
                abortNativeClipboardBatch(batchId);
                flashFeedback(`Clipboard integrity error (BLAKE3 mismatch) on ${expectedName}`);
                break;
              }
              batch.completedTransfers.add(payload.transfer_id);
              batch.completedNames.push(expectedName);
              if (batch.completedTransfers.size >= batch.expectedCount) {
                const namesSnapshot = [...batch.completedNames];
                const totalSnap = batch.totalBytes;
                clipDownloadsRef.current.delete(batchId);
                // Register StageResult listener BEFORE posting commit IPC so fast replies never race!
                const stageResPromise = waitForNativeStageResult(batchId, 30000);
                commitNativeClipboardFiles(batchId, namesSnapshot);
                void stageResPromise.then((res) => {
                  if (res.ok) {
                    flashFeedback(
                      namesSnapshot.length === 1
                        ? `Copied ${namesSnapshot[0]} (${formatBytes(totalSnap)}) — paste locally with Ctrl+V or Right-Click`
                        : `Copied ${namesSnapshot.length} remote files (${formatBytes(totalSnap)}) — paste locally with Ctrl+V or Right-Click`
                    );
                  } else {
                    flashFeedback('Could not place copied remote files onto local clipboard');
                  }
                });
              }
            }
          }
          break;
        }
        // Reject unsolicited remote-host file downloads (prevents drive-by a.click() drops and RAM exhaustion!)
        if (!initiatedDownloadsRef.current.has(payload.transfer_id)) {
          break;
        }
        const map = downloadsRef.current;
        let rec = map.get(payload.transfer_id);
        if (!rec) {
          rec = {
            filename: payload.filename,
            chunks: [],
            received: 0,
            total: payload.total_size,
            lastStatusAt: 0,
          };
          map.set(payload.transfer_id, rec);
        }
        const chunkBytes = payload.data_b64 ? fromBase64(payload.data_b64) : new Uint8Array(0);
        if (rec.received + chunkBytes.length > MAX_MANUAL_DOWNLOAD_BYTES) {
          map.delete(payload.transfer_id);
          initiatedDownloadsRef.current.delete(payload.transfer_id);
          setFileStatus(`Download aborted: ${rec.filename} exceeded 256 MiB safety cap`);
          break;
        }
        rec.chunks.push(chunkBytes);
        rec.received += chunkBytes.length;
        const nowMs = performance.now();
        if (!payload.is_last && nowMs - rec.lastStatusAt >= 250) {
          rec.lastStatusAt = nowMs;
          const pct = rec.total > 0 ? Math.min(99, Math.round((rec.received / rec.total) * 100)) : 0;
          setFileStatus(
            pct > 0 ? `Downloading ${rec.filename} (${pct}%)…` : `Downloading ${rec.filename}…`
          );
        }
        if (payload.is_last) {
          const merged = new Uint8Array(rec.received);
          let off = 0;
          for (const c of rec.chunks) {
            merged.set(c, off);
            off += c.length;
          }
          // Require a valid BLAKE3 digest on completed downloads (reject omitted/null hashes)
          const verified = Boolean(payload.blake3_hex) && blake3Hex(merged) === payload.blake3_hex;
          map.delete(payload.transfer_id);
          initiatedDownloadsRef.current.delete(payload.transfer_id);
          if (!verified) {
            setFileStatus(`Integrity error (BLAKE3 mismatch) on ${rec.filename}`);
            return;
          }
          const url = URL.createObjectURL(new Blob([merged]));
          const a = document.createElement('a');
          a.href = url;
          a.download = rec.filename;
          a.style.display = 'none';
          document.body.appendChild(a);
          a.click();
          document.body.removeChild(a);
          window.setTimeout(() => URL.revokeObjectURL(url), 10_000);
          setFileStatus(`Downloaded ${rec.filename} (BLAKE3 verified)`);
        }
        break;
      }
      case 'file_transfer_ack': {
        const ackResolver = pendingUploadAcksRef.current.get(payload.transfer_id);
        if (ackResolver) {
          pendingUploadAcksRef.current.delete(payload.transfer_id);
          ackResolver({ ok: payload.ok, message: payload.message });
        }
        if (payload.transfer_id.startsWith('cbdl_')) {
          if (!payload.ok) {
            const rest = payload.transfer_id.slice('cbdl_'.length);
            const sep = rest.lastIndexOf('_');
            const batchId = sep > 0 ? rest.slice(0, sep) : rest;
            clipDownloadsRef.current.delete(batchId);
            abortNativeClipboardBatch(batchId);
            flashFeedback(`Remote clipboard file error: ${payload.message}`);
          }
          break;
        }
        if (payload.transfer_id.startsWith('cbup_') || payload.transfer_id.startsWith('cbd_')) {
          if (!payload.ok && !ackResolver) {
            flashFeedback(`Clipboard file sync error: ${payload.message}`);
          }
          break;
        }
        if (!payload.ok) {
          downloadsRef.current.delete(payload.transfer_id);
          initiatedDownloadsRef.current.delete(payload.transfer_id);
        }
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
        if (clipboardSyncRef.current && payload.text) {
          const item: ClipboardContent = { kind: 'text', text: payload.text };
          const sig = clipboardSignature(item);
          if (sig !== lastSyncedClipboardRef.current) {
            lastSyncedClipboardRef.current = sig;
            void copyText(payload.text).then((ok) => {
              if (ok) {
                setPendingRemoteClip(null);
              } else {
                setPendingRemoteClip(item);
                flashFeedback('Remote text ready — click canvas or banner to copy');
              }
            });
          }
        }
        break;
      }
      case 'clipboard_image': {
        if (clipboardSyncRef.current && payload.png_b64) {
          const item: ClipboardContent = {
            kind: 'image',
            png_b64: payload.png_b64,
            width: payload.width,
            height: payload.height,
          };
          const sig = clipboardSignature(item);
          if (sig !== lastSyncedClipboardRef.current) {
            lastSyncedClipboardRef.current = sig;
            void copyImagePngBase64(payload.png_b64).then((ok) => {
              if (ok) {
                setPendingRemoteClip(null);
                flashFeedback(
                  payload.width && payload.height
                    ? `Copied remote image (${payload.width}×${payload.height})`
                    : 'Copied remote image to clipboard'
                );
              } else {
                setPendingRemoteClip(item);
                flashFeedback('Remote image ready — click canvas or banner to copy');
              }
            });
          }
        }
        break;
      }
      case 'clipboard_files_offer': {
        if (
          clipboardSyncRef.current &&
          grantedCapsRef.current.clipboard &&
          grantedCapsRef.current.file_transfer &&
          payload.files?.length &&
          payload.files.length <= 20
        ) {
          // Dedupe by unique host batch_id (NOT lastSyncedClipboardRef) so re-copying the
          // same file on the remote PC always works!
          if (payload.batch_id !== lastRemoteFileOfferBatchRef.current) {
            const totalBytes = payload.files.reduce((sum, f) => sum + Math.max(0, f.size || 0), 0);
            if (totalBytes < 0 || totalBytes > 100 * 1024 * 1024) {
              flashFeedback(
                `Copied remote file${payload.files.length === 1 ? '' : 's'} (${formatBytes(totalBytes)}) exceed 100 MiB clipboard limit — use the Files panel`
              );
              break;
            }
            lastRemoteFileOfferBatchRef.current = payload.batch_id;
            if (
              hasNativeDesktopClipboard() &&
              sessionRef.current &&
              device.access_mode === 'permanent'
            ) {
              startNativeClipboardBatchDownload(payload.batch_id, payload.files, totalBytes);
            } else {
              setRemoteOfferedFiles({
                batchId: payload.batch_id,
                files: payload.files,
                totalBytes,
              });
              flashFeedback(
                hasNativeDesktopClipboard()
                  ? `Remote copied ${payload.files.length} file${payload.files.length === 1 ? '' : 's'} (${formatBytes(totalBytes)}) — click Copy or Download`
                  : `Remote copied ${payload.files.length} file${payload.files.length === 1 ? '' : 's'} (${formatBytes(totalBytes)}) — click Download`
              );
            }
          }
        }
        break;
      }
      case 'chat_message': {
        const senderName = payload.sender || device.name;
        const msgText = payload.text || '';
        setChatMessages((prev) =>
          [...prev, { sender: senderName, text: msgText, ts: Date.now() }].slice(-500)
        );
        if (!(drawerViewRef.current.open && drawerViewRef.current.tab === 'chat')) {
          setUnreadChatCount((n) => n + 1);
          flashFeedback(`Chat from ${senderName}: ${msgText.slice(0, 80)}`);
        }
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
              if (Array.isArray(parsed.monitors) && parsed.monitors.length > 0) {
                setMonitors(parsed.monitors as MonitorInfo[]);
              }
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
    nextAudio: boolean = streamPrefsRef.current.audioEnabled,
    nextMatchLocal: boolean = streamPrefsRef.current.matchLocalRes,
    nextPixelMode: 'fit' | 'fill' | 'pan' | 'scroll' = streamPrefsRef.current.pixelMode
  ) => {
    setMonitorIdx(nextMon);
    setQuality(nextQual);
    setAudioEnabled(nextAudio);
    setMatchLocalRes(nextMatchLocal);
    saveDevicePrefs(device.device_id, {
      monitorIdx: nextMon,
      quality: nextQual,
      audioEnabled: nextAudio,
      pixelMode: nextPixelMode,
    });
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
    if (performance.now() - lastTouchTimeRef.current < 500) return;
    if (showSoftwareCursor) setShowSoftwareCursor(false);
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

    // Pointer Lock Relative Mouse Mode (3D viewports, CAD, games) -> compact binary MouseDelta
    if (document.pointerLockElement === canvasRef.current) {
      if (e.movementX !== 0 || e.movementY !== 0) {
        sess.sendBinaryMouseDelta(e.movementX, e.movementY);
      }
      return;
    }

    // Coalesce high-frequency browser pointer events to ~83 Hz (12ms) with WebSocket backpressure guard
    const now = performance.now();
    const elapsed = now - lastMouseSendRef.current;
    if (elapsed >= 12 && sess.bufferedAmount < 64_000) {
      clearPendingMouseMove();
      lastMouseSendRef.current = now;
      sess.sendBinaryMouseMove(x, y);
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
            s.sendBinaryMouseMove(pt.x, pt.y);
          }
        }, Math.max(4, 12 - elapsed));
      }
    }
  };

  const handleCanvasMouseDown = (e: React.MouseEvent<HTMLCanvasElement>) => {
    if (performance.now() - lastTouchTimeRef.current < 500) return;
    if (pendingRemoteClipRef.current) {
      void flushPendingRemoteClipboard();
    }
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
    if (performance.now() - lastTouchTimeRef.current < 500) return;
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
    // Do not forward Kestrel's own local/Console hotkeys to the remote PC
    if (e.key === 'F11') return;
    if (e.ctrlKey && e.altKey && e.key.toLowerCase() === 'm') return;
    if (e.ctrlKey && e.shiftKey && ['h', 'l'].includes(e.key.toLowerCase())) return;
    if (e.ctrlKey && e.altKey && ['1', '2', '3', '4'].includes(e.key)) return;
    const isPasteShortcut =
      ((e.ctrlKey || e.metaKey) && (e.code === 'KeyV' || e.key.toLowerCase() === 'v')) ||
      (e.shiftKey && e.code === 'Insert');
    // In plain HTTP browser mode (no native Desktop IPC and no navigator.clipboard), let the
    // browser's native `paste` event fire so `onBrowserPaste` receives text/image/file data!
    if (
      pressed &&
      !e.repeat &&
      isPasteShortcut &&
      clipboardSyncRef.current &&
      grantedCapsRef.current.clipboard &&
      !hasNativeDesktopClipboard() &&
      !window.isSecureContext
    ) {
      return;
    }
    e.preventDefault();
    const keyPayload: E2eePayload = {
      kind: 'key_event',
      code: e.code,
      key: e.key,
      pressed,
      ctrl: e.ctrlKey,
      alt: e.altKey,
      shift: e.shiftKey,
      meta: e.metaKey,
    };
    // Before sending Ctrl+V / Cmd+V / Shift+Insert to the remote PC, sync any updated local text OR
    // image/file clipboard FIRST and serialize ALL subsequent key events (including KeyV up, Control/Meta
    // up, and trailing Enter) behind the paste chain so rapid synthetic dictation tools (e.g. Whisper)
    // never let Ctrl UP overtake the delayed V DOWN and type a bare 'v'!
    if (pressed && !e.repeat && isPasteShortcut && clipboardSyncRef.current && grantedCapsRef.current.clipboard) {
      pasteInFlightRef.current += 1;
      pasteDispatchChainRef.current = pasteDispatchChainRef.current
        .then(async () => {
          const pushed = await syncLocalClipboardToRemote(false, true);
          if (clipboardFileUploadRef.current) {
            // Wait cleanly for copied local file(s) to finish staging onto remote OS clipboard before Ctrl+V!
            const uploadOk = await Promise.race([
              clipboardFileUploadRef.current,
              new Promise<boolean>((r) => window.setTimeout(() => r(false), 15000)),
            ]);
            if (!uploadOk) {
              return;
            }
          }
          if (pushed) {
            // Host ClipboardBarrier guarantees exact write-before-paste ordering; small 20ms yield ensures framing flush
            await new Promise((r) => window.setTimeout(r, 20));
          }
          sessionRef.current?.sendPayload(ChannelId.Input, keyPayload);
        })
        .catch(() => {
          sessionRef.current?.sendPayload(ChannelId.Input, keyPayload);
        })
        .finally(() => {
          pasteInFlightRef.current = Math.max(0, pasteInFlightRef.current - 1);
        });
      return;
    }
    if (pasteInFlightRef.current > 0) {
      pasteInFlightRef.current += 1;
      pasteDispatchChainRef.current = pasteDispatchChainRef.current.finally(() => {
        sessionRef.current?.sendPayload(ChannelId.Input, keyPayload);
        pasteInFlightRef.current = Math.max(0, pasteInFlightRef.current - 1);
      });
      return;
    }
    sessionRef.current?.sendPayload(ChannelId.Input, keyPayload);
  };

  const handleFileUpload = async (
    fileList: FileList | File[] | null,
    destDirOverride?: string
  ) => {
    if (!fileList || fileList.length === 0 || !sessionRef.current) return;
    if (!grantedCapsRef.current.file_transfer) {
      flashFeedback('File transfer permission is disabled on this host');
      return;
    }
    const filesToSend = Array.isArray(fileList) ? fileList : Array.from(fileList);
    const destDir = destDirOverride ?? currentPathRef.current;
    const isCanvasDrop = Boolean(destDirOverride);
    let okCount = 0;
    let lastOkMsg = '';
    let lastErrMsg = '';
    const chunkSize = 160 * 1024;

    for (let idx = 0; idx < filesToSend.length; idx++) {
      const file = filesToSend[idx];
      const sessStart = sessionRef.current;
      if (!sessStart) break;
      const transferId = `up_${Date.now()}_${idx}`;
      const ackPromise = waitForUploadAck(transferId, 30000);
      setFileStatus(`Encrypting & uploading ${file.name}…`);
      if (isCanvasDrop) {
        flashFeedback(`Sending ${file.name} (${formatBytes(file.size)})…`);
      }
      sessStart.sendPayload(ChannelId.Files, {
        kind: 'file_upload_start',
        transfer_id: transferId,
        dest_dir: destDir,
        filename: file.name,
        total_size: file.size,
      });

      const hasher = createBlake3Hasher();
      let aborted = false;
      for (let off = 0; off < file.size || (file.size === 0 && off === 0); off += chunkSize) {
        const sess: E2eeRemoteSession | null = sessionRef.current;
        if (!sess) {
          aborted = true;
          break;
        }
        // Pace chunks against WebSocket backpressure so large uploads never freeze the UI or drop the WS
        while (sess.bufferedAmount > 1_500_000 && sessionRef.current === sess) {
          await new Promise((r) => window.setTimeout(r, 25));
        }
        if (sessionRef.current !== sess) {
          aborted = true;
          break;
        }
        const end = Math.min(file.size, off + chunkSize);
        const slice =
          file.size === 0
            ? new Uint8Array(0)
            : new Uint8Array(await file.slice(off, end).arrayBuffer());
        if (slice.byteLength > 0) {
          hasher.update(slice);
        }
        const isLast = end >= file.size;
        sess.sendPayload(ChannelId.Files, {
          kind: 'file_chunk',
          transfer_id: transferId,
          filename: file.name,
          offset: off,
          total_size: file.size,
          data_b64: toBase64(slice),
          blake3_hex: isLast ? hasher.digestHex() : null,
          is_last: isLast,
        });
        if (file.size > chunkSize && !isLast) {
          const pct = Math.min(99, Math.round((end / file.size) * 100));
          setFileStatus(`Uploading ${file.name} (${pct}%)…`);
          await new Promise((r) => window.setTimeout(r, 0));
        }
        if (file.size === 0) break;
      }
      if (aborted) break;
      const ack = await ackPromise;
      if (ack.ok) {
        okCount += 1;
        lastOkMsg = ack.message;
      } else {
        lastErrMsg = ack.message;
      }
    }

    if (isCanvasDrop) {
      if (okCount > 0) {
        flashFeedback(
          okCount === 1
            ? `${filesToSend[0].name} sent (${lastOkMsg || 'saved on remote PC'})`
            : `Sent ${okCount} files (${lastOkMsg || 'saved on remote PC'})`
        );
      } else if (lastErrMsg) {
        flashFeedback(`Upload failed: ${lastErrMsg}`);
      }
    }
  };

  /**
   * Streams browser `File` objects directly into `__kestrel_clipboard__/<batch>/`, verifies each
   * file's BLAKE3 + host `file_transfer_ack`, commits them to the remote OS file clipboard, and
   * optionally clicks the exact drop coordinate `(nx, ny)` and injects Ctrl+V / Cmd+V so dropping
   * a file onto ANY open remote Explorer/Finder folder, Desktop, or app drops it right there!
   */
  const stageBrowserFilesToRemoteClipboard = async (
    droppedFiles: File[],
    autoPasteAtDrop: boolean,
    dropPt?: { x: number; y: number } | null
  ): Promise<boolean> => {
    const sess0 = sessionRef.current;
    if (!sess0 || droppedFiles.length === 0) return false;
    const totalBytes = droppedFiles.reduce((acc, f) => acc + f.size, 0);
    const batchId = `drop_${Date.now()}_${Math.floor(Math.random() * 10000)}`;
    const uniqueNames = disambiguateFilenames(droppedFiles.map((f) => f.name));
    const chunkSize = 160 * 1024;
    const stagedNames: string[] = [];

    flashFeedback(
      droppedFiles.length === 1
        ? `Dropping ${droppedFiles[0].name} (${formatBytes(totalBytes)}) into remote window…`
        : `Dropping ${droppedFiles.length} files (${formatBytes(totalBytes)}) into remote window…`
    );

    for (let i = 0; i < droppedFiles.length; i++) {
      const file = droppedFiles[i];
      const safeName = uniqueNames[i];
      const curSess = sessionRef.current;
      if (!curSess) return false;
      const transferId = `cbd_${batchId}_${i}`;
      const ackPromise = waitForUploadAck(transferId, 30000);
      curSess.sendPayload(ChannelId.Files, {
        kind: 'file_upload_start',
        transfer_id: transferId,
        dest_dir: `__kestrel_clipboard__/${batchId}`,
        filename: safeName,
        total_size: file.size,
      });

      const hasher = createBlake3Hasher();
      let aborted = false;
      for (let off = 0; off < file.size || (file.size === 0 && off === 0); off += chunkSize) {
        const activeSess = sessionRef.current;
        if (!activeSess) {
          aborted = true;
          break;
        }
        while (activeSess.bufferedAmount > 1_500_000 && sessionRef.current === activeSess) {
          await new Promise((r) => window.setTimeout(r, 25));
        }
        if (sessionRef.current !== activeSess) {
          aborted = true;
          break;
        }
        const end = Math.min(file.size, off + chunkSize);
        const slice =
          file.size === 0
            ? new Uint8Array(0)
            : new Uint8Array(await file.slice(off, end).arrayBuffer());
        if (slice.byteLength > 0) {
          hasher.update(slice);
        }
        const isLast = end >= file.size;
        activeSess.sendPayload(ChannelId.Files, {
          kind: 'file_chunk',
          transfer_id: transferId,
          filename: safeName,
          offset: off,
          total_size: file.size,
          data_b64: toBase64(slice),
          blake3_hex: isLast ? hasher.digestHex() : null,
          is_last: isLast,
        });
        if (file.size === 0) break;
      }
      if (aborted) return false;
      const ack = await ackPromise;
      if (!ack.ok) {
        flashFeedback(`Drop failed on ${safeName}: ${ack.message}`);
        return false;
      }
      stagedNames.push(safeName);
    }

    const finalSess = sessionRef.current;
    if (!finalSess || stagedNames.length === 0) return false;
    finalSess.sendPayload(ChannelId.Clipboard, {
      kind: 'clipboard_files_stage',
      batch_id: batchId,
      filenames: stagedNames,
    });

    if (autoPasteAtDrop && grantedCapsRef.current.input_control && !viewOnly) {
      // Focus the exact remote folder/window/Desktop under the drop point, then send Ctrl+V / Cmd+V!
      // Host InputController automatically waits on ClipboardBarrier until CF_HDROP / Finder pasteboard commits.
      if (dropPt) {
        finalSess.sendPayload(ChannelId.Input, { kind: 'mouse_move', x: dropPt.x, y: dropPt.y });
        finalSess.sendPayload(ChannelId.Input, {
          kind: 'mouse_button',
          button: 'left',
          pressed: true,
          x: dropPt.x,
          y: dropPt.y,
        });
        finalSess.sendPayload(ChannelId.Input, {
          kind: 'mouse_button',
          button: 'left',
          pressed: false,
          x: dropPt.x,
          y: dropPt.y,
        });
        await new Promise((r) => window.setTimeout(r, 70));
      } else {
        await new Promise((r) => window.setTimeout(r, 30));
      }
      const s = sessionRef.current;
      if (s) {
        const isMacHost = device.os === 'macos';
        const modCode = isMacHost ? 'MetaLeft' : 'ControlLeft';
        const modKey = isMacHost ? 'Meta' : 'Control';
        s.sendPayload(ChannelId.Input, {
          kind: 'key_event',
          code: modCode,
          key: modKey,
          pressed: true,
          ctrl: !isMacHost,
          alt: false,
          shift: false,
          meta: isMacHost,
        });
        s.sendPayload(ChannelId.Input, {
          kind: 'key_event',
          code: 'KeyV',
          key: 'v',
          pressed: true,
          ctrl: !isMacHost,
          alt: false,
          shift: false,
          meta: isMacHost,
        });
        s.sendPayload(ChannelId.Input, {
          kind: 'key_event',
          code: 'KeyV',
          key: 'v',
          pressed: false,
          ctrl: !isMacHost,
          alt: false,
          shift: false,
          meta: isMacHost,
        });
        s.sendPayload(ChannelId.Input, {
          kind: 'key_event',
          code: modCode,
          key: modKey,
          pressed: false,
          ctrl: false,
          alt: false,
          shift: false,
          meta: false,
        });
      }
      flashFeedback(
        stagedNames.length === 1
          ? `Dropped ${stagedNames[0]} into remote window`
          : `Dropped ${stagedNames.length} files into remote window`
      );
    } else {
      flashFeedback(
        stagedNames.length === 1
          ? `Ready to paste ${stagedNames[0]} on remote PC`
          : `Ready to paste ${stagedNames.length} files on remote PC`
      );
    }
    return true;
  };

  const handleCanvasDropFiles = async (
    droppedFiles: File[],
    skippedDirs: number,
    dropPt: { x: number; y: number } | null
  ) => {
    if (droppedFiles.length === 0) {
      if (skippedDirs > 0) {
        flashFeedback('Folders cannot be dragged directly yet — zip the folder or drop individual files');
      }
      return;
    }
    if (skippedDirs > 0) {
      flashFeedback(`Skipped ${skippedDirs} folder${skippedDirs === 1 ? '' : 's'} — transferring files…`);
    }
    const totalBytes = droppedFiles.reduce((acc, f) => acc + f.size, 0);
    // True RDP-style drop directly into the open remote Explorer/Finder folder, Desktop, or app
    if (
      grantedCapsRef.current.clipboard &&
      grantedCapsRef.current.file_transfer &&
      grantedCapsRef.current.input_control &&
      !viewOnly &&
      dropPt &&
      droppedFiles.length <= 20 &&
      totalBytes <= 100 * 1024 * 1024
    ) {
      const ok = await stageBrowserFilesToRemoteClipboard(droppedFiles, true, dropPt);
      if (ok) return;
    }
    // Fallback for >100 MiB files, view-only mode, or disabled clipboard: stream to remote Desktop
    await handleFileUpload(droppedFiles, '~/Desktop');
  };

  const uploadLocalClipboardFilesToRemote = (
    clipFiles: ClipboardFileEntry[],
    manual: boolean
  ): Promise<boolean> => {
    const sess = sessionRef.current;
    if (!sess || clipFiles.length === 0) return Promise.resolve(false);
    const myGen = ++clipUploadGenRef.current;
    const totalBytes = clipFiles.reduce((acc, f) => acc + (f.size || 0), 0);
    const batchId = `lcb_${Date.now()}_${Math.floor(Math.random() * 10000)}`;
    const uniqueNames = disambiguateFilenames(clipFiles.map((f) => f.name));
    const task = (async (): Promise<boolean> => {
      if (manual || totalBytes > 512 * 1024) {
        flashFeedback(
          clipFiles.length === 1
            ? `Syncing ${clipFiles[0].name} (${formatBytes(totalBytes)}) to remote clipboard…`
            : `Syncing ${clipFiles.length} files (${formatBytes(totalBytes)}) to remote clipboard…`
        );
      }
      const stagedNames: string[] = [];
      const chunkSize = 160 * 1024;
      for (let i = 0; i < clipFiles.length; i++) {
        if (clipUploadGenRef.current !== myGen) return false;
        const f = clipFiles[i];
        const safeName = uniqueNames[i];
        const curSess = sessionRef.current;
        if (!curSess) return false;
        const transferId = `cbup_${batchId}_${i}`;
        const ackPromise = waitForUploadAck(transferId, 30000);
        curSess.sendPayload(ChannelId.Files, {
          kind: 'file_upload_start',
          transfer_id: transferId,
          dest_dir: `__kestrel_clipboard__/${batchId}`,
          filename: safeName,
          total_size: f.size,
        });

        const hasher = createBlake3Hasher();
        let offset = 0;
        let failed = false;
        while (true) {
          if (clipUploadGenRef.current !== myGen) return false;
          const activeSess = sessionRef.current;
          if (!activeSess) return false;
          while (activeSess.bufferedAmount > 1_500_000 && sessionRef.current === activeSess) {
            await new Promise((r) => window.setTimeout(r, 25));
          }
          if (clipUploadGenRef.current !== myGen || sessionRef.current !== activeSess) return false;
          const chunk = await readNativeClipboardFileChunk(f.path, offset, chunkSize);
          if (chunk.error) {
            flashFeedback(`Clipboard file read error (${f.name}): ${chunk.error}`);
            failed = true;
            break;
          }
          const b64 = chunk.data_b64 || '';
          const rawBytes = b64 ? fromBase64(b64) : new Uint8Array(0);
          if (rawBytes.byteLength > 0) {
            hasher.update(rawBytes);
          }
          activeSess.sendPayload(ChannelId.Files, {
            kind: 'file_chunk',
            transfer_id: transferId,
            filename: safeName,
            offset,
            total_size: f.size,
            data_b64: b64,
            blake3_hex: chunk.eof ? hasher.digestHex() : null,
            is_last: chunk.eof,
          });
          offset += rawBytes.byteLength;
          if (chunk.eof) break;
        }
        if (failed) {
          lastSyncedClipboardRef.current = '';
          return false;
        }
        const ack = await ackPromise;
        if (clipUploadGenRef.current !== myGen) return false;
        if (!ack.ok) {
          lastSyncedClipboardRef.current = '';
          flashFeedback(`Clipboard file sync error: ${ack.message}`);
          return false;
        }
        stagedNames.push(safeName);
      }
      if (clipUploadGenRef.current !== myGen) return false;
      if (stagedNames.length > 0 && sessionRef.current) {
        sessionRef.current.sendPayload(ChannelId.Clipboard, {
          kind: 'clipboard_files_stage',
          batch_id: batchId,
          filenames: stagedNames,
        });
        flashFeedback(
          stagedNames.length === 1
            ? `Ready to paste ${stagedNames[0]} on remote PC (Ctrl+V or Right-Click)`
            : `Ready to paste ${stagedNames.length} files on remote PC (Ctrl+V or Right-Click)`
        );
        return true;
      }
      return false;
    })();

    const tracked = task.finally(() => {
      if (clipboardFileUploadRef.current === tracked) {
        clipboardFileUploadRef.current = null;
      }
    });
    clipboardFileUploadRef.current = tracked;
    return tracked;
  };

  const sendClipboardItemToRemote = (item: ClipboardContent, manual = false): boolean => {
    if (!item || !sessionRef.current) return false;
    const sig = clipboardSignature(item);
    if (!manual && sig === lastSyncedClipboardRef.current) {
      return false;
    }
    if (item.kind === 'text') {
      sessionRef.current.sendPayload(ChannelId.Clipboard, {
        kind: 'clipboard_sync',
        text: item.text,
      });
      lastSyncedClipboardRef.current = sig;
      if (manual) flashFeedback('Clipboard text sent to remote PC');
      return true;
    }
    if (item.kind === 'files') {
      if (!grantedCapsRef.current.file_transfer) {
        if (manual) flashFeedback('File transfer permission is disabled on this host');
        return false;
      }
      lastSyncedClipboardRef.current = sig;
      void uploadLocalClipboardFilesToRemote(item.files, manual);
      return true;
    }
    sessionRef.current.sendPayload(ChannelId.Clipboard, {
      kind: 'clipboard_image',
      png_b64: item.png_b64,
      width: item.width,
      height: item.height,
    });
    lastSyncedClipboardRef.current = sig;
    if (manual) {
      flashFeedback(
        item.width && item.height
          ? `Clipboard image (${item.width}×${item.height}) sent to remote PC`
          : 'Clipboard image sent to remote PC'
      );
    }
    return true;
  };

  const syncLocalClipboardToRemote = async (
    manual = false,
    forceRead = manual
  ): Promise<boolean> => {
    try {
      // Passive focus/visibility checks pass `forceRead = false` so they only push genuinely
      // new local clipboard changes; explicit Ctrl+V / manual Push passes `forceRead = true`
      // so pre-session local text/images and Whisper lock retries still paste seamlessly.
      const item = await readLocalClipboard(forceRead, manual ? 2500 : 2000);
      if (item) {
        return sendClipboardItemToRemote(item, manual);
      }
      if (manual) flashFeedback('Local clipboard is empty or unavailable');
      return false;
    } catch {
      if (manual) flashFeedback('Allow clipboard permission in browser to sync');
      return false;
    }
  };

  const handlePushClipboard = () => void syncLocalClipboardToRemote(true);

  const minimizeDesktopWindow = () => {
    // Release Control/Alt on the remote PC before minimizing so Ctrl+Alt+M never leaves a stuck modifier
    if (grantedCaps.input_control && sessionRef.current) {
      for (const [code, key] of [
        ['ControlLeft', 'Control'],
        ['AltLeft', 'Alt'],
      ] as const) {
        sessionRef.current.sendPayload(ChannelId.Input, {
          kind: 'key_event',
          code,
          key,
          pressed: false,
          ctrl: false,
          alt: false,
          shift: false,
          meta: false,
        });
      }
    }
    if (document.fullscreenElement) {
      document.exitFullscreen().catch(() => {});
    }
    const win = window as unknown as {
      __KESTREL_DESKTOP__?: boolean;
      ipc?: { postMessage: (msg: string) => void };
    };
    if (win.__KESTREL_DESKTOP__ && win.ipc) {
      win.ipc.postMessage('minimize_window');
    }
  };

  const toggleGrabSystemKeys = () => {
    setGrabSystemKeys((prev) => {
      const next = !prev;
      saveDevicePrefs(device.device_id, { grabSystemKeys: next });
      const hasApi = Boolean(
        (navigator as unknown as { keyboard?: { lock?: unknown } }).keyboard?.lock
      );
      if (next && !hasApi) {
        flashFeedback('System key grab requires Kestrel Console or Chrome/Edge in Fullscreen');
      } else {
        flashFeedback(
          next
            ? 'System keys (Alt+Tab / Win) routed to remote PC in Fullscreen'
            : 'System keys returned to local PC'
        );
      }
      return next;
    });
  };

  const savePrivacyAsDeviceDefault = async () => {
    setSavingPrivacyDefault(true);
    try {
      await api.updateDeviceMeta(device.device_id, {
        notes: device.notes || '',
        tags: device.tags || [],
        group: device.group || '',
        pinned: Boolean(device.pinned),
        auto_curtain: curtain,
        auto_block_input: blockRemoteInput,
        auto_lock_on_disconnect: lockOnDisconnect,
      });
      onDeviceMetaUpdated?.(device.device_id, {
        auto_curtain: curtain,
        auto_block_input: blockRemoteInput,
        auto_lock_on_disconnect: lockOnDisconnect,
      });
      flashFeedback(
        curtain || blockRemoteInput || lockOnDisconnect
          ? `Saved Always-Private defaults for ${device.name}`
          : `Cleared Always-Private defaults for ${device.name}`
      );
    } catch {
      flashFeedback('Unable to save privacy defaults');
    } finally {
      setSavingPrivacyDefault(false);
    }
  };

  const otherOnlineDevices = allDevices.filter(
    (d) => d.online && d.device_id !== device.device_id
  );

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
        recordStreamRef.current = stream;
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
          recordedChunksRef.current = [];
          stream.getTracks().forEach((tr) => tr.stop());
          if (recordStreamRef.current === stream) recordStreamRef.current = null;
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
        recordStreamRef.current?.getTracks().forEach((tr) => tr.stop());
        recordStreamRef.current = null;
        setRecording(false);
      }
    } else {
      mediaRecorderRef.current?.stop();
      mediaRecorderRef.current = null;
      recordStreamRef.current?.getTracks().forEach((tr) => tr.stop());
      recordStreamRef.current = null;
      setRecording(false);
    }
  };

  const sendChat = (e: React.FormEvent) => {
    e.preventDefault();
    const text = chatInput.trim();
    if (!text) return;
    if (status !== 'connected' || !sessionRef.current) {
      flashFeedback('Not connected — wait for session to reconnect before sending chat');
      return;
    }
    sessionRef.current.sendPayload(ChannelId.Chat, {
      kind: 'chat_message',
      sender: username,
      text,
      timestamp: Math.floor(Date.now() / 1000),
    });
    setChatMessages((prev) =>
      [...prev, { sender: 'You', text, ts: Date.now() }].slice(-500)
    );
    setChatInput('');
  };

  const triggerCursorRipple = (x: number, y: number, kind: 'left' | 'right' | 'drag') => {
    const seq = ++rippleSeqRef.current;
    setCursorRipple({ x, y, kind, seq });
    window.setTimeout(() => {
      setCursorRipple((cur) => (cur && cur.seq === seq ? null : cur));
    }, 360);
  };

  const keepZoomedCursorInView = (nx: number, ny: number) => {
    if (touchZoom <= 1.05) return;
    const vp = viewportRef.current;
    if (!vp) return;
    const px = nx * displayDims.w;
    const py = ny * displayDims.h;
    const padX = vp.clientWidth * 0.16;
    const padY = vp.clientHeight * 0.16;
    if (px < vp.scrollLeft + padX) {
      vp.scrollLeft = Math.max(0, px - padX);
    } else if (px > vp.scrollLeft + vp.clientWidth - padX) {
      vp.scrollLeft = Math.max(0, px - vp.clientWidth + padX);
    }
    if (py < vp.scrollTop + padY) {
      vp.scrollTop = Math.max(0, py - padY);
    } else if (py > vp.scrollTop + vp.clientHeight - padY) {
      vp.scrollTop = Math.max(0, py - vp.clientHeight + padY);
    }
  };

  const moveVirtualPointerTo = (nx: number, ny: number) => {
    const x = Math.min(1, Math.max(0, nx));
    const y = Math.min(1, Math.max(0, ny));
    cursorPosRef.current = { x, y };
    setVirtualCursor({ x, y });
    setShowSoftwareCursor(true);
    keepZoomedCursorInView(x, y);
    if (viewOnly || !grantedCaps.input_control) return;
    const now = performance.now();
    const sess = sessionRef.current;
    if (sess && now - lastMouseSendRef.current >= 12 && sess.bufferedAmount < 64_000) {
      lastMouseSendRef.current = now;
      sess.sendPayload(ChannelId.Input, { kind: 'mouse_move', x, y });
    }
  };

  // Isotropic, aspect-ratio-matched pointer movement (identical physical angle in X & Y,
  // ultra-precise on slow nudges for small buttons, smooth glide on fast swipes across 4K).
  const moveVirtualPointerPx = (rawDx: number, rawDy: number, refWidthPx: number) => {
    const stepDist = Math.hypot(rawDx, rawDy);
    const accel = stepDist < 3.5 ? 0.55 : stepDist < 10 ? 0.95 : 1.35;
    const gain = pointerSpeed * accel;
    const baseSpan = Math.max(320, Math.min(540, refWidthPx));
    const aspect = frameSizeRef.current.w / Math.max(1, frameSizeRef.current.h);
    const dxNorm = (rawDx * gain) / baseSpan;
    const dyNorm = ((rawDy * gain) / baseSpan) * aspect;
    moveVirtualPointerTo(cursorPosRef.current.x + dxNorm, cursorPosRef.current.y + dyNorm);
  };

  const sendVirtualClick = (button: 'left' | 'right' | 'middle', at?: { x: number; y: number }) => {
    if (viewOnly || !grantedCaps.input_control) return;
    const pos = at ?? cursorPosRef.current;
    cursorPosRef.current = pos;
    setVirtualCursor(pos);
    setShowSoftwareCursor(true);
    triggerCursorRipple(pos.x, pos.y, button === 'right' ? 'right' : 'left');
    sessionRef.current?.sendPayload(ChannelId.Input, {
      kind: 'mouse_button',
      button,
      pressed: true,
      x: pos.x,
      y: pos.y,
    });
    sessionRef.current?.sendPayload(ChannelId.Input, {
      kind: 'mouse_button',
      button,
      pressed: false,
      x: pos.x,
      y: pos.y,
    });
  };

  const sendVirtualDragState = (pressed: boolean, at?: { x: number; y: number }) => {
    if (viewOnly || !grantedCaps.input_control) return;
    const pos = at ?? cursorPosRef.current;
    cursorPosRef.current = pos;
    setVirtualCursor(pos);
    setShowSoftwareCursor(true);
    if (pressed) triggerCursorRipple(pos.x, pos.y, 'drag');
    sessionRef.current?.sendPayload(ChannelId.Input, {
      kind: 'mouse_button',
      button: 'left',
      pressed,
      x: pos.x,
      y: pos.y,
    });
  };

  const sendVirtualScroll = (dx: number, dy: number) => {
    if (viewOnly || !grantedCaps.input_control) return;
    if (dx === 0 && dy === 0) return;
    sessionRef.current?.sendPayload(ChannelId.Input, {
      kind: 'mouse_wheel',
      dx,
      dy,
    });
  };

  const clearCanvasLongPress = () => {
    if (canvasTouchRef.current.longPressTimer !== null) {
      window.clearTimeout(canvasTouchRef.current.longPressTimer);
      canvasTouchRef.current.longPressTimer = null;
    }
  };

  const touchToCanvasNorm = (touch: React.Touch, canvas: HTMLCanvasElement) => {
    const rect = canvas.getBoundingClientRect();
    return {
      x: Math.min(1, Math.max(0, (touch.clientX - rect.left) / Math.max(1, rect.width))),
      y: Math.min(1, Math.max(0, (touch.clientY - rect.top) / Math.max(1, rect.height))),
    };
  };

  const handleCanvasTouchStart = (e: React.TouchEvent<HTMLCanvasElement>) => {
    lastTouchTimeRef.current = performance.now();
    if (hudMenu !== 'none') setHudMenu('none');
    e.preventDefault();
    clearCanvasLongPress();
    setShowSoftwareCursor(true);

    const g = canvasTouchRef.current;
    const now = performance.now();
    g.count = e.touches.length;
    g.startTime = now;
    g.moved = 0;
    g.longPressFired = false;

    if (e.touches.length === 1) {
      const t = e.touches[0];
      g.lastX = t.clientX;
      g.lastY = t.clientY;
      const directPos = touchToCanvasNorm(t, e.currentTarget);

      if (laserMode) {
        setLaserDot(directPos);
        sessionRef.current?.sendPayload(ChannelId.Annotation, {
          kind: 'annotation_point',
          x: directPos.x,
          y: directPos.y,
          color: '#ef4444',
          clear: false,
        });
        return;
      }

      if (touchInputMode === 'mouse') {
        if (now - g.lastTapTime < 310) {
          g.isDoubleTapDrag = true;
          try {
            navigator.vibrate?.(10);
          } catch {
            // ignore
          }
          sendVirtualDragState(true);
        } else {
          g.isDoubleTapDrag = false;
          g.longPressTimer = window.setTimeout(() => {
            if (canvasTouchRef.current.moved < 10 && canvasTouchRef.current.count === 1) {
              canvasTouchRef.current.longPressFired = true;
              try {
                navigator.vibrate?.(12);
              } catch {
                // ignore
              }
              sendVirtualClick('right');
            }
          }, 460);
        }
      } else {
        // Direct Touch Mode
        g.isDoubleTapDrag = false;
        g.directDragging = false;
        cursorPosRef.current = directPos;
        setVirtualCursor(directPos);
        g.longPressTimer = window.setTimeout(() => {
          if (canvasTouchRef.current.moved < 10 && canvasTouchRef.current.count === 1) {
            canvasTouchRef.current.longPressFired = true;
            try {
              navigator.vibrate?.(12);
            } catch {
              // ignore
            }
            sendVirtualClick('right', directPos);
          }
        }, 460);
      }
    } else if (e.touches.length >= 2) {
      g.isDoubleTapDrag = false;
      if (g.directDragging) {
        g.directDragging = false;
        sendVirtualDragState(false);
      }
      const t0 = e.touches[0];
      const t1 = e.touches[1];
      const mx = (t0.clientX + t1.clientX) / 2;
      const my = (t0.clientY + t1.clientY) / 2;
      g.lastX = mx;
      g.lastY = my;
      const dist = Math.max(24, Math.hypot(t1.clientX - t0.clientX, t1.clientY - t0.clientY));
      g.pinchStartDist = dist;
      g.pinchEngagedDist = dist;
      g.pinchStartZoom = touchZoom;
      g.twoFingerMode = 'none';
      const canvasRect = e.currentTarget.getBoundingClientRect();
      const vpRect = viewportRef.current?.getBoundingClientRect();
      if (vpRect && canvasRect.width > 0 && canvasRect.height > 0) {
        pinchAnchorRef.current = {
          anchorX: Math.min(1, Math.max(0, (mx - canvasRect.left) / canvasRect.width)),
          anchorY: Math.min(1, Math.max(0, (my - canvasRect.top) / canvasRect.height)),
          relX: mx - vpRect.left,
          relY: my - vpRect.top,
        };
      }
    }
  };

  const handleCanvasTouchMove = (e: React.TouchEvent<HTMLCanvasElement>) => {
    lastTouchTimeRef.current = performance.now();
    e.preventDefault();
    const g = canvasTouchRef.current;

    if (e.touches.length === 1 && g.count === 1) {
      const t = e.touches[0];
      const rawDx = t.clientX - g.lastX;
      const rawDy = t.clientY - g.lastY;
      g.lastX = t.clientX;
      g.lastY = t.clientY;
      const stepDist = Math.hypot(rawDx, rawDy);
      g.moved += stepDist;
      if (g.moved > 9) clearCanvasLongPress();

      if (laserMode) {
        const pt = touchToCanvasNorm(t, e.currentTarget);
        setLaserDot(pt);
        sessionRef.current?.sendPayload(ChannelId.Annotation, {
          kind: 'annotation_point',
          x: pt.x,
          y: pt.y,
          color: '#ef4444',
          clear: false,
        });
        return;
      }

      if (touchInputMode === 'mouse') {
        // Full-screen RustDesk-style Trackpad Mode: isotropic 1:1 angle, finger never blocks pointer
        moveVirtualPointerPx(rawDx, rawDy, Math.max(320, viewportSize.w));
      } else {
        // Direct Touch Mode: pan viewport when zoomed, or drag directly at 1x
        if (touchZoom > 1.05 && viewportRef.current) {
          viewportRef.current.scrollLeft -= rawDx;
          viewportRef.current.scrollTop -= rawDy;
        } else if (g.moved > 9 && !g.longPressFired) {
          const pt = touchToCanvasNorm(t, e.currentTarget);
          if (!g.directDragging) {
            g.directDragging = true;
            sendVirtualDragState(true, pt);
          } else {
            moveVirtualPointerTo(pt.x, pt.y);
          }
        }
      }
    } else if (e.touches.length >= 2) {
      clearCanvasLongPress();
      const t0 = e.touches[0];
      const t1 = e.touches[1];
      const mx = (t0.clientX + t1.clientX) / 2;
      const my = (t0.clientY + t1.clientY) / 2;
      const dx = mx - g.lastX;
      const dy = my - g.lastY;
      g.lastX = mx;
      g.lastY = my;
      g.moved += Math.hypot(dx, dy);

      const curDist = Math.max(24, Math.hypot(t1.clientX - t0.clientX, t1.clientY - t0.clientY));
      const distDelta = Math.abs(curDist - g.pinchStartDist);
      if (g.twoFingerMode === 'none') {
        if (distDelta > 14) {
          g.twoFingerMode = 'pinch';
          // Anchor engaged distance at exact moment pinch locks in -> zero deadzone snap!
          g.pinchEngagedDist = curDist;
          g.pinchStartZoom = touchZoom;
        } else if (g.moved > 18) {
          g.twoFingerMode = 'scroll';
        }
      }

      if (g.twoFingerMode === 'pinch') {
        // Logarithmic damping (0.68 exponent): smooth, controllable zoom in AND out without sudden leaps
        const rawRatio = curDist / Math.max(24, g.pinchEngagedDist);
        const dampedRatio = Math.pow(rawRatio, 0.68);
        const nextZoom = Math.min(3.5, Math.max(1, g.pinchStartZoom * dampedRatio));
        const vpRect = viewportRef.current?.getBoundingClientRect();
        if (vpRect && pinchAnchorRef.current) {
          pinchAnchorRef.current.relX = mx - vpRect.left;
          pinchAnchorRef.current.relY = my - vpRect.top;
        }
        setTouchZoom(nextZoom);
      } else if (g.twoFingerMode === 'scroll' && (Math.abs(dx) > 2 || Math.abs(dy) > 2)) {
        sendVirtualScroll(Math.round(-dx / 8), Math.round(-dy / 6));
      }
    }
  };

  const handleCanvasTouchEnd = (e: React.TouchEvent<HTMLCanvasElement>) => {
    lastTouchTimeRef.current = performance.now();
    e.preventDefault();
    clearCanvasLongPress();
    const g = canvasTouchRef.current;
    const now = performance.now();
    const elapsed = now - g.startTime;

    if (laserMode) {
      window.setTimeout(() => setLaserDot(null), 1200);
      g.count = e.touches.length;
      return;
    }

    if (g.isDoubleTapDrag) {
      g.isDoubleTapDrag = false;
      sendVirtualDragState(false);
      g.lastTapTime = 0;
      g.count = e.touches.length;
      return;
    }

    if (g.directDragging) {
      g.directDragging = false;
      sendVirtualDragState(false);
      g.count = e.touches.length;
      return;
    }

    if (e.touches.length === 0 && !g.longPressFired) {
      if (g.count === 1 && elapsed < 260 && g.moved < 12) {
        if (touchInputMode === 'touch' && e.changedTouches[0]) {
          const pt = touchToCanvasNorm(e.changedTouches[0], e.currentTarget);
          sendVirtualClick('left', pt);
        } else {
          sendVirtualClick('left');
        }
        g.lastTapTime = now;
        if (keyboardOpen) {
          mobileKbInputRef.current?.focus({ preventScroll: true });
        }
      } else if (g.count >= 2 && elapsed < 280 && g.moved < 18) {
        sendVirtualClick('right');
        g.lastTapTime = 0;
      }
    }
    if (e.touches.length < 2) {
      g.twoFingerMode = 'none';
      pinchAnchorRef.current = null;
    }
    g.count = e.touches.length;
  };

  const toggleStickyMod = (mod: keyof StickyModifiers) => {
    setStickyMods((prev) => ({ ...prev, [mod]: !prev[mod] }));
  };

  const toggleDragLock = () => {
    setDragLocked((prev) => {
      const next = !prev;
      sendVirtualDragState(next);
      return next;
    });
  };

  const toggleMobileKeyboard = () => {
    if (keyboardOpen) {
      mobileKbInputRef.current?.blur();
      setKeyboardOpen(false);
    } else {
      // Mount synchronously inside the tap gesture so iOS Safari & Android WebView open the soft keyboard on first tap
      flushSync(() => {
        setKeyboardOpen(true);
      });
      mobileKbInputRef.current?.focus({ preventScroll: true });
    }
  };

  const sendSpecialAction = (
    action: 'ctrl_alt_del' | 'lock_screen' | 'win_key' | 'alt_tab' | 'task_manager',
    label: string
  ) => {
    if (viewOnly || !grantedCaps.input_control) return;
    sessionRef.current?.sendPayload(ChannelId.Control, {
      kind: 'special_action',
      action,
    });
    setHudMenu('none');
    flashFeedback(`Sent ${label}`);
    canvasRef.current?.focus();
  };

  const sendShortcutCombo = (
    code: string,
    key: string,
    mods: { ctrl?: boolean; alt?: boolean; shift?: boolean; meta?: boolean },
    label: string
  ) => {
    if (viewOnly || !grantedCaps.input_control) return;
    const ctrl = Boolean(mods.ctrl);
    const alt = Boolean(mods.alt);
    const shift = Boolean(mods.shift);
    const meta = Boolean(mods.meta);
    sessionRef.current?.sendPayload(ChannelId.Input, {
      kind: 'key_event',
      code,
      key,
      pressed: true,
      ctrl,
      alt,
      shift,
      meta,
    });
    window.setTimeout(() => {
      sessionRef.current?.sendPayload(ChannelId.Input, {
        kind: 'key_event',
        code,
        key,
        pressed: false,
        ctrl,
        alt,
        shift,
        meta,
      });
    }, 45);
    setHudMenu('none');
    flashFeedback(`Sent ${label}`);
    canvasRef.current?.focus();
  };

  const sendMobileQuickKey = (code: string, key: string) => {
    if (viewOnly || !grantedCaps.input_control) return;
    const mods = stickyMods;
    sessionRef.current?.sendPayload(ChannelId.Input, {
      kind: 'key_event',
      code,
      key,
      pressed: true,
      ctrl: mods.ctrl,
      alt: mods.alt,
      shift: mods.shift,
      meta: mods.meta,
    });
    sessionRef.current?.sendPayload(ChannelId.Input, {
      kind: 'key_event',
      code,
      key,
      pressed: false,
      ctrl: mods.ctrl,
      alt: mods.alt,
      shift: mods.shift,
      meta: mods.meta,
    });
    if (mods.ctrl || mods.alt || mods.shift || mods.meta) {
      setStickyMods({ ctrl: false, alt: false, shift: false, meta: false });
    }
  };

  const sendMobileText = (text: string, pressEnter = false) => {
    if (viewOnly || !grantedCaps.input_control) return;
    let mods = stickyMods;
    if (text.length > 0 && !mods.ctrl && !mods.alt && !mods.meta && !mods.shift) {
      sessionRef.current?.sendPayload(ChannelId.Input, {
        kind: 'text_input',
        text,
      });
      if (pressEnter) {
        sendMobileQuickKey('Enter', 'Enter');
      }
      return;
    }
    let consumedMods = false;
    for (const ch of text) {
      const upper = ch >= 'A' && ch <= 'Z';
      const code =
        ch === ' '
          ? 'Space'
          : /^[a-zA-Z]$/.test(ch)
            ? `Key${ch.toUpperCase()}`
            : /^[0-9]$/.test(ch)
              ? `Digit${ch}`
              : '';
      sessionRef.current?.sendPayload(ChannelId.Input, {
        kind: 'key_event',
        code,
        key: ch,
        pressed: true,
        ctrl: mods.ctrl,
        alt: mods.alt,
        shift: mods.shift || upper,
        meta: mods.meta,
      });
      sessionRef.current?.sendPayload(ChannelId.Input, {
        kind: 'key_event',
        code,
        key: ch,
        pressed: false,
        ctrl: mods.ctrl,
        alt: mods.alt,
        shift: mods.shift || upper,
        meta: mods.meta,
      });
      if (mods.ctrl || mods.alt || mods.shift || mods.meta) {
        mods = { ctrl: false, alt: false, shift: false, meta: false };
        consumedMods = true;
      }
    }
    if (consumedMods) {
      setStickyMods({ ctrl: false, alt: false, shift: false, meta: false });
    }
    if (pressEnter) {
      sendMobileQuickKey('Enter', 'Enter');
    }
  };

  const showMobileLowerBar =
    isTouchDevice && !backgroundOnly && !keyboardOpen && !mobilePadOpen && !foldMode;

  return (
    <div
      className="k-session-dark fixed inset-0 z-40 bg-[#090b0f] flex flex-col overflow-hidden select-none"
      style={
        kbViewportStyle
          ? {
              height: `${kbViewportStyle.height}px`,
              top: `${kbViewportStyle.top}px`,
              bottom: 'auto',
            }
          : undefined
      }
    >
      {/* Top Bar: Background Backstage Header OR Floating Remote Desktop Toolbar */}
      {backgroundOnly ? (
        <header className="h-12 px-4 bg-[var(--k-rail)] border-b border-[var(--k-border)] flex items-center justify-between gap-3 shrink-0 z-30">
          <div className="flex items-center gap-2.5 min-w-0">
            <div className="flex items-center gap-2 px-2 py-1 rounded-md bg-[var(--k-surface)] border border-[var(--k-border)] text-xs font-medium text-[var(--k-text)] shrink-0">
              <span
                className={`w-1.5 h-1.5 rounded-full shrink-0 ${
                  status === 'connected'
                    ? 'bg-emerald-400'
                    : status === 'error'
                      ? 'bg-red-400'
                      : 'bg-amber-400 animate-pulse'
                }`}
              />
              <span className="truncate max-w-[180px]">{device.name}</span>
            </div>
            <span className="text-[11px] font-mono px-2 py-0.5 rounded bg-[var(--k-surface-2)] border border-[var(--k-border)] text-[var(--k-text-muted)] hidden sm:inline">
              Background · 0 video
            </span>
            <span className="text-[11px] font-mono text-[var(--k-text-subtle)] tabular-nums w-[48px]">
              {status === 'connected' ? `${latencyMs} ms` : '…'}
            </span>
          </div>
          <div className="flex items-center gap-2 shrink-0">
            {onSwitchToDesktop && !isLocalComputer(device) && (
              <button
                onClick={() => {
                  onSwitchToDesktop();
                }}
                className="h-8 px-3 rounded-md k-btn-primary text-xs font-medium inline-flex items-center gap-1.5"
              >
                <Monitor className="w-3.5 h-3.5" />
                Open Remote Desktop
              </button>
            )}
            <button
              onClick={handleDisconnect}
              className="h-8 px-3 rounded-md k-btn-secondary text-xs font-medium"
            >
              Close
            </button>
          </div>
        </header>
      ) : hudCollapsed ? (
        <div className="absolute top-0 left-1/2 -translate-x-1/2 z-30">
          <button
            onClick={() => setHudCollapsed(false)}
            className="flex items-center gap-1.5 h-5 px-3 rounded-b-md k-hud-bar border-t-0 text-[var(--k-text-muted)] hover:text-white transition"
            title="Show Toolbar (Ctrl+Shift+H)"
            aria-label="Expand toolbar"
          >
            <ChevronDown className="w-3.5 h-3.5" />
            {(curtain || blockRemoteInput || dictating) && (
              <span className="w-1.5 h-1.5 rounded-full bg-amber-400" />
            )}
          </button>
        </div>
      ) : (
      <div
        className="absolute left-1/2 -translate-x-1/2 z-40 w-full max-w-[calc(100vw-16px)] flex flex-col items-center pointer-events-none"
        style={{ top: 'calc(0.5rem + env(safe-area-inset-top, 0px))' }}
      >
        <div className="pointer-events-auto max-w-full overflow-x-auto k-no-scrollbar flex items-center gap-0.5 px-1.5 h-9 rounded-lg k-hud-bar">
          {/* Device Trigger -> Opens Display, Quality & Live Stats Popover */}
          <button
            onClick={() => setHudMenu((m) => (m === 'display' ? 'none' : 'display'))}
            className={`h-7 flex items-center gap-1.5 px-2 rounded-md text-xs font-medium shrink-0 whitespace-nowrap transition ${
              hudMenu === 'display'
                ? 'bg-white/[0.11] text-white'
                : 'text-[#e5e9f0] hover:bg-white/[0.07]'
            }`}
            title="Display, Quality & Connection Stats"
          >
            <span
              className={`w-1.5 h-1.5 rounded-full shrink-0 ${
                status === 'connected'
                  ? 'bg-emerald-400 shadow-[0_0_6px_rgba(52,211,153,0.65)]'
                  : status === 'error'
                    ? 'bg-red-400'
                    : 'bg-amber-400 animate-pulse'
              }`}
            />
            <span className="max-w-[92px] sm:max-w-[160px] truncate">{device.name}</span>
            {status === 'connected' && (
              <span
                onClick={(e) => {
                  e.stopPropagation();
                  setShowTelemetry((v) => !v);
                }}
                className="hidden md:inline text-[10px] font-mono tabular-nums text-[#7b8597] hover:text-cyan-300 cursor-pointer"
                title="Click for live E2EE pipeline telemetry (Ctrl+Shift+I)"
              >
                {latencyMs !== null ? `${latencyMs}ms` : '—'}
              </span>
            )}
            <ChevronDown
              className={`w-3 h-3 text-[#7b8597] shrink-0 transition-transform duration-150 ${
                hudMenu === 'display' ? 'rotate-180 text-white' : ''
              }`}
            />
          </button>

          {/* Show quick monitor cycle ONLY when remote PC actually has 2+ displays */}
          {monitors.length > 1 && (
            <button
              onClick={() => {
                const next = monitorIdx === 999 ? 0 : (monitorIdx + 1) % monitors.length;
                applyStreamSettings(next, quality);
              }}
              className="h-7 px-2 rounded-md k-hud-btn text-[11px] font-mono tabular-nums inline-flex items-center gap-1.5 shrink-0"
              title="Switch Remote Display (Ctrl+Alt+1..4)"
            >
              <Monitor className="w-3.5 h-3.5 text-[#8f98a8]" />
              <span className="text-[#dce2ec]">
                {monitorIdx === 999 ? 'All' : `${monitorIdx + 1}/${monitors.length}`}
              </span>
            </button>
          )}

          {/* Active Privacy / Recording indicators (1-click off) */}
          {curtain && (
            <button
              onClick={togglePrivacyCurtain}
              className="h-7 w-7 rounded-md bg-amber-500/15 hover:bg-amber-500/25 text-amber-300 inline-flex items-center justify-center shrink-0 transition"
              title="Remote Screen Blanked — Click to Restore"
              aria-label="Restore remote screen"
            >
              <MonitorOff className="w-3.5 h-3.5" />
            </button>
          )}
          {blockRemoteInput && (
            <button
              onClick={toggleBlockRemoteInput}
              className="h-7 w-7 rounded-md bg-amber-500/15 hover:bg-amber-500/25 text-amber-300 inline-flex items-center justify-center shrink-0 transition"
              title="Remote Mouse & Keyboard Blocked — Click to Unlock"
              aria-label="Unlock remote input"
            >
              <MouseOff className="w-3.5 h-3.5" />
            </button>
          )}
          {recording && (
            <button
              onClick={toggleRecording}
              className="h-7 w-7 rounded-md bg-red-500/18 hover:bg-red-500/28 text-red-400 animate-pulse inline-flex items-center justify-center shrink-0 transition"
              title="Recording Active — Click to Stop"
              aria-label="Stop recording"
            >
              <Video className="w-3.5 h-3.5" />
            </button>
          )}
          {laserMode && (
            <button
              onClick={() => setLaserMode(false)}
              className="h-7 w-7 rounded-md bg-red-500/18 hover:bg-red-500/28 text-red-400 inline-flex items-center justify-center shrink-0 transition"
              title="Laser Pointer Active — Click to Exit"
              aria-label="Exit laser pointer"
            >
              <Crosshair className="w-3.5 h-3.5" />
            </button>
          )}
          {!isTouchDevice && status === 'connected' && !viewOnly && (
            <button
              onClick={() => {
                if (document.pointerLockElement === canvasRef.current) {
                  document.exitPointerLock?.();
                } else {
                  canvasRef.current?.requestPointerLock?.();
                }
              }}
              className={`h-7 w-7 rounded-md inline-flex items-center justify-center shrink-0 transition ${
                pointerLocked
                  ? 'bg-cyan-500/25 text-cyan-300'
                  : 'k-hud-btn text-[#8f98a8] hover:text-white'
              }`}
              title={
                pointerLocked
                  ? 'Relative Pointer Lock Active (Esc to release)'
                  : 'Lock Pointer (Relative Mouse for 3D / CAD / Games)'
              }
              aria-label="Toggle Pointer Lock"
            >
              <MousePointer2 className="w-3.5 h-3.5" />
            </button>
          )}
          <button
            onClick={() => setShowTelemetry((v) => !v)}
            className={`hidden sm:inline-flex h-7 w-7 rounded-md items-center justify-center shrink-0 transition ${
              showTelemetry
                ? 'bg-cyan-500/20 text-cyan-300'
                : 'k-hud-btn text-[#8f98a8] hover:text-white'
            }`}
            title="Live E2EE Pipeline Telemetry (Ctrl+Shift+I)"
            aria-label="Toggle Telemetry Overlay"
          >
            <Activity className="w-3.5 h-3.5" />
          </button>

          <div className="h-4 w-px bg-white/[0.09] mx-1 shrink-0 hidden sm:block" />

          {/* Core Controls */}
          {(isDesktopConsole || isFullscreen) && (
            <button
              onClick={minimizeDesktopWindow}
              className="hidden sm:inline-flex h-7 w-7 items-center justify-center rounded-md k-hud-btn shrink-0"
              title={
                isDesktopConsole
                  ? 'Minimize to Taskbar (Ctrl+Alt+M) — stays Fullscreen when restored'
                  : 'Return to Local Desktop'
              }
              aria-label="Minimize window"
            >
              <Minus className="w-3.5 h-3.5" />
            </button>
          )}

          <button
            onClick={toggleFullscreen}
            className={`hidden sm:inline-flex h-7 w-7 items-center justify-center rounded-md shrink-0 transition ${
              isFullscreen ? 'k-hud-btn-active' : 'k-hud-btn'
            }`}
            title={isFullscreen ? 'Exit Fullscreen (F11)' : 'Fullscreen (F11)'}
            aria-label="Toggle fullscreen"
          >
            {isFullscreen ? <Minimize2 className="w-3.5 h-3.5" /> : <Maximize2 className="w-3.5 h-3.5" />}
          </button>

          <button
            onClick={() => applyStreamSettings(monitorIdx, quality, !audioEnabled)}
            className={`h-7 w-7 inline-flex items-center justify-center rounded-md shrink-0 transition ${
              audioEnabled
                ? 'bg-emerald-500/15 text-emerald-400 hover:bg-emerald-500/22'
                : 'k-hud-btn'
            }`}
            title={audioEnabled ? 'Mute Remote Speaker Audio' : 'Play Remote Speaker Audio (playback only)'}
            aria-label="Toggle remote speaker audio"
          >
            {audioEnabled ? <Volume2 className="w-3.5 h-3.5" /> : <VolumeX className="w-3.5 h-3.5" />}
          </button>

          {/* OS Shortcuts Popover Trigger (Ctrl+Alt+Del, Alt+Tab, Win, Task Manager, etc.) */}
          {!viewOnly && grantedCaps.input_control && (
            <button
              onClick={() => setHudMenu((m) => (m === 'keys' ? 'none' : 'keys'))}
              className={`h-7 px-2 rounded-md inline-flex items-center gap-1.5 text-[11px] font-medium shrink-0 transition ${
                hudMenu === 'keys' ? 'k-hud-btn-active' : 'k-hud-btn'
              }`}
              title="Send OS Shortcuts (Ctrl+Alt+Del, Alt+Tab, Win, Task Manager…)"
              aria-label="Send OS shortcuts"
            >
              <Command className="w-3.5 h-3.5" />
              <span className="hidden sm:inline">Shortcuts</span>
            </button>
          )}

          {/* Controls & Security Dropdown (Privacy, Capture, Shortcuts) */}
          <button
            onClick={() => setHudMenu((m) => (m === 'more' ? 'none' : 'more'))}
            className={`h-7 w-7 inline-flex items-center justify-center rounded-md shrink-0 transition ${
              hudMenu === 'more' ? 'k-hud-btn-active' : 'k-hud-btn'
            }`}
            title="Privacy, Capture & Controls"
            aria-label="More controls"
          >
            <SlidersHorizontal className="w-3.5 h-3.5" />
          </button>

          {touchZoom > 1.05 && (
            <button
              onClick={() => setTouchZoom(1)}
              className="h-7 px-2 rounded-md bg-amber-500/15 hover:bg-amber-500/25 text-amber-300 text-[11px] font-mono tabular-nums shrink-0 inline-flex items-center gap-1 transition"
              title="Reset Pinch Zoom to 1x"
            >
              <RotateCcw className="w-3 h-3" />
              {touchZoom.toFixed(1)}×
            </button>
          )}

          {/* Pointer Mode & Keyboard Quick Buttons (shown in top HUD ONLY when lower thumb bar is hidden/collapsed) */}
          {isTouchDevice && !mobilePadOpen && !foldMode && (!showMobileLowerBar || lowerBarCollapsed) && (
            <>
              <button
                onClick={() => updateTouchInputMode(touchInputMode === 'mouse' ? 'touch' : 'mouse')}
                className="h-7 px-2 rounded-md k-hud-btn text-[11px] font-medium shrink-0 inline-flex items-center gap-1"
                title={
                  touchInputMode === 'mouse'
                    ? 'Mouse Mode (Trackpad Pointer) — tap to switch to Direct Touch'
                    : 'Touch Mode (Direct Tap) — tap to switch to Mouse Pointer'
                }
                aria-label="Toggle mouse or touch pointer mode"
              >
                {touchInputMode === 'mouse' ? (
                  <MousePointer2 className="w-3.5 h-3.5 text-[var(--k-accent)]" />
                ) : (
                  <Hand className="w-3.5 h-3.5 text-[var(--k-accent)]" />
                )}
                <span className="hidden sm:inline text-[#dce2ec]">
                  {touchInputMode === 'mouse' ? 'Mouse' : 'Touch'}
                </span>
              </button>

              <button
                onClick={toggleMobileKeyboard}
                className={`h-7 w-7 inline-flex items-center justify-center rounded-md shrink-0 transition ${
                  keyboardOpen
                    ? 'bg-[var(--k-accent-soft)] text-[var(--k-accent)]'
                    : 'k-hud-btn'
                }`}
                title="On-Screen Keyboard"
                aria-label="Toggle on-screen keyboard"
              >
                <Keyboard className="w-3.5 h-3.5" />
              </button>
            </>
          )}

          {/* Touch Trackpad / Fold Phone Laptop Mode Button (mobile/tablet/Fold ONLY — never shown on desktop) */}
          {isTouchDevice && (
            <button
              onClick={() => {
                if (mobilePadOpen && !foldMode) {
                  setFoldMode(true);
                  setShowSoftwareCursor(true);
                  flashFeedback('Fold / Laptop Mode ON — top screen, bottom trackpad');
                } else if (foldMode) {
                  setFoldMode(false);
                  setMobilePadOpen(false);
                  flashFeedback('Trackpad Dock hidden');
                } else {
                  setMobilePadOpen(true);
                  setShowSoftwareCursor(true);
                }
              }}
              className={`h-7 w-7 inline-flex items-center justify-center rounded-md shrink-0 transition ${
                foldMode
                  ? 'bg-emerald-500/18 text-emerald-400'
                  : mobilePadOpen
                    ? 'bg-[var(--k-accent-soft)] text-[var(--k-accent)]'
                    : 'k-hud-btn'
              }`}
              title={
                foldMode
                  ? 'Fold / Laptop Mode Active — tap to hide dock'
                  : mobilePadOpen
                    ? 'Trackpad Open — tap for Fold / Laptop Split Mode'
                    : 'Touch Trackpad & Fold Phone Mode'
              }
              aria-label="Toggle touch trackpad or foldable phone mode"
            >
              {foldMode ? <Laptop className="w-3.5 h-3.5" /> : <Smartphone className="w-3.5 h-3.5" />}
            </button>
          )}

          <button
            onClick={() => {
              setHudMenu('none');
              if (!drawerOpen && unreadChatCount > 0) {
                setDrawerTab('chat');
                setDrawerOpen(true);
              } else {
                setDrawerOpen((v) => !v);
              }
            }}
            className={`relative h-7 w-7 inline-flex items-center justify-center rounded-md shrink-0 transition ${
              drawerOpen
                ? 'bg-[var(--k-accent-soft)] text-[var(--k-accent)]'
                : 'k-hud-btn'
            }`}
            title={
              unreadChatCount > 0
                ? `${unreadChatCount} unread chat message(s)`
                : 'Info, Files, Shell, Tools & Chat'
            }
            aria-label="Toggle side panel"
          >
            <PanelRight className="w-3.5 h-3.5" />
            {unreadChatCount > 0 && (
              <span className="absolute -top-0.5 -right-0.5 min-w-[14px] h-[14px] px-1 rounded-full bg-[var(--k-accent)] text-white text-[9px] font-mono font-semibold flex items-center justify-center">
                {unreadChatCount > 9 ? '9+' : unreadChatCount}
              </span>
            )}
          </button>

          <button
            onClick={() => {
              setHudMenu('none');
              setHudCollapsed(true);
            }}
            className="h-7 w-7 inline-flex items-center justify-center rounded-md k-hud-btn shrink-0"
            title="Hide Toolbar (Ctrl+Shift+H)"
            aria-label="Hide toolbar"
          >
            <ChevronUp className="w-3.5 h-3.5" />
          </button>

          <div className="h-4 w-px bg-white/[0.09] mx-1 shrink-0" />

          <button
            onClick={handleDisconnect}
            className="h-7 px-2 sm:px-2.5 rounded-md bg-red-500/12 hover:bg-red-500/22 border border-red-500/25 text-red-400 hover:text-red-300 text-xs font-medium shrink-0 inline-flex items-center gap-1.5 transition"
            title={lockOnDisconnect ? 'Disconnect & Lock Remote PC' : 'Disconnect'}
            aria-label="Disconnect"
          >
            <Power className="w-3.5 h-3.5" />
            <span className="hidden sm:inline">Disconnect</span>
          </button>
        </div>

        {/* Popover 1: Display, Quality & Connection Stats */}
        {hudMenu === 'display' && (
          <div className="pointer-events-auto mt-1.5 w-72 max-w-[calc(100vw-16px)] max-h-[calc(100dvh-64px)] overflow-y-auto p-3 rounded-lg k-hud-popover space-y-3 text-xs">
            {/* Live Stats Strip */}
            <div className="grid grid-cols-4 divide-x divide-[var(--k-border-subtle)] py-1.5 rounded-md bg-[var(--k-bg)] border border-[var(--k-border)] text-center font-mono tabular-nums">
              <div>
                <div className="text-[9px] uppercase tracking-wider text-[var(--k-text-subtle)]">FPS</div>
                <div className="text-[var(--k-text)] font-semibold text-[11px]">{fps}</div>
              </div>
              <div>
                <div className="text-[9px] uppercase tracking-wider text-[var(--k-text-subtle)]">Ping</div>
                <div className="text-[var(--k-text)] font-semibold text-[11px]">
                  {latencyMs !== null ? `${latencyMs}ms` : '—'}
                </div>
              </div>
              <div>
                <div className="text-[9px] uppercase tracking-wider text-[var(--k-text-subtle)]">Rate</div>
                <div className="text-[var(--k-text)] font-semibold text-[11px]">
                  {bitrateKbps >= 1000 ? `${(bitrateKbps / 1000).toFixed(1)}M` : `${bitrateKbps}k`}
                </div>
              </div>
              <div>
                <div className="text-[9px] uppercase tracking-wider text-[var(--k-text-subtle)]">Codec</div>
                <div className="text-emerald-400 font-semibold text-[11px]">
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
                <div className="flex items-center justify-between text-[11px] text-[var(--k-text-muted)]">
                  <span className="font-medium">Display</span>
                  <span className="font-mono text-[10px] text-[var(--k-text-subtle)] tabular-nums">
                    {frameSize.w}×{frameSize.h}
                  </span>
                </div>
                <select
                  value={monitorIdx}
                  onChange={(e) => applyStreamSettings(Number(e.target.value), quality)}
                  className="w-full k-input rounded-md px-2.5 py-1.5 text-xs"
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
                      className="py-1.5 px-2 rounded-md k-btn-secondary text-[11px] font-medium inline-flex items-center justify-center gap-1.5"
                    >
                      <Columns2 className="w-3.5 h-3.5 text-[var(--k-accent)]" />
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
                    className={`${monitors.length > 1 ? '' : 'col-span-2'} py-1.5 px-2 rounded-md k-btn-secondary text-[11px] font-medium inline-flex items-center justify-center gap-1.5`}
                  >
                    <ExternalLink className="w-3.5 h-3.5 text-[var(--k-text-muted)]" />
                    Pop Out Window
                  </button>
                </div>
              </div>
            )}

            {/* Stream Quality & Fit / 1:1 */}
            <div className="space-y-1.5">
              <span className="text-[11px] font-medium text-[var(--k-text-muted)] block">Quality &amp; Scaling</span>
              <select
                value={quality}
                onChange={(e) => applyStreamSettings(monitorIdx, e.target.value as QualityKey)}
                className="w-full k-input rounded-md px-2.5 py-1.5 text-xs"
              >
                {Object.entries(QUALITY_PRESETS).map(([k, v]) => (
                  <option key={k} value={k}>
                    {v.label}
                  </option>
                ))}
              </select>
              <div className="grid grid-cols-4 p-0.5 rounded-md bg-[var(--k-bg)] border border-[var(--k-border)] text-[11px]">
                <button
                  onClick={() => {
                    setPixelMode('fit');
                    applyStreamSettings(monitorIdx, quality, audioEnabled, matchLocalRes, 'fit');
                  }}
                  className={`py-1 rounded font-medium transition ${
                    pixelMode === 'fit'
                      ? 'bg-[var(--k-surface-2)] text-white'
                      : 'text-[var(--k-text-muted)] hover:text-[var(--k-text)]'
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
                  className={`py-1 rounded font-medium transition ${
                    pixelMode === 'fill'
                      ? 'bg-[var(--k-surface-2)] text-white'
                      : 'text-[var(--k-text-muted)] hover:text-[var(--k-text)]'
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
                  className={`py-1 rounded font-medium transition ${
                    pixelMode === 'pan'
                      ? 'bg-[var(--k-surface-2)] text-white'
                      : 'text-[var(--k-text-muted)] hover:text-[var(--k-text)]'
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
                  className={`py-1 rounded font-medium transition ${
                    pixelMode === 'scroll'
                      ? 'bg-[var(--k-surface-2)] text-white'
                      : 'text-[var(--k-text-muted)] hover:text-[var(--k-text)]'
                  }`}
                  title="Full 1:1 native pixels with manual scrollbars"
                >
                  1:1
                </button>
              </div>
              {(pixelMode === 'fit' || pixelMode === 'fill') && (
                <button
                  type="button"
                  role="switch"
                  aria-checked={matchLocalRes}
                  onClick={() => applyStreamSettings(monitorIdx, quality, audioEnabled, !matchLocalRes)}
                  className="w-full px-2 py-1.5 rounded-md k-hud-row flex items-center justify-between text-[11px]"
                  title="Downscale larger remote screens to your window resolution to save bandwidth"
                >
                  <span>Match My Window Size</span>
                  <span className="k-switch k-switch-sm" data-checked={matchLocalRes ? 'true' : 'false'}>
                    <span className="k-switch-thumb" />
                  </span>
                </button>
              )}
              {grantedCaps.input_control && !viewOnly && monitorIdx !== 999 && (
                <div className="space-y-1.5 pt-2 border-t border-[var(--k-border-subtle)]">
                  <span className="text-[11px] font-medium text-[var(--k-text-muted)] block">Remote Resolution</span>
                  <div className="grid grid-cols-2 gap-1 text-[11px] font-mono tabular-nums">
                    {[
                      { label: 'Fix 1080p', w: 0, h: 0 },
                      { label: '1920×1080', w: 1920, h: 1080 },
                      { label: '2560×1440', w: 2560, h: 1440 },
                      { label: '1600×900', w: 1600, h: 900 },
                    ].map((preset) => (
                      <button
                        key={preset.label}
                        type="button"
                        onClick={() => {
                          sessionRef.current?.sendPayload(ChannelId.Plugin, {
                            kind: 'plugin_message',
                            plugin_id: 'system-inspector',
                            action: 'set_resolution',
                            payload_json: JSON.stringify({
                              monitor_id: monitorIdx,
                              width: preset.w,
                              height: preset.h,
                            }),
                          });
                          flashFeedback(
                            preset.w === 0
                              ? 'Fixing headless display to 1080p…'
                              : `Setting remote display to ${preset.label}…`
                          );
                        }}
                        className="py-1 px-2 rounded-md k-btn-secondary text-[var(--k-text-muted)] hover:text-white"
                        title={
                          preset.w === 0
                            ? 'Activate virtual monitor / upgrade headless 640×480 fallback to 1920×1080'
                            : `Switch remote display to ${preset.label}`
                        }
                      >
                        {preset.label}
                      </button>
                    ))}
                  </div>
                </div>
              )}
            </div>

            {/* Mobile Pointer Mode, Speed & Foldable Laptop Split (mobile/tablet/Fold ONLY) */}
            {isTouchDevice && (
              <div className="space-y-1.5 pt-2 border-t border-[var(--k-border)]">
                <div className="flex items-center justify-between text-[11px] text-[var(--k-text-muted)]">
                  <span className="font-medium">Pointer &amp; Foldable Mode</span>
                  <span className="font-mono text-[10px] text-[var(--k-text-subtle)] tabular-nums">
                    {pointerSpeed.toFixed(2)}×
                  </span>
                </div>
                <div className="grid grid-cols-2 p-0.5 rounded-md bg-[var(--k-bg)] border border-[var(--k-border)] text-[11px]">
                  <button
                    type="button"
                    onClick={() => updateTouchInputMode('mouse')}
                    className={`py-1 rounded font-medium inline-flex items-center justify-center gap-1 transition ${
                      touchInputMode === 'mouse'
                        ? 'bg-[var(--k-surface-2)] text-white'
                        : 'text-[var(--k-text-muted)] hover:text-[var(--k-text)]'
                    }`}
                  >
                    <MousePointer2 className="w-3 h-3" />
                    Mouse
                  </button>
                  <button
                    type="button"
                    onClick={() => updateTouchInputMode('touch')}
                    className={`py-1 rounded font-medium inline-flex items-center justify-center gap-1 transition ${
                      touchInputMode === 'touch'
                        ? 'bg-[var(--k-surface-2)] text-white'
                        : 'text-[var(--k-text-muted)] hover:text-[var(--k-text)]'
                    }`}
                  >
                    <Hand className="w-3 h-3" />
                    Touch
                  </button>
                </div>
                <input
                  type="range"
                  min={0.3}
                  max={2.0}
                  step={0.05}
                  value={pointerSpeed}
                  onChange={(e) => updatePointerSpeed(Number(e.target.value))}
                  aria-label="Touch pointer speed"
                  className="w-full accent-[var(--k-accent)] h-1.5"
                />
                <button
                  type="button"
                  role="switch"
                  aria-checked={foldMode}
                  onClick={toggleFoldMode}
                  className="w-full px-2 py-1.5 rounded-md k-hud-row flex items-center justify-between text-[11px]"
                  title="Splits top half for remote screen and bottom half for a full laptop trackpad (ideal for Galaxy Z Fold / Pixel Fold)"
                >
                  <span className="inline-flex items-center gap-1.5">
                    <Laptop className={`w-3.5 h-3.5 ${foldMode ? 'text-emerald-400' : 'text-[var(--k-text-muted)]'}`} />
                    Fold / Laptop Split
                  </span>
                  <span className="k-switch k-switch-sm" data-checked={foldMode ? 'true' : 'false'}>
                    <span className="k-switch-thumb" />
                  </span>
                </button>
                <button
                  type="button"
                  role="switch"
                  aria-checked={showScrollWheel}
                  onClick={toggleScrollWheel}
                  className="w-full px-2 py-1.5 rounded-md k-hud-row flex items-center justify-between text-[11px]"
                  title="Translucent right-edge mouse scroll wheel with up/down arrows"
                >
                  <span className="inline-flex items-center gap-1.5">
                    <ScrollText className={`w-3.5 h-3.5 ${showScrollWheel ? 'text-[var(--k-accent)]' : 'text-[var(--k-text-muted)]'}`} />
                    Right-Edge Scroll Wheel
                  </span>
                  <span className="k-switch k-switch-sm" data-checked={showScrollWheel ? 'true' : 'false'}>
                    <span className="k-switch-thumb" />
                  </span>
                </button>
              </div>
            )}

            {/* Quick Switch Computer (1-click jump to another online PC without returning to Dashboard) */}
            {otherOnlineDevices.length > 0 && onSwitchDevice && (
              <div className="space-y-1.5 pt-2 border-t border-[var(--k-border)]">
                <div className="flex items-center gap-1.5 text-[11px] font-medium text-[var(--k-text-muted)]">
                  <ArrowLeftRight className="w-3 h-3 text-[var(--k-text-subtle)]" />
                  <span>Switch Computer</span>
                </div>
                <div className="space-y-0.5 max-h-28 overflow-y-auto">
                  {otherOnlineDevices.map((d) => {
                    const selfHost = isLocalComputer(d);
                    return (
                      <button
                        key={d.device_id}
                        type="button"
                        disabled={selfHost}
                        title={
                          selfHost
                            ? 'This computer — disabled to prevent screen mirror loops'
                            : `Switch to ${d.name}`
                        }
                        onClick={() => {
                          if (selfHost) return;
                          setHudMenu('none');
                          onSwitchDevice(d);
                        }}
                        className={`w-full px-2 py-1.5 rounded-md flex items-center justify-between text-[11px] transition ${
                          selfHost
                            ? 'text-[var(--k-text-subtle)] opacity-60 cursor-not-allowed'
                            : 'k-hud-row'
                        }`}
                      >
                        <span className="inline-flex items-center gap-1.5 truncate">
                          <span className="w-1.5 h-1.5 rounded-full bg-emerald-400 shrink-0" />
                          <span className="truncate">{d.name}</span>
                        </span>
                        <span className="text-[10px] text-[var(--k-text-subtle)] shrink-0">
                          {selfHost
                            ? 'This PC'
                            : d.os === 'macos'
                              ? 'macOS'
                              : d.os === 'windows'
                                ? 'Windows'
                                : d.os === 'linux'
                                  ? 'Linux'
                                  : d.os}
                        </span>
                      </button>
                    );
                  })}
                </div>
              </div>
            )}
            {onReturnToFleet && (
              <div className="pt-2 border-t border-[var(--k-border)]">
                <button
                  type="button"
                  onClick={() => {
                    setHudMenu('none');
                    onReturnToFleet();
                  }}
                  className="w-full px-2 py-1.5 rounded-md k-hud-row flex items-center justify-between text-[11px]"
                  title="Return to Fleet Dashboard while keeping this remote session connected in the background"
                >
                  <span className="inline-flex items-center gap-1.5 text-[var(--k-text)]">
                    <ArrowLeftRight className="w-3.5 h-3.5 text-[var(--k-accent)]" />
                    Back to Fleet
                  </span>
                  <span className="text-[10px] text-emerald-400 font-medium">Keep Live</span>
                </button>
              </div>
            )}
          </div>
        )}

        {/* Popover 2: OS Shortcuts & Hotkeys (Ctrl+Alt+Del, Alt+Tab, Win, etc.) */}
        {hudMenu === 'keys' && !viewOnly && grantedCaps.input_control && (() => {
          const isRemoteMac = device.os === 'macos';
          return (
            <div className="pointer-events-auto mt-1.5 w-72 max-w-[calc(100vw-16px)] max-h-[calc(100dvh-64px)] overflow-y-auto p-2 rounded-lg k-hud-popover space-y-2 text-xs">
              <div className="flex items-center justify-between px-1">
                <span className="text-[10px] font-medium uppercase tracking-[0.08em] text-[var(--k-text-subtle)]">
                  {isRemoteMac ? 'macOS Shortcuts' : 'System Shortcuts'}
                </span>
                <span className="text-[10px] text-[var(--k-text-subtle)]">1-click send</span>
              </div>

              {/* Hero Action: Ctrl+Alt+Del / Force Quit */}
              <button
                type="button"
                onClick={() =>
                  sendSpecialAction(
                    'ctrl_alt_del',
                    isRemoteMac ? 'Force Quit (⌘⌥Esc)' : 'Ctrl+Alt+Del'
                  )
                }
                className="w-full px-2.5 py-2 rounded-md bg-[var(--k-accent-soft)] hover:bg-[var(--k-accent)]/25 border border-[var(--k-accent-border)] text-[var(--k-text)] flex items-center justify-between transition group"
              >
                <span className="inline-flex items-center gap-2 font-semibold text-xs">
                  <ShieldCheck className="w-3.5 h-3.5 text-[var(--k-accent)]" />
                  {isRemoteMac ? 'Force Quit Apps' : 'Ctrl + Alt + Del'}
                </span>
                <kbd className="px-1.5 py-0.5 rounded bg-black/35 border border-white/10 text-[10px] font-mono text-[var(--k-accent)]">
                  {isRemoteMac ? '⌘⌥Esc' : 'SAS'}
                </kbd>
              </button>

              {/* Essential OS Combos Grid */}
              <div className="grid grid-cols-2 gap-1">
                <button
                  type="button"
                  onClick={() =>
                    sendSpecialAction('win_key', isRemoteMac ? 'Spotlight (⌘Space)' : 'Start / Win')
                  }
                  className="px-2 py-1.5 rounded-md k-hud-row flex items-center justify-between gap-1 text-[11px]"
                >
                  <span className="truncate">{isRemoteMac ? 'Spotlight' : 'Start Menu'}</span>
                  <kbd className="text-[9px] font-mono text-[var(--k-text-subtle)] shrink-0">
                    {isRemoteMac ? '⌘␣' : 'Win'}
                  </kbd>
                </button>

                <button
                  type="button"
                  onClick={() =>
                    sendSpecialAction('alt_tab', isRemoteMac ? 'Switch App (⌘Tab)' : 'Alt+Tab')
                  }
                  className="px-2 py-1.5 rounded-md k-hud-row flex items-center justify-between gap-1 text-[11px]"
                >
                  <span className="truncate">Switch App</span>
                  <kbd className="text-[9px] font-mono text-[var(--k-text-subtle)] shrink-0">
                    {isRemoteMac ? '⌘Tab' : 'Alt+Tab'}
                  </kbd>
                </button>

                <button
                  type="button"
                  onClick={() =>
                    sendSpecialAction(
                      'task_manager',
                      isRemoteMac ? 'Force Quit (⌘⌥Esc)' : 'Task Manager'
                    )
                  }
                  className="px-2 py-1.5 rounded-md k-hud-row flex items-center justify-between gap-1 text-[11px]"
                >
                  <span className="truncate">{isRemoteMac ? 'Force Quit' : 'Task Mgr'}</span>
                  <kbd className="text-[9px] font-mono text-[var(--k-text-subtle)] shrink-0">
                    {isRemoteMac ? '⌘⌥⎋' : '⌃⇧⎋'}
                  </kbd>
                </button>

                <button
                  type="button"
                  onClick={() => sendSpecialAction('lock_screen', 'Lock Screen')}
                  className="px-2 py-1.5 rounded-md k-hud-row flex items-center justify-between gap-1 text-[11px]"
                >
                  <span className="truncate">Lock PC</span>
                  <kbd className="text-[9px] font-mono text-[var(--k-text-subtle)] shrink-0">
                    {isRemoteMac ? '⌃⌘Q' : 'Win+L'}
                  </kbd>
                </button>

                <button
                  type="button"
                  onClick={() =>
                    isRemoteMac
                      ? sendShortcutCombo('KeyQ', 'q', { meta: true }, 'Quit App (⌘Q)')
                      : sendShortcutCombo('F4', 'F4', { alt: true }, 'Close Window (Alt+F4)')
                  }
                  className="px-2 py-1.5 rounded-md k-hud-row flex items-center justify-between gap-1 text-[11px]"
                >
                  <span className="truncate">{isRemoteMac ? 'Quit App' : 'Close App'}</span>
                  <kbd className="text-[9px] font-mono text-[var(--k-text-subtle)] shrink-0">
                    {isRemoteMac ? '⌘Q' : 'Alt+F4'}
                  </kbd>
                </button>

                <button
                  type="button"
                  onClick={() =>
                    isRemoteMac
                      ? sendShortcutCombo('F3', 'F3', { meta: true }, 'Show Desktop (⌘F3)')
                      : sendShortcutCombo('KeyD', 'd', { meta: true }, 'Show Desktop (Win+D)')
                  }
                  className="px-2 py-1.5 rounded-md k-hud-row flex items-center justify-between gap-1 text-[11px]"
                >
                  <span className="truncate">Desktop</span>
                  <kbd className="text-[9px] font-mono text-[var(--k-text-subtle)] shrink-0">
                    {isRemoteMac ? '⌘F3' : 'Win+D'}
                  </kbd>
                </button>

                <button
                  type="button"
                  onClick={() =>
                    isRemoteMac
                      ? sendShortcutCombo('ArrowUp', 'ArrowUp', { ctrl: true }, 'Mission Control')
                      : sendShortcutCombo('KeyR', 'r', { meta: true }, 'Run Dialog (Win+R)')
                  }
                  className="px-2 py-1.5 rounded-md k-hud-row flex items-center justify-between gap-1 text-[11px]"
                >
                  <span className="truncate">{isRemoteMac ? 'Mission Ctrl' : 'Run Dialog'}</span>
                  <kbd className="text-[9px] font-mono text-[var(--k-text-subtle)] shrink-0">
                    {isRemoteMac ? '⌃↑' : 'Win+R'}
                  </kbd>
                </button>

                <button
                  type="button"
                  onClick={() =>
                    isRemoteMac
                      ? sendShortcutCombo('Digit4', '4', { meta: true, shift: true }, 'Screenshot (⌘⇧4)')
                      : sendShortcutCombo('PrintScreen', 'PrintScreen', {}, 'Print Screen')
                  }
                  className="px-2 py-1.5 rounded-md k-hud-row flex items-center justify-between gap-1 text-[11px]"
                >
                  <span className="truncate">Screenshot</span>
                  <kbd className="text-[9px] font-mono text-[var(--k-text-subtle)] shrink-0">
                    {isRemoteMac ? '⌘⇧4' : 'PrtSc'}
                  </kbd>
                </button>
              </div>

              {/* Single-key quick chips for browser-intercepted keys */}
              <div className="pt-1.5 border-t border-[var(--k-border)] flex items-center gap-1">
                {(
                  [
                    ['Escape', 'Escape', 'Esc'],
                    ['Tab', 'Tab', 'Tab'],
                    ['F5', 'F5', 'F5'],
                    ['F11', 'F11', 'F11'],
                    ['Delete', 'Delete', 'Del'],
                  ] as const
                ).map(([code, key, label]) => (
                  <button
                    key={code}
                    type="button"
                    onClick={() => sendShortcutCombo(code, key, {}, label)}
                    className="flex-1 py-1 rounded bg-white/[0.04] hover:bg-white/[0.1] border border-white/[0.07] text-[10px] font-mono text-[var(--k-text-muted)] hover:text-white transition"
                  >
                    {label}
                  </button>
                ))}
              </div>

              {/* Fullscreen OS Key Pass-Through Switch */}
              <div className="pt-1.5 border-t border-[var(--k-border)]">
                <button
                  type="button"
                  role="switch"
                  aria-checked={grabSystemKeys}
                  onClick={toggleGrabSystemKeys}
                  className="w-full px-2 py-1.5 rounded-md k-hud-row flex items-center justify-between text-[11px]"
                  title="Send Alt+Tab & Win keys directly to the remote PC while in Fullscreen"
                >
                  <span className="inline-flex items-center gap-1.5">
                    <Command
                      className={`w-3.5 h-3.5 ${
                        grabSystemKeys ? 'text-[var(--k-accent)]' : 'text-[var(--k-text-muted)]'
                      }`}
                    />
                    Grab System Keys
                  </span>
                  <span
                    className="k-switch k-switch-sm"
                    data-checked={grabSystemKeys ? 'true' : 'false'}
                  >
                    <span className="k-switch-thumb" />
                  </span>
                </button>
              </div>
            </div>
          );
        })()}

        {/* Popover 3: Privacy, Capture & Session Controls */}
        {hudMenu === 'more' && (
          <div className="pointer-events-auto mt-1.5 w-64 max-w-[calc(100vw-16px)] max-h-[calc(100dvh-64px)] overflow-y-auto p-1.5 rounded-lg k-hud-popover space-y-0.5 text-xs">
            <div className="px-2 pt-1 pb-0.5 text-[10px] font-medium uppercase tracking-[0.08em] text-[var(--k-text-subtle)]">
              Privacy &amp; Security
            </div>
            {grantedCaps.privacy_curtain && (
              <>
                <button
                  type="button"
                  role="switch"
                  aria-checked={curtain}
                  onClick={togglePrivacyCurtain}
                  className="w-full px-2 py-1.5 rounded-md k-hud-row flex items-center justify-between"
                >
                  <span className="inline-flex items-center gap-2">
                    <MonitorOff className={`w-3.5 h-3.5 ${curtain ? 'text-amber-400' : 'text-[var(--k-text-muted)]'}`} />
                    Blank Remote Screen
                  </span>
                  <span className="k-switch k-switch-sm" data-checked={curtain ? 'true' : 'false'}>
                    <span className="k-switch-thumb" />
                  </span>
                </button>

                <button
                  type="button"
                  role="switch"
                  aria-checked={blockRemoteInput}
                  onClick={toggleBlockRemoteInput}
                  className="w-full px-2 py-1.5 rounded-md k-hud-row flex items-center justify-between"
                >
                  <span className="inline-flex items-center gap-2">
                    <MouseOff className={`w-3.5 h-3.5 ${blockRemoteInput ? 'text-amber-400' : 'text-[var(--k-text-muted)]'}`} />
                    Block Remote Input
                  </span>
                  <span className="k-switch k-switch-sm" data-checked={blockRemoteInput ? 'true' : 'false'}>
                    <span className="k-switch-thumb" />
                  </span>
                </button>
              </>
            )}

            <button
              type="button"
              role="switch"
              aria-checked={lockOnDisconnect}
              onClick={() => setLockOnDisconnect((v) => !v)}
              className="w-full px-2 py-1.5 rounded-md k-hud-row flex items-center justify-between"
            >
              <span className="inline-flex items-center gap-2">
                <Lock className={`w-3.5 h-3.5 ${lockOnDisconnect ? 'text-emerald-400' : 'text-[var(--k-text-muted)]'}`} />
                Lock on Disconnect
              </span>
              <span className="k-switch k-switch-sm" data-checked={lockOnDisconnect ? 'true' : 'false'}>
                <span className="k-switch-thumb" />
              </span>
            </button>

            <button
              type="button"
              disabled={savingPrivacyDefault}
              onClick={() => void savePrivacyAsDeviceDefault()}
              className="w-full mt-0.5 px-2 py-1.5 rounded-md bg-amber-500/10 hover:bg-amber-500/18 border border-amber-500/20 flex items-center justify-center gap-1.5 text-[11px] font-medium text-amber-300 transition disabled:opacity-50"
              title="Automatically apply these Privacy settings every time you connect to this PC"
            >
              <ShieldCheck className="w-3.5 h-3.5 text-amber-400" />
              {savingPrivacyDefault ? 'Saving…' : 'Save as Host Privacy Default'}
            </button>

            <div className="h-px bg-[var(--k-border)] my-1.5" />

            <div className="px-2 pb-0.5 text-[10px] font-medium uppercase tracking-[0.08em] text-[var(--k-text-subtle)]">
              Input &amp; Capture
            </div>

            <button
              type="button"
              role="switch"
              aria-checked={dictating}
              onClick={() => {
                setHudMenu('none');
                toggleVoiceDictation();
              }}
              className="w-full px-2 py-1.5 rounded-md k-hud-row flex items-center justify-between"
              title="Uses local microphone for browser speech-to-text typing onto remote PC"
            >
              <span className="inline-flex items-center gap-2">
                {dictating ? (
                  <Mic className="w-3.5 h-3.5 text-red-400 animate-pulse" />
                ) : (
                  <MicOff className="w-3.5 h-3.5 text-[var(--k-text-muted)]" />
                )}
                Voice Dictation
              </span>
              <span className="k-switch k-switch-sm" data-checked={dictating ? 'true' : 'false'}>
                <span className="k-switch-thumb" />
              </span>
            </button>

            <button
              type="button"
              role="switch"
              aria-checked={grabSystemKeys}
              onClick={toggleGrabSystemKeys}
              className="w-full px-2 py-1.5 rounded-md k-hud-row flex items-center justify-between"
              title="Send Alt+Tab, Win, Win+E, Win+D straight to remote PC in Fullscreen"
            >
              <span className="inline-flex items-center gap-2">
                <Command className={`w-3.5 h-3.5 ${grabSystemKeys ? 'text-[var(--k-accent)]' : 'text-[var(--k-text-muted)]'}`} />
                Grab Alt+Tab / Win
              </span>
              <span className="k-switch k-switch-sm" data-checked={grabSystemKeys ? 'true' : 'false'}>
                <span className="k-switch-thumb" />
              </span>
            </button>

            <button
              type="button"
              role="switch"
              aria-checked={laserMode}
              onClick={() => {
                setHudMenu('none');
                setLaserMode((v) => !v);
              }}
              className="w-full px-2 py-1.5 rounded-md k-hud-row flex items-center justify-between"
            >
              <span className="inline-flex items-center gap-2">
                <Crosshair className={`w-3.5 h-3.5 ${laserMode ? 'text-red-400' : 'text-[var(--k-text-muted)]'}`} />
                Laser Pointer
              </span>
              <span className="k-switch k-switch-sm" data-checked={laserMode ? 'true' : 'false'}>
                <span className="k-switch-thumb" />
              </span>
            </button>

            <button
              type="button"
              role="switch"
              aria-checked={recording}
              onClick={() => {
                setHudMenu('none');
                toggleRecording();
              }}
              className="w-full px-2 py-1.5 rounded-md k-hud-row flex items-center justify-between"
            >
              <span className="inline-flex items-center gap-2">
                <Video className={`w-3.5 h-3.5 ${recording ? 'text-red-400' : 'text-[var(--k-text-muted)]'}`} />
                Record Session
              </span>
              <span className="k-switch k-switch-sm" data-checked={recording ? 'true' : 'false'}>
                <span className="k-switch-thumb" />
              </span>
            </button>

            <div className="h-px bg-[var(--k-border)] my-1.5" />

            <button
              type="button"
              onClick={() => {
                setHudMenu('none');
                handleTakeScreenshot();
              }}
              className="w-full px-2 py-1.5 rounded-md k-hud-row flex items-center gap-2"
            >
              <Camera className="w-3.5 h-3.5 text-[var(--k-text-muted)]" />
              Save Screenshot (PNG)
            </button>

            <button
              type="button"
              onClick={() => {
                setHudMenu('none');
                setShowShortcuts(true);
              }}
              className="w-full px-2 py-1.5 rounded-md k-hud-row flex items-center gap-2"
            >
              <Keyboard className="w-3.5 h-3.5 text-[var(--k-text-muted)]" />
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
          <div className="absolute top-14 left-1/2 -translate-x-1/2 z-30 flex items-center gap-2.5 px-3.5 py-2 rounded-lg bg-[#241b0f]/95 border border-amber-500/40 text-amber-100 text-xs shadow-xl max-w-xl">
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
        <div className="absolute top-14 left-1/2 -translate-x-1/2 z-30 pointer-events-none px-3 py-1.5 rounded-lg k-hud-popover border-emerald-500/30 text-emerald-300 text-xs flex items-center gap-1.5">
          <span className="w-1.5 h-1.5 rounded-full bg-emerald-400 shrink-0" />
          {actionFeedback}
        </div>
      )}
      {!backgroundOnly && pendingRemoteClip && (
        <div className="absolute top-24 left-1/2 -translate-x-1/2 z-30 flex items-center gap-2.5 px-3 py-2 rounded-lg k-hud-popover text-xs text-[var(--k-text)]">
          <Clipboard className="w-3.5 h-3.5 text-[var(--k-accent)] shrink-0" />
          <span>
            {pendingRemoteClip.kind === 'image'
              ? 'Remote image ready to copy'
              : 'Remote text ready to copy'}
          </span>
          <button
            type="button"
            onClick={() => void flushPendingRemoteClipboard()}
            className="px-2.5 py-1 rounded-md k-btn-primary font-medium text-[11px]"
          >
            Copy Now
          </button>
          <button
            type="button"
            onClick={() => setPendingRemoteClip(null)}
            className="text-[var(--k-text-muted)] hover:text-white"
            aria-label="Dismiss clipboard prompt"
          >
            <X className="w-3.5 h-3.5" />
          </button>
        </div>
      )}
      {!backgroundOnly && remoteOfferedFiles && (
        <div className="absolute bottom-5 right-5 z-30 flex items-center gap-2.5 px-3.5 py-2.5 rounded-lg k-hud-popover text-xs text-[var(--k-text)] max-w-md">
          <Download className="w-4 h-4 text-[var(--k-accent)] shrink-0" />
          <div className="min-w-0">
            <div className="font-medium truncate">
              {remoteOfferedFiles.files.length === 1
                ? remoteOfferedFiles.files[0].name
                : `${remoteOfferedFiles.files.length} copied files`}
            </div>
            <div className="text-[10px] text-[var(--k-text-muted)] font-mono tabular-nums">
              Copied on {device.name} · {formatBytes(remoteOfferedFiles.totalBytes)}
            </div>
          </div>
          {hasNativeDesktopClipboard() && (
            <button
              type="button"
              onClick={() => {
                const offer = remoteOfferedFiles;
                setRemoteOfferedFiles(null);
                startNativeClipboardBatchDownload(offer.batchId, offer.files, offer.totalBytes);
              }}
              className="px-2.5 py-1 rounded-md k-btn-primary font-medium text-[11px] shrink-0"
            >
              Copy
            </button>
          )}
          <button
            type="button"
            onClick={() => triggerOfferedFilesDownload(remoteOfferedFiles)}
            className="px-2.5 py-1 rounded-md k-btn-secondary font-medium text-[11px] shrink-0"
          >
            Download
          </button>
          <button
            type="button"
            onClick={() => setRemoteOfferedFiles(null)}
            className="text-[var(--k-text-muted)] hover:text-white shrink-0"
            aria-label="Dismiss remote files"
          >
            <X className="w-3.5 h-3.5" />
          </button>
        </div>
      )}
      {!backgroundOnly && dictating && (
        <div className="absolute bottom-4 left-1/2 -translate-x-1/2 z-30 flex items-center gap-2 px-3 py-1.5 rounded-lg k-hud-popover border-red-500/35 text-xs text-[var(--k-text)] max-w-md">
          <Mic className="w-3.5 h-3.5 text-red-400 animate-pulse shrink-0" />
          <span className="truncate">{dictationPreview || 'Listening — speak to type on remote PC…'}</span>
          <button
            onClick={toggleVoiceDictation}
            className="text-[var(--k-text-muted)] hover:text-white shrink-0"
            aria-label="Stop dictation"
          >
            <X className="w-3.5 h-3.5" />
          </button>
        </div>
      )}

      {/* Main Content Area: Remote Desktop Canvas + Collapsible Side Drawer (or Full-Width Backstage) */}
      <div className="flex-1 flex min-h-0 relative">
        {!backgroundOnly && (
        <div
          ref={viewportRef}
          onMouseMove={handleViewportMouseMove}
          onDragOver={(e) => {
            if (!grantedCaps.file_transfer || status !== 'connected') return;
            if (Array.from(e.dataTransfer.types).includes('Files')) {
              e.preventDefault();
              e.dataTransfer.dropEffect = 'copy';
              setCanvasFileDragActive(true);
            }
          }}
          onDragLeave={(e) => {
            if (!e.currentTarget.contains(e.relatedTarget as Node | null)) {
              setCanvasFileDragActive(false);
            }
          }}
          onDrop={(e) => {
            setCanvasFileDragActive(false);
            if (!grantedCaps.file_transfer || status !== 'connected') return;
            e.preventDefault();
            const { files: droppedFiles, skippedDirs } = extractDroppedFiles(e.dataTransfer);
            let dropPt: { x: number; y: number } | null = null;
            const canvas = canvasRef.current;
            if (canvas) {
              const rect = canvas.getBoundingClientRect();
              if (rect.width > 0 && rect.height > 0) {
                dropPt = {
                  x: Math.min(1, Math.max(0, (e.clientX - rect.left) / rect.width)),
                  y: Math.min(1, Math.max(0, (e.clientY - rect.top) / rect.height)),
                };
              }
            }
            void handleCanvasDropFiles(droppedFiles, skippedDirs, dropPt);
          }}
          className={`flex-1 flex bg-[#090b0f] relative p-0 ${
            displayDims.overflows
              ? 'items-start justify-start overflow-auto'
              : 'items-center justify-center overflow-hidden'
          }`}
        >
          {canvasFileDragActive && (
            <div className="pointer-events-none absolute inset-4 z-30 rounded-lg border-2 border-dashed border-[var(--k-accent)] bg-[#0c0e13]/88 flex flex-col items-center justify-center gap-2 text-center shadow-2xl">
              <Upload className="w-7 h-7 text-[var(--k-accent)]" />
              <div className="text-sm font-semibold text-white">
                {grantedCaps.clipboard && grantedCaps.input_control && !viewOnly
                  ? `Drop files into ${device.name}'s open folder or window`
                  : `Drop files to send to ${device.name}'s Desktop`}
              </div>
              <div className="text-xs text-[var(--k-text-muted)]">
                End-to-end encrypted (BLAKE3 verified)
              </div>
            </div>
          )}
          {status === 'connecting' && !hasConnectedOnceRef.current && (
            <div className="text-center space-y-3 z-20">
              <div className="w-8 h-8 border-2 border-[var(--k-accent)] border-t-transparent rounded-full animate-spin mx-auto" />
              <div className="text-sm font-medium text-white">
                Negotiating E2EE Handshake…
              </div>
              <div className="text-xs text-[var(--k-text-muted)]">
                Verifying host key fingerprint (X25519 + Ed25519)
              </div>
            </div>
          )}

          {(status === 'reconnecting' || (status === 'connecting' && hasConnectedOnceRef.current)) && (
            <div className="absolute inset-0 z-20 flex items-center justify-center bg-[#090b0f]/80 p-4">
              <div className="max-w-md w-full p-6 rounded-lg k-modal text-center space-y-3">
                <div className="w-7 h-7 border-2 border-[var(--k-accent)] border-t-transparent rounded-full animate-spin mx-auto" />
                <div className="text-sm font-semibold text-white">
                  {status === 'connecting'
                    ? `Reconnecting to ${device.name}…`
                    : `Waiting for ${device.name} to come back online…`}
                </div>
                <div className="text-xs text-[var(--k-text-muted)] space-y-1">
                  <div>{errorMsg || 'Connection interrupted'}</div>
                  <div className="font-mono text-[var(--k-accent)] tabular-nums">
                    {status === 'connecting'
                      ? `Attempt ${Math.max(1, reconnectAttempt)}/60 — connecting…`
                      : `Retrying in ${reconnectInSec}s · Attempt ${reconnectAttempt}/60`}
                  </div>
                </div>
                <div className="flex items-center justify-center gap-2 pt-1">
                  <button
                    onClick={triggerReconnectNow}
                    className="px-4 py-2 rounded-md k-btn-primary text-xs font-medium"
                  >
                    Reconnect Now
                  </button>
                  <button
                    onClick={handleDisconnect}
                    className="px-4 py-2 rounded-md k-btn-secondary text-xs font-medium"
                  >
                    Return to Dashboard
                  </button>
                </div>
              </div>
            </div>
          )}

          {status === 'error' && (
            <div className="max-w-md p-6 rounded-lg k-modal text-center space-y-3 z-20">
              <div className="text-red-400 text-sm font-semibold">{errorMsg || 'Connection closed'}</div>
              <div className="flex items-center justify-center gap-2 pt-1">
                <button
                  onClick={() => {
                    reconnectAttemptRef.current = 0;
                    setReconnectAttempt(0);
                    triggerReconnectNow();
                  }}
                  className="px-4 py-2 rounded-md k-btn-primary text-xs font-medium"
                >
                  Try Again
                </button>
                <button
                  onClick={handleDisconnect}
                  className="px-4 py-2 rounded-md k-btn-secondary text-xs font-medium"
                >
                  Return to Dashboard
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
              onTouchStart={handleCanvasTouchStart}
              onTouchMove={handleCanvasTouchMove}
              onTouchEnd={handleCanvasTouchEnd}
              onTouchCancel={handleCanvasTouchEnd}
              onKeyDown={(e) => handleCanvasKey(e, true)}
              onKeyUp={(e) => handleCanvasKey(e, false)}
              style={{
                width: `${displayDims.w}px`,
                height: `${displayDims.h}px`,
                cursor: pointerLocked
                  ? 'none'
                  : laserMode
                    ? 'crosshair'
                    : remoteCursorCss || 'default',
              }}
              className={`block border-0 rounded-none focus:outline-none touch-none ${
                status === 'connected' || (hasConnectedOnceRef.current && status !== 'error')
                  ? 'block'
                  : 'hidden'
              }`}
            />
            <SessionTelemetryOverlay
              open={showTelemetry}
              onClose={() => setShowTelemetry(false)}
              telemetry={e2eeTelemetry}
              streamStatus={streamStatus}
              fps={fps}
              bitrateKbps={bitrateKbps}
              latencyHistory={latencyHistory}
              resolution={frameSize}
              preferH264={QUALITY_PRESETS[quality].prefer_hw_h264}
              audioEnabled={audioEnabled}
              pointerLocked={pointerLocked}
            />
            {/* High-Contrast Software Pointer Overlay for Mobile / Tablet / Foldable Touch Control */}
            {showSoftwareCursor && !laserMode && status === 'connected' && (
              <div
                className="pointer-events-none absolute z-20 transition-none"
                style={{
                  left: `${virtualCursor.x * 100}%`,
                  top: `${virtualCursor.y * 100}%`,
                }}
              >
                {cursorRipple && (
                  <span
                    key={cursorRipple.seq}
                    className={`absolute -left-3.5 -top-3.5 w-7 h-7 rounded-full border-2 animate-ping ${
                      cursorRipple.kind === 'right'
                        ? 'border-amber-400 bg-amber-400/25'
                        : cursorRipple.kind === 'drag'
                          ? 'border-emerald-400 bg-emerald-400/25'
                          : 'border-[var(--k-accent)] bg-[var(--k-accent-soft)]'
                    }`}
                  />
                )}
                {dragLocked && (
                  <span className="absolute -left-2.5 -top-2.5 w-5 h-5 rounded-full border-2 border-emerald-400 bg-emerald-400/20" />
                )}
                <svg
                  width="24"
                  height="24"
                  viewBox="0 0 24 24"
                  className="-ml-[2px] -mt-[2px] drop-shadow-[0_2px_4px_rgba(0,0,0,0.9)]"
                  aria-hidden="true"
                >
                  <path
                    d="M3 2L3 19L8.2 14.3L11.6 21L14.2 19.7L10.8 13L17.5 13L3 2Z"
                    fill="#FFFFFF"
                    stroke="#09090B"
                    strokeWidth="1.75"
                    strokeLinejoin="round"
                  />
                </svg>
              </div>
            )}
            {laserDot && (
              <div
                className="pointer-events-none absolute w-7 h-7 -ml-3.5 -mt-3.5 rounded-full border-2 border-red-500 bg-red-500/30 animate-ping"
                style={{ left: `${laserDot.x * 100}%`, top: `${laserDot.y * 100}%` }}
              />
            )}
          </div>
        </div>
        )}

        {/* Unobtrusive Translucent Right-Edge Mouse Scroll Wheel (auto-hides when drawer or Split Trackpad Deck with its own 52px scroll rail is open) */}
        {!backgroundOnly &&
          !drawerOpen &&
          !mobilePadOpen &&
          !foldMode &&
          status === 'connected' &&
          showScrollWheel && <RightEdgeScrollWheel onScroll={sendVirtualScroll} />}

        {/* Right-Edge Collapsible Drawer OR Full-Width Background Backstage Workspace */}
        {(drawerOpen || backgroundOnly) && (
          <aside
            className={
              backgroundOnly
                ? 'flex-1 w-full max-w-5xl mx-auto bg-[var(--k-bg)] border-x border-[var(--k-border)] flex flex-col z-20 select-text'
                : 'w-80 max-w-[90vw] bg-[var(--k-surface)] border-l border-[var(--k-border)] flex flex-col z-20'
            }
          >
            {backgroundOnly && status === 'connecting' && (
              <div className="px-4 py-2 bg-[var(--k-accent-soft)] border-b border-[var(--k-accent-border)] text-xs text-[var(--k-text)] flex items-center gap-2">
                <div className="w-3 h-3 border-2 border-[var(--k-accent)] border-t-transparent rounded-full animate-spin" />
                Establishing encrypted background channel (no screen capture)…
              </div>
            )}
            {backgroundOnly && status === 'reconnecting' && (
              <div className="px-4 py-2 bg-[var(--k-accent-soft)] border-b border-[var(--k-accent-border)] text-xs text-[var(--k-text)] flex items-center justify-between gap-2">
                <span className="flex items-center gap-2">
                  <div className="w-3 h-3 border-2 border-[var(--k-accent)] border-t-transparent rounded-full animate-spin" />
                  {errorMsg || 'Host disconnected'} — retrying in {reconnectInSec}s ({reconnectAttempt}/60)
                </span>
                <button
                  onClick={triggerReconnectNow}
                  className="px-2.5 py-1 rounded-md k-btn-primary text-[11px] font-medium"
                >
                  Reconnect Now
                </button>
              </div>
            )}
            {backgroundOnly && status === 'error' && (
              <div className="px-4 py-2 bg-red-500/10 border-b border-red-500/25 text-xs text-red-300 flex items-center justify-between gap-2">
                <span>{errorMsg || 'Background session closed'}</span>
                <div className="flex items-center gap-1.5">
                  <button
                    onClick={() => {
                      reconnectAttemptRef.current = 0;
                      setReconnectAttempt(0);
                      triggerReconnectNow();
                    }}
                    className="px-2.5 py-1 rounded-md k-btn-primary text-[11px] font-medium"
                  >
                    Retry
                  </button>
                  <button
                    onClick={handleDisconnect}
                    className="px-2.5 py-1 rounded-md k-btn-secondary text-[11px] font-medium"
                  >
                    Back to Devices
                  </button>
                </div>
              </div>
            )}
            <div className="grid grid-cols-5 gap-1 p-2 border-b border-[var(--k-border)] bg-[var(--k-rail)]/60">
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
                  className={`relative flex flex-col items-center gap-1 py-1.5 rounded-md text-[10px] font-medium transition ${
                    drawerTab === id
                      ? 'bg-[var(--k-surface-2)] text-[var(--k-text)] border border-[var(--k-border-strong)]'
                      : 'text-[var(--k-text-muted)] hover:text-[var(--k-text)] hover:bg-white/[0.04] border border-transparent'
                  }`}
                >
                  <Icon className={`w-3.5 h-3.5 ${drawerTab === id ? 'text-[var(--k-accent)]' : ''}`} />
                  {label}
                  {id === 'chat' && unreadChatCount > 0 && drawerTab !== 'chat' && (
                    <span className="absolute top-1 right-1.5 min-w-[14px] h-[14px] px-1 rounded-full bg-[var(--k-accent)] text-white text-[9px] font-mono flex items-center justify-center">
                      {unreadChatCount > 9 ? '9+' : unreadChatCount}
                    </span>
                  )}
                </button>
              ))}
            </div>

            <div className="flex-1 overflow-y-auto p-3">
              {drawerTab === 'info' && (
                <DeviceDiagnosticsTab
                  deviceId={device.device_id}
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
                  <div className="text-[10px] uppercase tracking-[0.08em] text-[var(--k-text-subtle)] font-medium">
                    Encrypted File Transfer
                  </div>
                  <label
                    onDragOver={(e) => {
                      if (!grantedCaps.file_transfer) return;
                      e.preventDefault();
                      setDragActive(true);
                    }}
                    onDragLeave={(e) => {
                      if (!e.currentTarget.contains(e.relatedTarget as Node | null)) {
                        setDragActive(false);
                      }
                    }}
                    onDrop={(e) => {
                      e.preventDefault();
                      setDragActive(false);
                      if (!grantedCaps.file_transfer) return;
                      const { files: droppedFiles, skippedDirs } = extractDroppedFiles(e.dataTransfer);
                      if (skippedDirs > 0 && droppedFiles.length === 0) {
                        setFileStatus('Folders cannot be uploaded directly — zip the folder or choose files');
                        return;
                      }
                      void handleFileUpload(droppedFiles);
                    }}
                    className={`block p-4 rounded-lg border border-dashed bg-[var(--k-bg)] text-center transition ${
                      !grantedCaps.file_transfer
                        ? 'opacity-50 cursor-not-allowed border-[var(--k-border)]'
                        : dragActive
                          ? 'cursor-pointer border-[var(--k-accent)] bg-[var(--k-accent-soft)]'
                          : 'cursor-pointer border-[var(--k-border-strong)] hover:border-[var(--k-accent-border)]'
                    }`}
                  >
                    <Upload className="w-4 h-4 text-[var(--k-accent)] mx-auto mb-1.5" />
                    <span className="text-xs text-[var(--k-text)] font-medium block">
                      {grantedCaps.file_transfer
                        ? 'Drop or click to upload'
                        : 'File transfer disabled on this host'}
                    </span>
                    <span className="text-[10px] text-[var(--k-text-subtle)]">BLAKE3 verified E2EE transfer</span>
                    <input
                      type="file"
                      multiple
                      disabled={!grantedCaps.file_transfer}
                      className="hidden"
                      onChange={(e) => {
                        void handleFileUpload(e.target.files);
                        e.target.value = '';
                      }}
                    />
                  </label>

                  {fileStatus && (
                    <div className="p-2 rounded-md bg-[var(--k-surface-2)] border border-[var(--k-border-strong)] text-[11px] text-[var(--k-text)] break-words">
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
                      className="p-1.5 rounded-md k-btn-secondary"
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
                      className="flex-1 min-w-0 px-2 py-1 rounded-md k-input font-mono text-[11px]"
                    />
                    <button
                      onClick={() =>
                        sessionRef.current?.sendPayload(ChannelId.Files, {
                          kind: 'file_list_req',
                          req_id: `ref_${Date.now()}`,
                          path: currentPath,
                        })
                      }
                      className="p-1.5 rounded-md k-btn-secondary"
                      title="Refresh Folder"
                    >
                      <RefreshCw className="w-3.5 h-3.5" />
                    </button>
                  </div>

                  <div className="space-y-1 max-h-80 overflow-y-auto">
                    {files.map((f) => (
                      <div
                        key={f.path}
                        className="flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-md bg-[var(--k-bg)] hover:bg-[var(--k-surface-2)] border border-[var(--k-border-subtle)] text-xs transition-colors"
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
                          className="flex items-center gap-1.5 truncate text-left text-[var(--k-text)]"
                        >
                          {f.is_dir ? (
                            <Folder className="w-3.5 h-3.5 text-[var(--k-accent)] shrink-0" />
                          ) : (
                            <File className="w-3.5 h-3.5 text-[var(--k-text-muted)] shrink-0" />
                          )}
                          <span className="truncate">{f.name}</span>
                        </button>
                        {!f.is_dir && (
                          <button
                            onClick={() => {
                              const transferId = `dl_${Date.now()}_${Math.random().toString(36).slice(2, 8)}`;
                              initiatedDownloadsRef.current.add(transferId);
                              sessionRef.current?.sendPayload(ChannelId.Files, {
                                kind: 'file_download_req',
                                transfer_id: transferId,
                                path: f.path,
                              });
                            }}
                            className="p-1 rounded text-[var(--k-text-muted)] hover:text-[var(--k-accent)] hover:bg-[var(--k-accent-soft)] shrink-0 transition-colors"
                            title="Download Encrypted"
                          >
                            <Download className="w-3.5 h-3.5" />
                          </button>
                        )}
                      </div>
                    ))}
                    {files.length === 0 && (
                      <div className="text-xs text-[var(--k-text-subtle)] text-center py-4">
                        {grantedCaps.file_transfer
                          ? 'Empty folder or loading…'
                          : 'File Transfer disabled by host consent toggle'}
                      </div>
                    )}
                  </div>
                </div>
              )}

              {/* Keep Terminal container mounted while drawer is open so switching tabs never detaches xterm's DOM tree */}
              <div className={drawerTab === 'terminal' ? 'h-full flex flex-col' : 'hidden'}>
                <div className="text-[10px] uppercase tracking-[0.08em] text-[var(--k-text-subtle)] font-medium mb-2">
                  E2EE PTY Shell
                </div>
                {!grantedCaps.shell ? (
                  <div className="p-3 rounded-lg bg-amber-500/10 border border-amber-500/25 text-xs text-amber-200">
                    Remote Shell is disabled in Quick One-Time mode for safety.
                  </div>
                ) : (
                  <div
                    ref={termContainerRef}
                    className="flex-1 min-h-[360px] rounded-lg overflow-hidden border border-[var(--k-border)] bg-[var(--k-bg)] p-1"
                  />
                )}
              </div>

              {drawerTab === 'tools' && (
                <div className="space-y-4">
                  <div className="space-y-2">
                    <div className="text-[10px] uppercase tracking-[0.08em] text-[var(--k-text-subtle)] font-medium">
                      Quick Actions
                    </div>
                    <div className="grid grid-cols-2 gap-1.5">
                      <button
                        onClick={() =>
                          sessionRef.current?.sendPayload(ChannelId.Control, {
                            kind: 'special_action',
                            action: 'ctrl_alt_del',
                          })
                        }
                        className="p-2.5 rounded-md k-btn-secondary text-xs font-medium flex flex-col items-center gap-1.5"
                      >
                        <Command className="w-3.5 h-3.5 text-[var(--k-accent)]" />
                        Ctrl+Alt+Del
                      </button>
                      <button
                        onClick={() =>
                          sessionRef.current?.sendPayload(ChannelId.Control, {
                            kind: 'special_action',
                            action: 'lock_screen',
                          })
                        }
                        className="p-2.5 rounded-md k-btn-secondary text-xs font-medium flex flex-col items-center gap-1.5"
                      >
                        <Lock className="w-3.5 h-3.5 text-[var(--k-text-muted)]" />
                        Lock Screen
                      </button>
                      <button
                        onClick={() =>
                          sessionRef.current?.sendPayload(ChannelId.Control, {
                            kind: 'special_action',
                            action: 'task_manager',
                          })
                        }
                        className="p-2.5 rounded-md k-btn-secondary text-xs font-medium flex flex-col items-center gap-1.5"
                      >
                        <Activity className="w-3.5 h-3.5 text-[var(--k-text-muted)]" />
                        Task Manager
                      </button>
                      <button
                        onClick={handlePushClipboard}
                        className="p-2.5 rounded-md k-btn-secondary text-xs font-medium flex flex-col items-center gap-1.5"
                      >
                        <Clipboard className="w-3.5 h-3.5 text-[var(--k-text-muted)]" />
                        Send Clipboard
                      </button>
                    </div>
                  </div>

                  {/* Privacy & Security Toggles */}
                  <div className="rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] divide-y divide-[var(--k-border-subtle)] text-xs">
                    {grantedCaps.privacy_curtain && (
                      <>
                        <button
                          type="button"
                          role="switch"
                          aria-checked={curtain}
                          onClick={togglePrivacyCurtain}
                          className="w-full flex items-center justify-between px-3 py-2.5 k-hud-row first:rounded-t-lg"
                        >
                          <span className="flex items-center gap-2">
                            <MonitorOff className={`w-3.5 h-3.5 ${curtain ? 'text-amber-400' : 'text-[var(--k-text-muted)]'}`} />
                            Blank Remote Screen
                          </span>
                          <span className="k-switch k-switch-sm" data-checked={curtain ? 'true' : 'false'}>
                            <span className="k-switch-thumb" />
                          </span>
                        </button>

                        <button
                          type="button"
                          role="switch"
                          aria-checked={blockRemoteInput}
                          onClick={toggleBlockRemoteInput}
                          className="w-full flex items-center justify-between px-3 py-2.5 k-hud-row"
                        >
                          <span className="flex items-center gap-2">
                            <MouseOff className={`w-3.5 h-3.5 ${blockRemoteInput ? 'text-amber-400' : 'text-[var(--k-text-muted)]'}`} />
                            Block Remote Input
                          </span>
                          <span className="k-switch k-switch-sm" data-checked={blockRemoteInput ? 'true' : 'false'}>
                            <span className="k-switch-thumb" />
                          </span>
                        </button>
                      </>
                    )}

                    <button
                      type="button"
                      role="switch"
                      aria-checked={lockOnDisconnect}
                      onClick={() => setLockOnDisconnect((v) => !v)}
                      className="w-full flex items-center justify-between px-3 py-2.5 k-hud-row"
                    >
                      <span className="flex items-center gap-2">
                        <Lock className={`w-3.5 h-3.5 ${lockOnDisconnect ? 'text-emerald-400' : 'text-[var(--k-text-muted)]'}`} />
                        Lock on Disconnect
                      </span>
                      <span className="k-switch k-switch-sm" data-checked={lockOnDisconnect ? 'true' : 'false'}>
                        <span className="k-switch-thumb" />
                      </span>
                    </button>

                    <button
                      type="button"
                      role="switch"
                      aria-checked={clipboardSync}
                      onClick={() => setClipboardSync((v) => !v)}
                      className="w-full flex items-center justify-between px-3 py-2.5 k-hud-row last:rounded-b-lg"
                    >
                      <span className="flex items-center gap-2">
                        <Clipboard className={`w-3.5 h-3.5 ${clipboardSync ? 'text-emerald-400' : 'text-[var(--k-text-muted)]'}`} />
                        Two-Way Clipboard
                      </span>
                      <span className="k-switch k-switch-sm" data-checked={clipboardSync ? 'true' : 'false'}>
                        <span className="k-switch-thumb" />
                      </span>
                    </button>
                  </div>

                  <div className="grid grid-cols-2 p-0.5 rounded-md bg-[var(--k-bg)] border border-[var(--k-border)] text-xs">
                    <button
                      onClick={() => setViewOnly(true)}
                      className={`py-1.5 rounded font-medium transition ${
                        viewOnly
                          ? 'bg-[var(--k-surface-2)] text-white'
                          : 'text-[var(--k-text-muted)] hover:text-[var(--k-text)]'
                      }`}
                    >
                      View-Only
                    </button>
                    <button
                      onClick={() => setViewOnly(false)}
                      className={`py-1.5 rounded font-medium transition ${
                        !viewOnly
                          ? 'bg-[var(--k-surface-2)] text-white'
                          : 'text-[var(--k-text-muted)] hover:text-[var(--k-text)]'
                      }`}
                    >
                      Full Control
                    </button>
                  </div>

                  {/* Paste-Bypass: Type Secret Directly as Keystrokes (Never touches remote clipboard!) */}
                  <div className="pt-3 border-t border-[var(--k-border)] space-y-2">
                    <div className="text-[10px] uppercase tracking-[0.08em] text-[var(--k-text-subtle)] font-medium flex items-center gap-1.5">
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
                        placeholder="Password or command…"
                        className="flex-1 px-2.5 py-1.5 rounded-md k-input text-xs"
                      />
                      <button
                        type="submit"
                        className="px-3 py-1.5 rounded-md k-btn-primary text-xs font-medium shrink-0"
                      >
                        Type
                      </button>
                    </form>
                  </div>

                  {/* IT Quick Maintenance Actions */}
                  <div className="pt-3 border-t border-[var(--k-border)] space-y-2">
                    <div className="text-[10px] uppercase tracking-[0.08em] text-[var(--k-text-subtle)] font-medium">
                      IT Support Actions
                    </div>
                    {actionFeedback && (
                      <div className="p-2 rounded-md bg-emerald-500/10 border border-emerald-500/25 text-[11px] text-emerald-400">
                        {actionFeedback}
                      </div>
                    )}
                    <div className="grid grid-cols-2 gap-1.5 text-[11px]">
                      <button
                        onClick={() => handleRunMaintenance('flush_dns')}
                        className="py-2 px-2 rounded-md k-btn-secondary inline-flex items-center justify-center gap-1.5"
                      >
                        <Globe className="w-3 h-3 text-[var(--k-text-muted)]" />
                        Flush DNS
                      </button>
                      <button
                        onClick={() => handleRunMaintenance('open_device_manager')}
                        className="py-2 px-2 rounded-md k-btn-secondary inline-flex items-center justify-center gap-1.5"
                      >
                        <Cpu className="w-3 h-3 text-[var(--k-text-muted)]" />
                        Device Mgr
                      </button>
                      <button
                        onClick={() => handleRunMaintenance('open_system_info')}
                        className="py-2 px-2 rounded-md k-btn-secondary inline-flex items-center justify-center gap-1.5"
                      >
                        <Info className="w-3 h-3 text-[var(--k-text-muted)]" />
                        System Info
                      </button>
                      <button
                        onClick={() =>
                          handleRunMaintenance(
                            'reboot',
                            `Reboot ${device.name} in 5 seconds?`
                          )
                        }
                        className="py-2 px-2 rounded-md bg-red-500/10 hover:bg-red-500/20 border border-red-500/25 text-red-400 inline-flex items-center justify-center gap-1.5 transition"
                      >
                        <RotateCcw className="w-3 h-3" />
                        Reboot PC
                      </button>
                    </div>
                  </div>
                </div>
              )}

              {drawerTab === 'chat' && (
                <div className="h-full flex flex-col gap-2.5 min-h-[260px]">
                  <div className="flex-1 min-h-0 space-y-2 overflow-y-auto pr-0.5">
                    {chatMessages.length === 0 && (
                      <div className="text-xs text-[var(--k-text-muted)] text-center py-8 px-3">
                        End-to-end encrypted support chat with <strong className="text-[var(--k-text)]">{device.name}</strong>. Messages pop open a native chat window on the remote computer.
                      </div>
                    )}
                    {chatMessages.map((m, idx) => (
                      <div
                        key={idx}
                        className={`px-3 py-2 rounded-lg text-xs ${
                          m.sender === 'You'
                            ? 'bg-[var(--k-accent-soft)] border border-[var(--k-accent-border)] text-[var(--k-text)] ml-6'
                            : 'bg-[var(--k-bg)] border border-[var(--k-border)] text-[var(--k-text)] mr-6'
                        }`}
                      >
                        <div className="flex items-center justify-between gap-2 text-[10px] text-[var(--k-text-muted)] mb-0.5">
                          <span className="font-medium">{m.sender}</span>
                          <span className="font-mono tabular-nums">
                            {new Date(m.ts).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })}
                          </span>
                        </div>
                        <div className="whitespace-pre-wrap break-words">{m.text}</div>
                      </div>
                    ))}
                    <div ref={chatEndRef} />
                  </div>
                  <form onSubmit={sendChat} className="flex gap-1.5 pt-2 border-t border-[var(--k-border)] shrink-0">
                    <input
                      value={chatInput}
                      onChange={(e) => setChatInput(e.target.value)}
                      placeholder={status === 'connected' ? `Message ${device.name}…` : 'Reconnecting…'}
                      disabled={status !== 'connected'}
                      className="flex-1 px-3 py-2 rounded-md k-input text-xs disabled:opacity-50"
                    />
                    <button
                      type="submit"
                      disabled={status !== 'connected' || !chatInput.trim()}
                      aria-label="Send chat message"
                      className="px-3 py-2 rounded-md k-btn-primary disabled:opacity-40"
                    >
                      <Send className="w-3.5 h-3.5" />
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
            className="w-full max-w-sm k-modal rounded-lg p-5 space-y-3 text-xs text-[var(--k-text)]"
          >
            <div className="flex items-center justify-between pb-2.5 border-b border-[var(--k-border)]">
              <span className="font-semibold text-sm">Session Shortcuts</span>
              <button
                onClick={() => setShowShortcuts(false)}
                aria-label="Close shortcuts"
                className="p-1 rounded-md k-btn-ghost"
              >
                <X className="w-4 h-4" />
              </button>
            </div>
            <div className="space-y-2">
              {[
                ['Ctrl + Shift + H', 'Hide / show top toolbar'],
                ['F11', 'Toggle fullscreen'],
                ['Ctrl + Alt + M', 'Minimize Console (stays fullscreen)'],
                ['Ctrl + Alt + 1..4', 'Switch remote monitor'],
                ['Ctrl + Shift + L', 'Switch server (Desktop Console)'],
                ['Spread Monitors', 'Open each remote display on its own monitor'],
                ['Voice Dictation', 'Dictate speech directly onto remote PC'],
                ['Privacy Controls', 'Blank screen & lock local input'],
                ['Two-Way Clipboard', 'Copy & paste seamlessly in both directions'],
              ].map(([k, d]) => (
                <div key={k} className="flex items-center justify-between gap-3">
                  <kbd className="font-mono text-[10px] px-1.5 py-0.5 rounded bg-[var(--k-bg)] border border-[var(--k-border-strong)] text-[var(--k-text)] shrink-0">
                    {k}
                  </kbd>
                  <span className="text-[var(--k-text-muted)] text-right">{d}</span>
                </div>
              ))}
            </div>
          </div>
        </div>
      )}

      {/* Box-Free Live Mobile Keyboard Accessory Strip (docked flush ABOVE soft keyboard) */}
      {keyboardOpen && !backgroundOnly && (
        <MobileKeyboardBar
          inputRef={mobileKbInputRef}
          stickyMods={stickyMods}
          onToggleStickyMod={toggleStickyMod}
          onSendQuickKey={sendMobileQuickKey}
          onSendText={sendMobileText}
          onSendCtrlAltDel={() => sendSpecialAction('ctrl_alt_del', 'Ctrl+Alt+Del')}
          onPushClipboard={handlePushClipboard}
          onClose={() => {
            mobileKbInputRef.current?.blur();
            setKeyboardOpen(false);
          }}
        />
      )}

      {/* Ergonomic Lower Phone Bar (thumb-zone Keys, Mouse/Touch, R-Click, Trackpad, Scroll Wheel) */}
      {showMobileLowerBar && (
        <MobileLowerBar
          collapsed={lowerBarCollapsed}
          keyboardOpen={keyboardOpen}
          touchInputMode={touchInputMode}
          touchZoom={touchZoom}
          showScrollWheel={showScrollWheel}
          onToggleCollapse={() => setLowerBarCollapsed((v) => !v)}
          onOpenKeyboard={toggleMobileKeyboard}
          onToggleInputMode={() => updateTouchInputMode(touchInputMode === 'mouse' ? 'touch' : 'mouse')}
          onRightClick={() => sendVirtualClick('right')}
          onOpenFoldDeck={() => {
            setMobilePadOpen(true);
            setShowSoftwareCursor(true);
          }}
          onToggleScrollWheel={toggleScrollWheel}
          onResetZoom={() => setTouchZoom(1)}
        />
      )}

      {/* Responsive Android / Foldable Resizable Laptop Trackpad Deck + 52px Scroll Rail + Collapsible Fn/Ctrl */}
      {(mobilePadOpen || foldMode) && !keyboardOpen && !backgroundOnly && (
        <MobileFoldDeck
          foldMode={foldMode}
          isUnfoldedViewport={viewportSize.w >= 600}
          touchInputMode={touchInputMode}
          pointerSpeed={pointerSpeed}
          touchZoom={touchZoom}
          keyboardOpen={keyboardOpen}
          stickyMods={stickyMods}
          dragLocked={dragLocked}
          onChangeInputMode={updateTouchInputMode}
          onChangePointerSpeed={updatePointerSpeed}
          onToggleKeyboard={toggleMobileKeyboard}
          onToggleStickyMod={toggleStickyMod}
          onToggleDragLock={toggleDragLock}
          onSendQuickKey={sendMobileQuickKey}
          onSendCtrlAltDel={() =>
            sessionRef.current?.sendPayload(ChannelId.Control, {
              kind: 'special_action',
              action: 'ctrl_alt_del',
            })
          }
          onPushClipboard={handlePushClipboard}
          onResetZoom={() => setTouchZoom(1)}
          onClose={() => {
            setFoldMode(false);
            setMobilePadOpen(false);
            if (dragLocked) {
              setDragLocked(false);
              sendVirtualDragState(false);
            }
          }}
          onTrackpadMovePx={moveVirtualPointerPx}
          onTrackpadClick={(btn) => sendVirtualClick(btn)}
          onTrackpadScroll={sendVirtualScroll}
          onTrackpadDragState={(pressed) => sendVirtualDragState(pressed)}
        />
      )}
    </div>
  );
};
