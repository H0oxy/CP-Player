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
