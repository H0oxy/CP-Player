// The viewer and dock preview mount one design each. Gallery samples are created on first use.
// All template strings are static. Titles and requester names enter via textContent.
const WidgetThemes = (() => {
  const names = ["panorama", "poster", "orbit", "ticket", "cassette", "xp"];
  // The title bar stays mounted when the XP notification replaces the track.
  const xpHead = `<div class="xpHead" aria-hidden="true">
    <svg viewBox="0 0 20 20" class="xpDisc" shape-rendering="crispEdges">
      <path fill="#12396f" d="M5 3h7v1h2v2h2v8h-2v2h-2v2H5v-1H3v-2H1V7h1V5h3z"/>
      <circle cx="8" cy="10" r="7" fill="#c6e8fa"/><path fill="#789ace" d="M2 14l6-4 4 5-2 2H6zM3 5l5 5V3H6z"/>
      <path fill="#fff" d="M1 9l2-4 5 5zm7 1 4-6 3 4z"/><circle cx="8" cy="10" r="2" fill="#3161a4"/>
      <path fill="#642514" d="M12 5l7-3v12l-2 2h-3v-4h3V7l-4 2v7l-2 2H7v-4h5z"/>
      <path fill="#ffb128" d="M12 5l6-3v12h-3v-2h2V6l-4 2v8H8v-2h4z"/>
      <path fill="#fff8b6" d="M12 5l6-3v1l-6 3zM8 14h3v1H8z"/>
    </svg>
    <b>Luma</b><div class="xpKeys"><i></i><i></i><i></i></div>
  </div>`;
  const xpInfo = `<div class="xpInfo">
    <img class="pCover" data-cover alt="">
    <div class="pText"><div class="title"></div><div class="artist"></div></div>
    <div class="eq" data-bars="6"></div>
    <div class="xpStatus"><i class="xpPlay"></i><div class="track"><i></i></div><span data-counter>0:00</span></div>
  </div>`;
  const ticket = `<div class="pass">
    <div class="ticketPrint"><img data-cover alt="">
      <div class="pText"><div class="title"></div><div class="artist"></div></div>
      <div class="eq" data-bars="6"></div><div class="track"><i></i></div>
    </div>
    <div class="stub"><svg viewBox="0 0 32 32" aria-hidden="true">
      <path d="M13 0h6l-1 10 7-8 5 5-8 7 10-1v6l-10-1 8 7-5 5-7-8 1 10h-6l1-10-7 8-5-5 8-7-10 1v-6l10 1-8-7 5-5 7 8Z"/>
    </svg><span data-counter>0:00</span></div></div>`;
  const panorama = `<div class="landscape">
    <img data-cover alt="">
    <div class="horizon">
      <div class="title"></div><div class="artist"></div>
      <div class="skyline"><div data-bars="ribbon">
        <svg viewBox="0 0 300 44" preserveAspectRatio="none" aria-hidden="true"><path/><path/><path/></svg>
      </div><span data-counter>0:00</span></div>
    </div>
  </div>`;
  const expanded = [
    '<div class="w panorama">'+panorama+'<div class="notice"></div></div>',
    `<div class="w poster">
    <img class="stack far" data-upcoming="1" hidden alt=""><img class="stack near" data-upcoming="0" hidden alt="">
    <div class="vcover">
      <img class="artwork" data-cover alt="">
      <div class="shade"></div>
      <div class="sticker" data-counter>0:00</div>
      <div class="caption"><div class="title"></div><div class="artist"></div><div class="eq" data-bars="41"></div></div>
    </div>
    <div class="notice"></div>
   </div>`,
    `<div class="w orbit">
    <div class="sphere">
     <div class="aura"></div><div class="radial" data-bars="54"></div>
     <div class="orbArt"><img data-cover alt=""></div>
     <svg class="arc" viewBox="0 0 140 140"><circle cx="70" cy="70" r="66"/><circle class="progress" cx="70" cy="70" r="66" pathLength="1"/></svg>
     <div class="planet"></div>
    </div>
    <div class="orbitText"><div class="title"></div><div class="artist"></div></div>
    <div class="notice"></div>
   </div>`,
    `<div class="w ticket">${ticket}<div class="notice"></div></div>`,
    `<div class="w cassette">
    <div class="case">
     <i class="screw"></i><i class="screw"></i><i class="screw"></i><i class="screw"></i>
     <div class="label">
      <div class="paper">
       <img data-cover alt="">
       <div class="ink"><div class="title"></div><div class="artist"></div></div>
       <span class="side">A</span>
      </div>
      <div class="notice"></div>
      <div class="window">
        <div class="reel left"><i></i></div><div class="reel right"><i></i></div>
        <div class="counter" data-counter>0:00</div>
      </div>
     </div>
     <div class="bridge"><i></i><i></i></div>
    </div>
   </div>`,
    '<div class="w xp">'+xpHead+xpInfo+'<div class="notice"></div></div>'
  ];
  const movie = '<div class="movie"></div>';
  const cover='<img class="pCover" data-cover alt="">'
  const titles='<div class="pText"><div class="title"></div><div class="artist"></div></div>'
  const bars='<div class="eq" data-bars="6"></div>'
  const time='<span class="pTime" data-counter></span>'
  const seek='<div class="track"><i></i></div>'
  const ring='<svg class="arc" viewBox="0 0 140 140"><circle cx="70" cy="70" r="66"/><circle class="progress" cx="70" cy="70" r="66" pathLength="1"/></svg>'
  const bolts='<i class="screw"></i>'.repeat(4)
  const faces = [
   movie+panorama,
   '<div class="photoPile"><img data-upcoming="1" hidden alt=""><img data-upcoming="0" hidden alt=""></div>'+
   '<div class="photoFace">'+movie+'<div class="photoBottom">'+cover+titles+time+'<div class="eq" data-bars="47"></div></div></div>',
   '<div class="halo"><div class="aura"></div><div class="radial" data-bars="54"></div>'+
   '<div class="planetMovie">'+cover+movie+'</div>'+ring+'<div class="planet"></div>'+time+'</div>'+titles,
   '<div class="passScreen">'+movie+'</div>'+ticket,
   '<div class="tapeBody">'+bolts+'<div class="oldScreen">'+movie+'</div><div class="tapeLabel">'+cover+titles+bars+
   '<div class="tapeStripe"><div class="tapeDeck"><i></i>'+time+'<i></i></div></div></div><div class="bridge"><i></i><i></i></div></div>',
   xpHead+'<div class="xpScreen">'+movie+'</div>'+xpInfo
  ];


  const fallback = "/icon.png";
  const calm = matchMedia("(prefers-reduced-motion: reduce)");
  function meter(el) {
    if (el.dataset.bars === "ribbon") return {ribbon:el.querySelectorAll("path")};
    const n = Number(el.dataset.bars), radial = n === 54;
    const poster = n > 6 && !radial;
    const bars = Array.from({length:n}, (_, i) => {
      const bar = document.createElement("i");
      if (radial) {
        bar.style.bottom = "50%";
        bar.style.rotate = i * 360 / n + "deg";
        bar.style.background = "color-mix(in srgb,var(--tone) " +
          (54 + 42 * Math.cos(i/n * Math.PI*2)) + "%, var(--cool))";
      }
      el.append(bar);
      return bar;
    });
    // Give each peak a different frequency and soft shoulders. The lobes
    // stay in place, while their heights and highlights come from live audio.
    const lobes = poster && bars.map((_,i) => {
      const x = i/(n-1);
      const envelope = .36 + .64*Math.sin(Math.PI*x);
      const u = x*10;
      return {
        band:[5,1,3,0,2,4,3,1,5,0,4][Math.round(u)],
        weight:envelope*(.27+.73*Math.cos(Math.PI*u)**2)
      };
    });
    return {bars, radial, lobes};
  }

  // Interpolate the six values already smoothed by the audio analyzer.
  function drawMeter(group, levels, radius) {
    if (!group) return;
    if (group.ribbon) {
      // Six half-waves share their end points, so the trace stays continuous.
      let trace = "M0 22", echo = trace;
      for (let i=0; i<6; i++) {
        const y = (i%2 ? 1 : -1)*levels[i]*27;
        const bend = y.toFixed(1), reflection = (-y*.58).toFixed(1);
        trace += " c17 "+bend+" 33 "+bend+" 50 0";
        echo += " c17 "+reflection+" 33 "+reflection+" 50 0";
      }
      group.ribbon[0].setAttribute("d",echo);
      group.ribbon[1].setAttribute("d",trace);
      group.ribbon[2].setAttribute("d",trace);
      return;
    }
    const {bars, radial, lobes} = group;
    if (lobes) {
      bars.forEach((bar,i) => {
        const {band,weight} = lobes[i];
        const value = levels[band]*weight;
        bar.style.height = (8+91*value).toFixed(1)+"%";
      });
      return;
    }
    bars.forEach((bar, i) => {
      const x = radial ? Math.abs(2*i/bars.length - 1) : i/(bars.length-1);
      const p = x * (levels.length-1), a = Math.floor(p);
      const v = levels[a] + ((levels[a+1] ?? levels[a]) - levels[a]) * (p-a);
      bar.style.setProperty("--shine", v > 0 ? MusicMeter.shine(v) : "");
      bar.style.transform = (radial ? "translateY(-"+radius+"px) " : "") + "scaleY(" + (.1 + .875*v).toFixed(3) + ")";
    });
  }

  function mount(host, video) {
    const shadow = host.attachShadow({mode:"open"});
    const link = document.createElement("link");
    link.rel = "stylesheet";
    link.href = "/widget-themes.css";
    const frame = document.createElement("div");
    frame.className = "frame";
    frame.hidden = true;
    frame.style.visibility = "hidden";
    shadow.append(link,frame);
    let k = -1, root, full, card, notice, parent, artwork, fullMeter, cardMeter;
    let mode = "hidden", playing = false, current, orderId, status, fx = true;
    let lang = document.documentElement.lang;
    let hideTimer, scrollAt = 0, lastTime = 0, lastDuration = 0;
    const silence = [0,0,0,0,0,0];
    let levels = silence, nextFrame = 0, previous = 0, left = 0, right = 0;
    const set = (key,value) => frame.style.setProperty(key,value);
    const mini = () => root === card && card.classList.contains("miniCard");

    function resize() {
      if (!root || frame.hidden || !host.clientWidth) return;
      const poster = k === 1;
      const margin = video ? 20 : 10;
      const scale = Math.min(1, (host.clientWidth-margin)/(root.offsetWidth+(poster?40:0)),
        (host.clientHeight-margin)/(root.offsetHeight+(poster?39:k===2?28:0)));
      frame.style.transform = "scale("+Math.max(.05,scale)+")";
      frame.style.setProperty("--side", (10+(poster ? 20*scale : 0))+"px");
      frame.style.marginTop = poster ? "calc("+Math.round(14*scale)+"px * var(--raise,1))" : "";
    }
    new ResizeObserver(resize).observe(host);
    link.onload = () => {
      resize();
      frame.style.visibility = "";
    };

    function select(name) {
      const key = names.indexOf(name);
      if (key === k) return k !== -1;
      clearTimeout(hideTimer);
      cancelAnimationFrame(nextFrame);
      nextFrame = 0;
      if (root) WidgetMotion.clear(root);
      if (video && k >= 0) {
        video.classList.remove("movie");
        document.getElementById("clipbox").append(video);
      }
      k = key;
      frame.classList.toggle("orbital", k === 2);
      lights(0,0);
      lastTime = lastDuration = 0;
      pendingCards = [];
      current = root = orderId = artwork = null;
      full = card = notice = parent = fullMeter = cardMeter = null;
      mode = "hidden";
      playing = false;
      frame.classList.remove("has-request");
      frame.hidden = true;
      frame.replaceChildren();
      host.hidden = k < 0;
      if (k >= 0) {
        frame.innerHTML = expanded[k] + '<div class="w player" data-theme="'+(k+1)+'">'+faces[k]+'</div>';
        full = frame.firstElementChild;
        card = frame.lastElementChild;
        if (k===0) card.classList.add("panorama");
        if (k===5) card.classList.add("xp");
        full.hidden = card.hidden = true;
        notice = full.querySelector(".notice");
        parent = notice.parentNode;
        const large = full.querySelector("[data-bars]");
        if (large) fullMeter = meter(large);
        cardMeter = meter(card.querySelector("[data-bars]"));
        if (video) {
          video.classList.add("movie");
          card.querySelector(".movie").replaceWith(video);
        }
        frame.style.filter = "";
        levels = silence;
      }
      // Moving the existing muted element may suspend playback in Chromium.
      if (video?.getAttribute("src")) video.play().catch(()=>{});
      return k >= 0;
    }

    // The two slots describe playback order, independent of fetch completion.
    // Keep an already decoded card until its replacement can actually be drawn.
    let pendingCards = [];
    function posterCards(cards) {
      if (k !== 1 || !cards) return;
      for (let i=0;i<2;i++) {
        const src = cards[i]?.thumbnail || "";
        const request = !!cards[i]?.request;
        const old = pendingCards[i];
        if (old?.src === src && old.request === request) continue;
        const slot = pendingCards[i] = {src,request};
        const apply = url => {
          if (pendingCards[i] !== slot) return;
          const images = frame.querySelectorAll('[data-upcoming="'+i+'"]');
          for (const img of images) {
            if (!i && request && url && !img.hidden && img.getAttribute("src")!==url &&
                img.complete && img.naturalWidth && img.offsetWidth && fx) WidgetMotion.swap(img);
            img.hidden = !url;
            if (url) img.src = url;
            else img.removeAttribute("src");
          }
        };
        if (!src) { apply(""); continue; }
        const entry = Artwork.get(src);
        const ready = () => apply(entry.image?.naturalWidth ? entry.url : "");
        if (entry.image?.naturalWidth) ready();
        else entry.done.then(() => {
          if (pendingCards[i] !== slot) return;
          if (!entry.image || entry.image.complete) ready();
          else entry.image.decode().then(ready,()=>apply(""));
        });
      }
    }

    function art(src, eid) {
      if (k < 0 || artwork === src || (eid != null && current?.eid !== eid)) return;
      artwork = src;
      const url = src || fallback;
      for (const img of frame.querySelectorAll("[data-cover]")) {
        img.onerror = () => { img.onerror = null; img.src = fallback; };
        img.src = url;
      }
      set("--art", "url("+JSON.stringify(url)+")");
    }

    function updateText(n) {
      const by = lang === "en" ? "requested by " : "заказал ";
      const subtitle = (n.kind==="order" && n.user ? [by+n.user,n.artist] : [n.artist,n.playlist])
        .filter(Boolean).join(" · ");
      for (const layer of [full,card]) {
        const title = layer.querySelector(".title"), artist = layer.querySelector(".artist");
        title.toggleAttribute("data-long",n.title?.length > 17);
        artist.toggleAttribute("data-long",subtitle.length > 22);
        WidgetMotion.line(title,n.title || (lang === "en" ? "Untitled" : "Без названия"));
        if (subtitle) WidgetMotion.line(artist,subtitle);
        else artist.replaceChildren();
      }
      scrollAt = performance.now()+1500;
    }

    function progress(seconds,duration) {
      lastTime = seconds;
      lastDuration = duration;
      if (!root || frame.hidden || mode === "notice") return;
      const f = duration > 0 ? Math.min(1,seconds/duration) : 0;
      set("--fraction", f);
      set("--progress", 100*f+"%");
      set("--angle", 360*f+"deg");
      for (const el of root.querySelectorAll("[data-counter]")) {
        el.textContent = Math.floor(seconds/60)+":"+String(Math.floor(seconds%60)).padStart(2,"0");
      }
      if (k===4) {
        full.querySelectorAll(".reel").forEach((el,i) => el.style.setProperty("--radius",Math.sqrt(.255+.735*(i?f:1-f))));
      }
      if (k===1) {
        const {bars}=root===card ? cardMeter : fullMeter;
        bars.forEach((bar,i) => bar.classList.toggle("faded",i+1>Math.round(f*bars.length)));
      }
      if (fx && playing && performance.now() >= scrollAt) {
        scrollAt = performance.now() + WidgetMotion.marquee(root) + Math.max(15000,(duration || 0)*100);
      }
    }

    function tint(color) { set("--tone",color); }
    function lights(l,r) {
      set("--left",MusicMeter.glow(l).toFixed(3));
      set("--right",MusicMeter.glow(r).toFixed(3));
    }
    function sound(values=silence) {
      levels = values;
      if (!root || frame.hidden) return;
      if (mode === "notice") return;
      drawMeter(root===card ? cardMeter : fullMeter,levels,root===full ? 73 : mini() ? 32 : 144);
    }

    function rotate(now) {
      nextFrame = 0;
      if (!fx || !playing || frame.hidden || mode==="notice" || k!==4) return;
      const dt = Math.min(.08,(now-previous)/1000);
      previous = now;
      const f = lastDuration>0 ? Math.min(1,lastTime/lastDuration) : 0;
      left = (left+dt*72/Math.sqrt(1-.735*f))%360;
      right = (right+dt*72/Math.sqrt(.255+.735*f))%360;
      set("--hubA",left+"deg");
      set("--hubB",right+"deg");
      nextFrame = requestAnimationFrame(rotate);
    }


    function order(data, languageChanged) {
      const same = orderId === data.id;
      const key = [data.status, data.label, data.title, data.image].join("\n");
      if (same && status === key) return;
      status = key;
      orderId = data.id;
      const old = notice.lastElementChild;
      while (notice.childElementCount > 1) notice.firstElementChild.remove();
      const state = data.status === "received" ? "checking" : data.status;
      const translateOnly = languageChanged && same && old?.dataset.state === state;
      const reuse = same && old && (k!==1 || translateOnly);
      const box = reuse ? old : document.createElement("div");
      box.className = "toastCard";
      if (box !== old) {
        box.innerHTML = '<img alt=""><span><small></small><strong></strong></span><svg viewBox="0 0 24 24"><path/></svg>';
        if (k===1) box.querySelector("span").append(document.createElement("em"));
        notice.append(box);
      }
      box.querySelector("small").textContent = k===1 ? data.heading : data.label;
      if (k===1) box.querySelector("em").textContent = data.credit;
      box.querySelector("strong").textContent = data.title;
      if (translateOnly) return;
      const denied = data.status === "rejected", waiting = data.status === "received";
      box.dataset.state = state;
      const img = box.querySelector("img");
      img.onerror = () => { img.onerror = null; img.src = fallback; };
      img.src = data.image || fallback;
      box.querySelector("path").setAttribute("d",denied?"M5 5l14 14M19 5 5 19":waiting?"M4 12h16M12 4v16":"m4 12 5 5 11-11");
      if (fx && reuse) WidgetMotion.result(box,k,denied);
      else if (fx) WidgetMotion.order(box,k,old);
      else if (!reuse) old?.remove();
      if (fx && k!==1 && data.status==="accepted") WidgetMotion.arrival(root,k,box);
    }

    function leaveNotice() {
      if (fx && mode==="notice" && notice?.lastElementChild) WidgetMotion.leave(notice.lastElementChild,k);
    }

    function render(state, n, running, data, animate, cards) {
      if (k < 0) return;
      const changed = fx !== (animate && !calm.matches);
      fx = animate && !calm.matches;
      if (changed) {
        host.toggleAttribute("data-calm",!fx);
        if (!fx) WidgetMotion.clear(frame);
      }
      if (state==="hidden" || state==="pill") {
        if (mode==="hidden") return;
        mode = "hidden";
        playing = false;
        lastTime = lastDuration = 0;
        orderId = current = null;
        if (fx && root) {
          WidgetMotion.shape(root,k,false);
          hideTimer = setTimeout(()=>frame.hidden=true,285);
        } else frame.hidden = true;
        return;
      }
      clearTimeout(hideTimer);
      // The dock gallery and the viewer both set the document language before rendering.
      const languageChanged = lang !== document.documentElement.lang;
      lang = document.documentElement.lang;
      const returning = mode==="notice";
      const reshape = state!==mode;
      const wasPlaying = playing;
      playing = running;
      if (reshape) {
        WidgetMotion.clear(frame);
        frame.hidden = false;
        const keepFace = k===0 || k===1 || k===5;
        const overlay = keepFace && state==="notice";
        const showFull = state==="expanded" || (state==="notice" && mode==="expanded")
          || (overlay && mode==="hidden");
        full.hidden = !showFull;
        card.hidden = !!showFull;
        root = showFull ? full : card;
        frame.classList.toggle("has-request",state==="notice");
        if (!overlay) {
          card.classList.toggle("miniCard", state==="compact");
          card.classList.toggle("clipCard", state==="clip");
        }
        (showFull ? parent : card).append(notice);
        if (state!=="notice" || mode==="hidden") {
          orderId = null;
          notice.replaceChildren();
        }
        mode = state;
        scrollAt = performance.now()+1500;
        resize();
        if (fx && !overlay && !(keepFace && returning)) WidgetMotion.shape(root,k);
      }
      if (k===5) root.classList.toggle("paused",!playing);
      if (state==="notice") {
        lights(0,0);
        if (languageChanged && current) updateText(current);
        if (data) order(data, languageChanged);
        if (n?.eid === current?.eid) posterCards(cards);
        return;
      }

      const newTrack = n && current && n.eid !== current.eid;
      if (n && (!current || newTrack || languageChanged || n.title !== current.title || n.artist !== current.artist ||
          n.kind !== current.kind || n.user !== current.user || n.playlist !== current.playlist)) {
        const top = k===1 && root.querySelector('[data-upcoming="0"]');
        const swap = top && !top.hidden && top.naturalWidth && n.kind==="order" && n.thumbnail &&
          Artwork.get(n.thumbnail).image?.naturalWidth;
        if (fx && newTrack && (!reshape || returning)) WidgetMotion.before(root,k,1,swap);
        updateText(n);
        if (fx && newTrack) WidgetMotion.track(root,k,1,swap);
        current = n;
      }
      posterCards(cards);
      if (fx && playing !== wasPlaying && !newTrack) WidgetMotion.transport(root,k,playing);
      if (reshape || newTrack || playing !== wasPlaying || changed) {
        if (newTrack || !lastDuration) progress(n?.elapsed || 0,n?.duration || 0);
        else progress(lastTime,lastDuration);
        sound(playing ? levels : silence);
        if (!nextFrame) rotate(performance.now());
      }
    }
    return {select,render,art,progress,sound,lights,tint,leaveNotice, leaveTime:()=>k===1 ? 290 : 205};
  }
  return {mount};
})();
