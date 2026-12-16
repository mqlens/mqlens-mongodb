import { describe, it, expect, vi } from 'vitest';
import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import { Combobox } from '../ui/combobox';

const options = [
  { value: 'sales.orders', label: 'orders', hint: 'sales' },
  { value: 'sales.users', label: 'users', hint: 'sales' },
  { value: 'archive.orders', label: 'orders', hint: 'archive' },
];

const renderBox = (onChange = vi.fn(), value: string | null = null) => {
  render(
    <Combobox
      options={options}
      value={value}
      onChange={onChange}
      placeholder="All collections"
      searchPlaceholder="Search collections…"
      emptyMessage="No collection matches"
      emptyOptionLabel="All collections"
      data-testid="box"
    />
  );
  return onChange;
};

describe('Combobox', () => {
  it('shows the placeholder until something is chosen', () => {
    renderBox();
    expect(screen.getByTestId('box')).toHaveTextContent('All collections');
  });

  it('shows the chosen option, not the placeholder', () => {
    renderBox(vi.fn(), 'sales.users');
    expect(screen.getByTestId('box')).toHaveTextContent('users');
  });

  it('filters as you type', async () => {
    renderBox();
    fireEvent.click(screen.getByTestId('box'));

    fireEvent.change(await screen.findByPlaceholderText('Search collections…'), {
      target: { value: 'users' },
    });

    expect(await screen.findByText('users')).toBeInTheDocument();
    // The two `orders` entries are filtered out — this is the whole reason a
    // native select was not good enough.
    expect(screen.queryAllByText('orders')).toHaveLength(0);
  });

  it('searches the hint too, so same-named collections can be told apart', async () => {
    renderBox();
    fireEvent.click(screen.getByTestId('box'));

    fireEvent.change(await screen.findByPlaceholderText('Search collections…'), {
      target: { value: 'archive' },
    });

    expect(await screen.findByText('archive')).toBeInTheDocument();
    expect(screen.queryByText('sales')).toBeNull();
  });

  it('reports the chosen value', async () => {
    const onChange = renderBox();
    fireEvent.click(screen.getByTestId('box'));
    fireEvent.click(await screen.findByText('users'));

    expect(onChange).toHaveBeenCalledWith('sales.users');
  });

  it('clears the selection through the empty option', async () => {
    const onChange = renderBox(vi.fn(), 'sales.users');
    fireEvent.click(screen.getByTestId('box'));
    // The trigger also renders the label, so pick the one inside the list.
    const items = await screen.findAllByText('All collections');
    fireEvent.click(items[items.length - 1]);

    expect(onChange).toHaveBeenCalledWith(null);
  });

  it('says so when nothing matches', async () => {
    renderBox();
    fireEvent.click(screen.getByTestId('box'));
    fireEvent.change(await screen.findByPlaceholderText('Search collections…'), {
      target: { value: 'zzz' },
    });

    expect(await screen.findByText('No collection matches')).toBeInTheDocument();
  });

  it('heads each group of options with its name', async () => {
    render(
      <Combobox
        options={[
          { value: '$match', label: '$match', group: 'Filtering' },
          { value: '$group', label: '$group', group: 'Grouping' },
        ]}
        value="$match"
        onChange={vi.fn()}
        placeholder="Stage"
        searchPlaceholder="Search stages…"
        emptyMessage="No stage matches"
        data-testid="box"
      />
    );
    fireEvent.click(screen.getByTestId('box'));

    expect(await screen.findByText('Filtering')).toBeInTheDocument();
    expect(screen.getByText('Grouping')).toBeInTheDocument();
  });

  it('picks the best match on Enter even when a weaker one sits in an earlier group', async () => {
    const onChange = vi.fn();
    render(
      <Combobox
        options={[
          { value: '$project', label: '$project', hint: 'Reshapes documents: include, exclude or compute fields', group: 'Filtering' },
          { value: '$sort', label: '$sort', hint: 'Orders documents by one or more fields', group: 'Ordering' },
        ]}
        value="$project"
        onChange={onChange}
        placeholder="Stage"
        searchPlaceholder="Search stages…"
        emptyMessage="No stage matches"
        data-testid="box"
      />
    );
    fireEvent.click(screen.getByTestId('box'));
    const input = await screen.findByPlaceholderText('Search stages…');
    fireEvent.change(input, { target: { value: '$sort' } });
    fireEvent.keyDown(input, { key: 'Enter' });

    expect(onChange).toHaveBeenCalledWith('$sort');
  });

  describe('focus after the list closes', () => {
    const renderFocusBox = (focusAfterChoose: () => void) => {
      render(
        <>
          <Combobox
            options={options}
            value={null}
            onChange={vi.fn()}
            placeholder="All collections"
            searchPlaceholder="Search collections…"
            emptyMessage="No collection matches"
            focusAfterChoose={focusAfterChoose}
            data-testid="box"
          />
          <input data-testid="elsewhere" />
        </>
      );
    };

    it('hands focus on after a choice, instead of back to the trigger', async () => {
      const focusAfterChoose = vi.fn(() => screen.getByTestId('elsewhere').focus());
      renderFocusBox(focusAfterChoose);
      fireEvent.click(screen.getByTestId('box'));
      fireEvent.click(await screen.findByText('users'));

      await waitFor(() => expect(focusAfterChoose).toHaveBeenCalledTimes(1));
      expect(screen.getByTestId('elsewhere')).toHaveFocus();
    });

    it('returns focus to the trigger when closed without a choice', async () => {
      const focusAfterChoose = vi.fn();
      renderFocusBox(focusAfterChoose);
      fireEvent.click(screen.getByTestId('box'));
      fireEvent.keyDown(await screen.findByPlaceholderText('Search collections…'), { key: 'Escape' });

      await waitFor(() => expect(screen.getByTestId('box')).toHaveFocus());
      expect(focusAfterChoose).not.toHaveBeenCalled();
    });
  });
});
