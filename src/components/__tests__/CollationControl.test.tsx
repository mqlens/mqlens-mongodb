import { useState } from 'react';
import { describe, it, expect, vi } from 'vitest';
import { render, screen, fireEvent } from '@testing-library/react';
import { CollationControl } from '../CollationControl';
import type { Collation } from '@/lib/collation';

function setup(initial?: Collation, blocked = false) {
  const changed = vi.fn();
  const Host = () => {
    const [value, setValue] = useState(initial);
    return (
      <CollationControl
        value={value}
        blocked={blocked}
        onChange={(next) => {
          changed(next);
          setValue(next);
        }}
      />
    );
  };
  render(<Host />);
  return changed;
}
const open = () => fireEvent.click(screen.getByTestId('collation-btn'));

describe('CollationControl', () => {
  it('chooses a locale by name, then its options', async () => {
    const changed = setup();
    open();
    expect(screen.getByTestId('collation-strength')).toBeDisabled();

    fireEvent.click(screen.getByTestId('collation-locale'));
    fireEvent.click(await screen.findByRole('option', { name: 'German de' }));
    expect(changed).toHaveBeenLastCalledWith({ locale: 'de' });

    fireEvent.change(screen.getByTestId('collation-strength'), { target: { value: '2' } });
    fireEvent.change(screen.getByTestId('collation-caseFirst'), { target: { value: 'upper' } });
    fireEvent.change(screen.getByTestId('collation-alternate'), { target: { value: 'shifted' } });
    for (const option of ['caseLevel', 'numericOrdering', 'backwards']) {
      fireEvent.click(screen.getByTestId(`collation-${option}`));
    }
    expect(changed).toHaveBeenLastCalledWith({
      locale: 'de', strength: 2, caseFirst: 'upper', alternate: 'shifted',
      caseLevel: true, numericOrdering: true, backwards: true,
    });
  });

  it('shows the active collation on its button, and clears it', () => {
    const changed = setup({ locale: 'en', strength: 2 });
    expect(screen.getByTestId('collation-btn')).toHaveTextContent('en · 2');
    open();
    fireEvent.click(screen.getByTestId('collation-clear'));
    expect(changed).toHaveBeenLastCalledWith(undefined);
    expect(screen.getByTestId('collation-btn')).not.toHaveTextContent('en');
  });

  it('puts an option back to the default of the locale', () => {
    const changed = setup({ locale: 'en', strength: 2, backwards: true });
    open();
    fireEvent.change(screen.getByTestId('collation-strength'), { target: { value: '' } });
    fireEvent.click(screen.getByTestId('collation-backwards'));
    expect(changed).toHaveBeenLastCalledWith({ locale: 'en' });
  });

  it('cannot be opened where the connection takes none, except to clear one', () => {
    setup(undefined, true);
    expect(screen.getByTestId('collation-btn')).toBeDisabled();
  });

  it('lets a loaded collation be cleared on such a connection', () => {
    setup({ locale: 'en' }, true);
    expect(screen.getByTestId('collation-btn')).toBeEnabled();
  });
});
