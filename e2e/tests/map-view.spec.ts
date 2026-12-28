import type { Page } from '@playwright/test';
import { test, expect, type App } from '../fixtures';
import { connectStaging, openCollection, STAGING_URI, view } from '../helpers';

// The map view (#210): results that hold a place, drawn over a world outline
// that ships with the app.

const point = (lng: number, lat: number) => ({ type: 'Point', coordinates: [lng, lat] });
const SHOPS = [
  { _id: 1, name: 'Paris Nord', loc: point(2.35, 48.88) },
  { _id: 2, name: 'Paris Sud', loc: point(2.33, 48.82) },
  { _id: 3, name: 'Tokyo', loc: point(139.7, 35.7), home: point(135.5, 34.7) },
  { _id: 4, name: 'Delivery area', loc: { type: 'Polygon', coordinates: [[[-10, 35], [-10, 44], [3, 44], [3, 35], [-10, 35]]] } },
  { _id: 5, name: 'Online' },
];

async function openMap(app: App, page: Page) {
  await connectStaging(app, page, { servers: { [STAGING_URI]: { databases: { retail: { shops: { docs: SHOPS } } } } } });
  await openCollection(page, 'retail', 'shops');
  await expect(view(page)).toContainText('Paris Nord');
  await view(page).getByRole('button', { name: 'Map', exact: true }).click();
  const map = view(page).getByTestId('map-view');
  await expect(map.locator('path.map-land')).toHaveCount(1);
  return map;
}

test.describe('Map view', () => {
  test('groups close places, splits them on a click, and opens a document to edit', async ({ app, page }) => {
    const asked: string[] = [];
    page.on('request', (request) => asked.push(new URL(request.url()).hostname));
    const map = await openMap(app, page);
    await expect(map).toContainText('4 of 5 documents');
    await expect(map.locator('path.map-shape')).toHaveCount(1);

    await map.locator('.map-cluster', { hasText: '2' }).click();
    await expect(map.locator('.map-cluster')).toHaveCount(0);
    await map.locator('.map-point').first().click();
    const selection = map.getByTestId('map-selection');
    await expect(selection).toContainText('Paris');
    await selection.getByRole('button', { name: 'Edit document' }).click();
    await expect(page.getByRole('dialog')).toBeVisible();
    // Nothing about the data went anywhere but the app itself.
    expect(asked.filter((host) => host !== 'localhost')).toEqual([]);
  });

  test('shows streets only when asked, through the app and with credit', async ({ app, page }) => {
    const map = await openMap(app, page);
    expect(await app.calls('map_tile')).toHaveLength(0);
    await map.getByLabel('Street map').check();
    await expect(map.locator('.leaflet-tile-loaded').first()).toBeVisible();
    await map.getByRole('button', { name: /OpenStreetMap contributors/ }).click();
    await map.getByLabel('Street map').uncheck();
    await expect(map.locator('.leaflet-tile')).toHaveCount(0);
  });

  test('opens an area, and can show another field', async ({ app, page }) => {
    const map = await openMap(app, page);
    await map.locator('path.map-shape').click();
    await expect(map.getByTestId('map-selection')).toContainText('Delivery area');
    await map.getByRole('button', { name: 'Close', exact: true }).click();
    await expect(map.getByTestId('map-selection')).toHaveCount(0);

    await map.getByLabel('Location field').selectOption('home');
    await expect(map).toContainText('1 of 5 documents');
    await expect(map.locator('.map-point')).toHaveCount(1);
    await expect(map.locator('path.map-shape')).toHaveCount(0);
  });
});
