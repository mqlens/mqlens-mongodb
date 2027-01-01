import { describe, expect, it } from 'vitest';
import { clusterPoints, geoFeatures as featuresAt, geoFields as findFields } from '../geo';

const point = (lng: number, lat: number) => ({ type: 'Point', coordinates: [lng, lat] });

type Docs = Parameters<typeof findFields>[0];
const geoFields = (docs: Docs) => findFields(docs).map((field) => field.label);
const geoFeatures = (docs: Docs, label: string) => featuresAt(docs, findFields(docs).find((field) => field.label === label)!.id);

describe('geoFields', () => {
  it('survives a type that is not text', () => {
    expect(geoFields([{ metadata: { type: { toString: 'label' }, at: point(1, 2) } }])).toEqual(['metadata.at']);
  });

  it('finds places in lists of documents, counting each document once', () => {
    const docs = [{ stops: [{ loc: point(1, 2) }, { loc: point(3, 4) }], areas: [point(5, 6)], home: point(0, 0) }, { home: point(0, 0) }];
    expect(geoFields(docs)).toEqual(['home', 'stops.loc', 'areas']);
    expect(geoFeatures(docs, 'stops.loc')).toEqual([{ index: 0, geometry: point(1, 2) }, { index: 0, geometry: point(3, 4) }]);
    expect(geoFeatures(docs, 'areas')).toEqual([{ index: 0, geometry: point(5, 6) }]);
  });

  it('finds coordinate pairs in a list', () => {
    const docs = [{ stops: [[2, 48], [3, 49]] }];
    expect(geoFields(docs)).toEqual(['stops']);
    expect(geoFeatures(docs, 'stops')).toEqual([{ index: 0, geometry: point(2, 48) }, { index: 0, geometry: point(3, 49) }]);
  });

  it('tells a field with a dot in its name from a nested one', () => {
    const docs = [{ 'ship.to': point(1, 2), ship: { to: point(3, 4) } }];
    expect(geoFields(docs)).toEqual(['"ship.to"', 'ship.to']);
    expect(geoFeatures(docs, '"ship.to"')).toEqual([{ index: 0, geometry: point(1, 2) }]);
    expect(geoFeatures(docs, 'ship.to')).toEqual([{ index: 0, geometry: point(3, 4) }]);
  });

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

describe('geoFields in a mixed list', () => {
  it('counts a field as GeoJSON if any of its places is, whichever comes last', () => {
    const docs = [{ range: [1, 2], stops: [{ type: 'Point', coordinates: [2, 48] }, { lng: 3, lat: 49 }] }];
    expect(geoFields(docs)).toEqual(['stops', 'range']);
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
