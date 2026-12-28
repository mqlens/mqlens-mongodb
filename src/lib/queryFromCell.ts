// Turning a results-grid cell into a piece of the find query: the grid's
// context menu adds the cell's field (and value) to the filter, projection or
// sort text in the query bar.
//
// Each function takes the current query-bar text and returns the new text. The
// existing text is parsed and re-serialized rather than patched as a string, so
// hand-written conditions (`$elemMatch`, `$or`, …) survive and only their
// formatting changes. They throw what `parseQueryObject` throws when the
// existing text is not a valid query document.
import { EJSON } from 'bson';
import { docToShell, parseQueryObject } from './shellDoc';
import { isBsonInstance, isEjsonWrapper } from './bsonDisplay';

type QueryDoc = Record<string, any>;

const isPlainObject = (v: unknown): v is QueryDoc =>
  v !== null && typeof v === 'object' && !Array.isArray(v) && !(v instanceof Date);

/** `{ $gt: 5 }`, not `{ $oid: "…" }` and not an embedded document. */
const isOperatorObject = (v: unknown): v is QueryDoc =>
  isPlainObject(v)
  && !isBsonInstance(v)
  && Object.keys(v).length > 0
  && Object.keys(v).every((k) => k.startsWith('$'))
  // `$regex`/`$options`/`$type` are also legacy typed-value keys, but in a
  // filter they are operators.
  && (!isEjsonWrapper(v) || '$regex' in v || '$type' in v);

/** Whether a cell value can be matched by equality from the context menu:
 *  any single value, but not a missing field, an array or a sub-document. */
export function isFilterableValue(value: unknown): boolean {
  if (value === undefined) return false;
  // The Tree and JSON views show a relaxed parse, where a 64-bit integer past
  // 2^53 has already been rounded: the number in hand is not the stored one.
  if (typeof value === 'number') return !Number.isInteger(value) || Number.isSafeInteger(value);
  if (value === null || typeof value !== 'object') return true;
  if (Array.isArray(value)) return false;
  // `field: /abc/` is a pattern match against strings, not equality with a
  // stored regular expression.
  if (isRegexValue(value)) return false;
  if (value instanceof Date || isBsonInstance(value)) return true;
  return isEjsonWrapper(value as Record<string, unknown>);
}

const isRegexValue = (value: object): boolean =>
  value instanceof RegExp
  || (value as { _bsontype?: unknown })._bsontype === 'BSONRegExp'
  || '$regularExpression' in value
  || '$regex' in value;

/** The Extended JSON shape of a cell value. The grid hands over raw Extended
 *  JSON from the Table view and BSON instances from the Tree and JSON views. */
function toEjsonValue(value: unknown): unknown {
  if (value instanceof Date || isBsonInstance(value)) {
    return (EJSON.serialize({ v: value }, { relaxed: false }) as QueryDoc).v;
  }
  return value;
}

const parse = (text: string): QueryDoc => (text.trim() ? parseQueryObject(text) : {});

/** `{ $regularExpression: { pattern, options } }`, how a parsed `/…/` arrives. */
const regexParts = (v: unknown): { pattern: string; options: string } | null => {
  if (!isPlainObject(v) || Object.keys(v).length !== 1) return null;
  const rx = v.$regularExpression;
  if (!isPlainObject(rx) || typeof rx.pattern !== 'string') return null;
  return { pattern: rx.pattern, options: typeof rx.options === 'string' ? rx.options : '' };
};

/** A regex as the `/pattern/flags` it was typed as, or null when that literal
 *  would not read back as the same regex (flags JavaScript has no letter for,
 *  an empty or multi-line pattern, a pattern JavaScript cannot parse). */
function regexLiteral(pattern: string, options: string): string | null {
  if (!pattern || /[\n\r]/.test(pattern) || /[^imsu]/.test(options)) return null;
  // MongoDB's regex dialect accepts patterns JavaScript rejects, inline flags
  // such as `(?i)foo` among them. Those stay in their Extended JSON form.
  try {
    new RegExp(pattern, options);
  } catch {
    return null;
  }
  let out = '';
  for (let i = 0; i < pattern.length; i++) {
    const c = pattern[i];
    if (c === '\\') out += c + (pattern[++i] ?? '');
    else out += c === '/' ? '\\/' : c;
  }
  return `/${out}/${options}`;
}

const SHELL_TYPED_KEYS = new Set(['$oid', '$date', '$numberLong', '$numberDecimal', '$numberInt', '$numberDouble']);

// On one line, as the query bar shows it. `docToShell` prints the values; the
// containers are joined here so nothing has to be collapsed afterwards.
function print(doc: QueryDoc): string {
  const show = (v: unknown): string => {
    if (Array.isArray(v)) return v.length ? `[ ${v.map(show).join(', ')} ]` : '[]';
    if (isPlainObject(v) && !isBsonInstance(v)) {
      const rx = regexParts(v);
      const literal = rx && regexLiteral(rx.pattern, rx.options);
      if (literal) return literal;
      const keys = Object.keys(v);
      // One typed value docToShell has a constructor for.
      if (keys.length === 1 && SHELL_TYPED_KEYS.has(keys[0])) return docToShell(v);
      return keys.length ? `{ ${keys.map((k) => `${JSON.stringify(k)} : ${show(v[k])}`).join(', ')} }` : '{}';
    }
    return docToShell(v);
  };
  return Object.keys(doc).length ? show(doc) : '';
}
/** A value in canonical Extended JSON. The query text reads back dates in
 *  relaxed form (`{ $date: "…Z" }`) while a clicked cell arrives canonical
 *  (`{ $date: { $numberLong: "…" } }`), so both sides are brought to one form
 *  before they are compared. Numbers keep their BSON type on the way, so a
 *  NumberLong past 2^53 is not rounded into another one. */
function canonical(value: unknown): unknown {
  try {
    return (EJSON.serialize(EJSON.deserialize({ v: value } as QueryDoc, { relaxed: false }), { relaxed: false }) as QueryDoc).v;
  } catch {
    return value;
  }
}
/** MongoDB compares numbers by value whatever their type, so `5`,
 *  `NumberLong("5")` and `5.0` are one value. Each canonical number wrapper
 *  becomes its exact value: an integer as its digits (so large NumberLongs
 *  stay apart), anything else as the double it is. */
function numbersByValue(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(numbersByValue);
  if (!value || typeof value !== 'object') return value;
  const o = value as Record<string, unknown>;
  const keys = Object.keys(o);
  if (keys.length === 1 && typeof o[keys[0]] === 'string') {
    const digits = o[keys[0]] as string;
    if (keys[0] === '$numberInt' || keys[0] === '$numberLong') return { $number: BigInt(digits).toString() };
    if (keys[0] === '$numberDouble') {
      const n = Number(digits);
      return { $number: Number.isInteger(n) ? BigInt(n).toString() : String(n) };
    }
  }
  return Object.fromEntries(keys.map((k) => [k, numbersByValue(o[k])]));
}
const same = (a: unknown, b: unknown): boolean =>
  JSON.stringify(numbersByValue(canonical(a))) === JSON.stringify(numbersByValue(canonical(b)));

// A field may be named like something every object inherits (`constructor`,
// `toString`, `__proto__`). Reading it plainly would find the inherited member
// and take it for a condition, and assigning `__proto__` would set the
// prototype instead of adding a key. So fields are read and written as own
// properties only.
const own = (doc: QueryDoc, key: string): unknown => (Object.hasOwn(doc, key) ? doc[key] : undefined);
const put = (doc: QueryDoc, key: string, value: unknown): void => {
  Object.defineProperty(doc, key, { value, enumerable: true, writable: true, configurable: true });
};

/**
 * Add `field = value` (`mode: 'eq'`) or `field ≠ value` (`mode: 'ne'`) to a
 * filter. Other fields' conditions are kept, so repeated use narrows the
 * results. On the same field, an equality replaces what was there; an
 * exclusion joins the field's other operators, a second excluded value turns
 * `$ne` into `$nin`, and an equality with another value is kept as `$eq`.
 */
export function addFilterCondition(
  text: string,
  field: string,
  value: unknown,
  mode: 'eq' | 'ne',
): string {
  const filter = parse(text);
  const v = toEjsonValue(value);
  if (mode === 'eq') {
    put(filter, field, v);
    return print(filter);
  }
  // A regex typed as `/…/` is a condition of its own; spell it as `$regex` so
  // the exclusion can sit beside it instead of replacing it.
  const rx = regexParts(own(filter, field));
  if (rx) put(filter, field, { $regex: rx.pattern, ...(rx.options && { $options: rx.options }) });
  const existing = own(filter, field);
  if (existing === undefined) {
    put(filter, field, { $ne: v });
  } else if (!isOperatorObject(existing)) {
    // An equality on the field. With this very value it is the opposite of
    // what is asked, so it gives way. With another value it stays, spelled as
    // `$eq` beside the exclusion: replacing it would widen the results, and
    // dropping the exclusion would be wrong for an array field, where
    // matching one element does not rule out another.
    put(filter, field, same(existing, v) ? { $ne: v } : { $eq: existing, $ne: v });
  } else if (Array.isArray(existing.$nin)) {
    if (!existing.$nin.some((x: unknown) => same(x, v))) existing.$nin = [...existing.$nin, v];
  } else if ('$ne' in existing) {
    if (!same(existing.$ne, v)) {
      const { $ne, ...rest } = existing;
      put(filter, field, { ...rest, $nin: [$ne, v] });
    }
  } else {
    put(filter, field, { ...existing, $ne: v });
  }
  return print(filter);
}

const isExcluded = (v: unknown): boolean => v === 0 || v === false;
/** `a.b` is under `a`. */
const isUnder = (path: string, parent: string): boolean => path.startsWith(`${parent}.`);
/** `address: { city: 1 }`, the nested way to write `"address.city": 1`. Not
 *  an operator such as `{ $slice: 2 }`, which applies to the field as a whole. */
const isNestedProjection = (v: unknown): v is QueryDoc =>
  isPlainObject(v)
  && !isBsonInstance(v)
  && Object.keys(v).length > 0
  && !Object.keys(v).some((k) => k.startsWith('$'));

/** The projection with every nested entry spelled as its dotted path, the
 *  form the rules below reason about. The two forms mean the same, and a
 *  projection may mix them (`{ address: { city: 0 }, "address.zip": 0 }`). */
function flattenProjection(doc: QueryDoc, prefix = '', out: QueryDoc = {}): QueryDoc {
  for (const key of Object.keys(doc)) {
    const value = doc[key];
    if (isNestedProjection(value)) flattenProjection(value, `${prefix}${key}.`, out);
    else put(out, prefix + key, value);
  }
  return out;
}

/**
 * Make sure `field` is returned. An including projection gains `field: 1`. A
 * projection that works by hiding fields cannot also include one (MongoDB
 * rejects the mix), so there the field is un-hidden instead.
 *
 * A projection may not name both a path and one under it, so the entries on
 * the same branch are reconciled: a field already covered by an included
 * parent needs nothing, and an included field replaces entries for its parts.
 * Un-hiding drops the exclusion of the field, of its parts, and of a parent
 * that hides it (which also brings back that parent's other fields).
 *
 * A parent written as a sub-document (`address: { city: 1 }`) is rewritten as
 * dotted paths first, so one set of rules covers both spellings.
 */
export function addProjectionField(text: string, field: string): string {
  const projection = flattenProjection(parse(text));
  const keys = Object.keys(projection);
  const excluding = keys.some((k) => k !== '_id' && isExcluded(projection[k]));
  const sameBranch = keys.filter((k) => k === field || isUnder(k, field) || isUnder(field, k));
  if (excluding) {
    for (const k of sameBranch) if (isExcluded(projection[k])) delete projection[k];
  } else if (!keys.some((k) => isUnder(field, k) && !isExcluded(projection[k]))) {
    for (const k of sameBranch) if (k !== field && isUnder(k, field)) delete projection[k];
    put(projection, field, 1);
  }
  return print(projection);
}

/** A sort by `field` alone, replacing any existing sort. */
export function sortByField(field: string, direction: 1 | -1): string {
  return print({ [field]: direction });
}
