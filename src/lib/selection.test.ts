import { describe, expect, it } from 'vitest';
import { demoSheet } from './preview/demo.ts';
import { groupCheck, groupMemory, initial, targets, toggleGroup, toggleItem, total } from './selection.ts';

const GB = 2 ** 30;
const near = (bytes: number, gb: number) => expect(bytes / GB).toBeCloseTo(gb, 5);

describe('Clear sheet selection', () => {
  it('starts as the plan picks: selected on, offered off', () => {
    const sheet = demoSheet();
    const picks = initial(sheet);
    near(total(sheet, picks), 6.8);
    expect(groupCheck(sheet, picks, 0)).toBe('on');
    expect(groupCheck(sheet, picks, 3)).toBe('off');
    expect(groupMemory(sheet, picks, 3)).toEqual({ bytes: sheet.groups[3]!.items[0]!.memory, picked: false });
  });

  it('never picks what another user owns', () => {
    const sheet = demoSheet(true);
    let picks = initial(sheet);
    near(total(sheet, picks), 6.5);
    expect(groupCheck(sheet, picks, 1)).toBe('mixed');
    near(groupMemory(sheet, picks, 1).bytes, 1.9);
    expect(toggleItem(sheet, picks, 1, 2)).toBe(picks);
    // Mixed because of a foreign item: one press clears what can be cleared.
    picks = toggleGroup(sheet, picks, 1);
    expect(groupCheck(sheet, picks, 1)).toBe('off');
    picks = toggleGroup(sheet, picks, 1);
    expect(groupCheck(sheet, picks, 1)).toBe('mixed');
    const foreign = sheet.groups[1]!.items[2]!.targets.map((t) => t.pid);
    expect(targets(sheet, picks).some((t) => foreign.includes(t.pid))).toBe(false);
  });

  it('picks offered items only when asked, and sends their targets', () => {
    const sheet = demoSheet();
    let picks = initial(sheet);
    picks = toggleItem(sheet, picks, 3, 0);
    expect(groupCheck(sheet, picks, 3)).toBe('on');
    near(total(sheet, picks), 7.7);
    const count = sheet.groups.flatMap((g) => g.items).reduce((n, i) => n + i.count, 0);
    expect(targets(sheet, picks)).toHaveLength(count);
    picks = toggleGroup(sheet, picks, 0);
    expect(groupCheck(sheet, picks, 0)).toBe('off');
    near(total(sheet, picks), 4.6);
  });
});
