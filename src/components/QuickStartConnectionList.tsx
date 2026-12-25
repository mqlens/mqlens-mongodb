import React, { useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { ChevronRight, Folder, FolderOpen, Loader2, Server } from 'lucide-react';
import { Badge } from '@/components/ui/badge';
import { cn } from '@/lib/utils';
import { connectionSummary, readLastConnected, type ConnectionProfile } from '../lib/connection';
import type { ConnectionGroup } from '../lib/connectionFolders';

interface QuickStartConnectionListProps {
  groups: ConnectionGroup<ConnectionProfile>[];
  activeIds: Set<string>;
  connectingId: string | null;
  onConnect: (profile: ConnectionProfile) => void;
}

/**
 * Quick Start's list view: the Connection Manager's folders and order, laid out
 * with the manager's columns, read-only. Connecting is the only action; folders
 * collapse for this view only. The headers do not sort: the order is the
 * manager's.
 */
export const QuickStartConnectionList: React.FC<QuickStartConnectionListProps> = ({
  groups,
  activeIds,
  connectingId,
  onConnect,
}) => {
  const { t } = useTranslation(['shell', 'connections']);
  const [collapsed, setCollapsed] = useState<Record<string, boolean>>({});
  // Re-read whenever the groups change (a reload or a connect elsewhere).
  const lastConnected = useMemo(() => readLastConnected(), [groups]);

  const toggle = (folderId: string, open: boolean) => setCollapsed((c) => ({ ...c, [folderId]: open }));

  const row = (p: ConnectionProfile, nested: boolean) => {
    const connected = activeIds.has(p.id);
    const connecting = connectingId === p.id;
    const disabled = connected || connecting;
    const summary = connectionSummary(p.uri);
    const security = [
      [summary.user, summary.mechanism].filter(Boolean).join(' · '),
      summary.tls ? 'TLS' : '',
      p.ssh?.enabled ? 'SSH' : '',
    ]
      .filter(Boolean)
      .join(', ');
    const at = lastConnected[p.id] ?? 0;
    const connect = () => {
      if (!disabled) onConnect(p);
    };
    // The row stays a native table row so screen readers keep the table and its
    // column headers; the keyboard and assistive tech use the Name cell's button,
    // and a pointer click anywhere on the row connects too.
    return (
      <tr
        key={p.id}
        data-testid={`qs-conn-row-${p.id}`}
        title={connected ? t('shell:connectionCard.tooltip.alreadyConnected') : t('shell:connectionCard.tooltip.connectTo', { name: p.name })}
        onClick={connect}
        className={cn(
          'border-b border-border/40 focus-within:bg-accent/60',
          connected ? 'bg-success/5' : !connecting && 'cursor-pointer hover:bg-muted/40',
        )}
      >
        <td className={cn('py-1 pr-2', nested ? 'pl-8' : 'pl-2')}>
          <button
            type="button"
            data-testid={`qs-conn-btn-${p.id}`}
            disabled={disabled}
            onClick={(e) => {
              e.stopPropagation();
              connect();
            }}
            className="flex w-full min-w-0 items-center gap-1.5 text-left outline-none disabled:cursor-default"
          >
            {p.color_tag && <span className="h-2 w-2 shrink-0 rounded-full" style={{ backgroundColor: p.color_tag }} />}
            <Server size={12} className={cn('shrink-0', connected ? 'text-success' : 'text-muted-foreground')} />
            <span className="truncate">{p.name}</span>
            {connecting && (
              <span className="flex shrink-0 items-center gap-1 text-muted-foreground">
                <Loader2 size={11} className="animate-spin" /> {t('shell:quickStart.list.connecting')}
              </span>
            )}
            {connected && (
              <Badge variant="success" className="h-4 shrink-0 px-1 text-ui-2xs">
                {t('shell:quickStart.list.connected')}
              </Badge>
            )}
          </button>
        </td>
        <td className="truncate px-2 py-1 font-mono">{summary.server}</td>
        <td className="truncate px-2 py-1">{security || t('connections:table.none')}</td>
        <td className="truncate px-2 py-1 tabular-nums text-muted-foreground">
          {at ? new Date(at).toLocaleString() : t('connections:table.never')}
        </td>
      </tr>
    );
  };

  return (
    <div className="overflow-hidden rounded-xl border border-border bg-card">
      <table data-testid="qs-connection-list" className="w-full table-fixed border-collapse text-ui-xs">
        <colgroup>
          <col className="w-[34%]" />
          <col className="w-[26%]" />
          <col className="w-[22%]" />
          <col className="w-[18%]" />
        </colgroup>
        <thead className="bg-muted/60">
          <tr className="border-b border-border text-left">
            {(['name', 'server', 'security', 'lastConnected'] as const).map((key) => (
              <th
                key={key}
                scope="col"
                className="border-r border-border/60 px-2 py-1 font-medium text-muted-foreground last:border-r-0"
              >
                {t(`connections:table.${key}`)}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {groups.map(({ folder, profiles }) => {
            if (profiles.length === 0) return null;
            if (!folder) return <React.Fragment key="root">{profiles.map((p) => row(p, false))}</React.Fragment>;
            const open = !collapsed[folder.id];
            return (
              <React.Fragment key={folder.id}>
                <tr
                  data-testid={`qs-folder-row-${folder.id}`}
                  onClick={() => toggle(folder.id, open)}
                  className="cursor-pointer border-b border-border/40 hover:bg-muted/40 focus-within:bg-accent/60"
                >
                  <td colSpan={4} className="px-2 py-1">
                    <button
                      type="button"
                      aria-expanded={open}
                      data-testid={`qs-folder-btn-${folder.id}`}
                      onClick={(e) => {
                        e.stopPropagation();
                        toggle(folder.id, open);
                      }}
                      className="flex w-full min-w-0 items-center gap-1.5 text-left outline-none"
                    >
                      <ChevronRight
                        size={12}
                        className={cn('shrink-0 text-muted-foreground transition-transform duration-150', open && 'rotate-90')}
                      />
                      {open ? (
                        <FolderOpen size={13} className="shrink-0 text-warning" />
                      ) : (
                        <Folder size={13} className="shrink-0 text-warning" />
                      )}
                      <span className="min-w-0 truncate font-medium">{folder.name}</span>
                      <span className="shrink-0 text-ui-2xs tabular-nums text-muted-foreground">({profiles.length})</span>
                    </button>
                  </td>
                </tr>
                {open && profiles.map((p) => row(p, true))}
              </React.Fragment>
            );
          })}
        </tbody>
      </table>
    </div>
  );
};
