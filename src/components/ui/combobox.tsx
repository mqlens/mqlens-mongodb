import * as React from 'react';
import { Check, ChevronsUpDown } from 'lucide-react';
import { Button } from '@/components/ui/button';
import {
  Command,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
} from '@/components/ui/command';
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover';
import { cn } from '@/lib/utils';
import { defaultFilter } from 'cmdk';

// An option whose whole label was typed comes first. cmdk's fuzzy score ties
// "$sort" with "$sortByCount", and the tie goes to whichever is listed first.
// Item values are "label hint", so the label is everything before the space.
const exactLabelFirst = (value: string, search: string) =>
  `${value} `.toLowerCase().startsWith(`${search.trim().toLowerCase()} `) ? 1 : defaultFilter(value, search) * 0.99;

/**
 * A searchable single-select, built from the Popover and Command primitives the
 * command palette already uses.
 *
 * A native `<select>` is fine for a handful of fixed choices and wrong as soon
 * as the list is drawn from live data: a deployment can have hundreds of
 * collections, and scrolling an unsearchable list to find one is the whole
 * problem. This keeps the app's own look instead of the OS menu's, too.
 */

export interface ComboboxOption {
  value: string;
  label: string;
  /** Second line, for disambiguating options that share a label. */
  hint?: string;
  /** Rendered before the label. Callers pass the same icon the rest of the app
   *  uses for that kind of thing, so a list of collections looks like the
   *  sidebar's rather than like a generic menu. */
  icon?: React.ReactNode;
  /** Rendered before the hint, for the same reason. */
  hintIcon?: React.ReactNode;
  /** Heading of the group this option sits in. Options of one group must be
   *  adjacent; a heading is drawn wherever the group changes. */
  group?: string;
}

interface ComboboxProps {
  options: ComboboxOption[];
  /** `null` selects the "any" entry, when `emptyOptionLabel` is given. */
  value: string | null;
  onChange: (value: string | null) => void;
  /** Shown on the trigger when nothing is chosen. */
  placeholder: string;
  /** Placeholder for the search box. */
  searchPlaceholder: string;
  /** Shown when the search matches nothing. */
  emptyMessage: string;
  /**
   * Adds a leading entry that clears the selection — "All collections" and the
   * like. Omit it for a combobox where a value must be chosen.
   */
  emptyOptionLabel?: string;
  emptyOptionIcon?: React.ReactNode;
  className?: string;
  triggerClassName?: string;
  'data-testid'?: string;
  'aria-label'?: string;
  disabled?: boolean;
  /**
   * Where focus goes after an option is chosen. Without it focus returns to
   * the trigger, as it always does when the list is closed without a choice.
   */
  focusAfterChoose?: () => void;
}

export const Combobox: React.FC<ComboboxProps> = ({
  options,
  value,
  onChange,
  placeholder,
  searchPlaceholder,
  emptyMessage,
  emptyOptionLabel,
  emptyOptionIcon,
  className,
  triggerClassName,
  disabled,
  focusAfterChoose,
  'data-testid': testId,
  'aria-label': ariaLabel,
}) => {
  const [open, setOpen] = React.useState(false);
  const selected = options.find((o) => o.value === value);
  const chose = React.useRef(false);

  const choose = (next: string | null) => {
    chose.current = true;
    onChange(next);
    setOpen(false);
  };

  // A search shows one flat list. cmdk 1.1 ranks the items inside a group but
  // never reorders the groups themselves, so a weak match in an earlier group
  // would stay on top, and Enter would pick it.
  const [search, setSearch] = React.useState('');
  // cmdk keeps the list's scroll offset while it re-sorts on each keystroke,
  // which can leave the best match, now on top, scrolled just out of view.
  const list = React.useRef<HTMLDivElement>(null);
  React.useLayoutEffect(() => {
    if (list.current) list.current.scrollTop = 0;
  }, [search]);
  const groups = [{ heading: search ? undefined : options[0]?.group, items: [] as ComboboxOption[] }];
  for (const option of options) {
    if (!search && option.group !== groups[groups.length - 1].heading) groups.push({ heading: option.group, items: [] });
    groups[groups.length - 1].items.push(option);
  }

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <Button
          type="button"
          variant="outline"
          role="combobox"
          aria-expanded={open}
          aria-label={ariaLabel}
          disabled={disabled}
          className={cn('h-6 justify-between gap-1.5 px-2 text-[10px] font-normal', triggerClassName)}
          data-testid={testId}
        >
          {selected?.icon ?? emptyOptionIcon}
          <span className="truncate">{selected?.label ?? placeholder}</span>
          <ChevronsUpDown size={11} className="shrink-0 opacity-50" />
        </Button>
      </PopoverTrigger>
      <PopoverContent
        className={cn('w-[260px] p-0', className)}
        align="start"
        onCloseAutoFocus={(e) => {
          if (chose.current && focusAfterChoose) {
            e.preventDefault();
            focusAfterChoose();
          }
          chose.current = false;
          setSearch('');
        }}
      >
        <Command filter={exactLabelFirst}>
          <CommandInput value={search} onValueChange={setSearch} placeholder={searchPlaceholder} className="h-8 text-xs" />
          <CommandList ref={list}>
            <CommandEmpty className="py-4 text-center text-[11px] text-muted-foreground">
              {emptyMessage}
            </CommandEmpty>
            {groups.map((group, i) => (
              <CommandGroup key={group.heading ?? i} heading={group.heading}>
                {i === 0 && emptyOptionLabel && (
                  <CommandItem value={emptyOptionLabel} onSelect={() => choose(null)} className="gap-2 text-xs">
                    <Check size={12} className={cn('shrink-0', value === null ? 'opacity-100' : 'opacity-0')} />
                    {emptyOptionIcon}
                    {emptyOptionLabel}
                  </CommandItem>
                )}
                {group.items.map((option) => (
                  <CommandItem
                    key={option.value}
                    // Searched on, so the hint has to be part of it — a namespace
                    // is often only distinguishable by its database.
                    value={`${option.label} ${option.hint ?? ''}`}
                    onSelect={() => choose(option.value)}
                    className="gap-2 text-xs"
                  >
                    <Check
                      size={12}
                      className={cn('shrink-0', value === option.value ? 'opacity-100' : 'opacity-0')}
                    />
                    {option.icon}
                    <span className="flex min-w-0 flex-col">
                      <span className="truncate">{option.label}</span>
                      {/* Not drawn in the flex column; keeps "label hint" two words in the option's accessible name. */}
                      {' '}
                      {option.hint && (
                        <span className="flex items-center gap-1 truncate text-[10px] text-muted-foreground">
                          {option.hintIcon}
                          {option.hint}
                        </span>
                      )}
                    </span>
                  </CommandItem>
                ))}
              </CommandGroup>
            ))}
          </CommandList>
        </Command>
      </PopoverContent>
    </Popover>
  );
};
