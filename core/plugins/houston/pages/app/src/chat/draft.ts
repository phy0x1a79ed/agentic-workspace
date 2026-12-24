/** A session's unsent text. Houston owns saved drafts. This tab keeps only edits awaiting a save. */
import type { Api, Draft, Sent } from '../lib/api';

type Transport = Pick<Api, 'draft' | 'saveDraft' | 'send'>;
export type Delivery = () => Promise<Sent>;
export type DraftIssue = 'offline' | 'conflict' | '';

export class ChatDraft {
  private api: Transport;
  private node: string;
  private id: string;
  private key: string;
  private display: (text: string) => void;
  private report: (issue: DraftIssue) => void;
  private text = '';
  private version = 0;
  private loaded = false;
  private dirty = false;
  private conflict?: Draft;
  private clearing?: { version: number; sent: Promise<Sent> };
  private edit = 0;
  private timer?: ReturnType<typeof setTimeout>;
  private queue = Promise.resolve();

  constructor(api: Transport, node: string, id: string, display: (text: string) => void, report: (issue: DraftIssue) => void) {
    this.api = api;
    this.node = node;
    this.id = id;
    this.display = display;
    this.report = report;
    this.key = `houston.draft.${node}/${id}`;
    try {
      const pending = sessionStorage.getItem(this.key);
      const legacy = localStorage.getItem(this.key);
      if (pending || legacy) {
        const draft = pending ? JSON.parse(pending) : { text: legacy, version: 0 };
        this.version = draft.version;
        this.text = draft.text;
        this.dirty = true;
        display(this.text);
        this.backup();
      }
    } catch { /* Storage may be blocked. */ }
  }

  private backup() {
    try {
      if (this.dirty) sessionStorage.setItem(this.key, JSON.stringify({ version: this.version, text: this.text }));
      else sessionStorage.removeItem(this.key);
      localStorage.removeItem(this.key);
    } catch { /* The server still saves this draft. */ }
  }

  change(text: string) {
    this.edit++;
    this.text = text;
    this.dirty = true;
    this.backup();
    this.timer ??= setTimeout(() => void this.flush(), 350);
  }

  private async read() {
    const saved = await this.api.draft(this.node, this.id);
    if (this.clearing && saved.version === this.clearing.version + 1 && !saved.text) {
      // Our own send can clear the previous draft before a new edit reaches Houston.
      await this.clearing.sent.catch(() => {});
    }
    if (!this.dirty && this.clearing) return;
    this.loaded = true;
    if (this.dirty && saved.version !== this.version && saved.text !== this.text) {
      this.conflict = saved;
      this.report('conflict');
      return;
    }
    this.version = saved.version;
    if (!this.dirty) {
      if (saved.text !== this.text) this.edit++;
      this.text = saved.text;
      this.display(saved.text);
    } else if (this.text === saved.text) {
      this.dirty = false;
      this.backup();
    }
    this.report('');
  }

  resolve(useServer: boolean) {
    if (!this.conflict) return;
    this.version = this.conflict.version;
    if (useServer) {
      this.text = this.conflict.text;
      this.display(this.text);
      this.dirty = false;
      this.edit++;
    }
    this.conflict = undefined;
    this.report('');
    this.backup();
    void this.flush();
  }

  /** Serialize reads and writes so an older reply never rolls back a later edit. */
  flush(refresh = false): Promise<void> {
    clearTimeout(this.timer);
    this.timer = undefined;
    this.queue = this.queue.then(async () => {
      if (this.conflict) return;
      if (!this.loaded || refresh) await this.read();
      if (!this.dirty || this.conflict) return;
      await this.write(this.text);
    }).catch(() => this.report('offline'));
    return this.queue;
  }

  private async write(text: string) {
    const version = this.version;
    try {
      const saved = await this.api.saveDraft(this.node, this.id, { text, version });
      this.version = saved.version;
      this.dirty = this.text !== text;
      this.backup();
      this.report('');
    } catch (e) {
      if ((e as { status?: number }).status !== 409) throw e;
      await this.read();
      if (this.dirty && !this.conflict && this.version !== version) await this.write(this.text);
    }
  }

  /** A retry belongs to the original draft, even if the person has started the next one. */
  delivery(message: string, dictated = false): Delivery {
    const edit = this.edit;
    return async () => {
      if (edit === this.edit) this.display('');
      await this.flush();
      const version = this.loaded && !this.dirty && this.text && edit === this.edit ? this.version : undefined;
      const pending = this.api.send(this.node, this.id, message, version, dictated || undefined);
      if (version !== undefined) this.clearing = { version, sent: pending };
      try {
        const sent = await pending;
        if (!sent.submitted) throw new Error('Not submitted');
        if (sent.draft_version !== undefined && this.version === version) this.version = sent.draft_version;
        if (edit === this.edit) {
          this.text = '';
          this.display('');
          this.dirty = false;
          this.backup();
          if (this.conflict) this.resolve(true);
          else if (version !== undefined && sent.draft_version === undefined) void this.flush(true);
        }
        return sent;
      } catch (e) {
        if (edit === this.edit) this.display(this.text);
        throw e;
      } finally {
        if (this.clearing?.sent === pending) this.clearing = undefined;
      }
    };
  }
}
