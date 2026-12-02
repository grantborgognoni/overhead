// The app's data: the latest view from the sampler, and the actions that go
// back to it. In development, the browser preview and OVERHEAD_DEMO run on
// made-up data instead, and no action reaches the machine.

import { commands, events, type Change, type ClearSheet, type Cleared, type RoomNow, type SettingsView, type TargetKey, type TimelineView, type View } from './bindings.ts';
import type { Preview } from './preview/source.ts';

export const inTauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

/** The development preview in a plain browser, which draws the desktop around each window. */
export const inPreview = import.meta.env.DEV && !inTauri;

/** Where the data comes from, and where actions go. */
export interface Source {
  start(live: Live): Promise<void>;
  stop(): void;
  runNow(id: number): Promise<void>;
  settle(id: number, stop: boolean): Promise<void>;
  clearSheet(): Promise<ClearSheet>;
  clear(targets: TargetKey[], bytes: number): Promise<Cleared>;
  settings(): Promise<SettingsView>;
  change(change: Change): Promise<SettingsView>;
  timeline(): Promise<TimelineView>;
}

let unlisten: (() => void) | null = null;

const machine: Source = {
  async start(live) {
    live.room = await commands.room();
    unlisten = await events.updated.listen((e) => (live.view = e.payload));
    live.view ??= await commands.view();
  },
  stop: () => unlisten?.(),
  runNow: async (id) => void (await commands.runNow(id)),
  settle: async (id, stop) => void (await commands.settlePaused(id, stop)),
  clearSheet: () => commands.clearSheet(),
  clear: (targets) => commands.clear(targets),
  settings: () => commands.settings(),
  change: (change) => commands.changeSetting(change),
  timeline: () => commands.timeline(),
};

export class Live {
  view = $state<View | null>(null);
  room = $state<RoomNow | null>(null);
  /** In development, the made-up data the windows show. */
  preview: Preview | null = null;
  #source: Source = machine;
  #started = Promise.withResolvers<void>();

  /** Settles once the first data has arrived. */
  get ready(): Promise<void> {
    return this.#started.promise;
  }

  async start(): Promise<void> {
    if (import.meta.env.DEV && (!inTauri || (await commands.appInfo()).demo)) {
      const { Preview } = await import('./preview/source.ts');
      this.preview = new Preview();
      this.#source = this.preview;
    }
    await this.#source.start(this);
    this.#started.resolve();
  }

  stop(): void {
    this.#source.stop();
  }

  runNow(id: number): Promise<void> {
    return this.#source.runNow(id);
  }

  /** Resumes a paused command, or with `stop` ends it. */
  settle(id: number, stop: boolean): Promise<void> {
    return this.#source.settle(id, stop);
  }

  clearSheet(): Promise<ClearSheet> {
    return this.#source.clearSheet();
  }

  clear(targets: TargetKey[], bytes: number): Promise<Cleared> {
    return this.#source.clear(targets, bytes);
  }

  settings(): Promise<SettingsView> {
    return this.#source.settings();
  }

  change(change: Change): Promise<SettingsView> {
    return this.#source.change(change);
  }

  timeline(): Promise<TimelineView> {
    return this.#source.timeline();
  }

  async open(window: 'main' | 'settings' | 'timeline'): Promise<void> {
    if (inTauri) await commands.openWindow(window);
  }

  async quit(): Promise<void> {
    if (inTauri) await commands.quit();
  }
}

export const live = new Live();
