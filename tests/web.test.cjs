// Exercise the buildless frontend without a browser or third-party packages.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const path = require('node:path');
const html = fs.readFileSync(path.join(__dirname, '../web/index.html'), 'utf8');
const script = fs.readFileSync(path.join(__dirname, '../web/app.js'), 'utf8');

class Element {
  constructor(tag = 'div', parent = null) {
    this.tag = tag;
    this.className = '';
    this.dataset = {};
    this.attributes = {};
    this.listeners = {};
    this.children = [];
    this.parentElement = parent;
    this.textContent = '';
    this.value = '';
    this.hidden = false;
    this.disabled = false;
    this.title = '';
  }
  addEventListener(name, handler) { this.listeners[name] = handler; }
  setAttribute(name, value) { this.attributes[name] = value; }
  closest(selector) {
    const wantedClass = selector.startsWith('.') ? selector.slice(1) : null;
    let node = this;
    while (node) {
      if (wantedClass && node.className.split(/\s+/).includes(wantedClass)) return node;
      if (!wantedClass && node.tag === selector) return node;
      node = node.parentElement;
    }
    return null;
  }
  append(...elements) {
    for (const element of elements) {
      element.parentElement = this;
      this.children.push(element);
    }
  }
  replaceChildren() { this.children = []; }
  focus() { this.focused = true; }
}

function makeProgression(overrides = {}) {
  return {
    stage: 'Baby',
    next_stage: 'Child',
    seconds_until_growth: 3590,
    growth_percent: 0,
    bond_level: 1,
    bond_progress: 0,
    care_points: 0,
    achievements: [
      { title: 'First little care', description: 'Share your first helpful care action.', unlocked: false },
      { title: 'Good friends', description: 'Reach bond level 2 together.', unlocked: false },
      { title: 'All grown up', description: 'Raise your buddy to adulthood.', unlocked: false },
    ],
    ...overrides,
  };
}

function data(pet = {}, message = null, extra = {}) {
  const petObj = pet === null ? null : {
    name: 'Mochi',
    born: 1000,
    last_tick: 1000,
    fullness: 80,
    happiness: 80,
    energy: 80,
    hygiene: 80,
    health: 100,
    sleeping: false,
    last_action: 0,
    care_points: 0,
    died_at: null,
    ...pet,
  };
  const { events = [], server_time = 1010, progression = petObj ? makeProgression({ care_points: petObj.care_points }) : null, action_applied } = extra;
  const snapshot = { pet: petObj, progression, events, message, server_time };
  if (action_applied !== undefined) snapshot.action_applied = action_applied;
  return snapshot;
}

const flush = () => new Promise(setImmediate);

async function fixture(initial, options = {}) {
  const elements = new Map();
  for (const match of html.matchAll(/<([a-z0-9-]+)([^>]*\bid="([^"]+)"[^>]*)>/gi)) {
    const [, tag, attrs, id] = match;
    const el = new Element(tag.toLowerCase(), new Element('div'));
    el.hidden = /\bhidden\b/.test(attrs);
    const classMatch = attrs.match(/\bclass="([^"]+)"/);
    if (classMatch) el.className = classMatch[1];
    elements.set(id, el);
  }
  const statContainers = new Map();
  for (const name of ['fullness', 'happiness', 'energy', 'hygiene', 'health']) {
    const statRow = new Element('div');
    statRow.className = 'stat';
    statRow.dataset.stat = name;
    const progress = elements.get(`stat-${name}`);
    assert.ok(progress, `Missing #stat-${name}`);
    progress.parentElement = statRow;
    statContainers.set(name, statRow);
  }
  const growthStageSpans = [...html.matchAll(/<div class="growth-stages">(.*?)<\/div>/g)][0][1]
    .matchAll(/<span>([^<]+)<\/span>/g);
  const stageSpans = [...growthStageSpans].map((m) => {
    const span = new Element('span');
    span.textContent = m[1];
    return span;
  });
  const buttons = [...html.matchAll(/<button[^>]+data-action="([^"]+)"/g)].map((m) => {
    const element = new Element('button');
    element.dataset.action = m[1];
    element.disabled = true;
    return element;
  });
  const roomButtons = [...html.matchAll(/<button[^>]+data-room-action="([^"]+)"/g)].map((m) => {
    const element = new Element('button');
    element.dataset.roomAction = m[1];
    element.disabled = true;
    return element;
  });
  const calls = [];
  const network = { handler: async () => initial };
  const timers = new Map();
  const intervals = [];
  const docListeners = {};
  const winListeners = {};
  let timerId = 0;
  let nowMs = options.nowMs ?? 1_010_000;
  class FakeDate extends Date {
    static now() { return nowMs; }
  }
  const documentMock = {
    hidden: Boolean(options.hidden),
    getElementById: (id) => {
      assert.ok(elements.has(id), `Unknown HTML id: ${id}`);
      return elements.get(id);
    },
    querySelectorAll: (selector) => {
      if (selector === '[data-action]') return buttons;
      if (selector === '[data-room-action]') return roomButtons;
      if (selector === '.growth-stages span') return stageSpans;
      return [];
    },
    createElement: (tag) => new Element(tag),
    addEventListener(name, handler) { docListeners[name] = handler; },
  };
  const context = vm.createContext({
    document: documentMock,
    window: { addEventListener(name, handler) { winListeners[name] = handler; } },
    AbortSignal,
    Date: FakeDate,
    console,
    setInterval(handler, ms) { intervals.push({ handler, ms }); return intervals.length; },
    setTimeout(handler) { timers.set(++timerId, handler); return timerId; },
    clearTimeout(id) { timers.delete(id); },
    fetch: async (url, fetchOptions) => {
      calls.push({ url, options: fetchOptions });
      const result = await network.handler(url, fetchOptions);
      if (result && typeof result === 'object' && ('ok' in result || 'status' in result || 'rawText' in result)) {
        const ok = result.ok ?? ((result.status ?? 200) >= 200 && (result.status ?? 200) < 300);
        const status = result.status ?? (ok ? 200 : 500);
        return {
          ok,
          status,
          json: async () => {
            if ('rawText' in result) return JSON.parse(result.rawText);
            return result.body;
          },
        };
      }
      return { ok: true, status: 200, json: async () => result };
    },
  });
  vm.runInContext(script, context);
  await flush();
  return {
    get: (id) => elements.get(id),
    stat: (name) => statContainers.get(name),
    stageSpans,
    button: (action) => buttons.find((b) => b.dataset.action === action),
    roomButton: (action) => roomButtons.find((b) => b.dataset.roomAction === action),
    document: documentMock,
    docListeners,
    winListeners,
    network,
    calls,
    timers,
    intervals,
    advanceNow: (ms) => { nowMs += ms; },
    run: (code) => vm.runInContext(code, context),
  };
}

test('successful care animates each action and wake, then returns to idle', async () => {
  const ui = await fixture(data());
  let carePoints = 0;
  for (const action of ['feed', 'play', 'clean', 'sleep', 'medicine']) {
    if (action !== 'sleep') carePoints += 4;
    ui.network.handler = async () => data(
      { sleeping: action === 'sleep', care_points: carePoints, last_action: action === 'sleep' ? 0 : 1010 },
      'Done!',
      { action_applied: true },
    );
    await ui.button(action).listeners.click();
    assert.equal(ui.calls.at(-1).url, 'api/pet/actions');
    assert.equal(ui.get('habitat').dataset.action, action);
    assert.equal(ui.timers.size, 1, 'A new animation cancels the previous cleanup');
  }
  ui.network.handler = async () => data({ sleeping: false, care_points: carePoints }, 'Good morning!', { action_applied: true });
  await ui.button('sleep').listeners.click();
  assert.equal(ui.get('habitat').dataset.action, 'wake');
  [...ui.timers.values()][0]();
  assert.equal(ui.get('habitat').dataset.action, undefined);
});

test('gameplay-rejected HTTP 200 care does not animate, and dead pet clears active effects', async () => {
  const ui = await fixture(data({ fullness: 100, care_points: 4, last_action: 1000 }));
  // Explicit action_applied: false from backend (HTTP 200)
  ui.network.handler = async () => data(
    { fullness: 100, care_points: 4, last_action: 1000 },
    'Already full! Save that snack for later.',
    { action_applied: false },
  );
  await ui.button('feed').listeners.click();
  assert.equal(ui.get('habitat').dataset.action, undefined);
  assert.equal(ui.get('message').textContent, 'Already full! Save that snack for later.');
  assert.equal(ui.get('connection').dataset.state, 'online');

  // Fallback without action_applied when pet state is unchanged
  ui.network.handler = async () => data(
    { fullness: 100, care_points: 4, last_action: 1000 },
    'Give your buddy a moment!',
  );
  await ui.button('feed').listeners.click();
  assert.equal(ui.get('habitat').dataset.action, undefined);

  // Accepted care animates, then death on poll clears active effects
  ui.network.handler = async () => data({ care_points: 8, last_action: 1010 }, 'Splish splash!', { action_applied: true });
  await ui.button('clean').listeners.click();
  assert.equal(ui.get('habitat').dataset.action, 'clean');
  ui.network.handler = async () => data({ health: 0, died_at: 1010 });
  await ui.run('poll()');
  assert.equal(ui.get('habitat').dataset.action, undefined);
  assert.equal(ui.timers.size, 0);
});

test('HTTP errors (JSON 409, non-JSON 502 HTML) and network errors are handled accurately', async () => {
  const ui = await fixture(data(null));
  // 409 JSON error on hatch through real request() path
  ui.get('pet-name-input').value = 'Mochi';
  ui.network.handler = async () => ({
    ok: false,
    status: 409,
    body: { error: 'A buddy is already living here.' },
  });
  ui.get('hatch-form').listeners.submit({ preventDefault() {} });
  await flush();
  assert.equal(ui.get('message').textContent, 'A buddy is already living here.');
  assert.equal(ui.get('message').parentElement.dataset.error, 'true');
  assert.equal(ui.get('connection').dataset.state, 'online');

  // Non-JSON 502 HTML error from reverse proxy during poll() does not misreport as offline
  ui.network.handler = async () => ({
    ok: false,
    status: 502,
    rawText: '<html><body>502 Bad Gateway</body></html>',
  });
  await ui.run('poll()');
  assert.equal(ui.get('message').textContent, 'Request failed (HTTP 502)');
  assert.equal(ui.get('message').parentElement.dataset.error, 'true');
  assert.equal(ui.get('connection').dataset.state, 'online');

  // Network failure (no .status) during mutate() marks offline and warns action not retried
  ui.network.handler = async () => { throw new Error('Connection reset'); };
  ui.get('hatch-form').listeners.submit({ preventDefault() {} });
  await flush();
  assert.equal(ui.get('connection').dataset.state, 'offline');
  assert.match(ui.get('message').textContent, /hasn’t been retried/);
  assert.equal(ui.get('message').parentElement.dataset.error, 'true');
});

test('hatches from the nursery, validates length/control chars/blank names, and renders safely as text', async () => {
  const ui = await fixture(data(null));
  assert.equal(ui.get('hatch-form').hidden, false);
  assert.equal(ui.button('feed').disabled, true);
  assert.equal(ui.get('habitat-art').attributes['aria-label'], 'A spotted egg waiting to hatch in a peaceful garden');

  // Too long (>20 chars)
  ui.get('pet-name-input').value = 'a'.repeat(21);
  ui.get('hatch-form').listeners.submit({ preventDefault() {} });
  assert.match(ui.get('message').textContent, /20 characters/);
  assert.equal(ui.calls.length, 1);

  // Control characters rejected
  ui.get('pet-name-input').value = 'Mochi\u0007';
  ui.get('hatch-form').listeners.submit({ preventDefault() {} });
  assert.match(ui.get('message').textContent, /control characters/);
  assert.equal(ui.calls.length, 1);

  // Blank name submits empty string (backend defaults to Mochi)
  ui.get('pet-name-input').value = '   ';
  ui.network.handler = async () => data({ name: 'Mochi' }, 'Mochi hatched!');
  ui.get('hatch-form').listeners.submit({ preventDefault() {} });
  await flush();
  assert.equal(ui.calls[1].url, 'api/pet');
  assert.deepEqual(JSON.parse(ui.calls[1].options.body), { name: '' });

  // HTML-like name rendered safely via textContent
  const ui2 = await fixture(data(null));
  const name = '<img src=x>';
  ui2.get('pet-name-input').value = name;
  ui2.network.handler = async () => data({ name }, 'Hatched!');
  ui2.get('hatch-form').listeners.submit({ preventDefault() {} });
  await flush();
  assert.equal(ui2.get('pet-name').textContent, name);
  assert.equal(ui2.get('habitat-art').attributes['aria-label'], `${name}, a little green cat: happy & content`);
  assert.equal(ui2.get('hatch-form').hidden, true);
  assert.equal(ui2.button('feed').disabled, false);
});

test('care controls honor sleep, singular/plural cooldowns, death, and replacement flow', async () => {
  const ui = await fixture(data({ sleeping: true }));
  assert.equal(ui.button('feed').disabled, true);
  assert.equal(ui.button('sleep').disabled, false);
  assert.equal(ui.get('sleep-label').textContent, 'Wake up');

  ui.network.handler = async () => data({ sleeping: false }, 'Good morning!', { action_applied: true });
  await ui.button('sleep').listeners.click();
  assert.deepEqual(JSON.parse(ui.calls.at(-1).options.body), { action: 'sleep' });
  assert.equal(ui.button('feed').disabled, false);

  // Cooldown 4s -> plural "seconds"
  ui.network.handler = async () => data({ last_action: 1009 });
  await ui.run('poll()');
  assert.equal(ui.button('feed').disabled, true);
  assert.equal(ui.button('feed').title, 'Give your buddy 4 more seconds');
  assert.equal(ui.button('sleep').disabled, false);

  // Cooldown 1s -> singular "second"
  ui.network.handler = async () => data({ last_action: 1006 });
  await ui.run('poll()');
  assert.equal(ui.button('feed').title, 'Give your buddy 1 more second');

  // Death + entering replacement hides dead stats, clears dataset.stage, and updates title/care-note
  ui.network.handler = async () => data({ health: 0, fullness: 10, died_at: 1010 });
  await ui.run('poll()');
  assert.equal(ui.get('farewell').hidden, false);
  assert.equal(ui.button('sleep').disabled, true);
  assert.equal(ui.stat('fullness').dataset.low, 'true');
  assert.equal(ui.get('habitat').dataset.stage, 'Baby');

  const offsetBefore = ui.run('serverOffset');
  ui.advanceNow(15_000);
  const callsBefore = ui.calls.length;
  ui.get('new-egg').listeners.click();
  assert.equal(ui.run('serverOffset'), offsetBefore, 'Local re-render must not drift serverOffset');
  assert.equal(ui.get('hatch-form').hidden, false);
  assert.equal(ui.get('cancel-hatch').hidden, false);
  assert.equal(ui.get('habitat').dataset.stage, undefined);
  assert.equal(ui.get('value-fullness').textContent, '—');
  assert.equal(ui.stat('fullness').dataset.low, 'false');
  assert.equal(ui.button('feed').title, 'Finish naming your buddy first');
  assert.equal(ui.get('care-note').textContent, 'Finish naming your new buddy.');

  // Cancel preserves saved pet and serverOffset
  ui.advanceNow(10_000);
  ui.get('cancel-hatch').listeners.click();
  assert.equal(ui.run('serverOffset'), offsetBefore, 'Cancel must not drift serverOffset');
  assert.equal(ui.get('hatch-form').hidden, true);
  assert.equal(ui.calls.length, callsBefore, 'Opening/cancelling a new egg must not change the saved pet');

  // Submitting replacement actually posts to api/pet
  ui.get('new-egg').listeners.click();
  ui.get('pet-name-input').value = 'Nori';
  ui.network.handler = async () => data({ name: 'Nori', health: 100 }, 'Nori hatched!');
  ui.get('hatch-form').listeners.submit({ preventDefault() {} });
  await flush();
  assert.equal(ui.calls.at(-1).url, 'api/pet');
  assert.equal(ui.get('pet-name').textContent, 'Nori');
  assert.equal(ui.get('hatch-form').hidden, true);
});

test('events list renders LATEST, preserves initial welcome message, deduplicates, and stays XSS-safe', async () => {
  const initialEvents = ['<b>Yum!</b> A snack.', 'Mochi hatched!'];
  const ui = await fixture(data({}, null, { events: initialEvents }));
  assert.equal(ui.get('message').textContent, 'A familiar face, a lovely little moment. Welcome home.');
  const items = ui.get('memories').children;
  assert.equal(items.length, 2);
  assert.equal(items[0].children[1].textContent, '<b>Yum!</b> A snack.');
  assert.equal(items[0].children[2].textContent, 'LATEST');
  assert.equal(items[1].children[2].textContent, '');

  // Same events on next poll do not rebuild DOM or clobber message
  ui.network.handler = async () => data({}, null, { events: initialEvents });
  await ui.run('poll()');
  assert.equal(ui.get('memories').children, items);
  assert.equal(ui.get('message').textContent, 'A familiar face, a lovely little moment. Welcome home.');

  // New event updates memories and announces latest event
  ui.network.handler = async () => data({}, null, { events: ['Splish splash!', ...initialEvents] });
  await ui.run('poll()');
  assert.equal(ui.get('memories').children.length, 3);
  assert.equal(ui.get('message').textContent, 'Splish splash!');
});

test('disconnects disable care and recover on the next successful poll or online event', async () => {
  const ui = await fixture(data());
  ui.network.handler = async () => { throw new Error('Connection refused'); };
  await ui.run('poll()');
  assert.equal(ui.get('connection').dataset.state, 'offline');
  assert.equal(ui.button('feed').disabled, true);
  ui.network.handler = async () => data();
  await ui.winListeners.online();
  assert.equal(ui.get('connection').dataset.state, 'online');
  assert.equal(ui.button('feed').disabled, false);
  assert.match(ui.get('message').textContent, /connected again/);
});

test('document.hidden suppresses poll() and idle 250ms ticks; visibilitychange resumes', async () => {
  const ui = await fixture(data({ last_action: 0 }));
  const callsAfterInit = ui.calls.length;
  ui.document.hidden = true;
  await ui.run('poll()');
  assert.equal(ui.calls.length, callsAfterInit, 'Hidden tab must not poll');

  // 250ms interval skips when idle (no active cooldown)
  const controlsInterval = ui.intervals.find((i) => i.ms === 250);
  assert.ok(controlsInterval, 'Expected 250ms controls interval');
  ui.document.hidden = false;
  ui.get('care-note').textContent = 'sentinel';
  controlsInterval.handler();
  assert.equal(ui.get('care-note').textContent, 'sentinel', 'Idle 250ms tick should skip DOM updates');

  // When cooldown is active and visible, 250ms tick updates controls; when hidden, it skips
  ui.network.handler = async () => data({ last_action: 1009 });
  await ui.run('poll()');
  ui.document.hidden = true;
  ui.get('care-note').textContent = 'hidden-sentinel';
  controlsInterval.handler();
  assert.equal(ui.get('care-note').textContent, 'hidden-sentinel');

  ui.document.hidden = false;
  ui.advanceNow(4_000);
  controlsInterval.handler();
  assert.equal(ui.button('feed').disabled, false);

  // visibilitychange triggers poll when becoming visible
  const beforeVisible = ui.calls.length;
  ui.docListeners.visibilitychange();
  await flush();
  assert.equal(ui.calls.length, beforeVisible + 1);
});

test('a stale poll cannot overwrite a newer care response', async () => {
  const ui = await fixture(data());
  let resolvePoll;
  ui.network.handler = (url, options) => options.method === 'GET'
    ? new Promise((resolve) => { resolvePoll = resolve; })
    : Promise.resolve(data({ fullness: 100, last_action: 1010, care_points: 4 }, 'Yum!', { action_applied: true }));
  const pending = ui.run('poll()');
  await ui.button('feed').listeners.click();
  assert.equal(ui.get('value-fullness').textContent, '100 / 100');
  resolvePoll(data({ fullness: 80 }));
  await pending;
  assert.equal(ui.get('value-fullness').textContent, '100 / 100');
  assert.equal(ui.get('message').textContent, 'Yum!');
});

test('renders server growth, stage highlight, bond aria-valuetext, low stat marker, and unlocked milestones', async () => {
  const snapshot = data({ fullness: 20, care_points: 46 }, null, {
    progression: {
      stage: 'Child',
      next_stage: 'Teen',
      seconds_until_growth: 5400,
      growth_percent: 70,
      bond_level: 2,
      bond_progress: 6,
      care_points: 46,
      achievements: [
        { title: 'First little care', description: 'Share your first helpful care action.', unlocked: true },
        { title: 'All grown up', description: 'Raise your buddy to adulthood.', unlocked: false },
      ],
    },
  });
  const ui = await fixture(snapshot);
  assert.equal(ui.get('growth-panel').hidden, false);
  assert.equal(ui.get('growth-progress').value, 70);
  assert.match(ui.get('growth-time').textContent, /1h 30m/);
  assert.equal(ui.stageSpans.find((s) => s.textContent === 'Child').dataset.current, 'true');
  assert.equal(ui.stageSpans.find((s) => s.textContent === 'Baby').dataset.current, 'false');
  assert.equal(ui.stat('fullness').dataset.low, 'true');
  assert.equal(ui.stat('happiness').dataset.low, 'false');
  assert.equal(ui.get('bond-level').textContent, 'Bond level 2');
  assert.equal(ui.get('bond-progress').value, 6);
  assert.equal(ui.get('bond-progress').attributes['aria-valuetext'], '6 out of 40 toward bond level 3');
  assert.equal(ui.get('achievements').children.length, 2);
  assert.equal(ui.get('achievements').children[0].dataset.unlocked, 'true');
  assert.equal(ui.get('achievements').children[1].dataset.unlocked, 'false');
  assert.equal(ui.get('habitat').dataset.stage, 'Child');

  snapshot.pet.health = 0;
  snapshot.pet.died_at = 1010;
  snapshot.progression.seconds_until_growth = null;
  ui.network.handler = async () => snapshot;
  await ui.run('poll()');
  assert.equal(ui.get('growth-time').textContent, 'A life to remember');
  ui.get('new-egg').listeners.click();
  assert.equal(ui.get('growth-panel').hidden, true);
  assert.equal(ui.get('achievements-section').hidden, true);
});

test('room furniture hotspots trigger care actions, move buddy spot, and honor sleep/cooldown', async () => {
  const ui = await fixture(data());
  const expectedSpots = { feed: 'bowl', play: 'play', clean: 'tub', sleep: 'bed', medicine: 'meds' };
  for (const action of ['feed', 'play', 'clean', 'sleep', 'medicine']) {
    ui.network.handler = async () => data(
      { sleeping: action === 'sleep', last_action: action === 'sleep' ? 0 : 1010, care_points: 4 },
      'Done!',
      { action_applied: true },
    );
    await ui.roomButton(action).listeners.click();
    assert.equal(ui.calls.at(-1).url, 'api/pet/actions');
    assert.deepEqual(JSON.parse(ui.calls.at(-1).options.body), { action });
    assert.equal(ui.get('habitat').dataset.action, action);
    assert.equal(ui.get('habitat').dataset.spot, expectedSpots[action]);
    assert.equal(ui.get('pet-bubble').hidden, false);
    assert.ok(ui.get('pet-bubble').textContent.length > 0);
  }

  // Cooldown disables non-sleep furniture hotspots, while sleep hotspot stays enabled
  ui.network.handler = async () => data({ last_action: 1009, sleeping: false });
  await ui.run('poll()');
  assert.equal(ui.roomButton('feed').disabled, true);
  assert.equal(ui.roomButton('sleep').disabled, false);

  // Sleeping state sets spot to bed and updates sleep hotspot tag
  ui.network.handler = async () => data({ sleeping: true });
  await ui.run('poll()');
  assert.equal(ui.get('habitat').dataset.spot, 'bed');
  assert.equal(ui.get('room-sleep-tag').textContent, 'Pet bed · Wake up');
  assert.equal(ui.roomButton('play').disabled, true);
});

test('direct petting, sleep-pat, egg-tap, room mood markers, and idle wandering work locally', async () => {
  const ui = await fixture(data(null));
  const callsAtStart = ui.calls.length;
  // Nursery egg tap
  ui.get('egg-hitbox').listeners.click();
  assert.equal(ui.get('habitat').dataset.action, 'egg-tap');
  assert.equal(ui.get('pet-bubble').hidden, false);
  assert.equal(ui.calls.length, callsAtStart);
  assert.equal(ui.timers.size, 1);

  // Hatched pet with low hygiene and low fullness sets messy & hungry room flags
  ui.network.handler = async () => data({ hygiene: 20, fullness: 20, last_action: 1009 });
  await ui.run('poll()');
  assert.equal(ui.get('habitat').dataset.messy, 'true');
  assert.equal(ui.get('habitat').dataset.hungry, 'true');

  // Direct pet works even during care cooldown with zero network calls
  const callsBeforePet = ui.calls.length;
  ui.get('pet-hitbox').listeners.click();
  assert.equal(ui.get('habitat').dataset.action, 'pet');
  assert.equal(ui.get('pet-bubble').hidden, false);
  assert.equal(ui.calls.length, callsBeforePet);
  assert.equal(ui.timers.size, 1);

  // Finish animation timer -> clears action and bubble, timers.size === 0
  [...ui.timers.values()][0]();
  assert.equal(ui.get('habitat').dataset.action, undefined);
  assert.equal(ui.get('pet-bubble').hidden, true);
  assert.equal(ui.timers.size, 0);

  // Idle wandering interval moves buddy when visible, awake, and not animating
  const wanderInterval = ui.intervals.find((i) => i.ms === 4800);
  assert.ok(wanderInterval, 'Expected 4800ms wander interval');
  const spotBefore = ui.get('habitat').dataset.spot;
  wanderInterval.handler();
  assert.notEqual(ui.get('habitat').dataset.spot, spotBefore);
  assert.equal(ui.timers.size, 0);

  // Hidden tab skips wandering
  const spotWhenHidden = ui.get('habitat').dataset.spot;
  ui.document.hidden = true;
  wanderInterval.handler();
  assert.equal(ui.get('habitat').dataset.spot, spotWhenHidden);
  ui.document.hidden = false;

  // Sleeping pet pat triggers sleep-pat without waking pet
  ui.network.handler = async () => data({ sleeping: true });
  await ui.run('poll()');
  ui.get('pet-hitbox').listeners.click();
  assert.equal(ui.get('habitat').dataset.action, 'sleep-pat');
  assert.equal(ui.get('habitat').dataset.spot, 'bed');
});
