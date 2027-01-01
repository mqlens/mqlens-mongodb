import React, { useEffect, useMemo, useRef, useState } from 'react';
import L from 'leaflet';
import 'leaflet/dist/leaflet.css';
import { invoke } from '@tauri-apps/api/core';
import { openUrl } from '@tauri-apps/plugin-opener';
import { EJSON } from 'bson';
import { Edit, X } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/components/ui/button';
import { updateBehaviorSettings, useBehaviorSettings } from '../lib/behaviorSettings';
import { clusterPoints, geoFeatures, geoFields, type GeoFeature } from '../lib/geo';

interface MapViewProps {
  documents: Record<string, any>[];
  /** Takes the document's place in `documents`. Omit where it can't be edited: it is still shown. */
  onEditDocument?: (index: number) => void;
}

const CLUSTER_PX = 28;
const MAX_ZOOM = 18;
type PointFeature = GeoFeature & { geometry: { type: 'Point' } };
const isPoint = (f: GeoFeature): f is PointFeature => f.geometry.type === 'Point';
const latLng = (f: PointFeature) => L.latLng(f.geometry.coordinates[1], f.geometry.coordinates[0]);

/** OpenStreetMap tiles, fetched by the backend: its usage policy wants a User-Agent the webview can't set. */
class StreetTiles extends L.GridLayer {
  constructor(private readonly onFail: (reason: string) => void) {
    super({ maxZoom: MAX_ZOOM });
  }

  createTile(coords: L.Coords, done: L.DoneCallback): HTMLElement {
    const img = document.createElement('img');
    img.alt = '';
    invoke<ArrayBuffer>('map_tile', { z: coords.z, x: coords.x, y: coords.y }).then(
      (png) => {
        const url = URL.createObjectURL(new Blob([png], { type: 'image/png' }));
        img.onload = img.onerror = () => URL.revokeObjectURL(url);
        img.src = url;
        done(undefined, img);
      },
      (reason) => {
        this.onFail(String(reason));
        done(new Error(String(reason)), img);
      },
    );
    return img;
  }
}

/**
 * The results as places on a map (#210). The background is an outline of the
 * world that ships with the app, so nothing about the data leaves the computer
 * unless the user turns on the street map.
 */
export const MapView: React.FC<MapViewProps> = ({ documents, onEditDocument }) => {
  const { t } = useTranslation('documents');
  const fields = useMemo(() => geoFields(documents), [documents]);
  const [chosen, setChosen] = useState<string>();
  const field = chosen !== undefined && fields.some((f) => f.id === chosen) ? chosen : fields[0]?.id;
  const features = useMemo(() => (field === undefined ? [] : geoFeatures(documents, field)), [documents, field]);
  const [selected, setSelected] = useState<number[]>([]);
  const container = useRef<HTMLDivElement>(null);
  const [map, setMap] = useState<L.Map>();
  const hasMap = field !== undefined;
  const { streetMap } = useBehaviorSettings();
  const [tileError, setTileError] = useState<string>();

  useEffect(() => {
    if (!hasMap || !container.current) return;
    const created = L.map(container.current, { maxZoom: MAX_ZOOM, attributionControl: false, worldCopyJump: true }).setView([20, 0], 1);
    L.control.scale().addTo(created);
    // Under the tile pane (200), so street tiles cover it and a missing one shows it.
    created.createPane('outline').style.zIndex = '100';
    let live = true;
    void import('../assets/world-outline.json').then(({ default: world }) => {
      if (!live) return;
      const outline = (data: unknown, className: string) =>
        L.geoJSON(data as GeoJSON.GeometryObject, { pane: 'outline', interactive: false, style: { className } }).addTo(created);
      outline(world.land, 'map-land');
      outline(world.borders, 'map-borders');
    });
    const resized = new ResizeObserver(() => created.invalidateSize());
    resized.observe(container.current);
    setMap(created);
    return () => {
      live = false;
      resized.disconnect();
      created.remove();
      setMap(undefined);
    };
  }, [hasMap]);

  useEffect(() => {
    setSelected([]);
    if (!map || features.length === 0) return;
    const points = features.filter(isPoint);
    const shapes = L.featureGroup(
      features
        .filter((f) => !isPoint(f))
        .map((f) =>
          L.geoJSON(f.geometry as GeoJSON.GeometryObject, { style: { className: 'map-shape' } }).on('click', () => setSelected([f.index])),
        ),
    ).addTo(map);
    const markers = L.layerGroup().addTo(map);
    const indexes = (group: PointFeature[]) => [...new Set(group.map((f) => f.index))];
    // Close points share a marker that says how many; zooming in splits them.
    const drawMarkers = () => {
      markers.clearLayers();
      for (const group of clusterPoints(points, (f) => map.project(latLng(f)), CLUSTER_PX)) {
        const bounds = L.latLngBounds(group.map(latLng));
        const many = group.length > 1;
        L.marker(many ? bounds.getCenter() : latLng(group[0]), {
          icon: L.divIcon({ className: many ? 'map-cluster' : 'map-point', html: many ? String(group.length) : '', iconSize: many ? [28, 28] : [14, 14] }),
          alt: t('mapView.marker', { count: group.length }),
        })
          .on('click', () => {
            const onePlace = bounds.getSouthWest().equals(bounds.getNorthEast());
            if (many && !onePlace && map.getZoom() < MAX_ZOOM) map.fitBounds(bounds, { padding: [40, 40] });
            else setSelected(indexes(group));
          })
          .addTo(markers);
      }
    };
    const all = L.latLngBounds(points.map(latLng));
    if (shapes.getLayers().length > 0) all.extend(shapes.getBounds());
    map.fitBounds(all, { padding: [40, 40], maxZoom: 10, animate: false });
    drawMarkers();
    map.on('zoomend', drawMarkers);
    return () => {
      map.off('zoomend', drawMarkers);
      shapes.remove();
      markers.remove();
    };
  }, [map, features, t]);

  useEffect(() => {
    setTileError(undefined);
    if (!map || !streetMap) return;
    const tiles = new StreetTiles(setTileError).addTo(map);
    return () => void tiles.remove();
  }, [map, streetMap]);

  if (!hasMap) {
    return (
      <div className="flex flex-1 items-center justify-center p-8 text-muted-foreground" data-testid="map-view">
        {t('mapView.empty')}
      </div>
    );
  }

  return (
    <div className="flex min-h-0 min-w-0 flex-1 flex-col" data-testid="map-view">
      <div className="flex items-center gap-3 border-b border-border px-3 py-2 text-[11px] text-muted-foreground">
        <label className="flex items-center gap-1">
          {t('mapView.field')}
          <select
            value={field}
            onChange={(e) => setChosen(e.target.value)}
            className="h-7 max-w-[240px] rounded-md border border-input bg-background px-2 font-mono text-[11px] text-foreground"
          >
            {fields.map(({ id, label }) => (
              <option key={id} value={id}>
                {label}
              </option>
            ))}
          </select>
        </label>
        <span>{t('mapView.shown', { shown: new Set(features.map((f) => f.index)).size, total: documents.length })}</span>
        {tileError && (
          <span role="alert" className="min-w-0 truncate text-destructive" title={tileError}>
            {tileError}
          </span>
        )}
        <label className="ml-auto flex shrink-0 items-center gap-1.5" title={t('mapView.streetMapHint')}>
          <input type="checkbox" checked={streetMap} onChange={(e) => updateBehaviorSettings({ streetMap: e.target.checked })} />
          {t('mapView.streetMap')}
        </label>
        {streetMap && (
          <button type="button" className="shrink-0 underline" onClick={() => void openUrl('https://www.openstreetmap.org/copyright')}>
            {t('mapView.attribution')}
          </button>
        )}
      </div>
      <div className="flex min-h-0 flex-1">
        {/* isolate: Leaflet's own z-indexes would otherwise cover the app's menus. */}
        <div ref={container} className="map-canvas isolate min-w-0 flex-1" data-testid="map-canvas" />
        {selected.length > 0 && (
          <div className="flex w-[340px] shrink-0 flex-col border-l border-border" data-testid="map-selection">
            <div className="flex items-center justify-between border-b border-border px-3 py-1.5 text-[11px] text-muted-foreground">
              {t('mapView.selected', { count: selected.length })}
              <Button variant="ghost" size="icon" className="h-6 w-6" aria-label={t('mapView.close')} onClick={() => setSelected([])}>
                <X size={12} />
              </Button>
            </div>
            <div className="min-h-0 flex-1 overflow-auto">
              {selected.map((index) => (
                <div key={index} className="border-b border-border p-3">
                  <pre className="whitespace-pre-wrap break-all font-mono text-[11px]">{EJSON.stringify(documents[index], undefined, 2)}</pre>
                  {onEditDocument && (
                    <Button variant="outline" size="sm" className="mt-2 h-7 text-[11px]" onClick={() => onEditDocument(index)}>
                      <Edit size={12} /> {t('dataGrid.actions.editDocument')}
                    </Button>
                  )}
                </div>
              ))}
            </div>
          </div>
        )}
      </div>
    </div>
  );
};
