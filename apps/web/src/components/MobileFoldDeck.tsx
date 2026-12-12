import React, { useRef, useState } from 'react';
import {
  Keyboard,
  MousePointer2,
  Hand,
  Laptop,
  RotateCcw,
  Clipboard,
  X,
  ArrowUpDown,
} from 'lucide-react';

export interface StickyModifiers {
  ctrl: boolean;
  alt: boolean;
  shift: boolean;
  meta: boolean;
}

interface MobileFoldDeckProps {
  foldMode: boolean;
  touchInputMode: 'mouse' | 'touch';
  pointerSpeed: number;
  touchZoom: number;
  keyboardOpen: boolean;
  stickyMods: StickyModifiers;
  dragLocked: boolean;
  onToggleFoldMode: () => void;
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

export const MobileFoldDeck: React.FC<MobileFoldDeckProps> = ({
  foldMode,
  touchInputMode,
  pointerSpeed,
  touchZoom,
  keyboardOpen,
  stickyMods,
  dragLocked,
  onToggleFoldMode,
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

  const scrollStripLastYRef = useRef<number | null>(null);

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

  return (
    <div
      className={`bg-[#10151F]/98 border-t border-[#1F2937] flex flex-col z-30 shrink-0 select-none ${
        foldMode && !keyboardOpen
          ? 'h-[48dvh] min-h-[220px] max-h-[54dvh] p-3 gap-2.5'
          : 'p-2.5 gap-2'
      }`}
      style={
        foldMode && !keyboardOpen
          ? {
              height: 'env(viewport-segment-height 0 1, 48dvh)',
            }
          : undefined
      }
    >
      {/* Top Action Bar: Mode + Fold Toggle + Keyboard + Modifiers */}
      <div className="flex items-center justify-between gap-1.5 flex-wrap">
        <div className="flex items-center gap-1">
          <div className="inline-flex p-0.5 rounded-lg bg-[#090D14] border border-[#1F2937] text-[11px]">
            <button
              type="button"
              onClick={() => onChangeInputMode('mouse')}
              className={`px-2 py-1 rounded-md font-medium inline-flex items-center gap-1 transition ${
                touchInputMode === 'mouse'
                  ? 'bg-cyan-500/20 text-cyan-300'
                  : 'text-slate-400 hover:text-slate-200'
              }`}
              title="Mouse / Trackpad Pointer Mode (like RustDesk)"
            >
              <MousePointer2 className="w-3 h-3" />
              Mouse
            </button>
            <button
              type="button"
              onClick={() => onChangeInputMode('touch')}
              className={`px-2 py-1 rounded-md font-medium inline-flex items-center gap-1 transition ${
                touchInputMode === 'touch'
                  ? 'bg-cyan-500/20 text-cyan-300'
                  : 'text-slate-400 hover:text-slate-200'
              }`}
              title="Direct Touch Mode (tap exact spot)"
            >
              <Hand className="w-3 h-3" />
              Touch
            </button>
          </div>

          <button
            type="button"
            onClick={onToggleFoldMode}
            className={`px-2 py-1.5 rounded-lg border text-[11px] font-medium inline-flex items-center gap-1 transition ${
              foldMode
                ? 'bg-emerald-500/20 border-emerald-500/40 text-emerald-300'
                : 'bg-[#090D14] border-[#1F2937] text-slate-300 hover:text-white'
            }`}
            title="Foldable / Laptop Split Mode (Top screen, bottom full trackpad)"
          >
            <Laptop className="w-3 h-3" />
            {foldMode ? 'Fold: ON' : 'Fold Mode'}
          </button>

          <button
            type="button"
            onClick={onToggleKeyboard}
            className={`px-2 py-1.5 rounded-lg border text-[11px] font-medium inline-flex items-center gap-1 transition ${
              keyboardOpen
                ? 'bg-cyan-500/20 border-cyan-500/40 text-cyan-300'
                : 'bg-[#090D14] border-[#1F2937] text-slate-200 hover:text-white'
            }`}
            title="Show On-Screen Keyboard"
          >
            <Keyboard className="w-3.5 h-3.5" />
            Keys
          </button>
        </div>

        <div className="flex items-center gap-1">
          {/* Quick Inline Mouse Speed Stepper */}
          <div
            className="inline-flex items-center rounded-lg bg-[#090D14] border border-[#1F2937] text-[10px] font-mono text-slate-300"
            title="Adjust Mouse Pointer Speed"
          >
            <button
              type="button"
              onClick={() => onChangePointerSpeed(pointerSpeed - 0.15)}
              className="px-1.5 py-1 hover:text-white active:bg-cyan-500/20 rounded-l-lg"
              aria-label="Decrease pointer speed"
            >
              −
            </button>
            <span className="px-1 text-slate-400 tabular-nums">{pointerSpeed.toFixed(1)}×</span>
            <button
              type="button"
              onClick={() => onChangePointerSpeed(pointerSpeed + 0.15)}
              className="px-1.5 py-1 hover:text-white active:bg-cyan-500/20 rounded-r-lg"
              aria-label="Increase pointer speed"
            >
              +
            </button>
          </div>
          {touchZoom > 1.05 && (
            <button
              type="button"
              onClick={onResetZoom}
              className="px-2 py-1 rounded-lg bg-amber-500/15 border border-amber-500/35 text-amber-300 text-[11px] font-mono inline-flex items-center gap-1"
              title="Reset zoom to 1x"
            >
              <RotateCcw className="w-3 h-3" />
              {touchZoom.toFixed(1)}×
            </button>
          )}
          <button
            type="button"
            onClick={onPushClipboard}
            className="px-2 py-1.5 rounded-lg bg-[#090D14] border border-[#1F2937] text-cyan-300 text-[11px] font-medium inline-flex items-center gap-1"
            title="Paste local clipboard to remote PC"
          >
            <Clipboard className="w-3 h-3" />
            Paste
          </button>
          <button
            type="button"
            onClick={onClose}
            className="p-1.5 rounded-lg bg-slate-800/80 hover:bg-slate-700 text-slate-300"
            title="Hide Trackpad Dock"
            aria-label="Hide trackpad dock"
          >
            <X className="w-3.5 h-3.5" />
          </button>
        </div>
      </div>

      {/* Sticky Modifiers + Quick Keys Row */}
      <div className="flex items-center gap-1 overflow-x-auto pb-0.5 text-[11px]">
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
            className={`px-2.5 py-1.5 rounded-lg border font-semibold shrink-0 transition ${
              stickyMods[m.id]
                ? 'bg-cyan-500/25 border-cyan-400 text-cyan-200 shadow-xs'
                : 'bg-[#090D14] border-[#1F2937] text-slate-200'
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
            className="px-2.5 py-1.5 rounded-lg bg-[#090D14] border border-[#1F2937] text-slate-200 font-medium shrink-0 active:bg-cyan-500/20"
          >
            {k.label}
          </button>
        ))}
        <button
          type="button"
          onClick={onSendCtrlAltDel}
          className="px-2.5 py-1.5 rounded-lg bg-amber-500/10 border border-amber-500/30 text-amber-300 font-medium shrink-0 active:bg-amber-500/25"
        >
          Ctrl+Alt+Del
        </button>
      </div>

      {/* Ergonomic Laptop Trackpad + 1-Finger Right-Edge Scroll Strip (auto-collapses while soft keyboard is up) */}
      {!keyboardOpen && (
      <div className={`flex gap-2 ${foldMode ? 'flex-1 min-h-[110px]' : 'h-28'}`}>
        <div
          onTouchStart={handlePadTouchStart}
          onTouchMove={handlePadTouchMove}
          onTouchEnd={handlePadTouchEnd}
          onTouchCancel={handlePadTouchEnd}
          className={`flex-1 rounded-xl bg-[#090D14] border flex flex-col items-center justify-center text-center px-3 touch-none transition ${
            draggingTrackpad || dragLocked
              ? 'border-emerald-500/60 bg-emerald-500/5'
              : 'border-[#1F2937]'
          }`}
        >
          <span className="text-[11px] font-medium text-slate-400">
            {draggingTrackpad || dragLocked
              ? 'Dragging (Left Button Held)'
              : 'Trackpad — Slide to move • Tap = Left • 2-Finger Tap = Right • 2-Finger Drag = Scroll'}
          </span>
          {foldMode && (
            <span className="text-[10px] text-slate-500 mt-1">
              Double-tap &amp; hold to drag windows or select text
            </span>
          )}
        </div>

        {/* Dedicated 1-Finger Scroll Strip (great on Foldables & one-handed use) */}
        <div
          onTouchStart={(e) => {
            e.preventDefault();
            scrollStripLastYRef.current = e.touches[0]?.clientY ?? null;
          }}
          onTouchMove={(e) => {
            e.preventDefault();
            const y = e.touches[0]?.clientY;
            if (y == null || scrollStripLastYRef.current == null) return;
            const dy = y - scrollStripLastYRef.current;
            if (Math.abs(dy) >= 6) {
              scrollStripLastYRef.current = y;
              onTrackpadScroll(0, Math.round(dy / 5));
            }
          }}
          onTouchEnd={() => {
            scrollStripLastYRef.current = null;
          }}
          className="w-10 rounded-xl bg-[#090D14] border border-[#1F2937] flex flex-col items-center justify-center gap-1 text-slate-500 touch-none shrink-0"
          title="1-Finger Scroll Strip"
        >
          <ArrowUpDown className="w-3.5 h-3.5" />
          <span className="text-[9px] font-mono">SCR</span>
        </div>
      </div>
      )}

      {/* Physical-Style Mouse Click Bar */}
      <div className="grid grid-cols-4 gap-1.5 h-9 text-xs">
        <button
          type="button"
          onClick={() => onTrackpadClick('left')}
          className="col-span-2 rounded-lg bg-[#090D14] border border-[#1F2937] text-slate-200 font-medium active:bg-cyan-500/20"
        >
          Left Click
        </button>
        <button
          type="button"
          onClick={onToggleDragLock}
          className={`rounded-lg border font-medium transition ${
            dragLocked
              ? 'bg-emerald-500/25 border-emerald-400 text-emerald-200'
              : 'bg-[#090D14] border-[#1F2937] text-slate-300'
          }`}
          title="Hold Left Mouse Button to drag windows or highlight text"
        >
          {dragLocked ? 'Drop' : 'Drag'}
        </button>
        <button
          type="button"
          onClick={() => onTrackpadClick('right')}
          className="rounded-lg bg-[#090D14] border border-[#1F2937] text-slate-200 font-medium active:bg-amber-500/20"
        >
          Right
        </button>
      </div>
    </div>
  );
};
