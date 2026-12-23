"use strict";
// Extra controls share Luma's dock, keyboard handling and settings writer.
const Studio = (() => {
  // Positive values enable Smart crossfade in existing profiles.
  const SMART_ON = 5;
  const DEFAULT_SWITCH_MS = 5000;
  const L = (ru,en) => PanelI18n.lang==="en" ? en : ru;
  const label = name => ({social:tr("Чат и рулетка"),viewers:tr("Блокировки зрителей"),fade:tr("Переходы между треками"),duck:tr("Приглушение при речи")})[name];
  const api = (cmd,extra={}) => post("/api/cmd",{cmd,instance:S?.instance,...extra});
  const section = (...children) => h("div",{class:"tool-group"},children);
  const hint = message => h("p",{class:"tool-hint",text:message});
  const heading = title => h("h3",{class:"tool-h",text:title});
  const button = (text,onclick,cls="gbtn") => h("button",{class:cls,text,onclick,type:"button"});
  const field = (title,el) => h("label",{class:"tool-field"},h("span",{text:title}),el);
  const box = (value,title,changed) => {
    const input=h("input",{type:"checkbox",onchange:()=>changed(input.checked,input)});
    input.checked=!!value;
    return h("label",{class:"check tool-check"},input,h("span",{text:title}));
  };
  function pick(opts,value,changed) {
    const el=h("select",{class:"inp",onchange:()=>changed(el.value,el)});
    el.append(...opts.map(([key,title])=>h("option",{value:key,text:title})));
    el.value=String(value??"");
    return el;
  }
  function input(value,limit,changed,attrs={}) {
    const el=h("input",{class:"inp",type:"text",maxlength:limit,autocomplete:"off",...attrs,oninput:()=>changed(el.value)});
    el.value=String(value ?? "");
    return el;
  }
  let prefs={}, sheetRequest=0, mixKey="", studioLang="", air=false, airKey="", airRequest=0, choiceId=null;
  const active = name=>sheet.open && sheet.dataset.view===name;
  function settings(s){
    prefs={...s};
    badges();
  }
  function badges(){
    const simple=prefs.switch_fade_ms??DEFAULT_SWITCH_MS;
    text("fade-badge",prefs.crossfade_seconds ? tr("Авто"):
      simple ? (simple/1000).toLocaleString(PanelI18n.lang)+L(" с"," s"):tr("Выкл."));
    text("duck-badge",prefs.ducking ? "−"+(prefs.ducking_reduction??12)+L(" дБ"," dB"):tr("Выкл."));
  }
  function change(key,value,el,delay=0){
    el.id="s-"+key;
    prefs[key]=value;
    queueEdit(el,key,value,delay);
    badges();
  }
  function slider(title,key,min,max,defaultValue,suffix,redraw,step=1){
    const value=prefs[key]??defaultValue;
    const format=v=>(step===100?(v/1000).toLocaleString(PanelI18n.lang):v)+suffix;
    const out=h("b",{text:format(value)});
    const range=h("input",{type:"range",min,max,step,"aria-label":title});
    range.value=value;
    const fill=()=>range.style.setProperty("--p",(Number(range.value)-min)/(max-min)*100+"%");
    fill();
    range.oninput=()=>{
      fill();
      out.textContent=format(range.value);
      change(key,Number(range.value),range,240);
      redraw?.();
    };
    return h("label",{class:"tool-range"},h("span",{text:title}),out,range);
  }
  function duckLabel(status){
    const ru={off:"Микрофон выключен",connecting:"Подключаю микрофон…",listening:"Слушаю микрофон",speaking:"Музыка приглушена",unavailable:"Нет доступа к микрофону"};
    const en={off:"Microphone off",connecting:"Connecting…",listening:"Listening",speaking:"Music ducked",unavailable:"Microphone unavailable"};
    const el=$("mic-live");
    if (el) {el.textContent=L(ru,en)[status]||"";el.dataset.mode=status||"";}
  }
  function duckTools(host){
    const devices=[...(prefs.input_devices||[])];
    if (prefs.ducking_device && !devices.includes(prefs.ducking_device)) devices.unshift(prefs.ducking_device);
    const enable=box(prefs.ducking,L("Приглушать, когда я говорю","Lower music while I speak"),(v,e)=>change("ducking",v,e));
    const select=pick([["",L("Системный микрофон","Default microphone")],...devices.map(d=>[d,d])],prefs.ducking_device,(v,e)=>change("ducking_device",v,e));
    host.replaceChildren(section(enable,h("div",{id:"mic-live",role:"status"}),select),
      section(slider(L("Порог речи","Speech threshold"),"ducking_threshold",-60,-10,-36,L(" дБ"," dB")),
        slider(L("Приглушить на","Reduce by"),"ducking_reduction",3,30,12,L(" дБ"," dB")),
        box(prefs.ducking_monitor,L("Также в наушниках","Also in headphones"),(v,e)=>change("ducking_monitor",v,e))),
      heading(L("Паузы в разговоре","Pauses in speech")),
      section(slider(L("Ждать тишины","Wait for silence"),"ducking_hold_ms",200,4000,1200,L(" с"," s"),null,100),
        slider(L("Вернуть громкость за","Fade music back in over"),"ducking_release_ms",100,3000,900,L(" с"," s"),null,100)),
      hint(L("В коротких паузах музыка остаётся тихой. Если вы продолжите говорить, отсчёт начнётся заново.","Music stays low during short pauses. Speaking again restarts the timer.")),
      hint(L("При одном выходе громкость меняется для всех. Luma измеряет уровень микрофона локально и не сохраняет голос.","A shared output affects everyone. Luma measures the microphone level locally without recording your voice.")));
    duckLabel(S?.ducking_status || prefs.ducking_status);
  }
  function plot(canvas,report,envelope,bass) {
    const ctx=canvas.getContext?.("2d");
    if(!ctx)return;
    const w=canvas.width, height=canvas.height, W=w*.78, left=w*.11;
    const scale=envelope.reduce((max,[a,b,x,y])=>Math.max(max,a,b,x,y),1);
    ctx.clearRect(0,0,w,height);
    ctx.fillStyle="#ffffff06";ctx.fillRect(left,0,W,height);
    for(let i=0;i<2;i++){
      const y=height*(i?.736:.264), a=report?.[i?"incoming":"outgoing"];
      ctx.fillStyle="#ffffff27";ctx.fillRect(0,y,w,1);
      if (a?.length) {
        // The analyzer already scaled both waveforms to their shared peak.
        for(let n=0;n<a.length;n++){
          const level=Math.min(1,a[n])*height*.115;
          ctx.fillStyle=i?"#91e5c992":"#ffb16d95";
          ctx.fillRect(left+n*W/a.length,y-level,W/a.length-2,Math.max(1,level*2));
        }
      }
      function line(color,channel) {
        ctx.beginPath();
        for(let j=0;j<envelope.length;j++){
          const t=j/(envelope.length-1), v=envelope[j][channel+i]/(channel===4?1:scale);
          ctx.lineTo(left+t*W,y+height*(.18-.36*v));
        }
        ctx.strokeStyle=color;ctx.lineWidth=4;ctx.stroke();
      }
      if(bass)line("#f6c650",2);
      line("#7bcbff",0);
      if(envelope.some(row=>row[4+i]>0)){
        ctx.setLineDash([12,8]);
        line("#ff9ee3",4);
        ctx.setLineDash([]);
      }
    }
  }
  let fadeKey="", fadeNodes=[];
  const transitionKey=s=>JSON.stringify([s?.instance,s?.transition_rev??s?.now?.eid]);
  async function refreshFade(host){
    const seq=++sheetRequest;
    fadeKey=transitionKey(S);
    const data=await api("transition_preview");
    if(seq!==sheetRequest||!active("fade"))return;
    // Keep the focused slider and any edits in place when a mix arrives.
    for(const node of fadeNodes)node.remove();
    fadeNodes=data.ok?transitionNodes(data.preview):[hint(data.error)];
    host.append(...fadeNodes);
  }
  function fadeTools(host) {
    const ms=prefs.switch_fade_ms??DEFAULT_SWITCH_MS;
    const smart=!!prefs.crossfade_seconds;
    const simple=box(ms>0,L("Плавная автосмена","Smooth automatic transitions"),(v,el)=>{
      change("switch_fade_ms",v?DEFAULT_SWITCH_MS:0,el);fadeTools(host);
    });
    const toggle=box(smart,tr("Умный кроссфейд"),(v,el)=>{
      change("crossfade_seconds",v?SMART_ON:0,el);fadeTools(host);
    });
    host.replaceChildren(
      section(simple,ms?slider(L("Длительность","Duration"),"switch_fade_ms",100,5000,DEFAULT_SWITCH_MS,L(" с"," s"),null,100):null),
      hint(L("Заказы зрителей звучат целиком. Кнопка «Далее» и команда скипа переключают сразу.",
        "Viewer requests play in full. Next and the chat skip command switch immediately.")),
      section(toggle,hint(smart
        ? L("Для личных треков Luma сама выбирает момент и длину перехода, громкость и обработку звука. Если ритмы подходят, совмещает доли. Длительность выше действует на остальные автосмены.",
            "For personal tracks Luma chooses timing, levels and processing, aligning beats when possible. The duration above applies to other automatic transitions.")
        : L("Включите, чтобы Luma подбирала переход для каждой пары личных треков.",
            "Enable to let Luma choose a transition for each pair of personal tracks."))),...fadeNodes);
  }
  function processing(report,time){
    const pick=(key,values)=>Object.hasOwn(values,key)?values[key]:null;
    const curve=pick(report.volume_mode,{
      drums:L("плавная смена по ударам барабана","drum-aligned crossfade"),
      phrase:L("длинное сведение по ритму","extended beat blend"),
      lead:L("место для вокала","room for the vocal"),
      carry:L("первый трек поддерживает тихое вступление","outgoing track under a quiet intro"),
      adaptive:L("громкость по уровню треков","level-matched blend"),
      slow:L("медленное затухание","slow crossfade"),
      smooth:L("плавное сведение","smooth crossfade"),
      overlap:L("перекрытие","overlap"),
      rise_fall:L("нарастание и затухание","rise and fade"),
      quick_in:L("быстрый вход с затуханием","quick entrance and fade"),
      quick_out:L("нарастание с коротким выходом","rise and short exit"),
      middle:L("быстрая смена в середине","quick switch at midpoint"),
      build:L("нарастание и быстрый выход","build and quick exit")
    });
    const eq=pick(report.eq_mode,{
      early:L("смена баса в начале","early bass swap"),
      middle:L("смена баса в середине","midpoint bass swap"),
      late:L("смена баса ближе к концу","late bass swap"),
      lead:L("смена баса до вокала","bass swap before the vocal"),
      three_band:L("трёхполосное затухание","three-band fade"),
      quick_cut:L("быстрый срез баса","quick bass cut"),
      smooth_cut:L("плавный срез баса","smooth bass cut"),
      bass_in:L("нарастание баса","bass fade-in"),
      bass_out:L("затухание баса","bass fade-out")
    });
    const filter=pick(report.filter_mode,{
      low_in:L("НЧ-фильтр на входе","low-pass entrance"),
      low_out:L("НЧ-фильтр на выходе","low-pass exit"),
      low_both:L("НЧ-фильтры","low-pass filters"),
      low_in_high_out:L("НЧ-фильтр на входе, ВЧ на выходе","low-pass entrance, high-pass exit"),
      high_in:L("ВЧ-фильтр на входе","high-pass entrance"),
      high_out:L("ВЧ-фильтр на выходе","high-pass exit"),
      high_both:L("ВЧ-фильтры","high-pass filters"),
      high_in_low_out:L("ВЧ-фильтр на входе, НЧ на выходе","high-pass entrance, low-pass exit"),
      soft_high_out:L("мягкий ВЧ-фильтр на выходе","gentle high-pass exit"),
      air_out:L("затухание верхних частот","treble tail")
    });
    const fx=/^(reverb|delay|echo)(?:_(half|three_quarter|one))?_(mid|cut|fade)$/.exec(report.effect);
    let effect="";
    if(fx){
      effect=({reverb:L("реверберация","reverb"),delay:L("дилей","delay"),echo:L("эхо","echo")})[fx[1]]+
        ({half:" ½",three_quarter:" ¾",one:" 1"}[fx[2]]||"")+
        ({mid:L(" до середины"," to midpoint"),cut:L(" с быстрым выходом"," with quick exit"),fade:L(" с затуханием"," with fade")})[fx[3]];
    }
    const beats=report.loop_beats;
    const loop=[1,2,4,8,16].includes(beats)
      ? L("луп на "+beats+(beats===1?" долю":beats<5?" доли":" долей"),beats+"-beat loop"):"";
    const tail=report.tail_seconds>0&&report.vocal_after>0
      ? L("тихий хвост после входа вокала ","soft tail after vocal entry ")+time(report.tail_seconds):"";
    const trim=Number.isFinite(report.contour_db)&&report.contour_db>0
      ? L("коррекция обоих треков до ","combined gain adjustment up to ")+
        report.contour_db.toLocaleString(PanelI18n.lang,{maximumFractionDigits:1})+L(" дБ"," dB"):"";
    const balance=Number.isFinite(report.balance_db)&&report.balance_db>0
      ? L("раздельная коррекция до ","individual gain adjustment up to ")+
        report.balance_db.toLocaleString(PanelI18n.lang,{maximumFractionDigits:1})+L(" дБ"," dB"):"";
    return {curve,tail,eq,filter,effect,loop,trim,balance};
  }
  function transitionParts(report,time){
    const parts=processing(report,time);
    return parts.curve?Object.values(parts).filter(Boolean).join(" · "):"";
  }
  function transitionNodes(report){
    const samples=report?.envelope;
    const recorded=Array.isArray(samples)&&samples.length>1&&samples.every(row=>
      Array.isArray(row)&&row.length>=6&&row.every(Number.isFinite)) ? samples : null;
    if(!recorded){
      return [hint(L("После первого сведения здесь появится график перехода.","A graph will appear here after the first mix."))];
    }
    const canvas=h("canvas",{class:"mix-plot",width:800,height:448,role:"img"});
    const filter=recorded.some(row=>row[4]>0||row[5]>0);
    const style={
      plain:L("плавная автосмена","smooth automatic transition"),
      smooth:L("плавное сведение","smooth blend"),
      release:L("ранний вход на затухании","early entrance over a fading outro"),
      swell:L("мягкий вход на нарастании","gradual entrance over a rising intro"),
      build:L("нарастание и выход через НЧ-фильтр","build and low-pass exit"),
      overlap:L("перекрытие с НЧ-фильтром на входе и ВЧ-фильтром на выходе","low-pass entrance and high-pass exit"),
      lead:L("затухание до вокала","fade before the vocal"),
      drums:L("сведение по ударам барабана","drum-aligned blend"),
      phrase:L("длинное сведение по ритму","extended beat blend"),
      highpass:L("перекрытие с ВЧ-фильтрами","high-pass overlap"),
      lowpass:L("перекрытие с НЧ-фильтрами","low-pass overlap")
    }[report?.style];
    const ratio=report?.tempo_ratio;
    const tempo=Number.isFinite(ratio)&&ratio>0&&Math.abs(ratio-1)>=.0005
      ? L(" · темп на выходе "," · outgoing tempo ")+(ratio-1).toLocaleString(PanelI18n.lang,
        {style:"percent",maximumFractionDigits:1,signDisplay:"exceptZero"}) : "";
    const bass=report.bass===true;
    plot(canvas,report,recorded,bass);
    const legend=L("Голубая линия — громкость","Blue shows volume")+
      (bass?L(", жёлтая — бас",", yellow shows bass"):"")+
      (filter?L(", пунктир — сила фильтра",", dashes show filter strength"):"")+".";
    canvas.setAttribute("aria-label",legend);
    const time=v=>Number(v).toLocaleString(PanelI18n.lang,{maximumFractionDigits:1})+L(" с"," s");
    const level=Number.isFinite(report.level_db)&&report.recovery_seconds>0
      ? L(" · вход "," · entrance ")+report.level_db.toLocaleString(PanelI18n.lang,
        {maximumFractionDigits:1,signDisplay:"exceptZero"})+L(" дБ · возврат за "," dB · restored over ")+time(report.recovery_seconds) : "";
    const processing=transitionParts(report,time)||style;
    const note=legend+" "+L("Последний переход","Last transition")+" · "+time(report.seconds)+
      (processing?" · "+processing:"")+(report.matched ? L(" · ритм совпал"," · beats aligned"):"")+tempo+level+
      (report.rhythmic_exit ? L(" · выход по ритму до затухания, конец −"," · beat exit before fade, outro −")+time(report.outro)
        :report.outro>=.05 ? L(" · конец −"," · outro −")+time(report.outro):"")+
      (report.musical_entry ? L(" · вход по ритму с "," · rhythmic entry at ")+time(report.intro)
        :report.intro>=.05 ? L(" · начало −"," · intro −")+time(report.intro):"");
    const song=(name,bpm)=>h("div",{class:"mix-caption"},h("span",{class:"cut",text:name}),bpm?h("b",{text:bpm+" BPM"}):null);
    return [song(report.title_out || L("Конец трека","Outgoing"),report.bpm_out),canvas,
      song(report.title_in || L("Следующий трек","Incoming"),report.bpm_in),hint(note)];
  }

  function defaults(){
    return {enabled:false,roulette:{playlist:"",avoid:5,reward:"",trigger:L("!рулетка","!spin"),points:false,donations:false},
      commands:[["track","!трек","!song"],["queue","!очередь","!queue"],["when","!когда","!when"],["link","!ссылка","!link"],["skip","!скип","!skip"]]
      .map(([action,ru,en])=>({name:L(ru,en),action,on:true,cooldown:10,access:action==="skip"?"mods":"all",reply:""}))};
  }
  function social(host,data,tw){
    const c=data.config?.commands ? data.config:defaults(),r=c.roulette;
    const note=hint(""),list=h("div"),status=h("div",{class:"status",role:"status"});
    const save=button(L("Сохранить","Save"),async()=>{
      save.disabled=true;
      const response=await api("interaction_save",{config:c,instance:data.instance});
      save.disabled=false;
      status.textContent=response.ok?L("Сохранено","Saved"):response.error;
      status.classList.toggle("err",!response.ok);
      if(response.ok){
        data.role_scopes=response.role_scopes;
        if(describe())status.textContent=L("Сохранено. Войдите в Twitch заново","Saved. Sign in to Twitch again");
      }
    },"pbtn");
    function describe(){
      const missing=data.role_scopes?.some(scope=>!tw?.role_scopes?.includes(scope));
      note.textContent=missing?L("Для проверки ролей сохраните настройки и войдите в Twitch заново. Сначала завершите заказы за баллы.","Save and sign in to Twitch again for role checks. Finish pending requests first.")
        : !c.enabled?L("Команды выключены. Рулетка работает независимо от чата.","Chat is off. Roulette works independently.")
        : !tw?.login?L("Сохраните настройки и войдите в Twitch для чтения и отправки сообщений.","Save and sign in to Twitch to read and send chat messages.")
        : !tw.chat_access?L("Сохраните настройки и заново войдите в Twitch, чтобы разрешить чтение и отправку сообщений. Сначала завершите заказы за баллы.","Save, finish pending point requests and sign in to Twitch again for chat access.")
        : tw.chat_online?L("Чат подключён","Chat connected"):L("Подключаю чат Twitch…","Connecting to Twitch chat…");
      return missing;
    }
    const rewards=[["",L("Команда в тексте заказа","Trigger in the request")],...(tw?.rewards||[]).map(t=>[t.id,t.title])];
    if(r.reward&&!rewards.some(([key])=>key===r.reward))rewards.push([r.reward,L("Награда недоступна","Reward unavailable")]);
    const playlists=[["",L("Выберите плейлист","Choose a playlist")],...data.lists.map(p=>[p.id,p.name+" · "+p.length])];
    const slots=[["track",L("Сейчас играет","Now playing")],["queue",L("Очередь","Queue")],["when",L("Ожидание заказа","My wait time")],
      ["link",L("Ссылка","Track link")],["skip",L("Пропустить","Skip")],["reply",L("Свой текст","Custom reply")]];
    const access=[["all",L("Все","Everyone")],["followers",L("Фолловеры","Followers")],["vip","VIP"],
      ["subscribers",L("Сабы","Subscribers")],["subs",L("Сабы и модераторы","Subs & mods")],
      ["mods",L("Модераторы","Moderators")],["owner",L("Только стример","Broadcaster only")]];
    function numberField(title,obj,key,fallback,min,max){
      return field(title,input(obj[key]??fallback,4,v=>obj[key]=v===""||Number(v)<min?null:Number(v),{type:"number",min,max,step:1}));
    }
    function audience(row,caption){
      const days=numberField(L("Минимум дней фолловинга","Minimum days following"),row,"follow_days",0,0,3650);
      const role=pick(access,row.access||"all",v=>{row.access=v;update();});
      function update(){days.classList.toggle("hidden",role.value!=="followers");}
      update();
      return h("div",{class:"chat-access"},field(caption,role),days);
    }
    const spinAccess=audience(r,L("Доступ за баллы","Points access"));
    spinAccess.classList.toggle("hidden",!r.points);
    function render(){
      list.replaceChildren(...c.commands.map((row,i)=>{
        const title=h("b",{class:"cut",text:row.name}),desc=h("small",{text:slots.find(([v])=>v===row.action)?.[1]});
        const options=h("div");
        function update(){
          const skip=row.action==="skip", voting=skip&&row.vote_percent>0;
          options.replaceChildren(audience(row,L("Доступ","Access")));
          if(skip){
            options.append(field(L("Пропуск","Skip mode"),pick([["direct",L("Сразу","Instant")],["vote",L("Голосование","Vote")]],voting?"vote":"direct",v=>{
              row.vote_percent=v==="vote"?25:0;
              if(v==="vote")row.vote_min??=2;
              update();
            })));
            if(voting)options.append(
              numberField(L("Доля зрителей, %","Viewers, %"),row,"vote_percent",25,1,100),
              numberField(L("Минимум голосов","Minimum votes"),row,"vote_min",2,2,1000),
              hint(L("Голосуют зрители с выбранным доступом, по одному разу за трек. Порог считаем от всего онлайна Twitch при первом голосе и округляем вверх. Пауза ограничивает только ответы.","Each eligible viewer gets one vote per track. The threshold uses the full Twitch audience at the first vote, rounded up. Cooldown limits replies only.")));
            options.append(hint(L("Пропуск действует и на оплаченные заказы.","Paid songs can be skipped too.")));
          }
          options.append(numberField(voting?L("Пауза ответов, с","Reply interval, s"):L("Пауза, сек","Cooldown, sec"),row,"cooldown",10,0,3600));
        }
        update();
        const actions=pick(slots,row.action,v=>{
          row.action=v;desc.textContent=slots.find(([k])=>k===v)[1];
          if(v==="skip")row.access="mods";
          update();
        });
        return h("details",{class:"chat-rule"},
          h("summary",{},title,desc),
          box(row.on,L("Включена","Enabled"),v=>row.on=v),
          field(L("Команда","Command"),input(row.name,32,v=>{row.name=v.trim();title.textContent=row.name;})),
          field(L("Действие","Action"),actions),options,
          input(row.reply,350,v=>row.reply=v,{placeholder:L("Свой ответ или оставить стандартный","Custom reply or use default")}),
          button(L("Удалить команду","Remove command"),()=>{c.commands.splice(i,1);render();},"remove-command"));
      }));
    }
    render();describe();
    const add=button(L("+ Добавить команду","+ Add command"),()=>{
      if(c.commands.length>=24)return;
      c.commands.push({name:"!",on:true,action:"reply",access:"all",cooldown:10,reply:""});
      render();list.lastChild.open=true;
    });
    const signIn=button(L("Настроить Twitch","Twitch settings"),async()=>{
      if(c.enabled||r.points){
        const r=await api("interaction_save",{config:c,instance:data.instance});
        if(!r.ok)return toast(r.error);
      }
      openSheet("tw");
    },"tint");
    host.replaceChildren(heading(L("Музыкальная рулетка","Music roulette")),
      hint(L("Случайная песня из вашего плейлиста. Действуют фильтры заказов и суммы из правил донатов.","Pick a random song from a playlist. Request filters and donation amounts apply.")),
      section(pick(playlists,r.playlist,v=>r.playlist=v),
        box(r.points,L("За баллы Twitch","Channel Points"),v=>{r.points=v;spinAccess.classList.toggle("hidden",!v);}),
        spinAccess,
        field(L("Награда","Reward"),pick(rewards,r.reward,v=>r.reward=v)),
        box(r.donations,L("За донат","Donations"),v=>r.donations=v),
        field(L("Команда рулетки","Spin command"),input(r.trigger,32,v=>r.trigger=v.trim())),
        field(L("Избегать последних треков","Avoid last tracks"),input(r.avoid,3,v=>r.avoid=Number(v),{type:"number",min:0,max:100}))),
      hint(L("Роли Twitch действуют только для баллов. Для доната отправьте команду без названия песни.","Twitch roles apply only to points. For a donation, use just the spin command.")),
      heading(L("Команды чата Twitch","Twitch chat commands")),
      section(box(c.enabled,L("Отвечать в чате от моего имени","Reply in chat as me"),v=>{c.enabled=v;describe();}),note,signIn),
      list,add,hint(L("Подстановки в ответах","Reply placeholders")+" · {user}, {title}, {artist}, {link}, {count}, {queue}, {position}, {eta}"),
      h("div",{class:"tool-save"},status,save));
  }
  function viewers(host,data){
    const title=L("Разрешить заказы","Allow requests");
    const name=input("",100,()=>{},{placeholder:L("Ник на всех площадках","Name on all platforms")});
    const rows=data.bans.map(b=>{
      const until=b.until?L("До ","Until ")+new Date(b.until*1000).toLocaleString(PanelI18n.lang):L("Бессрочно","Permanent");
      return h("li",{class:"item"},h("div",{class:"it"},h("b",{text:b.name}),h("div",{class:"s",text:(b.source==="*"?L("Все площадки","All services"):b.source)+" · "+until})),
        button(L("Снять","Unblock"),async()=>{
          const r=await api("user_unban",{instance:data.instance,key:b.key});
          if(!r.ok)return toast(r.error);
          if(active("viewers"))viewers(host,r);
        },"tint"));
    });
    host.replaceChildren(h("div",{class:"field"},name,button(L("Ограничить","Restrict"),()=>{
      if(name.value.trim())restrict(name.value.trim(),{instance:data.instance,name:name.value.trim()});
    },"pbtn")),hint(L("Блокируются новые заказы. Для Twitch из истории учитывается ID, для донатов — имя на площадке. Донат не возвращается автоматически.","Blocks new requests. History uses a Twitch ID when available, or a donor name on the service. Donations aren't automatically refunded.")),
      heading(title+" · "+rows.length),h("ul",{class:"list"},rows.length?rows:hint(L("Блокировок нет","No restrictions"))));
  }
  function restrict(user,ref){
    const save=async minutes=>{
      const r=await cmd("user_ban",{...ref,minutes});
      if(!r.ok)return;
      if(active("viewers"))viewers($("extra-tools"),r);
      toast(L("Заказы ограничены · ","Requests restricted · ")+user);
    };
    const custom=input(30,6,()=>{},{type:"number",min:1,max:525600,"aria-label":L("Минуты","Minutes")});
    openMenu(user,[
      ...[[10,L("Мут на 10 минут","Mute for 10 minutes")],[60,L("Мут на час","Mute for an hour")],[1440,L("Мут на сутки","Mute for a day")]]
        .map(([n,title])=>choice("user",title,()=>save(n))),
      h("div",{class:"field"},custom,button(L("Минут","Minutes"),()=>{
        const n=Number(custom.value);
        if(Number.isInteger(n)&&n>=1&&n<=525600){menu.close();save(n);}
      })),
      choice("ban",L("Запретить заказы навсегда","Block requests permanently"),()=>save(0),true),
      choice("user",tr("Блокировки зрителей"),()=>openSheet("viewers"))]);
  }
  function viewer(row,instance){
    return h("button",{class:"viewer-link",title:tr("Ограничить заказы зрителя"),onclick:()=>restrict(row.user,{hid:row.id,instance})},icon("user"),row.user);
  }
  function block(row,instance){
    const title=row.blocked?L("Убрать из стоп-листа","Unblock song"):L("В стоп-лист","Block song");
    return h("button",{class:"heart stop"+(row.blocked?" on":""),title,"aria-label":title,onclick:async()=>{
      const result=await cmd(row.blocked?"bl_remove":"bl_add",{instance,hid:row.id});
      if(result.ok)loadHistory();
    }},icon("ban"));
  }
  async function open(name){
    const host=$("extra-tools");
    if(name==="fade"){
      fadeNodes=[hint(tr("Загрузка…"))];
      fadeTools(host);
      return refreshFade(host);
    }
    const seq=++sheetRequest;
    host.replaceChildren(hint(tr("Загрузка…")));
    if(name==="duck")return duckTools(host);
    const [data,tw]=await Promise.all([api("interaction"),name==="social"?read("/api/twitch").catch(()=>null):null]);
    if(seq!==sheetRequest||!active(name))return;
    if(!data.ok)return host.replaceChildren(hint(data.error));
    if(name==="social")social(host,data,tw);
    if(name==="viewers")viewers(host,data);
  }
  function waits(items,shift=0){
    const rows=$("queue").children;
    items.forEach((item,i)=>{
      const row=rows[i];
      if(!row || item.kind==="test" || !Object.hasOwn(item,"eta"))return;
      if(!row.etaLabel){
        row.etaLabel=h("span",{class:"waiting"});
        row.children[1]?.append(row.etaLabel);
      }
      const n=item.eta==null?null:Math.max(0,item.eta-shift);
      const title=n==null?L("Ожидание —","ETA —"):n<=1?L("Следующий","Up next"):L("Через ≈ ","In ≈ ")+fmt(Math.ceil(n));
      if(row.etaLabel.textContent!==title)row.etaLabel.textContent=title;
    });
  }
  function jam(result,instance){
    const start=$("jam-loop");
    start.classList.remove("hidden");
    start.disabled=false;
    start.onclick=async()=>{
      start.disabled=true;
      const r=await cmd("mix_start",{instance,search_id:result.search_id});
      if(r.ok && S?.instance===instance) {
        menu.close();
        toast(L("Бесконечный джем включён","Endless Jam started"));
      }
      start.disabled=false;
    };
  }
  function showJam(s){
    const k=JSON.stringify([s.instance,s.mix,PanelI18n.lang]);
    if(k===mixKey)return;
    mixKey=k;
    const slot=$("mix-running");
    slot.classList.toggle("hidden",!s.mix);
    if(!s.mix)return;
    const msg=s.mix.retry ? L("Попробую найти ещё треки","Retrying recommendations") : tr("Бесконечный джем");
    slot.replaceChildren(icon("jam"),h("div",{class:"it"},h("b",{text:msg}),h("small",{class:"cut",text:s.mix.title})),
      button(L("Стоп","Stop"),()=>cmd("mix_stop",{epoch:s.mix.epoch,instance:s.instance}),"tint"));
  }
  // Camelot numbers run in fifths from A minor / C major at number 8.
  const notes={
    ru:["До","До♯","Ре","Ми♭","Ми","Фа","Фа♯","Соль","Ля♭","Ля","Си♭","Си"],
    en:["C","C♯","D","E♭","E","F","F♯","G","A♭","A","B♭","B"]
  };
  function keyName(code){
    const key=/^(1[0-2]|[1-9])([AB])$/.exec(code);
    if(!key)return "";
    const minor=key[2]==="A",index=(7*Number(key[1])+(minor?1:4))%12;
    const note=notes[PanelI18n.lang][index];
    return note+(minor?L(" минор"," minor"):L(" мажор"," major"));
  }
  function mixFacts(t){
    const metric=(label,value,extra,title)=>h("span",{title},h("small",{text:label}),h("span",{},value,extra));
    const tempo=t.mix_bpm?metric(L("Темп","Tempo"),t.mix_bpm+" BPM"):null;
    const key=keyName(t.mix_key);
    const pitch=key?metric(L("Тональность","Key"),key,
      h("span",{class:"mix-key",text:t.mix_key,title:L("Код Camelot","Camelot code")})):null;
    const edge=(label,value,title)=>Number.isFinite(value)&&value>=0
      ? metric(label,String(value).replace(".",L(",","."))+L(" с"," s"),null,title)
      : metric(label,"—",null,L("Нет данных о тихом участке","Quiet section not measured"));
    const intro=edge(L("Начало","Intro"),t.mix_intro,L("Примерная длина тихого вступления. Умное сведение может выбрать удар рядом с этой отметкой или сохранить вступление. Фактический вход показан на графике перехода.","Estimated quiet intro. Smart crossfade can use a beat near this point or keep the intro. The transition graph shows the actual entry."));
    const outro=edge(L("Конец","Outro"),t.mix_outro,L("Оценка тихой концовки. Перед переходом Luma проверяет оба канала.","Estimated quiet outro. Luma checks both channels before the transition."));
    return h("span",{class:"mix-facts",role:"group","aria-label":L("Анализ трека","Track analysis")},tempo,pitch,intro,outro);
  }
  let jobSeq=0,jobTimer,jobPid="";
  function leavePlaylist(){
    jobPid="";
    jobSeq++;
    clearTimeout(jobTimer);
  }
  function mixTime(seconds){
    if(!(seconds>0))return L("Оцениваем время…","Estimating time…");
    const end=new Date(Date.now()+seconds*1000);
    const clock=end.toLocaleTimeString(PanelI18n.lang,{hour:"2-digit",minute:"2-digit",hourCycle:"h23"});
    const minutes=Math.ceil(seconds/60);
    const left=seconds<60 ? seconds+L(" с"," s") :
      (minutes>=60?Math.floor(minutes/60)+L(" ч"," h"):"")+
      (minutes%60?(minutes>=60?" ":"")+minutes%60+L(" мин"," min"):"");
    return L("Примерно до "+clock+" · ещё "+left,"Around "+clock+" · "+left+" left");
  }
  function playlist(p){
    const root=$("mix-order");
    const on=!!p.smart_mix;
    root.classList.toggle("hidden",!on&&p.tracks.length<2);
    if(!on&&p.tracks.length<2){leavePlaylist();return;}
    const pid=p.id,instance=S?.instance;
    const stamp=JSON.stringify([instance,pid,PanelI18n.lang,p.tracks.length,on]);
    if(stamp===jobPid)return;
    // Restoring the original order keeps the measurements, even for
    // playlists where some silent or unavailable tracks were skipped.
    const measured=p.tracks.some(t=>Number.isFinite(t.mix_intro)||Number.isFinite(t.mix_outro));
    jobPid=stamp;
    const seq=++jobSeq;
    clearTimeout(jobTimer);
    const restoreFocus=root.contains?.(document.activeElement);
    const status=hint(""),controls=h("div",{class:"field"});
    status.id="mix-help";
    status.setAttribute("role","status");
    root.replaceChildren(controls,status);
    const ready=()=>seq===jobSeq&&S?.instance===instance&&viewPl===pid&&detail;
    let lastJob=null,request=0;
    const toggle=h("button",{type:"button",class:"mix-toggle",role:"switch","aria-checked":String(on),
      "aria-describedby":"mix-help",onclick:()=>{
        if(!ready()||toggle.disabled)return;
        toggle.disabled=true;
        status.textContent=on?L("Возвращаем исходный порядок…","Restoring original order…"):L("Готовим микс…","Preparing mix…");
        return run(on?"harmonic_off":"harmonic_start");
      }},icon("wave"),h("span",{text:L("Умный микс","Smart mix")}),h("span",{class:"mix-switch","aria-hidden":"true"}));
    function showSwitch(message){
      const focused=controls.contains?.(document.activeElement);
      if(controls.firstChild!==toggle)controls.replaceChildren(toggle);
      toggle.disabled=false;
      if(focused)toggle.focus({preventScroll:true});
      status.classList.remove("mix-eta");
      status.textContent=message||(on
        ?L("Выключите, чтобы вернуть исходный порядок.","Turn off to restore the original order.")
        :L("Расставит треки по темпу, тональности и звучанию.","Matches tracks by tempo, key and sound."));
      if(on&&!message&&!S.crossfade_seconds&&!edits.has("crossfade_seconds")){
        const enable=button(L("Включить умный кроссфейд","Enable Smart crossfade"),async()=>{
          if(!ready()||enable.disabled)return;
          enable.disabled=true;
          const result=await post("/api/settings",{instance,crossfade_seconds:SMART_ON});
          if(!ready())return;
          if(!result.ok){enable.disabled=false;toast(result.error);return;}
          enable.remove();
          toast(L("Кроссфейд включён","Crossfade enabled"));
          tick();
        },"tint");
        status.append(" ",enable);
      }
    }
    const count=h("span"),percent=h("b"),estimate=h("span");
    const progress=h("progress",{"aria-label":L("Анализ плейлиста","Playlist analysis")});
    const meter=h("div",{class:"mix-meter"},h("div",{class:"mix-count"},count,percent),progress);
    const cancel=h("button",{type:"button",class:"gbtn mix-cancel",onclick:()=>{
      if(cancel.disabled||!ready())return;
      cancel.disabled=true;
      return run("harmonic_cancel",lastJob);
    }},icon("x"),tr("Отмена"));
    function poll(delay=1000){
      jobTimer=setTimeout(()=>{if(ready()&&tab==="lists"&&detail)run("harmonic_status");else jobPid="";},delay);
    }
    async function run(action,job){
      clearTimeout(jobTimer);
      const current=++request;
      const res=action==="harmonic_status"?await read("/api/harmonic").catch(()=>null):await api(action,{instance,pid,job});
      if(!ready()||current!==request)return;
      if(!res || (action==="harmonic_cancel"&&!res.state)){
        cancel.disabled=false;
        if(res?.error)toast(res.error);
        if(lastJob!==null)poll();
        return;
      }
      if(action==="harmonic_off"){
        if(res.ok)await loadLibrary();
        if(ready())showSwitch(res.error);
        return;
      }
      if(res.state==="running") {
        const other=res.pid && res.pid!==pid;
        if(other&&(on||measured)){
          if(!on)showSwitch(L("Используем сохранённые замеры. Треки без замеров останутся в конце.",
            "Uses saved measurements. Unmeasured tracks stay at the end."));
          else if(lastJob!==null)showSwitch();
          lastJob=null;
          return;
        }
        if(lastJob!==res.job){
          lastJob=res.job;
          const action=other?button(L("Открыть","Open"),()=>openPlaylist(res.pid),"gbtn mix-open"):cancel;
          controls.replaceChildren(meter,action);
          status.replaceChildren(icon("clock"),estimate);
          status.classList.add("mix-eta");
        }
        const total=Math.max(1,res.total),done=res.processed;
        const ratio=100*done/total;
        count.textContent=other?L("Другой плейлист","Other playlist"):
          done>=total?L("Умный микс","Smart mix"):L("Анализ","Analysis")+" · "+done+" / "+total;
        percent.textContent=done>0 && ratio<.1 ? L("<0,1%","<0.1%") :
          Math.min(done<total?99.9:100,ratio).toLocaleString(PanelI18n.lang,{maximumFractionDigits:1})+"%";
        progress.max=total;
        if(done)progress.value=done;else progress.removeAttribute("value");
        cancel.disabled=!!res.result_pid;
        estimate.textContent=res.result_pid?L("Сохраняем плейлист…","Saving playlist…"):
          done>=total?L("Собираем микс…","Arranging tracks…"):mixTime(res.eta_seconds);
        poll(action==="harmonic_start"?100:1000);
        return;
      }
      // Only the library owns the switch. An old completed job can still
      // be reported after the user has restored the original order.
      if(!on&&res.state==="done"&&res.result_pid===pid&&(lastJob===res.job||action==="harmonic_start")){
        await loadLibrary();
        if(!ready()||current!==request)return;
      }
      if(lastJob!==null||action!=="harmonic_status"||res.state==="error"&&res.pid===pid){
        const cancelled=res.state==="cancelled"&&res.pid===pid;
        showSwitch(cancelled?L("Анализ отменён","Analysis canceled"):res.error);
      }
      lastJob=null;
    }
    showSwitch();
    if(restoreFocus)toggle.focus({preventScroll:true});
    run("harmonic_status");
  }
  const stamp=t=>new Date(t*1000).toLocaleString(PanelI18n.lang,{year:"numeric",month:"short",day:"numeric",hour:"2-digit",minute:"2-digit"});
  function duration(n){
    n=Math.floor(n||0);
    return n>=3600?Math.floor(n/3600)+L(" ч ","h ")+Math.floor(n%3600/60)+L(" мин","m"):fmt(n);
  }
  function wrapped(s){
    const canvas=h("canvas",{class:"wrapped",width:1080,height:1350,role:"img","aria-label":"Luma Wrapped · "+stamp(s.started)});
    const g=canvas.getContext?.("2d");
    if(!g)return canvas;
    const gradient=g.createLinearGradient(0,0,1080,1350);
    gradient.addColorStop(0,"#331859");gradient.addColorStop(.52,"#180e31");gradient.addColorStop(1,"#0e122a");
    g.fillStyle=gradient;g.fillRect(0,0,1080,1350);
    // A fan of grooves, with spacing driven by the track count.
    g.save();g.translate(951,117);g.rotate(-.56);
    for(let i=0;i<36;i++){
      g.beginPath();g.ellipse(0,0,95+i*9,54+i*4+Math.sin(i*.18+s.count)*13,0,0,Math.PI*2);
      g.strokeStyle=i%6===0?"#faaa85":"#b691ff88";g.lineWidth=i%6===0?4:2;g.stroke();
    }
    g.restore();
    const write=(t,x,y,size,color="#fff",weight=650,max=936)=>{
      g.fillStyle=color;g.font=weight+" "+size+"px Segoe UI, sans-serif";
      let txt=String(t??""),chars=Array.from(txt);
      if(g.measureText(txt).width>max){
        while(chars.length>1&&g.measureText(chars.join("")+"…").width>max)chars.pop();
        txt=chars.join("")+"…";
      }
      g.fillText(txt,x,y);
    };
    write("Luma",69,105,63,"#e4d7ff",700);
    write("Wrapped",65,229,112,"#ffffff",800);
    write(stamp(s.started),74,306,36,"#d1bee9",450);
    [[s.count,L("треков","tracks")],[duration(s.seconds),L("музыки","music")],[s.requests,L("заказов","requests")]].forEach(([value,title],i)=>{
      const x=[72,358,812][i];
      write(value,x,470,i===1?61:84,i===1?"#ffbb96":"#c3a2ff",750,i===1?442:228);
      write(title,x,522,35,"#ebdcff",450);
    });
    write(L("Треки эфира","Top tracks"),72,636,47);
    (s.top_tracks||[]).slice(0,5).forEach((t,i)=>{
      write("0"+(i+1),74,717+i*67,32,"#b494ed");
      write(t.title,155,717+i*67,36,"#ffffff",610,727);
      write("×"+t.count,931,717+i*67,35,"#ffbe99");
    });
    g.fillStyle="#ffffff30";g.fillRect(72,1046,936,2);
    write(L("Артист эфира","Top artist"),72,1123,32,"#ccafea",480);
    write(s.artist||"—",72,1190,45,"#fff",700,450);
    write(L("Больше всего заказов","Top requester"),568,1123,32,"#ccafea",480);
    write(s.top_user||"—",568,1190,45,"#fff",700,434);
    write("LUMA   /   "+L("МУЗЫКА ЭФИРА","STREAM SOUNDTRACK"),72,1300,24,"#b094dc",620);
    return canvas;
  }
  let showSongs=false,chosenStream=null;
  function showStream(data){
    const host=$("airtime"), sessions=data.sessions||[];
    host.replaceChildren();
    if(data.error)host.append(hint(data.error));
    if(data.streaming==null){
      host.append(section(heading("Luma Bridge"),hint(S?.bridge?.online?
        L("Обновите Bridge при закрытом OBS, чтобы Luma видела начало эфира.","Update Bridge with OBS closed to detect the stream."):
        L("Bridge сам определяет начало и конец эфира. Если он установлен, запустите OBS.","Bridge detects stream start and end. If installed, open OBS.")),
        S?.bridge?.online ? hint(L("Оставьте Luma открытой и перезапустите OBS после эфира.","Leave Luma open and restart OBS after your stream.")) :
          button(S?.bridge?.installed?L("Проверить Bridge","Check Bridge"):L("Установить Bridge","Install Bridge"),()=>bridgePrompt("history"))));
    }else if(!sessions.length){
      host.append(hint(data.streaming?L("Эфир идёт. Включите музыку.","Live. Start playing music."):L("После начала трансляции в OBS музыка появится здесь автоматически.","Music appears here automatically when you go live in OBS.")));
    }
    const s=sessions.find(x=>x.id===choiceId)||sessions[0];
    if(!s)return;
    chosenStream=s;
    const nav=pick(sessions.map(x=>[x.id,(x.ended==null?"● ":"")+stamp(x.started)]),s.id,id=>{choiceId=id;showStream(data);});
    nav.setAttribute("aria-label",L("Выбрать эфир","Select stream"));
    const instance=data.instance;
    const save=button(s.playlist_id ? L("Обновить плейлист","Update playlist"):L("Сохранить в плейлист","Save as playlist"),async()=>{
      save.disabled=true;
      const r=await cmd("airtime_save",{instance,session:s.id,name:L("Эфир · ","Stream · ")+stamp(s.started)});
      save.disabled=false;
      if(r.ok){
        toast(L("Треков добавлено · ","Tracks added · ")+r.added);
        s.playlist_id=r.id;showStream(data);
      }
    },"pbtn");
    save.disabled=!s.count;
    host.append(nav,hint([trackCount(s.count),duration(s.seconds),L("Заказов ","Requests ")+s.requests,L("За донаты ","Donations ")+s.donations].join(" · ")),
      h("div",{class:"stream-actions"},save,s.playlist_id?button(L("Открыть","Open"),()=>openPlaylist(s.playlist_id)):null,
        button(showSongs?"Luma Wrapped":L("Все треки","All tracks"),()=>{showSongs=!showSongs;showStream(data);})));
    if(!s.count)return;
    if(!showSongs){
      const cover=wrapped(s);
      const download=button(L("Сохранить PNG","Save PNG"),async()=>{
        download.disabled=true;
        try{
          const blob=await new Promise(resolve=>cover.toBlob(resolve,"image/png"));
          if(!blob)throw Error(L("Не удалось создать PNG","Could not render PNG"));
          const res=await fetch("/api/wrapped?instance="+instance+"&session="+encodeURIComponent(s.id),
            {method:"POST",headers:{"X-Luma":"1"},body:blob});
          if(!res.ok)throw Error(tr("Ошибка запроса ({0})",res.status));
          const r=await res.json();
          if(!r.ok)throw Error(r.error);
          result.textContent=r.path;
        }catch(e){toast(e.message);}finally{download.disabled=false;}
      },"pbtn");
      const result=hint("");
      host.append(h("div",{class:"wrapped-box"},cover,download,result));
    }else{
      const list=h("ul",{class:"list"});
      host.append(list);
      api("airtime_tracks",{instance,session:s.id}).then(r=>{
        if(!r.ok)return list.append(hint(r.error));
        if(s!==chosenStream)return;
        list.replaceChildren(...r.tracks.map((t,index)=>historyRow(t,{instance,session:s.id,index},[
          h("div",{class:"it"},h("div",{class:"t",text:t.title}),h("div",{class:"s",text:[t.artist,t.user,when(t.time)].filter(Boolean).join(" · ")})),
          h("small",{text:duration(t.seconds)})])));
      });
    }
  }
  async function history(force=false){
    $("hist-list").classList.toggle("hidden",air);
    $("airtime").classList.toggle("hidden",!air);
    $("air-tab").setAttribute("aria-pressed",String(air));
    $("orders-tab").setAttribute("aria-pressed",String(!air));
    if(!air||tab!=="hist"||S?.instance==null)return;
    const key=JSON.stringify([S.instance,S.airtime_rev,S.rev,S.bridge?.streaming,PanelI18n.lang]);
    if(key===airKey&&!force)return;
    airKey=key;
    const seq=++airRequest;
    const data=await api("airtime");
    if(seq!==airRequest||!air||data.instance!==S?.instance&&data.ok)return;
    if(!data.sessions)return $("airtime").replaceChildren(hint(data.error));
    showStream(data);
  }
  function state(s){
    if(air&&tab==="hist")history();
    if(active("duck"))duckLabel(s.ducking_status);
    showJam(s);
    if(studioLang!==PanelI18n.lang){
      studioLang=PanelI18n.lang;
      badges();
      if(sheet.open&&label(sheet.dataset.view)&&sheet.dataset.view!=="social")open(sheet.dataset.view);
    }
    if(active("fade")&&transitionKey(s)!==fadeKey)refreshFade($("extra-tools"));
  }
  function init(){
    $("air-tab").onclick=()=>{air=true;return history(true);};
    $("orders-tab").onclick=()=>{air=false;history();};
    $("users-tab").onclick=$("ban-viewers").onclick=()=>openSheet("viewers");
    for(const name of ["social","fade","duck"])$("open-"+name).onclick=()=>openSheet(name);
  }
  return {init,settings,state,history,label,open,playlist,leavePlaylist,mixFacts,keyName,jam,waits,restrict,viewer,block,processing};
})();
