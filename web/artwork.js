// One cache per OBS browser source. Keep a decoded image and a reusable URL even for no-store CDN responses.
const Artwork = (() => {
  const cache = new Map();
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
        if (!response.ok) continue;
        const blob = await response.blob();
        if (blob.size > 6*1024*1024 || !/^image\/(jpeg|png|webp|avif|gif)$/i.test(blob.type)) continue;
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
  function get(src) {
    const urls = candidates(src), key = urls[0];
    let entry = cache.get(key);
    cache.delete(key);
    if (!entry || (entry.retryAt && entry.retryAt <= Date.now())) {
      entry = {controller:new AbortController(), preview:urls[0] !== src ? src : ""};
      entry.done = load(entry,urls,src);
    }
    cache.set(key,entry);
    if (cache.size > 12) {
      const [old, item] = cache.entries().next().value;
      cache.delete(old);
      item.closed = true;
      item.controller.abort();
      if (item.url?.startsWith("blob:")) URL.revokeObjectURL(item.url);
    }
    return entry;
  }
  function warm(s) {
    if (s.now?.thumbnail) get(s.now.thumbnail);
    for (const src of s.cover_preload || []) if (src) get(src);
  }
  return {get, warm};
})();
