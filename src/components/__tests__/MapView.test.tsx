import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import '../../lib/i18n';
import { MapView } from '../MapView';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

const at = (name: string, lng: number, lat: number) => ({ name, loc: { type: 'Point', coordinates: [lng, lat] } });
const show = (documents: Record<string, unknown>[], onEditDocument?: (index: number) => void) =>
  render(<MapView documents={documents} onEditDocument={onEditDocument} />);
const markers = () => document.querySelectorAll('.leaflet-marker-icon');

describe('MapView', () => {
  beforeEach(() => {
    localStorage.clear();
    vi.mocked(invoke).mockReset().mockResolvedValue(new ArrayBuffer(3));
    URL.createObjectURL = vi.fn(() => 'blob:tile');
    URL.revokeObjectURL = vi.fn();
  });

  it('asks for map tiles only once the street map is turned on, and remembers that', async () => {
    const { unmount } = show([at('Paris', 2.35, 48.85)]);
    await waitFor(() => expect(markers()).toHaveLength(1));
    expect(invoke).not.toHaveBeenCalled();
    expect(screen.queryByText(/OpenStreetMap contributors/)).toBeNull();

    fireEvent.click(screen.getByLabelText('Street map'));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith('map_tile', { z: 10, x: expect.any(Number), y: expect.any(Number) }));
    expect(screen.getByText(/OpenStreetMap contributors/)).toBeInTheDocument();
    unmount();

    show([at('Paris', 2.35, 48.85)]);
    expect(screen.getByLabelText('Street map')).toBeChecked();
    fireEvent.click(screen.getByLabelText('Street map'));
    expect(screen.queryByText(/OpenStreetMap contributors/)).toBeNull();
  });

  it('says why when the street map cannot be loaded', async () => {
    vi.mocked(invoke).mockRejectedValue('Map tile refused: 403 Forbidden');
    show([at('Paris', 2.35, 48.85)]);
    fireEvent.click(screen.getByLabelText('Street map'));
    expect(await screen.findByRole('alert')).toHaveTextContent('403 Forbidden');
  });

  it('says so when no document has a place', () => {
    show([{ name: 'a' }]);
    expect(screen.getByTestId('map-view')).toHaveTextContent('No locations');
  });

  it('draws a marker for each place, and opens its document on a click', async () => {
    const edit = vi.fn();
    const docs = [at('Paris', 2.35, 48.85), at('Tokyo', 139.7, 35.7)];
    show(docs, edit);
    await waitFor(() => expect(markers()).toHaveLength(2));

    fireEvent.click(markers()[1]);
    expect(await screen.findByTestId('map-selection')).toHaveTextContent('Tokyo');
    expect(screen.getByTestId('map-selection')).not.toHaveTextContent('Paris');
    fireEvent.click(screen.getByRole('button', { name: 'Edit document' }));
    expect(edit).toHaveBeenCalledWith(1);
  });

  it('shows a document but offers no edit when it cannot be edited', async () => {
    show([at('Paris', 2.35, 48.85)]);
    await waitFor(() => expect(markers()).toHaveLength(1));
    fireEvent.click(markers()[0]);
    expect(await screen.findByTestId('map-selection')).toHaveTextContent('Paris');
    expect(screen.queryByRole('button', { name: 'Edit document' })).toBeNull();
  });

  it('counts places too close to tell apart in one marker, and lists them all', async () => {
    show([at('One', 2, 48), at('Two', 2, 48), at('Three', 2, 48)]);
    await waitFor(() => expect(markers()).toHaveLength(1));
    expect(markers()[0]).toHaveTextContent('3');
    fireEvent.click(markers()[0]);
    const panel = await screen.findByTestId('map-selection');
    for (const name of ['One', 'Two', 'Three']) expect(panel).toHaveTextContent(name);
  });

  it('draws lines and areas as shapes', async () => {
    show([
      { a: { type: 'Polygon', coordinates: [[[0, 0], [10, 0], [10, 10], [0, 0]]] } },
      { a: { type: 'LineString', coordinates: [[20, 20], [30, 30]] } },
    ]);
    await waitFor(() => expect(document.querySelectorAll('path.map-shape')).toHaveLength(2));
    expect(markers()).toHaveLength(0);
  });

  it('switches to another field that holds places', async () => {
    show([{ from: { type: 'Point', coordinates: [1, 1] }, to: { type: 'Point', coordinates: [50, 50] } }, { from: { type: 'Point', coordinates: [90, 1] } }]);
    await waitFor(() => expect(markers()).toHaveLength(2));
    await act(async () => fireEvent.change(screen.getByLabelText('Location field'), { target: { value: screen.getByRole<HTMLOptionElement>('option', { name: 'to' }).value } }));
    await waitFor(() => expect(markers()).toHaveLength(1));
    expect(screen.getByTestId('map-view')).toHaveTextContent('1 of 2 documents');
  });
});
