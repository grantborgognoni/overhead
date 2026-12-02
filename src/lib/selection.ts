// What the Clear sheet has picked. It starts as the engine's plan picks:
// selected items on, offered items off, and another user's never on.

import type { ClearItem, ClearSheet, TargetKey } from './bindings.ts';

export type Picks = ReadonlySet<string>;
export type Check = 'on' | 'off' | 'mixed';

export const itemId = (group: number, item: number) => `${group}:${item}`;

export function initial(sheet: ClearSheet): Picks {
  const picks = new Set<string>();
  sheet.groups.forEach((g, gi) =>
    g.items.forEach((item, ii) => {
      if (item.selected && !item.foreign) picks.add(itemId(gi, ii));
    }),
  );
  return picks;
}

export function toggleItem(sheet: ClearSheet, picks: Picks, group: number, item: number): Picks {
  if (sheet.groups[group]?.items[item]?.foreign !== false) return picks;
  const next = new Set(picks);
  const id = itemId(group, item);
  if (!next.delete(id)) next.add(id);
  return next;
}

/** On when every item is picked, off when none is. Another user's items count, so a group holding one never reads as fully on. */
export function groupCheck(sheet: ClearSheet, picks: Picks, group: number): Check {
  const items = sheet.groups[group]?.items ?? [];
  const on = items.filter((_, i) => picks.has(itemId(group, i))).length;
  if (on === 0) return 'off';
  return on === items.length ? 'on' : 'mixed';
}

/** Unpicks the group when everything it can pick is picked, else picks all of that. */
export function toggleGroup(sheet: ClearSheet, picks: Picks, group: number): Picks {
  const items = sheet.groups[group]?.items ?? [];
  const pickable = items.map((it, i) => ({ it, id: itemId(group, i) })).filter(({ it }) => !it.foreign);
  const all = pickable.every(({ id }) => picks.has(id));
  const next = new Set(picks);
  for (const { id } of pickable) {
    if (all) next.delete(id);
    else next.add(id);
  }
  return next;
}

function picked(sheet: ClearSheet, picks: Picks): ClearItem[] {
  return sheet.groups.flatMap((g, gi) => g.items.filter((_, ii) => picks.has(itemId(gi, ii))));
}

export function groupMemory(sheet: ClearSheet, picks: Picks, group: number): { bytes: number; picked: boolean } {
  const items = sheet.groups[group]?.items ?? [];
  const on = items.filter((_, i) => picks.has(itemId(group, i)));
  const sum = (list: ClearItem[]) => list.reduce((n, i) => n + i.memory, 0);
  return on.length ? { bytes: sum(on), picked: true } : { bytes: sum(items), picked: false };
}

export function total(sheet: ClearSheet, picks: Picks): number {
  return picked(sheet, picks).reduce((n, i) => n + i.memory, 0);
}

export function targets(sheet: ClearSheet, picks: Picks): TargetKey[] {
  return picked(sheet, picks).flatMap((i) => i.targets);
}
