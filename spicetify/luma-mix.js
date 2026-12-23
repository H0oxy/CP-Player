// Optional desktop extension. Reads a user-selected playlist, never audio or credentials.
(function register() {
  const app = globalThis.Spicetify;
  if (!app?.ContextMenu?.Item || !app.Platform?.PlaylistAPI || !app.showNotification) {
    setTimeout(register, 500);
    return;
  }
  const playlist = /^spotify:playlist:([a-zA-Z0-9]{22})$/;
  const track = /^spotify:track:([a-zA-Z0-9]{22})$/;
  const speed = row => {
    const value = Number(row.formatListAttributes?.["item.speed"]);
    return value>=0.5 && value<=2 ? value : 1;
  };
  function song(row) {
    const id = track.exec(row.uri)?.[1];
    const ms = Number(row.duration?.milliseconds ?? row.durationMs ?? row.duration);
    const artists = row.artists?.items ?? row.artists ?? (row.artist ? [row.artist] : []);
    if (!id || !Number.isSafeInteger(ms) || ms < 1000 || !row.name || !Array.isArray(artists)) return null;
    const names = artists.map(a => typeof a==="string" ? a : a?.name ?? a?.profile?.name).filter(Boolean).slice(0,12);
    return names.length ? {id, title:row.name, artists:names, ms} : null;
  }

  async function transition(uri, a, b, target) {
    const api = app.Platform.PlaylistMixingAPI;
    const speeds = {itemSpeedA:speed(a), itemSpeedB:speed(b)};
    let mix;
    if (a.uid && api.getCustomTransitionForTrackPair) {
      try {
        mix = await api.getCustomTransitionForTrackPair(uri,a.uri,b.uri,{...speeds,trackAUid:a.uid});
      } catch {
        // A visible playlist may only expose the automatic suggestion.
      }
    }
    const custom = !!mix?.overlap;
    if (!custom) mix = await api.getAutoTransitionForTrackPair(a.uri,b.uri,speeds);
    const o = mix?.overlap;
    if (!o || !Number.isFinite(o.startAMs) || !Number.isFinite(o.durationMs) ||
        !Number.isFinite(o.startBMs ?? 0) || o.durationMs <= 0 || o.startAMs < 0 || (o.startBMs ?? 0) < 0) return null;
    return {
      to:target.id, custom, a:Math.round(o.startAMs), b:Math.round(o.startBMs ?? 0),
      overlap:Math.round(o.durationMs), sync:!!o.isBeatmatched,
      ...speeds, preset:Number.isSafeInteger(mix.preset?.id) ? mix.preset.id : null
    };
  }

  let busy = false;
  async function exportMix([uri], save) {
    const id = playlist.exec(uri)?.[1];
    if (!id || busy) return;
    busy = true;
    const notify = (text,error=false) => app.showNotification(text,error,6000);
    try {
      const {PlaylistAPI:lists, PlaylistMixingAPI:mixing} = app.Platform;
      if (!mixing?.getAutoTransitionForTrackPair) return notify("В этой версии Spotify недоступен редактор Mix.",true);
      // Reading an open playlist does not require permission to change it.
      const meta = await lists.getMetadata(uri);
      if (String(meta?.formatListData?.attributes?.mix)==="false")
        return notify("В этом плейлисте выключен Mix.",true);
      const contents = await lists.getContents(uri);
      const rows = Array.isArray(contents?.items) ? [...contents.items] : [];
      const total = Number(contents?.totalLength ?? contents?.total ?? meta?.totalLength ?? rows.length);
      if (rows.length<2 || Math.max(rows.length,total)>2000)
        return notify("Для экспорта выберите плейлист из 2–2000 треков.",true);
      while (rows.length<total) {
        const page=await lists.getContents(uri,{offset:rows.length,limit:Math.min(200,total-rows.length)});
        const part=page?.items;
        if (!Array.isArray(part) || !part.length || part.length+rows.length>total ||
            rows.some(row=>row.uid && row.uid===part[0].uid) || !part[0].uid)
          return notify("Spotify вернул только часть треков. Откройте весь плейлист и повторите.",true);
        rows.push(...part);
      }
      notify("Luma получает настройки переходов. Треков — "+rows.length+".");
      let lastUpdate=Date.now();
      const songs = rows.map(song);
      if (songs.filter(Boolean).length<2) return notify("Spotify не вернул названия, исполнителей или длительность треков.",true);
      let count = 0;
      for (let i=0;i<rows.length-1;i+=4) {
        await Promise.all(rows.slice(i,i+4).map(async (row,j) => {
          const n=i+j;
          if (!songs[n] || !songs[n+1]) return;
          const next = await transition(uri,row,rows[n+1],songs[n+1]).catch(()=>null);
          if (next) { songs[n].next=next; count++; }
        }));
        if (Date.now()-lastUpdate>5000) {
          notify("Проверено переходов — "+Math.min(i+4,rows.length-1)+" из "+(rows.length-1)+".");
          lastUpdate=Date.now();
        }
      }
      if (!count) return notify("Нет доступных переходов Mix. Проверьте версию Spotify.",true);
      const data = JSON.stringify({format:"luma-mix-v1",id,title:meta?.name||"Mix",tracks:songs.filter(Boolean)});
      if (new TextEncoder().encode(data).length>1024*1024) return notify("Для экспорта разделите плейлист.",true);
      if (save) {
        const file=document.createElement("a");
        file.download="Luma-Mix-"+id+".json";
        const url=URL.createObjectURL(new Blob([data],{type:"application/json"}));
        file.href=url;
        file.click();
        setTimeout(()=>URL.revokeObjectURL(url),30000);
        return notify("Переходов — "+count+". Если файл не сохранился, выберите «Скопировать микс в Luma».");
      }
      if (app.Platform.ClipboardAPI?.copy) await app.Platform.ClipboardAPI.copy(data);
      else await navigator.clipboard.writeText(data);
      notify("Переходов скопировано — "+count+" из "+(rows.length-1)+". Вставьте в поле добавления плейлиста Luma.");
    } catch {
      notify("Не удалось скопировать микс. Проверьте доступность плейлиста и буфера обмена.",true);
    } finally { busy=false; }
  }
  const visible = uris => uris?.length===1 && playlist.test(uris[0]);
  new app.ContextMenu.Item("Скопировать микс в Luma",uris=>exportMix(uris,false),visible).register();
  new app.ContextMenu.Item("Сохранить микс Luma (.json)",uris=>exportMix(uris,true),visible).register();
})();
