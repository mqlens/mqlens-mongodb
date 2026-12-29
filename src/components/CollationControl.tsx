import React from 'react';
import { useTranslation } from 'react-i18next';
import { CaseSensitive } from 'lucide-react';
import { Button } from '@/components/ui/button';
import { Combobox } from '@/components/ui/combobox';
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover';
import { Switch } from '@/components/ui/switch';
import { collationSummary, LOCALES, withCollation, type Collation } from '@/lib/collation';
import { cn } from '@/lib/utils';

const SELECTS = {
  strength: ['1', '2', '3', '4', '5'],
  caseFirst: ['upper', 'lower'],
  alternate: ['shifted'],
} as const;
const SWITCHES = ['caseLevel', 'numericOrdering', 'backwards'] as const;

function localeName(locale: string, language: string): string {
  const [code, variant] = locale.split('@collation=');
  let name: string | undefined;
  try {
    name = new Intl.DisplayNames([language], { type: 'language' }).of(code.replace(/_/g, '-'));
  } catch {
    // Not a tag this engine knows: shown by its code.
  }
  return variant ? `${name ?? code} (${variant})` : name ?? code;
}

/** Chooses how a query compares strings. The button shows the collation in use. */
export const CollationControl: React.FC<{
  value?: Collation;
  onChange: (value: Collation | undefined) => void;
  /** The connection cannot apply one. One that is already set can still be cleared. */
  blocked?: boolean;
}> = ({ value, onChange, blocked }) => {
  const { t, i18n } = useTranslation('documents');
  const set = (patch: Partial<Collation>) => onChange(withCollation(value, patch));
  // `simple` compares bytes and takes no options.
  const noOptions = !value || value.locale === 'simple';
  const locales = React.useMemo(
    () =>
      LOCALES.map((locale) => ({
        value: locale,
        label: locale === 'simple' ? t('collation.simple') : localeName(locale, i18n.language),
        hint: locale,
      })),
    [t, i18n.language],
  );

  return (
    <Popover>
      <PopoverTrigger asChild>
        <Button
          type="button"
          variant="outline"
          size="sm"
          disabled={blocked && !value}
          title={blocked ? t('common:notOnServer') : t('collation.hint')}
          className={cn('h-6 max-w-[280px] gap-1.5 px-2 text-[11px]', value && 'border-primary text-primary')}
          data-testid="collation-btn"
        >
          <CaseSensitive size={12} className="shrink-0" />
          <span className="truncate">
            {value ? t('collation.active', { summary: collationSummary(value) }) : t('collation.title')}
          </span>
        </Button>
      </PopoverTrigger>
      <PopoverContent align="end" className="w-[380px] text-xs" aria-label={t('collation.title')}>
        <div className="flex flex-col gap-2.5">
          <p className="text-[11px] text-muted-foreground">{t('collation.hint')}</p>
          <Combobox
            options={locales}
            value={value?.locale ?? null}
            onChange={(locale) => set({ locale: locale ?? undefined })}
            placeholder={t('collation.chooseLocale')}
            searchPlaceholder={t('collation.searchLocales')}
            emptyMessage={t('collation.noLocale')}
            aria-label={t('collation.locale')}
            triggerClassName="h-7 w-full text-xs"
            data-testid="collation-locale"
          />
          {(Object.keys(SELECTS) as (keyof typeof SELECTS)[]).map((option) => (
            <label key={option} className="flex items-center justify-between gap-3">
              <span className="font-mono text-[11px]">{option}</span>
              <select
                value={value?.[option] ?? ''}
                disabled={noOptions}
                onChange={(e) =>
                  set({ [option]: (option === 'strength' ? Number(e.target.value) : e.target.value) || undefined })
                }
                className="h-7 w-[240px] rounded-md border border-input bg-background px-2 text-xs disabled:opacity-50"
                data-testid={`collation-${option}`}
              >
                <option value="">{t('collation.localeDefault')}</option>
                {SELECTS[option].map((choice) => (
                  <option key={choice} value={choice}>
                    {t(`collation.${option}.${choice}`)}
                  </option>
                ))}
              </select>
            </label>
          ))}
          {SWITCHES.map((option) => (
            <label key={option} className="flex items-center justify-between gap-3" title={t(`collation.${option}`)}>
              <span className="min-w-0">
                <span className="block font-mono text-[11px]">{option}</span>
                <span className="block text-[10px] text-muted-foreground">{t(`collation.${option}`)}</span>
              </span>
              <Switch
                checked={!!value?.[option]}
                disabled={noOptions}
                onCheckedChange={(on) => set({ [option]: on || undefined })}
                aria-label={option}
                data-testid={`collation-${option}`}
              />
            </label>
          ))}
          <Button
            type="button"
            variant="outline"
            size="sm"
            className="h-7 self-end text-[11px]"
            disabled={!value}
            onClick={() => onChange(undefined)}
            data-testid="collation-clear"
          >
            {t('collation.clear')}
          </Button>
        </div>
      </PopoverContent>
    </Popover>
  );
};
