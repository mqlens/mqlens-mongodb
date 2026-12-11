/**
 * One-step Undo bookkeeping. `latest.current` is the token whose Undo is still
 * valid; anything else that must retire every Undo (an Undo click, a rename or
 * a drop) bumps it to a number no save holds.
 */
export function undoTokens(latest: { current: number }) {
  // Each save's token, to the one that was latest when it started.
  const previous = new Map<number, number>();
  // Saves the server refused: they changed nothing, so their Undo never existed.
  const refused = new Set<number>();
  return {
    /** Retires every earlier Undo as the save is sent. */
    begin() {
      const before = latest.current;
      const token = ++latest.current;
      // A refusal rolls `latest` back, so this number may have been a refused
      // save's: that refusal is not this one's.
      previous.set(token, before);
      refused.delete(token);
      return {
        token,
        /** Gives back the Undo before it, past any other refused save, unless
         *  another save has started since. */
        refused: () => {
          refused.add(token);
          if (latest.current !== token) return;
          let t = token;
          while (refused.has(t)) t = previous.get(t) ?? 0;
          latest.current = t;
        },
      };
    },
  };
}
