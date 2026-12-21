// One cache per OBS browser source. Keep reusable URLs even for no-store CDN responses.
const Artwork = (() => {
  const cache = new Map();
  const playback = new Set();
  function candidates(src) {
    const yt = /^https?:\/\/(?:i\d?\.ytimg\.com|img\.youtube\.com)\/vi(?:_webp)?\/([\w-]{11})\/((?:maxres|sd|hq|mq)?default|hq720)\.(?:jpg|webp)(?:[?#]|$)/i.exec(src);
    if (yt) {
      const base = "https://i.ytimg.com/vi/"+yt[1]+"/";
      // Some uploads have no maxres. Keep the 640×480 step for the 2× Poster.
      const max = base+"maxresdefault.jpg", sd = base+"sddefault.jpg", hq = base+"hqdefault.jpg";
      const variant = yt[2].toLowerCase();
      if (variant === "maxresdefault" || variant === "hq720") return [max,src,sd,hq];
      if (variant === "sddefault") return [max,sd,src,hq];
      return [max,sd,hq,src];
    }
    const sc = /^(https:\/\/i\d?\.sndcdn\.com\/[^?#]+)-(?:large|t(\d+)x\d+)\.jpg(?:[?#]|$)/i.exec(src);
    if (sc) {
      const size = Number(sc[2] || 0), large = sc[1]+"-t1080x1080.jpg";
      if (size >= 1080) return [src];
      return size >= 500 ? [large,src] : [large,sc[1]+"-t500x500.jpg",src];
    }
    return [src];
  }
  async function load(entry, urls, original) {
    // All upgrades share one deadline, leaving the original its own timeout.
    const deadline = Date.now()+1600;
    for (const url of new Set(urls)) {
      if (entry.closed) return;
      const budget = url === original ? 3200 : deadline-Date.now();
      if (budget <= 0) continue;
      let objectURL;
      const timer = setTimeout(() => entry.controller.abort(), budget);
      try {
        const response = await fetch(url,{credentials:"omit",cache:"force-cache",signal:entry.controller.signal});
        if (entry.closed || !response.ok) continue;
        const blob = await response.blob();
        if (entry.closed || blob.size > 6*1024*1024 || !/^image\/(jpeg|png|webp|avif|gif)$/i.test(blob.type)) continue;
        const img = new Image();
        img.src = objectURL = URL.createObjectURL(blob);
        await img.decode();
        if (entry.closed || (url !== original && img.naturalWidth <= 120)) continue;
        entry.image = img;
        entry.url = objectURL;
        return;
      } catch {
        if (entry.closed) return;
        if (entry.controller.signal.aborted) entry.controller = new AbortController();
      } finally {
        clearTimeout(timer);
        if (objectURL && !entry.url) URL.revokeObjectURL(objectURL);
      }
    }
    // Some hosts permit displaying an image but deny cross-origin reads.
    if (!entry.closed) {
      entry.url = original;
      entry.image = new Image();
      entry.image.src = entry.url;
      entry.retryAt = Date.now()+60000;
    }
  }
  function get(src, urls = candidates(src)) {
    const key = urls[0];
    let entry = cache.get(key);
    cache.delete(key);
    if (!entry || (entry.retryAt && entry.retryAt <= Date.now())) {
      entry = {controller:new AbortController(), preview:urls[0] !== src ? src : ""};
      entry.done = load(entry,urls,src);
    } else if (entry.url && !entry.image) {
      entry.image = new Image();
      entry.image.src = entry.url;
      entry.done = entry.image.decode().catch(() => {}); // The URL remains usable if predecoding fails.
    }
    cache.set(key,entry);
    if (cache.size > 12) {
      // Scrolling through playlist tiles must not evict playback or its lookahead.
      for (const [old,item] of cache) {
        if (playback.has(old)) continue;
        cache.delete(old);
        item.closed = true;
        item.controller.abort();
        item.image = null;
        if (item.url?.startsWith("blob:")) URL.revokeObjectURL(item.url);
        break;
      }
    }
    return entry;
  }
  function warm(s) {
    // Reserve all six slots before a priority track can displace an upcoming cover.
    const sources = [s.now?.thumbnail,...(s.cover_preload || [])].filter(Boolean).slice(0,6);
    const urls = sources.map(candidates);
    playback.clear();
    for (const [key] of urls) playback.add(key);
    sources.forEach((src,i) => get(src,urls[i]));
    // Drop cold decoded copies. The blob can recreate them locally, unlike a CORS fallback.
    for (const [key,item] of cache) {
      if (!playback.has(key) && item.url?.startsWith("blob:")) item.image = null;
    }
  }
  return {get, warm};
})();
