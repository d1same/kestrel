import React, { useEffect, useRef, useState } from 'react';
import {
  ChevronUp,
  ChevronDown,
  Keyboard,
  MousePointer2,
  Hand,
  Laptop,
  RotateCcw,
  Clipboard,
  ArrowUp,
  ArrowDown,
  ArrowLeft,
  ArrowRight,
  ScrollText,
  X,
  GripHorizontal,
  ShieldCheck,
} from 'lucide-react';
import { StickyModifiers } from './MobileFoldDeck';
import { IME_SENTINEL, computeLiveImeDiff, stripSentinel } from '../lib/liveIme';

function tapHaptic(ms = 8) {
  try {
    if (typeof navigator !== 'undefined' && typeof navigator.vibrate === 'function') {
      navigator.vibrate(ms);
    }
  } catch {
    // ignore
  }
}

interface RightEdgeScrollWheelProps {
  onScroll: (dx: number, dy: number) => void;
}

const WHEEL_POS_KEY = 'kestrel_scroll_wheel_top_pct';

function loadWheelTopPct(): number {
  try {
    const n = Number(localStorage.getItem(WHEEL_POS_KEY));
    if (Number.isFinite(n) && n >= 18 && n <= 78) return n;
  } catch {
    // ignore
  }
  return 50;
}

/**
 * Unobtrusive, translucent RustDesk-style mouse wheel scroller docked on the right edge.
 * - Top grip handle: slide up/down along the right edge to reposition anywhere out of your way.
 * - Top/Bottom arrows: tap for 1 notch, press-and-hold for continuous smooth scrolling.
 * - Center grooved wheel track: slide thumb up/down like a physical scroll wheel.
 * - Low opacity when idle so it never blocks remote content; brightens smoothly when touched.
 */
export const RightEdgeScrollWheel: React.FC<RightEdgeScrollWheelProps> = ({ onScroll }) => {
  const [active, setActive] = useState(false);
  const [repositioning, setRepositioning] = useState(false);
  const [topPct, setTopPct] = useState<number>(() => loadWheelTopPct());
  const lastYRef = useRef<number | null>(null);
  const accumRef = useRef<number>(0);
  const holdTimerRef = useRef<number | null>(null);
  const dragStartRef = useRef<{ y: number; startPct: number }>({ y: 0, startPct: 50 });

  const stopHold = () => {
    if (holdTimerRef.current !== null) {
      window.clearInterval(holdTimerRef.current);
      holdTimerRef.current = null;
    }
    setActive(false);
  };

  useEffect(() => {
    return () => {
      if (holdTimerRef.current !== null) window.clearInterval(holdTimerRef.current);
    };
  }, []);

  const startArrowHold = (dir: -1 | 1) => {
    stopHold();
    setActive(true);
    onScroll(0, dir * 2);
    holdTimerRef.current = window.setInterval(() => {
      onScroll(0, dir * 2);
    }, 90);
  };

  const updateReposition = (clientY: number) => {
    const vh = Math.max(360, window.innerHeight || 700);
    const deltaPct = ((clientY - dragStartRef.current.y) / vh) * 100;
    const next = Math.max(18, Math.min(78, dragStartRef.current.startPct + deltaPct));
    setTopPct(next);
  };

  const finishReposition = (finalPct: number) => {
    setRepositioning(false);
    try {
      localStorage.setItem(WHEEL_POS_KEY, String(Math.round(finalPct)));
    } catch {
      // ignore
    }
  };

  return (
    <div
      className={`absolute right-2 -translate-y-1/2 z-30 flex flex-col items-center w-10 rounded-lg k-hud-bar select-none touch-none transition-opacity duration-150 ${
        active || repositioning
          ? 'opacity-95 border-[var(--k-accent-border)]'
          : 'opacity-55 hover:opacity-95'
      }`}
      style={{ top: `${topPct.toFixed(1)}%` }}
      aria-label="Remote mouse scroll wheel"
    >
      {/* Top Drag Grip to Reposition Vertically */}
      <div
        onTouchStart={(e) => {
          e.preventDefault();
          const y = e.touches[0]?.clientY;
          if (y == null) return;
          dragStartRef.current = { y, startPct: topPct };
          setRepositioning(true);
        }}
        onTouchMove={(e) => {
          e.preventDefault();
          const y = e.touches[0]?.clientY;
          if (y != null) updateReposition(y);
        }}
        onTouchEnd={(e) => {
          e.preventDefault();
          finishReposition(topPct);
        }}
        onTouchCancel={() => finishReposition(topPct)}
        onMouseDown={(e) => {
          e.preventDefault();
          dragStartRef.current = { y: e.clientY, startPct: topPct };
          setRepositioning(true);
          let latest = topPct;
          const onMove = (ev: MouseEvent) => {
            const vh = Math.max(360, window.innerHeight || 700);
            const deltaPct = ((ev.clientY - dragStartRef.current.y) / vh) * 100;
            latest = Math.max(18, Math.min(78, dragStartRef.current.startPct + deltaPct));
            setTopPct(latest);
          };
          const onUp = () => {
            finishReposition(latest);
            window.removeEventListener('mousemove', onMove);
            window.removeEventListener('mouseup', onUp);
          };
          window.addEventListener('mousemove', onMove);
          window.addEventListener('mouseup', onUp);
        }}
        className="w-full h-5 flex items-center justify-center text-[var(--k-text-subtle)] hover:text-[var(--k-text)] border-b border-[var(--k-border)] cursor-grab active:cursor-grabbing rounded-t-lg"
        title="Drag up or down to reposition scroll wheel"
        aria-label="Reposition scroll wheel"
      >
        <GripHorizontal className="w-3.5 h-3.5" />
      </div>

      <button
        type="button"
        onTouchStart={(e) => {
          e.preventDefault();
          startArrowHold(-1);
        }}
        onTouchEnd={(e) => {
          e.preventDefault();
          stopHold();
        }}
        onTouchCancel={stopHold}
        onMouseDown={(e) => {
          e.preventDefault();
          startArrowHold(-1);
        }}
        onMouseUp={stopHold}
        onMouseLeave={stopHold}
        className="w-10 h-8 flex items-center justify-center text-[var(--k-text-muted)] hover:text-white active:bg-[var(--k-accent-soft)]"
        title="Scroll Up (hold for continuous)"
        aria-label="Scroll remote screen up"
      >
        <ChevronUp className="w-4 h-4" />
      </button>

      {/* Grooved Mouse-Wheel Jog Track */}
      <div
        onTouchStart={(e) => {
          e.preventDefault();
          setActive(true);
          lastYRef.current = e.touches[0]?.clientY ?? null;
          accumRef.current = 0;
        }}
        onTouchMove={(e) => {
          e.preventDefault();
          const y = e.touches[0]?.clientY;
          if (y == null || lastYRef.current == null) return;
          const dy = y - lastYRef.current;
          lastYRef.current = y;
          accumRef.current += dy;
          if (Math.abs(accumRef.current) >= 7) {
            const ticks = Math.trunc(accumRef.current / 7);
            accumRef.current -= ticks * 7;
            onScroll(0, ticks * 2);
          }
        }}
        onTouchEnd={(e) => {
          e.preventDefault();
          lastYRef.current = null;
          accumRef.current = 0;
          setActive(false);
        }}
        onTouchCancel={() => {
          lastYRef.current = null;
          accumRef.current = 0;
          setActive(false);
        }}
        className="w-full h-20 flex flex-col items-center justify-center gap-1.5 border-y border-[var(--k-border)] cursor-ns-resize"
        title="Drag up/down like a mouse scroll wheel"
      >
        <span className="w-4 h-[1.5px] rounded-full bg-white/30" />
        <span className="w-5 h-[1.5px] rounded-full bg-[var(--k-accent)]/85" />
        <span className="w-4 h-[1.5px] rounded-full bg-white/30" />
        <span className="w-5 h-[1.5px] rounded-full bg-[var(--k-accent)]/85" />
        <span className="w-4 h-[1.5px] rounded-full bg-white/30" />
      </div>

      <button
        type="button"
        onTouchStart={(e) => {
          e.preventDefault();
          startArrowHold(1);
        }}
        onTouchEnd={(e) => {
          e.preventDefault();
          stopHold();
        }}
        onTouchCancel={stopHold}
        onMouseDown={(e) => {
          e.preventDefault();
          startArrowHold(1);
        }}
        onMouseUp={stopHold}
        onMouseLeave={stopHold}
        className="w-10 h-8 flex items-center justify-center text-[var(--k-text-muted)] hover:text-white active:bg-[var(--k-accent-soft)] rounded-b-lg"
        title="Scroll Down (hold for continuous)"
        aria-label="Scroll remote screen down"
      >
        <ChevronDown className="w-4 h-4" />
      </button>
    </div>
  );
};

interface MobileLowerBarProps {
  collapsed: boolean;
  keyboardOpen: boolean;
  touchInputMode: 'mouse' | 'touch';
  touchZoom: number;
  showScrollWheel: boolean;
  onToggleCollapse: () => void;
  onOpenKeyboard: () => void;
  onToggleInputMode: () => void;
  onRightClick: () => void;
  onOpenFoldDeck: () => void;
  onToggleScrollWheel: () => void;
  onResetZoom: () => void;
}

/**
 * Ergonomic thumb-zone lower bar for phones & foldables when the Resizable Trackpad Deck is closed.
 * Collapses to a tiny bottom-right translucent pill when you want 100% unobstructed full screen.
 */
export const MobileLowerBar: React.FC<MobileLowerBarProps> = ({
  collapsed,
  keyboardOpen,
  touchInputMode,
  touchZoom,
  showScrollWheel,
  onToggleCollapse,
  onOpenKeyboard,
  onToggleInputMode,
  onRightClick,
  onOpenFoldDeck,
  onToggleScrollWheel,
  onResetZoom,
}) => {
  if (collapsed) {
    return (
      <div
        className="absolute right-2.5 z-30"
        style={{ bottom: 'calc(0.625rem + env(safe-area-inset-bottom, 0px))' }}
      >
        <button
          type="button"
          onClick={onToggleCollapse}
          className="px-3 py-2 rounded-lg k-hud-bar text-[var(--k-text)] hover:text-white text-xs font-medium inline-flex items-center gap-1.5"
          title="Show Mobile Controls"
          aria-label="Show mobile lower bar"
        >
          <ChevronUp className="w-3.5 h-3.5" />
          <Keyboard className="w-3.5 h-3.5 text-[var(--k-accent)]" />
        </button>
      </div>
    );
  }

  return (
    <div
      className="bg-[var(--k-rail)] border-t border-[var(--k-border)] px-2 pt-2 flex items-center justify-between gap-1 z-30 shrink-0 select-none"
      style={{ paddingBottom: 'calc(0.5rem + env(safe-area-inset-bottom, 0px))' }}
    >
      <div className="flex items-center gap-1 sm:gap-1.5 min-w-0">
        <button
          type="button"
          onClick={onOpenKeyboard}
          className={`px-2 sm:px-3 py-2 rounded-md border text-[11px] sm:text-xs font-medium inline-flex items-center gap-1 shrink-0 transition ${
            keyboardOpen
              ? 'bg-[var(--k-accent-soft)] border-[var(--k-accent-border)] text-[var(--k-accent)]'
              : 'k-btn-secondary'
          }`}
          title={keyboardOpen ? 'Hide On-Screen Keyboard' : 'Show On-Screen Keyboard'}
        >
          <Keyboard className="w-3.5 h-3.5 text-[var(--k-accent)]" />
          <span>Keys</span>
        </button>

        <button
          type="button"
          onClick={onToggleInputMode}
          className="px-2 sm:px-3 py-2 rounded-md k-btn-secondary text-[11px] sm:text-xs font-medium inline-flex items-center gap-1 shrink-0"
          title={touchInputMode === 'mouse' ? 'Switch to Direct Touch' : 'Switch to Mouse Pointer'}
        >
          {touchInputMode === 'mouse' ? (
            <MousePointer2 className="w-3.5 h-3.5 text-[var(--k-accent)]" />
          ) : (
            <Hand className="w-3.5 h-3.5 text-[var(--k-accent)]" />
          )}
          <span>{touchInputMode === 'mouse' ? 'Mouse' : 'Touch'}</span>
        </button>

        <button
          type="button"
          onClick={onRightClick}
          className="px-2 sm:px-3 py-2 rounded-md k-btn-secondary text-[11px] sm:text-xs font-medium shrink-0 active:bg-amber-500/20"
          title="Right Click at Pointer"
        >
          R-Click
        </button>

        <button
          type="button"
          onClick={onOpenFoldDeck}
          className="px-2 sm:px-3 py-2 rounded-md bg-emerald-500/12 hover:bg-emerald-500/20 border border-emerald-500/30 text-emerald-300 text-[11px] sm:text-xs font-medium inline-flex items-center gap-1 shrink-0 transition"
          title="Open Resizable Trackpad & Scroll Rail"
        >
          <Laptop className="w-3.5 h-3.5" />
          <span className="sm:hidden">Pad</span>
          <span className="hidden sm:inline">Trackpad</span>
        </button>

        <button
          type="button"
          onClick={onToggleScrollWheel}
          className={`p-2 rounded-md border shrink-0 transition ${
            showScrollWheel
              ? 'bg-[var(--k-accent-soft)] border-[var(--k-accent-border)] text-[var(--k-accent)]'
              : 'k-btn-secondary text-[var(--k-text-muted)]'
          }`}
          title={showScrollWheel ? 'Hide Right-Edge Scroll Wheel' : 'Show Right-Edge Scroll Wheel'}
          aria-label="Toggle right-edge scroll wheel"
        >
          <ScrollText className="w-3.5 h-3.5 sm:w-4 sm:h-4" />
        </button>

        {touchZoom > 1.05 && (
          <button
            type="button"
            onClick={onResetZoom}
            className="px-2 py-2 rounded-md bg-amber-500/15 border border-amber-500/35 text-amber-300 text-[11px] sm:text-xs font-mono tabular-nums inline-flex items-center gap-1 shrink-0"
            title="Reset Zoom to 1x"
          >
            <RotateCcw className="w-3 h-3" />
            {touchZoom.toFixed(1)}×
          </button>
        )}
      </div>

      <button
        type="button"
        onClick={onToggleCollapse}
        className="p-2 rounded-md k-btn-secondary text-[var(--k-text-muted)] hover:text-white shrink-0"
        title="Minimize Lower Bar"
        aria-label="Minimize mobile lower bar"
      >
        <ChevronDown className="w-3.5 h-3.5 sm:w-4 sm:h-4" />
      </button>
    </div>
  );
};

interface MobileKeyboardBarProps {
  inputRef: React.RefObject<HTMLInputElement | null>;
  stickyMods: StickyModifiers;
  onToggleStickyMod: (mod: keyof StickyModifiers) => void;
  onSendQuickKey: (code: string, key: string) => void;
  onSendText: (text: string, pressEnter?: boolean) => void;
  onSendCtrlAltDel?: () => void;
  onPushClipboard: () => void;
  onClose: () => void;
}

/**
 * Box-free live mobile keyboard engine + ultra-compact single-row modifier strip.
 *
 * Uses an invisible sentinel-backed IME input (`font-size: 16px` to prevent iOS Safari zoom)
 * so every keystroke, Backspace, swipe-typed word, Gboard/iOS autocorrect replacement,
 * voice dictation, and password-manager autofill streams LIVE directly to the remote PC
 * without blocking the remote screen with a text box.
 */
export const MobileKeyboardBar: React.FC<MobileKeyboardBarProps> = ({
  inputRef,
  stickyMods,
  onToggleStickyMod,
  onSendQuickKey,
  onSendText,
  onSendCtrlAltDel,
  onPushClipboard,
  onClose,
}) => {
  const logicalRef = useRef('');
  const composingRef = useRef(false);
  const lastKeyDownBackspaceRef = useRef(0);

  const resetToSentinel = (el: HTMLInputElement | null) => {
    if (!el) return;
    el.value = IME_SENTINEL;
    logicalRef.current = '';
    try {
      el.setSelectionRange(IME_SENTINEL.length, IME_SENTINEL.length);
    } catch {
      // ignore selection errors on hidden/unfocused inputs
    }
  };

  const keepFocus = () => {
    window.requestAnimationFrame(() => {
      const el = inputRef.current;
      if (!el) return;
      el.focus({ preventScroll: true });
      if (!composingRef.current && el.value.length === 0) {
        resetToSentinel(el);
      }
    });
  };

  useEffect(() => {
    const el = inputRef.current;
    if (!el) return;
    resetToSentinel(el);
    el.focus({ preventScroll: true });
  }, [inputRef]);

  const applyLiveDiff = (el: HTMLInputElement, isComposing: boolean) => {
    const raw = el.value;
    const hasStickyMod = stickyMods.ctrl || stickyMods.alt || stickyMods.meta;

    if (hasStickyMod) {
      const cleaned = stripSentinel(raw);
      if (cleaned.length > 0) {
        onSendText(cleaned, false);
        if (!isComposing) resetToSentinel(el);
        return;
      }
    }

    const diff = computeLiveImeDiff(logicalRef.current, raw, isComposing);

    if (diff.backspaces > 0) {
      const dedupSingle =
        diff.backspaces === 1 && performance.now() - lastKeyDownBackspaceRef.current < 40;
      const count = dedupSingle ? 0 : diff.backspaces;
      for (let i = 0; i < count; i++) {
        onSendQuickKey('Backspace', 'Backspace');
      }
    }

    if (diff.insertText.length > 0) {
      onSendText(diff.insertText, false);
    }

    logicalRef.current = diff.nextLogical;
    if (diff.shouldResetBuffer) {
      resetToSentinel(el);
    }
  };

  return (
    <div
      className="relative bg-[var(--k-rail)]/96 backdrop-blur-md border-t border-[var(--k-border-strong)] px-2 pt-1.5 z-40 shrink-0 select-none shadow-[0_-6px_20px_rgba(0,0,0,0.55)]"
      style={{ paddingBottom: 'calc(0.375rem + env(safe-area-inset-bottom, 0px))' }}
    >
      {/* Invisible Live IME Capture Input (16px prevents iOS Safari zoom; sentinel enables live Backspace, swipe, autocorrect & autofill) */}
      <input
        ref={inputRef}
        type="text"
        defaultValue={IME_SENTINEL}
        inputMode="text"
        enterKeyHint="enter"
        autoComplete="on"
        autoCapitalize="none"
        autoCorrect="on"
        spellCheck={true}
        aria-label="Live remote keyboard input"
        onCompositionStart={() => {
          composingRef.current = true;
        }}
        onCompositionEnd={(e) => {
          composingRef.current = false;
          applyLiveDiff(e.currentTarget, false);
        }}
        onChange={(e) => {
          applyLiveDiff(e.currentTarget, composingRef.current);
        }}
        onPaste={(e) => {
          const text = e.clipboardData?.getData('text');
          if (text) {
            e.preventDefault();
            onSendText(text, false);
            if (!composingRef.current) resetToSentinel(e.currentTarget);
          }
        }}
        onKeyDown={(e) => {
          const el = e.currentTarget;
          if (e.key === 'Enter') {
            e.preventDefault();
            if (!composingRef.current) {
              applyLiveDiff(el, false);
              resetToSentinel(el);
            }
            onSendQuickKey('Enter', 'Enter');
          } else if (e.key === 'Backspace') {
            if (!composingRef.current && el.value.length <= IME_SENTINEL.length) {
              e.preventDefault();
              lastKeyDownBackspaceRef.current = performance.now();
              onSendQuickKey('Backspace', 'Backspace');
              resetToSentinel(el);
            }
          } else if (e.key === 'Tab') {
            e.preventDefault();
            if (!composingRef.current) resetToSentinel(el);
            onSendQuickKey('Tab', 'Tab');
          } else if (e.key === 'Escape') {
            e.preventDefault();
            onSendQuickKey('Escape', 'Escape');
          } else if (
            e.key === 'ArrowLeft' ||
            e.key === 'ArrowRight' ||
            e.key === 'ArrowUp' ||
            e.key === 'ArrowDown' ||
            e.key === 'Delete' ||
            e.key === 'Home' ||
            e.key === 'End'
          ) {
            e.preventDefault();
            onSendQuickKey(e.code || e.key, e.key);
          }
        }}
        style={{
          position: 'absolute',
          top: 0,
          left: 0,
          width: '1px',
          height: '1px',
          opacity: 0.001,
          fontSize: '16px',
          caretColor: 'transparent',
          pointerEvents: 'none',
        }}
      />

      {/* Sleek Single-Row Live Keyboard Accessory Strip */}
      <div className="flex items-center gap-1.5">
        <div className="flex items-center gap-1 overflow-x-auto k-no-scrollbar flex-1 min-w-0 text-[11px] py-0.5">
          <span
            className="inline-flex items-center gap-1 px-1.5 py-1 rounded bg-emerald-500/12 border border-emerald-500/25 text-[10px] font-medium text-emerald-400 shrink-0"
            title="Live typing active — every keystroke, delete & autofill streams directly to remote PC"
          >
            <span className="w-1.5 h-1.5 rounded-full bg-emerald-400 animate-pulse" />
            Live
          </span>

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
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => {
                tapHaptic(8);
                onToggleStickyMod(m.id);
                keepFocus();
              }}
              className={`px-2 py-1.5 rounded-md border font-semibold shrink-0 transition ${
                stickyMods[m.id]
                  ? 'bg-[var(--k-accent-soft)] border-[var(--k-accent-border)] text-[var(--k-accent)]'
                  : 'k-btn-secondary'
              }`}
            >
              {m.label}
            </button>
          ))}

          <button
            type="button"
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => {
              tapHaptic(6);
              onSendQuickKey('Escape', 'Escape');
              keepFocus();
            }}
            className="px-2 py-1.5 rounded-md k-btn-secondary shrink-0"
          >
            Esc
          </button>
          <button
            type="button"
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => {
              tapHaptic(6);
              onSendQuickKey('Tab', 'Tab');
              keepFocus();
            }}
            className="px-2 py-1.5 rounded-md k-btn-secondary shrink-0"
          >
            Tab
          </button>

          <button
            type="button"
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => {
              onSendQuickKey('ArrowLeft', 'ArrowLeft');
              keepFocus();
            }}
            className="p-1.5 rounded-md k-btn-secondary shrink-0"
            aria-label="Left arrow"
          >
            <ArrowLeft className="w-3.5 h-3.5" />
          </button>
          <button
            type="button"
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => {
              onSendQuickKey('ArrowUp', 'ArrowUp');
              keepFocus();
            }}
            className="p-1.5 rounded-md k-btn-secondary shrink-0"
            aria-label="Up arrow"
          >
            <ArrowUp className="w-3.5 h-3.5" />
          </button>
          <button
            type="button"
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => {
              onSendQuickKey('ArrowDown', 'ArrowDown');
              keepFocus();
            }}
            className="p-1.5 rounded-md k-btn-secondary shrink-0"
            aria-label="Down arrow"
          >
            <ArrowDown className="w-3.5 h-3.5" />
          </button>
          <button
            type="button"
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => {
              onSendQuickKey('ArrowRight', 'ArrowRight');
              keepFocus();
            }}
            className="p-1.5 rounded-md k-btn-secondary shrink-0"
            aria-label="Right arrow"
          >
            <ArrowRight className="w-3.5 h-3.5" />
          </button>

          <button
            type="button"
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => {
              onSendQuickKey('Delete', 'Delete');
              keepFocus();
            }}
            className="px-2 py-1.5 rounded-md k-btn-secondary shrink-0"
          >
            Del
          </button>

          <button
            type="button"
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => {
              tapHaptic(8);
              onPushClipboard();
              keepFocus();
            }}
            className="px-2 py-1.5 rounded-md k-btn-secondary inline-flex items-center gap-1 shrink-0"
            title="Push local phone clipboard to remote PC"
          >
            <Clipboard className="w-3 h-3 text-[var(--k-accent)]" />
            Paste
          </button>

          {onSendCtrlAltDel && (
            <button
              type="button"
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => {
                tapHaptic(12);
                onSendCtrlAltDel();
                keepFocus();
              }}
              className="px-2 py-1.5 rounded-md bg-[var(--k-accent-soft)] border border-[var(--k-accent-border)] text-[var(--k-accent)] font-semibold inline-flex items-center gap-1 shrink-0"
              title="Send Ctrl+Alt+Del"
            >
              <ShieldCheck className="w-3 h-3" />
              CAD
            </button>
          )}
        </div>

        {/* Pinned Dismiss Keyboard Button (always 1 tap away) */}
        <button
          type="button"
          onClick={onClose}
          className="p-1.5 rounded-md k-btn-secondary text-[var(--k-text-muted)] hover:text-white shrink-0"
          title="Hide Keyboard"
          aria-label="Close mobile keyboard"
        >
          <X className="w-4 h-4" />
        </button>
      </div>
    </div>
  );
};
