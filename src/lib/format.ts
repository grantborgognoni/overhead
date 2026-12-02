// Words and numbers as the windows show them. Memory counts as macOS does:
// 1 GB is 2^30 bytes.

import { categoryLabel } from './bindings.ts';
import type { Agent, Category, ClearItem, Name, SessionRow, View } from './bindings.ts';

const GB = 2 ** 30;
const MB = 2 ** 20;

/** "6.4 GB", or "34 MB" when the gigabytes would round to 0.0. */
export function gb(bytes: number): string {
  if (bytes > 0 && bytes < GB / 20) return `${Math.max(1, Math.round(bytes / MB))} MB`;
  return `${(bytes / GB).toFixed(1)} GB`;
}

export function percent(cpu: number | null): string {
  return `${Math.round(cpu ?? 0)}%`;
}

/** How long something has waited: "40 s", then "3 min" from two minutes. */
export function waited(ms: number): string {
  const secs = Math.max(0, Math.floor(ms / 1000));
  return secs >= 120 ? `${Math.floor(secs / 60)} min` : `${secs} s`;
}

/** A span of minutes or more: "45 min", "2 h 10 min", "3 d". */
export function span(ms: number): string {
  const mins = Math.max(1, Math.floor(ms / 60_000));
  if (mins < 60) return `${mins} min`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return mins % 60 ? `${hours} h ${mins % 60} min` : `${hours} h`;
  return `${Math.floor(hours / 24)} d`;
}

/** "12 min ago", "5 h ago", "yesterday", "3 d ago". */
export function ago(ms: number): string {
  const hours = ms / 3_600_000;
  if (hours >= 24 && hours < 48) return 'yesterday';
  if (hours < 1) return `${Math.max(1, Math.floor(ms / 60_000))} min ago`;
  return hours < 24 ? `${Math.floor(hours)} h ago` : `${Math.floor(hours / 24)} d ago`;
}

/** "14:32", or "14:28:40" with seconds. */
export function clock(ms: number, seconds = false): string {
  const d = new Date(ms);
  const two = (n: number) => String(n).padStart(2, '0');
  const hm = `${two(d.getHours())}:${two(d.getMinutes())}`;
  return seconds ? `${hm}:${two(d.getSeconds())}` : hm;
}

export const agentLabel: Record<Agent, string> = { claude_code: 'Claude Code', codex: 'Codex' };

export { categoryLabel };

const busyLabel: Partial<Record<Category, string>> = {
  test_runner: 'running tests',
  type_check: 'type-checking',
  build: 'building',
  package_install: 'installing',
};

/** The agent and what it does now: "Claude Code · running tests", "Codex · idle 25 min" or "Claude Code · working". */
export function sessionLine(s: SessionRow, now: number): string {
  const busy = s.busy ? busyLabel[s.busy] : undefined;
  const what = busy ?? (s.idle_since !== null ? `idle ${span(now - s.idle_since)}` : 'working');
  return `${agentLabel[s.agent]} · ${what}`;
}

export function repo(name: Name | null): string {
  return name?.repo ?? 'a session';
}

/** What a Clear sheet item is called, before its count. */
export function itemLabel(item: ClearItem): string {
  switch (item.category) {
    case 'mcp_server':
      return item.idle_copy ? 'Duplicate MCP servers' : 'MCP servers';
    case 'dev_server':
      return 'Dev server';
    default:
      return item.name || categoryLabel[item.category];
  }
}

/** What went wrong, from a thrown error or a failed command. */
export function message(e: unknown): string {
  return e instanceof Error ? e.message : ((e as { message?: string }).message ?? String(e));
}

/** "Full · 2 waiting", "Full" or "6.4 GB free". */
export function heroTitle(view: Pick<View, 'full' | 'held' | 'memory'>): string {
  if (!view.full) return `${gb(view.memory.free)} free`;
  return view.held.length ? `Full · ${view.held.length} waiting` : 'Full';
}

/** The session color for the session at `index`. */
export function sessionColor(index: number): string {
  return `var(--c${Math.min(index, 5) + 1})`;
}
