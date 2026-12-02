import { describe, expect, it } from 'vitest';
import type { ClearItem, SessionRow } from './bindings.ts';
import { ago, gb, heroTitle, itemLabel, sessionLine, span, waited } from './format.ts';

const GB = 2 ** 30;
const MIN = 60_000;

describe('format', () => {
  it('writes memory in binary gigabytes', () => {
    expect(gb(6.4 * GB)).toBe('6.4 GB');
    expect(gb(0.1 * GB)).toBe('0.1 GB');
    expect(gb(30 * 2 ** 20)).toBe('30 MB');
    expect(gb(0)).toBe('0.0 GB');
  });

  it('writes waits, spans and ages', () => {
    expect(waited(40_000)).toBe('40 s');
    expect(waited(150_000)).toBe('2 min');
    expect(span(45 * MIN)).toBe('45 min');
    expect(span(130 * MIN)).toBe('2 h 10 min');
    expect(span(120 * MIN)).toBe('2 h');
    expect(ago(5 * 60 * MIN)).toBe('5 h ago');
    expect(ago(30 * 60 * MIN)).toBe('yesterday');
    expect(ago(3 * 24 * 60 * MIN)).toBe('3 d ago');
  });

  it('titles the hero', () => {
    const memory = { total: 32 * GB, free: 6.4 * GB, sessions: [], left_over: 0, other: 0 };
    expect(heroTitle({ full: false, held: [], memory })).toBe('6.4 GB free');
    expect(heroTitle({ full: true, held: [], memory })).toBe('Full');
    const one = { id: 1, command: 'vitest run', session: null, since: 0 };
    expect(heroTitle({ full: true, held: [one, { ...one, id: 2 }], memory })).toBe('Full · 2 waiting');
  });

  it('describes a session by its work, then idleness', () => {
    const now = 1_000_000_000_000;
    const s: SessionRow = {
      id: 'a',
      name: { repo: 'acme-api', worktree: null },
      title: null,
      agent: 'claude_code',
      busy: null,
      idle_since: null,
      memory: 0,
      cpu_percent: 0,
      groups: [],
    };
    expect(sessionLine(s, now)).toBe('Claude Code · working');
    expect(sessionLine({ ...s, idle_since: now - 25 * MIN }, now)).toBe('Claude Code · idle 25 min');
    expect(sessionLine({ ...s, busy: 'test_runner', idle_since: now }, now)).toBe('Claude Code · running tests');
  });

  it('names Clear sheet items', () => {
    const item = (extra: Partial<ClearItem>): ClearItem => ({
      category: 'other',
      name: '',
      idle_copy: false,
      port: null,
      count: 1,
      memory: 0,
      selected: true,
      foreign: false,
      targets: [],
      ...extra,
    });
    expect(itemLabel(item({ category: 'mcp_server', idle_copy: true }))).toBe('Duplicate MCP servers');
    expect(itemLabel(item({ category: 'browser', name: 'Headless Chrome' }))).toBe('Headless Chrome');
    expect(itemLabel(item({ category: 'test_runner', name: 'vitest' }))).toBe('vitest');
  });
});
