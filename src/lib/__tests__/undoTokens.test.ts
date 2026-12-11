import { describe, it, expect } from 'vitest';
import { undoTokens } from '../undoTokens';

describe('undoTokens', () => {
  it('retires the earlier Undo as soon as a save starts', () => {
    const latest = { current: 0 };
    const tokens = undoTokens(latest);
    const a = tokens.begin();
    tokens.begin();
    expect(latest.current).not.toBe(a.token);
  });

  it('gives the earlier Undo back when the only later save is refused', () => {
    const latest = { current: 0 };
    const tokens = undoTokens(latest);
    const a = tokens.begin();
    tokens.begin().refused();
    expect(latest.current).toBe(a.token);
  });

  it.each([
    ['B then C', true],
    ['C then B', false],
  ])('gives the last landed Undo back when two overlapping saves are refused, %s', (_, bFirst) => {
    const latest = { current: 0 };
    const tokens = undoTokens(latest);
    const a = tokens.begin();
    const b = tokens.begin();
    const c = tokens.begin();
    if (bFirst) {
      b.refused();
      c.refused();
    } else {
      c.refused();
      b.refused();
    }
    expect(latest.current).toBe(a.token);
  });

  it('keeps a save still in flight as the latest when a later one is refused', () => {
    const latest = { current: 0 };
    const tokens = undoTokens(latest);
    tokens.begin();
    const b = tokens.begin();
    tokens.begin().refused();
    expect(latest.current).toBe(b.token);
  });

  it('does not let a refusal carry over to a later save', () => {
    const latest = { current: 0 };
    const tokens = undoTokens(latest);
    tokens.begin();
    tokens.begin().refused();
    const d = tokens.begin();
    const e = tokens.begin();
    e.refused();
    expect(latest.current).toBe(d.token);
  });

  it('gives back nothing an Undo or a drop retired in between', () => {
    const latest = { current: 0 };
    const tokens = undoTokens(latest);
    const a = tokens.begin();
    tokens.retire(); // as an Undo click or a rename does
    tokens.begin().refused();
    expect(latest.current).not.toBe(a.token);
  });

  it('keeps a retired Undo retired when the retirement follows a refused save', () => {
    // A ok, B refused (back to A), then a delete or Update Many retires A.
    // The retirement must not look like B, which a later refusal walks past.
    const latest = { current: 0 };
    const tokens = undoTokens(latest);
    const a = tokens.begin();
    tokens.begin().refused();
    tokens.retire();
    tokens.begin().refused();
    expect(latest.current).not.toBe(a.token);
  });
});
