// The development preview's data source: the mockup state named by
// `?state=`, and actions that change only what the windows show.

import type { Change, ClearSheet, Cleared, SettingsView, TargetKey, TimelineView } from '../bindings.ts';
import type { Live, Source } from '../live.svelte.ts';
import * as demo from './demo.ts';
import './preview.css';

/** What the main window does to open on a mockup state. */
export interface Page {
  session(id: string): void;
  clear(): void;
  toast(text: string): void;
}

export class Preview implements Source {
  state: demo.DemoState;
  #live: Live | null = null;
  #settings: SettingsView = demo.demoSettings();

  constructor() {
    const asked = new URLSearchParams(location.search).get('state');
    this.state = demo.STATES.find((s) => s === asked) ?? 'calm';
  }

  async start(live: Live): Promise<void> {
    this.#live = live;
    if (!('__TAURI_INTERNALS__' in window)) document.documentElement.classList.add('framed');
    live.room = demo.demoRoom;
    live.view = demo.demoView(this.state);
  }

  stop(): void {}

  /** Opens the main window on the state it was asked for. */
  prime(page: Page): void {
    const first = this.#live?.view?.sessions[0]?.id;
    if (this.state === 'session' && first) page.session(first);
    if (this.state === 'clear' || this.state === 'permissions') page.clear();
    if (this.state === 'cleared') page.toast('Cleared 6.8 GB.');
  }

  async runNow(id: number): Promise<void> {
    const live = this.#live;
    if (live?.view) live.view = { ...live.view, held: live.view.held.filter((h) => h.id !== id) };
  }

  async settle(id: number): Promise<void> {
    const live = this.#live;
    if (live?.view) live.view = { ...live.view, paused: live.view.paused.filter((p) => p.id !== id) };
  }

  async clearSheet(): Promise<ClearSheet> {
    return demo.demoSheet(this.state === 'permissions');
  }

  async clear(_: TargetKey[], bytes: number): Promise<Cleared> {
    if (this.#live) this.#live.view = demo.demoView('cleared');
    return demo.demoCleared(bytes);
  }

  async settings(): Promise<SettingsView> {
    return this.#settings;
  }

  async change(change: Change): Promise<SettingsView> {
    const s = { ...this.#settings };
    if (change.setting === 'holding') s.holding = change.value;
    if (change.setting === 'keep_free') s.keep_free = change.value;
    if (change.setting === 'pause_runaways') s.pause_runaways = change.value;
    if (change.setting === 'open_at_login') s.open_at_login = change.value;
    this.#settings = s;
    const live = this.#live;
    if (live?.view && change.setting === 'holding') live.view = { ...live.view, holding: change.value };
    return s;
  }

  async timeline(): Promise<TimelineView> {
    return demo.demoTimeline();
  }
}
