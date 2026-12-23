"use strict";

const assert = require("node:assert/strict");
const { test } = require("node:test");
const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const vm = require("node:vm");

function panel(handle) {
  function h(tag, props, ...children) {
    return {
      tag, value:"", children,
      append(...items) { this.children.push(...items); },
      replaceChildren(...items) { this.children = items; },
      setAttribute(k,v) { this[k] = v; },
      addEventListener(type, cb) { this["on"+type] = cb; },
      classList: {
        add(c) { this[c] = true; },
        toggle(c,on) { this[c] = on; }
      },
      showModal() { this.open = true; },
      close() { this.open = false; this.onclose?.(); },
      focus() {},
      ...props
    };
  }
  const ids = {}, calls = [], timers = new Map(), commits = [], notices = [];
  const get = id => ids[id] ??= h("div");
  const ctx = vm.createContext({
    S:{instance:39}, viewPl:"mix", importHelp:"help", h, $:get, icon:name=>name,
    document:{documentElement:{}},
    statusText:(el,render) => el.textContent = render(), text:(id,v)=>get(id).textContent = v,
    resultRow:(track,btn,source) => h("li",{track},null,h("div",{},source),btn),
    finishPlaylistAdd:(...args)=>{ commits.push(args); }, toast:s=>notices.push(s), tick(){},
    post:async(path,data)=>{
      assert.equal(path,"/api/cmd");
      const cmd = JSON.parse(JSON.stringify(data));
      calls.push(cmd);
      return handle(cmd);
    },
    setTimeout(cb,ms) { timers.set(ms,cb); return ms; }, clearTimeout(id) { timers.delete(id); },
  });
  const run = script => vm.runInContext(script,ctx);
  for (const file of ["panel-i18n.js","spotify.js"]) run(readFileSync(join(__dirname,"../web",file),"utf8"));
  run("const tr=PanelI18n.text; Spotify.init()");
  const submit = (value,queue=false,url=value) => {
    get(queue ? "q-url" : "pl-url").value = value;
    return run("Spotify.submit")(value,url,queue);
  };
  return {ctx,get,calls,timers,commits,notices,run,submit};
}

const id = "6rqhFgbbKwnb9MLmUQDhG6";
const track = "https://open.spotify.com/track/"+id;

test("Without a Client ID a text search offers Spotify in the browser or account setup", async () => {
  const p = panel(r=>r.cmd==="spotify_search" ? {ok:false,login_required:true} : {ok:true});
  await p.get("pl-sources").children[0].children[1].onclick();
  await p.submit("Every Time",false,null);
  const [outside,inside] = p.get("pl-found").children[0].children;
  assert.ok(!p.get("spotify-login").open);
  await outside.onclick();
  assert.deepEqual(p.calls.at(-1),{cmd:"spotify_open_search",instance:39,q:"Every Time"});
  await inside.onclick();
  assert.equal(p.get("spotify-login").open,true);
});

test("A restricted Spotify account can still open a browser search without signing out", async () => {
  const p = panel(r=>r.cmd==="spotify_search" ? {ok:false,open_search:true,error:"Premium required"} : {ok:true});
  await p.get("q-sources").children[0].children[1].onclick();
  await p.submit("Radio",true,null);
  assert.match(p.get("q-status").textContent,/Premium required/);
  const actions = p.get("q-found").children[0].children;
  assert.equal(actions.length,1);
  await actions[0].onclick();
  assert.deepEqual(p.calls.at(-1),{cmd:"spotify_open_search",instance:39,q:"Radio"});
  assert.ok(!p.get("spotify-login").open);
});

test("Spotify track, album, playlist and URI work from the default input and leave ordinary links alone", async () => {
  for (const url of [track, "https://open.spotify.com/intl-ru/playlist/"+id+"?si=123",
    "https://open.spotify.com/album/"+id, "spotify:playlist:"+id]) {
    const p = panel(r=>r.cmd==="spotify_import" ? {ok:true,job:"job1"} :
      {ok:true,done:true,result:{ok:true,pid:"mix",added:2},skipped:1});
    assert.equal(p.submit("title",false,null),undefined);
    assert.equal(p.submit("https://open.spotify.com.example.org/playlist/"+id),undefined);
    await p.submit(url,false,url.startsWith("spotify:") ? null : url);
    assert.deepEqual(p.calls,[
      {cmd:"spotify_import",instance:39,url,id:"mix",queue:false},
      {cmd:"spotify_progress",instance:39,job:"job1"}
    ]);
    assert.deepEqual(p.commits,[[url,"mix",39,{ok:true,pid:"mix",added:2},1]]);
    assert.equal(p.submit("https://soundcloud.com/artist/title"),undefined);
    assert.equal(p.calls.length,2);
  }
});

test("Spotify metadata stays text, opening and queueing a result send only its identity", async () => {
  const song = {id,title:"<script>title</script>",artists:["a","b"],seconds:168,url:track};
  const p = panel(r=> {
    if (r.cmd==="spotify_search") return {ok:true,results:[song]};
    if (r.cmd==="spotify_import") return {ok:true,job:"job2"};
    if (r.job) return {ok:true,done:true,result:{ok:true}};
    return {ok:true};
  });
  await p.get("q-sources").children[0].children[1].onclick();
  await p.submit("title",true,null);
  const row = p.get("q-found").children[0];
  assert.equal(row.track.artist,"a, b");
  assert.equal(row.track.title,song.title);
  await row.children[1].children[0].onclick();
  await row.children[2].onclick();
  assert.deepEqual(p.calls.slice(1),[
    {cmd:"spotify_search",instance:39,q:"title"},
    {cmd:"spotify_open",instance:39,id},
    {cmd:"spotify_import",instance:39,url:track,queue:true},
    {cmd:"spotify_progress",instance:39,job:"job2"}
  ]);
  assert.equal(row.children[2].disabled,true);
  assert.equal(p.get("q-status").textContent,"Добавлено в очередь");
  assert.equal(p.get("q-url").value,"title");
});

test("An import can be cancelled by its job and cannot navigate away from another playlist", async () => {
  let cancelled = false;
  const p = panel(r=>{
    if (r.cmd==="spotify_import") return {ok:true,job:"job3"};
    if (r.cmd==="spotify_cancel") cancelled = true;
    return cancelled ? {ok:true,done:true,result:{ok:false,error:"cancelled"}} :
      {ok:true,done:false,total:7,processed:4,matched:3};
  });
  await p.submit(track);
  const progress = p.get("pl-progress");
  assert.equal(progress.children[0].children[1].value,4);
  await p.submit(track);
  assert.equal(p.calls.length,2);
  p.ctx.viewPl = "other";
  await progress.children[1].onclick();
  await p.timers.get(900)();
  assert.deepEqual(p.calls[2],{cmd:"spotify_cancel",instance:39,job:"job3"});
  assert.deepEqual(p.notices,["cancelled"]);
  assert.equal(progress.classList.hidden,true);
  assert.equal(p.commits.length,0);
});

test("Spotify sign-in opens on demand, polls while pending, and clears the public ID", async () => {
  let status = "off";
  const p = panel(r=>{
    if (r.cmd==="spotify_import") return {ok:false,login_required:true,error:"login"};
    if (r.cmd==="spotify_login") status = "pending";
    if (r.cmd==="spotify_logout") status = "off";
    return {ok:true,connected:status==="on",pending:status==="pending",redirect_uri:"http://127.0.0.1:48937/callback"};
  });
  p.run("PanelI18n.setLanguage('en')");
  await p.submit(track);
  assert.equal(p.get("spotify-login").open,true);
  assert.equal(p.get("spotify-redirect").textContent,"http://127.0.0.1:48937/callback");
  p.get("spotify-id").value = " fake-id ";
  await p.get("spotify-connect").onclick();
  assert.deepEqual(p.calls[2],{cmd:"spotify_login",instance:39,client_id:"fake-id"});
  assert.equal(p.get("spotify-id").value,"");
  assert.equal(p.get("spotify-status").textContent,"Approve access in your browser.");
  status = "on";
  await p.timers.get(1500)();
  assert.equal(p.get("spotify-status").textContent,"Connected");
  assert.equal(p.get("pl-status").textContent,"Spotify is connected. Press + again.");
  await p.get("spotify-disconnect").onclick();
  assert.equal(p.get("spotify-setup").classList.hidden,false);
  assert.equal(p.get("pl-url").value,track);
});

test("A late response from a previous player cannot poll a job or change the current list", async () => {
  let finish;
  const p = panel(()=>new Promise(resolve=>{finish=resolve;}));
  const pending = p.submit(track);
  p.ctx.S = {instance:40};
  p.run("Spotify.reset()");
  finish({ok:true,job:"stale"});
  await pending;
  assert.equal(p.get("pl-add").disabled,false);
  assert.equal(p.calls.length,1);
  assert.equal(p.commits.length,0);
  assert.equal(p.timers.size,0);
});

function desktop(overrides={}) {
  const menu=[], notices=[], custom=[], auto=[];
  const copied=[];
  const row = i => ({uid:"local"+i, uri:"spotify:track:"+String(i).repeat(22), name:"Song "+i,
    artists:[{name:"Artist"}], duration:{milliseconds:180000},formatListAttributes:{"item.speed":"1"}});
  const rows=[row(1),row(2),row(3)];
  const api={
    PlaylistAPI:{
      getMetadata:async()=>({name:"Set",isOwnedBySelf:true,formatListData:{attributes:{mix:"true"}}}),
      getContents:async()=>({items:rows})
    },
    PlaylistMixingAPI:{
      getCustomTransitionForTrackPair:async(...args)=>{
        custom.push(args);
        return custom.length===1 ? {overlap:{startAMs:170000,startBMs:3200,durationMs:6000},
          preset:{id:3},privateField:"private"} : null;
      },
      getAutoTransitionForTrackPair:async(...args)=>{
        auto.push(args);
        return {overlap:{startAMs:173000,durationMs:7000,isBeatmatched:true}};
      }
    },
    ClipboardAPI:{copy:async value=>copied.push(value)},
    ...overrides
  };
  const ctx=vm.createContext({TextEncoder,Spicetify:{Platform:api,showNotification:text=>notices.push(text),
    ContextMenu:{Item:class {
      constructor(name,run,show){Object.assign(this,{name,run,show});}
      register(){menu.push(this);}
    }}
  }});
  vm.runInContext(readFileSync(join(__dirname,"../spicetify/luma-mix.js"),"utf8"),ctx);
  const target=["spotify:playlist:"+id];
  return {api,rows,menu,custom,auto,notices,copied,copy:()=>menu[0].run(target)};
}

test("A desktop export preserves manual and automatic timing through a Luma paste",async()=>{
  const d=desktop();
  assert.ok(d.menu[0].show(["spotify:playlist:"+id]));
  assert.ok(!d.menu[0].show(["spotify:track:"+id]));
  await d.copy();
  assert.equal(d.custom[0][3].trackAUid,"local1");
  assert.equal(d.auto.length,1);
  assert.equal(d.copied.length,1);
  const raw=d.copied[0], mix=JSON.parse(raw);
  assert.ok(!raw.includes("private")&&!raw.includes("local1"));
  assert.equal(mix.tracks[0].next.custom,true);
  assert.equal(mix.tracks[0].next.b,3200);
  assert.equal(mix.tracks[1].next.custom,false);
  assert.equal(mix.tracks[1].next.sync,true);
  const p=panel(r=>r.cmd==="spotify_import"?{ok:true,job:"job1"}:
    {ok:true,done:true,result:{ok:true,mix_pairs:2,pid:"mix",added:3}});
  await p.submit(raw,false,null);
  assert.deepEqual(p.calls[0],{cmd:"spotify_import",instance:39,mix,id:"mix"});
  assert.equal(p.commits.length,1);
  assert.equal(p.notices.length,1);
  await p.submit(raw,true,null);
  assert.equal(p.calls.length,2);
  assert.match(p.get("q-status").textContent,/плейлист/);
});

test("Export never joins over unsupported rows and reports an unavailable client",async()=>{
  const d=desktop();
  d.rows[1].uri="spotify:episode:"+id;
  await d.copy();
  assert.equal(d.copied.length,0);
  assert.equal(d.custom.length,0);
  const unavailable=desktop({PlaylistMixingAPI:null});
  await unavailable.copy();
  assert.match(unavailable.notices[0],/недоступен/);
});

test("The Mix file picker imports into the original playlist and rejects stale or oversized reads",async()=>{
  const d=desktop();
  await d.copy();
  const p=panel(r=>r.cmd==="spotify_import"?{ok:true,job:"job1"}:
    {ok:true,done:true,result:{ok:true,mix_pairs:2,pid:"mix",added:3}});
  const [tabs,options]=p.get("pl-sources").children;
  await tabs.children[1].onclick();
  assert.equal(p.calls.shift().cmd,"spotify_progress");
  const [open,file]=options.children.slice(-2);
  file.click=()=>{};
  const choose=async source=>{
    open.onclick();
    file.files=[source];
    await file.onchange();
  };
  await choose({size:2**21,text:async()=>d.copied[0]});
  assert.equal(p.calls.length,0);
  await choose({size:800,text:async()=>{p.ctx.viewPl="other";return d.copied[0];}});
  assert.equal(p.calls.length,0);
  p.ctx.viewPl="mix";
  await choose({size:800,text:async()=>d.copied[0]});
  assert.deepEqual(p.calls[0],{cmd:"spotify_import",instance:39,mix:JSON.parse(d.copied[0]),id:"mix"});
  assert.equal(p.commits.length,1);
});

test("A read-only 840-track Mix exports every available pair including page boundaries",async()=>{
  const d=desktop();
  const rows=Array.from({length:840},(_,i)=>({...d.rows[0],uid:"row"+i,uri:"spotify:track:"+String(i).padStart(22,"0")}));
  d.api.PlaylistAPI.getMetadata=async()=>({name:"Public",isOwnedBySelf:false,canAdd:false,
    formatListData:{attributes:{mix:"true"}}});
  d.api.PlaylistAPI.getContents=async(uri,{offset=0,limit=100}={})=>
    ({items:rows.slice(offset,offset+limit),totalLength:840});
  d.api.PlaylistMixingAPI.getCustomTransitionForTrackPair=async()=>{throw Error("unavailable");};
  await d.copy();
  const mix=JSON.parse(d.copied[0]);
  assert.equal(mix.tracks.length,840);
  assert.equal(d.auto.length,839);
  assert.equal(mix.tracks[499].next.to,mix.tracks[500].id);
  assert.equal(mix.tracks[838].next.to,mix.tracks[839].id);
  assert.equal(mix.tracks[838].next.custom,false);
  const p=panel(r=>r.cmd==="spotify_import"?{ok:true,job:"job1"}:
    {ok:true,done:true,result:{ok:true,mix_pairs:839,pid:"mix",added:840}});
  await p.submit(d.copied[0],false,null);
  assert.equal(p.calls[0].mix.tracks.length,840);
});