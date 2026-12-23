"use strict";
// Auto selects a real playlist transition. The dock only draws the device clock.
const MixPreview = (() => {
  const L=(ru,en)=>PanelI18n.lang==="en"?en:ru;
  const seconds=v=>v.toLocaleString(PanelI18n.lang,{maximumFractionDigits:2})+L(" с"," s");
  const rail=()=>$("pair-rail");
  let list, rows, session, pinned, selected, following, lastKey;
  let liveRequest, live, refresh, request;
  function isNext(card){
    return following===card.i && S.active===list.id && S.upcoming?.[0]?.url===card.b.url &&
      !S.queue?.length && !S.personal_queue?.length && S.crossfade_seconds>0;
  }
  const button=(label,action,cls,...children)=>h("button",{type:"button",class:cls,
    title:label,"aria-label":label,onclick:action},...children);
  const position=(p,i)=>p.tracks[(i+p.tracks.length)%p.tracks.length];
  // Time for one pass, without wrapping back to the first song. Refine
  // the estimate as plans arrive. A title or cover change is immaterial.
  const timings=new Map();
  const timingKey=(a,b)=>JSON.stringify([a.url,b.url,a.duration,b.duration,a.mix_outro,b.mix_intro,a.spotify_mix,b.spotify_mix?.slot]);
  function summary(){
    const node=$("pl-mix-time");
    node.textContent=node.title="";
    if(!list || list.tracks.some(t=>!(t.duration>0)))return;
    const hms=n=>{
      n=Math.round(n);
      return n<3600?fmt(n):Math.floor(n/3600)+":"+fmt(n%3600).padStart(5,"0");
    };
    const full=list.tracks.reduce((t,row)=>t+row.duration,0);
    node.textContent=" · "+hms(full);
    if(!(S.crossfade_seconds>0))return;
    let saved=0, measured=0;
    for(let i=1;i<list.tracks.length;i++){
      const a=list.tracks[i-1],b=list.tracks[i];
      const actual=timings.get(timingKey(a,b));
      if(actual!=null){
        saved+=actual;
        measured++;
      }else{
        const mark=(n,d)=>n>=.15&&n<=24?Math.min(n,d/3):0;
        const bpm=b.mix_bpm;
        const beats=bpm && a.mix_bpm && Math.abs(a.mix_bpm/bpm-1)<.05?16:8;
        const overlap=bpm?Math.max(3,Math.min(9,beats*60/bpm)):5;
        saved+=mark(a.mix_outro,a.duration)+mark(b.mix_intro,b.duration)+Math.min(overlap,a.duration/3,b.duration/3);
      }
    }
    node.textContent+=" · "+L("в миксе ≈ ","mixed ≈ ")+hms(full-saved);
    node.title=L("Расчёт на один проход. Подготовлено переходов ","One pass. Planned transitions ")+
      measured+" / "+(list.tracks.length-1)+L(". Остальные оценены по темпу и меткам.",". Others estimated from tempo and cues.");
  }
  function stop(){
    clearTimeout(refresh);
    request?.abort();
    request=null;
    selected?.button.classList.remove("listening");
  }
  function close(){
    stop();
    liveRequest?.abort();
    session=list=rows=pinned=selected=following=lastKey=liveRequest=live=null;
    timings.clear();
    summary();
    $("t-lists").classList.remove("with-pair");
    rail().classList.remove("expanded");
    rail().classList.add("hidden");
    rail().replaceChildren();
  }
  function playlist(p,items){
    if(!p.smart_mix || items.length<2){
      for(const row of items){
        row.pairButton?.remove();
        row.pairButton=null;
      }
      close();
      return;
    }
    const token=JSON.stringify([S?.instance,p.id,PanelI18n.lang]);
    if(token!==session)close();
    session=token;
    list=p;
    summary();
    rows=items;
    $("t-lists").classList.add("with-pair");
    rail().classList.remove("hidden");
    rail().setAttribute("aria-label",L("Переход между треками","Track transition"));
    items.forEach((row,i)=>{
      const a=p.tracks[i],b=position(p,i+1);
      const label=L("Перейти к сведению","Play transition")+" · "+a.title+" → "+b.title;
      let btn=row.pairButton;
      if(!btn){
        btn=button(label,()=>choose(row.pairIndex),"pair-auto",icon("wave"),tr("Авто"));
        row.insertBefore(btn,row.lastChild);
        row.pairButton=btn;
      }
      row.pairIndex=i;
      btn.title=label;
      btn.setAttribute("aria-label",label);
      btn.setAttribute("aria-controls","pair-rail");
      btn.setAttribute("aria-pressed","false");
    });
    if(selected){
      const i=p.tracks.findIndex(t=>t.url===selected.a.url);
      if(i<0||!same(selected,i)||i!==selected.i||items[i].pairButton!==selected.button||
        p.tracks[i].mix_outro!==selected.a.mix_outro||position(p,i+1).mix_intro!==selected.b.mix_intro){
        stop();
        pinned=selected=live=null;
      }else{
        items[i].pairButton.setAttribute("aria-pressed","true");
      }
    }
    lastKey=null;
    state(S);
  }
  function same(pair,i){
    return pair.a.url===position(list,i).url && pair.b.url===position(list,i+1).url;
  }
  function state(s){
    if(!list || !s || viewPl!==list.id || tab!=="lists" || !detail)return;
    const n=s.now;
    const key=JSON.stringify([s.instance,s.active,n?.eid,n?.url,s.transition_rev,s.upcoming?.[0]?.url,
      !!s.queue?.length,!!s.personal_queue?.length,s.crossfade_seconds,s.paused]);
    if(key===lastKey)return;
    if(!lastKey || s.crossfade_seconds!==selected?.secondsSetting)summary();
    lastKey=key;
    following=n?.kind==="playlist" && n.playlist_id===list.id ?
      list.tracks.findIndex(t=>t.url===n.url):-1;
    if(pinned)return;
    if(live?.eid_in!==n?.eid)live=null;
    if(live)return;
    if(selected?.eid && selected.eid===n?.eid && selected.i===following){
      selected.button.classList.toggle("listening",!s.paused);
      clock(n.elapsed||0);
      return;
    }
    // The engine advances to B at the first mixed sample. Keep showing
    // A → B until the actual overlap ends, even when the panel just opened.
    liveRequest?.abort();
    if(following<0 || !s.transition_rev || n.elapsed>40)return show(Math.max(0,following));
    const i=following===0?list.tracks.length-1:following-1;
    if(selected?.i!==i)show(following);
    const check=liveRequest=new AbortController();
    post("/api/cmd",{cmd:"transition_preview",instance:s.instance},false,check.signal).then(data=>{
      if(check.signal.aborted||pinned||!list)return;
      const r=data.preview;
      if(!data.ok || r?.eid_in!==n.eid || r.rev!==s.transition_rev || !r.envelope?.length ||
        r.playlist_out!==list.id || r.url_out!==list.tracks[i].url ||
        (S.now?.elapsed||0)>=(r.intro||0)+r.seconds)return show(following);
      live=r;
      show(i,true);
      clock(S.now?.elapsed||0);
    });
  }
  function clock(el){
    if(!selected||pinned)return;
    if(!live){
      if(selected.i===following && selected.report?.join!=null){
        const r=selected.report;
        selected.move?.(Math.max(0,el-r.join+(r.before||0)));
      }
      return;
    }
    const t=el-(live.intro||0);
    if(t>=live.seconds || t<-.5){
      live=null;
      show(Math.max(0,following),true);
    }else selected.move?.((live.before||0)+Math.max(0,t));
  }
  function choose(i){
    if(!list)return;
    rail().classList.add("expanded");
    liveRequest?.abort();
    live=null;
    show(i,true,true);
  }
  function show(i,force=false,play=false){
    if(!force && selected?.i===i && same(selected,i) && selected.next===isNext(selected))return;
    stop();
    selected?.button.setAttribute("aria-pressed","false");
    const a=position(list,i),b=position(list,i+1);
    const card=selected={a,b,i,button:rows[i].pairButton,secondsSetting:S.crossfade_seconds};
    card.next=isNext(card);
    card.button.setAttribute("aria-pressed","true");
    if(play)pinned=card;
    const expand=button(L("Показать переход","Show transition"),()=>rail().classList.add("expanded"),
      "pair-expand",icon("wave"),h("span",{class:"cut",text:a.title+" → "+b.title}),icon("up"));
    const hide=button(L("Свернуть","Collapse"),()=>{
      rail().classList.remove("expanded");
    },"pair-hide",icon("down"));
    card.content=h("div",{class:"pair-content"});
    rail().replaceChildren(expand,h("div",{class:"pair-title"},
      h("h2",{text:L("Переход","Transition")}),
      live?h("span",{class:"pair-live",text:L("Сейчас","Live")}):null,hide),card.content);
    if(live){draw(card,live);return;}
    pending(card,L("Подготовка перехода…","Preparing transition…"));
    if(play)load(card,true);
    else refresh=setTimeout(()=>load(card,false),250);
  }
  function label(track,bpm,when){
    const value=bpm || track.mix_bpm;
    return h("div",{class:"pair-track"},art(track.thumbnail),
      h("div",{class:"col",title:track.title},h("b",{class:"cut",text:track.title}),
        h("small",{class:"cut",text:[track.artist,when].filter(Boolean).join(" · ")})),
      value?h("span",{text:value+" BPM"}):null,
      track.mix_key?h("span",{class:"mix-key",text:track.mix_key}):null);
  }
  function pending(card,message,retry=false){
    card.content.replaceChildren(label(card.a),h("div",{class:"pair-wait",role:"status"},
      h("span",{text:message}),retry?button(L("Послушать","Listen"),()=>choose(card.i),
        "pair-listen",icon("play",true),L("Послушать","Listen")):null),label(card.b));
  }
  async function load(card,play,attempt=0){
    if(card!==selected)return;
    const controller=new AbortController();
    // Closing a panel may cancel its graph but must not stop playback.
    if(!play)request=controller;
    // Give normal preloading the first chance. Only a visible, playing
    // A → B may need a separate source lookup without a click.
    const active=card.next && !document.hidden && S.now?.playing && !S.paused &&
      (innerWidth>1050 || rail().classList.contains("expanded"));
    const cachedOnly=!play && !(attempt>0 && active);
    const res=await post("/api/cmd",{cmd:play?"play_transition":"mix_preview",pid:list.id,instance:S.instance,index:card.i,
      from:card.a.url,to:card.b.url,auto:cachedOnly},false,controller.signal);
    if(controller.signal.aborted||selected!==card)return;
    if(play)pinned=null;
    if(res.cancelled)return;
    if(res.busy && attempt<5){
      refresh=setTimeout(()=>load(card,play,attempt+1),650);
      return;
    }
    if(!res.ok || !res.preview?.envelope?.length){
      pending(card,res.pending && active?L("Готовим звук следующего перехода…","Preparing the next transition…"):
        res.pending?L("Нажмите «Авто», чтобы перейти к сведению.","Choose Auto to play this transition."):
        res.error||L("Переход пока недоступен","Transition unavailable"),true);
      if(!play && res.pending && card.next && attempt<8)
        refresh=setTimeout(()=>load(card,false,attempt+1),active?4500:15000);
      return;
    }
    if(play){
      card.eid=res.eid;
      card.button.classList.add("listening");
      lastKey=null;
    }
    draw(card,res.preview);
    if(play && S.now?.eid===card.eid)state(S);
  }
  function draw(card,r){
    card.report=r;
    if(card.i<list.tracks.length-1){
      const cut=(r.outro||0)+r.seconds*(r.tempo_ratio||1)+(r.intro||0);
      timings.set(timingKey(card.a,card.b),cut);
      summary();
    }
    const pre=r.before||0, duration=pre+r.seconds+(r.after||0);
    const canvas=h("canvas",{width:960,height:674,"aria-hidden":"true"});
    const cursor=h("span",{class:"pair-cursor"});
    const timeline=h("div",{class:"pair-chart"},canvas,cursor);
    const x=plot(canvas,r,duration);
    const time=h("output",{text:fmt(0)});
    const move=card.move=t=>{
      cursor.style.left=Math.min(100,Math.max(0,100*x(t)))+"%";
      time.textContent=fmt(t)+" / "+fmt(duration);
    };
    move(0);
    const controls=h("div",{class:"pair-controls"});
    controls.append(time);
    const parts=Studio.processing(r,seconds);
    const mixSource=r.mix_reference==="custom"?L("Spotify · вручную","Spotify · custom"):
      r.mix_reference==="auto"?L("Spotify · авто","Spotify · auto"):
      card.a.spotify_mix?.next?.to===card.b.spotify_mix?.id && card.a.spotify_mix?.next
        ? L("Luma · по записи","Luma · local audio") : null;
    const row=(name,value,cls)=>h("div",{class:"pair-setting "+(cls||"")},h("span",{text:name}),
      h("b",{text:value||L("Нет","None")}));
    const start=r.join??(card.a.duration?(card.a.duration-(r.outro||0)-r.seconds*(r.tempo_ratio||1)):null);
    const bpm=r.bpm_in||card.b.mix_bpm;
    const beats=bpm?r.seconds*bpm/60:0;
    const bars=r.matched && beats>=3.9 && Math.abs(beats/4-Math.round(beats/4))<.075
      ? " · ≈ "+Math.round(beats/4)+L(" такт."," bars"):"";
    const hint=live||card.eid?null:S.crossfade_seconds===0?L("Умное сведение выключено в настройках.","Smart crossfade is off in settings."):
      !pinned && following===card.i && (S.queue?.length || S.personal_queue?.length ||
        S.upcoming?.length && S.upcoming[0].url!==card.b.url)
        ?L("В очереди есть другие треки. Показана пара из плейлиста.","Other songs are queued. Showing playlist neighbors."):null;
    card.content.replaceChildren(
      label(card.a,r.bpm_out,start!=null?L("Сведение с ","Mix at ")+fmt(start):null),
      timeline,
      label(card.b,r.bpm_in,L("Вход с ","Starts at ")+seconds(r.intro||0)),
      controls,
      ...(mixSource ? [row(L("Разметка","Timing"),mixSource)] : []),
      row(L("Наложение","Overlap"),seconds(r.seconds)+bars),
      row(L("Громкость","Volume"),parts.curve||L("Плавный переход","Crossfade"),"pair-volume"),
      row(L("Эквалайзер","Equalizer"),parts.eq,"pair-eq"),
      row(L("Фильтр","Filter"),parts.filter && r.tone_match?parts.filter+L(" · по тембру"," · tone match"):parts.filter,"pair-filter"),
      row(L("Эффекты","Effects"),parts.effect),
      row(L("Луп","Loop"),parts.loop),
      row(L("Совпадение ритмов","Beat matching"),r.matched?L("Да","Yes"):L("Нет","No")),
      ...[parts.tail,parts.trim,parts.balance,hint].filter(Boolean).map(text=>h("small",{class:"pair-note",text})));
  }

  // Reserve the middle for the overlap. The shaded margins contain the
  // real lead-in and release, independently of the pre-roll duration.
  function plot(canvas,r,duration){
    const before=r.before||0, after=r.after||0;
    const left=before ? .11 : 0, right=after ? .89 : 1;
    const x=t=>t<before ? left*t/before :
      t<=before+r.seconds || !after ? left+(right-left)*(t-before)/r.seconds :
      right+(1-right)*(t-before-r.seconds)/after;
    const g=canvas.getContext?.("2d");
    if(!g)return x;
    const w=canvas.width, h=canvas.height, env=r.envelope;
    g.fillStyle="#ffffff08";
    g.fillRect(w*left,0,w*(right-left),h);
    if(r.matched && r.bpm_in){
      const count=r.seconds*r.bpm_in/60;
      // Follow the measured beat after an intro cut, including a partial first bar.
      const anchor=r.center_swap ? r.pivot+r.bass_width/2 : 0;
      for(let j=Math.ceil(-anchor*count);j<=Math.min((1-anchor)*count,80);j++){
        const at=anchor+j/count;
        g.fillStyle=j===0 && r.center_swap?"#ffcc6566":j%4?"#ffffff09":"#ffffff18";
        g.fillRect(w*(left+(right-left)*at),0,j===0 && r.center_swap?3:2,h);
      }
    }
    const scale=env.reduce((v,row)=>Math.max(v,...row.slice(0,4)),1);
    for(let i=0;i<2;i++){
      const y=h*(i ? .76 : .24), amp=h*.194;
      const bands=r.waveform?.[i];
      const data=bands || (i?r.incoming:r.outgoing)||[];
      g.fillStyle="#ffffff26";
      g.fillRect(0,y,w,1);
      data.forEach((v,k)=>{
        const a=w*x(duration*k/data.length), b=w*x(duration*(k+1)/data.length);
        const [low,mid,high]=bands?v:[0,v*255,0];
        let energy=low+mid+high;
        for(const [color,power] of [["#756ed0",high],[i?"#468e9d":"#bc7358",mid],[i?"#a3ebe3":"#ffcca3",low]]){
          const size=amp*energy/255;
          if(size>.5){
            g.fillStyle=color;
            g.fillRect(a,y-size,Math.max(1,b-a+.4),2*size);
          }
          energy-=power;
        }
      });
      const line=(index,color)=>{
        g.beginPath();
        env.forEach((row,k)=>{
          // A dry filter and flat EQ are on the waveform axis. Show the
          // bass fraction independently from the fader on the blue line.
          let offset=1-2*row[i]/scale;
          if(index===2){
            const gain=row[i];
            const ratio=gain>1e-5 ? row[i+2]/gain : (r.center_swap?0:1);
            offset=1-Math.max(0,Math.min(1,ratio));
          }else if(index===4){
            const high=i ? ["high_in","high_both","high_in_low_out"] :
              ["high_out","high_both","low_in_high_out","soft_high_out","air_out"];
            offset=(high.includes(r.filter_mode)?-1:1)*row[i+4];
          }
          g.lineTo(w*(left+(right-left)*k/(env.length-1)),y+amp*offset);
        });
        g.lineWidth=7;g.strokeStyle="#14131f91";g.stroke();
        g.lineWidth=4;g.strokeStyle=color;g.stroke();
      };
      if(r.bass)line(2,"#ffcc65");
      line(0,"#65caff");
      if(env.some(row=>row[4+i]>0))line(4,"#e899ff");
    }
    g.fillStyle="#ffffff24";g.fillRect(0,h/2,w,2);
    return x;
  }
  return {playlist,close,state,clock};
})();
