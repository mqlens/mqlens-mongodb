import { describe, expect, it } from 'vitest';
import { clusterPoints, geoFields, geoFeatures } from '../geo';

const point = (lng: number, lat: number) => ({ type: 'Point', coordinates: [lng, lat] });

describe('geoFields', () => {
  it('finds GeoJSON at any depth, the most common field first', () => {
    const docs = [
      { _id: 1, home: point(1, 2), stop: { at: point(3, 4) } },
      { _id: 2, stop: { at: point(5, 6) } },
    ];
    expect(geoFields(docs)).toEqual(['stop.at', 'home']);
  });

  it('puts GeoJSON before number pairs, which may not be places at all', () => {
    const docs = [{ range: [1, 2], loc: point(1, 2) }, { range: [3, 4] }];
    expect(geoFields(docs)).toEqual(['loc', 'range']);
  });

  it('reads named longitude and latitude, but not other pairs or values off the globe', () => {
    expect(geoFields([{ a: { lng: 1, lat: 2 } }, { b: { longitude: 1, latitude: 2 } }])).toEqual(['a', 'b']);
    expect(geoFields([{ size: { w: 1, h: 2 }, big: [500, 2], tall: [1, 91], three: [1, 2, 3], words: ['a', 'b'] }])).toEqual([]);
  });

  it('ignores an object that only looks like GeoJSON', () => {
    expect(geoFields([{ a: { type: 'Point', coordinates: ['x', 1] }, b: { type: 'Polygon', coordinates: [[1, 2]] }, c: null }])).toEqual([]);
  });
});

describe('geoFeatures', () => {
  it('keeps each shape with the position of its document, and skips documents without one', () => {
    const line = { type: 'LineString', coordinates: [[0, 0], [1, 1]] };
    const docs = [{ at: point(1, 2) }, { other: 1 }, { at: line }, { at: [7, 8] }];
    expect(geoFeatures(docs, 'at')).toEqual([
      { index: 0, geometry: point(1, 2) },
      { index: 2, geometry: line },
      { index: 3, geometry: point(7, 8) },
    ]);
  });

  it('takes a collection apart, so its points can cluster with the rest', () => {
    const docs = [{ at: { type: 'GeometryCollection', geometries: [point(1, 2), { type: 'MultiPoint', coordinates: [[3, 4], [5, 6]] }] } }];
    expect(geoFeatures(docs, 'at')).toEqual([
      { index: 0, geometry: point(1, 2) },
      { index: 0, geometry: point(3, 4) },
      { index: 0, geometry: point(5, 6) },
    ]);
  });
});

describe('clusterPoints', () => {
  it('groups points that would be drawn on top of each other', () => {
    const at = [{ x: 10, y: 10 }, { x: 14, y: 12 }, { x: 200, y: 10 }];
    expect(clusterPoints(at, (p) => p, 40)).toEqual([[at[0], at[1]], [at[2]]]);
  });

  it('groups close points on either side of a grid line', () => {
    const at = [{ x: 39, y: 10 }, { x: 41, y: 10 }];
    expect(clusterPoints(at, (p) => p, 40)).toEqual([at]);
  });
});
