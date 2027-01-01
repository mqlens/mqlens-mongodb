// Finds places in result documents for the map view (#210): GeoJSON, and the
// legacy coordinate pairs a 2d index takes.

export type Position = [number, number, ...number[]];
export type Geometry =
  | { type: 'Point'; coordinates: Position }
  | { type: 'LineString'; coordinates: Position[] }
  | { type: 'Polygon' | 'MultiLineString'; coordinates: Position[][] }
  | { type: 'MultiPolygon'; coordinates: Position[][][] };

/** One shape, and which document of the page it came from. */
export interface GeoFeature {
  index: number;
  geometry: Geometry;
}

type Doc = Record<string, unknown>;

const isDoc = (v: unknown): v is Doc =>
  typeof v === 'object' && v !== null && !Array.isArray(v) && !('_bsontype' in v) && !(v instanceof Date);

const isPosition = (v: unknown): v is Position =>
  Array.isArray(v) && v.length >= 2 && v.every((n) => Number.isFinite(n)) && Math.abs(v[0]) <= 180 && Math.abs(v[1]) <= 90;

/** Positions nested `depth` arrays deep, none of the arrays empty. */
const isNested = (v: unknown, depth: number): boolean =>
  depth === 0 ? isPosition(v) : Array.isArray(v) && v.length > 0 && v.every((item) => isNested(item, depth - 1));

const DEPTH: Record<string, number> = { Point: 0, MultiPoint: 1, LineString: 1, MultiLineString: 2, Polygon: 2, MultiPolygon: 3 };

/** The shapes in a GeoJSON value; none if it isn't one. */
function geoJsonShapes(v: unknown): Geometry[] {
  if (!isDoc(v)) return [];
  if (v.type === 'GeometryCollection') return Array.isArray(v.geometries) ? v.geometries.flatMap(geoJsonShapes) : [];
  const depth = typeof v.type === 'string' ? DEPTH[v.type] : undefined;
  if (depth === undefined || !isNested(v.coordinates, depth)) return [];
  if (v.type === 'MultiPoint') return (v.coordinates as Position[]).map((coordinates) => ({ type: 'Point', coordinates }));
  return [{ type: v.type, coordinates: v.coordinates } as Geometry];
}

/** A legacy pair: `[lng, lat]`, or an object that names the two. */
function legacyPoint(v: unknown): Geometry[] {
  const pair = isDoc(v) ? [v.lng ?? v.lon ?? v.longitude, v.lat ?? v.latitude] : v;
  return Array.isArray(pair) && pair.length === 2 && isPosition(pair) ? [{ type: 'Point', coordinates: pair }] : [];
}

interface Place {
  keys: string[];
  shapes: Geometry[];
  geoJson: boolean;
}

/** Every place in a document, those in lists included. A list adds no key of its own. */
function placesIn(value: unknown, keys: string[] = []): Place[] {
  const geoJson = geoJsonShapes(value);
  const shapes = geoJson.length > 0 ? geoJson : legacyPoint(value);
  if (keys.length > 0 && shapes.length > 0) return [{ keys, shapes, geoJson: geoJson.length > 0 }];
  if (Array.isArray(value)) return value.flatMap((item) => placesIn(item, keys));
  if (!isDoc(value)) return [];
  // GeoJSON that didn't hold up: its coordinates are not a list of places.
  const broken = keys.length > 0 && typeof value.type === 'string' && typeof DEPTH[value.type] === 'number';
  return Object.entries(value).flatMap(([key, child]) => (broken && key === 'coordinates' ? [] : placesIn(child, [...keys, key])));
}

/** A field that holds places. The label is for reading; only the id tells `{"a.b": …}` from `{a: {b: …}}`. */
export interface GeoField {
  id: string;
  label: string;
}

const idOf = (keys: string[]) => JSON.stringify(keys);

/** The fields that hold a place. GeoJSON first, as a pair of numbers may be anything; then the most common. */
export function geoFields(docs: Doc[]): GeoField[] {
  const found = new Map<string, GeoField & { geoJson: number; pairs: number }>();
  for (const doc of docs) {
    // Once per document, however long its lists are. The last one counts, so GeoJSON goes last.
    const places = placesIn(doc).sort((a, b) => Number(a.geoJson) - Number(b.geoJson));
    for (const [id, { keys, geoJson }] of new Map(places.map((place) => [idOf(place.keys), place]))) {
      const label = keys.map((key) => (key.includes('.') ? JSON.stringify(key) : key)).join('.');
      const seen = found.get(id) ?? { id, label, geoJson: 0, pairs: 0 };
      seen[geoJson ? 'geoJson' : 'pairs'] += 1;
      found.set(id, seen);
    }
  }
  return [...found.values()].sort((a, b) => b.geoJson - a.geoJson || b.pairs - a.pairs).map(({ id, label }) => ({ id, label }));
}

/** Every shape in the field with this id, in page order. */
export function geoFeatures(docs: Doc[], id: string): GeoFeature[] {
  return docs.flatMap((doc, index) =>
    placesIn(doc)
      .filter((place) => idOf(place.keys) === id)
      .flatMap((place) => place.shapes.map((geometry) => ({ index, geometry }))),
  );
}

/**
 * Groups what would be drawn within `radius` pixels of a group's first point.
 * ponytail: compares each point with every group, fine for a page of results;
 * use a grid index if pages grow past a few thousand points.
 */
export function clusterPoints<T>(points: T[], place: (point: T) => { x: number; y: number }, radius: number): T[][] {
  const groups: { x: number; y: number; members: T[] }[] = [];
  for (const point of points) {
    const { x, y } = place(point);
    const near = groups.find((g) => Math.hypot(g.x - x, g.y - y) <= radius);
    if (near) near.members.push(point);
    else groups.push({ x, y, members: [point] });
  }
  return groups.map((g) => g.members);
}
