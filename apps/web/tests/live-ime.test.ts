import test from 'node:test';
import assert from 'node:assert/strict';
import { IME_SENTINEL, computeLiveImeDiff } from '../src/lib/liveIme.ts';

test('live IME streams single characters and resets cleanly on space boundary', () => {
  const step1 = computeLiveImeDiff('', `${IME_SENTINEL}h`, false);
  assert.deepEqual(step1, {
    backspaces: 0,
    insertText: 'h',
    nextLogical: 'h',
    shouldResetBuffer: false,
  });

  const step2 = computeLiveImeDiff(step1.nextLogical, `${IME_SENTINEL}hi`, false);
  assert.deepEqual(step2, {
    backspaces: 0,
    insertText: 'i',
    nextLogical: 'hi',
    shouldResetBuffer: false,
  });

  const step3 = computeLiveImeDiff(step2.nextLogical, `${IME_SENTINEL}hi `, false);
  assert.deepEqual(step3, {
    backspaces: 0,
    insertText: ' ',
    nextLogical: '',
    shouldResetBuffer: true,
  });
});

test('live IME handles Gboard/iOS autocorrect replacement via minimal backspaces + insert', () => {
  // User typed "teh" during active Gboard composition
  const s1 = computeLiveImeDiff('', `${IME_SENTINEL}teh`, true);
  assert.equal(s1.backspaces, 0);
  assert.equal(s1.insertText, 'teh');
  assert.equal(s1.shouldResetBuffer, false);

  // Gboard autocorrects "teh" -> "the " and ends composition
  const s2 = computeLiveImeDiff(s1.nextLogical, `${IME_SENTINEL}the `, false);
  assert.deepEqual(s2, {
    backspaces: 2,
    insertText: 'he ',
    nextLogical: '',
    shouldResetBuffer: true,
  });
});

test('live IME sends Backspace even when buffer is empty (sentinel deletion)', () => {
  const del = computeLiveImeDiff('', '', false);
  assert.deepEqual(del, {
    backspaces: 1,
    insertText: '',
    nextLogical: '',
    shouldResetBuffer: true,
  });
});

test('live IME handles password manager autofill replacing entire field without sentinel', () => {
  const fill = computeLiveImeDiff('', 'S3cur3!Pass#99', false);
  assert.equal(fill.backspaces, 0);
  assert.equal(fill.insertText, 'S3cur3!Pass#99');
  // Resets buffer immediately because sentinel was overwritten by autofill
  assert.equal(fill.shouldResetBuffer, true);
  assert.equal(fill.nextLogical, '');
});

test('live IME handles emoji surrogate pairs safely without splitting code points', () => {
  const add = computeLiveImeDiff('', `${IME_SENTINEL}ok🚀`, false);
  assert.equal(add.backspaces, 0);
  assert.equal(add.insertText, 'ok🚀');

  const del = computeLiveImeDiff(add.nextLogical, `${IME_SENTINEL}ok`, false);
  assert.equal(del.backspaces, 1);
  assert.equal(del.insertText, '');
});
