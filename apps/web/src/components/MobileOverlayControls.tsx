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
  CornerDownLeft,
  ArrowUp,
  ArrowDown,
  ArrowLeft,
  ArrowRight,
  ScrollText,
  X,
  GripHorizontal,
} from 'lucide-react';
import { StickyModifiers } from './MobileFoldDeck';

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
      className={`absolute right-2 -translate-y-1/2 z-30 flex flex-col items-center w-10 rounded-2xl bg-[#10151F]/85 backdrop-blur-md border shadow-xl select-none touch-none transition-opacity duration-150 ${
        active || repositioning
          ? 'opacity-95 border-cyan-400/60'
          : 'opacity-50 hover:opacity-95 border-[#1F2937]/90'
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
        className="w-full h-5 flex items-center justify-center text-slate-500 hover:text-cyan-300 border-b border-[#1F2937]/70 cursor-grab active:cursor-grabbing rounded-t-2xl"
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
        className="w-10 h-8 flex items-center justify-center text-slate-300 hover:text-cyan-300 active:bg-cyan-500/20"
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
        className="w-full h-20 flex flex-col items-center justify-center gap-1.5 border-y border-[#1F2937]/80 cursor-ns-resize"
        title="Drag up/down like a mouse scroll wheel"
      >
        <span className="w-4 h-[1.5px] rounded-full bg-slate-400/70" />
        <span className="w-5 h-[1.5px] rounded-full bg-cyan-400/80" />
        <span className="w-4 h-[1.5px] rounded-full bg-slate-400/70" />
        <span className="w-5 h-[1.5px] rounded-full bg-cyan-400/80" />
        <span className="w-4 h-[1.5px] rounded-full bg-slate-400/70" />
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
        className="w-10 h-8 flex items-center justify-center text-slate-300 hover:text-cyan-300 active:bg-cyan-500/20 rounded-b-2xl"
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
      <div className="absolute bottom-2.5 right-2.5 z-30">
        <button
          type="button"
          onClick={onToggleCollapse}
          className="px-3 py-2 rounded-full bg-[#131822]/90 hover:bg-[#131822] backdrop-blur-md border border-[#1F2937] text-slate-200 hover:text-white text-xs font-medium inline-flex items-center gap-1.5 shadow-xl"
          title="Show Mobile Controls"
          aria-label="Show mobile lower bar"
        >
          <ChevronUp className="w-3.5 h-3.5" />
          <Keyboard className="w-3.5 h-3.5 text-cyan-400" />
        </button>
      </div>
    );
  }

  return (
    <div className="bg-[#10151F]/95 backdrop-blur-md border-t border-[#1F2937] px-2 py-2 flex items-center justify-between gap-1 z-30 shrink-0 select-none">
      <div className="flex items-center gap-1 sm:gap-1.5 min-w-0">
        <button
          type="button"
          onClick={onOpenKeyboard}
          className={`px-2 sm:px-3 py-2 rounded-xl border text-[11px] sm:text-xs font-medium inline-flex items-center gap-1 shrink-0 transition ${
            keyboardOpen
              ? 'bg-cyan-500/20 border-cyan-500/45 text-cyan-300'
              : 'bg-[#090D14] hover:bg-zinc-900 border-[#1F2937] text-slate-100 active:bg-cyan-500/20'
          }`}
          title={keyboardOpen ? 'Hide On-Screen Keyboard' : 'Show On-Screen Keyboard'}
        >
          <Keyboard className="w-3.5 h-3.5 text-cyan-400" />
          <span>Keys</span>
        </button>

        <button
          type="button"
          onClick={onToggleInputMode}
          className="px-2 sm:px-3 py-2 rounded-xl bg-[#090D14] hover:bg-zinc-900 border border-[#1F2937] text-cyan-300 text-[11px] sm:text-xs font-medium inline-flex items-center gap-1 shrink-0"
          title={touchInputMode === 'mouse' ? 'Switch to Direct Touch' : 'Switch to Mouse Pointer'}
        >
          {touchInputMode === 'mouse' ? (
            <MousePointer2 className="w-3.5 h-3.5" />
          ) : (
            <Hand className="w-3.5 h-3.5" />
          )}
          <span>{touchInputMode === 'mouse' ? 'Mouse' : 'Touch'}</span>
        </button>

        <button
          type="button"
          onClick={onRightClick}
          className="px-2 sm:px-3 py-2 rounded-xl bg-[#090D14] hover:bg-zinc-900 border border-[#1F2937] text-slate-200 text-[11px] sm:text-xs font-medium shrink-0 active:bg-amber-500/20"
          title="Right Click at Pointer"
        >
          R-Click
        </button>

        <button
          type="button"
          onClick={onOpenFoldDeck}
          className="px-2 sm:px-3 py-2 rounded-xl bg-emerald-500/12 hover:bg-emerald-500/20 border border-emerald-500/35 text-emerald-300 text-[11px] sm:text-xs font-medium inline-flex items-center gap-1 shrink-0"
          title="Open Resizable Trackpad & Scroll Rail"
        >
          <Laptop className="w-3.5 h-3.5" />
          <span className="sm:hidden">Pad</span>
          <span className="hidden sm:inline">Trackpad</span>
        </button>

        <button
          type="button"
          onClick={onToggleScrollWheel}
          className={`p-2 rounded-xl border shrink-0 transition ${
            showScrollWheel
              ? 'bg-cyan-500/15 border-cyan-500/40 text-cyan-300'
              : 'bg-[#090D14] border-[#1F2937] text-slate-400'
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
            className="px-2 py-2 rounded-xl bg-amber-500/15 border border-amber-500/35 text-amber-300 text-[11px] sm:text-xs font-mono inline-flex items-center gap-1 shrink-0"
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
        className="p-2 rounded-xl bg-[#090D14] border border-[#1F2937] text-slate-400 hover:text-white shrink-0"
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
  onPushClipboard: () => void;
  onClose: () => void;
}

/**
 * Visible text input + modifier bar docked cleanly right ABOVE the soft keyboard.
 * Supports Gboard/Samsung swipe-typing & autocorrect (waits for IME composition to commit)
 * plus instant Backspace/Enter/Arrow/Sticky Modifier keys.
 */
export const MobileKeyboardBar: React.FC<MobileKeyboardBarProps> = ({
  inputRef,
  stickyMods,
  onToggleStickyMod,
  onSendQuickKey,
  onSendText,
  onPushClipboard,
  onClose,
}) => {
  const [draft, setDraft] = useState('');
  const composingRef = useRef(false);

  const flushDraft = (pressEnter: boolean) => {
    const text = draft;
    if (text.length > 0) {
      onSendText(text, pressEnter);
      setDraft('');
    } else if (pressEnter) {
      onSendQuickKey('Enter', 'Enter');
    }
  };

  return (
    <div className="bg-[#10151F]/98 backdrop-blur-md border-t border-cyan-500/35 px-2.5 py-2 space-y-1.5 z-40 shrink-0 select-none shadow-[0_-8px_24px_rgba(0,0,0,0.6)]">
      {/* Row 1: Sticky Modifiers + Navigation Arrows + Quick Keys */}
      <div className="flex items-center gap-1 overflow-x-auto text-[11px] pb-0.5">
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
            onClick={() => onToggleStickyMod(m.id)}
            className={`px-2 py-1 rounded-md border font-semibold shrink-0 transition ${
              stickyMods[m.id]
                ? 'bg-cyan-500/25 border-cyan-400 text-cyan-200'
                : 'bg-[#090D14] border-[#1F2937] text-slate-200'
            }`}
          >
            {m.label}
          </button>
        ))}
        <button
          type="button"
          onMouseDown={(e) => e.preventDefault()}
          onClick={() => onSendQuickKey('Escape', 'Escape')}
          className="px-2 py-1 rounded-md bg-[#090D14] border border-[#1F2937] text-slate-200 shrink-0"
        >
          Esc
        </button>
        <button
          type="button"
          onMouseDown={(e) => e.preventDefault()}
          onClick={() => onSendQuickKey('Tab', 'Tab')}
          className="px-2 py-1 rounded-md bg-[#090D14] border border-[#1F2937] text-slate-200 shrink-0"
        >
          Tab
        </button>
        <button
          type="button"
          onMouseDown={(e) => e.preventDefault()}
          onClick={() => onSendQuickKey('ArrowLeft', 'ArrowLeft')}
          className="p-1.5 rounded-md bg-[#090D14] border border-[#1F2937] text-slate-200 shrink-0"
          aria-label="Left arrow"
        >
          <ArrowLeft className="w-3 h-3" />
        </button>
        <button
          type="button"
          onMouseDown={(e) => e.preventDefault()}
          onClick={() => onSendQuickKey('ArrowUp', 'ArrowUp')}
          className="p-1.5 rounded-md bg-[#090D14] border border-[#1F2937] text-slate-200 shrink-0"
          aria-label="Up arrow"
        >
          <ArrowUp className="w-3 h-3" />
        </button>
        <button
          type="button"
          onMouseDown={(e) => e.preventDefault()}
          onClick={() => onSendQuickKey('ArrowDown', 'ArrowDown')}
          className="p-1.5 rounded-md bg-[#090D14] border border-[#1F2937] text-slate-200 shrink-0"
          aria-label="Down arrow"
        >
          <ArrowDown className="w-3 h-3" />
        </button>
        <button
          type="button"
          onMouseDown={(e) => e.preventDefault()}
          onClick={() => onSendQuickKey('ArrowRight', 'ArrowRight')}
          className="p-1.5 rounded-md bg-[#090D14] border border-[#1F2937] text-slate-200 shrink-0"
          aria-label="Right arrow"
        >
          <ArrowRight className="w-3 h-3" />
        </button>
        <button
          type="button"
          onMouseDown={(e) => e.preventDefault()}
          onClick={() => onSendQuickKey('Delete', 'Delete')}
          className="px-2 py-1 rounded-md bg-[#090D14] border border-[#1F2937] text-slate-200 shrink-0"
        >
          Del
        </button>
        <button
          type="button"
          onMouseDown={(e) => e.preventDefault()}
          onClick={onPushClipboard}
          className="px-2 py-1 rounded-md bg-[#090D14] border border-[#1F2937] text-cyan-300 inline-flex items-center gap-1 shrink-0"
        >
          <Clipboard className="w-3 h-3" />
          Paste
        </button>
      </div>

      {/* Row 2: Visible Text Field Right Above Soft Keyboard */}
      <form
        onSubmit={(e) => {
          e.preventDefault();
          flushDraft(true);
        }}
        className="flex items-center gap-1.5"
      >
        <input
          ref={inputRef}
          type="text"
          value={draft}
          autoComplete="off"
          autoCapitalize="none"
          spellCheck={false}
          placeholder="Type or swipe to remote PC…"
          onCompositionStart={() => {
            composingRef.current = true;
          }}
          onCompositionEnd={(e) => {
            composingRef.current = false;
            const committed = e.currentTarget.value;
            if (committed.length > 0 && committed.endsWith(' ')) {
              onSendText(committed, false);
              setDraft('');
            }
          }}
          onChange={(e) => {
            const val = e.target.value;
            // If user holds a sticky modifier (e.g. Ctrl+C) or types a single non-composing char without IME, send immediately
            const hasMod = stickyMods.ctrl || stickyMods.alt || stickyMods.meta;
            if (hasMod && val.length > 0 && !composingRef.current) {
              onSendText(val, false);
              setDraft('');
              return;
            }
            setDraft(val);
          }}
          onKeyDown={(e) => {
            if (e.key === 'Backspace' && draft.length === 0) {
              e.preventDefault();
              onSendQuickKey('Backspace', 'Backspace');
            } else if (e.key === 'Tab') {
              e.preventDefault();
              if (draft.length > 0) {
                onSendText(draft, false);
                setDraft('');
              }
              onSendQuickKey('Tab', 'Tab');
            } else if (e.key === 'Escape') {
              e.preventDefault();
              onSendQuickKey('Escape', 'Escape');
            }
          }}
          className="flex-1 min-w-0 px-3 py-1.5 rounded-lg bg-[#090D14] border border-[#1F2937] focus:border-cyan-500/60 text-sm text-white placeholder:text-slate-500 focus:outline-none select-text"
        />
        {draft.length > 0 && (
          <button
            type="button"
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => flushDraft(false)}
            className="px-2.5 py-1.5 rounded-lg bg-cyan-500/20 hover:bg-cyan-500/30 border border-cyan-500/40 text-cyan-200 text-xs font-semibold shrink-0"
            title="Type text without pressing Enter"
          >
            Type
          </button>
        )}
        <button
          type="submit"
          onMouseDown={(e) => e.preventDefault()}
          className="px-2.5 py-1.5 rounded-lg bg-cyan-400 hover:bg-cyan-300 text-[#0B0E14] text-xs font-semibold inline-flex items-center gap-1 shrink-0"
          title="Send text + Enter"
        >
          <CornerDownLeft className="w-3.5 h-3.5" />
          <span className="hidden xs:inline">Enter</span>
        </button>
        <button
          type="button"
          onClick={onClose}
          className="p-1.5 rounded-lg bg-slate-800 hover:bg-slate-700 text-slate-300 shrink-0"
          title="Close Keyboard"
          aria-label="Close mobile keyboard"
        >
          <X className="w-4 h-4" />
        </button>
      </form>
    </div>
  );
};
