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

  function band(m, db, peak, dt, starting) {
    const presence = fade(-80,-57,db)*fade(-52,-32,db-peak);
    if (!presence) {
      m.mean = m.floor = null;
      m.accent = 0;
      return 0;
    }
    // A seek starts in the middle of a note. Learn the new spectrum
    // without treating the first few samples as five simultaneous attacks.
    if (starting || m.mean == null) {
      m.mean = m.floor = db;
      m.accent = 0;
    }
    const delta = db-m.mean, rise = db-m.floor;
    const body = .46+.44*Math.tanh(delta/(2.55+.72*m.spread));
    m.mean = follow(m.mean,m.mean+Math.min(16,delta),dt,delta > 0 ? 525 : 890);
    m.spread = follow(m.spread,Math.min(12,Math.abs(delta)),dt,950);
    // Catch attacks that span more than one sample without amplifying hiss.
    m.floor = Math.min(db,follow(m.floor,db,dt,44));
    const hit = fade(2.8,11,rise)*fade(-32,-12,db-peak);
    m.accent = Math.max(hit,m.accent*Math.exp(-dt/45));
    return presence*(body+(1-body)*m.accent*.86);
  }

  return class MusicMeter {
    // Keep the text backdrop gentle. Only the spill outside a widget
    // needs extra headroom to remain visible after blur and compositing.
    static glow(value) {
      return Math.min(.68,value*2.6);
    }

    static shine(value) {
      // Lift peaks toward white, preserving the cover hue on quiet notes.
      return (.08+.50*value*value).toFixed(2);
    }

    static paint(groups, wave) {
      for (let i=0; i<6; i++) {
        const height = wave ? (10 + 87.5 * wave[i]).toFixed(1) + "%" : "";
        const shine = wave ? MusicMeter.shine(wave[i]) : "";
        for (const group of groups) {
          group[i].style.height = height;
          group[i].style.setProperty("--shine", shine);
        }
      }
    }

    constructor() { this.reset(); }
    reset() {
      this.time = null;
      this.samples = 0;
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
      this.samples = peak <= -68 ? 0 : this.samples+1;
      const [bass,low,mid,high,air] = this.bands.map((m,i)=>band(m,lv[i],peak,dt,this.samples <= 4));
      // Keep the focus on sustained vocals. A strong kick can take the lead.
      const contrast = fade(4,10,lv[2]-lv[3])-.35;
      this.focus = Math.max(lv[2],lv[3]) <= -80 ? 0
        : follow(this.focus,contrast,dt,contrast > this.focus ? 160 : 360);
      const a = .96*bass+.04*low, b = .96*mid+.04*high;
      const hold = this.focus*(1-fade(.54,.75,Math.max(a,b)));
      const balance = .26*Math.tanh(3.2*(a-b-hold));
      const kick = Math.min(1,a+Math.max(0,balance)*fade(.18,.64,a));
      const voice = Math.min(1,b+Math.max(0,-balance)*fade(.12,.48,b));
      const snare = high*(.08+.92*high), cymbal = air*(.08+.92*air);
      // Give low mids their own motion. Avoid averaging both shoulders
      // into the same height when bass and treble hit together.
      const targets = [
        snare, .25*kick+.10*snare+.65*low**1.65, kick,
        voice, .34*voice+.29*snare+.37*cymbal, cymbal
      ];
      // Expand small differences in a dense mix, leaving peaks headroom.
      const crest = Math.max(...targets), valley = Math.min(...targets);
      const center = (crest+valley)*.5;
      const detail = Math.max(bass,low,mid,high,air) - Math.min(bass,low,mid,high,air);
      const expand = 2.2*fade(.04,.23,detail)*fade(.12,.34,crest)*(1-fade(.3,.88,crest-valley));
      // The shoulders travel a little behind the accents, so a note spreads
      // along the wave. The release is slower than the initial impulse.
      const wave = this.bars.map((bar,i)=>{
        const shoulder = i===1 || i===4;
        const raw = targets[i];
        const target = raw + expand*(raw-center)*raw*(1-raw);
        const up = target > bar.value;
        const accent = shoulder ? 0 : fade(.73,.98,target);
        const rate = up ? (shoulder ? .031 : .036+.010*accent) : (shoulder ? .028 : .033);
        // A single hit keeps its attack. Repeated changes within a short
        // phrase soften this bar only, including its brightness.
        const previous = bar.envelope ?? target;
        bar.envelope = follow(previous,target,dt,45);
        bar.dips = (bar.dips ?? 0)*Math.exp(-dt/300) + Math.max(0,previous-bar.envelope);
        const damping = 1 - .55*fade(.43,.68,bar.dips);
        return spring(bar,target,dt,peak <= -80 ? .039 : rate*damping);
      });

      // The light follows the body of the sound and its stereo image over
      // hundreds of milliseconds. No transient can flash a bright outline.
      const l = lv[5] ?? peak, r = lv[6] ?? peak;
      const level = Math.max(l,r);
      const energy = .45*kick+.30*voice+.25*(snare+cymbal)/2;
      const intensity = .285*fade(-76,-50,peak)*(.23+.77*energy);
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
