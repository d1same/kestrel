/**
 * Sentinel-backed live IME diff engine for box-free mobile keyboards.
 *
 * Keeps a single zero-width sentinel (`\u200B`) at index 0 of an invisible `<input>`
 * so Android Gboard, Samsung Keyboard, iOS Safari, SwiftKey, voice dictation, and
 * OS password autofill always emit real input events — including Backspace when the
 * buffer appears empty — and stream live diffs (deletes + inserts) straight to the
 * remote computer.
 */

export const IME_SENTINEL = '\u200B';

export interface LiveImeDiff {
  /** Number of Backspace key presses to send to the remote PC. */
  backspaces: number;
  /** Exact text to type on the remote PC after the backspaces. */
  insertText: string;
  /** Cleaned logical text (without any sentinel characters) representing the new tracked buffer. */
  nextLogical: string;
  /** Whether the hidden input should be reset back to `IME_SENTINEL` (only when not composing). */
  shouldResetBuffer: boolean;
}

/** Remove all sentinel characters from a raw DOM input string. */
export function stripSentinel(raw: string): string {
  return raw.split(IME_SENTINEL).join('');
}

/**
 * Compute the minimal Backspace + Insert delta between the previously transmitted
 * logical buffer (`prevLogical`) and the new raw `<input>` value (`nextRaw`).
 */
export function computeLiveImeDiff(
  prevLogical: string,
  nextRaw: string,
  isComposing: boolean
): LiveImeDiff {
  // Case 1: User pressed Backspace when logical buffer was already empty, deleting the sentinel.
  if (prevLogical.length === 0 && nextRaw.length === 0) {
    return {
      backspaces: 1,
      insertText: '',
      nextLogical: '',
      shouldResetBuffer: !isComposing,
    };
  }

  const nextLogical = stripSentinel(nextRaw);

  // Case 2: Sentinel was deleted while logical buffer was non-empty (e.g. Select-All + Backspace)
  // or normal edit/autocorrect/swipe/autofill -> compute longest common prefix in Unicode code points
  // so emojis/surrogate pairs never split mid-character.
  const prevChars = Array.from(prevLogical);
  const nextChars = Array.from(nextLogical);

  let prefix = 0;
  const maxPrefix = Math.min(prevChars.length, nextChars.length);
  while (prefix < maxPrefix && prevChars[prefix] === nextChars[prefix]) {
    prefix++;
  }

  const backspaces = prevChars.length - prefix;
  const insertText = nextChars.slice(prefix).join('');

  // Reset the hidden input buffer on natural word boundaries (space / newline) or length cap
  // ONLY when IME composition is inactive so Gboard/iOS/CJK composing underlines stay intact.
  const lastChar = nextChars.length > 0 ? nextChars[nextChars.length - 1] : '';
  const hitWordBoundary = lastChar === ' ' || lastChar === '\n' || lastChar === '\t';
  const shouldResetBuffer =
    !isComposing &&
    (nextRaw.length === 0 ||
      !nextRaw.startsWith(IME_SENTINEL) ||
      hitWordBoundary ||
      nextChars.length >= 40);

  return {
    backspaces,
    insertText,
    nextLogical: shouldResetBuffer ? '' : nextLogical,
    shouldResetBuffer,
  };
}
