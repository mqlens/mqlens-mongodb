/**
 * One-step Undo bookkeeping. `latest.current` is the token whose Undo is still
 * valid. A refused save rolls it back, so the numbers handed out come from a
 * counter of their own that never does: no save, and no retirement, ever gets
 * a number that was used before.
 */
export function undoTokens(latest: { current: number }) {
  let issued = latest.current;
  const next = () => (issued = Math.max(issued, latest.current) + 1);
  // Each save's token, to the one that was latest when it started.
  const previous = new Map<number, number>();
  // Saves the server refused: they changed nothing, so their Undo never existed.
  const refused = new Set<number>();
  return {
    /** Retires every Undo: an Undo click, a delete, a rename or a drop. */
    retire() {
      latest.current = next();
    },
    /** Retires every earlier Undo as the save is sent. */
    begin() {
      const before = latest.current;
      const token = next();
      latest.current = token;
      previous.set(token, before);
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
