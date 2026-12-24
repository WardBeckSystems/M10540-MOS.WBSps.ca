/*! Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). */
/**
 * MOS (Media Object Server protocol, mosprotocol.com), a tab of CONTROL: the faces of the TAP's MOS, both ways.
 *
 * Why: the user asked for it (user, 2026-12-20: "https://mosprotocol.com/current-version/ i would like to add a full
 * MOS protocol in and out"). The TAP does the work (this repository's rust/: TCP (Transmission Control Protocol)
 * :10540 lower, :10541 upper, :10542 query in UCS-2, and the MOS 4.0 WebSocket :10543; GET / POST /api/mos,
 * /api/mos/monitor, /api/mos/timeline). These modules only show and set it.
 *
 * - MOS LINK: the TAP's MOS ID (as a MOS device) and NCS (Newsroom Computer System) ID (as a newsroom system), the
 *   ports served, the counts, and each peer with its links (lower, upper, query): ADD a peer, DROP it, ASK it.
 * - RUNNING ORDERS: the orders the newsroom systems sent the TAP, and the TAP's own (MAKE one, SEND it to a MOS device).
 *   Pick one: its stories and items with their statuses; for the TAP's own, CUE · READY · PLAY · STOP an item.
 * - OBJECTS: the TAP's own objects (MAKE, DROP: each newsroom system is told), the objects of other machines' items
 *   copied here (profile 6, redirection), and those the MOS devices told of.
 * - MONITOR: every message in and out, five minutes (PAUSE, CLEAR); a pick shows the whole XML (Extensible Markup
 *   Language).
 *
 * The messages that mean something also go on the loudness timeline (src/app/mos-feed.ts). The face polls only while
 * it is shown. Used by the XTM's (Ward-Beck XTM console's) src/views/discovery-view.ts (the MOS tab of CONTROL).
 */

import { ShownTimer } from '../../src/modules/visible-loop';
import { registerApiHover, type ApiTarget } from '../../src/app/api-hover';
import { tapBase } from '../../src/core/tap-base';

/** The model number: the port it works on (user, 2026-12-17: "if it opperates on a port use that number"). */
const MODEL = 'M10540';
/** The TAP's address. */
const DAEMON = tapBase();
/** The poll period of the link, orders and objects (milliseconds). */
const POLL_MILLISECONDS = 1000;
/** The poll period of the monitor (milliseconds). */
const MONITOR_POLL_MILLISECONDS = 400;
/** The rows kept on the strip. */
const STRIP_ROWS = 400;

/** Escapes text for HTML (HyperText Markup Language). Why: IDs, slugs and messages from the network go into the page. */
const escapeHtml = (value: unknown) =>
  String(value ?? '').replace(/[&<>"]/g, (character) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[character]!));

/** One port of a link, as GET /api/mos gives it. */
interface Link { connected: boolean; how: string; error: string; sent: number; answered: number; failed: number; waiting: number; passive: boolean }
/** One peer. */
interface Peer {
  name: string; host: string; role: 'ncs' | 'mos'; id: string; lower: number; upper: number; query: number; websocket: number;
  heartbeat_seconds: number; found: boolean; links: Record<string, Link> | null; machine: Record<string, unknown> | null;
}
/** One running order in a list. */
interface OrderLine { 'roID': string; slug: string; stories: number; items: number; air: string | null; status: string | null; 'ncs'?: string; 'sent_to'?: string[] }
/** One item of a whole order. */
interface Item { 'itemID': string; slug: string; 'objID': string; 'mosID': string; channel: string; duration: string; status: string | null }
/** One story of a whole order. */
interface Story { 'storyID': string; slug: string; number: string; items: Item[]; status: string | null; body: string | null }
/** One whole order (GET /api/mos?order=). */
interface Order { 'roID': string; slug: string; channel: string; air: string | null; status: string | null; stories: Story[]; error?: string }
/** One copy of another machine's object (profile 6, the wire's names). */
interface Transfer { 'mosID': string; 'objID': string; from: string; state: string; bytes: number; error?: string }
/** The reply of GET /api/mos. */
interface Mos {
  settings: { 'mos_id': string; 'ncs_id': string };
  serving: { what: string; serving: boolean }[];
  ports: { lower: number; upper: number; query: number; websocket: number };
  peers: Peer[];
  device: { orders: OrderLine[]; objects: Record<string, any>[] };
  'ncs': { orders: OrderLine[]; objects: Record<string, any>[]; transfers?: Transfer[] };
  counts: Record<string, number>;
  events: { 't': number; 'msg': string }[];
}
/** One monitor row (the wire's names). */
interface Row { 'n': number; 't': number; 'dir': 'in' | 'out'; peer: string; port: string; kind: string; id: number | null; text: string; did: string }
/** The reply of GET /api/mos/monitor. */
interface Monitor { rows: Row[]; next: number; paused: boolean }

/** The MOS LINK, RUNNING ORDERS, OBJECTS and MONITOR modules. Why: the CONTROL rack mounts them in one element. */
export class MosView {
  private status: Mos | null = null;
  private online: boolean | null = null;
  private since = 0;
  private paused = false;
  /** The order picked: '' (the TAP's own) or the NCS ID it came from, and its roID. */
  private picked: { newsroom: string; orderIdentifier: string } | null = null;
  private order: Order | null = null;
  /** The version of a Tap that answers but has no MOS (Media Object Server protocol); '' else. */
  private versionWithoutMos = '';
  /** The item picked in the TAP's own order (for the control keys). */
  private item: { storyID: string; itemID: string } | null = null;
  /** The monitor rows by number. Why: a pick shows the whole message. */
  private rows = new Map<number, Row>();

  /** Keeps the element that the view draws in. */
  constructor(private element: HTMLElement) {}

  /** Draws the modules, connects the keys and starts the polls. Why: the CONTROL rack calls it once. */
  build(): this {
    const top = `<div class="dv-m498-top"><span>WBS</span><i class="dv-screw"></i><span>${MODEL}</span></div>`;
    this.element.innerHTML = `
      <section class="dv-m498 mos-mod mos-link" data-rack-break="page" data-rack-group="MOS" data-rack-units="4" style="--rack-units:4" aria-label="MOS LINK">
        ${top}<div class="wbs-mod-does">MOS LINK</div>
        <div class="mos-card">
          <div class="mos-row2"><label class="mos-field">MOS ID<input id="mosOwnMos" spellcheck="false" autocomplete="off"></label>
            <label class="mos-field">NCS ID<input id="mosOwnNcs" spellcheck="false" autocomplete="off"></label></div>
          <div class="mos-keys"><button type="button" class="wbs-key dv-key" data-mos="ids" title="Keep these IDs: the TAP's MOS ID as a MOS device, its NCS ID as a newsroom system">KEEP IDS</button></div>
          <div class="mos-state" data-mos-where></div>
          <div class="mos-counts" data-mos-counts></div>
          <div class="mos-head">PEERS</div>
          <div class="snmp-tree mos-peers" data-mos-peers></div>
          <div class="mos-head">ADD A PEER</div>
          <div class="mos-row2"><label class="mos-field">HOST<input id="mosPeerHost" placeholder="10.0.0.30" spellcheck="false" autocomplete="off"></label>
            <label class="mos-field">ITS ID<input id="mosPeerId" placeholder="cg1.newsroom" spellcheck="false" autocomplete="off"></label></div>
          <div class="mos-row2"><label class="mos-field">IT IS<select id="mosPeerRole"><option value="mos">A MOS DEVICE</option><option value="ncs">A NEWSROOM (NCS)</option></select></label>
            <label class="mos-field">4.0 WEBSOCKET PORT<input id="mosPeerWebsocket" inputmode="numeric" placeholder="none: TCP" autocomplete="off"></label></div>
          <div class="mos-keys"><button type="button" class="wbs-key dv-key" data-mos="add">ADD</button></div>
          <pre class="mos-log" data-mos-log aria-live="polite"></pre>
        </div>
        <i class="dv-screw dv-screw-bottom"></i>
      </section>
      <section class="dv-m498 mos-mod mos-orders" data-rack-group="MOS" data-rack-units="4" style="--rack-units:4" aria-label="MOS RUNNING ORDERS">
        ${top}<div class="wbs-mod-does">RUNNING ORDERS</div>
        <div class="mos-card">
          <div class="mos-head">FROM NEWSROOMS</div>
          <div class="snmp-tree mos-list" data-mos-device-orders></div>
          <div class="mos-head">THE TAP'S OWN</div>
          <div class="snmp-tree mos-list" data-mos-own-orders></div>
          <div class="mos-row2"><label class="mos-field">NEW ORDER ID<input id="mosNewOrder" placeholder="SIX-O-CLOCK" spellcheck="false" autocomplete="off"></label>
            <label class="mos-field">TO<select id="mosOrderPeer"></select></label></div>
          <div class="mos-keys"><button type="button" class="wbs-key dv-key" data-mos="make-order" title="A new running order with one story">MAKE</button>
            <button type="button" class="wbs-key dv-key" data-mos="send-order" title="Send the picked order to the MOS device (roCreate)">SEND</button>
            <button type="button" class="wbs-key dv-key" data-mos="ready-order" title="roReadyToAir READY">READY</button></div>
          <div class="mos-head" data-mos-order-head>PICK AN ORDER</div>
          <div class="snmp-tree mos-order" data-mos-order></div>
          <div class="mos-keys" data-mos-controls>
            <button type="button" class="wbs-key dv-key" data-mos-control="CUE" title="roItemCue">CUE</button>
            <button type="button" class="wbs-key dv-key" data-mos-control="READY" title="roCtrl READY">READY</button>
            <button type="button" class="wbs-key dv-key" data-mos-control="EXECUTE" title="roCtrl EXECUTE">PLAY</button>
            <button type="button" class="wbs-key dv-key" data-mos-control="STOP" title="roCtrl STOP">STOP</button></div>
          <div class="mos-state" data-mos-order-said></div>
        </div>
        <i class="dv-screw dv-screw-bottom"></i>
      </section>
      <section class="dv-m498 mos-mod mos-objects" data-rack-group="MOS" data-rack-units="4" style="--rack-units:4" aria-label="MOS OBJECTS">
        ${top}<div class="wbs-mod-does">OBJECTS</div>
        <div class="mos-card">
          <div class="mos-head">THE TAP'S OWN</div>
          <div class="snmp-tree mos-list" data-mos-own-objects></div>
          <div class="mos-row2"><label class="mos-field">SLUG<input id="mosObjectSlug" placeholder="Opening clip" spellcheck="false" autocomplete="off"></label>
            <label class="mos-field">TYPE<select id="mosObjectType"><option>AUDIO</option><option>VIDEO</option><option>STILL</option><option>OTHER</option></select></label></div>
          <div class="mos-keys"><button type="button" class="wbs-key dv-key" data-mos="make-object" title="A new object: each newsroom system is told (mosObj)">MAKE</button></div>
          <div class="mos-head">COPIED HERE</div>
          <div class="snmp-tree mos-list" data-mos-copies></div>
          <div class="mos-head">FROM MOS DEVICES</div>
          <div class="snmp-tree mos-list" data-mos-their-objects></div>
          <div class="mos-row2"><label class="mos-field">ASK<select id="mosAskPeer"></select></label>
            <label class="mos-field">SEARCH<input id="mosSearch" placeholder="words" spellcheck="false" autocomplete="off"></label></div>
          <div class="mos-keys"><button type="button" class="wbs-key dv-key" data-mos="ask-all" title="mosReqAll: every object of the device">ALL</button>
            <button type="button" class="wbs-key dv-key" data-mos="ask-search" title="mosReqObjList: the device's search">FIND</button>
            <button type="button" class="wbs-key dv-key" data-mos="ask-machine" title="reqMachInfo">INFO</button></div>
        </div>
        <i class="dv-screw dv-screw-bottom"></i>
      </section>
      <section class="dv-m498 mos-mod mos-mon" data-rack-group="MOS" data-rack-units="4" style="--rack-units:4" aria-label="MOS MONITOR">
        ${top}<div class="wbs-mod-does">MONITOR</div>
        <div class="mos-keys"><button type="button" class="wbs-key dv-key" data-mos="pause" aria-pressed="false">PAUSE</button>
          <button type="button" class="wbs-key dv-key" data-mos="clear">CLEAR</button></div>
        <div class="snmp-tree mos-strip" data-mos-strip></div>
        <pre class="mos-xml" data-mos-xml></pre>
        <i class="dv-screw dv-screw-bottom"></i>
      </section>`;
    this.element.addEventListener('click', (clickEvent) => this.click(clickEvent));
    registerApiHover((hovered) => this.apiOf(hovered));
    new ShownTimer(POLL_MILLISECONDS, () => this.poll()).watch(this.find('.mos-link'));
    new ShownTimer(MONITOR_POLL_MILLISECONDS, () => this.pollMonitor()).watch(this.find('.mos-mon'));
    return this;
  }

  /** Gives the element for a selector in this view. */
  private find<Found extends HTMLElement>(selector: string): Found { return this.element.querySelector<Found>(selector)!; }

  /** The value of a field. */
  private value(selector: string): string { return this.find<HTMLInputElement>(selector).value.trim(); }

  /** Posts JSON (JavaScript Object Notation) to the TAP. Gives the reply, or an error. */
  private post(path: string, body: unknown): Promise<any> {
    return fetch(`${DAEMON}${path}`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) })
      .then(async (response) => {
        const reply = await response.json().catch(() => null);
        return response.ok && !reply?.error ? reply : Promise.reject(reply?.error ?? `HTTP ${response.status}`);
      });
  }

  /** Says what a key did (or why not) under the orders. */
  private say(text: string, bad = false): void {
    const said = this.find('[data-mos-order-said]');
    said.textContent = text.toUpperCase();
    said.classList.toggle('dv-err', bad);
  }

  /** Posts, says the result, polls again. */
  private act(body: unknown, done: string): void {
    this.post('/api/mos', body).then(() => { this.say(done); this.poll(); }).catch((failure) => this.say(String(failure), true));
  }

  /** Gives the version of the Tap from GET /api/version; '' when no Tap answers. */
  private tapVersion(): Promise<string> {
    return fetch(`${DAEMON}/api/version`, { cache: 'no-store' })
      .then((response) => (response.ok ? response.json() : Promise.reject(response.status)))
      .then((reply: { tap_version?: string }) => reply.tap_version ?? '')
      .catch(() => '');
  }

  /** Reads GET /api/mos (and the picked order) and paints. Why: its timer calls it while the modules show. */
  private poll(): void {
    fetch(`${DAEMON}/api/mos`, { cache: 'no-store' })
      .then((response) => (response.ok ? response.json() : Promise.reject(response.status)))
      .then((status: Mos) => { this.online = true; this.versionWithoutMos = ''; this.status = status; this.render(); })
      .catch(async (failure) => {
        // 404: something answers, but has no /api/mos. A Tap that gives its version is there and too old for MOS.
        this.versionWithoutMos = failure === 404 ? await this.tapVersion() : '';
        this.online = false;
        this.status = null;
        this.render();
      });
    if (this.picked) {
      const query = `order=${encodeURIComponent(this.picked.orderIdentifier)}${this.picked.newsroom ? `&ncs=${encodeURIComponent(this.picked.newsroom)}` : ''}`;
      fetch(`${DAEMON}/api/mos?${query}`, { cache: 'no-store' })
        .then((response) => (response.ok ? response.json() : Promise.reject(response.status)))
        .then((order: Order) => { this.order = order.error ? null : order; this.paintOrder(); })
        .catch(() => {});
    }
  }

  /** Handles a click on a key or a row. Why: one listener for the view. */
  private click(clickEvent: Event): void {
    const target = clickEvent.target as HTMLElement;
    const drop = target.closest<HTMLElement>('[data-mos-drop]')?.dataset.mosDrop;
    if (drop !== undefined) { this.act({ remove_peer: drop }, `${drop} dropped`); return; }
    const dropObject = target.closest<HTMLElement>('[data-mos-drop-object]')?.dataset.mosDropObject;
    if (dropObject !== undefined) { this.act({ remove_object: dropObject }, `${dropObject} dropped`); return; }
    const pickOrder = target.closest<HTMLElement>('[data-mos-pick]');
    if (pickOrder) {
      this.picked = { newsroom: pickOrder.dataset.mosNcs ?? '', orderIdentifier: pickOrder.dataset.mosPick! };
      this.item = null;
      this.poll();
      return;
    }
    const pickItem = target.closest<HTMLElement>('[data-mos-item]');
    if (pickItem) { this.item = { storyID: pickItem.dataset.mosStory!, itemID: pickItem.dataset.mosItem! }; this.paintOrder(); return; }
    const pickRow = target.closest<HTMLElement>('[data-mos-row]');
    if (pickRow) { this.find('[data-mos-xml]').textContent = this.rows.get(+pickRow.dataset.mosRow!)?.text ?? ''; return; }
    const control = target.closest<HTMLElement>('[data-mos-control]')?.dataset.mosControl;
    if (control) { this.control(control); return; }
    const key = target.closest<HTMLElement>('[data-mos]')?.dataset.mos;
    const askPeer = this.value('#mosAskPeer');
    switch (key) {
      case 'ids': this.act({ settings: { mos_id: this.value('#mosOwnMos'), ncs_id: this.value('#mosOwnNcs') } }, 'IDs kept'); break;
      case 'add': this.addPeer(); break;
      case 'make-order': this.makeOrder(); break;
      case 'send-order': if (this.picked && !this.picked.newsroom) this.act({ order_send: { roID: this.picked.orderIdentifier, peer: this.value('#mosOrderPeer'), kind: 'create' } }, 'sent'); else this.say('pick one of the TAP\'s own orders', true); break;
      case 'ready-order': if (this.picked && !this.picked.newsroom) this.act({ order_send: { roID: this.picked.orderIdentifier, peer: this.value('#mosOrderPeer'), kind: 'ready' } }, 'ready sent'); else this.say('pick one of the TAP\'s own orders', true); break;
      case 'make-object': this.act({ object: { slug: this.value('#mosObjectSlug') || 'New object', type: this.value('#mosObjectType') } }, 'object made'); break;
      case 'ask-all': this.act({ request: { peer: askPeer, kind: 'mosReqAll', pause: '0' } }, 'asked'); break;
      case 'ask-search': this.act({ request: { peer: askPeer, kind: 'mosReqObjList', search: this.value('#mosSearch') } }, 'asked'); break;
      case 'ask-machine': this.act({ request: { peer: askPeer, kind: 'reqMachInfo' } }, 'asked'); break;
      case 'pause': this.post('/api/mos/monitor', { pause: !this.paused }).then((monitor) => this.paintMonitor(monitor)).catch(() => {}); break;
      case 'clear': this.post('/api/mos/monitor', { clear: true }).then(() => { this.find('[data-mos-strip]').innerHTML = ''; this.rows.clear(); }).catch(() => {}); break;
    }
  }

  /** ADD: a peer from the fields. */
  private addPeer(): void {
    const host = this.value('#mosPeerHost'), identifier = this.value('#mosPeerId');
    if (!host || !identifier) { this.say('host and its ID first', true); return; }
    const websocket = parseInt(this.value('#mosPeerWebsocket'), 10);
    this.act({ peer: { name: identifier, host, id: identifier, role: this.value('#mosPeerRole'), websocket: websocket > 0 ? websocket : 0, heartbeat_seconds: 30 } }, `${identifier} added`);
  }

  /** MAKE: a running order with one story and no items, picked. */
  private makeOrder(): void {
    const orderIdentifier = this.value('#mosNewOrder') || `RO${Date.now() % 100000}`;
    this.post('/api/mos', { order: { 'roID': orderIdentifier, slug: orderIdentifier, stories: [{ 'storyID': `${orderIdentifier}-1`, slug: 'STORY 1', items: [] }] } })
      .then(() => { this.picked = { newsroom: '', orderIdentifier }; this.say(`${orderIdentifier} made`); this.poll(); })
      .catch((failure) => this.say(String(failure), true));
  }

  /** A control key: on the picked item of the TAP's own order, to the peer in TO. */
  private control(command: string): void {
    if (!this.picked || this.picked.newsroom || !this.item) { this.say('pick an item of the TAP\'s own order', true); return; }
    this.act({ control: { peer: this.value('#mosOrderPeer'), roID: this.picked.orderIdentifier, ...this.item, command } }, `${command} sent`);
  }

  /** Paints the modules from the last reply. */
  private render(): void {
    const status = this.status;
    const where = this.find('[data-mos-where]');
    if (this.online === false || !status) {
      // not "NO TAP" for a Tap that runs: a press on NO TAP offers a download (issue 5)
      where.textContent = this.versionWithoutMos ? `TAP ${this.versionWithoutMos} HAS NO MOS · UPDATE` : this.online === false ? 'NO TAP' : '';
      return;
    }
    for (const [selector, value] of [['#mosOwnMos', status.settings.mos_id], ['#mosOwnNcs', status.settings.ncs_id]] as const) {
      const field = this.find<HTMLInputElement>(selector);
      if (document.activeElement !== field) field.value = value;
    }
    const shut = status.serving.filter((listener) => !listener.serving);
    where.textContent = shut.length ? `NOT SERVED: ${shut.map((listener) => listener.what).join(', ')}`
      : `TCP ${status.ports.lower} · ${status.ports.upper} · ${status.ports.query} · WEBSOCKET ${status.ports.websocket}`;
    where.classList.toggle('dv-err', shut.length > 0);
    this.find('[data-mos-counts]').innerHTML = ['in', 'out', 'nack', 'failed', 'bad'].map((name) => `<span><b>${status.counts[name] ?? 0}</b> ${name.toUpperCase()}</span>`).join('');
    this.find('[data-mos-peers]').innerHTML = status.peers.length ? status.peers.map((peer) => this.peerRow(peer)).join('') : '<div class="mos-r mos-none">NONE: ADD ONE, OR A NEWSROOM CALLS IN</div>';
    const devices = status.peers.filter((peer) => peer.role === 'mos');
    for (const selector of ['#mosOrderPeer', '#mosAskPeer']) {
      const select = this.find<HTMLSelectElement>(selector);
      const options = devices.map((peer) => `<option value="${escapeHtml(peer.name)}">${escapeHtml(peer.name)}</option>`).join('') || '<option value="">NO MOS DEVICE</option>';
      if (select.dataset.options !== options) { const chosen = select.value; select.innerHTML = options; select.dataset.options = options; if (chosen) select.value = chosen; }
    }
    const orderRow = (line: OrderLine, newsroom: string) => {
      const picked = this.picked?.orderIdentifier === line.roID && this.picked.newsroom === newsroom;
      return `<div class="mos-r mos-pick${picked ? ' mos-on' : ''}" data-mos-pick="${escapeHtml(line.roID)}" data-mos-ncs="${escapeHtml(newsroom)}"><span class="mos-a">${escapeHtml(line.slug || line.roID)}</span>`
        + `<span class="snmp-v">${line.stories} ST · ${line.items} IT${line.air ? ` · ${escapeHtml(line.air)}` : ''}${newsroom ? ` · ${escapeHtml(newsroom)}` : line.sent_to?.length ? ` → ${escapeHtml(line.sent_to.join(', '))}` : ''}</span></div>`;
    };
    this.find('[data-mos-device-orders]').innerHTML = status.device.orders.map((line) => orderRow(line, line.ncs ?? '')).join('') || '<div class="mos-r mos-none">NONE YET</div>';
    this.find('[data-mos-own-orders]').innerHTML = status.ncs.orders.map((line) => orderRow(line, '')).join('') || '<div class="mos-r mos-none">NONE: MAKE ONE</div>';
    const objectRow = (object: Record<string, any>, own: boolean) => `<div class="mos-r"><span class="mos-a">${escapeHtml(object.objSlug)}</span>`
      + `<span class="snmp-v">${escapeHtml(object.objType)} · ${escapeHtml(object.objID)}${own ? '' : ` · ${escapeHtml(object['@mos'])}`}</span>`
      + (own ? `<button type="button" class="dv-x" data-mos-drop-object="${escapeHtml(object.objID)}" title="Drop it: each newsroom system is told (DELETED)">×</button>` : '<span></span>') + '</div>';
    this.find('[data-mos-own-objects]').innerHTML = status.device.objects.map((object) => objectRow(object, true)).join('') || '<div class="mos-r mos-none">NONE: MAKE ONE</div>';
    // profile 6: the objects of other machines' items, copied here
    this.find('[data-mos-copies]').innerHTML = (status.ncs.transfers ?? []).map((copy) => `<div class="mos-r${copy.state === 'failed' ? ' mos-bad' : ''}" title="${escapeHtml(copy.from)}${copy.error ? ` · ${escapeHtml(copy.error)}` : ''}">`
      + `<span class="mos-a">${escapeHtml(copy.objID)}</span><span class="snmp-v">${escapeHtml(copy.mosID)} · ${escapeHtml(copy.state.toUpperCase())}${copy.bytes ? ` · ${Math.round(copy.bytes / 1024)} KB` : ''}</span><span></span></div>`).join('')
      || '<div class="mos-r mos-none">NONE: AN ITEM OF ANOTHER MACHINE IS COPIED</div>';
    this.find('[data-mos-their-objects]').innerHTML = status.ncs.objects.slice(0, 200).map((object) => objectRow(object, false)).join('') || '<div class="mos-r mos-none">NONE: ASK A DEVICE</div>';
    this.find('[data-mos-log]').textContent = status.events.slice(0, 6).map((event) => event.msg).join('\n');
  }

  /** One peer as a row: its name, what it is, its links, DROP. */
  private peerRow(peer: Peer): string {
    const lamp = (port: string) => {
      const link = peer.links?.[port];
      if (!link) return '';
      const state = link.connected ? 'mos-up' : link.error ? 'mos-down' : '';
      return `<i class="mos-lamp ${state}" title="${escapeHtml(port.toUpperCase())}: ${escapeHtml(link.how || link.error || 'idle')} · ${link.sent} sent · ${link.answered} answered · ${link.failed} failed${link.waiting ? ` · ${link.waiting} waiting` : ''}"></i>`;
    };
    const model = peer.machine ? ` · ${escapeHtml(String(peer.machine.manufacturer ?? ''))} ${escapeHtml(String(peer.machine.model ?? ''))}` : '';
    return `<div class="mos-r"><span class="mos-a">${escapeHtml(peer.name)}</span><span class="snmp-v">${peer.role === 'mos' ? 'MOS' : 'NCS'} · ${escapeHtml(peer.host)}${peer.websocket ? ` · WS ${peer.websocket}` : ''}${peer.found ? ' · CALLED IN' : ''}${model} ${['lower', 'upper', 'query'].map(lamp).join('')}</span>`
      + `<button type="button" class="dv-x" data-mos-drop="${escapeHtml(peer.name)}" title="Drop this peer">×</button></div>`;
  }

  /** Paints the picked order: its stories and items with their statuses. */
  private paintOrder(): void {
    const order = this.order, own = !!this.picked && !this.picked.newsroom;
    this.find('[data-mos-order-head]').textContent = order ? `${order.slug || order.roID}${order.air ? ` · ${order.air}` : ''}${order.status ? ` · ${order.status}` : ''}` : 'PICK AN ORDER';
    this.find('[data-mos-controls]').classList.toggle('mos-off', !own);
    this.find('[data-mos-order]').innerHTML = !order ? '' : order.stories.map((story) =>
      `<div class="mos-r mos-story"><span class="mos-a">${escapeHtml(story.number ? `${story.number} ` : '')}${escapeHtml(story.slug || story.storyID)}</span><span class="snmp-v">${escapeHtml(story.status ?? '')}</span><span></span></div>`
      + story.items.map((item) => {
        const picked = this.item?.storyID === story.storyID && this.item.itemID === item.itemID;
        return `<div class="mos-r mos-item${picked ? ' mos-on' : ''}" data-mos-story="${escapeHtml(story.storyID)}" data-mos-item="${escapeHtml(item.itemID)}"><span class="mos-a">${escapeHtml(item.slug || item.objID)}</span>`
          + `<span class="snmp-v">${escapeHtml(item.mosID)}${item.channel ? ` · ${escapeHtml(item.channel)}` : ''}</span><span class="mos-status mos-${escapeHtml((item.status ?? '').toLowerCase())}">${escapeHtml(item.status ?? '')}</span></div>`;
      }).join('')).join('') || '<div class="mos-r mos-none">NO STORIES</div>';
  }

  /** Reads the monitor rows after `since` and paints them. */
  private pollMonitor(): void {
    fetch(`${DAEMON}/api/mos/monitor?since=${this.since}`, { cache: 'no-store' })
      .then((response) => (response.ok ? response.json() : Promise.reject(response.status)))
      .then((monitor: Monitor) => this.paintMonitor(monitor))
      .catch(() => {});
  }

  /** Paints PAUSE and the new rows. */
  private paintMonitor(monitor: Monitor): void {
    this.paused = monitor.paused;
    const pauseKey = this.find('[data-mos="pause"]');
    pauseKey.classList.toggle('dv-on', monitor.paused);
    pauseKey.setAttribute('aria-pressed', String(monitor.paused));
    if (monitor.next) this.since = monitor.next;
    if (!monitor.rows?.length) return;
    const strip = this.find('[data-mos-strip]');
    const atEnd = strip.scrollTop + strip.clientHeight > strip.scrollHeight - 30;
    for (const row of monitor.rows) this.rows.set(row.n, row);
    strip.insertAdjacentHTML('beforeend', monitor.rows.map((row) => this.row(row)).join(''));
    while (strip.childElementCount > STRIP_ROWS) {
      const oldest = strip.firstElementChild as HTMLElement;
      this.rows.delete(+(oldest.dataset.mosRow ?? 0));
      oldest.remove();
    }
    if (atEnd) strip.scrollTop = strip.scrollHeight;
  }

  /** One row of the strip as HTML. */
  private row(row: Row): string {
    const time = new Date(row.t * 1000);
    const clock = `${time.toLocaleTimeString([], { hour12: false })}.${String(time.getMilliseconds()).padStart(3, '0')}`;
    const bad = /refused|not a|no running|unknown|NACK/i.test(row.did) || /<status>NACK</.test(row.text);
    return `<div class="mos-m mos-${row.dir}${bad ? ' mos-bad' : ''}" data-mos-row="${row.n}" title="${escapeHtml(row.peer)} · ${escapeHtml(row.port)}"><span class="mos-t">${clock}</span><span class="mos-d">${row.dir === 'in' ? 'IN' : 'OUT'}</span>`
      + `<span class="mos-a">${escapeHtml(row.kind)}</span><span class="snmp-v">${escapeHtml(row.peer)}${row.id != null ? ` #${row.id}` : ''}</span><span class="mos-did">${escapeHtml(row.did)}</span></div>`;
  }

  /** Gives what a control here is on the TAP. Why: the card that a resting pointer opens shows it. */
  private apiOf(hovered: Element): ApiTarget | null {
    if (!this.element.contains(hovered)) return null;
    const does = 'MOS (Media Object Server protocol) 2.8.5 and 4.0 both ways: the TAP a MOS device and a newsroom system';
    const key = (hovered as HTMLElement).closest<HTMLElement>('[data-mos]')?.dataset.mos;
    const control = (hovered as HTMLElement).closest<HTMLElement>('[data-mos-control]')?.dataset.mosControl;
    if (control) return { module: 'MOS RUNNING ORDERS', does, control, value: this.item?.itemID ?? '', method: 'POST', path: '/api/mos', body: { control: { peer: '…', roID: this.picked?.orderIdentifier ?? '…', storyID: this.item?.storyID ?? '…', itemID: this.item?.itemID ?? '…', command: control } } };
    switch (key) {
      case 'ids': return { module: 'MOS LINK', does, control: 'KEEP IDS', value: this.status?.settings.mos_id ?? '', method: 'POST', path: '/api/mos', body: { settings: { mos_id: '…', ncs_id: '…' } }, read: '/api/mos → settings' };
      case 'add': return { module: 'MOS LINK', does, control: 'ADD', value: '', method: 'POST', path: '/api/mos', body: { peer: { name: '…', host: '…', role: 'mos', id: '…', websocket: 0 } }, read: '/api/mos → peers' };
      case 'send-order': return { module: 'MOS RUNNING ORDERS', does, control: 'SEND', value: this.picked?.orderIdentifier ?? '', method: 'POST', path: '/api/mos', body: { order_send: { roID: this.picked?.orderIdentifier ?? '…', peer: '…', kind: 'create' } } };
      case 'make-object': return { module: 'MOS OBJECTS', does, control: 'MAKE', value: '', method: 'POST', path: '/api/mos', body: { object: { slug: '…', type: 'VIDEO' } }, read: '/api/mos → device.objects' };
      case 'pause': case 'clear': return { module: 'MOS MONITOR', does: 'Every MOS message in and out, five minutes', control: key.toUpperCase(), value: key === 'pause' ? String(this.paused) : '', method: 'POST', path: '/api/mos/monitor', body: key === 'pause' ? { pause: !this.paused } : { clear: true }, read: '/api/mos/monitor → paused' };
    }
    return null;
  }
}
