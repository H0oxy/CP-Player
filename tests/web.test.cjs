// Run the actual inline scripts with local responses and a small DOM stand-in.
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const { test } = require("node:test");
const vm = require("node:vm");

function element() {
  const classes = new Set();
  return {
    children: [], dataset: {}, value: "", style: { setProperty() {} },
    get firstChild() { return this.children[0] ?? this; },
    get lastChild() { return this.children.at(-1) ?? this; },
    set className(v) { v.split(" ").forEach(c => classes.add(c)); },
    classList: {
      contains: c => classes.has(c), add: c => classes.add(c), remove: c => classes.delete(c),
      toggle: (c, flag) => flag ? classes.add(c) : classes.delete(c)
    },
    addEventListener(type, cb) { this["on" + type] = cb; },
    append(...items) { this.children = this.children.filter(c => !items.includes(c)).concat(items); },
    replaceChildren(...items) { this.children = items; },
    setAttribute(k, v) { if (k.startsWith("data-")) this.dataset[k.slice(5)] = v; else this[k] = v; },
    getAttribute(k) { return this[k]; }, removeAttribute(k) { delete this[k]; },
    querySelector() { return this; }, closest(s) { return s === ".item" ? this : null; },
    getBoundingClientRect() { return {top: 0, height: 10}; },
    setPointerCapture() {}, load() {}
  };
}

async function page(name, data) {
  const ids = {}, timers = new Map(), posts = [];
  const get = id => ids[id] ??= element();
  const context = vm.createContext({
    document: {
      getElementById: get, createElement: element, createElementNS: element,
      addEventListener() {}, querySelectorAll: () => [], documentElement: element()
    },
    AbortController, performance, location: {hash: ""}, localStorage: {getItem() {}}, innerHeight: 600,
    addEventListener() {}, requestAnimationFrame(fn) { if (name === "widget") fn(); },
    setTimeout(fn, ms) { timers.set(ms, fn); return ms; },
    clearTimeout(id) { timers.delete(id); }, setInterval() {}, clearInterval() {},
    async fetch(path, options) {
      if (options.body) posts.push(JSON.parse(options.body));
      const result = data[path];
      if (result === undefined) throw Error("offline");
      return {ok: true, json: async () => result};
    }
  });
  const html = readFileSync(join(__dirname, "../web", name + ".html"), "utf8");
  vm.runInContext(html.match(/<script>([\s\S]*?)<\/script>/)[1], context);
  await new Promise(resolve => setImmediate(resolve));
  return {get, timers, posts, tick: context.tick, run: expr => vm.runInContext(expr, context)};
}

test("widget tolerates transient failures, closes the clip and recovers reused IDs", async () => {
  const state = {instance: 1, widget: "clip", expand: 8,
    now: {eid: 1, session: 1, playing: true, elapsed: 0, clip: true, title: "A", artist: "A"}};
  const data = {"/api/state": state};
  const {get, timers, tick} = await page("widget", data);
  const island = get("island");
  assert.equal(island.dataset.state, "clip");
  assert.ok(get("video").src);
  delete data["/api/state"];
  await tick(); await tick();
  assert.equal(island.dataset.state, "clip");
  await tick();
  assert.equal(island.dataset.state, "pill");
  assert.equal(get("video").src, undefined);
  timers.get(380)();
  assert.equal(island.dataset.state, "hidden");
  data["/api/state"] = state;
  state.now.artist = "B";
  await tick();
  assert.equal(get("sub").textContent, "B");
  state.instance++;
  state.now.artist = "C";
  await tick();
  assert.equal(get("sub").textContent, "C");
});

test("reorder and play use the same track even before the list refreshes", async () => {
  const tracks = ["A","B","C"].map(url => ({url, title: url}));
  const data = {
    "/api/state": {instance: 1, rev: 1, notices: [], queue: []},
    "/api/library": {rev: 1, active: "p", blacklist: [], lists: [{id: "p", name: "test", tracks}]},
    "/api/cmd": {ok: true}
  };
  const {get, posts} = await page("panel", data);
  const list = get("pl-tracks"), a = list.children[0];
  list.onpointerdown({button: 0, clientY: 0, target: a});
  list.onpointermove({clientY: 100});
  list.onpointerup({type: "pointerup"});
  assert.equal(list.children[2], a);
  await a.lastChild.firstChild.onclick();
  assert.deepEqual(posts[0], {cmd: "pl_move", id: "p", from: 0, to: 2, url: "A"});
  assert.equal(posts[1].cmd, "pl_play");
  assert.equal(posts[1].url, "A");
});

test("panel preserves write errors, retries explicitly and never reports a failed reward as saved", async () => {
  const state = {rev: 0, notices: [], queue: [], library_error: "Ошибка записи", library_retry: true};
  const data = {"/api/state": state, "/api/cmd": {ok: false, error: state.library_error}};
  const {get, posts, tick, run} = await page("panel", data);
  assert.equal(get("library-error").textContent, state.library_error);
  await get("library-retry").onclick();
  assert.equal(posts[0].cmd, "pl_save");
  assert.equal(get("toasts").lastChild.textContent, state.library_error);
  state.library_retry = false;
  await tick();
  assert.ok(get("library-retry").classList.contains("hidden"));
  state.library_error = null;
  await tick();
  assert.ok(get("library-warning").classList.contains("hidden"));
  delete data["/api/cmd"];
  await get("tw-save").onclick();
  assert.equal(get("toasts").lastChild.textContent, "Плеер не отвечает");
  assert.match(run("STATUS.pending"), /Twitch/);
  assert.equal(run("trackUrl('youtu.be/abcd')"), "https://youtu.be/abcd");
});

test("a late poll cannot hide a newer warning and a volume drag posts the last value once", async () => {
  const state = {rev: 0, notices: [], queue: []};
  const data = {"/api/state": state, "/api/cmd": {ok: true}};
  const {get, posts, timers, tick, run} = await page("panel", data);
  run("let complete; const original = fetch; fetch = () => new Promise(resolve => complete = resolve)");
  const slow = tick();
  run("fetch = original");
  state.library_error = "Ошибка";
  await tick();
  run("complete({json: async () => ({rev: 0, notices: [], queue: []})})");
  await slow;
  assert.equal(get("library-error").textContent, "Ошибка");
  const slider = get("v-self");
  slider.value = 25; slider.oninput();
  slider.value = 55; slider.onchange();
  assert.ok(!timers.has(60));
  assert.deepEqual(posts, [{cmd: "volume", which: "self", value: 0.55}]);
});
