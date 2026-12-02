// Made-up data for the development preview and `OVERHEAD_DEMO`: the states of
// the approved mockup on a 32 GB Mac. Nothing here touches the machine.

import type {
  ClearItem,
  ClearSheet,
  Cleared,
  Name,
  ProcessGroup,
  SessionRow,
  SettingsView,
  TimelineEvent,
  TimelineView,
  View,
} from '../bindings.ts';

const GB = 2 ** 30;
const g = (n: number) => Math.round(n * GB);
const MIN = 60_000;

export const NOW = new Date(2026, 11, 2, 9, 41, 0).getTime();

export const STATES = ['calm', 'full', 'paused', 'session', 'clear', 'permissions', 'cleared', 'loading', 'empty'] as const;
export type DemoState = (typeof STATES)[number];

const name = (repo: string, worktree: string | null = null): Name => ({ repo, worktree });
const acme = name('acme-api');
const web = name('web-console', 'fix-nav-dropdown');
const billing = name('billing-worker');
const docs = name('docs-site');

const group = (category: ProcessGroup['category'], names: string[], memory: number, cpu: number, ports: number[] = []): ProcessGroup => ({
  category,
  names,
  ports,
  memory: g(memory),
  cpu_percent: cpu,
});

function sessions(mem: number[], cpu: number[], busy: boolean): SessionRow[] {
  const base: Omit<SessionRow, 'memory' | 'cpu_percent' | 'groups'>[] = [
    { id: 'claude-4242', name: acme, title: 'Fix flaky checkout tests', agent: 'claude_code', busy: 'test_runner', idle_since: null },
    { id: 'codex-3907', name: web, title: 'fix-nav-dropdown', agent: 'codex', busy: busy ? 'build' : null, idle_since: null },
    { id: 'claude-5120', name: billing, title: 'Retry failed invoice webhooks', agent: 'claude_code', busy: busy ? 'type_check' : null, idle_since: null },
    { id: 'codex-6001', name: docs, title: null, agent: 'codex', busy: null, idle_since: NOW - 25 * MIN },
  ];
  return mem.map((m, i) => {
    const row = base[i]!;
    const groups =
      i === 0
        ? [
            group('agent', ['claude'], 3.4, 12),
            group('test_runner', ['vitest'], 3.9, 8),
            group('mcp_server', ['github', 'postgres', 'playwright'], 0.6, 1),
            group('dev_server', ['vite'], 0.4, 1, [5173]),
            group('database', ['postgres'], 0.1, 0),
          ]
        : [group('agent', [row.agent === 'codex' ? 'codex' : 'claude'], m * 0.6, cpu[i]! * 0.7), group('mcp_server', ['github'], m * 0.4, cpu[i]! * 0.3)];
    return { ...row, memory: g(m), cpu_percent: cpu[i]!, groups };
  });
}

function view(
  mem: number[],
  left: number,
  other: number,
  free: number,
  cpu: number[],
  extra: Partial<View> & { busy?: boolean } = {},
): View {
  const { busy = false, ...rest } = extra;
  return {
    taken_at: NOW,
    memory: { total: g(32), free: g(free), sessions: mem.map(g), left_over: g(left), other: g(other) },
    full: false,
    holding: true,
    held: [],
    paused: [],
    left_over: { memory: g(left), ended_sessions: 0, ended_memory: 0, idle: [] },
    sessions: sessions(mem, cpu, busy),
    ...rest,
  };
}

const held: View['held'] = [
  { id: 81231, command: 'npm install', session: docs, since: NOW - 40_000 },
  { id: 81240, command: 'vitest run', session: billing, since: NOW - 12_000 },
];

const calm = () => view([8.4, 3.9, 2.8, 1.6], 0, 8.9, 6.4, [22, 9, 4, 0]);
const full = () =>
  view([10.2, 4.6, 3.9, 0.7], 7.7, 4.1, 0.8, [58, 31, 10, 0], {
    busy: true,
    full: true,
    held,
    left_over: { memory: g(7.7), ended_sessions: 3, ended_memory: g(6.8), idle: [{ id: 'codex-docs', session: docs, memory: g(0.9) }] },
  });
const cleared = () =>
  view([10.2, 4.6, 3.9, 0.7], 0.9, 4.1, 7.6, [58, 31, 10, 0], {
    busy: true,
    left_over: { memory: g(0.9), ended_sessions: 0, ended_memory: 0, idle: [{ id: 'codex-docs', session: docs, memory: g(0.9) }] },
  });

export function demoView(state: DemoState): View | null {
  switch (state) {
    case 'loading':
      return null;
    case 'calm':
    case 'session':
      return calm();
    case 'paused':
      return view([9.0, 3.9, 3.6, 1.6], 0, 10.0, 3.9, [22, 9, 4, 0], {
        paused: [{ id: 90412, category: 'test_runner', session: acme, reason: '600 processes in 10 s', memory: g(3.1) }],
      });
    case 'cleared':
      return cleared();
    case 'empty':
      return { ...view([], 0, 7.9, 24.1, []), sessions: [] };
    default:
      return full();
  }
}

/** What the hero shows before the first sample. */
export const demoRoom = { total: g(32), available: g(6.4) };

let pid = 50_000;
function item(category: ClearItem['category'], nameText: string, count: number, memory: number, extra: Partial<ClearItem> = {}): ClearItem {
  return {
    category,
    name: nameText,
    idle_copy: false,
    port: null,
    count,
    memory: g(memory),
    selected: true,
    foreign: false,
    targets: Array.from({ length: count }, () => ({ pid: pid++, start_time: 1_764_000_000 })),
    ...extra,
  };
}

export function demoSheet(foreignPostgres = false): ClearSheet {
  const ended = (hours: number) => Math.floor((NOW - hours * 3_600_000) / 1000);
  return {
    groups: [
      {
        name: name('web-console', 'checkout-redesign'),
        alive: false,
        ended_at: ended(5),
        idle_since: null,
        items: [item('browser', 'Headless Chrome', 4, 2.0), item('dev_server', '', 1, 0.8, { port: 4200 }), item('mcp_server', '', 2, 0.3)],
      },
      {
        name: name('acme-api', 'migrate-orders'),
        alive: false,
        ended_at: ended(2),
        idle_since: null,
        items: [
          item('test_runner', 'vitest', 2, 1.4),
          item('dev_server', '', 1, 0.5, { port: 5174 }),
          item('database', 'postgres', 2, 0.3, { foreign: foreignPostgres }),
        ],
      },
      {
        name: billing,
        alive: false,
        ended_at: ended(26),
        idle_since: null,
        items: [item('mcp_server', '', 5, 1.1), item('type_check', 'tsc', 1, 0.4)],
      },
      {
        name: docs,
        alive: true,
        ended_at: null,
        idle_since: NOW - 25 * MIN,
        items: [item('mcp_server', '', 6, 0.9, { idle_copy: true, selected: false })],
      },
    ],
  };
}

export function demoCleared(bytes: number): Cleared {
  return { freed: bytes, stopped: 18, failed: 0 };
}

export function demoSettings(): SettingsView {
  return { holding: true, keep_free: g(8), keep_free_options: [g(1), g(2), g(4), g(8)], pause_runaways: true, open_at_login: true };
}

export function demoTimeline(): TimelineView {
  const end = new Date(2026, 11, 2, 14, 32, 0).getTime();
  const times = Array.from({ length: 11 }, (_, i) => end - (10 - i) * 30_000);
  const layer = (session: Name | null, values: number[], hot = false) => ({ session, values: values.map(g), hot });
  const at = (h: number, m: number, s: number) => new Date(2026, 11, 2, h, m, s).getTime();
  const events: TimelineEvent[] = [
    { kind: 'started', at: at(14, 28, 40), session: acme, category: 'test_runner', command: 'vitest' },
    { kind: 'started', at: at(14, 29, 30), session: billing, category: 'type_check', command: 'tsc' },
    { kind: 'full', at: at(14, 31, 50), session: acme, category: 'test_runner', command: 'vitest', memory: g(11) },
    { kind: 'paused', at: at(14, 31, 58), session: acme, command: 'vitest', reason: 'grew 2.0 GB in 30 s while memory was short' },
  ];
  return {
    total: g(32),
    times,
    layers: [
      layer(null, [6, 6, 6, 6.2, 6.2, 6.3, 6.3, 6.3, 6.4, 6.4, 6.4]),
      layer(docs, [1.6, 1.6, 1.6, 1.6, 1.6, 1.6, 1.6, 1.6, 1.6, 1.6, 1.6]),
      layer(billing, [2.8, 2.8, 2.9, 3.0, 3.6, 4.4, 4.6, 4.6, 4.7, 4.8, 4.9]),
      layer(web, [3.9, 3.9, 3.9, 4.0, 4.0, 4.0, 4.1, 4.1, 4.2, 4.2, 4.2]),
      layer(acme, [6.0, 6.1, 6.2, 6.4, 7.5, 9.8, 12.1, 14.0, 15.5, 16.4, 16.4], true),
    ],
    events,
  };
}
