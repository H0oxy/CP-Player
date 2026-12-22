// Shared by the OBS themes and the local interactive preview.
// The caller owns playback, timers and the decision to animate.
const WidgetMotion = (() => {
  const smooth = "cubic-bezier(.18,.72,.24,1)";
  const spring = "cubic-bezier(.2,1.18,.32,1)";
  const slide = "cubic-bezier(.48,0,.2,1)";
  const effects = new WeakMap();

  // A fast second skip replaces only the previous effect on this part.
  function play(el, frames, duration, easing = smooth, delay = 0) {
    if (!el?.animate) return;
    effects.get(el)?.cancel();
    const a = el.animate(frames, {duration, easing, delay, fill:"backwards"});
    effects.set(el, a);
    return a;
  }

  function discard(el, animation) {
    if (!animation) return el.remove();
    animation.onfinish = animation.oncancel = () => el.remove();
  }

  function clear(root) {
    for (const el of root.querySelectorAll(".leaving,.retired")) el.remove();
    for (const a of root.getAnimations({subtree:true})) {
      if (effects.get(a.effect.target) === a) a.cancel();
    }
  }

  // A priority request displaces a decoded poster. Move the previous card
  // behind the stack while the new one crosses over from the other side.
  function swap(img) {
    img.parentNode.querySelector(".displaced")?.remove();
    const old = img.cloneNode();
    delete old.dataset.upcoming;
    old.classList.add("retired","displaced");
    img.before(old);
    discard(old,play(old,[{}, {translate:"24% 4%",rotate:"11deg",offset:.42},
      {translate:"-13% 2%",rotate:"-12deg",scale:".9",opacity:0}],610,slide));
    play(img,[{translate:"-18% 0",rotate:"-17deg",scale:".88",opacity:0},
      {translate:"-22% 1%",rotate:"-14deg",opacity:1,offset:.36},
      {translate:"4% 1%",rotate:"3deg",offset:.8},{}],650,smooth);
  }

  function arrival(root,k,box) {
    const q = sel => root.querySelector(sel);
    // Compact and video cards hide these themes' faces while the request is visible.
    const compact = root.classList.contains("player");
    if (k===0) {
      play(box.querySelector("img"),[{scale:"1.18",translate:"-10% 0"},{}],520);
      play(box.querySelector("span"),[{translate:"14px 0",opacity:0},{}],380,smooth,60);
    } else if (k===2) {
      play(compact ? box.querySelector("svg") : q(".radial"),
        [{}, {rotate:"17deg",scale:"1.09",offset:.45},{rotate:"0deg",scale:"1"}],650);
      play(box.querySelector("img"),[{translate:"-70% 80%",rotate:"-65deg",scale:".5"},
        {translate:"-22% -10%",offset:.5},{}],490,spring);
    } else if (k===3) {
      play(compact ? box.querySelector("small") : q(".stub"),
        [{}, {transform:"perspective(420px) rotateY(-46deg)",offset:.45},{}],530);
      play(box.querySelector("svg"),[{rotate:"-24deg",scale:"2.3",opacity:0},
        {rotate:"-8deg",scale:".85",opacity:1,offset:.6},{}],320,spring,110);
    } else if (k===5) {
      play(q(".xpHead"),[{}, {filter:"brightness(1.38)",offset:.25},{}],380);
      play(box.querySelector("img"),[{scale:".65",translate:"0 -6px"},{scale:"1.09",offset:.72},{}],300,smooth);
    } else {
      const hubs = compact ? [box.querySelector("svg")] : root.querySelectorAll(".reel i");
      for (const hub of hubs) play(hub,[{}, {rotate:"360deg"}],680,slide);
      play(box.querySelector("span"),[{clipPath:"inset(0 100% 0 0)"},{clipPath:"inset(0)"}],390,slide);
      play(box.querySelector("img"),[{transform:"perspective(300px) rotateX(-85deg)"},{}],380,spring);
    }
  }

  const faces = [".landscape", ".vcover,.photoFace", ".orbArt,.planetMovie",
                 ".ticketPrint", ".paper,.tapeLabel", ".xpInfo"];
  function before(root, k, dir = 1, swapOrder = false) {
    clear(root);
    const part = root.querySelector(faces[k]);
    if (!part?.offsetWidth) return;
    // Keep a still frame, never a second video player or a second media request.
    const inert = document.createElement("template").content.ownerDocument;
    const old = inert.importNode(part, true);
    old.classList.add("leaving");
    old.setAttribute("aria-hidden", "true");
    for (const el of old.querySelectorAll("[data-cover],[data-upcoming],[data-counter]")) {
      for (const name of ["cover","upcoming","counter"]) delete el.dataset[name];
    }
    const movie = part.querySelector(".movie");
    if (movie?.offsetWidth) {
      const shot = document.createElement("canvas");
      shot.className = "movie";
      shot.width = movie.clientWidth * 2;
      shot.height = movie.clientHeight * 2;
      const w = movie.videoWidth || movie.width, h = movie.videoHeight || movie.height;
      if (w && h && (movie.readyState === undefined || movie.readyState >= 2)) {
        const s = Math.max(shot.width / w, shot.height / h);
        shot.getContext("2d").drawImage(movie, (shot.width-w*s)/2, (shot.height-h*s)/2, w*s, h*s);
      }
      old.querySelector(".movie").replaceWith(shot);
    }
    for (const v of old.querySelectorAll("video")) v.remove();
    old.style.setProperty("--art", getComputedStyle(part).getPropertyValue("--art"));
    old.style.setProperty("--tone", getComputedStyle(part).getPropertyValue("--tone"));
    part.after(old);
    if (swapOrder) {
      // Change stacking order at maximum separation, like shuffling prints.
      discard(old,play(old,[{zIndex:5}, {translate:"-44% 2%",rotate:"-14deg",scale:".94",opacity:1,zIndex:5,offset:.46},
        {translate:"-43% 2%",rotate:"-14deg",scale:".93",opacity:1,zIndex:0,offset:.47},
        {translate:"-4% 2%",rotate:"-7deg",scale:".9",opacity:0,zIndex:0}],610,"ease-in-out"));
      return;
    }
    const exit = [
      {translate:-dir * 16 + "% 0", clipPath:"inset(0 100% 0 0)"},
      {translate:-dir * 42 + "% -9%", rotate:-dir * 14 + "deg", scale:".94"},
      {clipPath:"circle(0% at center)", rotate:dir * 40 + "deg"},
      {translate:"0 -106%",rotate:"-3deg"},
      {translate:"0 -102%"},
      {translate:"-13% 0",clipPath:"inset(-32px 88% 0 0)"}
    ][k];
    const start = k === 2 ? {clipPath:"circle(51% at center)"} : {};
    const frames = [{...start,opacity:1}, {...exit,opacity:0}];
    discard(old, play(old, frames, [270,340,270,420,245,230][k], slide));
  }

  function track(root, k, dir = 1, swapOrder = false) {
    const part = root.querySelector(faces[k]);
    const q = sel => root.querySelector(sel);
    if (k === 0) {
      play(part,[{clipPath:"inset(0 0 0 76%)",opacity:.18},{clipPath:"inset(0)",opacity:1}],440,slide);
      play(q(".landscape img"),[{scale:"1.14",translate:dir*5+"% 0"},{}],620);
      play(q(".horizon"),[{translate:dir*24+"px 0",opacity:.2},{}],410,smooth,75);
      play(q(".skyline"),[{scale:"1 .12",opacity:.3},{}],515,spring,125);
    } else if (k === 1) {
      if (swapOrder) play(part,[
        {translate:"13% 1%",rotate:"8deg",scale:".93"},
        {translate:"29% 2%",rotate:"12deg",scale:".94",offset:.46},{}
      ],610,"ease-in-out");
      else play(part, [{rotate:dir*7+"deg",scale:".91",translate:"0 -5%"},{rotate:"0deg",scale:"1",translate:"0"}], 495, spring);
      play(q(".near,.photoPile"), [{rotate:-dir*6+"deg"},{rotate:"0deg"}], 580, spring);
      play(q(".caption,.photoBottom"), [{translate:"0 10%",opacity:.4},{translate:"0",opacity:1}], 320, smooth, 100);
    } else if (k === 2) {
      play(part, [{clipPath:"circle(0% at center)",rotate:-dir*48+"deg"},{clipPath:"circle(52% at center)",rotate:"0deg"}], 370, smooth, 160);
      play(q(".radial"), [{scale:"1",rotate:"0deg"},{scale:".66",rotate:dir*23+"deg",offset:.32},{scale:"1.065",rotate:dir*53+"deg",offset:.78},{scale:"1",rotate:dir*60+"deg"}], 585, smooth);
      for (const [i, node] of Array.from(q(".orbitText,.pText").children).entries()) {
        play(node, [{translate:(i ? "-16px" : "16px")+" 0",opacity:0},{translate:"0",opacity:1}], 350, spring, 55+i*48);
      }
    } else if (k === 3) {
      play(part,[{translate:"0 102%",rotate:"2deg"}, {translate:"0 -3%",offset:.78},{}],465,smooth);
      play(q(".stub"),[{}, {transform:"perspective(400px) rotateY(-65deg) rotateZ(5deg)",offset:.35},
        {transform:"perspective(400px) rotateY(10deg)",offset:.76},{}],600,smooth);
      play(q(".passScreen"),[{clipPath:"inset(0 0 100% 0)"},{clipPath:"inset(0)"}],390,slide);
    } else if (k===5) {
      // Repaint the client area from left to right, leaving the title bar in place.
      play(part,[{clipPath:"inset(-32px 100% 0 0)"},{clipPath:"inset(-32px 0 0 0)"}],310,smooth);
      play(q(".xpDisc"),[{rotate:"-100deg"},{}],420,spring);
      play(q(".xpPlay"),[{}, {scale:".72",offset:.35}, {scale:"1.1",offset:.72}, {}],330);
      play(q(".xpScreen"),[{filter:"brightness(.5)"},{}],300);
    } else {
      play(q(".case,.tapeBody"), [
        {transform:"none"},{transform:"perspective(750px) rotateX(10deg) translateY(-6%)",offset:.32},
        {transform:"translateY(1.7%)",offset:.72},{transform:"none"}
      ], 445, slide);
      play(part, [{translate:"0 88%",opacity:0},{translate:"0",opacity:1}], 290, smooth, 80);
      play(q(".oldScreen"), [{clipPath:"inset(49% 0)"},{clipPath:"inset(0)"}], 310, smooth, 110);
      for (const hub of root.querySelectorAll(".reel i,.tapeDeck i")) {
        play(hub, [{rotate:"0deg"},{rotate:dir*360+"deg"}], 740, slide);
      }
    }
  }

  // The same shape language is used for automatic expansion, closing and reopening.
  const folded = [
    {clipPath:"inset(43% 16% round 18px)",scale:".92 1"},
    {translate:"3% 9%",rotate:"7deg",scale:".82"},
    {rotate:"-22deg",scale:".44"},
    {translate:"0 10%",rotate:"-5deg",scale:".87"},
    {transform:"perspective(780px) rotateX(29deg) translateY(-10%)",scale:".91"},
    {translate:"0 7px",scale:".54 .16",clipPath:"inset(0 0 68% 0)"}
  ];
  function shape(root,k,opening = true) {
    const frames = [{opacity:0,...folded[k]}, {opacity:1,scale:"1.016",offset:.76}, {opacity:1,scale:"1"}];
    if (!opening) return play(root,[frames[2],frames[0]],280,slide);
    return play(root,frames,460);
  }

  function transport(root,k,playing) {
    if (k===5) {
      play(root.querySelector(".xpPlay"),[{}, {translate:"1px 1px",scale:".74",offset:.3}, {scale:"1.09",offset:.74}, {}],320);
      play(root.querySelector(".eq"),playing ? [{filter:"brightness(.4)"},{}] : [{},{filter:"brightness(.45)"},{}],380);
      return;
    }
    const parts = [".skyline", ".vcover,.photoFace", ".radial", ".stub", ".case,.tapeBody"];
    const rest = [
      {scale:"1 .35",opacity:.4},
      {rotate:"-3deg",scale:".95",translate:"0 2%"},
      {scale:".83",rotate:"-18deg"},
      {scale:"1 .18",translate:"0 8%"},
      {transform:"perspective(800px) rotateX(-6deg) translateY(3%)"}
    ][k];
    const frames = playing ? [rest, {}] : [{}, {...rest,offset:.55}, {}];
    play(root.querySelector(parts[k]), frames, playing ? 490 : 460, playing ? spring : smooth);
    if (k === 4) {
      for (const hub of root.querySelectorAll(".reel i,.tapeDeck i")) {
        play(hub, [{rotate:"0deg"},{rotate:playing ? "120deg" : "-60deg"}], playing ? 440 : 300);
      }
    }
  }

  const incoming = [
    {translate:"13% 0",clipPath:"inset(0 0 0 43%)"},
    {translate:"-4% -22%",rotate:"-6deg"},
    {scale:".64",translate:"0 7%"},
    {clipPath:"inset(0 100% 0 0)"},
    {transform:"perspective(680px) rotateX(-45deg) translateY(28%)"},
    {translate:"0 35%",scale:".96 .83"}
  ];
  function posterOrder(box,old) {
    // Roll the print around its left edge. Keep the video in its original face.
    if (old) {
      old.classList.add("retired");
      discard(old,play(old,[{}, {transform:"translate(-21%,3%) rotate(-9deg) rotateY(-72deg)",opacity:0}],300,slide));
    }
    play(box,[
      {transform:"translate(21%,-4%) rotate(9deg) rotateY(86deg)",opacity:0},
      {transform:"translate(10%,0) rotate(4deg) rotateY(48deg)",opacity:1,offset:.34},
      {transform:"translate(-1%,0) rotate(-1deg) rotateY(-5deg)",offset:.82},
      {transform:"none"}
    ],490,"cubic-bezier(.31,.28,.18,1)",old?65:0);
    play(box.querySelector("span"),[{translate:"0 5%",opacity:.1},{}],260,smooth,120);
  }

  function order(box,k,old) {
    if (k===1) return posterOrder(box,old);
    if (!old) {
      play(box, [{opacity:0,...incoming[k]},{opacity:1,...(k===3 ? {clipPath:"inset(0)"} : {})}], 350, spring);
    } else {
      old.classList.add("retired");
      const [axis,duration,curve] = [
        ["X",365,smooth],["Y",405,slide],["Y",315,smooth],["X",450,slide],["Y",245,slide],["Y",290,slide]
      ][k];
      const shift = amount => ({transform:"translate"+axis+"("+amount+"%)"});
      discard(old,play(old,[shift(0),shift(-100)],duration,curve));
      play(box,[shift(100),shift(0)],duration,curve);
      const exit = [
        {translate:"-25% 0",opacity:.48},{rotate:"-10deg",translate:"-6px 0"},
        {scale:".08",rotate:"48deg"},{scale:".45 1",opacity:0},{rotate:"x -85deg"},{scale:".65"}
      ][k];
      play(old.querySelector("img"),[{},exit],duration);
    }
    const spinIn = [
      {translate:"12% 0",scale:"1.12"},{rotate:"12deg",translate:"4px -9px"},
      {scale:".14",rotate:"-55deg"},{scale:".6 1",opacity:0},{rotate:"x 85deg"},{translate:"-10px 0",scale:".7"}
    ][k];
    play(box.querySelector("img"),[spinIn,{}],440,spring,old?45:0);
  }

  function result(box,k,rejected) {
    // A reply can arrive in the last frame of the pending card's exit.
    effects.get(box)?.cancel();
    const success = [
      {scale:"1.16",translate:"-7% 0"},
      {rotate:"-12deg",translate:"0 -20%"},
      {scale:".22",rotate:"-42deg"},
      {scale:".5 1",filter:"brightness(2)"},
      {rotate:"x 80deg",translate:"0 12%"},{scale:".82"}
    ];
    const deny = [
      {filter:"grayscale(1)",translate:"-6% 0"},{rotate:"8deg",translate:"0 12%"},
      {scale:"1.18",rotate:"35deg"},{scale:"1 .35",filter:"saturate(0)"},
      {translate:"0 -22%",rotate:"x -45deg"},{translate:"-12px 0"}
    ];
    const pose = rejected ? deny[k] : success[k];
    play(box.querySelector("img"),[pose,{}],410,spring);
    play(box.querySelector("span"),[{...incoming[k],opacity:.22},{opacity:1,...(k===3 ? {clipPath:"inset(0)"} : {})}],310,smooth);
    play(box.querySelector("svg"), [{scale:".1",rotate:(rejected ? 30 : -35)+"deg"},{scale:"1",rotate:"0deg"}],330,spring,75);
  }

  function leave(box,k) {
    const out = k===1 ? play(box,[{}, {transform:"translate(10%,-2%) rotate(6deg) rotateY(82deg)",opacity:0}],290,slide)
      : play(box,[{opacity:1,...(k===3 ? {clipPath:"inset(0)"} : {})},{...incoming[k],opacity:0}],205,slide);
    out?.effect.updateTiming({fill:"both"});
  }

  // Measure only the currently visible text, after the layout has settled.
  function marquee(root) {
    let longest = 0;
    for (const line of root.querySelectorAll(".line")) {
      if (!line.offsetWidth || line.closest(".leaving")) continue;
      const distance = line.scrollWidth - line.clientWidth;
      if (distance <= 1) continue;
      const time = Math.max(5000, distance/45*2000+2500);
      const end = "translateX(-"+distance+"px)";
      play(line.firstElementChild, [
        {transform:"none"},{transform:"none",offset:.08},{transform:end,offset:.52},
        {transform:end,offset:.69},{transform:"none"}
      ],time,"ease-in-out");
      longest = Math.max(longest,time);
    }
    return longest;
  }
  function line(el,text) {
    const mask = document.createElement("span");
    mask.className = "line";
    const content = document.createElement("span");
    content.textContent = text;
    mask.append(content);
    el.replaceChildren(mask);
    requestAnimationFrame(() => {
      if (mask.clientWidth && mask.scrollWidth > mask.clientWidth+1) mask.classList.add("overflow");
    });
  }
  return {before,track,arrival,swap,shape,transport,order,result,leave,clear,line,marquee};
})();
