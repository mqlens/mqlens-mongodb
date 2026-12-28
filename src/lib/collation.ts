// How a query compares strings: the options MongoDB takes as `collation`.

export interface Collation {
  locale: string;
  strength?: number;
  caseLevel?: boolean;
  caseFirst?: 'upper' | 'lower';
  numericOrdering?: boolean;
  alternate?: 'shifted';
  backwards?: boolean;
}

/** Every locale MongoDB documents, `simple` (plain byte comparison) first. */
export const LOCALES =
  `simple af sq am ar ar@collation=compat hy as az be bn bs bs_Cyrl bg my ca chr zh zh@collation=stroke
  zh@collation=unihan zh@collation=zhuyin zh_Hant hr cs da nl dz en en_US en_US_POSIX eo et ee fo fil fi fr fr_CA
  gl ka de de@collation=phonebook de_AT@collation=phonebook el gu ha haw he hi hu is ig smn id ga it ja kl kn kk km
  kok ko ky lkt lo lv ln lt dsb lb mk ms ml mt mr mn ne se nb nn or om ps fa fa_AF pl pt pa ro ru sr sr_Latn si sk
  sl es es@collation=traditional sw sv ta te th bo to tr uk hsb ur ug vi wae cy yi yo zu`.split(/\s+/);

/** The `collation` argument of a backend call; none is sent when none is chosen. */
export const collationArg = (collation?: Collation | null): { collation?: string } =>
  collation ? { collation: JSON.stringify(collation) } : {};

/** `collation` with `patch` applied. An undefined option goes back to the
 *  locale's default. No locale is no collation, and `simple` takes no options. */
export function withCollation(
  collation: Collation | undefined,
  patch: Partial<Collation>,
): Collation | undefined {
  const next = { ...collation, ...patch };
  if (!next.locale) return undefined;
  if (next.locale === 'simple') return { locale: 'simple' };
  return Object.fromEntries(Object.entries(next).filter(([, v]) => v !== undefined)) as unknown as Collation;
}

/** One line for buttons and lists, e.g. `en · 2 · numericOrdering`. */
export const collationSummary = ({ locale, strength, ...options }: Collation): string =>
  [
    locale,
    strength,
    ...Object.entries(options)
      .filter(([, v]) => v)
      .map(([k, v]) => (v === true ? k : `${k}: ${v}`)),
  ]
    .filter(Boolean)
    .join(' · ');
