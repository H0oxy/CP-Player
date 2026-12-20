// One sound model for the dock and all six viewer layouts. A frame has five
// frequency bands followed by optional L/R energy, all in dBFS.
const MusicMeter = (() => {
  function fade(low, high, value) {
    const t = Math.max(0, Math.min(1, (value-low)/(high-low)));
    return t*t*(3-2*t);
  }
  const follow = (value, target, dt, tau) =>
    value + (target-value)*(1-Math.exp(-dt/tau));

  // Exact critically damped spring step. Velocity carries through a change
  // of direction, including when OBS delivers several unevenly timed frames.
  function spring(m, target, dt, frequency) {
    const distance = m.value-target, speed = m.velocity + frequency*distance;
    const decay = Math.exp(-dt*frequency);
    m.velocity = (m.velocity-speed*frequency*dt)*decay;
    m.value = target+(distance+speed*dt)*decay;
    if (m.value < 0 || m.value > 1) {
      m.velocity = 0;
      m.value = Math.max(0,Math.min(1,m.value));
    }
    return m.value;
  }
  const position = () => ({value:0,velocity:0});

  function band(m, db, peak, dt) {
    const presence = fade(-80,-57,db)*fade(-52,-32,db-peak);
    if (!presence) {
      m.floor = db;
      m.accent = 0;
      return 0;
    }
    m.mean ??= db;
    m.floor ??= db;
    const delta = db-m.mean, rise = db-m.floor;
    const body = .46+.44*Math.tanh(delta/(3.8+1.01*m.spread));
    m.mean = follow(m.mean,db,dt,delta > 0 ? 620 : 1300);
    m.spread = follow(m.spread,Math.min(12,Math.abs(delta)),dt,950);
    // Catch attacks that span more than one sample without amplifying hiss.
    m.floor = Math.min(db,follow(m.floor,db,dt,44));
    const hit = fade(2.8,11,rise)*fade(-32,-12,db-peak);
    m.accent = Math.max(hit,m.accent*Math.exp(-dt/48));
    return presence*(body+(1-body)*m.accent*.86);
  }

  return class MusicMeter {
    static paint(groups, wave) {
      for (let i=0; i<6; i++) {
        const height = wave ? (10 + 87.5 * wave[i]).toFixed(1) + "%" : "";
        for (const group of groups) group[i].style.height = height;
      }
    }

    constructor() { this.reset(); }
    reset() {
      this.time = null;
      this.bands = Array.from({length:5},()=>({mean:null,floor:null,spread:3,accent:0}));
      this.bars = Array.from({length:6},position);
      this.left = position();
      this.right = position();
      this.focus = this.low = this.high = 0;
    }

    sample(lv, now = performance.now()) {
      if (!Array.isArray(lv) || ![5,7].includes(lv.length) || !lv.every(Number.isFinite)) {
        this.reset();
        return null;
      }
      const dt = this.time == null ? 17 : Math.max(1,Math.min(100,now-this.time));
      this.time = now;
      const peak = Math.max(lv[0],lv[1],lv[2],lv[3],lv[4]);
      const [bass,low,mid,high,air] = this.bands.map((m,i)=>band(m,lv[i],peak,dt));
      // Keep the focus on sustained vocals. A strong kick can take the lead.
      const contrast = fade(4,10,lv[2]-lv[3])-.35;
      this.focus = Math.max(lv[2],lv[3]) <= -80 ? 0
        : follow(this.focus,contrast,dt,contrast > this.focus ? 160 : 360);
      const a = .89*bass+.11*low, b = .92*mid+.08*high;
      const hold = this.focus*(1-fade(.54,.75,Math.max(a,b)));
      const balance = .25*Math.tanh(3*(a-b-hold));
      const kick = Math.min(1,a+Math.max(0,balance)*fade(.18,.64,a));
      const voice = Math.min(1,b+Math.max(0,-balance)*fade(.12,.48,b));
      const snare = high*(.11+.89*high), cymbal = air*(.11+.89*air);
      const targets = [
        snare, .32*kick+.37*snare+.31*low, kick,
        voice, .41*voice+.16*high+.43*cymbal, cymbal
      ];
      // The shoulders travel a little behind the accents, so a note spreads
      // along the wave. The release is slower than the initial impulse.
      const wave = this.bars.map((bar,i)=>{
        const shoulder = i===1 || i===4;
        const up = targets[i] > bar.value;
        const accent = shoulder ? 0 : fade(.73,.98,targets[i]);
        const rate = up ? (shoulder ? .030 : .035+.009*accent) : (shoulder ? .019 : .022);
        return spring(bar,targets[i],dt,peak <= -80 ? .029 : rate);
      });

      // The light follows the body of the sound and its stereo image over
      // hundreds of milliseconds. No transient can flash a bright outline.
      const l = lv[5] ?? peak, r = lv[6] ?? peak;
      const level = Math.max(l,r);
      const energy = .45*kick+.30*voice+.25*(snare+cymbal)/2;
      const intensity = .23*fade(-76,-50,peak)*(.23+.77*energy);
      const side = db => intensity*fade(-66,-9,db)*10**((db-level)/15);
      this.low = follow(this.low,kick,dt,220);
      this.high = follow(this.high,(snare+cymbal)/2,dt,320);
      return {
        wave,
        left:spring(this.left,side(l),dt,.008),
        right:spring(this.right,side(r),dt,.008),
        low:this.low, high:this.high
      };
    }
  };
})();
