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
  const depth = DEPTH[String(v.type)];
  if (depth === undefined || !isNested(v.coordinates, depth)) return [];
  if (v.type === 'MultiPoint') return (v.coordinates as Position[]).map((coordinates) => ({ type: 'Point', coordinates }));
  return [{ type: v.type, coordinates: v.coordinates } as Geometry];
}

/** A legacy pair: `[lng, lat]`, or an object that names the two. */
function legacyPoint(v: unknown): Geometry[] {
  const pair = isDoc(v) ? [v.lng ?? v.lon ?? v.longitude, v.lat ?? v.latitude] : v;
  return Array.isArray(pair) && pair.length === 2 && isPosition(pair) ? [{ type: 'Point', coordinates: pair }] : [];
}

const shapesOf = (v: unknown): Geometry[] => {
  const shapes = geoJsonShapes(v);
  return shapes.length > 0 ? shapes : legacyPoint(v);
};

/** Dotted paths that hold a place. GeoJSON first, as a pair of numbers may be anything; then the most common. */
export function geoFields(docs: Doc[]): string[] {
  const found = new Map<string, { geoJson: number; pairs: number }>();
  const walk = (value: Doc, prefix: string) => {
    for (const [key, child] of Object.entries(value)) {
      const path = prefix + key;
      const geoJson = geoJsonShapes(child).length > 0;
      if (geoJson || legacyPoint(child).length > 0) {
        const seen = found.get(path) ?? { geoJson: 0, pairs: 0 };
        seen[geoJson ? 'geoJson' : 'pairs'] += 1;
        found.set(path, seen);
      } else if (isDoc(child)) {
        walk(child, `${path}.`);
      }
    }
  };
  docs.forEach((doc) => walk(doc, ''));
  return [...found.entries()]
    .sort(([, a], [, b]) => b.geoJson - a.geoJson || b.pairs - a.pairs)
    .map(([path]) => path);
}

/** Every shape at `path`, in page order. */
export function geoFeatures(docs: Doc[], path: string): GeoFeature[] {
  const keys = path.split('.');
  return docs.flatMap((doc, index) => {
    const value = keys.reduce<unknown>((at, key) => (isDoc(at) ? at[key] : undefined), doc);
    return shapesOf(value).map((geometry) => ({ index, geometry }));
  });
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
