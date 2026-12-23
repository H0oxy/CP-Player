"use strict";

// Spotify supplies a catalogue. Only the server chooses playable YouTube URLs.
const Spotify = (() => {
  const request = (instance, action, data) =>
    post("/api/cmd", {cmd:"spotify_"+action, instance, ...data});
  const lanes = [];
  const L = (ru,en) => PanelI18n.lang==="en" ? en : ru;
  const mixLimit = 1024*1024;
  let authRevision = 0, authTimer, retryHint, task;
  const visible = (el, yes) => el.classList.toggle("hidden", !yes);
  function message(el, format, tone = "") {
    el.className = "status " + tone;
    statusText(el,format);
  }

  async function account(action = "status") {
    const instance = S?.instance;
    if (instance == null) return;
    const field = $("spotify-id"), submit = $("spotify-connect"), logout = $("spotify-disconnect");
    const dialog = $("spotify-login"), status = $("spotify-status");
    if (action === "login" && !field.value.trim()) return field.focus();
    if (!dialog.open) dialog.showModal();
    const rev = ++authRevision;
    clearTimeout(authTimer);
    submit.disabled = logout.disabled = true;
    const current = () => rev === authRevision && S?.instance === instance;
    let r = await request(instance,action,action === "login" ? {client_id:field.value.trim()} : {});
    if (!current()) return;
    if (action !== "status" && r.ok) {
      field.value = "";
      r = await request(instance,"status");
      if (!current()) return;
    }
    submit.disabled = logout.disabled = false;
    if (!r.ok) return message(status,() => r.error || tr("Не получилось"),"err");
    visible($("spotify-setup"), !r.connected && !r.pending);
    visible(logout, r.connected || r.pending);
    text("spotify-redirect",r.redirect_uri);
    if (!field.value && !r.pending && !r.connected) field.value = r.client_id || "";
    statusText($("spotify-badge"),() => r.connected ? tr("Подключено") : tr("Не подключено"));
    statusText(logout,() => r.pending ? tr("Отменить вход") : tr("Отключить"));
    message(status,() => r.error || (r.pending ? tr("Подтвердите доступ в браузере.")
      : r.connected ? tr("Подключено") : ""), r.error ? "err" : r.connected ? "ok" : "");
    if (r.connected && retryHint) {
      retryHint();
      retryHint = null;
    }
    if (r.pending) authTimer = setTimeout(() => account(),1500);
  }

  function lane(queue) {
    const prefix = queue ? "q" : "pl", input = $(prefix+"-url"), found = $(prefix+"-found");
    const area = {
      queue, input, found, active:false, status:$(prefix+"-status"),
      submit:$(queue ? "q-submit" : "pl-add"), progress:$(prefix+"-progress")
    };
    const youtube = h("button",{text:"YouTube"}), spotify = h("button",{text:"Spotify"});
    const hint = h("div",{class:"hint hidden"},h("span",{text:tr("Ссылки без входа · Звук с YouTube")}),
      h("button",{class:"gbtn","aria-haspopup":"dialog",text:tr("Аккаунт Spotify"),onclick:() => account()}));
    if (!queue) {
      const file=h("input",{type:"file",accept:".json,application/json",class:"hidden"});
      const open=h("button",{type:"button",class:"gbtn",
        title:L("Выберите файл .json или вставьте скопированный микс в поле добавления","Choose a JSON file or paste a copied mix in the playlist field"),
        text:L("Импорт Mix","Import Mix"),onclick:()=>{
          const pid=viewPl, instance=S?.instance;
          if (area.submit.disabled || task || !pid) return;
          file.value="";
          file.onchange=async()=>{
            const source=file.files?.[0];
            if (!source) return;
            let data;
            try {
              if (source.size<=mixLimit) data=await source.text();
            } catch {}
            if (pid===viewPl && instance===S?.instance && area.active)
              await importMix(area,data,null);
          };
          file.click();
        }});
      hint.append(open,file);
    }
    $(prefix+"-sources").append(h("div",{class:"segment",role:"group","aria-label":tr("Где искать")},
      youtube,spotify),hint);
    area.select = active => {
      if (active !== area.active) {
        area.active = active;
        found.replaceChildren();
        message(area.status,() => !active && !queue ? tr(importHelp) : "");
      }
      visible(hint,active);
      for (const [btn,on] of [[youtube,!active],[spotify,active]]) {
        btn.classList.toggle("on",on);
        btn.setAttribute("aria-pressed",String(on));
      }
    };
    youtube.onclick = () => { if (!area.submit.disabled) area.select(false); input.focus(); };
    spotify.onclick = async () => {
      if (area.submit.disabled) return;
      area.select(true);
      input.focus();
      // Recover a still-running import after reopening the dock.
      const instance = S?.instance;
      if (task || instance == null) return;
      const r = await request(instance,"progress");
      if (instance === S?.instance && !task && r.ok && r.job && !r.done)
        follow({instance,area:lanes[+r.queue],pid:r.id,job:r.job});
    };
    area.select(false);
    return area;
  }

  function init() {
    lanes.push(lane(false),lane(true));
    $("spotify-settings").onclick = () => account();
    $("spotify-close").onclick = () => $("spotify-login").close();
    $("spotify-login").addEventListener("close",clearAccount);
    $("spotify-dashboard").onclick = async () => {
      const r = await request(S.instance,"dashboard");
      if (!r.ok) message($("spotify-status"),() => r.error,"err");
    };
    $("spotify-connect").onclick = () => account("login");
    $("spotify-disconnect").onclick = () => account("logout");
    $("spotify-id").onkeydown = e => { if (e.key === "Enter" && !$("spotify-connect").disabled) account("login"); };
    $("spotify-copy").onclick = async () => {
      const address = $("spotify-redirect");
      try {
        await navigator.clipboard.writeText(address.textContent);
        message($("spotify-status"),() => tr("Адрес скопирован"),"ok");
      } catch {
        const range = document.createRange();
        range.selectNodeContents(address);
        getSelection().removeAllRanges();
        getSelection().addRange(range);
        message($("spotify-status"),() => tr("Скопируйте выделенный адрес"));
      }
    };
  }
  function clearAccount() {
    ++authRevision;
    retryHint = null;
    clearTimeout(authTimer);
    $("spotify-id").value = "";
    visible($("spotify-setup"),false);
    visible($("spotify-disconnect"),false);
    message($("spotify-status"),() => "");
  }
  function reset() {
    if ($("spotify-login").open) $("spotify-login").close();
    clearAccount();
    statusText($("spotify-badge"),() => "");
    clearTimeout(task?.timer);
    task = null;
    for (const area of lanes) {
      area.select(false);
      area.submit.disabled = false;
      visible(area.progress,false);
    }
  }

  // A pasted link takes precedence over the current catalogue. Rust validates
  // the exact domain, resource type and ID, and strips share parameters.
  function submit(input,url,queue) {
    const area = lanes[+queue];
    if (input.startsWith("{") && input.includes('"luma-mix-v1"')) {
      area.select(true);
      return importMix(area,input,input);
    }
    if (/^spotify:/i.test(input)) url = input;
    if (url) {
      const spotify = /^(?:spotify:|https?:\/\/(?:open\.spotify\.com|spotify\.link|spoti\.fi)(?:[/?#]|$))/i.test(url);
      area.select(spotify);
      if (!spotify) return;
    } else if (!area.active) return;
    return start(area,input,url);
  }

  async function importMix(area,data,input) {
    if (area.queue) return message(area.status,() => L("Откройте плейлист для импорта микса.","Open a playlist to import a mix."),"err");
    let mix;
    try {
      if (data?.length<=mixLimit) mix=JSON.parse(data);
    } catch {}
    if (mix?.format!=="luma-mix-v1" || !Array.isArray(mix.tracks) || mix.tracks.length>2000)
      return message(area.status,()=>L("Нужен файл Luma Mix до 1 МБ и 2000 треков.","Choose a Luma Mix file up to 1 MB and 2000 tracks."),"err");
    return start(area,input,null,null,mix);
  }

  async function start(area,input,url,button,mix) {
    const {queue,found,status} = area, pid = viewPl, instance = S?.instance;
    if (instance == null || area.submit.disabled) return;
    if (task && (url || mix)) return message(status,() => tr("Импорт Spotify уже идёт."));
    if (!button) found.replaceChildren();
    area.submit.disabled = true;
    if (button) button.disabled = true;
    message(status,() => url || mix ? tr("Подбираю аудио на YouTube…") : tr("Ищу «{0}»…",input));
    const r = mix ? await request(instance,"import",{mix,id:pid})
      : url ? await request(instance,"import",{url,queue,...(queue ? {} : {id:pid})})
      : await request(instance,"search",{q:input});
    if (instance !== S?.instance) return;
    area.submit.disabled = false;
    if (button) button.disabled = false;
    if (r.ok && r.job) return follow({instance,area,pid,job:r.job,input,button});
    if (!area.active || (!queue && pid !== viewPl)) return;
    if (input!=null && area.input.value.trim() !== input) return message(status,() => "");
    if (!r.ok) {
      message(status,() => r.error || tr("Не получилось"),"err");
      if (r.login_required || r.open_search) {
        if (r.login_required) retryHint = () => {
          if (instance === S?.instance && area.active && (queue || pid === viewPl) && area.input.value.trim() === input)
            message(status,() => tr("Spotify подключён. Нажмите «+» ещё раз."),"ok");
        };
        if (url) await account();
        else {
          message(status,() => (r.open_search ? r.error+" " : "") +
            tr("Скопируйте ссылку в Spotify и вставьте её сюда."),r.open_search ? "err" : "");
          visible(found,true);
          found.replaceChildren(h("li",{class:"next"},
            h("button",{class:"gbtn",onclick:async () => {
              if (instance !== S?.instance || area.input.value.trim() !== input) return;
              const result = await request(instance,"open_search",{q:input});
              if (!result.ok) message(status,() => result.error,"err");
            }},tr("Найти в Spotify"),icon("open")),
            ...(r.login_required ? [h("button",{class:"gbtn",onclick:() => account()},tr("Искать внутри Luma"))] : [])));
        }
      }
      return;
    }
    if (!r.results?.length) return message(status,() => tr("В Spotify ничего не найдено."));
    message(status,() => queue ? tr("Выберите трек для очереди") : tr("Выберите трек для плейлиста"));
    visible(found,true);
    found.replaceChildren(...r.results.map(song => {
      const add = h("button",{class:"mini","aria-label":tr(queue ? "В очередь" : "В плейлист")+" · "+song.title},icon("plus"));
      const play = h("button",{class:"spotify-link"}, "Spotify",icon("open"));
      const valid = () => instance === S?.instance && (queue || pid === viewPl) && area.active;
      play.onclick = async () => {
        if (!valid()) return;
        const reply = await request(instance,"open",{id:song.id});
        if (!reply.ok && valid()) message(status,() => reply.error,"err");
      };
      add.onclick = () => valid() && start(area,input,song.url,add);
      return resultRow({title:song.title,artist:song.artists.join(", "),duration:song.seconds},add,play);
    }),h("li",{class:"next"},h("button",{class:"gbtn",onclick:() => visible(found,false)},icon("x"),tr("Скрыть"))));
  }

  async function follow(entry) {
    task = entry;
    const {instance,area,job,input,pid,button} = entry;
    const {queue,progress,status} = area;
    const cancel = h("button",{class:"gbtn",text:tr("Отменить импорт")});
    const label = h("span"), bar = h("progress",{"aria-label":tr("Импорт из Spotify")});
    const active = () => task === entry && S?.instance === instance;
    cancel.onclick = async () => {
      if (!active()) return;
      cancel.disabled = true;
      const r = await request(instance,"cancel",{job});
      if (active() && !r.ok) { cancel.disabled = false; label.textContent = r.error; }
    };
    progress.replaceChildren(h("span",{},label,bar),cancel);
    visible(progress,true);
    if (button) button.disabled = true;
    async function poll() {
      if (!active()) return;
      const r = await request(instance,"progress",{job});
      if (!active()) return;
      if (r.ok && !r.done) {
        if (r.total) {
          bar.max = r.total;
          bar.value = r.processed;
          label.textContent = tr("Проверено {0} из {1}, найдено на YouTube — {2}",r.processed,r.total,r.matched);
        } else label.textContent = tr("Читаю данные Spotify…");
        entry.timer = setTimeout(poll,900);
        return;
      }
      task = null;
      visible(progress,false);
      progress.replaceChildren();
      const result = r.result || r;
      if (result.ok) tick();
      if (button) {
        button.disabled = result.ok && !result.banned;
        if (button.disabled) { button.classList.add("ok"); button.replaceChildren(icon("check")); }
      }
      if (!area.active || (!queue && pid !== viewPl) || (input && area.input.value.trim() !== input)) {
        return toast(result.ok ? tr("Импорт из Spotify завершён") : result.error);
      }
      if (result.ok && result.mix_pairs!=null) {
        toast(result.mix_pairs ? L("Пар с разметкой Mix — ","Pairs with Mix timing — ")+result.mix_pairs :
          L("Исходные пары не сохранились. Переходы рассчитает Luma.","No original pairs remain. Luma will plan the transitions."));
      }
      if (!queue) return finishPlaylistAdd(button ? null : input,pid,instance,result,r.skipped);
      if (!button && result.ok && area.input.value.trim() === input) area.input.value = "";
      message(status,() => result.ok ? tr("Добавлено в очередь") : result.error,result.ok ? "ok" : "err");
    }
    return poll();
  }
  return {init,submit,reset};
})();
