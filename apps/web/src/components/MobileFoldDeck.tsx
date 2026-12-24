import React, { useEffect, useRef, useState } from 'react';
import {
  Keyboard,
  MousePointer2,
  Hand,
  RotateCcw,
  Clipboard,
  X,
  ChevronUp,
  ChevronDown,
  ArrowUp,
  ArrowDown,
  ArrowLeft,
  ArrowRight,
  SlidersHorizontal,
} from 'lucide-react';

export interface StickyModifiers {
  ctrl: boolean;
  alt: boolean;
  shift: boolean;
  meta: boolean;
}

interface MobileFoldDeckProps {
  foldMode: boolean;
  isUnfoldedViewport: boolean;
  touchInputMode: 'mouse' | 'touch';
  pointerSpeed: number;
  touchZoom: number;
  keyboardOpen: boolean;
  stickyMods: StickyModifiers;
  dragLocked: boolean;
  onChangeInputMode: (mode: 'mouse' | 'touch') => void;
  onChangePointerSpeed: (speed: number) => void;
  onToggleKeyboard: () => void;
  onToggleStickyMod: (mod: keyof StickyModifiers) => void;
  onToggleDragLock: () => void;
  onSendQuickKey: (code: string, key: string) => void;
  onSendCtrlAltDel: () => void;
  onPushClipboard: () => void;
  onResetZoom: () => void;
  onClose: () => void;
  onTrackpadMovePx: (rawDx: number, rawDy: number, refWidthPx: number) => void;
  onTrackpadClick: (button: 'left' | 'right' | 'middle') => void;
  onTrackpadScroll: (dx: number, dy: number) => void;
  onTrackpadDragState: (pressed: boolean) => void;
}

const HEIGHT_KEY_FOLDED = 'kestrel_pad_height_folded_pct';
const HEIGHT_KEY_UNFOLDED = 'kestrel_pad_height_unfolded_pct';

function loadPadHeightPct(unfolded: boolean): number {
  const fallback = unfolded ? 46 : 38;
  try {
    const raw = localStorage.getItem(unfolded ? HEIGHT_KEY_UNFOLDED : HEIGHT_KEY_FOLDED);
    const n = Number(raw);
    if (Number.isFinite(n) && n >= 24 && n <= 62) return n;
  } catch {
    // ignore
  }
  return fallback;
}

function savePadHeightPct(unfolded: boolean, pct: number): void {
  try {
    localStorage.setItem(
      unfolded ? HEIGHT_KEY_UNFOLDED : HEIGHT_KEY_FOLDED,
      String(Math.round(pct))
    );
  } catch {
    // ignore
  }
}

export const MobileFoldDeck: React.FC<MobileFoldDeckProps> = ({
  foldMode,
  isUnfoldedViewport,
  touchInputMode,
  pointerSpeed,
  touchZoom,
  keyboardOpen,
  stickyMods,
  dragLocked,
  onChangeInputMode,
  onChangePointerSpeed,
  onToggleKeyboard,
  onToggleStickyMod,
  onToggleDragLock,
  onSendQuickKey,
  onSendCtrlAltDel,
  onPushClipboard,
  onResetZoom,
  onClose,
  onTrackpadMovePx,
  onTrackpadClick,
  onTrackpadScroll,
  onTrackpadDragState,
}) => {
  const [draggingTrackpad, setDraggingTrackpad] = useState(false);
  const [fnDrawerOpen, setFnDrawerOpen] = useState(false);
  const [scrollRailActive, setScrollRailActive] = useState(false);
  const [resizing, setResizing] = useState(false);
  const [heightPct, setHeightPct] = useState<number>(() =>
    loadPadHeightPct(isUnfoldedViewport || foldMode)
  );

  // Switch between remembered folded vs unfolded heights smoothly when folding/unfolding
  useEffect(() => {
    setHeightPct(loadPadHeightPct(isUnfoldedViewport || foldMode));
  }, [isUnfoldedViewport, foldMode]);

  const activeModCount =
    Number(stickyMods.ctrl) +
    Number(stickyMods.alt) +
    Number(stickyMods.shift) +
    Number(stickyMods.meta);

  const gestureRef = useRef<{
    count: number;
    startTime: number;
    startX: number;
    startY: number;
    lastX: number;
    lastY: number;
    moved: number;
    lastTapTime: number;
    isDoubleTapDrag: boolean;
    longPressTimer: number | null;
    longPressFired: boolean;
  }>({
    count: 0,
    startTime: 0,
    startX: 0,
    startY: 0,
    lastX: 0,
    lastY: 0,
    moved: 0,
    lastTapTime: 0,
    isDoubleTapDrag: false,
    longPressTimer: null,
    longPressFired: false,
  });

  const resizeRef = useRef<{ startY: number; startPct: number; lastTap: number }>({
    startY: 0,
    startPct: 44,
    lastTap: 0,
  });
  const scrollStripLastYRef = useRef<number | null>(null);
  const scrollAccumRef = useRef<number>(0);
  const scrollHoldTimerRef = useRef<number | null>(null);

  const stopScrollHold = () => {
    if (scrollHoldTimerRef.current !== null) {
      window.clearInterval(scrollHoldTimerRef.current);
      scrollHoldTimerRef.current = null;
    }
    setScrollRailActive(false);
  };

  const heightPctRef = useRef<number>(heightPct);
  heightPctRef.current = heightPct;
  const dragCleanupRef = useRef<(() => void) | null>(null);

  useEffect(() => {
    return () => {
      if (scrollHoldTimerRef.current !== null) {
        window.clearInterval(scrollHoldTimerRef.current);
      }
      if (gestureRef.current.longPressTimer !== null) {
        window.clearTimeout(gestureRef.current.longPressTimer);
        gestureRef.current.longPressTimer = null;
      }
      dragCleanupRef.current?.();
      dragCleanupRef.current = null;
    };
  }, []);

  const startScrollCapHold = (dir: -1 | 1) => {
    stopScrollHold();
    setScrollRailActive(true);
    onTrackpadScroll(0, dir * 2);
    scrollHoldTimerRef.current = window.setInterval(() => {
      onTrackpadScroll(0, dir * 2);
    }, 90);
  };

  const clearLongPress = () => {
    if (gestureRef.current.longPressTimer !== null) {
      window.clearTimeout(gestureRef.current.longPressTimer);
      gestureRef.current.longPressTimer = null;
    }
  };

  const handlePadTouchStart = (e: React.TouchEvent<HTMLDivElement>) => {
    e.preventDefault();
    clearLongPress();
    const g = gestureRef.current;
    const now = performance.now();
    g.count = e.touches.length;
    g.startTime = now;
    g.moved = 0;
    g.longPressFired = false;

    if (e.touches.length === 1) {
      const t = e.touches[0];
      g.startX = t.clientX;
      g.startY = t.clientY;
      g.lastX = t.clientX;
      g.lastY = t.clientY;
      if (now - g.lastTapTime < 300) {
        g.isDoubleTapDrag = true;
        setDraggingTrackpad(true);
        onTrackpadDragState(true);
      } else {
        g.isDoubleTapDrag = false;
        g.longPressTimer = window.setTimeout(() => {
          if (gestureRef.current.moved < 10 && gestureRef.current.count === 1) {
            gestureRef.current.longPressFired = true;
            onTrackpadClick('right');
          }
        }, 460);
      }
    } else if (e.touches.length >= 2) {
      g.isDoubleTapDrag = false;
      const mx = (e.touches[0].clientX + e.touches[1].clientX) / 2;
      const my = (e.touches[0].clientY + e.touches[1].clientY) / 2;
      g.startX = mx;
      g.startY = my;
      g.lastX = mx;
      g.lastY = my;
    }
  };

  const handlePadTouchMove = (e: React.TouchEvent<HTMLDivElement>) => {
    e.preventDefault();
    const g = gestureRef.current;
    const rect = e.currentTarget.getBoundingClientRect();

    if (e.touches.length === 1 && g.count === 1) {
      const t = e.touches[0];
      const rawDx = t.clientX - g.lastX;
      const rawDy = t.clientY - g.lastY;
      g.lastX = t.clientX;
      g.lastY = t.clientY;
      const dist = Math.hypot(rawDx, rawDy);
      g.moved += dist;
      if (g.moved > 8) clearLongPress();
      onTrackpadMovePx(rawDx, rawDy, Math.max(300, rect.width));
    } else if (e.touches.length >= 2) {
      clearLongPress();
      const mx = (e.touches[0].clientX + e.touches[1].clientX) / 2;
      const my = (e.touches[0].clientY + e.touches[1].clientY) / 2;
      const dx = mx - g.lastX;
      const dy = my - g.lastY;
      g.lastX = mx;
      g.lastY = my;
      g.moved += Math.hypot(dx, dy);
      if (Math.abs(dx) > 2 || Math.abs(dy) > 2) {
        onTrackpadScroll(Math.round(-dx / 8), Math.round(-dy / 6));
      }
    }
  };

  const handlePadTouchEnd = (e: React.TouchEvent<HTMLDivElement>) => {
    e.preventDefault();
    clearLongPress();
    const g = gestureRef.current;
    const now = performance.now();
    const elapsed = now - g.startTime;

    if (g.isDoubleTapDrag) {
      g.isDoubleTapDrag = false;
      setDraggingTrackpad(false);
      onTrackpadDragState(false);
      g.lastTapTime = 0;
      g.count = e.touches.length;
      return;
    }

    if (e.touches.length === 0 && !g.longPressFired) {
      if (g.count === 1 && elapsed < 260 && g.moved < 12) {
        onTrackpadClick('left');
        g.lastTapTime = now;
      } else if (g.count >= 2 && elapsed < 280 && g.moved < 18) {
        onTrackpadClick('right');
        g.lastTapTime = 0;
      }
    }
    g.count = e.touches.length;
  };

  // Smooth vertical drag-resize handle (double-tap resets to default height)
  const startResize = (clientY: number) => {
    const now = performance.now();
    if (now - resizeRef.current.lastTap < 320) {
      const def = isUnfoldedViewport || foldMode ? 46 : 38;
      setHeightPct(def);
      savePadHeightPct(isUnfoldedViewport || foldMode, def);
      resizeRef.current.lastTap = 0;
      return;
    }
    resizeRef.current = { startY: clientY, startPct: heightPct, lastTap: now };
    setResizing(true);
  };

  const moveResize = (clientY: number) => {
    const vh = Math.max(400, window.innerHeight || 800);
    const deltaPct = ((resizeRef.current.startY - clientY) / vh) * 100;
    const next = Math.max(24, Math.min(62, resizeRef.current.startPct + deltaPct));
    heightPctRef.current = next;
    setHeightPct(next);
  };

  const endResize = () => {
    setResizing(false);
    savePadHeightPct(isUnfoldedViewport || foldMode, heightPctRef.current);
  };

  return (
    <div
      className={`bg-[var(--k-rail)] border-t ${
        resizing ? 'border-[var(--k-accent)]' : 'border-[var(--k-border)]'
      } flex flex-col z-30 shrink-0 select-none px-2.5 pt-0 gap-2`}
      style={
        !keyboardOpen
          ? {
              height: `${heightPct.toFixed(1)}dvh`,
              minHeight: fnDrawerOpen ? '255px' : '195px',
              maxHeight: '64dvh',
              paddingBottom: 'calc(0.625rem + env(safe-area-inset-bottom, 0px))',
            }
          : { paddingBottom: 'calc(0.625rem + env(safe-area-inset-bottom, 0px))' }
      }
    >
      {/* Top Drag-to-Resize Handle */}
      <div
        onTouchStart={(e) => {
          e.preventDefault();
          const y = e.touches[0]?.clientY;
          if (y != null) startResize(y);
        }}
        onTouchMove={(e) => {
          e.preventDefault();
          const y = e.touches[0]?.clientY;
          if (y != null) moveResize(y);
        }}
        onTouchEnd={(e) => {
          e.preventDefault();
          endResize();
        }}
        onTouchCancel={endResize}
        onMouseDown={(e) => {
          e.preventDefault();
          dragCleanupRef.current?.();
          startResize(e.clientY);
          const onMove = (ev: MouseEvent) => moveResize(ev.clientY);
          const cleanup = () => {
            window.removeEventListener('mousemove', onMove);
            window.removeEventListener('mouseup', onUp);
            if (dragCleanupRef.current === cleanup) dragCleanupRef.current = null;
          };
          const onUp = () => {
            endResize();
            cleanup();
          };
          dragCleanupRef.current = cleanup;
          window.addEventListener('mousemove', onMove);
          window.addEventListener('mouseup', onUp);
        }}
        className="w-full h-5 flex items-center justify-center cursor-ns-resize touch-none shrink-0"
        title="Drag up or down to resize trackpad (double-tap to reset)"
        aria-label="Resize trackpad height"
      >
        <span
          className={`w-12 h-1 rounded-full transition ${
            resizing ? 'bg-[var(--k-accent)] w-16' : 'bg-white/20'
          }`}
        />
      </div>

      {/* Single Clean 1-Row Top Strip (Never Wraps, Zero Overflow at 390px) */}
      <div className="flex items-center justify-between gap-1 shrink-0">
        <div className="flex items-center gap-1 sm:gap-1.5 min-w-0">
          <button
            type="button"
            onClick={onToggleKeyboard}
            className={`px-2 sm:px-2.5 py-1.5 rounded-md border text-[11px] font-medium inline-flex items-center gap-1 shrink-0 transition ${
              keyboardOpen
                ? 'bg-[var(--k-accent-soft)] border-[var(--k-accent-border)] text-[var(--k-accent)]'
                : 'k-btn-secondary'
            }`}
            title="Show or hide on-screen keyboard"
          >
            <Keyboard className="w-3.5 h-3.5 text-[var(--k-accent)]" />
            <span>Keys</span>
          </button>

          <button
            type="button"
            onClick={() => setFnDrawerOpen((v) => !v)}
            className={`px-2 sm:px-2.5 py-1.5 rounded-md border text-[11px] font-medium inline-flex items-center gap-1 shrink-0 transition ${
              fnDrawerOpen || activeModCount > 0
                ? 'bg-[var(--k-accent-soft)] border-[var(--k-accent-border)] text-[var(--k-accent)]'
                : 'k-btn-secondary'
            }`}
            title="Toggle Ctrl / Alt / Win / Esc / Arrow keys drawer"
          >
            <SlidersHorizontal className="w-3 h-3" />
            <span>
              Fn<span className="hidden sm:inline">/Ctrl</span>
            </span>
            {activeModCount > 0 && (
              <span className="px-1 rounded bg-[var(--k-accent)] text-white text-[9px] font-bold">
                {activeModCount}
              </span>
            )}
            {fnDrawerOpen ? (
              <ChevronUp className="w-3 h-3" />
            ) : (
              <ChevronDown className="w-3 h-3" />
            )}
          </button>

          <button
            type="button"
            onClick={() => onChangeInputMode(touchInputMode === 'mouse' ? 'touch' : 'mouse')}
            className="px-2 sm:px-2.5 py-1.5 rounded-md k-btn-secondary text-[11px] font-medium inline-flex items-center gap-1 shrink-0"
            title={
              touchInputMode === 'mouse'
                ? 'Mouse Pointer Mode (tap to switch to Direct Touch)'
                : 'Direct Touch Mode (tap to switch to Mouse Pointer)'
            }
          >
            {touchInputMode === 'mouse' ? (
              <MousePointer2 className="w-3.5 h-3.5 text-[var(--k-accent)]" />
            ) : (
              <Hand className="w-3.5 h-3.5 text-[var(--k-accent)]" />
            )}
            <span>{touchInputMode === 'mouse' ? 'Mouse' : 'Touch'}</span>
          </button>

          {/* Compact Inline Pointer Speed Stepper */}
          <div
            className="inline-flex items-center rounded-md bg-[var(--k-bg)] border border-[var(--k-border)] text-[11px] font-mono text-[var(--k-text)] shrink-0"
            title="Adjust Mouse Pointer Speed"
          >
            <button
              type="button"
              onClick={() => onChangePointerSpeed(pointerSpeed - 0.15)}
              className="px-1.5 sm:px-2 py-1 hover:text-white active:bg-[var(--k-accent-soft)] rounded-l-md"
              aria-label="Decrease pointer speed"
            >
              −
            </button>
            <span className="px-0.5 sm:px-1 text-[10px] text-[var(--k-text-muted)] tabular-nums">
              {pointerSpeed.toFixed(1)}×
            </span>
            <button
              type="button"
              onClick={() => onChangePointerSpeed(pointerSpeed + 0.15)}
              className="px-1.5 sm:px-2 py-1 hover:text-white active:bg-[var(--k-accent-soft)] rounded-r-md"
              aria-label="Increase pointer speed"
            >
              +
            </button>
          </div>

          {touchZoom > 1.05 && (
            <button
              type="button"
              onClick={onResetZoom}
              className="px-1.5 sm:px-2 py-1.5 rounded-md bg-amber-500/15 border border-amber-500/35 text-amber-300 text-[11px] font-mono tabular-nums inline-flex items-center gap-1 shrink-0"
              title="Reset zoom to 1x"
            >
              <RotateCcw className="w-3 h-3" />
              {touchZoom.toFixed(1)}×
            </button>
          )}

          <button
            type="button"
            onClick={onPushClipboard}
            className="p-1.5 sm:px-2.5 sm:py-1.5 rounded-md k-btn-secondary text-[11px] font-medium inline-flex items-center gap-1 shrink-0"
            title="Paste local clipboard to remote PC"
            aria-label="Paste clipboard"
          >
            <Clipboard className="w-3.5 h-3.5 sm:w-3 sm:h-3 text-[var(--k-accent)]" />
            <span className="hidden sm:inline">Paste</span>
          </button>
        </div>

        <button
          type="button"
          onClick={onClose}
          className="p-1.5 rounded-md k-btn-secondary shrink-0"
          title="Hide Trackpad (Full-Screen Mode)"
          aria-label="Hide trackpad deck"
        >
          <X className="w-3.5 h-3.5" />
        </button>
      </div>

      {/* Collapsible Fn / Ctrl / Arrows Drawer (closed by default so Trackpad gets maximum height!) */}
      {fnDrawerOpen && (
        <div className="space-y-1.5 shrink-0">
          <div className="flex items-center gap-1 overflow-x-auto text-[11px]">
            {(
              [
                { id: 'ctrl', label: 'Ctrl' },
                { id: 'alt', label: 'Alt' },
                { id: 'shift', label: 'Shift' },
                { id: 'meta', label: 'Win' },
              ] as const
            ).map((m) => (
              <button
                key={m.id}
                type="button"
                onClick={() => onToggleStickyMod(m.id)}
                className={`px-2.5 py-1.5 rounded-md border font-semibold shrink-0 transition ${
                  stickyMods[m.id]
                    ? 'bg-[var(--k-accent-soft)] border-[var(--k-accent-border)] text-[var(--k-accent)]'
                    : 'k-btn-secondary'
                }`}
              >
                {m.label}
              </button>
            ))}
            {[
              { label: 'Esc', code: 'Escape', key: 'Escape' },
              { label: 'Tab', code: 'Tab', key: 'Tab' },
              { label: 'Del', code: 'Delete', key: 'Delete' },
              { label: 'Enter', code: 'Enter', key: 'Enter' },
            ].map((k) => (
              <button
                key={k.label}
                type="button"
                onClick={() => onSendQuickKey(k.code, k.key)}
                className="px-2.5 py-1.5 rounded-md k-btn-secondary font-medium shrink-0 active:bg-[var(--k-accent-soft)]"
              >
                {k.label}
              </button>
            ))}
            <button
              type="button"
              onClick={onSendCtrlAltDel}
              className="px-2.5 py-1.5 rounded-md bg-amber-500/12 border border-amber-500/30 text-amber-300 font-medium shrink-0 active:bg-amber-500/25"
            >
              Ctrl+Alt+Del
            </button>
          </div>
          <div className="flex items-center gap-1 overflow-x-auto text-[11px]">
            <button
              type="button"
              onClick={() => onSendQuickKey('ArrowLeft', 'ArrowLeft')}
              className="px-2.5 py-1.5 rounded-md k-btn-secondary shrink-0 active:bg-[var(--k-accent-soft)]"
              aria-label="Arrow Left"
            >
              <ArrowLeft className="w-3.5 h-3.5" />
            </button>
            <button
              type="button"
              onClick={() => onSendQuickKey('ArrowUp', 'ArrowUp')}
              className="px-2.5 py-1.5 rounded-md k-btn-secondary shrink-0 active:bg-[var(--k-accent-soft)]"
              aria-label="Arrow Up"
            >
              <ArrowUp className="w-3.5 h-3.5" />
            </button>
            <button
              type="button"
              onClick={() => onSendQuickKey('ArrowDown', 'ArrowDown')}
              className="px-2.5 py-1.5 rounded-md k-btn-secondary shrink-0 active:bg-[var(--k-accent-soft)]"
              aria-label="Arrow Down"
            >
              <ArrowDown className="w-3.5 h-3.5" />
            </button>
            <button
              type="button"
              onClick={() => onSendQuickKey('ArrowRight', 'ArrowRight')}
              className="px-2.5 py-1.5 rounded-md k-btn-secondary shrink-0 active:bg-[var(--k-accent-soft)]"
              aria-label="Arrow Right"
            >
              <ArrowRight className="w-3.5 h-3.5" />
            </button>
            {[
              { label: 'Home', code: 'Home', key: 'Home' },
              { label: 'End', code: 'End', key: 'End' },
              { label: 'PgUp', code: 'PageUp', key: 'PageUp' },
              { label: 'PgDn', code: 'PageDown', key: 'PageDown' },
            ].map((k) => (
              <button
                key={k.label}
                type="button"
                onClick={() => onSendQuickKey(k.code, k.key)}
                className="px-2.5 py-1.5 rounded-md k-btn-secondary font-medium shrink-0 active:bg-[var(--k-accent-soft)]"
              >
                {k.label}
              </button>
            ))}
          </div>
        </div>
      )}

      {/* Main Laptop Trackpad + Wide 52px Right-Side Thumb Scroll Rail */}
      {!keyboardOpen && (
        <div className="flex gap-2 flex-1 min-h-[100px]">
          <div
            onTouchStart={handlePadTouchStart}
            onTouchMove={handlePadTouchMove}
            onTouchEnd={handlePadTouchEnd}
            onTouchCancel={handlePadTouchEnd}
            className={`flex-1 rounded-lg bg-[var(--k-bg)] border flex flex-col items-center justify-center text-center px-3 touch-none transition ${
              draggingTrackpad || dragLocked
                ? 'border-emerald-500/60 bg-emerald-500/8'
                : 'border-[var(--k-border)]'
            }`}
          >
            <span className="text-[11px] font-medium text-[var(--k-text-muted)]">
              {draggingTrackpad || dragLocked
                ? 'Dragging (Left Button Held)'
                : 'Trackpad — Slide to move · Tap = Left · 2-Finger = Right / Scroll'}
            </span>
            <span className="text-[10px] text-[var(--k-text-subtle)] mt-0.5">
              Double-tap &amp; hold to drag · Drag top bar to resize
            </span>
          </div>

          {/* Wide 52px Thumb-Friendly Scroll Rail (▲ cap + grooved jog wheel + ▼ cap) */}
          <div
            className={`w-[52px] rounded-lg bg-[var(--k-bg)] border flex flex-col items-center justify-between touch-none shrink-0 transition ${
              scrollRailActive ? 'border-[var(--k-accent-border)] bg-[var(--k-accent-soft)]' : 'border-[var(--k-border)]'
            }`}
            aria-label="Trackpad thumb scroll rail"
          >
            <button
              type="button"
              onTouchStart={(e) => {
                e.preventDefault();
                startScrollCapHold(-1);
              }}
              onTouchEnd={(e) => {
                e.preventDefault();
                stopScrollHold();
              }}
              onTouchCancel={stopScrollHold}
              onMouseDown={(e) => {
                e.preventDefault();
                startScrollCapHold(-1);
              }}
              onMouseUp={stopScrollHold}
              onMouseLeave={stopScrollHold}
              className="w-full h-9 flex items-center justify-center text-[var(--k-text-muted)] hover:text-white active:bg-[var(--k-accent-soft)] rounded-t-lg shrink-0"
              title="Scroll Up (hold for continuous)"
              aria-label="Scroll up"
            >
              <ChevronUp className="w-4 h-4" />
            </button>

            <div
              onTouchStart={(e) => {
                e.preventDefault();
                setScrollRailActive(true);
                scrollStripLastYRef.current = e.touches[0]?.clientY ?? null;
                scrollAccumRef.current = 0;
              }}
              onTouchMove={(e) => {
                e.preventDefault();
                const y = e.touches[0]?.clientY;
                if (y == null || scrollStripLastYRef.current == null) return;
                const dy = y - scrollStripLastYRef.current;
                scrollStripLastYRef.current = y;
                scrollAccumRef.current += dy;
                if (Math.abs(scrollAccumRef.current) >= 7) {
                  const ticks = Math.trunc(scrollAccumRef.current / 7);
                  scrollAccumRef.current -= ticks * 7;
                  onTrackpadScroll(0, ticks * 2);
                }
              }}
              onTouchEnd={(e) => {
                e.preventDefault();
                scrollStripLastYRef.current = null;
                scrollAccumRef.current = 0;
                setScrollRailActive(false);
              }}
              onTouchCancel={() => {
                scrollStripLastYRef.current = null;
                scrollAccumRef.current = 0;
                setScrollRailActive(false);
              }}
              className="w-full flex-1 flex flex-col items-center justify-center gap-1.5 border-y border-[var(--k-border)] cursor-ns-resize"
              title="Slide thumb up or down to scroll"
            >
              <span className="w-5 h-[1.5px] rounded-full bg-white/25" />
              <span className="w-6 h-[1.5px] rounded-full bg-[var(--k-accent)]/85" />
              <span className="w-5 h-[1.5px] rounded-full bg-white/25" />
              <span className="w-6 h-[1.5px] rounded-full bg-[var(--k-accent)]/85" />
              <span className="w-5 h-[1.5px] rounded-full bg-white/25" />
            </div>

            <button
              type="button"
              onTouchStart={(e) => {
                e.preventDefault();
                startScrollCapHold(1);
              }}
              onTouchEnd={(e) => {
                e.preventDefault();
                stopScrollHold();
              }}
              onTouchCancel={stopScrollHold}
              onMouseDown={(e) => {
                e.preventDefault();
                startScrollCapHold(1);
              }}
              onMouseUp={stopScrollHold}
              onMouseLeave={stopScrollHold}
              className="w-full h-9 flex items-center justify-center text-[var(--k-text-muted)] hover:text-white active:bg-[var(--k-accent-soft)] rounded-b-lg shrink-0"
              title="Scroll Down (hold for continuous)"
              aria-label="Scroll down"
            >
              <ChevronDown className="w-4 h-4" />
            </button>
          </div>
        </div>
      )}

      {/* Thumb-Sized 44px Physical-Style Mouse Click Bar */}
      <div className="grid grid-cols-4 gap-2 h-11 text-xs shrink-0">
        <button
          type="button"
          onClick={() => onTrackpadClick('left')}
          className="col-span-2 rounded-lg k-btn-secondary font-medium active:bg-[var(--k-accent-soft)]"
        >
          Left Click
        </button>
        <button
          type="button"
          onClick={onToggleDragLock}
          className={`rounded-lg border font-medium transition ${
            dragLocked
              ? 'bg-emerald-500/20 border-emerald-500/40 text-emerald-300'
              : 'k-btn-secondary active:bg-emerald-500/15'
          }`}
          title="Hold Left Mouse Button to drag windows or highlight text"
        >
          {dragLocked ? 'Drop' : 'Drag'}
        </button>
        <button
          type="button"
          onClick={() => onTrackpadClick('right')}
          className="rounded-lg k-btn-secondary font-medium active:bg-amber-500/15"
        >
          Right
        </button>
      </div>
    </div>
  );
};
