// Run the actual inline scripts with local responses and a small DOM stand-in.
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const { test } = require("node:test");
const vm = require("node:vm");

function element() {
  const classes = new Set();
  return {
    children: [], dataset: {}, value: "", style: { setProperty(k, v) { this[k] = v; }, getPropertyValue(k) { return this[k] ?? ""; } },
    get firstChild() { return this.children[0] ?? this; },
    get lastChild() { return this.children.at(-1) ?? this; },
    set className(v) { v.split(" ").forEach(c => classes.add(c)); },
    classList: {
      contains: c => classes.has(c), add: c => classes.add(c), remove: c => classes.delete(c),
      toggle: (c, flag) => flag ? classes.add(c) : classes.delete(c)
    },
    addEventListener(type, cb) { this["on" + type] = cb; },
    append(...items) {
      this.children = this.children.filter(c => !items.includes(c)).concat(items);
      for (const item of items) if (item && typeof item === "object") item.parentNode = item.parentElement = this;
    },
    replaceChildren(...items) { this.children = []; this.append(...items); },
    insertBefore(item, target) {
      this.children = this.children.filter(x => x !== item);
      this.children.splice(this.children.indexOf(target), 0, item);
      item.parentNode = item.parentElement = this;
    },
    scrollTop: 0, cloneNode() { return element(); }, focus() {}, scrollTo() {},
    remove() {
      if (this.parentNode) this.parentNode.children = this.parentNode.children.filter(el => el !== this);
      this.parentElement = this.parentNode = null;
    },
    showModal() { this.open = true; }, close() { this.open = false; },
    setAttribute(k, v) { if (k.startsWith("data-")) this.dataset[k.slice(5)] = v; else this[k] = v; },
    getAttribute(k) { return this[k]; }, removeAttribute(k) { delete this[k]; },
    querySelector() { return this; }, closest(s) { return s === ".item" ? this : null; },
    getBoundingClientRect() { return {top: 0, height: 10, left: 0, width: 100}; },
    replaceWith(item) {
      if (this.parentNode) {
        this.parentNode.insertBefore(item,this);
        this.remove();
      }
    },
    setPointerCapture() {}, load() {}
  };
}

async function page(name, data, globals = {}) {
  const ids = {}, timers = new Map(), posts = [];
  const get = id => ids[id] ??= Object.assign(element(), {id});
  const html = readFileSync(join(__dirname, "../web", name + ".html"), "utf8");
  const waves = [...html.matchAll(/<div class="bars">(.*?)<\/div>/g)]
    .map(match => ({children: Array.from(match[1].matchAll(/<i>/g), element)}));
  for (const [,id,htmlBars] of html.matchAll(/<span class="wave" id="([^"]+)"[^>]*>(.*?)<\/span>/g)) {
    get(id).replaceChildren(...Array.from(htmlBars.matchAll(/<i>/g), element));
  }
  const context = vm.createContext({
    document: {
      body: element(), getElementById: get, createElement: element, createElementNS: element,
      addEventListener() {}, querySelectorAll: selector => selector === ".bars" ? waves : [], documentElement: element()
    },
    AbortController, performance, location: {hash: ""}, localStorage: {getItem() {}}, innerHeight: 600, innerWidth: 390, cancelAnimationFrame() {},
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
  vm.runInContext(readFileSync(join(__dirname,"../web/music-meter.js"),"utf8"),context);
  if (name === "panel") vm.runInContext(readFileSync(join(__dirname,"../web/panel-i18n.js"),"utf8"),context);
  if (name === "panel") vm.runInContext(readFileSync(join(__dirname,"../web/studio.js"),"utf8"),context);
  if (name === "panel") vm.runInContext(readFileSync(join(__dirname,"../web/mix-preview.js"),"utf8"),context);
  if (name === "panel") vm.runInContext(readFileSync(join(__dirname,"../web/spotify.js"),"utf8"),context);
  vm.runInContext(html.match(/<script>([\s\S]*?)<\/script>/)[1], context);
  await new Promise(resolve => setImmediate(resolve));
  return {get, timers, posts, tick: context.tick, run: expr => vm.runInContext(expr, context)};
}

test("YouTube sign-in waits for consent, dismisses once and retries only the challenged entry", async () => {
  const state = {instance:42, rev:1, notices:[], queue:[], now:{eid:3, title:"Still playing"}};
  const data = {"/api/state":state,"/api/youtube":{ok:false,error:"Try a file"}};
  const {get, posts, tick} = await page("panel", data);
  const dialog = get("yt-login"), source = get("yt-source"), retry = get("yt-retry");
  assert.ok(!dialog.open);
  state.youtube_prompt = {id:12, eid:7, title:"Blocked <track>"};
  await tick();
  assert.ok(dialog.open && retry.disabled);
  assert.equal(get("yt-song").textContent, "Blocked <track>");
  get("yt-later").onclick();
  await tick();
  assert.ok(!dialog.open && !get("yt-notice").classList.contains("hidden"));
  get("yt-show").onclick();
  assert.ok(dialog.open);
  assert.equal(posts.length,0);
  source.value = "chrome"; source.onchange();
  assert.ok(!retry.disabled && !get("yt-remember").checked);
  const pending = retry.onclick();
  assert.ok(retry.disabled);
  await retry.onclick(); await pending;
  assert.deepEqual(posts,[{instance:42, eid:7, prompt:12, source:"chrome", remember:false}]);
  assert.equal(get("yt-status").textContent,"Try a file");
  assert.ok(dialog.open && !retry.disabled);
  source.value = "file"; source.onchange();
  assert.ok(!get("yt-file-help").classList.contains("hidden"));
  assert.ok(get("yt-browser-help").classList.contains("hidden"));
  data["/api/youtube"] = {ok:true,cancelled:true};
  await retry.onclick();
  assert.ok(dialog.open);
  data["/api/youtube"] = {ok:true};
  get("yt-remember").checked = true;
  await retry.onclick();
  assert.deepEqual(posts.at(-1),{instance:42,eid:7,prompt:12,source:"file",remember:true});
  assert.ok(!dialog.open);
  state.youtube_prompt = null;
  state.youtube_connected = true;
  await tick();
  assert.ok(!get("yt-connected").classList.contains("hidden"));
  await get("yt-disconnect").onclick();
  assert.deepEqual(posts.at(-1),{instance:42,action:"disconnect"});
});

test("a stale YouTube login response cannot close a new prompt", async () => {
  const state = {instance:7,rev:1,queue:[],notices:[],paused:true,youtube_prompt:{id:1,eid:2,title:"One"}};
  let release;
  const data = {"/api/state":state,"/api/youtube":new Promise(resolve => { release = resolve; })};
  const {get,tick} = await page("panel",data);
  get("yt-source").value="firefox";
  get("yt-source").onchange();
  const pending=get("yt-retry").onclick();
  state.youtube_prompt={id:2,eid:3,title:"Two"};
  await tick();
  release({ok:true});
  await pending;
  assert.ok(get("yt-login").open && get("yt-retry").disabled);
  assert.equal(get("yt-song").textContent,"Two");
  state.youtube_prompt=null;
  await tick();
  assert.ok(!get("yt-login").open && get("yt-notice").classList.contains("hidden"));
});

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
  const {get, posts, run} = await page("panel", data);
  await run("openPlaylist('p')");
  const list = get("pl-tracks"), a = list.children[0];
  list.onpointerdown({button: 0, clientY: 0, target: a});
  list.onpointermove({clientY: 100});
  list.onpointerup({type: "pointerup"});
  assert.equal(list.children[2], a);
  await a.firstChild.onclick();
  assert.deepEqual(posts[0], {cmd: "pl_move", instance: 1, id: "p", target: "C", after: true, url: "A"});
  assert.equal(posts[1].cmd, "pl_play");
  assert.equal(posts[1].url, "A");
});

test("playlist covers pause and resume only the current playlist entry", async () => {
  const song = {url:"https://example.test/a", title:"A"};
  const other = {url:"https://example.test/b", title:"B"};
  const lists = ["a","b"].map(id => ({id, name:"Mix", tracks:[song,other], smart_mix:true}));
  const state = {instance:5, rev:7, notices:[], queue:[], active:"a", upcoming:[song],
    now:{kind:"playlist", playlist_id:"a", eid:9, playing:true, elapsed:43, ...song}};
  const {get, posts, run, tick} = await page("panel", {"/api/state":state,
    "/api/library":{instance:5, rev:7, active:"a", lists, blacklist:[]}, "/api/cmd":{ok:true}});
  await run("openPlaylist('a')");
  const row = get("pl-tracks").firstChild, cover = row.firstChild;
  assert.ok(row.classList.contains("cur"));
  assert.equal(cover.title,"Пауза");
  assert.equal(cover.lastChild.firstChild.firstChild.href,"#i-pause");
  await cover.onclick();
  state.paused = true;
  await tick();
  assert.equal(cover.title,"Продолжить");
  assert.equal(cover.lastChild.firstChild.firstChild.href,"#i-play");
  await cover.onclick();
  await get("upcoming").firstChild.firstChild.onclick();
  assert.deepEqual(posts, Array(3).fill({cmd:"pause",instance:5,eid:9}));
  await get("pl-tracks").lastChild.firstChild.onclick();
  assert.deepEqual(posts.at(-1), {cmd:"pl_play",instance:5,id:"a",url:other.url});
  // The same recording can also belong to a different playlist or a viewer.
  state.paused = false;
  state.now = {...state.now,playlist_id:"b",eid:10};
  await tick();
  assert.ok(!row.classList.contains("cur"));
  assert.equal(cover.title,"Включить сейчас");
  await cover.onclick();
  assert.deepEqual(posts.at(-1), {cmd:"pl_play",instance:5,id:"a",url:song.url});
  state.now = {kind:"order",eid:11,...song};
  await tick();
  await cover.onclick();
  assert.deepEqual(posts.at(-1), {cmd:"pl_play",instance:5,id:"a",url:song.url});
  state.now = {kind:"playlist",playlist_id:"a",eid:12,...song};
  await tick();
  await cover.onclick();
  assert.deepEqual(posts.at(-1), {cmd:"pause",instance:5,eid:12});
});

test("dragging across two neighbors does not measure or animate a thousand songs", async () => {
  const tracks=Array.from({length:1000},(_,i)=>({url:String(i),title:String(i)}));
  const data={"/api/state":{instance:1,rev:1,notices:[],queue:[]},
    "/api/library":{rev:1,active:"x",blacklist:[],lists:[{id:"x",name:"Live",tracks}]}};
  const {get,run}=await page("panel",data,{matchMedia:()=>({matches:false})});
  await run("openPlaylist('x')");
  const list=get("pl-tracks");
  let reads=0;
  list.children.forEach((row,i)=>{
    row.getBoundingClientRect=()=>{
      reads++;
      const top=(i-498)*64;
      return {top,bottom:top+64,height:64,left:0,width:400};
    };
  });
  list.onpointerdown({button:0,clientY:160,target:list.children[500]});
  list.onpointermove({clientY:288});
  assert.ok(reads<=5);
  assert.deepEqual(list.children.filter(r=>r.style.transform).map(r=>r.dataset.url),["501","502"]);
  list.onpointercancel({});
  assert.equal(list.children.filter(r=>r.style.transform).length,0);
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
  assert.ok(timers.has(33));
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
  // A single short kick starts in the first frame and keeps moving
  // after the signal returns to its baseline. The shoulder follows later.
  assert.ok(kick[2] > quiet[2]+15 && kick[2] < 80);
  const crest = sample(steady(-38));
  assert.ok(crest[2] > kick[2]+8 && crest[2] > quiet[2]+30);
  assert.ok(crest[1] > kick[1]+2 && crest[1] < crest[2]-20);
  assert.ok(crest[0] < crest[1] && Math.abs(crest[5]-quiet[5])<1);
  const decay = sample(steady(-38));
  assert.ok(crest[2]>decay[2] && decay[2]>quiet[2]+10);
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

test("a split attack drives the wave quickly and the light gently, then releases and resets", async () => {
  for (const [band, center, light] of [[0, 2, "bass-light"], [2, 3, "melody-light"]]) {
    const state = {music_glow:true,instance:1, widget:"cover", expand:0,
      now:{eid:1, session:1, playing:true, elapsed:0, title:"Test"}};
    const {get, run, tick} = await page("widget", {"/api/state":state});
    const draw = run("drawLevels"), bars = run("bars");
    let time = 0;
    function frame(db, elapsed = 17) {
      const levels = Array(5).fill(-40);
      levels[band] = db;
      draw(levels, time += elapsed);
      const heights = bars.map(group => parseFloat(group[center].style.height));
      assert.equal(heights[0], heights[1]);
      return [heights[0], +get(light).style.opacity];
    }
    const start = frame(-40);
    for (let i=0; i<100; ++i) frame(-40);
    const quiet = frame(-40);
    frame(-34, 13);
    frame(-24, 16);
    const attack = frame(-10, 18);
    assert.ok(attack[0] > quiet[0]+18 && attack[1] > quiet[1] && attack[1]-quiet[1] < .01);
    frame(-40);
    const crest = frame(-40);
    assert.ok(crest[0] > 85 && crest[0] > attack[0]);
    for (let i=0; i<4; ++i) frame(-40);
    const tail = frame(-40);
    assert.ok(tail[0] < crest[0] && tail[0] > quiet[0]);
    assert.ok(tail[1] > crest[1] && tail[1] < .1);
    for (let i=0; i<30; ++i) frame(-40);
    assert.ok(frame(-40)[1] < tail[1]);
    state.now.session++;
    await tick();
    assert.equal(+get(light).style.opacity, 0);
    assert.deepEqual(frame(-40), start);
    state.now.playing = false;
    await tick();
    assert.equal(+get(light).style.opacity, 0);
    assert.ok(bars.every(group => group.every(bar => bar.style.height === "")));
  }
});

test("sustained mids keep the crest through small bass fluctuations but yield to a kick", async () => {
  for (const step of [17, 33, 66]) {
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
    const attack = sample(-1);
    // Compare the same 66 ms note at all three sample rates.
    let kick = attack;
    for (let elapsed=step; elapsed<66; elapsed+=step) kick=sample(-1);
    assert.ok(kick[2] > 85 && kick[2] > kick[3], kick.join(","));
    state.now.session++;
    await tick();
    assert.deepEqual(sample(-23), initial);
  }
});

test("artwork waits for the next image and ignores stale loads, missing covers and errors", async () => {
  const images = [];
  class Image { constructor() { images.push(this); } }
  const state = {instance: 1, widget: "cover", expand: 8,
    now: {eid: 1, session: 8, playing: true, elapsed: 0, title: "Test", thumbnail: "one"}};
  const {get, tick, timers} = await page("widget", {"/api/state":state}, {Image});
  const island = get("island"), has = c => island.classList.contains(c);
  const art = () => island.style[has("art-b") ? "--art-b" : "--art-a"];
  const next = async src => {
    state.now = {...state.now, eid: state.now.eid + 1, thumbnail: src};
    await tick();
    return images.at(-1);
  };
  assert.ok(has("cover-motion") && has("nothumb"));
  images[0].onload();
  assert.equal(art(), 'url("one")');
  const late = await next("two");
  assert.equal(art(), 'url("one")');
  const third = await next("three");
  third.onload(); late.onload();
  assert.ok(has("art-b") && !has("nothumb"));
  assert.equal(art(), 'url("three")');
  assert.equal(get("clipbox").style.backgroundImage, art());
  const count = images.length;
  state.cover_transition = false;
  state.music_glow = true;
  await tick();
  assert.equal(images.length, count);
  assert.ok(!has("cover-motion") && has("music-glow"));
  (await next("four")).onload();
  assert.equal(art(), 'url("four")');
  assert.ok(!has("art-b"));
  const slow = await next("slow");
  timers.get(650)();
  assert.ok(has("nothumb"));
  slow.onload();
  assert.equal(art(), 'url("slow")');
  (await next("missing")).onerror();
  assert.ok(has("nothumb"));
  await next(null);
  assert.equal(art(), "none");
  state.now.thumbnail = "late metadata";
  await tick();
  images.at(-1).onload();
  assert.equal(art(), 'url("late metadata")');
});

test("glow follows the live bands in both layouts without changing any wave height", async () => {
  for (const expand of [0, 8]) {
    const state = {music_glow:true,instance: 1, widget: "auto", expand,
      now: {eid: 1, session: 1, playing: true, elapsed: 0, title: "Test"}};
    const {get, tick, run} = await page("widget", {"/api/state":state});
    const unlit = await page("widget", {"/api/state":{...state, music_glow:false}});
    const draw = run("drawLevels"), control = unlit.run("drawLevels");
    const heights = run("() => bars[0].map(b => b.style.height).join()");
    const reference = unlit.run("() => bars[0].map(b => b.style.height).join()");
    const opacity = name => +get(name).style.opacity;
    const dark = () => assert.ok(["bass-light","melody-light","halo"].every(id => opacity(id) === 0));
    let time = 0;
    function sample(db) {
      draw(db, time += 33); control(db, time);
      assert.equal(heights(), reference());
      assert.equal(+unlit.get("halo").style.opacity, 0);
    }
    assert.equal(get("island").dataset.state, expand ? "expanded" : "compact");
    for (let i=0; i<90; ++i) sample(Array(5).fill(-38));
    const bass = opacity("bass-light"), halo = opacity("halo");
    sample([-4,-38,-38,-38,-38]);
    assert.ok(opacity("bass-light") > bass && opacity("halo") > halo);
    const melody = opacity("melody-light");
    sample([-38,-38,-4,-38,-38]);
    assert.ok(opacity("melody-light") > melody);
    sample(Array(5).fill(-120));
    assert.ok(opacity("halo") > 0);
    for (let i=0; i<36; i++) sample(Array(5).fill(-120));
    dark();
    sample([-4,-38,-38,-38,-38]);
    assert.ok(opacity("halo") > 0);
    state.music_glow = false;
    await tick();
    dark();
    sample(Array(5).fill(-8));
    dark();
    assert.ok(get("island").classList.contains("cover-motion"));
    state.music_glow = true;
    await tick();
    sample(Array(5).fill(-4));
    assert.ok(opacity("halo") > 0);
    state.now.playing = false;
    await tick();
    dark();
  }
});

test("a late decision cancels the pending theme card's exit", () => {
  const source = readFileSync(join(__dirname,"../web/widget-motion.js"),"utf8");
  const motion = vm.runInNewContext(source + "\nWidgetMotion", {document:{createElement:element}});
  for (let theme=0; theme<5; theme++) {
    let leaving = false;
    const box = {
      ...element(),
      querySelector() { return null; },
      animate() {
        leaving = true;
        return {effect:{updateTiming() {}}, cancel() { leaving = false; }};
      }
    };
    for (const rejected of [false,true]) {
      motion.leave(box,theme);
      assert.equal(leaving,true);
      motion.result(box,theme,rejected);
      assert.equal(leaving,false);
    }
  }
});

test("widget themes follow live state, accepted metadata and the existing audio meter", async () => {
  const state = {instance:1, widget:"mini", widget_theme:"orbit", expand:8,
    now:{eid:7, title:"Song", artist:"Singer", playing:true, duration:100, elapsed:0}};
  const renders = [], samples = [], choices = [];
  const WidgetThemes = {mount(host,video) {
    assert.equal(host.id,"themes");
    assert.equal(video.id,"video");
    return {
      select(name) { choices.push(name); return name !== "island"; },
      render(...args) { renders.push(args); }, sound(...args) { samples.push(args); },
      progress() {}, art() {}, tint() {}, leaveNotice() {}
    };
  }};
  const {get,run,tick} = await page("widget", {"/api/state":state}, {WidgetThemes});
  assert.equal(choices.at(-1),"orbit");
  assert.equal(renders.at(-1)[0],"compact");
  assert.equal(get("island").hidden,true);
  run("drawLevels([-20,-30,-24,-40,-50])");
  assert.equal(samples.at(-1)[0].length,6);
  assert.ok(samples.at(-1)[0].some(v=>v>0));
  run('receive({seq:1,id:2,user:"alex",status:"received",title:"secret",thumbnail:"secret.jpg"})');
  assert.equal(renders.at(-1)[0],"notice");
  assert.ok(!JSON.stringify(renders.at(-1)[3]).includes("secret"));
  run('receive({seq:2,id:2,user:"alex",status:"accepted",title:"Accepted",thumbnail:"ok.jpg"})');
  assert.equal(renders.at(-1)[3].title,"Accepted");
  assert.equal(renders.at(-1)[3].heading,"Добавлен трек");
  assert.equal(renders.at(-1)[3].credit,"заказал alex");
  state.widget_theme = "island";
  await tick();
  assert.equal(get("island").hidden,false);
  run("clearNotices();render()");
  assert.equal(get("island").dataset.state,"compact");
});

test("settings save independent OBS effects and numeric prefetch depth, and reconnects are visible", async () => {
  const state = {instance: 3, rev:0, queue:[], notices:[],
    now:{eid:7, title:"A", artist:"Singer", duration:100, elapsed:0, reconnecting:true}};
  const settings = {ok:true, devices:[], music_sites:[], music_proxy:""};
  const {get, run, tick, posts} = await page("panel", {"/api/state":state, "/api/settings":settings});
  assert.equal(get("np-artist").textContent, "Восстанавливаю связь…");
  assert.ok(get("np-bar").classList.contains("loading"));
  state.now.reconnecting = false;
  await tick();
  assert.equal(get("np-artist").textContent, "Singer");
  assert.ok(!get("np-bar").classList.contains("loading"));
  await run("loadSettings()");
  const transition = get("s-cover-transition"), glow = get("s-music-glow"), depth = get("s-prefetch");
  assert.ok(transition.checked && !glow.checked);
  assert.equal(depth.value, "5");
  assert.equal(get("s-widget-theme").value,"island");
  get("s-widget-theme").value = "panorama";
  await get("s-widget-theme").onchange();
  assert.deepEqual(posts.at(-1), {instance:3, widget_theme:"panorama"});
  settings.widget_theme = "panorama";
  for (const n of [3, 4, 5]) {
    depth.value = String(n); transition.checked = n === 3; glow.checked = n === 4;
    for (const field of [depth,transition,glow]) await field.onchange();
    const saved = Object.assign({}, ...posts);
    assert.equal(saved.prefetch_count, n);
    assert.equal(saved.widget_theme, "panorama");
    assert.equal(saved.cover_transition, n === 3);
    assert.equal(saved.music_glow, n === 4);
    Object.assign(settings, saved);
    await run("loadSettings()");
    assert.equal(depth.value, String(n));
    assert.equal(transition.checked, n === 3);
    assert.equal(glow.checked, n === 4);
  }
});

test("wave highlights follow the current artwork even when the previous image loads late", async () => {
  const images = [];
  class Image { constructor() { images.push(this); } }
  const {run} = await page("widget", {"/api/state":{instance:1, widget:"cover"}}, {Image});
  run(`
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
  run('tint("white")');
  images[3].pixels = [255,255,255,255];
  images[3].onload();
  assert.equal(palette()[0], "rgb(255,255,255)");
  assert.equal(run("document.documentElement.style['--art-level']"), "0.5");
  run('tint("dark")');
  images[4].pixels = [48,24,12,255];
  images[4].onload();
  assert.match(palette()[0], /^rgb\(196,/);
  assert.equal(run("document.documentElement.style['--art-level']"), "1");
  run('tint("cors")');
  images[5].onerror();
  assert.deepEqual(palette(), fallback);
});

test("a Channel Points decision opens the animated song card without an earlier receipt", async () => {
  const state={instance:7,widget:"cover",orders_seq:0,cover_transition:true,
    now:{eid:3,playing:true,title:"Current",duration:90,elapsed:12}};
  const {get,run,posts}=await page("widget",{"/api/state":state});
  assert.notEqual(get("island").dataset.state,"notice");
  run('receive({seq:1,id:4,status:"accepted",user:"Alex",title:"Matched song",artist:"Musician",thumbnail:"ok.jpg"})');
  assert.equal(get("n-label").textContent,"Добавлен трек");
  assert.equal(get("n-title").textContent,"Matched song");
  assert.ok(get("island").classList.contains("arrival"));
  assert.deepEqual(posts,[{instance:7,id:4,status:"accepted"}]);
});

test("the widget can still update a pending donation in place and queue the next one", async () => {
  let events;
  class EventSource {
    constructor(url) { this.url = url; events = this; }
    addEventListener(type, cb) { this["on" + type] = cb; }
    close() { this.closed = true; }
  }
  const state = {instance: 1, widget:"cover", orders_seq:7};
  const data = {"/api/state":state};
  const {get, timers, posts, tick} = await page("widget",data,{EventSource,performance:{now:()=>0}});
  const emit = (seq,id,status,title) => events.onmessage({lastEventId:"1:" + seq,
    data: JSON.stringify({id,seq,status,title,user:"Listener"})});
  assert.equal(events.url, "/api/orders?instance=1&after=7&updates=true&stereo=true");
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
  timers.get(900)();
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
  assert.equal(events.url, "/api/orders?instance=2&after=0&updates=true&stereo=true");
  old.onmessage({lastEventId:"1:13",data:JSON.stringify({seq:13, id:1, status:"accepted"})});
  assert.equal(posts.length,4);
});

test("widget recovers late order events when push delivery is unavailable", async () => {
  const state = {instance: 9, widget:"cover", orders_seq:3};
  const data = {"/api/state":state, "/api/orders?instance=9&after=3&poll=true":{instance:9,
    events:[{id:2,seq:4,status:"accepted",title:"A"},{id:3,seq:5,status:"accepted",title:"B"}]}};
  const {get,tick,timers} = await page("widget",data,{performance:{now:()=>0}});
  state.orders_seq = 5;
  await tick();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(get("n-title").textContent,"A");
  timers.get(900)();
  assert.equal(get("n-title").textContent,"B");
});

test("retracting a burst drops queued, visible and grouped cards without affecting newer orders",async()=>{
  const {get,run,timers,posts}=await page("widget",{"/api/state":{instance:1,widget:"mini",orders_seq:0,
    now:{eid:80,session:1,playing:true,title:"Song",elapsed:1}}},{performance:{now:()=>0}});
  const add=id=>run(`receive({seq:cursor+1,id:${id},status:'accepted',title:'Track ${id}'})`);
  const remove=(...ids)=>run(`receive({seq:cursor+1,status:'removed',ids:[${ids}]})`);
  for(let id=1;id<=6;id++)add(id);
  remove(2,4,99);
  assert.equal(get("n-title").textContent,"Track 1");
  timers.get(900)();
  assert.equal(get("n-title").textContent,"Ещё 3 заказа");
  remove(3);
  assert.equal(get("n-sub").textContent,"Принято 2");
  remove(5,6);
  assert.equal(run("shownNotice"),null);
  assert.equal(get("island").dataset.state,"compact");
  assert.deepEqual(posts.map(p=>p.id),[1]);
  add(7);add(8);add(9);add(10);
  remove(7,8,9);
  assert.equal(get("n-title").textContent,"Track 10");
  run("receive({seq:cursor-1,status:'removed',ids:[10]})");
  assert.equal(run("shownNotice.id"),10);
  remove(10);
  assert.equal(run("notices.length"),0);
  assert.ok(!timers.has(1800) && !timers.has(900));
  assert.deepEqual(posts.map(p=>p.id),[1,7,10]);
});

test("a burst rolls to the next cover and groups the rest without losing decisions", async () => {
  for (const count of [3, 4, 10, 128]) {
    const state = {instance:1,widget:"cover",orders_seq:0};
    const {get, timers, tick, run, posts} = await page("widget", {"/api/state":state}, {performance:{now:()=>0}});
    const emit = (seq,id,status) => run(`receive({seq:${seq},id:${id},status:'${status}',title:'Track ${id}',user:'Viewer ${id}'})`);
    for (let i=1;i<=count;i++) emit(i,i,"received");
    for (let i=1;i<count;i++) emit(count+i,i,i===3 && count>3 ? "rejected" : "accepted");
    assert.equal(get("n-title").textContent, "Track 1");
    assert.equal(run("notices.length"), 2);
    timers.get(900)();
    assert.equal(get("n-title").textContent, "Track 2");
    assert.equal(get("island").dataset.state, "notice");
    timers.get(900)();
    if (count === 3) {
      assert.equal(get("n-title").textContent, "Проверяем…");
      emit(6,3,"accepted");
      assert.equal(get("n-title").textContent, "Track 3");
    } else {
      assert.match(get("n-title").textContent, new RegExp("Ещё " + (count - 2) + " заказ"));
      assert.match(get("n-sub").textContent, /Проверяем 1/);
      emit(2*count,count,"accepted");
      assert.equal(get("n-sub").textContent, `Принято ${count-3} · Отказано 1`);
      assert.equal(posts.length,3); // no fictitious acknowledgement for a batch
      assert.equal(run("notices.length"),0);
    }
    timers.get(1800)();
    assert.equal(run("shownNotice"),null);
    emit(2*count+1, 200, "accepted");
    emit(2*count+2, 201, "accepted");
    state.widget="off"; await tick();
    assert.equal(run("notices.length"),0);
    assert.equal(run("shownNotice"),null);
    assert.ok(!timers.has(900));
  }
});

test("overlapping orders share the hold time and late decisions keep the group cover stable", async () => {
  let now = 0;
  const images = [];
  class Image { set src(value) { images.push(value); } }
  const {run,get,timers} = await page("widget", {"/api/state":{instance:1,widget:"cover"}}, {Image,performance:{now:()=>now}});
  const emit = (id,status) => run(`receive({seq:cursor+1,id:${id},status:'${status}',thumbnail:'art${id}',title:'Order ${id}'})`);
  emit(1,"accepted");
  now = 400;
  emit(2,"accepted");
  emit(3,"accepted");
  for (let id=4;id<=128;id++) emit(id,"received");
  assert.deepEqual(images,["art2","art3"]);
  now = 900;
  timers.get(500)();
  assert.equal(get("n-cover").src,"art2");
  now = 1800;
  timers.get(900)();
  assert.equal(get("n-cover").src,"art3");
  for (let id=4;id<=128;id++) emit(id,"accepted");
  assert.equal(get("n-cover").src,"art3");
  assert.equal(get("n-sub").textContent,"Принято 126");
  assert.deepEqual(images,["art2","art3"]);
  timers.get(1800)();
  emit(129,"accepted");
  now += 1450;
  emit(130,"accepted");
  timers.get(0)();
  assert.equal(get("n-title").textContent,"Order 130");
});

test("in-place metadata changes preserve the playback session and expansion deadline",async()=>{
  const state={instance:4,widget:"auto",expand:8,now:{eid:3,session:1,playing:true,elapsed:1,duration:20,
    title:"Title",artist:"Artist",kind:"playlist",playlist:"Before"}};
  const {tick,run,get}=await page("widget",{"/api/state":state});
  const until=run("expandUntil");
  state.now.playlist="After"; state.now.artist="New"; await tick();
  assert.equal(get("sub").textContent,"New · «After»");
  assert.equal(run("expandUntil"),until);
});

test("the dock only streams the spectrum for visible playback and gallery views", async () => {
  const sources = [];
  class EventSource {
    constructor(url) { this.url=url; this.readyState=1; sources.push(this); }
    addEventListener(type, cb) { this[type]=cb; }
    close() { this.readyState=2; }
  }
  const state={instance:1,rev:0,notices:[],queue:[],now:{title:"Track",eid:1,playing:true}};
  const {run,get}=await page("panel",{"/api/state":state},{EventSource});
  const first=sources[0];
  assert.match(first.url,/stereo=true$/);
  run("go('lists')");
  assert.equal(first.readyState,2);
  assert.match(sources.at(-1).url,/stereo=false$/);
  assert.equal(sources.at(-1).levels,undefined);
  first.state({data:JSON.stringify({...state,now:null})});
  assert.equal(get("np-title").textContent,"Track");
  run("document.hidden=true; go('now')");
  assert.equal(sources.length,2);
  run("document.hidden=false; subscribe()");
  assert.match(sources.at(-1).url,/stereo=true$/);
  assert.equal(sources.filter(s=>s.readyState===1).length,1);
});

test("closed playlist rows are released and rebuilt from the existing library", async () => {
  const tracks=Array.from({length:50},(_,i)=>({title:String(i),url:"https://test/"+i}));
  const data={"/api/state":{instance:1,rev:1,notices:[],queue:[]},
    "/api/library":{rev:1,active:"p",blacklist:[],lists:[{id:"p",name:"Test",tracks}]}};
  const {run,get}=await page("panel",data);
  await run("openPlaylist('p')");
  assert.equal(get("pl-tracks").children.length,50);
  run("go('now')");
  assert.equal(get("pl-tracks").children.length,0);
  assert.equal(get("pl-cover").children.length,0);
  delete data["/api/library"];
  await run("openPlaylist('p')");
  assert.equal(get("pl-tracks").children.length,50);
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
    assert.match(source.url,name === "panel" ? /updates\?stereo=true$/ : /orders.*updates=true/);
    run("let complete, calls = 0; const original = fetch; fetch = () => new Promise(resolve => {calls++; complete = resolve})");
    const pending = tick();
    source.onstate({data:JSON.stringify(track(2))});
    assert.equal(title(),"Track2");
    run("complete({ok:true,json:async()=>({instance:1,widget:'off',rev:0,queue:[],notices:[]})})");
    await pending;
    assert.equal(title(),"Track2");
    const check = intervals.get(name === "panel" ? 700 : 300);
    check();
    source.onlevels({data:"[-40,-35,-42,-23,-60]"});
    if (name === "widget") {
      assert.equal(get("island").classList.contains("live"),true);
      await run("levels()");
    } else {
      assert.equal(get("now-wave").children.length, 6);
      assert.ok(get("now-wave").children.every(b => parseFloat(b.style.height) > 10));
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

test("the dock and its preview follow exactly the same live levels as the viewer", async () => {
  let source, now=0;
  class EventSource {
    constructor() { source=this; }
    addEventListener(name,fn) { this[name]=fn; }
  }
  const state={instance:1,widget:"cover",music_glow:true,rev:0,queue:[],notices:[],
    now:{eid:1,session:1,title:"A",playing:true}};
  const dock=await page("panel",{"/api/state":state},{EventSource,performance:{now:()=>now}});
  const widget=await page("widget",{"/api/state":state});
  const draw=widget.run("drawLevels"), bars=widget.run("bars[0]");
  const heights=group=>Array.from(group,b=>b.style.height);
  const a=dock.get("now-wave").children,b=dock.get("preview-wave").children;
  for(let i=0;i<60;i++){
    const lv=[i%20<4?-9:-34,-28,-20,-35,i%12===0?-14:-44,-10,-110];
    now+=[14,20,16,18][i%4];
    source.levels({data:JSON.stringify(lv)});
    draw(lv,now);
    assert.deepEqual(heights(a),heights(bars));
    assert.deepEqual(heights(b),heights(a));
  }
  const light=side=>+dock.get("island").style.getPropertyValue("--"+side);
  assert.ok(light("left")>.07 && light("right")===0);
  source.state({data:JSON.stringify({...state,music_glow:false})});
  assert.equal(light("left"),0);
  source.error();
  assert.ok([...a,...b].every(bar=>bar.style.height===""));
  source.levels({data:"[-10,-20,-30,-40,-50]"});
  assert.ok(a.every(bar=>parseFloat(bar.style.height)>10));
  source.state({data:JSON.stringify({...state,now:{...state.now,session:2}})});
  assert.ok(a.every(bar=>bar.style.height===""));
  source.state({data:JSON.stringify({...state,paused:true})});
  source.levels({data:"[-10,-20,-30,-40,-50]"});
  assert.ok(b.every(bar=>bar.style.height===""));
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
  await run("openPlaylist('a')");
  get("pl-url").value = "https://example.test/list";
  const add = get("pl-add").onclick();
  await run("openPlaylist('b')");
  const help = get("pl-status").textContent;
  get("pl-url").value = "https://example.test/list";
  run("done({ok:true,json:async()=>({ok:true,pid:'c',name:'Mix',added:500,found:500,banned:0,truncated:true})})");
  await add;
  assert.equal(run("viewPl"),"b");
  assert.equal(get("pl-status").textContent,help);
  assert.equal(get("pl-url").value,"https://example.test/list");
  assert.match(get("toasts").lastChild.textContent,/Mix.*первые 500/);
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
  get("b-ban").onclick();
  state.now = {...state.now, eid:9, title:"C"};
  await tick();
  await get("b-ban").onclick();
  assert.equal(posts.length,0);
  await get("b-ban").onclick();
  await get("mini-back").onclick();
  assert.deepEqual(posts,[{cmd:"ban",instance:3,eid:9},{cmd:"back",instance:3,eid:9}]);
});

test("the bottom player shares the timeline and monitor with Now and follows the current entry",async()=>{
  const state={instance:7,rev:0,queue:[],notices:[],volume_self:.34,volume_stream:.89,stream_device:true,
    now:{eid:42,title:"Song",artist:"Artist",url:"https://example.test/1",elapsed:75,duration:200,
      mix_key:"8A",mix_bpm:113,liked:true,playing:true}};
  let ms=0;
  const {get,run,tick,posts,timers}=await page("panel",{"/api/state":state,"/api/cmd":{ok:true}},
    {performance:{now:()=>ms}});
  const mini=get("mini"),bar=get("np-seek");
  assert.ok(!mini.classList.contains("show"));
  run("go('lists');frame()");
  assert.ok(mini.classList.contains("show"));
  assert.equal(get("scrub").parentNode,get("mini-middle"));
  assert.equal(get("mix-self").parentNode,get("mini-tools"));
  assert.equal(get("mini-bpm").textContent,"113 BPM");
  assert.equal(get("mini-key").textContent,"8A");
  assert.equal(get("mini-key").title,"Ля минор");
  assert.equal(get("mini-like")["aria-pressed"],"true");
  assert.equal(get("np-dur").textContent,"3:20");
  assert.equal(get("np-el").textContent,"1:15");
  assert.ok(timers.has(200));
  ms=1200;
  run("frame()");
  assert.equal(get("np-el").textContent,"1:16");
  bar.onpointerdown({button:0,clientX:25});
  bar.onpointerup();
  assert.deepEqual(posts[0],{cmd:"seek",t:50,eid:42,instance:7});
  const slider=get("v-self");
  slider.value=21;await slider.onchange();
  assert.deepEqual(posts.at(-1),{cmd:"volume",which:"self",value:.21});
  assert.equal(get("v-stream").value,89);
  await get("mini-open").onclick();
  await get("mini-like").onclick();
  await get("mini-play").onclick();
  await get("mini-next").onclick();
  assert.deepEqual(posts.slice(-4),["open_track","like","pause","skip"].map(cmd=>({cmd,instance:7,eid:42})));
  bar.onpointerdown({button:0,clientX:81});
  run("go('now');frame()");
  bar.onpointerup();
  assert.equal(posts.length,6);
  assert.equal(get("scrub").parentNode,get("np-hero"));
  assert.equal(get("mix-self").parentNode,get("mixpanel"));
  assert.match(get("np-dur").textContent,/^−/);
  assert.ok(!mini.classList.contains("show"));
  run("go('lists')");
  state.now={eid:43,title:"Next",elapsed:0,duration:0};
  await tick();
  assert.equal(get("mini-key").textContent,"");
  assert.equal(get("mini-bpm").textContent,"");
  assert.equal(get("mini-open").disabled,true);
  assert.equal(bar["aria-disabled"],"true");
  state.now=null;
  await tick();
  assert.ok(!mini.classList.contains("show"));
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

test("playlist deletion requires two clicks on the same playlist and player instance", async () => {
  const lists = ["a","b","c"].map(id => ({id, name:id, tracks:[]}));
  const data = {"/api/state":{instance:1, rev:1, notices:[], queue:[]},
    "/api/library":{rev:1, active:"a", lists, blacklist:[]}, "/api/cmd":{ok:true}};
  const {get, run, tick, posts, timers} = await page("panel", data);
  const del = get("pl-del");
  del.onclick();
  const oldTimer = timers.get(4000);
  assert.equal(del.lastChild, "Удалить?");
  data["/api/library"] = {rev:2, active:"b", lists:lists.slice(1), blacklist:[]};
  await run("loadLibrary()");
  assert.equal(run("viewPl"), "b");
  assert.notEqual(del.lastChild, "Удалить?");
  del.onclick();
  oldTimer();
  assert.equal(del.lastChild, "Удалить?");
  assert.equal(posts.length, 0);
  data["/api/state"] = {...data["/api/state"], instance:2, rev:2};
  await tick();
  await run("loadLibrary()");
  del.onclick();
  assert.equal(posts.length, 0);
  await del.onclick();
  assert.deepEqual(posts, [{cmd:"pl_delete", id:"b", instance:2}]);
});

test("settings cannot be saved before loading, on failure or from a superseded request", async () => {
  const data = {"/api/state":{instance:1, rev:0, queue:[], notices:[]}};
  const {get, run, posts} = await page("panel", data);
  const save = get("s-fields"), retry = get("s-retry");
  const change = () => get("s-youtube").onchange();
  await run("loadSettings()");
  assert.ok(save.disabled);
  assert.ok(!get("s-load-error").classList.contains("hidden"));
  await change();
  let first;
  data["/api/settings"] = new Promise(resolve => first = resolve);
  const slow = retry.onclick();
  await change();
  assert.equal(posts.length, 0);
  const settings = {instance:1, devices:[], music_sites:["youtube.com"], music_proxy:"", client_id:"new"};
  data["/api/settings"] = {...settings, instance:2};
  await retry.onclick();
  assert.ok(save.disabled);
  data["/api/settings"] = settings;
  await retry.onclick();
  first({...settings, client_id:"old"});
  await slow;
  assert.ok(!save.disabled);
  assert.ok(get("s-load-error").classList.contains("hidden"));
  assert.equal(get("s-youtube").checked, true);
  data["/api/settings"] = {ok:true};
  await change();
  assert.equal(posts.length, 1);
  assert.equal(posts[0].instance, 1);
  assert.ok(!("client_id" in posts[0]));
  assert.deepEqual(posts[0].music_sites, ["youtube.com", "youtu.be"]);
  get("s-soundcloud").checked = true;
  await get("s-soundcloud").onchange();
  assert.deepEqual(posts[1].music_sites, ["youtube.com", "youtu.be","soundcloud.com"]);
  get("s-youtube").checked = false;
  await change();
  assert.deepEqual(posts[2].music_sites, ["soundcloud.com"]);
});

test("history plays from the cover and puts Jam before the block and heart buttons",async()=>{
  const song={id:12,title:"Song",artist:"Artist",url:"https://youtu.be/0123456789a",time:5};
  const data={"/api/state":{instance:23,rev:1,hist:2,queue:[],notices:[]},
    "/api/history":{instance:23,rev:2,library_rev:1,items:[song,{id:13,title:"Refused",time:6}]},
    "/api/cmd":{ok:true}};
  const {run,get,posts}=await page("panel",data);
  await run("tab='hist'; loadHistory()");
  const [row,refused]=get("hist-list").children;
  assert.equal(refused.children.length,2);
  assert.equal(refused.firstChild.onclick,undefined);
  const [play,,jam,block,heart]=row.children;
  assert.equal(play.lastChild.firstChild.firstChild.href,"#i-play");
  assert.equal(play.lastChild.children.length,1);
  assert.equal(play["aria-label"],"Включить Song");
  assert.equal(jam.firstChild.firstChild.href,"#i-jam");
  assert.equal(jam["aria-haspopup"],"dialog");
  assert.equal(block.firstChild.firstChild.href,"#i-ban");
  assert.equal(heart.firstChild.firstChild.href,"#i-heart");
  await play.onclick();
  assert.deepEqual(posts.shift(),{cmd:"hist_play",instance:23,hid:12});
  data["/api/cmd"]={ok:true,instance:23,search_id:"history",results:[{title:"Similar",url:"https://soundcloud.com/a/b"}]};
  await jam.onclick();
  assert.deepEqual(posts.shift(),{cmd:"hist_jam",instance:23,hid:12});
  assert.equal(get("jam-seed").textContent,"Song · Artist");
  assert.equal(get("jam-found").children.length,1);
  data["/api/cmd"]={ok:true};
  await get("jam-loop").onclick();
  assert.deepEqual(posts.shift(),{cmd:"mix_start",instance:23,search_id:"history"});
});

test("stream history plays from the cover and opens Jam beside the duration",async()=>{
  const state={instance:42,rev:1,notices:[],queue:[],hist:2,airtime_rev:1,lang:"en",
    now:{eid:77,title:"Other",url:"https://youtu.be/abcdefghijk"}};
  const data={"/api/state":state,"/api/history":{instance:42,items:[],rev:2,library_rev:1},
    "/api/cmd":{ok:true,instance:42,sessions:[{id:"one",started:100,count:2,seconds:28,top_tracks:[]}]}};
  const {get,posts,run}=await page("panel",data);
  await run("tab='hist';loadHistory()");
  await get("air-tab").onclick();
  const controls=get("airtime").children.find(r=>r?.classList?.contains("stream-actions"));
  data["/api/cmd"]={ok:true,instance:42,id:"one",tracks:["A","B"].map(title=>({title,time:5,seconds:14,url:"https://soundcloud.com/test/"+title}))};
  controls.lastChild.onclick();
  await new Promise(resolve=>setImmediate(resolve));
  const [play,,,jam]=get("airtime").lastChild.lastChild.children;
  assert.equal(play.title,"Play now");
  assert.match(jam["aria-label"],/Jam.*B$/);
  data["/api/cmd"]={ok:true};
  await play.onclick();
  assert.deepEqual(posts.at(-1),{cmd:"hist_play",instance:42,session:"one",index:1});
  await jam.onclick();
  assert.deepEqual(posts.at(-1),{cmd:"hist_jam",instance:42,session:"one",index:1});
  assert.equal(get("jam-seed").textContent,"B");
});

test("history moderation targets a real history row and keeps the heart last",async()=>{
  const data={"/api/state":{instance:23,rev:1,hist:2,queue:[],notices:[]},
    "/api/history":{instance:23,rev:2,library_rev:1,items:[{id:12,user:"Vera",title:"Song",url:"https://youtu.be/0123456789a",time:5}]},
    "/api/cmd":{ok:true}};
  const {run,get,posts}=await page("panel",data);
  await run("tab='hist'; loadHistory()");
  const row=get("hist-list").firstChild;
  const ban=row.children.find(b=>b?.classList?.contains("stop"));
  await ban.onclick();
  assert.deepEqual(posts[0],{cmd:"bl_add",instance:23,hid:12});
  await run('Studio.restrict("Vera",{instance:23,hid:12})');
  await get("menu-items").firstChild.onclick();
  assert.deepEqual(posts[1],{cmd:"user_ban",instance:23,hid:12,minutes:10});
});

test("ETA updates do not replace the draggable row, and stopping Jam uses its epoch",async()=>{
  const state={instance:33,rev:1,notices:[],queue:[{eid:21,user:"A",kind:"order",eta:71,title:"Song"}],
    mix:{epoch:13,title:"Seed"}};
  const {get,posts,tick}=await page("panel",{"/api/state":state,"/api/cmd":{ok:true}});
  const row=get("queue").firstChild;
  assert.match(row.etaLabel.textContent,/1:11/);
  state.queue[0].eta=69;
  await tick();
  assert.equal(get("queue").firstChild,row);
  assert.match(row.etaLabel.textContent,/1:09/);
  await get("mix-running").lastChild.onclick();
  assert.deepEqual(posts[0],{cmd:"mix_stop",epoch:13,instance:33});
});

test("stream history exports the selected OBS session without sending track URLs",async()=>{
  const state={instance:42,rev:1,notices:[],queue:[],hist:2,airtime_rev:1};
  const data={"/api/state":state,"/api/history":{instance:42,items:[],rev:2,library_rev:1},
    "/api/cmd":{ok:true,streaming:true,instance:42,sessions:[{id:"one",started:100,count:4,seconds:28,top_tracks:[]}]}};
  const {get,posts,run}=await page("panel",data);
  await run("tab='hist';loadHistory()");
  await get("air-tab").onclick();
  const controls=get("airtime").children.find(r=>r?.classList?.contains("stream-actions"));
  data["/api/cmd"]={ok:true,id:"live-one",added:4};
  await controls.firstChild.onclick();
  const op=posts.find(p=>p.cmd==="airtime_save");
  assert.equal(op.session,"one");
  assert.equal(op.instance,42);
  assert.ok(!op.tracks);
});

test("chat vote threshold, follower ages and point access save independently",async()=>{
  const {run,get,posts}=await page("panel",{"/api/state":{instance:22,rev:3,queue:[],notices:[]},
    "/api/twitch":{login:"demo",chat_access:true,role_scopes:[]},
    "/api/cmd":{ok:true,instance:22,lists:[{id:"l",name:"Songs",length:25}],role_scopes:["moderator:read:followers"]}});
  run('openSheet("social")');
  await new Promise(resolve=>setImmediate(resolve));
  const host=get("extra-tools"),spin=host.children[2],chat=host.children[5],rule=host.children[6].lastChild;
  const select=(el,value)=>{el.value=value;el.onchange();};
  const set=(el,value)=>{el.value=value;el.oninput();};
  select(spin.firstChild,"l");
  spin.children[1].firstChild.checked=true;spin.children[1].firstChild.onchange();
  const access=spin.children[2];
  select(access.firstChild.lastChild,"vip");
  assert.ok(access.lastChild.classList.contains("hidden"));
  const opts=rule.children[4];
  select(opts.firstChild.firstChild.lastChild,"followers");
  assert.ok(!opts.firstChild.lastChild.classList.contains("hidden"));
  set(opts.firstChild.lastChild.lastChild,"14");
  select(opts.children[1].lastChild,"vote");
  assert.equal(opts.children[2].lastChild.value,"25");
  set(opts.children[2].lastChild,"33");set(opts.children[3].lastChild,"4");
  const enable=chat.firstChild.firstChild;
  enable.checked=true;enable.onchange();
  await host.lastChild.lastChild.onclick();
  const {roulette,commands}=posts.at(-1).config;
  assert.equal(roulette.access,"vip");
  assert.equal(roulette.points,true);
  assert.equal(commands[4].access,"followers");
  assert.equal(commands[4].follow_days,14);
  assert.equal(commands[4].vote_percent,33);
  assert.equal(commands[4].vote_min,4);
  assert.match(chat.children[1].textContent,/войдите в Twitch заново/);
});

async function transitionPanel(preview,lang="ru"){
  const data={"/api/state":{instance:22,rev:3,queue:[],notices:[],lang,transition_rev:preview?.rev??0},
    "/api/cmd":{ok:true,preview}};
  const {run,get,tick,posts}=await page("panel",data);
  run(`const create=document.createElement, bars=[], lines=[];
    document.createElement=tag=>{
      const el=create(tag);
      if(tag==="canvas") el.getContext=()=>({
        clearRect(){bars.length=lines.length=0;},fillRect(x,y,w,h){if(h>1 && h<el.height)bars.push(h);},
        beginPath(){this.path=[];},lineTo(x,y){this.path.push(y);},
        setLineDash(dash){this.dashed=dash.length>0;},
        stroke(){lines.push({color:this.strokeStyle,path:this.path,dashed:!!this.dashed});}
      });
      return el;
    };
    Studio.settings({crossfade_seconds:0,crossfade_curve:'linear',crossfade_bass:false,crossfade_beat:false});
    openSheet("fade")`);
  await new Promise(resolve=>setImmediate(resolve));
  return {run,get,tick,posts,data,host:get("extra-tools"),graph:()=>JSON.parse(run("JSON.stringify(lines)"))};
}

test("the open transition graph updates only on a new mix and preserves the controls",async()=>{
  const {host,graph,tick,posts,data}=await transitionPanel();
  const preview={rev:1,title_out:"A",title_in:"B",seconds:4,envelope:[[1,0,1,0,0,0],[0,1,0,1,0,0]]};
  const slider=host.firstChild.lastChild.lastChild;
  slider.value=700;slider.oninput();
  const update=async patch=>{
    data["/api/state"]={...data["/api/state"],...patch};
    await tick();
    await new Promise(resolve=>setImmediate(resolve));
  };
  assert.match(host.lastChild.textContent,/После первого сведения/);
  data["/api/cmd"]={ok:true,preview};
  await update({transition_rev:1,now:{eid:3,session:3,title:"B"}});
  assert.equal(graph().length,2);
  assert.equal(host.children[5].firstChild.textContent,"B");
  await update({now:{eid:3,session:4,title:"B"}});
  await update({now:{eid:4,session:5,title:"C"}});
  assert.equal(posts.filter(p=>p.cmd==="transition_preview").length,2);
  data["/api/cmd"]={ok:true,preview:{...preview,rev:2,title_in:"D",bass:true}};
  await update({transition_rev:2});
  assert.equal(graph().length,4);
  assert.equal(host.children[5].firstChild.textContent,"D");
  assert.equal(host.firstChild.lastChild.lastChild,slider);
  assert.equal(Number(slider.value),700);
  const smart=host.children[2].firstChild.firstChild;
  smart.checked=true;smart.onchange();
  assert.equal(host.children[5].firstChild.textContent,"D");
});

test("late transition previews cannot replace a newer mix or a restarted player's empty graph",async()=>{
  const {host,tick,posts,data,run}=await transitionPanel();
  const preview={seconds:4,envelope:[[1,0,1,0,0,0],[0,1,0,1,0,0]]};
  const update=async (transition_rev,instance=22)=>{
    data["/api/state"]={...data["/api/state"],transition_rev,instance};
    await tick();
    await new Promise(resolve=>setImmediate(resolve));
  };
  let release;
  data["/api/cmd"]=new Promise(resolve=>{release=resolve;});
  await update(1);
  data["/api/cmd"]={ok:true,preview:{...preview,rev:2,title_in:"Latest"}};
  await update(2);
  release({ok:true,preview:{...preview,rev:1,title_in:"Old"}});
  await new Promise(resolve=>setImmediate(resolve));
  assert.equal(host.children[5].firstChild.textContent,"Latest");
  data["/api/cmd"]=new Promise(resolve=>{release=resolve;});
  await update(3);
  data["/api/cmd"]={ok:true,preview:null};
  await update(0,23);
  assert.equal(run("sheet.open"),false);
  run('openSheet("fade")');
  release({ok:true,preview:{...preview,rev:3,title_in:"Previous session"}});
  await new Promise(resolve=>setImmediate(resolve));
  assert.match(host.lastChild.textContent,/После первого сведения/);
  run("sheet.close()");
  await update(1,23);
  assert.equal(posts.filter(p=>p.cmd==="transition_preview").length,5);
});

test("the last transition keeps its recorded curves and a shared amplitude scale",async()=>{
  const preview={style:"release",bass:false,seconds:4,incoming:[.2],outgoing:[.8],intro:1.26,outro:.8,
    envelope:[[1,0,1,0,0,0],[.5,.5,.5,.5,0,0],[0,1,0,1,0,0]]};
  const {run,get,host,graph}=await transitionPanel(preview);
  assert.equal(host.firstChild.firstChild.firstChild.checked,true);
  const duration=host.firstChild.lastChild.lastChild;
  assert.equal(Number(duration.value),5000);
  assert.equal(Number(duration.max),5000);
  duration.value=600;duration.oninput();
  assert.equal(get("fade-badge").textContent,"0,6 с");
  const quick=host.firstChild.firstChild.firstChild;
  quick.checked=false;quick.onchange();
  assert.equal(host.firstChild.firstChild.firstChild.checked,false);
  assert.equal(get("fade-badge").textContent,"Выкл.");
  const enabled=host.children[2].firstChild.firstChild;
  assert.equal(run("bars[0]/bars[1]"),4);
  const recorded=graph();
  assert.deepEqual(recorded.map(l=>l.color),["#7bcbff","#7bcbff"]);
  assert.ok(Math.abs(recorded[0].path[1]-448*.264)<1e-6);
  enabled.checked=true;enabled.onchange();
  assert.equal(get("fade-badge").textContent,"Авто");
  assert.equal(host.children[2].firstChild.firstChild.checked,true);
  assert.equal(host.children.length,7);
  assert.equal(host.firstChild.firstChild.firstChild.checked,false);
  assert.deepEqual(graph(),recorded);
  assert.doesNotMatch(host.children[6].textContent,/жёлтая|пунктир|темп/i);
  assert.match(host.children[6].textContent,/ранний вход на затухании · конец −0,8\sс · начало −1,3\sс/);
});

test("the transition graph keeps all six recorded channels when Smart crossfade changes",async()=>{
  const envelope=[[1,0,1,0,0,.7],[.79,.37,.53,.23,.17,.41],[0,1,0,1,1,0]];
  const {host,graph}=await transitionPanel({curve:"auto",style:"highpass",bass:true,seconds:5,tempo_ratio:.933,envelope});
  const recorded=graph();
  assert.deepEqual(recorded.map(l=>l.dashed),[false,false,true,false,false,true]);
  for(const [i,column] of [2,0,4,3,1,5].entries()){
    const y=448*(i<3?.264:.736);
    assert.deepEqual(recorded[i].path,envelope.map(row=>y+448*(.18-.36*row[column])));
  }
  const legend=host.children[6].textContent;
  assert.match(legend,/жёлтая — бас, пунктир — сила фильтра/);
  assert.match(legend,/перекрытие с ВЧ-фильтрами/);
  assert.match(legend,/темп на выходе -6,7\s*%/);
  const smart=host.children[2].firstChild.firstChild;
  smart.checked=true;smart.onchange();
  assert.deepEqual(graph(),recorded);
  assert.equal(host.children[6].textContent,legend);
});

test("a boosted entrance shares the gain scale but leaves filters at full height",async()=>{
  const envelope=[[1,0,1,0,0,1],[.6,1.3,.4,.1,0,0],[0,2,0,2,1,0]];
  const {host,graph}=await transitionPanel({style:"overlap",seconds:8.73,bass:true,level_db:6,recovery_seconds:8,envelope});
  const lines=graph();
  assert.ok(Math.abs(lines[1].path[0]-448*.264)<1e-6);
  assert.ok(Math.abs(lines[4].path[2]-448*(.736-.18))<1e-6);
  assert.ok(Math.abs(lines[5].path[0]-448*(.736-.18))<1e-6);
  assert.match(host.lastChild.textContent,/НЧ-фильтром на входе и ВЧ-фильтром на выходе.*вход \+6\sдБ · возврат за 8\sс/);
});

test("the vocal handoff reports the actual overlap and both cuts",async()=>{
  const preview={style:"lead",seconds:3.78,bass:true,matched:false,intro:8.97,outro:4.96,
    envelope:[[1,0,1,0,0,1],[.6,.9,.4,.7,.2,0],[0,1,0,1,1,0]]};
  const {host,graph}=await transitionPanel(preview);
  assert.equal(graph().length,6);
  assert.match(host.lastChild.textContent,/3,8\sс · затухание до вокала · конец −5\sс · начало −9\sс/);
  assert.doesNotMatch(host.lastChild.textContent,/ритм совпал|возврат/);
  const en=await transitionPanel(preview,"en");
  assert.match(en.host.lastChild.textContent,/fade before the vocal/);
});

test("the latest mix explains processing and distinguishes the soft release from a hard stop",async()=>{
  const report={style:"lead",seconds:4.56,tail_seconds:.76,vocal_after:3.8,volume_mode:"lead",eq_mode:"lead",
    filter_mode:"low_in_high_out",bass:true,envelope:[[1,0,1,0,0,1],[0,1,0,1,1,0]]};
  const {host}=await transitionPanel(report);
  assert.match(host.lastChild.textContent,/тихий хвост после входа вокала 0,8\sс.*смена баса до вокала.*НЧ-фильтр на входе, ВЧ на выходе/);
  assert.doesNotMatch(host.lastChild.textContent,/затухание до вокала|луп|эхо/);
  const fx={...report,style:"smooth",volume_mode:"build",eq_mode:"three_band",filter_mode:null,tail_seconds:null,effect:"echo_three_quarter_fade"};
  const english=await transitionPanel({...fx,contour_db:2.37},"en");
  assert.match(english.host.lastChild.textContent,/build and quick exit · three-band fade · echo ¾ with fade/);
  assert.match(english.host.lastChild.textContent,/combined gain adjustment up to 2\.4\sdB/);
  const carry=await transitionPanel({...fx,volume_mode:"carry",eq_mode:"late",effect:null});
  assert.match(carry.host.lastChild.textContent,/первый трек поддерживает тихое вступление · смена баса ближе к концу/);
  const drums={...fx,style:"drums",volume_mode:"drums",eq_mode:"late",filter_mode:"high_both",effect:null};
  assert.match((await transitionPanel(drums)).host.lastChild.textContent,/плавная смена по ударам барабана · смена баса ближе к концу/);
  assert.match((await transitionPanel(drums,"en")).host.lastChild.textContent,/drum-aligned crossfade/);
  const phrase={...drums,style:"phrase",volume_mode:"phrase"};
  const balanced={...fx,balance_db:3.74};
  const faded={...phrase,rhythmic_exit:true,outro:10.27};
  assert.match((await transitionPanel(faded)).host.lastChild.textContent,/выход по ритму до затухания, конец −10,3\sс/);
  assert.match((await transitionPanel(faded,"en")).host.lastChild.textContent,/beat exit before fade, outro −10\.3\ss/);
  assert.match((await transitionPanel(balanced)).host.lastChild.textContent,/раздельная коррекция до 3,7\sдБ/);
  assert.match((await transitionPanel(balanced,"en")).host.lastChild.textContent,/individual gain adjustment up to 3\.7\sdB/);
  assert.match((await transitionPanel(phrase)).host.lastChild.textContent,/длинное сведение по ритму/);
  const entry={...fx,intro:10.07,musical_entry:true};
  assert.match((await transitionPanel(entry)).host.lastChild.textContent,/вход по ритму с 10,1\sс/);
  assert.match((await transitionPanel(entry,"en")).host.lastChild.textContent,/rhythmic entry at 10\.1\ss/);
  const loop=await transitionPanel({...fx,effect:null,loop_beats:4,filter_mode:"high_in_low_out"});
  assert.match(loop.host.lastChild.textContent,/трёхполосное затухание · ВЧ-фильтр на входе, НЧ на выходе · луп на 4 доли/);
  const unknown=await transitionPanel({...fx,effect:"delay_fake",volume_mode:"constructor",loop_beats:5,contour_db:"oops"});
  assert.doesNotMatch(unknown.host.lastChild.textContent,/функция|function|delay_fake|луп|undefined|коррекция/);
});

test("a one-sided filter only draws on its track, with translated style and tempo",async()=>{
  const envelope=[[1,0,1,0,0,0],[0,1,0,1,.9,0]];
  const {host,graph}=await transitionPanel({style:"build",bass:false,seconds:4,tempo_ratio:1.04,envelope},"en");
  assert.deepEqual(graph().map(l=>l.dashed),[false,true,false]);
  assert.match(host.children[6].textContent,/filter strength.*build and low-pass exit.*outgoing tempo \+4%/);
  assert.doesNotMatch(host.children[6].textContent,/bass/);
  const low=await transitionPanel({style:"lowpass",bass:true,seconds:4,tempo_ratio:1,envelope});
  assert.match(low.host.children[6].textContent,/перекрытие с НЧ-фильтрами/);
  assert.doesNotMatch(low.host.children[6].textContent,/темп/);
});

test("smart mode has one switch and never fabricates a graph before the first mix",async()=>{
  const {host,graph,get}=await transitionPanel();
  const smart=host.children[2].firstChild.firstChild;
  smart.checked=true;smart.onchange();
  assert.equal(graph().length,0);
  assert.match(host.lastChild.textContent,/После первого сведения/);
  assert.match(host.children[2].lastChild.textContent,/сама выбирает/);
  assert.equal(host.children[2].children.length,2);
  assert.equal(host.children[2].lastChild.children.length,0);
  const toggle=host.children[2].firstChild.firstChild;
  toggle.checked=false;toggle.onchange();
  assert.equal(get("fade-badge").textContent,"5 с");
  assert.equal(Number(host.firstChild.lastChild.lastChild.value),5000);
});

test("a saved mix offers a one-click crossfade even after restarting the player",async()=>{
  const data={"/api/state":{instance:22,rev:3,queue:[],notices:[],crossfade_seconds:0},
    "/api/library":{rev:3,active:"x",blacklist:[],lists:[{id:"x",name:"Work",smart_mix:true,tracks:[{url:"a"},{url:"b"}]}]},
    "/api/harmonic":{state:"idle"},
    "/api/settings":{ok:true}};
  const {get,run,posts}=await page("panel",data);
  await run("openPlaylist('x')");
  await new Promise(resolve=>setImmediate(resolve));
  assert.deepEqual(posts,[]);
  assert.equal(get("mix-order").firstChild.firstChild["aria-checked"],"true");
  await get("mix-order").lastChild.lastChild.onclick();
  assert.deepEqual(posts,[{instance:22,crossfade_seconds:5}]);
});

test("Smart mix shows precise progress, local finish time and a stable cancel button",async()=>{
  const res={state:"running",pid:"x",job:4,total:424,processed:1,eta_seconds:720};
  const data={"/api/state":{instance:22,rev:3,queue:[],notices:[]},
    "/api/library":{rev:3,active:"x",blacklist:[],lists:[{id:"x",name:"Work",tracks:[{url:"a"},{url:"b"}]}]},
    "/api/harmonic":res,"/api/cmd":{ok:true,state:"cancelled",pid:"x",job:4}};
  const {get,run,timers,posts}=await page("panel",data);
  run("Date.now=()=>new Date(2026,1,1,23,55,0).getTime()");
  await run("openPlaylist('x')");
  await new Promise(resolve=>setImmediate(resolve));
  const host=get("mix-order"), controls=host.firstChild, cancel=controls.lastChild;
  const summary=controls.firstChild.firstChild, bar=controls.firstChild.lastChild;
  assert.equal(summary.lastChild.textContent,"0,2%");
  assert.equal(Number(bar.max),424);
  assert.equal(Number(bar.value),1);
  assert.match(host.lastChild.lastChild.textContent,/00:07/);
  assert.match(host.lastChild.lastChild.textContent,/12 мин/);
  res.processed=423;res.eta_seconds=4;
  timers.get(1000)();
  await new Promise(resolve=>setImmediate(resolve));
  assert.equal(controls.lastChild,cancel);
  assert.equal(summary.lastChild.textContent,"99,8%");
  assert.equal(Number(bar.value),423);
  assert.match(host.lastChild.lastChild.textContent,/4 с/);
  res.processed=424;
  timers.get(1000)();
  await new Promise(resolve=>setImmediate(resolve));
  assert.equal(summary.firstChild.textContent,"Умный микс");
  assert.equal(host.lastChild.lastChild.textContent,"Собираем микс…");
  await cancel.onclick();
  assert.equal(posts.at(-1).cmd,"harmonic_cancel");
  assert.match(host.lastChild.textContent,/отменён/);
  assert.ok(!timers.has(1000));
});

test("a stale mix poll cannot restore a canceled job or cancel another playlist",async()=>{
  const res={state:"running",pid:"x",job:4,total:424,processed:0,eta_seconds:null};
  const list=id=>({id,name:id,tracks:[{url:"a"},{url:"b"}]});
  const data={"/api/state":{instance:22,rev:3,queue:[],notices:[]},
    "/api/library":{rev:3,active:"x",blacklist:[],lists:[list("x"),list("y")]},
    "/api/harmonic":res,"/api/cmd":{ok:true,state:"cancelled",pid:"x",job:4}};
  const {get,run,timers,posts}=await page("panel",data);
  const wait=()=>new Promise(resolve=>setImmediate(resolve));
  await run("openPlaylist('y')");await wait();
  const host=get("mix-order");
  assert.equal(host.firstChild.lastChild.textContent,"Открыть");
  await host.firstChild.lastChild.onclick();await wait();
  assert.equal(run("viewPl"),"x");
  assert.match(host.lastChild.lastChild.textContent,/Оцениваем/);
  const cancel=host.firstChild.lastChild;
  let release;
  data["/api/harmonic"]=new Promise(resolve=>{release=resolve;});
  timers.get(1000)();await wait();
  const pending=cancel.onclick();cancel.onclick();await pending;
  release(res);await wait();
  assert.deepEqual(posts.map(p=>p.cmd),["harmonic_cancel"]);
  assert.match(host.lastChild.textContent,/отменён/);
  assert.ok(!timers.has(1000));
});

test("a measured playlist can switch its own mix on and off during another scan",async()=>{
  const tracks=[{url:"a",mix_bpm:121,mix_intro:0},{url:"b"},{url:"c",mix_bpm:120,mix_outro:0}];
  const library=(rev,on)=>({rev,active:"x",blacklist:[],lists:[
    {id:"x",name:"Ready",smart_mix:on,tracks:on?[tracks[0],tracks[2],tracks[1]]:tracks},
    {id:"y",name:"Busy",tracks:[{url:"d"},{url:"e"}]}]});
  const data={"/api/state":{instance:22,rev:3,queue:[],notices:[],crossfade_seconds:5},
    "/api/library":library(3,false),"/api/harmonic":{state:"running",pid:"y",job:4,total:2,processed:1},
    "/api/cmd":{ok:true,state:"done",pid:"x",result_pid:"x"}};
  const {get,run,posts}=await page("panel",data);
  const wait=()=>new Promise(resolve=>setImmediate(resolve));
  await run("openPlaylist('x')");await wait();
  const toggle=()=>get("mix-order").firstChild.firstChild;
  assert.equal(toggle().role,"switch");
  assert.equal(toggle().disabled,false);
  assert.match(get("mix-order").lastChild.textContent,/сохранённые замеры/);
  data["/api/library"]=library(4,true);
  await toggle().onclick();await wait();
  assert.equal(toggle()["aria-checked"],"true");
  data["/api/cmd"]={ok:true};
  data["/api/library"]=library(5,false);
  await toggle().onclick();await wait();
  assert.equal(toggle()["aria-checked"],"false");
  assert.equal(toggle().disabled,false);
  assert.deepEqual(posts,[{cmd:"harmonic_start",instance:22,pid:"x"},{cmd:"harmonic_off",instance:22,pid:"x"}]);
  await run("openPlaylist('y')");await wait();
  assert.equal(get("mix-order").firstChild.firstChild.firstChild.lastChild.textContent,"50%");
});

test("smart ordering is opt-in and targets the exact source playlist",async()=>{
  const data={"/api/state":{instance:22,rev:3,queue:[],notices:[]},
    "/api/library":{rev:3,active:"x",blacklist:[],lists:[{id:"x",name:"Work",tracks:[{url:"a"},{url:"b"}]}]},
    "/api/harmonic":{state:"idle"},"/api/cmd":{ok:true,state:"running",job:4,total:2,processed:0}};
  const {get,run,posts}=await page("panel",data);
  await run("openPlaylist('x')");
  await new Promise(resolve=>setImmediate(resolve));
  assert.deepEqual(posts,[]);
  const controls=get("mix-order").firstChild;
  assert.equal(controls.children.length,1);
  assert.equal(controls.firstChild.role,"switch");
  assert.equal(controls.firstChild["aria-checked"],"false");
  await controls.lastChild.onclick();
  assert.deepEqual(posts[0],{cmd:"harmonic_start",instance:22,pid:"x"});
  await controls.lastChild.onclick();
  assert.equal(posts[1].cmd,"harmonic_cancel");
  assert.equal(posts[1].job,4);
});

test("Auto uses the main player, follows its clock and ignores stale responses",async()=>{
  const tracks=["a","b","c"].map(url=>({url,title:url.toUpperCase(),mix_bpm:120,duration:90}));
  const current={...tracks[1],playlist_id:"p",kind:"playlist",eid:17,elapsed:20};
  const data={"/api/state":{instance:5,rev:1,now:current,queue:[],notices:[],crossfade_seconds:5},
    "/api/library":{rev:1,active:"p",blacklist:[],lists:[{id:"p",name:"Live",tracks,smart_mix:true}]},
    "/api/harmonic":{state:"idle"}};
  const calls=[], clips=[];
  class Clip {
    constructor(src){this.src=src;this.currentTime=0;this.paused=true;clips.push(this);}
    pause(){this.paused=true;this.onpause?.();}
    play(){this.paused=false;this.onplay?.();return Promise.resolve();}
    removeAttribute(){this.src="";}
    load(){}
  }
  const task=()=>new Promise(resolve=>setImmediate(resolve));
  const {get,run,timers}=await page("panel",data,{Audio:Clip,fetch:async(url,opt)=>{
    if(url!=="/api/cmd")return {ok:true,json:async()=>data[url]};
    return new Promise(send=>calls.push({body:JSON.parse(opt.body),signal:opt.signal,
      finish:json=>send({ok:true,json:async()=>json})}));
  }});
  await run("openPlaylist('p')");
  const list=get("pl-tracks"),rail=get("pair-rail");
  assert.equal(list.children.length,3);
  assert.equal(list.children[1].pairButton["aria-pressed"],"true");
  timers.get(250)();
  assert.deepEqual(calls[0].body,{cmd:"mix_preview",pid:"p",instance:5,index:1,from:"b",to:"c",auto:true});
  list.firstChild.pairButton.onclick();
  assert.ok(calls[0].signal.aborted);
  assert.deepEqual(calls[1].body,{cmd:"play_transition",pid:"p",instance:5,index:0,from:"a",to:"b",auto:false});
  const result={ok:true,eid:18,preview:{seconds:4,join:83,before:3,after:3,volume_mode:"phrase",filter_mode:"low_in",
    tone_match:true,envelope:[[1,0,1,0,0,1],[0,1,0,1,0,0]]}};
  calls[1].finish(result);calls[0].finish(result);await task();
  assert.equal(clips.length,0);
  assert.ok(rail.lastChild.children.some(row=>row.lastChild?.textContent?.includes("по тембру")));
  run("S.now.url='a';S.now.eid=18;S.now.elapsed=82;MixPreview.state(S)");
  assert.equal(list.firstChild.pairButton["aria-pressed"],"true");
  assert.match(rail.lastChild.children[3].firstChild.textContent,/0:02/);
  run("S.paused=true;MixPreview.state(S)");
  assert.ok(!list.firstChild.pairButton.classList.contains("listening"));
  run("S.now.url='c';S.now.eid=19;MixPreview.state(S)");
  assert.equal(list.lastChild.pairButton["aria-pressed"],"true");
  list.lastChild.pairButton.onclick();
  assert.equal(calls[2].body.to,"a");
  run("setDetail(false)");
  calls[2].finish(result);await task();
  assert.ok(!calls[2].signal.aborted);
  assert.equal(clips.length,0);
  assert.ok(rail.classList.contains("hidden"));
  assert.deepEqual(calls.map(x=>x.body.cmd),["mix_preview","play_transition","play_transition"]);
});

test("Smart mix time includes skipped cues and retimed audio once, and excludes wraparound",async()=>{
  const tracks=["a","b","c"].map(url=>({url,title:url,duration:120,mix_bpm:120,mix_intro:2,mix_outro:3}));
  const data={"/api/state":{instance:5,rev:1,queue:[],notices:[],crossfade_seconds:5},
    "/api/library":{rev:1,active:"p",blacklist:[],lists:[{id:"p",name:"Live",tracks,smart_mix:true}]},
    "/api/harmonic":{state:"idle"},"/api/cmd":{ok:true,preview:{seconds:4,tempo_ratio:1.25,intro:1,outro:1,
      envelope:[[1,0,1,0,0,1],[0,1,0,1,0,0]]}}};
  const {get,run,timers}=await page("panel",data);
  await run("openPlaylist('p')");
  const time=get("pl-mix-time");
  assert.match(time.textContent,/6:00.*≈ 5:34/);
  await timers.get(250)();
  assert.match(time.textContent,/≈ 5:40/);
  assert.match(time.title,/1 \/ 2/);
  run("lib.lists[0].smart_mix=false;renderLists()");
  assert.equal(time.textContent,"");
});

test("The on-air overlap stays visible on B only for its actual playback occurrence",async()=>{
  const tracks=["a","b","c"].map(url=>({url,title:url,mix_bpm:124}));
  const now={...tracks[1],playlist_id:"p",kind:"playlist",eid:2,elapsed:6};
  const report={eid_in:2,rev:3,playlist_out:"p",url_out:"a",title_out:"Updated title",seconds:5,intro:5.5,
    envelope:[[1,0,1,0,0,0],[0,1,0,1,0,0]]};
  const data={"/api/state":{instance:4,rev:1,now,transition_rev:3,queue:[],notices:[]},
    "/api/library":{rev:1,active:"p",blacklist:[],lists:[{id:"p",name:"X",tracks,smart_mix:true}]},
    "/api/harmonic":{state:"idle"},"/api/cmd":{ok:true,preview:report}};
  const {get,run}=await page("panel",data);
  await run("openPlaylist('p')");
  await new Promise(resolve=>setImmediate(resolve));
  const list=get("pl-tracks");
  assert.equal(list.firstChild.pairButton["aria-pressed"],"true");
  run("MixPreview.clock(10.49)");
  assert.equal(list.firstChild.pairButton["aria-pressed"],"true");
  run("MixPreview.clock(10.5)");
  assert.equal(list.children[1].pairButton["aria-pressed"],"true");
  run("S.now.eid=3;MixPreview.state(S)");
  await new Promise(resolve=>setImmediate(resolve));
  assert.equal(list.children[1].pairButton["aria-pressed"],"true");
  run("lib.lists[0].smart_mix=false;renderLists()");
  assert.equal(list.firstChild.pairButton,null);
  assert.ok(get("pair-rail").classList.contains("hidden"));
});

test("Only a playing pair in the visible playlist falls back to a source lookup",async()=>{
  const tracks=["a","b","c"].map(url=>({url,title:url}));
  const now={...tracks[0],playlist_id:"p",kind:"playlist",eid:2,elapsed:46,playing:true};
  const data={"/api/state":{instance:4,rev:1,now,active:"p",queue:[],notices:[],upcoming:[tracks[1]],crossfade_seconds:5},
    "/api/library":{rev:1,active:"p",blacklist:[],lists:[{id:"p",name:"X",tracks,smart_mix:true}]},
    "/api/harmonic":{state:"idle"},"/api/cmd":{ok:false,pending:true}};
  const {posts,run,timers}=await page("panel",data,{innerWidth:1600});
  await run("openPlaylist('p')");
  await timers.get(250)();
  assert.equal(posts.at(-1).auto,true);
  await timers.get(4500)();
  assert.equal(posts.at(-1).auto,false);
  run("S.queue=[{eid:65}];MixPreview.state(S)");
  await timers.get(250)();
  assert.equal(posts.at(-1).auto,true);
  assert.ok(!timers.has(4500));
});

test("Smart mix distinguishes a measured zero from a missing outro",async()=>{
  const {run}=await page("panel",{});
  const facts=run("Studio.mixFacts({mix_bpm:123,mix_intro:0.6,mix_outro:0})");
  assert.equal(facts.lastChild.firstChild.textContent,"Конец");
  assert.equal(facts.lastChild.lastChild.firstChild,"0 с");
  const partial=run("Studio.mixFacts({mix_intro:0})");
  assert.equal(partial.firstChild.lastChild.firstChild,"0 с");
  assert.equal(partial.lastChild.lastChild.firstChild,"—");
  assert.match(partial.lastChild.title,/Нет данных/);
});

test("Smart mix refreshes the same playlist, labels the measurements and restores its order",async()=>{
  const tracks=[{url:"a",title:"A"},{url:"b",title:"B",mix_bpm:113,mix_key:"8A",mix_intro:1.8,mix_outro:3.2}];
  const library=on=>({rev:on?4:3,active:"x",blacklist:[],lists:[{id:"x",name:"Live",smart_mix:on,tracks:on?[...tracks].reverse():tracks}]});
  const data={"/api/state":{instance:22,rev:3,queue:[],notices:[],crossfade_seconds:5},
    "/api/library":library(false),"/api/harmonic":{state:"idle"},
    "/api/cmd":{ok:true,state:"running",pid:"x",job:4,total:2,processed:0}};
  const {get,run,timers,posts}=await page("panel",data);
  const wait=()=>new Promise(resolve=>setImmediate(resolve));
  await run("openPlaylist('x')");await wait();
  const toggle=()=>get("mix-order").firstChild.firstChild;
  const list=get("pl-tracks");
  const initialRow=list.lastChild;
  assert.ok(!list.lastChild.classList.contains("analyzed"));
  await toggle().onclick();
  data["/api/library"]=library(true);
  data["/api/harmonic"]={state:"done",job:4,pid:"x",result_pid:"x"};
  timers.get(100)();await wait();
  assert.equal(run("viewPl"),"x");
  assert.equal(toggle()["aria-checked"],"true");
  assert.ok(get("pl-shuffle").classList.contains("hidden"));
  assert.equal(list.firstChild.dataset.url,"b");
  assert.equal(list.firstChild,initialRow);
  assert.equal(list.firstChild.lastChild.children.length,1);
  const facts=list.firstChild.children[2];
  assert.equal(facts.firstChild.lastChild.firstChild,"113 BPM");
  assert.equal(facts.children[1].lastChild.firstChild,"Ля минор");
  assert.equal(facts.children[1].lastChild.lastChild.textContent,"8A");
  assert.equal(facts.children[2].lastChild.firstChild,"1,8 с");
  assert.equal(facts.children[3].lastChild.firstChild,"3,2 с");
  list.onkeydown({altKey:true,key:"ArrowDown",target:list.firstChild});
  assert.equal(posts.length,1);
  run("PanelI18n.setLanguage('en');renderLists()");
  await wait();
  assert.equal(toggle().children[1].textContent,"Smart mix");
  assert.equal(list.firstChild.children[2].children[1].lastChild.firstChild,"A minor");
  assert.equal(list.firstChild.children[2].children[2].lastChild.firstChild,"1.8 s");
  data["/api/cmd"]={ok:true};
  data["/api/library"]=library(false);
  await toggle().onclick();await wait();
  assert.deepEqual(posts.at(-1),{cmd:"harmonic_off",instance:22,pid:"x"});
  assert.equal(toggle()["aria-checked"],"false");
  assert.ok(!get("pl-shuffle").classList.contains("hidden"));
  assert.equal(list.firstChild.dataset.url,"a");
  assert.ok(!list.lastChild.classList.contains("analyzed"));
  assert.ok(!timers.has(1000));
});

test("Smart mix moves only visible rows in both directions on a 1000-song playlist",async()=>{
  const tracks=Array.from({length:1000},(_,i)=>({url:String(i),title:String(i)}));
  const shifted=tracks.slice();
  [shifted[500],shifted[501],shifted[502],shifted[980]]=[tracks[501],tracks[500],tracks[980],tracks[502]];
  const library=on=>({rev:on?2:1,active:"x",blacklist:[],lists:[{id:"x",name:"Live",smart_mix:on,tracks:on?shifted:tracks}]});
  const data={"/api/state":{instance:22,rev:1,queue:[],notices:[],crossfade_seconds:5},
    "/api/library":library(false),"/api/harmonic":{state:"idle"}};
  let reduced=false,measured=0,cancelled=0,height=64;
  const {get,run}=await page("panel",data,{matchMedia:()=>({matches:reduced})});
  await run("openPlaylist('x')");
  const list=get("pl-tracks"),main=get("content"),motions=[];
  main.scrollTop=500*64;
  main.getBoundingClientRect=()=>({top:0,bottom:400,height:400});
  get("mini").getBoundingClientRect=()=>({height:0});
  get("dock-nav").getBoundingClientRect=()=>({height:80,top:320});
  function instrument(){
    list.children.forEach((row,i)=>{
      row.getBoundingClientRect=()=>{
        measured++;
        const top=i*height-main.scrollTop;
        return {top,bottom:top+height,height};
      };
      row.animate=(frames,options)=>{
        motions.push([row.dataset.url,frames[0].translate,options.duration]);
        return {cancel(){cancelled++;}};
      };
    });
  }
  instrument();
  const original=list.replaceChildren;
  let nextHeight=height;
  list.replaceChildren=function(...children){
    original.apply(this,children);
    main.scrollTop=0;
    height=nextHeight;
    instrument();
  };
  for(const on of [true,false]){
    data["/api/library"]=library(on);
    await run("loadLibrary()");
    assert.equal(main.scrollTop,500*64);
    assert.ok(measured<=34,"Binary search and visible rows only: "+measured);
    assert.deepEqual(motions,[[on?"501":"500","0 64px",280],[on?"500":"501","0 -64px",280],[on?"980":"502","0 20px",280]]);
    measured=0;motions.length=0;
  }
  assert.equal(cancelled,3);
  main.scrollTop+=5;main.onscroll();
  assert.equal(cancelled,6);
  // Every visible song is replaced and the metrics wrap in the narrow dock.
  nextHeight=108;
  data["/api/library"]=library(true);
  data["/api/library"].lists[0].tracks=tracks.slice(400).concat(tracks.slice(0,400));
  await run("loadLibrary()");
  assert.equal(main.scrollTop,500*108+5);
  assert.deepEqual(motions.map(m=>m[0]),["900","901","902","903"]);
  assert.ok(measured<=36);
  measured=0;motions.length=0;
  reduced=true;
  data["/api/library"]=library(false);
  await run("loadLibrary()");
  assert.equal(measured,0);
  assert.equal(motions.length,0);
  assert.equal(main.scrollTop,500*108+5);
});

test("history updates hearts when only the library changes and sends the displayed revision", async () => {
  const row = {id:24, title:"Song", url:"https://example.test/music", liked:true};
  const data = {"/api/state":{instance:2, rev:1, hist:8, queue:[], notices:[]},
    "/api/history":{instance:2, rev:8, library_rev:1, items:[row]}, "/api/cmd":{ok:true}};
  const {get, run, tick, posts} = await page("panel", data);
  await run("tab='hist'; loadHistory()");
  const heart = () => get("hist-list").firstChild.lastChild;
  assert.ok(heart().classList.contains("on"));
  data["/api/history"] = {...data["/api/history"], library_rev:2, items:[{...row, liked:false}]};
  data["/api/state"].rev = 2;
  await tick();
  await new Promise(resolve => setImmediate(resolve));
  assert.ok(!heart().classList.contains("on"));
  await heart().onclick();
  assert.deepEqual(posts, [{cmd:"hist_like", hid:24, instance:2, library_rev:2}]);
});

test("a playlist search result reuses the server lookup and reports newly blocked songs", async () => {
  const track = {url:"https://www.youtube.com/watch?v=abcdefghijk", title:"Track", artist:"Singer"};
  const data = {"/api/state":{instance:7, rev:1, notices:[], queue:[]},
    "/api/library":{rev:1, active:"p", lists:[{id:"p", name:"Mix", tracks:[]}], blacklist:[]},
    "/api/cmd":{ok:true, instance:7, search_id:"lookup", results:[track]}};
  const {get, run, posts} = await page("panel", data);
  await run("search('Singer Track')");
  data["/api/cmd"] = {ok:true, added:0, banned:1};
  const add = get("pl-found").firstChild.lastChild;
  await add.onclick();
  assert.deepEqual(posts, [{cmd:"pl_search", q:"Singer Track"},
    {cmd:"pl_add", id:"p", url:track.url, instance:7, search_id:"lookup"}]);
  assert.match(get("pl-status").textContent, /чёрном списке/);
  assert.equal(add.disabled, false);
});

test("opening a playlist only browses, and the playing source uses its ID even with duplicate names", async () => {
  const song = {url:"https://example.test/a", title:"A"};
  const lists = ["a","b"].map(id => ({id, name:"Mix", tracks:[song]}));
  const state = {instance:5, rev:7, notices:[], queue:[], active:"a",
    now:{kind:"playlist", playlist:"Mix", playlist_id:"b", eid:9, ...song}};
  const {get, posts, run} = await page("panel", {"/api/state":state,
    "/api/library":{instance:5, rev:7, active:"a", lists, blacklist:[]}, "/api/cmd":{ok:true}});
  run("let libraryReads = 0; const readFromPage = read; read = path => { if (path === '/api/library') libraryReads++; return readFromPage(path); }");
  get("pl-chips").firstChild.onclick();
  assert.equal(run("viewPl"),"a");
  get("np-origin").onclick();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(run("viewPl"),"b");
  assert.equal(run("libraryReads"),0);
  assert.equal(posts.length,0);
  assert.equal(get("pl-background").classList.contains("hidden"),false);
  await get("pl-background").onclick();
  assert.deepEqual(posts,[{cmd:"pl_select",instance:5,id:"b"}]);
  assert.equal(run("tab"),"lists");
  await get("pl-listen").onclick();
  assert.deepEqual(posts[1],{cmd:"pl_play",instance:5,id:"b",url:song.url});
  assert.equal(run("tab"),"now");
});

test("dock additions send only a link, a search selection or a saved track identity", async () => {
  const track = {url:"https://example.test/music.wav", title:"Test", artist:"Singer"};
  const state = {instance:5, rev:1, notices:[], queue:[], active:"a", upcoming:[track]};
  const data = {"/api/state":state, "/api/cmd":{ok:true}};
  const {get, posts, tick} = await page("panel",data);
  get("q-add").onclick();
  assert.equal(get("menu").open,true);
  get("q-url").value = track.url;
  await get("q-submit").onclick();
  assert.equal(get("q-url").value,"");
  data["/api/cmd"] = {ok:true, instance:5, search_id:"cached", results:[track]};
  get("q-url").value = "Singer";
  await get("q-submit").onclick();
  data["/api/cmd"] = {ok:true};
  await get("q-found").firstChild.lastChild.onclick();
  get("dismiss").onclick();
  get("upcoming").firstChild.children[1].onclick();
  await get("menu-items").children[1].onclick();
  assert.deepEqual(posts,[
    {cmd:"q_add",instance:5,url:track.url},
    {cmd:"pl_search",q:"Singer"},
    {cmd:"q_add",instance:5,url:track.url,search_id:"cached"},
    {cmd:"q_add",instance:5,id:"a",url:track.url}
  ]);
  state.personal_queue = [{kind:"manual",eid:8,title:"Test",refundable:false}];
  await tick();
  const trash = get("personal-queue").firstChild.lastChild.firstChild;
  assert.equal(trash.firstChild.firstChild.href,"#i-trash");
  assert.equal(get("q-label").textContent,"Заказы зрителей");
  assert.equal(get("q-count").textContent,0);
  assert.equal(get("personal-count").textContent,1);
  assert.ok(get("q-clear").classList.contains("hidden"));
  await trash.onclick();
  assert.deepEqual(posts.at(-1),{cmd:"remove",instance:5,eid:8});
});

test("clearing requests confirms a snapshot and leaves personal songs and new arrivals alone",async()=>{
  const state={instance:5,rev:0,notices:[],queue:[{eid:1,kind:"order",refundable:true,title:"Twitch"},
    {eid:2,kind:"donation",title:"Paid"}], personal_queue:[{eid:3,kind:"manual",title:"Mine"}]};
  const {get,tick,posts}=await page("panel",{"/api/state":state,"/api/cmd":{ok:true,removed:2}});
  const clear=get("q-clear"), menu=get("menu-items");
  assert.ok(!clear.classList.contains("hidden"));
  clear.onclick();
  assert.match(menu.firstChild.textContent,/Twitch/);
  assert.match(menu.firstChild.textContent,/донаты/);
  menu.lastChild.onclick();
  assert.equal(posts.length,0);
  clear.onclick();
  state.queue.push({eid:4,kind:"test",title:"New"});
  await tick();
  await menu.children[1].onclick();
  assert.deepEqual(posts,[{cmd:"clear_orders",instance:5,eids:[1,2]}]);
  const trash=get("queue").children[1].lastChild.firstChild;
  assert.equal(trash.firstChild.firstChild.href,"#i-trash");
  trash.onclick();
  assert.match(menu.firstChild.lastChild,/без возврата денег/);
  assert.equal(posts.length,1);
  await menu.firstChild.onclick();
  assert.deepEqual(posts.at(-1),{cmd:"remove",instance:5,eid:2});
});

test("personal queue moves target the other song by entry ID",async()=>{
  const state={instance:3,rev:0,notices:[],queue:[{eid:1,kind:"order",title:"Twitch"}],
    personal_queue:[2,3].map(eid=>({eid,kind:"manual",title:String(eid)}))};
  const {get,posts}=await page("panel",{"/api/state":state,"/api/cmd":{ok:true}});
  get("personal-queue").firstChild.children[1].onclick();
  await get("menu-items").children[1].onclick();
  assert.deepEqual(posts,[{cmd:"q_move",instance:3,eid:2,target:3,after:true}]);
});

test("upcoming drag sends the visible window, undo uses the new order, restart cancels a stale drag", async () => {
  const tracks = ["E","F","A","B"].map(url => ({url,title:url}));
  const state = {instance:4, rev:0, notices:[], queue:[], active:"p", upcoming:tracks};
  const data = {"/api/state":state,"/api/cmd":{ok:true}};
  const {get, posts, tick} = await page("panel",data);
  const list = get("upcoming");
  function drag() {
    list.onpointerdown({button:0, clientY:0, target:list.firstChild});
    list.onpointermove({clientY:100});
  }
  drag();
  state.upcoming = [...tracks.slice(1),tracks[0]];
  list.onpointerup({});
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(posts[0],{cmd:"pl_move",id:"p",url:"E",target:"B",after:true,instance:4,upcoming:["E","F","A","B"]});
  get("toasts").lastChild.lastChild.onclick();
  assert.deepEqual(posts[1],{cmd:"pl_move",id:"p",url:"E",target:"F",after:false,instance:4,upcoming:["F","A","B","E"]});
  await new Promise(resolve => setImmediate(resolve));
  drag();
  data["/api/state"] = {...state,instance:5};
  await tick();
  list.onpointerup({});
  assert.equal(posts.length,2);
  assert.equal(get("upcoming").firstChild.dataset.instance,5);
});

test("row menu survives a new arrival and rejects a vanished drag target", async () => {
  const song = eid => ({eid,title:String(eid)});
  const state = {instance:5, rev:0, queue:[1,2,3].map(song), notices:[]};
  const data = {"/api/state":state,"/api/cmd":{ok:true}};
  const {get, posts, tick} = await page("panel",data);
  const list = get("queue");
  list.firstChild.children[1].onclick();
  data["/api/state"] = {...state,queue:[1,2,3,4].map(song)};
  await tick();
  await get("menu-items").children[1].onclick();
  assert.deepEqual(posts,[{cmd:"q_move",instance:5,eid:1,target:2,after:true}]);
  await new Promise(resolve => setImmediate(resolve));
  list.firstChild.children[1].onclick();
  data["/api/state"] = {...state,queue:[1,3,4].map(song)};
  await tick();
  await get("menu-items").children[1].onclick();
  assert.equal(posts.length,1);
  assert.match(get("toasts").lastChild.textContent,/изменилась/);
});

test("autosave serializes changed fields, flushes typing and keeps failed edits", async () => {
  const state = {instance:5, rev:0, queue:[], notices:[]};
  const prefs = {instance:5, devices:[], music_sites:["youtube.com"], music_proxy:"", client_id:"old"};
  const data = {"/api/state":state,"/api/settings":prefs};
  const {get,run,posts,timers} = await page("panel",data,{URL});
  await run("loadSettings()");
  const theme = get("s-widget-theme"), proxy = get("s-proxy"), likes = get("s-likes");
  let done;
  data["/api/settings"] = new Promise(resolve => done=resolve);
  theme.value="orbit";
  const first = theme.onchange();
  theme.value="panorama"; theme.onchange();
  theme.value="poster"; theme.onchange();
  likes.value="25"; likes.oninput();
  likes.value="120"; likes.oninput();
  assert.equal(posts.length,1);
  data["/api/settings"]={ok:true};
  done({ok:true});
  await first;
  assert.equal(theme.value,"poster");
  assert.deepEqual(posts,[{instance:5,widget_theme:"orbit"},{instance:5,widget_theme:"poster"}]);
  await timers.get(500)();
  await likes.onchange();
  assert.deepEqual(posts.slice(2),[{instance:5,music_min_likes:120}]);
  assert.equal(get("toasts").children.length,0);
  proxy.value="https://invalid";proxy.oninput();
  await run("flushEdits()");
  assert.equal(posts.length,3);
  assert.equal(proxy["aria-invalid"],"true");
  assert.match(get("error-music_proxy").textContent,/http/);
  data["/api/settings"]={ok:false,error:"Диск заполнен"};
  proxy.value="http://localhost:9000";proxy.oninput();
  await run("flushEdits()");
  assert.equal(get("s-status").textContent,"Диск заполнен");
  assert.ok(!get("s-status-retry").classList.contains("hidden"));
  await run("loadSettings()");
  assert.equal(proxy.value,"http://localhost:9000");
  data["/api/settings"]={ok:true};
  await get("s-status-retry").onclick();
  assert.ok(get("s-status-retry").classList.contains("hidden"));
  assert.equal(posts.at(-1).music_proxy,"http://localhost:9000");
  proxy.value="";proxy.oninput();
  await run("flushEdits()");
  assert.equal(proxy["aria-invalid"],undefined);
  assert.equal(get("error-music_proxy").textContent,"");
  assert.deepEqual(posts.at(-1),{instance:5,music_proxy:""});
  likes.value="44";likes.oninput();
  await run("applyState({...S,instance:6})");
  await run("flushEdits()");
  assert.equal(posts.length,6);
});

test("client IDs are masked and existing rewards autosave without creating a new reward", async () => {
  const state = {instance:5, rev:0, queue:[], notices:[]};
  const {get,run,posts,timers} = await page("panel",{
    "/api/state":state,"/api/settings":{ok:true},"/api/cmd":{ok:true}
  });
  const cid = get("tw-client-id");
  get("tw-reveal").onclick();
  assert.equal(cid.type,"text");
  cid.onblur();
  assert.equal(cid.type,"password");
  cid.value="test-id";
  await cid.onchange();
  assert.deepEqual(posts[0],{instance:5,client_id:"test-id"});
  assert.equal(get("tw-client-id").value,"test-id");
  get("tw-title").oninput();
  assert.equal(posts.length,1);
  get("tw-form").scrollIntoView=()=>{};
  run('editReward({id:"r9",title:"A",cost:9,cooldown:30,prompt:"old"})');
  get("tw-title").value="New title";get("tw-title").oninput();
  get("tw-cost").value="55";get("tw-cost").oninput();
  assert.equal(posts.length,1);
  await timers.get(700)();
  assert.deepEqual(posts[1],{cmd:"tw_update",instance:5,rid:"r9",title:"New title",cost:55,cooldown:30,prompt:"old"});
  await get("tw-cancel").onclick();
  assert.equal(posts.length,2);
});

test("a prepared transition does not show network loading and a long wait does", async () => {
  const state = {instance:1, rev:0, queue:[], notices:[], now:{eid:1,playing:true,title:"One"}};
  const {get,tick,timers} = await page("panel",{"/api/state":state});
  state.now={eid:2,title:"Two",loading:true,cached:true};
  await tick();
  assert.notEqual(get("state").textContent,"Загрузка…");
  timers.get(180)();
  assert.equal(get("state").textContent,"Запуск из кэша");
  assert.ok(!get("np-bar").classList.contains("loading"));
  state.now={eid:3,title:"Three",loading:true};
  await tick();
  timers.get(180)();
  assert.equal(get("state").textContent,"Загрузка…");
  state.now.loading=false;state.now.playing=true;
  await tick();
  assert.equal(get("state").textContent,"Сейчас играет");
});

test("stereo lights follow the correct side, release smoothly and keep mono centered", async () => {
  const state = {music_glow:true,instance:1,widget:"cover",now:{eid:1,session:1,title:"A",playing:true}};
  const {get,run} = await page("widget",{"/api/state":state});
  const draw=run("drawLevels");
  let t=0;
  const sample=(l,r)=>draw([-14,-26,-30,-24,-39,l,r],t+=17);
  const levels=()=>["bass-light","melody-light"].map(id=>+get(id).style.opacity);
  for (let i=0;i<30;i++) sample(-8,-120);
  const peak=levels();
  assert.ok(peak[0]>.1 && peak[0]<=.23 && peak[1]===0);
  sample(-120,-8);
  assert.ok(Math.abs(levels()[0]-peak[0])<.003 && levels()[1]>0 && levels()[1]<.003);
  for (let i=0;i<80;i++) {
    const last=levels();
    sample(-120,-8);
    assert.ok(levels().every((v,j)=>v<=.23 && Math.abs(v-last[j])<.009));
  }
  assert.ok(levels()[0]===0 && levels()[1]>.1);
  for (let i=0;i<90;i++) sample(-15,-15);
  assert.equal(levels()[0],levels()[1]);
  draw([1,2],t+=17);
  assert.deepEqual(levels(),[0,0]);
});

test("snare and cymbal transients move their outside bars under a louder bass", async () => {
  for (const [band,index] of [[3,0],[4,5]]) {
    const {run}=await page("widget",{"/api/state":{instance:1,widget:"mini",now:{eid:1,playing:true,title:"A"}}});
    const draw=run("drawLevels"), bars=run("bars[0]");
    const h=()=>parseFloat(bars[index].style.height);
    const db=[-10,-24,-23,-39,-39];
    for(let i=0;i<100;i++)draw(db,i*17);
    const before=h();
    db[band]=-29;draw(db,1700);
    const rise=h();
    assert.ok(rise>before+5 && rise<before+15);
    db[band]=-39;
    for(let i=1;i<=3;i++)draw(db,1700+17*i);
    assert.ok(h()>before+20 && h()>rise);
    for(let i=4;i<=25;i++)draw(db,1700+17*i);
    assert.ok(h()<before+2);
  }
});

test("cover opens the current entry and Jam adds only the remaining choices in one request", async () => {
  const state={instance:7,rev:0,notices:[],queue:[]};
  const data={"/api/state":state,"/api/cmd":{ok:true}};
  const {get,posts,tick}=await page("panel",data);
  assert.equal(get("np-open").disabled,true);
  assert.ok(get("b-jam").classList.contains("hidden"));
  state.now={eid:4,url:"javascript:alert(1)",title:"Seed"};
  await tick();
  await get("np-open").onclick();
  assert.equal(posts.length,0);
  state.now.url="https://youtu.be/abcdefghijk";
  await tick();
  assert.equal(get("np-open").disabled,false);
  await get("np-open").onclick();
  assert.deepEqual(posts.shift(),{cmd:"open_track",instance:7,eid:4});
  const results=["A","B","C"].map(title=>({title,url:"https://soundcloud.com/test/"+title}));
  data["/api/cmd"]={ok:true,instance:7,search_id:"mix",results};
  await get("b-jam").onclick();
  assert.deepEqual(posts.shift(),{cmd:"jam",instance:7,eid:4});
  assert.equal(get("jam-seed").textContent,"Seed");
  const rows=get("jam-found").children, all=get("jam-all");
  assert.equal(rows.length,3);
  assert.equal(rows[1].lastChild.firstChild.firstChild.href,"#i-plus");
  data["/api/cmd"]={ok:true,added:[results[1].url]};
  await rows[1].lastChild.onclick();
  assert.deepEqual(posts.shift(),{cmd:"jam_add",instance:7,search_id:"mix",urls:[results[1].url]});
  assert.equal(rows[1].lastChild.disabled,true);
  assert.equal(rows[1].lastChild.firstChild.firstChild.href,"#i-check");
  data["/api/cmd"]={ok:true,added:[results[0].url],skipped:[results[2].url]};
  await Promise.all([all.onclick(),all.onclick()]);
  assert.deepEqual(posts,[{cmd:"jam_add",instance:7,search_id:"mix",urls:[results[0].url,results[2].url]}]);
  assert.equal(all.disabled,true);
  assert.equal(get("jam-status").textContent,"В очереди 3 из 3");
  state.lang="en";
  await tick();
  assert.equal(get("menu-title").textContent,"Similar tracks");
  assert.equal(get("jam-status").textContent,"Queued 3 of 3");
  get("menu").close(); get("menu").onclose();
  assert.equal(get("jam-found").children.length,0);
  assert.equal(all.onclick,null);
});

test("Jam keeps a separate selection for a playlist and the temporary queue across fifty rows",async()=>{
  const state={instance:9,rev:0,notices:[],queue:[],now:{eid:7,title:"Seed",url:"https://youtu.be/abcdefghijk"}};
  const results=Array.from({length:50},(_,n)=>({title:"Song "+n,url:"https://soundcloud.com/test/"+n}));
  const urls=results.map(t=>t.url);
  const data={"/api/state":state,"/api/cmd":{ok:true,instance:9,search_id:"mix",playlists:[{id:"p",name:"Chill"}],queued:[urls[0]],results}};
  const {get,posts}=await page("panel",data);
  await get("b-jam").onclick();
  const target=get("jam-target"),all=get("jam-all"),first=get("jam-found").firstChild.lastChild;
  assert.equal(target.children[1].textContent,"Chill");
  assert.ok(first.disabled);
  assert.equal(get("jam-found").children.length,50);
  target.value="p"; target.onchange();
  assert.equal(first.disabled,false);
  assert.equal(all.lastChild,"Добавить все в плейлист");
  data["/api/cmd"]={ok:true,added:urls};
  await all.onclick();
  assert.deepEqual(posts.at(-1),{cmd:"jam_add",instance:9,search_id:"mix",playlist_id:"p",urls});
  assert.equal(get("jam-status").textContent,"В плейлисте 50 из 50");
  target.value=""; target.onchange();
  assert.equal(get("jam-status").textContent,"В очереди 1 из 50");
  assert.equal(all.disabled,false);
  target.value="p"; target.onchange();
  assert.equal(all.disabled,true);
});

test("a late Jam cannot overwrite a newer search and failed additions can be retried", async () => {
  const state={instance:1,rev:0,notices:[],queue:[],now:{eid:8,title:"Seed",url:"https://youtu.be/abcdefghijk"}};
  const data={"/api/state":state,"/api/cmd":{ok:true,instance:1,search_id:"new",results:[{title:"New",url:"A"},{title:"Second",url:"B"}]}};
  const {get,posts,run}=await page("panel",data);
  run("const oldFetch=fetch; let done,oldSignal; fetch=(_,o)=>new Promise(resolve=>{done=resolve;oldSignal=o.signal})");
  const first=get("b-jam").onclick();
  get("menu").close(); get("menu").onclose();
  assert.ok(run("oldSignal.aborted"));
  run("fetch=oldFetch");
  await get("b-jam").onclick();
  run("done({ok:true,json:async()=>({ok:false,error:'Old'})})");
  await first;
  assert.equal(get("jam-found").children.length,2);
  data["/api/cmd"]={ok:false,added:["A"],error:"Full"};
  await get("jam-all").onclick();
  assert.match(get("jam-status").textContent,/Full/);
  assert.equal(get("jam-all").disabled,false);
  await get("jam-all").onclick();
  assert.deepEqual(posts.at(-1).urls,["B"]);
});

test("artwork cache reuses decoded covers by video, falls back on 404 and releases old blobs", async () => {
  const requests=[],revoked=[];
  let n=0;
  const context=vm.createContext({
    AbortController, setTimeout, clearTimeout,
    Image:class { naturalWidth=1280; async decode() {} },
    URL:{createObjectURL:()=>"blob:"+(++n), revokeObjectURL:url=>revoked.push(url)},
    async fetch(url) {
      requests.push(url);
      return {ok:!/\/missing0001\/(?:maxres|sddefault)/.test(url),blob:async()=>({type:"image/jpeg",size:8976})};
    }
  });
  const cache=vm.runInContext(readFileSync(join(__dirname,"../web/artwork.js"),"utf8")+"\nArtwork",context);
  const src="https://i.ytimg.com/vi/abcdefghijk/mqdefault.jpg";
  cache.warm({cover_preload:[src]});
  const hot=cache.get(src.replace("mqdefault","hqdefault"));
  await hot.done;
  assert.equal(hot.url,"blob:1");
  assert.deepEqual(requests,[src.replace("mqdefault","maxresdefault")]);
  await cache.get(src.replace("abcdefghijk","missing0001")).done;
  assert.match(requests.at(-2),/sddefault.jpg$/);
  assert.match(requests.at(-1),/hqdefault.jpg$/);
  cache.warm({}); // Playback ended. Every cover can now be evicted.
  for(let i=0;i<11;i++)await cache.get("https://example.test/cover"+i+".jpg").done;
  assert.deepEqual(revoked,["blob:1"]);
  await cache.get("https://i1.sndcdn.com/artworks-123-large.jpg").done;
  assert.match(requests.at(-1),/-t1080x1080\.jpg$/);
  await cache.get("https://i1.sndcdn.com/artworks-456-t1500x1500.jpg").done;
  assert.match(requests.at(-1),/-t1500x1500\.jpg$/);
});

test("turning off a widget releases its warm artwork even while audio keeps playing", async () => {
  const state={instance:1,widget:"cover",now:{eid:3,playing:true,title:"Song"},cover_preload:["next"]};
  const warm=[];
  const {tick}=await page("widget",{"/api/state":state},{Artwork:{warm:s=>warm.push(s.cover_preload || [])}});
  state.widget="off";
  await tick(); await tick();
  state.widget="cover";
  await tick();
  assert.deepEqual(warm.map(v=>Array.from(v)),[["next"],[],["next"]]);
});

test("playlist browsing preserves playback artwork and releases cold images without refetching", async () => {
  const requests=[], revoked=[];
  let blobs=0, finish;
  const slow=new Promise(resolve=>finish=resolve);
  const context=vm.createContext({
    AbortController, setTimeout, clearTimeout,
    Image:class { naturalWidth=1280; async decode() { this.decoded=true; } },
    URL:{createObjectURL:()=>"blob:"+(++blobs), revokeObjectURL:url=>revoked.push(url)},
    async fetch(url) {
      requests.push(url);
      return {ok:true, blob:async()=>{
        if (url.endsWith("slow")) await slow;
        return {type:"image/jpeg",size:8976};
      }};
    }
  });
  const cache=vm.runInContext(readFileSync(join(__dirname,"../web/artwork.js"),"utf8")+"\nArtwork",context);
  const src=i=>"https://example.test/"+i;
  const state={now:{thumbnail:src(0)},cover_preload:[1,2,3,4,5].map(src)};
  cache.warm(state);
  const hot=[0,1,2,3,4,5].map(i=>cache.get(src(i)));
  await Promise.all(hot.map(entry=>entry.done));
  const pending=cache.get(src("slow"));
  const tiles=[];
  for(let i=6;i<30;i++) {
    const tile=cache.get(src(i));
    await tile.done;
    tiles.push(tile);
  }
  finish();
  await pending.done;
  assert.equal(blobs,30); // No decode of the evicted late response.
  assert.equal(revoked.length,18);
  cache.warm(state);
  assert.ok(hot.every((entry,i)=>entry.image && !revoked.includes(entry.url) && cache.get(src(i))===entry));
  assert.ok(tiles.every(entry=>!entry.image));
  const restored=cache.get(src(29));
  await restored.done;
  assert.equal(restored.image.src,"blob:30");
  assert.equal(restored.image.decoded,true);
  assert.equal(requests.length,31);
  // A new priority track must not displace the five covers still in the new lookahead.
  for(let i=24;i<30;i++) cache.get(src(i));
  cache.warm({now:{thumbnail:src(30)},cover_preload:[0,1,2,3,4].map(src)});
  await cache.get(src(30)).done;
  assert.equal(requests.length,32);
  cache.warm({});
  assert.ok(hot.every(entry=>!entry.image));
});

test("palette interpolates from the visible color across interrupted transitions and respects the switch", async () => {
  let frame;
  const {run,get}=await page("widget",{"/api/state":{instance:1,widget:"cover"}},{
    performance:{now:()=>0},requestAnimationFrame:cb=>{frame=cb;return 1},cancelAnimationFrame:()=>{frame=null}
  });
  const tint=()=>run("document.documentElement.style['--tint']");
  run("setTint([255,0,0],[255,0,0]);setTint([0,0,255],[0,0,255],.75,true)");
  assert.equal(tint(),"rgb(255,0,0)");
  frame(390);
  assert.equal(tint(),"rgb(180,0,180)");
  run("setTint([0,255,0],[0,255,0],.75,true)");
  frame(0);assert.equal(tint(),"rgb(180,0,180)");
  frame(780);assert.equal(tint(),"rgb(0,255,0)");
  get("island").classList.remove("cover-motion");
  run("setTint([255,0,0],[255,0,0],.75,true)");
  assert.equal(tint(),"rgb(255,0,0)");
  assert.equal(frame,null);
});

test("late artwork updates the dock without rewinding playback time", async () => {
  let ready, now=100;
  const entry={done:new Promise(resolve=>ready=resolve),preview:""};
  const state={instance:1,rev:0,queue:[],notices:[],now:{eid:1,playing:true,title:"One",elapsed:8,thumbnail:"one"}};
  const {get,run}=await page("panel",{"/api/state":state},{
    Artwork:{get:()=>entry,warm(){}},performance:{now:()=>now}
  });
  const start=run("at");
  now+=750;
  entry.url="blob:one";
  ready();
  await new Promise(resolve=>setImmediate(resolve));
  assert.equal(get("np-cover").src,"blob:one");
  assert.equal(run("at"),start);
});

test("Twitch refresh repair keeps the secret out of settings and clears the field", async () => {
  const twitch={client_id:"client",login:"",busy:false,rewards:[],secret_required:true,client_issue:"Twitch требует Client Secret"};
  const state={instance:4,rev:0,queue:[],notices:[],twitch};
  const {get,posts,run}=await page("panel",{"/api/state":state,"/api/twitch":twitch,"/api/cmd":{ok:true}});
  await run("loadTwitch()");
  assert.match(get("tw-who").textContent,/Client Secret/);
  assert.equal(get("tw-login").disabled,false);
  assert.ok(!get("tw-secret-settings").classList.contains("hidden"));
  get("tw-secret").value="local-only";
  await run("loadTwitch()");
  assert.equal(get("tw-secret").value,"local-only");
  await get("tw-login").onclick();
  assert.equal(get("tw-secret").value,"");
  assert.deepEqual(posts,[{cmd:"tw_login",instance:4,client_id:"client",client_secret:"local-only"}]);
  twitch.secret_required=false;
  twitch.client_issue=null;
  await run("loadTwitch()");
  assert.ok(get("tw-secret-settings").classList.contains("hidden"));
  await get("tw-login").onclick();
  assert.deepEqual(posts[1],{cmd:"tw_login",instance:4,client_id:"client"});
});

test("an ineligible channel offers a local order and an explicit retry", async () => {
  const twitch={login:"channel",online:false,points_unavailable:true,rewards:[]};
  const state={instance:4,rev:0,queue:[],notices:[],twitch};
  const {get,posts,run}=await page("panel",{"/api/state":state,"/api/twitch":twitch,"/api/cmd":{ok:true}});
  await run("loadTwitch()");
  assert.match(get("tw-who").textContent,/Баллы канала недоступны/);
  assert.ok(get("tw-form").classList.contains("hidden"));
  assert.ok(!get("tw-test").classList.contains("hidden"));
  assert.equal(posts.length,0);
  get("tw-test-query").value="  artist song  ";
  await get("tw-test-send").onclick();
  assert.deepEqual(posts[0],{cmd:"test_order",instance:4,text:"artist song"});
  assert.equal(get("tw-test-query").value,"");
  await get("tw-recheck").onclick();
  assert.deepEqual(posts[1],{cmd:"tw_retry_points",instance:4});
  twitch.points_unavailable=false;
  twitch.online=true;
  await run("loadTwitch()");
  assert.ok(get("tw-test").classList.contains("hidden"));
  assert.ok(!get("tw-form").classList.contains("hidden"));
});

test("a kick and a treble attack move opposite highlights over steady loud audio", async () => {
  const {run,get}=await page("widget",{"/api/state":{music_glow:true,instance:1,widget:"mini",now:{eid:1,playing:true,title:"A"}}});
  const draw=run("drawLevels"), halo=get("halo").style;
  let t=0;
  const sample=(bass,high)=>draw([bass,-23,-24,high,-31,-8,-8],t+=17);
  for(let i=0;i<80;i++)sample(-19,-29);
  const x=key=>parseFloat(halo.getPropertyValue(key));
  const l=x("--lx"), r=x("--rx"), dim=+halo.opacity;
  sample(-10,-29);
  assert.ok(+halo.opacity < dim+.003 && x("--lx")>l+.8 && Math.abs(x("--rx")-r)<.2);
  sample(-19,-19);
  assert.ok(x("--rx")<r-.5);
  for(let i=0;i<8;i++)sample(-19,-29);
  assert.ok(dim>.38 && dim<.5);
  assert.ok(+halo.opacity > dim+.014 && +halo.opacity < dim+.032);
  for(let i=0;i<90;i++)sample(-19,-29);
  assert.ok(Math.abs(+halo.opacity-dim)<.007);
});

test("the dock marks a delayed selection without hiding or replacing the playing song", async () => {
  const song={eid:2,title:"Second",kind:"manual",artist:"B"};
  const playlist={title:"Third",artist:"C",url:"https://example.test/3"};
  const state={instance:1,rev:0,queue:[],personal_queue:[song],active:"abc",upcoming:[playlist],notices:[],
    now:{eid:1,playing:true,title:"First",artist:"A",elapsed:6,duration:50}};
  const {get,tick}=await page("panel",{"/api/state":state});
  state.pending=song;
  await tick();
  const row=get("personal-queue").children[0];
  assert.ok(row.classList.contains("switching"));
  assert.equal(get("np-title").textContent,"First");
  assert.match(get("state").textContent,/Включаю.*Second/);
  assert.match(get("mini-artist").textContent,/Second/);
  assert.ok(!get("np-bar").classList.contains("loading"));
  state.pending={...playlist,eid:3,playlist_id:"abc"};
  await tick();
  assert.ok(!row.classList.contains("switching"));
  assert.ok(get("upcoming").children[0].classList.contains("switching"));
  assert.match(get("state").textContent,/Third/);
  state.pending=null;
  await tick();
  assert.equal(get("state").textContent,"Сейчас играет");
  assert.equal(get("mini-artist").textContent,"A");
  assert.ok(!get("upcoming").children[0].classList.contains("switching"));
});

test("music light is opt-in even on a legacy snapshot",async()=>{
  const {get,run}=await page("widget",{"/api/state":{instance:1,widget:"mini",now:{eid:2,playing:true,title:"A"}}});
  for(let i=0;i<30;i++)run("drawLevels([-10,-19,-22,-20,-26,-8,-9],"+(i*17)+")");
  assert.equal(+get("halo").style.opacity,0);
  assert.ok(!get("island").classList.contains("music-glow"));
});

test("seeking into loud music learns the new spectrum without a six-bar flash", async () => {
  const state={instance:1,widget:"mini",now:{eid:3,session:1,title:"A",playing:true}};
  const {run,tick}=await page("widget",{"/api/state":state});
  const bars=run("bars[0]"), draw=run("drawLevels");
  let time=0;
  for (const step of [17,33,66]) {
    draw([-42,-48,-44,-47,-54],time+=step);
    state.now.session++;
    await tick();
    for(const level of [-60,-44,-27,...Array(18).fill(-14)]) {
      draw([level,level-4,level-12,level-16,level-25],time+=step);
      const h=Array.from(bars,b=>parseFloat(b.style.height));
      assert.ok(Math.max(...h)<77, h.join(","));
    }
    assert.ok(parseFloat(bars[2].style.height)>43);
  }
});

test("loud peaks brighten the accented bar and decay before the next beat",async()=>{
  const {run,get}=await page("widget",{"/api/state":{instance:1,widget:"mini",music_glow:false,
    now:{eid:2,session:1,title:"A",playing:true}}});
  const draw=run("drawLevels"), bars=run("bars");
  let t=0;
  function bass(db) {
    draw([db,-24,-23,-28,-29,-14,-13],t+=17);
    const height=Array.from(bars[0],b=>parseFloat(b.style.height));
    const shine=bars.map(group=>Array.from(group,b=>+b.style.getPropertyValue("--shine")));
    assert.deepEqual(shine[0],shine[1]);
    assert.equal(+get("halo").style.opacity,0);
    return {h:height[2],brightness:shine[0][2],edge:shine[0][0]};
  }
  for(let i=0;i<80;i++)bass(-19);
  const rest=bass(-19);
  const hit=Array.from({length:15},(_,i)=>bass(i<3?-5:-19));
  const top=hit.reduce((a,b)=>a.h>b.h?a:b);
  assert.ok(top.h>rest.h+24 && top.brightness>rest.brightness+.15);
  assert.ok(top.brightness>top.edge+.25);
  const i=hit.indexOf(top);
  assert.ok(hit[i+1].h>rest.h+10);
  assert.ok(hit[i+4].h<rest.h+(top.h-rest.h)*.5);
  draw([],t+=17);
  assert.ok(bars.every(group=>group.every(bar=>bar.style.getPropertyValue("--shine")==="")));
});

test("canvas setup saves only the changed preference and clears a pasted OBS password",async()=>{
  const state={instance:7,widget:"mini",queue:[],notices:[],obs_canvas:false};
  const prefs={ok:true,instance:7,devices:[],music_sites:[],obs_port:4455};
  const {get,posts,run}=await page("panel",{"/api/state":state,"/api/settings":prefs});
  await run("loadSettings()");
  const box=get("s-obs-canvas"), port=get("s-obs-port"), secret=get("s-obs-password");
  assert.ok(get("obs-link").classList.contains("hidden"));
  assert.equal(port.value,"4455");
  box.checked=true;
  await box.onchange();
  assert.ok(!get("obs-setup").open);
  assert.deepEqual(posts.at(-1),{instance:7,obs_canvas:true});
  port.value="65536";
  await port.onchange();
  assert.equal(posts.length,1);
  port.value="4456";
  await port.onchange();
  assert.deepEqual(posts.at(-1),{instance:7,obs_port:4456});
  secret.value="test-key";
  secret.oninput({inputType:"insertFromPaste"});
  await run("drainEdits()");
  assert.equal(secret.value,"");
  assert.deepEqual(posts.at(-1),{instance:7,obs_password:"test-key"});
  run("obsStatus('ready')");
  assert.equal(get("obs-setup").open,false);
  await get("obs-forget").onclick();
  assert.deepEqual(posts.at(-1),{instance:7,obs_password:""});
});

test("stop list and Twitch sheets leave the dock and settings scroll position in place", async () => {
  const {get,run,tick} = await page("panel",{
    "/api/state":{instance:1,rev:1,queue:[],notices:[],twitch:{login:"host"}},
    "/api/settings":{instance:1,devices:[],music_sites:[]},
    "/api/twitch":{login:"host",rewards:[]},
    "/api/library":{instance:1,rev:1,lists:[],blacklist:["first"]}
  });
  run("go('set')");
  const content=get("content"), sheet=get("pref-sheet");
  content.scrollTop=451;
  for (const name of ["tw","ban"]) {
    run("go('"+name+"')");
    await tick();
    assert.equal(run("tab"),"set");
    assert.equal(sheet.open,true);
    assert.equal(sheet.dataset.view,name);
    assert.equal(get("t-"+name).classList.contains("hidden"),false);
    get("sheet-back").onclick();
    sheet.onclose();
    assert.equal(sheet.open,false);
    assert.equal(content.scrollTop,451);
  }
  assert.equal(get("s-banned").textContent,"1");
});

test("donation settings autosave valid currency rows and allow a blank prefix without exposing keys", async()=>{
  const state={instance:8,rev:0,queue:[],notices:[]};
  const prefs={instance:8,music_sites:["youtube.com"],devices:[],donation_rules:{
    enabled:true,priority:true,mode:"link_or_command",command:"!трек",ranges:[{currency:"RUB",min:"100",max:"200"}]}};
  const data={"/api/state":state,"/api/settings":prefs,"/api/donations":{ok:true,instance:8,sources:{},query:"Song"}};
  const {get,run,posts}=await page("panel",data);
  await run("loadSettings()");
  data["/api/settings"]={ok:true};
  get("open-donations").onclick();
  assert.equal(get("pref-sheet").dataset.view,"paid");
  assert.equal(get("paid-enable").checked,true);
  get("paid-command").value="";
  await get("paid-command").onchange();
  assert.equal(posts[0].donation_rules.command,"");
  assert.match(get("paid-hint").textContent,/любое непустое/);
  get("paid-mode").value="command";
  await get("paid-mode").onchange();
  assert.match(get("paid-error").textContent,/команду/);
  assert.equal(posts.length,1);
  get("paid-mode").value="link";
  await get("paid-mode").onchange();
  await get("currency-add").onclick();
  const usd=get("paid-ranges").lastChild.children;
  assert.equal(usd[0].value,"USD");
  usd[1].value="1,99";usd[1].oninput();await usd[1].onchange();
  assert.equal(posts.at(-1).donation_rules.ranges[1].min,"1.99");
  usd[2].value="1";usd[2].oninput();await usd[2].onchange();
  assert.match(get("paid-error").textContent,/границу/);
  usd[2].value="2";usd[2].oninput();await usd[2].onchange();
  get("test-tab").onclick();
  await get("try-paid").onclick();
  assert.equal(posts.at(-1).action,"preview");
  assert.match(get("sample-result").textContent,/Song/);
  get("feed-tab").onclick();
  run("providerFields.get('donatex').field.value='fake-key'");
  get("sheet-back").onclick();get("pref-sheet").onclose();
  assert.equal(run("providerFields.get('donatex').field.value"),"");
  assert.ok(!JSON.stringify(posts).includes("fake-key"));
});

test("donation checks explain the result and only an explicit test queues a validated track", async()=>{
  const state={instance:8,rev:0,queue:[],notices:[]};
  const data={"/api/state":state,"/api/settings":{instance:8,devices:[],music_sites:["youtube.com"],donation_rules:{
    enabled:false,priority:true,mode:"link_or_command",command:"!трек",ranges:[{currency:"RUB",min:"21",max:""}]}},
    "/api/donations":{ok:true,query:"Кино — Кукушка"},"/api/cmd":{ok:true}};
  const {get,run,posts}=await page("panel",data);
  await run("loadSettings()");
  get("open-donations").onclick();
  get("test-tab").onclick();
  const result=get("sample-result"), send=get("queue-paid");
  await get("try-paid").onclick();
  assert.equal(posts.length,1);
  assert.equal(posts[0].action,"preview");
  assert.match(result.textContent,/Кино — Кукушка/);
  assert.match(result.textContent,/не добавлен/);
  data["/api/donations"]={ok:false,error:"Сумма вне диапазона"};
  await send.onclick();
  assert.equal(posts.length,2);
  assert.match(result.textContent,/Сумма вне диапазона/);
  assert.ok(result.classList.contains("error"));
  data["/api/donations"]={ok:true,query:"Кино — Кукушка"};
  const request=send.onclick();
  assert.ok(send.disabled && get("try-paid").disabled);
  assert.ok(result.textContent.includes("Проверяю"));
  await send.onclick();
  await request;
  assert.deepEqual(posts.map(p=>p.action || p.cmd),["preview","preview","preview","test_order"]);
  assert.deepEqual(posts.at(-1),{cmd:"test_order",instance:8,text:"Кино — Кукушка"});
  assert.match(result.textContent,/очеред/);
  assert.ok(!result.classList.contains("error") && !send.disabled);
  data["/api/cmd"]={ok:false,error:"Слишком длинный трек"};
  await send.onclick();
  assert.match(result.textContent,/Слишком длинный трек/);
  assert.ok(result.classList.contains("error"));
  const stale=send.onclick();
  get("sample-text").oninput();
  await stale;
  assert.equal(posts.at(-1).action,"preview");
  assert.equal(result.textContent,"");
});

test("healthy OBS connections use header badges and recover their setup prompts when offline", async()=>{
  const {get,run}=await page("panel",{"/api/state":{instance:5,rev:0,queue:[],notices:[]}});
  const hidden=id=>get(id).classList.contains("hidden");
  run('updateBridge({bridge:{online:true,api:true,shader:true,glass:true,audio:true,receiving:true}})');
  for(const name of ["audio","widget"]){
    assert.ok(hidden(name+"-notice"));
    assert.ok(!hidden(name+"-ready"));
  }
  run('updateBridge({obs_status:"missing",bridge:{online:true,api:true,audio:true,receiving:false}})');
  for(const name of ["audio","widget"]){
    assert.ok(!hidden(name+"-notice"));
    assert.ok(hidden(name+"-ready"));
  }
  assert.equal(get("bridge-install").textContent,"Добавить виджет");
  assert.equal(get("bridge-audio").textContent,"Проверить");
});

test("donation storage failures and recovery are visible in both dock languages", async()=>{
  for (const lang of ["en","ru"]) {
    const source={saved:true,status:"online",unsaved:true};
    const feeds={instance:8,ok:true,receipts_ready:false,sources:{donatex:source}};
    const {run,get}=await page("panel",{
      "/api/state":{instance:8,lang,language:lang,rev:0,queue:[],notices:[]},
      "/api/settings":{instance:8,lang,language:lang,music_sites:[],devices:[]},
      "/api/donations":feeds
    });
    await run("loadSettings()");
    get("open-donations").onclick();get("feed-tab").onclick();
    await run("refreshFeeds()");
    const dx=run("providerFields.get('donatex')");
    const warning=get("feed-warning");
    assert.equal(run("tr(STATUS.interrupted)"),lang==="en"?"Interrupted":"прерван");
    assert.match(warning.textContent,/donation-receipts\.json/);
    assert.ok(!warning.classList.contains("hidden"));
    assert.equal(dx.status.textContent,lang==="en"?"Requests paused":"Приём приостановлен");
    assert.ok(!dx.status.classList.contains("online"));
    feeds.receipts_ready=true;
    feeds.history_blocked=true;
    await run("refreshFeeds()");
    assert.match(warning.textContent,lang==="en"?/history files/:/файлы истории/);
    feeds.history_blocked=false;
    await run("refreshFeeds()");
    assert.ok(warning.classList.contains("hidden"));
    assert.match(dx.result.textContent,lang==="en"?/retry saving/:/Повторю сохранение/);
    assert.ok(!dx.status.classList.contains("online"));
    source.unsaved=false;
    await run("refreshFeeds()");
    assert.ok(dx.status.classList.contains("online"));
    assert.equal(dx.result.textContent,"");
  }
});

test("DonatePay groups RU and EU with separate keys, Donatello accepts a widget link",async()=>{
  for (const lang of ["ru","en"]) {
    const sources={donatepay_ru:{status:"off",saved:false},donatepay_eu:{status:"off",saved:false},donatello:{status:"off",saved:false}};
    const {get,run,posts}=await page("panel",{
      "/api/state":{instance:5,lang,language:lang,rev:0,queue:[],notices:[]},
      "/api/settings":{instance:5,lang,language:lang,music_sites:[],devices:[]},
      "/api/donations":{instance:5,ok:true,sources}
    });
    await run("loadSettings()");
    get("open-donations").onclick();get("feed-tab").onclick();
    await run("refreshFeeds()");
    assert.equal(run("payGroup.children.length"),4);
    assert.equal(get("feed-list").children.filter(el=>el===run("payGroup")).length,1);
    for (const [provider,url] of [["donatepay_ru","https://donatepay.ru/page/api"],["donatepay_eu","https://donatepay.eu/page/api"],["donatello","https://donatello.to/panel/doc-api"]]) {
      const source=sources[provider], controls=run("providerFields.get('"+provider+"')");
      const {field,connect,status,result,disconnect,form}=controls;
      assert.equal(field.type,"password");
      assert.match(field.placeholder,lang==="en"?/API key/:/Ключ API/);
      assert.equal(run("providers.find(row=>row[0]==='"+provider+"')[4]"),url);
      const token=provider==="donatello"?"https://donatello.to/widget/abc/token/test-secret":"test-"+provider;
      field.value=" "+token+" ";
      await connect.onclick();
      assert.deepEqual(posts.at(-1),{instance:5,action:"connect",provider,token});
      assert.equal(field.value,"");
      source.saved=true;
      source.status="invalid_key";
      await run("refreshFeeds()");
      assert.ok(form.classList.contains("hidden"));
      assert.match(result.textContent,lang==="en"?/Access denied/:/отклонил доступ/);
      source.status="limited";
      await run("refreshFeeds()");
      assert.match(result.textContent,lang==="en"?/retry automatically/:/автоматически/);
      assert.ok(!status.classList.contains("online"));
      source.status="fallback";
      await run("refreshFeeds()");
      assert.match(result.textContent,lang==="en"?/trying to reconnect/:/подключиться заново/);
      if(provider==="donatello"){
        source.status="polling";
        await run("refreshFeeds()");
        assert.equal(status.textContent,lang==="en"?"API polling":"Проверка по API");
        assert.match(result.textContent,/WebSocket.*15/);
        assert.ok(!status.classList.contains("online"));
      }
      source.status="online";
      await run("refreshFeeds()");
      assert.ok(status.classList.contains("online"));
      if(provider==="donatello")assert.equal(status.textContent,"WebSocket");
      if(provider.startsWith("donatepay_"))assert.ok(run("payStatus.textContent").includes(provider.slice(-2).toUpperCase()));
      assert.equal(result.textContent,"");
      source.saved=false;
      source.status="off";
      await disconnect.onclick();
      assert.deepEqual(posts.at(-1),{instance:5,action:"disconnect",provider});
      assert.ok(!form.classList.contains("hidden"));
    }
  }
});

test("DonateX shows the player's own callback and keeps OAuth and personal keys separate", async()=>{
  const url="http://127.0.0.1:6166/donations/donatex";
  const {run,get,posts}=await page("panel",{
    "/api/state":{instance:8,rev:0,queue:[],notices:[]},
    "/api/settings":{instance:8,music_sites:[],devices:[],donation_rules:{
      enabled:false,priority:true,mode:"link",command:"",ranges:[{currency:"RUB",min:"1",max:""}]}},
    "/api/donations":{instance:8,ok:true,donatex_redirect:url,sources:{donatex:{status:"off",saved:false}}}
  });
  await run("loadSettings()");
  get("open-donations").onclick();get("feed-tab").onclick();
  await run("refreshFeeds()");
  const dx=run("providerFields.get('donatex')");
  assert.equal(dx.address.textContent,url);
  const tests=run("dxTests");
  assert.equal(tests.checked,false);
  tests.checked=true;
  await tests.onchange();
  assert.equal(posts.at(-1).donation_rules.donatex_tests,true);
  assert.equal(posts.at(-1).donation_rules.enabled,false);
  await run("refreshFeeds()");
  assert.equal(tests.checked,true);
  tests.checked=false;
  await tests.onchange();
  assert.equal(posts.at(-1).donation_rules.donatex_tests,false);
  assert.equal(dx.connect.textContent,"Войти в DonateX");
  dx.field.value="client-123";
  await dx.connect.onclick();
  assert.deepEqual(posts.at(-1),{instance:8,action:"oauth",provider:"donatex",client_id:"client-123"});
  assert.match(dx.result.textContent,/ID2051.+Оповещения и вебхуки/);
  assert.match(dx.result.textContent,/ID2052.+Client ID/);
  assert.equal(dx.field.value,"client-123");
  dx.alternate.onclick();
  assert.equal(dx.result.textContent,"");
  assert.equal(dx.field.value,"");
  dx.field.value="mock-personal-key";
  await dx.connect.onclick();
  assert.deepEqual(posts.at(-1),{instance:8,action:"connect",provider:"donatex",token:"mock-personal-key"});
  assert.equal(dx.field.value,"");
});

test("dedicated login callback clears the URL and sends only the correct provider's parameters",async()=>{
  const html=readFileSync(join(__dirname,"../web/donation-auth.html"),"utf8");
  const script=html.match(/<script>([\s\S]*?)<\/script>/)[1];
  for(const [pathname,expected] of [
    ["/donations/donatex",{provider:"donatex",action:"callback",state:"a",code:"one-time-code"}],
    ["/donations/auth",{provider:"donationalerts",action:"callback",state:"b",token:"access"}]
  ]){
    for (const lang of ["en","ru"]) {
      const sequence=[],status=element();
      await vm.runInNewContext(script,{
        document:{documentElement:{lang},querySelector:()=>status},URLSearchParams,
        location:{pathname,search:"?state=a&code=one-time-code",hash:"#access_token=access&state=b"},
        history:{replaceState:(state,title,path)=>sequence.push(path)},
        fetch:async(path,opts)=>{
          assert.equal(path,"/api/donations");
          sequence.push(JSON.parse(opts.body));
          return {json:async()=>({ok:true})};
        }
      });
      assert.deepEqual(sequence,[pathname,expected]);
      assert.match(status.textContent,lang==="en" ? /Access granted/ : /Доступ получен/);
    }
  }
});

test("stream selector confirms Bridge and leaves both Windows device selectors available",async()=>{
  const state={instance:5,widget:"mini",queue:[],notices:[],bridge:{installed:true,online:true,api:true}};
  const prefs={instance:5,device_self:"Phones",device_stream:"Speakers",devices:["Phones","Speakers"],music_sites:[]};
  const {get,run,posts}=await page("panel",{"/api/state":state,"/api/settings":prefs});
  await run("loadSettings()");
  const stream=get("s-dev-stream");
  assert.equal(stream.value,"Speakers");
  assert.equal(get("s-dev-self").value,"Phones");
  assert.ok(!get("s-dev-self").children.some(c=>c.value==="CP Player Bridge"));
  assert.ok(stream.children.some(c=>c.value==="CP Player Bridge"));
  stream.value="CP Player Bridge";
  await stream.onchange();
  assert.equal(stream.value,"Speakers");
  assert.equal(get("menu").open,true);
  assert.deepEqual(posts,[]);
  get("menu").close();
  stream.value="";
  await stream.onchange();
  assert.deepEqual(posts,[{instance:5,device_stream:""}]);
});

test("glass and OBS source setup wait for confirmation and recheck the player instance",async()=>{
  const state={instance:7,widget:"mini",widget_theme:"ticket",queue:[],notices:[]};
  const prefs={ok:true,instance:7,devices:[],music_sites:[],widget_theme:"ticket"};
  const {get,posts,run,tick}=await page("panel",{"/api/state":state,"/api/settings":prefs,"/api/cmd":{ok:true}});
  await run("loadSettings()");
  const select=get("s-widget-theme"), items=get("menu-items");
  select.value="glass";
  await select.onchange();
  assert.equal(select.value,"ticket");
  assert.equal(items.children[2].textContent,"Установить Bridge");
  assert.deepEqual(posts,[]);
  await items.children[2].onclick();
  assert.deepEqual(posts.at(-1),{cmd:"bridge_install",instance:7,confirmed:true,canvas:false});
  get("menu").close();
  state.bridge={installed:true,online:true,api:true};
  state.obs_status="missing";
  await tick();
  get("bridge-install").onclick();
  assert.equal(items.children[2].textContent,"Добавить в OBS");
  await items.children[2].onclick();
  assert.equal(posts.at(-1).cmd,"bridge_widget");
  get("menu").close();
  get("bridge-audio").onclick();
  assert.match(items.children[1].textContent,/дублироваться/);
  assert.equal(posts.length,2);
  await items.children[2].onclick();
  assert.equal(posts.at(-1).cmd,"bridge_audio");
  get("menu").close();
  get("bridge-audio").onclick();
  const old=items.children[2];
  await run("S={...S,instance:8}");
  await old.onclick();
  assert.equal(posts.length,3);
});

test("a widget detected during setup cancels a stale add prompt and never reports a duplicate as failure",async()=>{
  const state={instance:7,widget:"mini",widget_theme:"island",queue:[],notices:[],
    obs_status:"missing",bridge:{installed:true,online:true,api:true,shader:true,glass:false}};
  const {get,posts,tick}=await page("panel",{"/api/state":state,"/api/cmd":{ok:true,existing:true}});
  get("bridge-install").onclick();
  assert.ok(get("menu").open);
  state.obs_status="ready";
  state.bridge.glass=true;
  await tick();
  assert.equal(get("menu").open,false);
  assert.deepEqual(posts,[]);
  state.obs_status="missing";
  state.bridge.glass=false;
  await tick();
  get("bridge-install").onclick();
  // The scene can change between the click and the next state event.
  state.obs_status="ready";
  state.bridge.glass=true;
  await get("menu-items").children[2].onclick();
  assert.equal(get("menu-title").textContent,"Виджет найден");
  assert.match(get("menu-items").children[0].textContent,/Положение виджета сохранено/);
  assert.equal(posts.length,1);
});

test("mist is independent of Bridge and keeps the existing clip when switching island finishes",async()=>{
  const state={instance:7,widget:"clip",widget_theme:"mist",music_glow:true,
    now:{eid:3,session:1,elapsed:12,clip:true,playing:true,title:"Song",duration:95}};
  const {get,tick}=await page("widget",{"/api/state":state});
  const island=get("island"),src=get("video").src;
  assert.ok(src);
  for(const name of ["mist","glass","mist","island"]){
    state.widget_theme=name;
    state.glass_active=true;
    state.now.elapsed+=1;
    await tick();
    assert.equal(get("video").src,src);
    assert.equal(island.classList.contains("mist"),name==="mist");
    assert.equal(island.classList.contains("glass"),name==="glass");
    assert.equal(island.dataset.state,"clip");
  }
});

test("glass falls back until the native filter renders",async()=>{
  const state={instance:7,widget:"mini",widget_theme:"glass",now:{eid:3,playing:true,title:"Song",duration:95}};
  const {get,tick}=await page("widget",{"/api/state":state});
  for (const active of [false,true,false]) {
    state.glass_active=active;
    await tick();
    assert.equal(get("island").classList.contains("glass"),active);
  }
});

test("widget applies canvas anchor to the visible area and resets when OBS disconnects", async()=>{
  const state={instance:1,widget:"mini",now:{eid:3,playing:true,title:"Song",duration:95},
    canvas:{1:{x:[0,1,0],y:[0,1,1]},2:{x:[0,1,1],y:[0,1,0]}}};
  for (const scale of [1,2]) {
    const {get,tick}=await page("widget",{"/api/state":state},{innerWidth:500*scale,innerHeight:440*scale,
      location:{search:"?scale="+scale},URLSearchParams});
    const v=get("viewport");
    assert.equal(v.style["--ax"],scale===1?"0%":"100%");
    assert.equal(v.style["--ay"],scale===1?"100%":"0%");
    assert.equal(v.style.width,"500px");
    const canvas=state.canvas;
    state.canvas=null;
    await tick();
    assert.equal(v.style,undefined);
    state.canvas=canvas;
  }
});

test("the dock gallery previews all nine designs without saving on hover or changing mode", async () => {
  const state = {instance:17,rev:0,queue:[],notices:[],widget:"off",widget_theme:"island"};
  const data = {"/api/state":state,"/api/settings":{ok:true}};
  const mounted = [];
  const WidgetThemes = {mount(host) {
    return {select(name){if (host.id!=="theme-preview") mounted.push(name);}, render(){}, progress(){}, art(){}, sound(){}};
  }};
  const {get,posts,run,tick} = await page("panel",data,{WidgetThemes});
  const select = get("s-widget-theme"), gallery = get("widget-gallery");
  const source = readFileSync(join(__dirname,"../web/panel.html"),"utf8");
  const options = source.split('id="s-widget-theme">')[1].split("</select>")[0];
  select.options = Array.from(options.matchAll(/<option value="(\w+)">([^<]+)<\/option>/g),
    ([,value,textContent])=>({value,textContent}));
  get("preview").onclick();
  assert.equal(gallery.parentElement,get("studio-pages"));
  assert.equal(run("galleryButton"),get("designs"));
  assert.equal(get("designs")["aria-expanded"],"true");
  assert.equal(gallery.children.length,9);
  const family = ["island","mist","glass"];
  assert.deepEqual(select.options.slice(0,3).map(option=>option.value),family);
  assert.deepEqual(gallery.children.slice(0,3).map(tile=>tile.dataset.design),family);
  const [,mist,glass] = gallery.children;
  const xp = gallery.children.find(tile=>tile.dataset.design==="xp");
  assert.equal(mist["aria-label"],"Дымка");
  assert.equal(xp["aria-label"],"Windows XP");
  assert.ok(!mist.classList.contains("locked") && !xp.classList.contains("locked"));
  assert.ok(glass.classList.contains("locked"));
  glass.onclick();
  assert.ok(get("menu").open);
  assert.equal(get("menu-title").textContent,"Жидкое стекло");
  assert.match(get("menu-items").children[1].textContent,/закрыть OBS/);
  assert.deepEqual(posts,[]);
  get("menu").close();
  assert.deepEqual(mounted,["panorama","poster","orbit","ticket","cassette","xp"]);
  const orbit=gallery.children.find(tile=>tile.dataset.design==="orbit");
  assert.equal(orbit["aria-label"],"Орбита");
  assert.equal(gallery.firstChild["aria-pressed"],"true");
  orbit.onpointermove({pointerType:"mouse",clientX:0,clientY:10});
  assert.ok(parseFloat(orbit.style["--rx"])<0 && parseFloat(orbit.style["--ry"])<0);
  orbit.onpointermove({pointerType:"mouse",clientX:99,clientY:1});
  assert.ok(parseFloat(orbit.style["--rx"])>0 && parseFloat(orbit.style["--ry"])>0);
  orbit.onpointerleave();
  orbit.onpointermove({pointerType:"touch",clientX:50,clientY:3});
  assert.ok(!orbit.classList.contains("inspecting"));
  get("designs").onclick();
  assert.equal(get("designs")["aria-expanded"],"false");
  assert.deepEqual(posts,[]);
  get("preview").onclick();
  await orbit.onclick();
  assert.deepEqual(posts,[{instance:17,widget_theme:"orbit"}]);
  assert.ok(gallery.classList.contains("hidden"));
  assert.equal(select.value,"orbit");
  state.widget_theme="orbit";
  await tick();
  get("s-designs").onclick();
  assert.equal(gallery.parentElement,get("set-pages"));
  assert.equal(orbit["aria-pressed"],"true");
  await orbit.onclick();
  assert.equal(posts.length,1);
  assert.equal(mounted.length,6);
  for (const [tile,theme] of [[mist,"mist"],[xp,"xp"]]) {
    get("designs").onclick();
    await tile.onclick();
    assert.deepEqual(posts.at(-1),{instance:17,widget_theme:theme});
    assert.equal(select.value,theme);
    assert.ok(!get("menu").open);
  }
  state.bridge={installed:true,online:true,api:true,glass:true};
  await tick();
  get("designs").onclick();
  await glass.onclick();
  assert.deepEqual(posts.at(-1),{instance:17,widget_theme:"glass"});
  get("designs").onclick();
  data["/api/state"]={...state,instance:18};
  await tick();
  assert.ok(gallery.classList.contains("hidden"));
  assert.equal(run("galleryButton"),null);
});

test("a failed design change keeps the active choice and retries only the theme", async () => {
  const state = {instance:11,rev:0,queue:[],notices:[],widget:"clip",widget_theme:"panorama"};
  const data = {"/api/state":state,"/api/settings":{ok:false,error:"Диск заполнен"}};
  const {get,posts,run} = await page("panel",data);
  get("s-widget-theme").options=[{value:"island",textContent:"Островок"}];
  get("designs").onclick();
  await get("widget-gallery").firstChild.onclick();
  assert.equal(get("s-widget-theme").value,"panorama");
  assert.equal(get("s-status").textContent,"Диск заполнен");
  data["/api/settings"]={ok:true};
  await get("s-status-retry").onclick();
  assert.equal(get("s-widget-theme").value,"island");
  assert.equal(run("edits.size"),0);
  assert.deepEqual(posts,Array(2).fill({instance:11,widget_theme:"island"}));
});

test("fixed modes ignore the auto timer and only Clip plays a still video", async () => {
  const state = {instance:1,widget:"cover",expand:0,
    now:{eid:3,session:11,clip:true,playing:true,elapsed:90,title:"A"}};
  const {get,run,tick} = await page("widget", {"/api/state":state});
  for (const [mode,layout] of [["cover","expanded"],["mini","compact"],["clip","clip"]]) {
    state.widget = mode;
    await tick();
    run("progress()");
    assert.equal(get("island").dataset.state,layout);
    assert.equal(!!get("video").src,mode==="clip");
    assert.equal(run("probe"),null);
  }
  state.now.clip = false;
  await tick();
  assert.equal(get("island").dataset.state,"expanded");
  assert.ok(!get("video").src);
});

test("Auto ignores noise, a logo, a flash and an isolated cut, then closes the still stream", async () => {
  let ms = 0;
  const state = {instance:1,widget:"auto",expand:3,
    now:{eid:3,session:11,clip:true,playing:true,elapsed:0,title:"A"}};
  const {get,run,tick} = await page("widget", {"/api/state":state}, {performance:{now:()=>ms}});
  const video=get("video");
  video.readyState=2;
  run("document.createElement = () => ({getContext:()=>({drawImage(){},getImageData(){return {data:V.pixels}}})})");
  const sample = (i,value,logo=0) => {
    video.pixels = new Uint8Array(32*18*4).fill(value);
    video.pixels.fill(255,0,logo*4);
    video.currentTime = i*.5;
    ms = i*500;
    run("progress()");
    return get("island").dataset.state;
  };
  for (let i=0;i<=16;i++) {
    assert.equal(sample(i,i===3 ? 230 : 40+i%5,(i>=10 ? 200 : 0)+(i%2 ? 18 : 0)), i<6 ? "expanded" : "compact");
  }
  assert.ok(!video.src);
  await tick();
  assert.ok(!video.src);
  state.widget="clip";
  await tick();
  assert.ok(video.src);
  assert.equal(get("island").dataset.state,"clip");
});

test("Auto keeps confirmed motion during seeks and handles stalls, orders and missing video", async () => {
  let ms=0;
  const state={instance:1,widget:"auto",expand:1,
    now:{eid:1,session:1,clip:true,playing:true,elapsed:0,title:"A"}};
  const {get,run,tick}=await page("widget",{"/api/state":state},{performance:{now:()=>ms}});
  const video=get("video"),form=()=>get("island").dataset.state;
  video.readyState=2;
  run(`const create=document.createElement;
    document.createElement=tag=>tag==="canvas"
      ? {getContext:()=>({drawImage(){},getImageData(){return {data:V.pixels}}})} : create(tag)`);
  const src=video.src;
  for(let i=0;i<5;i++){
    ms=i*500;
    video.currentTime=i*.5;
    video.pixels=new Uint8Array(32*18*4).fill(210,0,(i%2 ? 220 : 330)*4);
    run("progress()");
    assert.equal(form(),i<2?"expanded":i<3?"compact":"clip");
    assert.equal(video.src,src);
  }
  run('receive({seq:1,id:2,user:"alex",status:"received",title:"A"})');
  assert.equal(form(),"notice");
  run("clearNotices();render()");
  assert.equal(form(),"clip");
  // A seek may include a non-playing snapshot, or skip straight to a new session.
  state.now.playing=false;
  await tick();
  assert.equal(form(),"clip");
  state.now.playing=true;
  state.now.session++;
  state.now.elapsed=28;
  await tick();
  assert.equal(form(),"clip");
  assert.match(video.src,/t=28/);
  state.now.session++;
  state.now.elapsed=31;
  await tick();
  assert.equal(form(),"clip");
  assert.match(video.src,/t=31/);
  state.paused=true;
  state.now.playing=false;
  await tick();
  assert.equal(form(),"compact");
  assert.ok(!video.src);
  state.paused=false;
  state.now.playing=true;
  state.now.session++;
  state.now.elapsed=42;
  await tick();
  assert.match(video.src,/t=42/);
  assert.equal(form(),"clip");
  state.now.eid++;
  state.now.session++;
  await tick();
  assert.equal(form(),"expanded");
  video.readyState=0;
  ms+=8100;
  run("progress()");
  await tick();
  assert.ok(!video.src);
  state.now.eid++;
  state.now.clip=false;
  await tick();
  assert.equal(form(),"expanded");
  state.expand=0;
  await tick();
  assert.equal(form(),"compact");
  state.expand=1;
  await tick();
  assert.equal(form(),"expanded");
  ms+=1200;
  run("progress()");
  assert.equal(form(),"compact");
  assert.ok(!video.src);
});

test("video recovery respects the buffered range containing the current frame", async () => {
  for (const widget of ["auto","clip"]) {
    let ms=0;
    const state={instance:1,widget,expand:8,
      now:{eid:3,session:11,clip:true,playing:true,elapsed:104.66,title:"A"}};
    const {get,run}=await page("widget",{"/api/state":state},{performance:{now:()=>ms}});
    const v=get("video"), src=v.src;
    let ahead=.23;
    Object.assign(v,{currentTime:8.9,readyState:2,playbackRate:1,
      buffered:{length:2,start:i=>i ? 16 : 0,end:i=>i ? 22 : v.currentTime+ahead}});
    ms=9740;
    run("syncClip()");
    assert.equal(v.playbackRate,1,"waiting for the next fragment");
    v.readyState=3;
    v.onplaying();
    assert.equal(v.playbackRate,1,"do not immediately exhaust the first partial fragment");
    ahead=.9;
    run("syncClip()");
    assert.ok(v.playbackRate>1 && v.playbackRate<=1.5);
    v.onwaiting();
    assert.equal(v.playbackRate,1);
    ahead=2.4;
    v.readyState=4;
    v.onplaying();
    assert.ok(v.playbackRate>1 && v.playbackRate<=2);
    for (let i=0;i<8;i++) {
      ms+=250; v.currentTime+=v.playbackRate*.25;
      run("syncClip()");
    }
    assert.ok(Math.abs(ms/1000-v.currentTime)<.035);
    assert.equal(v.playbackRate,1);
    assert.equal(v.src,src);
  }
});

test("a non-seekable clip follows the audio clock across stalls and seeks without reloading", async () => {
  let ms=0;
  const state={instance:1,widget:"clip",expand:8,
    now:{eid:3,session:11,clip:true,playing:true,elapsed:14.738,title:"A"}};
  const {get,run,tick}=await page("widget",{"/api/state":state},{performance:{now:()=>ms}});
  const v=get("video"), src=v.src;
  assert.match(src,/t=14\.738$/);
  Object.assign(v,{currentTime:0,readyState:4,playbackRate:1,
    buffered:{length:1,start:()=>0,end:()=>5}});
  ms=910;
  v.onplaying();
  assert.ok(v.playbackRate>1 && v.playbackRate<=2);
  for(let i=0;i<5;i++){
    ms+=250; v.currentTime+=v.playbackRate*.25;
    run("progress()");
  }
  assert.ok(Math.abs(ms/1000-v.currentTime)<.035);
  assert.equal(v.playbackRate,1);
  assert.equal(v.src,src);
  v.currentTime+=.08;
  run("progress()");
  assert.ok(v.playbackRate<1 && v.playbackRate>.6);
  state.now.session++;
  state.now.elapsed=5.45;
  await tick();
  assert.equal(v.playbackRate,1);
  assert.match(v.src,/t=5\.450$/);
  state.now.playing=false;
  await tick();
  v.onplaying();
  assert.ok(!v.src);
  assert.equal(v.playbackRate,1);
});

test("repeated 51 ms bass reversals settle without flattening the other bands",async()=>{
  const {run}=await page("widget",{"/api/state":{instance:1,widget:"mini"}});
  const meter=run("new MusicMeter()");
  const trace=Array.from({length:120},(_,i)=>
    meter.sample([i%6<3?-33:-7,-24,-23,-28,-29],i*17).wave);
  const last=trace.slice(-36), bass=last.map(w=>w[2]);
  assert.ok(Math.max(...bass)-Math.min(...bass)<.12);
  assert.ok(last.every(w=>Math.max(...w)-Math.min(...w)>.25));
  for(let i=120;i<140;i++)meter.sample(Array(5).fill(-100),i*17);
  assert.ok(meter.bars.every(bar=>bar.value<.01));
});

test("island keeps requesters separate from long artist names in playback and notices",async()=>{
  const artist="Очень длинное название группы ".repeat(5), user="Тест <3";
  const state={instance:1,widget:"cover",now:{eid:3,session:11,kind:"order",artist,user,
    playing:true,elapsed:0,title:"Song"}};
  const {get,run,tick}=await page("widget",{"/api/state":state});
  const credit=id=>get(id).firstChild.children.map(x=>x.textContent);
  assert.deepEqual(credit("sub"),[artist,"заказал",user]);
  run("notice")({id:42,status:"accepted",title:"Song",artist,user});
  assert.deepEqual(credit("n-sub"),[artist,"заказал",user]);
  state.now.artist="";
  await tick();
  assert.deepEqual(credit("sub"),["заказал",user]);
});

test("poster receives both cover slots even on queue-only updates during a notice",async()=>{
  const state={instance:1,widget_theme:"poster",widget:"cover",poster_cards:[
    {thumbnail:"one.jpg",request:false},{thumbnail:"two.jpg",request:false}],
    now:{eid:11,session:11,playing:true,title:"Current",duration:20,elapsed:1}};
  const frames=[];
  const WidgetThemes={mount(){return {
    select:()=>true,tint(){},art(){},progress(){},sound(){},
    render(view,n,playing,notice,fx,cards){frames.push({view,cards});}
  }}};
  const {run,tick}=await page("widget",{"/api/state":state},{WidgetThemes});
  assert.deepEqual(frames.at(-1),{view:"expanded",cards:state.poster_cards});
  run('receive({seq:1,id:2,user:"alex",status:"accepted",title:"A"})');
  state.poster_cards=[{thumbnail:"request.jpg",request:true},state.poster_cards[0]];
  await tick();
  assert.deepEqual(frames.at(-1),{view:"notice",cards:state.poster_cards});
  run("clearNotices();render()");
  assert.deepEqual(frames.at(-1),{view:"expanded",cards:state.poster_cards});
});

test("island retains the cover through loading and only animates a new song once visible",async()=>{
  const state={instance:1,widget:"cover",now:{eid:1,playing:true,title:"A",elapsed:1}};
  const {get,run,tick}=await page("widget",{"/api/state":state});
  const island=get("island");
  state.now={eid:2,playing:false,title:"B",elapsed:0};
  await tick();
  assert.equal(island.dataset.state,"expanded");
  run('receive({seq:1,id:2,user:"alex",status:"accepted",title:"B"})');
  state.now.playing=true;
  await tick();
  assert.ok(island.classList.contains("arrival"));
  assert.ok(!island.classList.contains("turn"));
  run("clearNotices();render()");
  assert.ok(island.classList.contains("turn"));
  island.classList.remove("turn");
  state.now.session=3;
  await tick();
  assert.ok(!island.classList.contains("turn"));
  state.cover_transition=false;
  state.now.eid++;
  await tick();
  assert.ok(!island.classList.contains("turn"));
});

test("stop list shows track titles, looks up missing names only on open and keeps the deletion key",async()=>{
  const entry="https://youtu.be/jirQpN2wr9A?si=123", known="https://soundcloud.com/artist/track";
  const data={"/api/state":{instance:5,rev:1,queue:[],notices:[]},
    "/api/library":{instance:5,rev:1,lists:[],blacklist:["слово*",known,entry],blacklist_titles:{[known]:"Known"}},
    "/api/cmd":{ok:true,title:"<Зомби апокалипсис>"}};
  const {get,posts,run}=await page("panel",data);
  const rows=get("bl-list"), label=i=>rows.children[i].children[1].firstChild;
  assert.equal(posts.length,0);
  assert.equal(label(0).textContent,"Видео YouTube · jirQpN2wr9A");
  run('openSheet("ban")');
  await new Promise(resolve=>setImmediate(resolve));
  assert.deepEqual(posts,[{cmd:"bl_title",entry,instance:5}]);
  assert.equal(label(0).textContent,"<Зомби апокалипсис>");
  assert.equal(label(0).title,entry);
  assert.equal(label(1).textContent,"Known");
  assert.equal(label(2).textContent,"слово*");
  run("renderBlacklist()");
  assert.equal(posts.length,1);
  await rows.firstChild.lastChild.firstChild.onclick();
  assert.equal(posts.at(-1).cmd,"bl_remove");
  assert.equal(posts.at(-1).entry,entry);
});

test("Bridge removal needs confirmation, can be cancelled while OBS runs and respects saved order preferences",async()=>{
  const state={instance:7,widget:"mini",widget_theme:"glass",queue:[],notices:[],bridge:{installed:true,online:true,api:true}};
  const prefs={ok:true,instance:7,devices:[],music_sites:[],widget_theme:"glass",bridge_present:true};
  const {get,posts,run}=await page("panel",{"/api/state":state,"/api/settings":prefs,"/api/cmd":{ok:true,pending:true}});
  await run("loadSettings()");
  assert.equal(get("s-first").checked,true);
  prefs.orders_first=false;
  await run("loadSettings()");
  assert.equal(get("s-first").checked,false);
  const remove=get("bridge-remove");
  assert.equal(remove.classList.contains("hidden"),false);
  remove.onclick();
  assert.equal(posts.length,0);
  const accept=get("menu-items").children[2];
  assert.equal(accept.textContent,"Удалить плагин");
  await accept.onclick();
  state.bridge_removing=true;
  assert.deepEqual(posts.at(-1),{cmd:"bridge_remove",instance:7,confirmed:true});
  run("updateBridge(S)");
  assert.equal(get("bridge-remove-text").textContent,"Отменить удаление Bridge");
  assert.equal(get("bridge-wait").classList.contains("hidden"),false);
  assert.equal(get("bridge-install").disabled,true);
  await remove.onclick();
  assert.deepEqual(posts.at(-1),{cmd:"bridge_remove_cancel",instance:7,confirmed:true});
});

test("a late stop-list lookup cannot restore a removed rule or change a new row",async()=>{
  const entry="https://youtu.be/jirQpN2wr9A";
  const {get,run}=await page("panel",{
    "/api/state":{instance:5,rev:1,queue:[],notices:[]},
    "/api/library":{instance:5,rev:1,lists:[],blacklist:[entry]},
    "/api/cmd":{ok:true,title:"Removed track"}
  });
  run('openSheet("ban"); lib={blacklist:["слово"]}; renderBlacklist()');
  await new Promise(resolve=>setImmediate(resolve));
  assert.equal(get("bl-list").firstChild.children[1].firstChild.textContent,"слово");
  assert.equal(run("lib.blacklist_titles"),undefined);
});

test("switching languages keeps a live widget request, deadline and the viewer's text",async()=>{
  const title="Заказ получен", user="Плейлисты", artist="Сейчас";
  const state={instance:1,lang:"en",widget:"cover",now:{eid:3,session:11,kind:"order",artist,user,
    playing:true,elapsed:0,title}};
  const {get,run,tick}=await page("widget",{"/api/state":state});
  const credit=id=>get(id).firstChild.children.map(x=>x.textContent);
  assert.deepEqual(credit("sub"),[artist,"requested by",user]);
  run("notice")({id:42,status:"accepted",title,artist,user});
  assert.equal(get("n-label").textContent,"Track added");
  assert.deepEqual(credit("n-sub"),[artist,"requested by",user]);
  const deadline=run("noticeUntil");
  for (const lang of ["ru","en"]) {
    state.lang=lang;
    await tick();
    assert.equal(run("document.documentElement.lang"),lang);
    assert.equal(run("shownNotice.id"),42);
    assert.equal(run("noticeUntil"),deadline);
    assert.equal(get("n-title").textContent,title);
    assert.equal(get("n-label").textContent,lang==="en" ? "Track added" : "Добавлен трек");
    assert.deepEqual(credit("sub"),[artist,lang==="en" ? "requested by" : "заказал",user]);
  }
});

test("dock saves language alone and updates on another dock's change without discarding input",async()=>{
  const state={instance:4,widget:"mini",queue:[],notices:[],language:"auto",lang:"en",
    now:{eid:12,session:6,title:"Сейчас",artist:"Настройки",duration:20,playing:true,elapsed:1}};
  const prefs={ok:true,instance:4,devices:[],music_sites:[],language:"auto",lang:"en"};
  const {get,run,posts}=await page("panel",{"/api/state":state,"/api/settings":prefs});
  await run("loadSettings()");
  const selector=get("s-language");
  assert.equal(selector.value,"auto");
  assert.equal(get("np-title").textContent,"Сейчас");
  assert.equal(get("s-status").textContent,"Autosave");
  get("s-proxy").value="http://draft";
  selector.value="ru";
  await selector.onchange();
  assert.deepEqual(posts,[{instance:4,language:"ru"}]);
  for (const [language,lang] of [["ru","ru"],["auto","ru"],["en","en"]]) {
    Object.assign(state,{language,lang});
    run("applyState")(state);
    assert.equal(run("document.documentElement.lang"),lang);
    assert.equal(selector.value,language);
    assert.equal(get("s-status").textContent,lang==="en" ? "Autosave" : "Автосохранение");
    assert.equal(get("np-title").textContent,"Сейчас");
    assert.equal(get("s-proxy").value,"http://draft");
  }
  assert.equal(posts.length,1);
});

test("island variants distinguish pause from seeking and show an in-place rejection", async () => {
  for (const widget_theme of ["island","mist","glass"]) {
    const state = {instance:1,widget_theme,glass_active:true,widget:"mini",orders_seq:0,
      now:{eid:3,playing:true,title:"Song",duration:90,elapsed:12}};
    const {get,run,tick,timers} = await page("widget",{"/api/state":state});
    const island = get("island");
    const paused = () => island.classList.contains("paused");
    state.now.playing = false;
    await tick();
    assert.ok(!paused(), "a seek has no pause badge");
    state.paused = true;
    await tick();
    assert.ok(paused());
    assert.equal(island.dataset.state,"compact");
    state.paused = false;
    state.now.playing = true;
    await tick();
    assert.ok(!paused());
    const emit = run("receive"), card = get("n-card");
    emit({seq:1,id:2,status:"received"});
    assert.equal(card.dataset.status,"received");
    emit({seq:2,id:2,status:"rejected"});
    assert.equal(card.dataset.status,"rejected");
    assert.ok(!island.classList.contains("arrival"));
    timers.get(1800)();
    state.cover_transition = false;
    await tick();
    emit({seq:3,id:3,status:"accepted",title:"Song"});
    assert.equal(card.dataset.status,"accepted");
    assert.ok(!island.classList.contains("cover-motion"));
    assert.ok(!island.classList.contains("arrival"));
  }
});

test("Orbit, Ticket and Cassette animate only visible elements during compact orders", () => {
  const source = readFileSync(join(__dirname,"../web/widget-motion.js"),"utf8");
  const motion = vm.runInNewContext(source + "\nWidgetMotion");
  for (const theme of [2,3,4]) {
    for (const compact of [false,true]) {
      const active = [];
      const part = selector => ({animate(){active.push(selector);}});
      const root = {...element(),querySelector:part,querySelectorAll:s=>[part(s)]};
      root.classList.toggle("player",compact);
      motion.arrival(root,theme,{querySelector:s=>part("card "+s)});
      const accents = active.filter(s=>!s.startsWith("card "));
      if (compact) {
        assert.deepEqual(accents,[]);
        assert.equal(new Set(active).size,theme===4 ? 3 : 2);
      } else {
        assert.deepEqual(accents,[[".radial",".stub",".reel i"][theme-2]]);
      }
    }
  }
});
