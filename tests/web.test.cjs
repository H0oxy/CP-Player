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
    getBoundingClientRect() { return {top: 0, height: 10, left: 0, width: 100}; },
    replaceWith() {},
    setPointerCapture() {}, load() {}
  };
}

async function page(name, data, globals = {}) {
  const ids = {}, timers = new Map(), posts = [];
  const get = id => ids[id] ??= element();
  const html = readFileSync(join(__dirname, "../web", name + ".html"), "utf8");
  const waves = [...html.matchAll(/<div class="bars">(.*?)<\/div>/g)]
    .map(match => ({children: Array.from(match[1].matchAll(/<i>/g), element)}));
  const context = vm.createContext({
    document: {
      getElementById: get, createElement: element, createElementNS: element,
      addEventListener() {}, querySelectorAll: selector => selector === ".bars" ? waves : [], documentElement: element()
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
    },
    ...globals
  });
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
  assert.deepEqual(posts[0], {cmd: "pl_move", instance: 1, id: "p", target: "C", after: true, url: "A"});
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
  assert.equal(run("STATUS.fulfilled"), "Выполнено в Twitch");
  state.history_blocked = true;
  await tick();
  assert.match(get("history-warning").textContent, /приостановлено/);
  state.history_blocked = false; state.history_dirty = true;
  await tick();
  assert.match(get("history-warning").textContent, /повторит запись/);
  state.history_dirty = false;
  await tick();
  assert.ok(get("history-warning").classList.contains("hidden"));
  assert.equal(run("trackUrl('youtu.be/abcd')"), "https://youtu.be/abcd");
});

test("queue moves keep the drop target across a concurrent play and reconnects do not prompt for login", async () => {
  const state = {instance: 3, rev:0, notices:[], queue:[1,2,3,4].map(eid=>({eid,title:String(eid)})),
    twitch:{client_id:true,busy:true}};
  const {get,posts,tick} = await page("panel",{"/api/state":state,"/api/cmd":{ok:true}});
  assert.match(get("dj").lastChild.textContent,/подключается/);
  const list = get("queue");
  list.onpointerdown({button:0,clientY:0,target:list.children[1]});
  list.onpointermove({clientY:100});
  state.queue.shift();
  await tick();
  list.onpointerup({type:"pointerup"});
  assert.deepEqual(posts,[{cmd:"q_move",instance:3,eid:2,target:4,after:true}]);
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

test("video errors fall back to the cover for this session and a stalled level poll times out", async () => {
  const state = {instance: 1, widget: "clip", expand: 8,
    now: {eid: 1, session: 8, clip: true, playing: true, elapsed: 0, title: "Test"}};
  const {get, timers, tick, run} = await page("widget", {"/api/state":state});
  const video = get("video");
  video.onerror();
  assert.equal(get("island").dataset.state, "expanded");
  await tick();
  assert.equal(video.src, undefined);
  state.now.session++;
  await tick();
  assert.ok(video.src);
  run("fetch = (path, {signal}) => new Promise((resolve, reject) => signal.addEventListener('abort', reject))");
  const poll = run("levels()");
  timers.get(1000)();
  await poll;
  assert.ok(timers.has(66));
});

test("the two six-bar waves follow bass, melody and cymbals without pinning at the limits", async () => {
  const state = {instance: 1, widget: "cover", expand: 8,
    now: {eid: 1, session: 8, playing: true, elapsed: 0, title: "Test"}};
  const {run, tick, get} = await page("widget", {"/api/state":state});
  const draw = run("drawLevels"), bars = run("bars");
  assert.equal(bars.length, 2);
  assert.ok(bars.every(group => group.length === 6));
  let time = 0;
  function sample(db, step = 33) {
    draw(db, time += step);
    const values = Array.from(bars[0], b => parseFloat(b.style.height));
    assert.deepEqual(values, Array.from(bars[1], b => parseFloat(b.style.height)));
    return values;
  }
  const steady = db => Array(5).fill(db);
  const first = sample(steady(-42));
  for (const db of [-56, -18, -38]) {
    for (let i=0; i<90; ++i) {
      const h = sample(steady(db));
      assert.ok(Math.max(...h) <= 97.5);
      if (i===89) {
        assert.ok(h.every(v => v>15 && v<68) && Math.min(h[2],h[3])>40, h.join(","));
        assert.ok(h[0]<h[1] && h[1]<h[2] && h[3]>h[4] && h[4]>h[5]);
      }
    }
  }
  const quiet = sample(steady(-38));
  const kick = sample([-8,-38,-38,-38,-38]);
  assert.ok(kick[2] > 86 && kick[2] > quiet[2]+25);
  assert.ok(kick[1] > quiet[1]+10 && kick[1] < kick[2]-20);
  assert.ok(kick[0] < kick[1] && Math.abs(kick[5]-quiet[5])<1);
  const decay = sample(steady(-38));
  assert.ok(kick[2]>decay[2] && decay[2]>quiet[2]+10);
  const melody = sample([-38,-38,-8,-38,-38], 66);
  assert.ok(melody[3] > melody[2] && melody[4] > quiet[4]+10);
  const hat = sample([-38,-38,-38,-38,-9], 66);
  assert.ok(hat[5]>hat[0]+20 && hat[4]>quiet[4]+10);
  for(let i=0;i<15;i++) sample(steady(-120));
  assert.ok(sample(steady(-120)).every(v => v<11));
  sample([-38,-38,-38,-38,NaN]);
  assert.ok(bars.every(group => group.every(bar => bar.style.height==="")));
  sample(steady(-8));
  state.now.session++;
  await tick();
  assert.ok(!get("island").classList.contains("live"));
  assert.deepEqual(sample(steady(-42)),first);
  state.now.playing=false; state.paused=true;
  await tick();
  assert.ok(bars.every(group => group.every(bar => bar.style.height==="")));
});

test("sustained mids keep the crest through small bass fluctuations but yield to a kick", async () => {
  for (const step of [33, 66]) {
    const state = {instance: 1, widget: "cover",
      now: {eid: 1, session: 8, playing: true, elapsed: 0, title: "Test"}};
    const {run, tick} = await page("widget", {"/api/state":state});
    const draw = run("drawLevels"), bars = run("bars[0]");
    let time = 0;
    function sample(bass) {
      draw([bass, -26, -25, -35, -42], time += step);
      return Array.from(bars, b => parseFloat(b.style.height));
    }
    const initial = sample(-23);
    for (let i = 0; i < 90; ++i) {
      const h = sample(i % 2 ? -24 : -22);
      if (i < 45) continue;
      assert.equal(h[3], Math.max(...h));
      assert.ok(h[3] - h[2] > 12 && h[3] - Math.min(...h) > 40, h.join(","));
    }
    const kick = sample(-1);
    assert.ok(kick[2] > 85 && kick[2] > kick[3]);
    state.now.session++;
    await tick();
    assert.deepEqual(sample(-23), initial);
  }
});

test("wave highlights follow the current artwork even when the previous image loads late", async () => {
  const images = [];
  class Image { constructor() { images.push(this); } }
  const {run} = await page("widget", {"/api/state":{instance:1, widget:"cover"}}, {Image});
  run(`
    document.documentElement.style.setProperty = function(k, v) { this[k] = v; };
    document.createElement = () => ({ getContext: () => ({
      drawImage(img) { this.pixels = img.pixels; },
      getImageData() { return {data: this.pixels}; }
    }) });
    tint("first"); tint("second");
  `);
  const palette = () => Array.from(run("['--tint','--wave-top'].map(k => document.documentElement.style[k])"));
  const fallback = palette();
  images[1].pixels = [90,25,220,255, 255,154,112,255];
  images[1].onload();
  const current = palette();
  assert.notDeepEqual(current, fallback);
  assert.ok(parseInt(current[1].slice(4)) > parseInt(current[0].slice(4)) + 40);
  images[0].pixels = [0,255,0,255];
  images[0].onload();
  assert.deepEqual(palette(), current);
  run('tint("third"); tint(null)');
  images[2].pixels = [0,255,0,255];
  images[2].onload();
  assert.deepEqual(palette(), fallback);
});

test("widget shows an order immediately, updates it in place and queues the next one", async () => {
  let events;
  class EventSource {
    constructor(url) { this.url = url; events = this; }
    addEventListener(type, cb) { this["on" + type] = cb; }
    close() { this.closed = true; }
  }
  const state = {instance: 1, widget:"cover", orders_seq:7};
  const data = {"/api/state":state};
  const {get, timers, posts, tick} = await page("widget",data,{EventSource});
  const emit = (seq,id,status,title) => events.onmessage({lastEventId:"1:" + seq,
    data: JSON.stringify({id,seq,status,title,user:"Listener"})});
  assert.equal(events.url, "/api/orders?instance=1&after=7&updates=true");
  emit(7, 0, "accepted", "Old");
  assert.equal(posts.length,0);
  emit(8, 1, "received", "Raw");
  assert.equal(get("island").dataset.state,"notice");
  assert.equal(get("n-label").textContent,"Заказ получен");
  assert.equal(get("n-title").textContent,"Проверяем…");
  emit(9, 2, "received", "Raw");
  emit(10, 1, "accepted", "A");
  emit(11, 2, "accepted", "B");
  emit(11, 2, "accepted", "Repeated");
  assert.equal(get("n-title").textContent,"A");
  timers.get(1800)();
  assert.equal(get("n-title").textContent,"B");
  assert.deepEqual(posts, [
    {instance:1, id:1, status:"received"}, {instance:1, id:1, status:"accepted"},
    {instance:1, id:2, status:"accepted"}
  ]);
  timers.get(1800)();
  emit(12, 3, "rejected", "Hidden");
  assert.equal(get("n-label").textContent,"Заказ не принят");
  assert.doesNotMatch(get("n-title").textContent,/Hidden/);
  const old = events;
  state.instance++; state.orders_seq = 0;
  await tick();
  assert.equal(old.closed,true);
  assert.equal(events.url, "/api/orders?instance=2&after=0&updates=true");
  old.onmessage({lastEventId:"1:13",data:JSON.stringify({seq:13, id:1, status:"accepted"})});
  assert.equal(posts.length,4);
});

test("widget recovers late order events when push delivery is unavailable", async () => {
  const state = {instance: 9, widget:"cover", orders_seq:3};
  const data = {"/api/state":state, "/api/orders?instance=9&after=3&poll=true":{instance:9,
    events:[{id:2,seq:4,status:"accepted",title:"A"},{id:3,seq:5,status:"accepted",title:"B"}]}};
  const {get,tick,timers} = await page("widget",data);
  state.orders_seq = 5;
  await tick();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(get("n-title").textContent,"A");
  timers.get(1800)();
  assert.equal(get("n-title").textContent,"B");
});

test("the state stream wins over an older poll, suppresses HTTP while healthy and falls back on disconnect", async () => {
  for (const name of ["widget", "panel"]) {
    let source;
    class EventSource {
      constructor(url) { this.url = url; source = this; this.readyState = 1; }
      addEventListener(type, cb) { this["on" + type] = cb; }
      close() { this.readyState = 2; }
    }
    const intervals = new Map();
    const track = id => ({instance: 9, widget:"cover", rev:0, queue:[], notices:[], orders_seq:0, expand:8,
      now:{eid:id,session:id,title:"Track" + id,artist:"Track" + id,playing:true,duration:90,elapsed:0}});
    const initial = track(1);
    const data = {"/api/state":initial};
    const {get,run,tick} = await page(name,data,{EventSource,setInterval(fn,ms){ intervals.set(ms,fn); }});
    const title = () => get(name === "panel" ? "np-title" : "sub").textContent;
    assert.equal(title(),"Track1");
    assert.match(source.url,name === "panel" ? /updates$/ : /orders.*updates=true/);
    run("let complete, calls = 0; const original = fetch; fetch = () => new Promise(resolve => {calls++; complete = resolve})");
    const pending = tick();
    source.onstate({data:JSON.stringify(track(2))});
    assert.equal(title(),"Track2");
    run("complete({ok:true,json:async()=>({instance:1,widget:'off',rev:0,queue:[],notices:[]})})");
    await pending;
    assert.equal(title(),"Track2");
    const check = intervals.get(name === "panel" ? 700 : 300);
    check();
    if (name === "widget") {
      source.onlevels({data:"[-40,-35,-42,-23,-60]"});
      assert.equal(get("island").classList.contains("live"),true);
      await run("levels()");
    }
    assert.equal(run("calls"),1);
    run("fetch = original");
    data["/api/state"] = track(3);
    source.readyState = 0;
    check();
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(title(),"Track3");
  }
});

test("history ignores a response superseded by a newer revision", async () => {
  const {run} = await page("panel", {"/api/state":{instance:1,rev:0,notices:[],queue:[]},
    "/api/history":{rev:3,items:[]}});
  run("let complete; const original = fetch; fetch = () => new Promise(resolve => complete = resolve)");
  const slow = run("loadHistory()");
  run("fetch = original");
  await run("loadHistory()");
  run("complete({json: async () => ({rev:2,items:[]})})");
  await slow;
  assert.equal(run("histRev"),3);
});

test("late imports respect navigation and a new playlist selects its explicit ID", async () => {
  const lib = {rev: 1, active:"a", lists:["a","b","c"].map(id=>({id,name:id,tracks:[]})), blacklist:[]};
  const data = {"/api/state":{instance:1,rev:1,notices:[],queue:[]}, "/api/library":lib};
  const {get,run} = await page("panel", data);
  run("let done; const original = fetch; fetch = (path,opts) => path === '/api/cmd' ? new Promise(resolve => done = resolve) : original(path,opts)");
  get("pl-url").value = "https://example.test/list";
  const add = get("pl-add").onclick();
  run("viewPl = 'b'");
  run("done({ok:true,json:async()=>({ok:true,pid:'c',name:'Mix',added:500,found:500,banned:0,truncated:true})})");
  await add;
  assert.equal(run("viewPl"),"b");
  assert.match(get("pl-status").textContent,/первые 500/);
  get("pl-new-name").value = "new";
  const create = get("pl-new-ok").onclick();
  lib.active = "new";
  lib.lists.push({id:"new",name:"new",tracks:[]});
  await run("loadLibrary()");
  assert.equal(run("viewPl"),"b");
  run("done({ok:true,json:async()=>({ok:true,pid:'new'})})");
  await create;
  assert.equal(run("viewPl"),"new");
});

test("seek gestures never retarget the next song and ban uses the displayed identity", async () => {
  const state = {instance: 3, rev:0, notices:[], queue:[], now:{eid:7, title:"A", duration:100, elapsed:0}};
  const {get,posts,tick} = await page("panel",{"/api/state":state,"/api/cmd":{ok:true}});
  const bar = get("np-seek");
  bar.onpointerdown({button:0,clientX:40});
  state.now = {...state.now, eid:8, title:"B"};
  await tick();
  bar.onpointerup();
  assert.equal(posts.length,0);
  await get("b-ban").onclick();
  assert.deepEqual(posts,[{cmd:"ban",instance:3,eid:8}]);
});

test("volume serializes writes and skips queued intermediate values", async () => {
  const {get,run,timers} = await page("panel",{"/api/state":{instance:1,rev:0,notices:[],queue:[]}});
  run("let done, sent=[]; fetch = (path,{body}) => {sent.push(JSON.parse(body).value); return new Promise(resolve => done = () => resolve({ok:true,json:async()=>({ok:true})}))}");
  const slider = get("v-self");
  slider.value = 25; slider.oninput(); timers.get(60)();
  slider.value = 55; slider.oninput(); timers.get(60)();
  slider.value = 80; slider.onchange();
  assert.equal(run("sent.join()"), "0.25");
  run("done()");
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(run("sent.join()"), "0.25,0.8");
  run("done()");
});

test("unsaved Twitch IDs retry only the save and discovered rewards can be linked", async () => {
  const reward = {id:"r",title:"Song",cost:50,enabled:true,auto_fulfill:true};
  const tw = {login:"test", rewards:[], unlinked:[reward], unsaved:true};
  const {get,run,posts} = await page("panel",{"/api/state":{instance:1,rev:0,notices:[],queue:[]},
    "/api/twitch":tw, "/api/cmd":{ok:true}});
  await run("loadTwitch()");
  assert.equal(get("tw-save").disabled,true);
  await get("tw-retry").onclick();
  tw.unsaved = false;
  await run("loadTwitch()");
  const row = get("tw-unlinked").firstChild;
  assert.match(row.children[1].lastChild.textContent,/вернуть нельзя/);
  await row.lastChild.onclick({currentTarget:row.lastChild});
  assert.deepEqual(posts,[{cmd:"tw_save"}, {cmd:"tw_link",rid:"r"}]);
});
