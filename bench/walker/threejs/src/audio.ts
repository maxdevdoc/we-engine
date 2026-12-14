/** Fully procedural WebAudio: wind ambience, crickets, distant owl, water lapping, footsteps, flashlight click. */
export class Sound {
  ctx: AudioContext | null = null;
  private master!: GainNode;
  private noise!: AudioBuffer;
  private waterGain!: GainNode;
  private windGain!: GainNode;

  start() {
    if (this.ctx) return;
    const AC = window.AudioContext || (window as any).webkitAudioContext;
    if (!AC) return;
    const ctx = (this.ctx = new AC());
    // iOS only unlocks audio on touchend/click, not touchstart: keep trying to resume on those
    const unlock = () => { if (ctx.state !== 'running') ctx.resume().catch(() => {}); };
    for (const ev of ['touchend', 'click', 'keydown']) addEventListener(ev, unlock, { passive: true });
    unlock();
    this.master = ctx.createGain();
    this.master.gain.value = 0.8;
    this.master.connect(ctx.destination);
    // 2 s noise buffer
    const len = ctx.sampleRate * 2;
    this.noise = ctx.createBuffer(1, len, ctx.sampleRate);
    const d = this.noise.getChannelData(0);
    let b = 0;
    for (let i = 0; i < len; i++) {
      const w = Math.random() * 2 - 1;
      b = (b + 0.02 * w) / 1.02; // brown-ish
      d[i] = w * 0.5 + b * 3;
    }
    // wind: lowpassed noise with slow LFO
    const wind = this.loopNoise();
    const lp = ctx.createBiquadFilter();
    lp.type = 'lowpass';
    lp.frequency.value = 420;
    this.windGain = ctx.createGain();
    this.windGain.gain.value = 0.18;
    const lfo = ctx.createOscillator();
    lfo.frequency.value = 0.07;
    const lfoG = ctx.createGain();
    lfoG.gain.value = 0.1;
    lfo.connect(lfoG).connect(this.windGain.gain);
    const lfo2 = ctx.createOscillator();
    lfo2.frequency.value = 0.11;
    const lfo2G = ctx.createGain();
    lfo2G.gain.value = 180;
    lfo2.connect(lfo2G).connect(lp.frequency);
    wind.connect(lp).connect(this.windGain).connect(this.master);
    lfo.start();
    lfo2.start();
    // water lapping
    const water = this.loopNoise();
    const bp = ctx.createBiquadFilter();
    bp.type = 'bandpass';
    bp.frequency.value = 700;
    bp.Q.value = 0.8;
    this.waterGain = ctx.createGain();
    this.waterGain.gain.value = 0;
    const wl = ctx.createOscillator();
    wl.frequency.value = 0.35;
    const wlG = ctx.createGain();
    wlG.gain.value = 300;
    wl.connect(wlG).connect(bp.frequency);
    wl.start();
    water.connect(bp).connect(this.waterGain).connect(this.master);
    this.scheduleCrickets();
    this.scheduleOwl();
  }

  private loopNoise() {
    const src = this.ctx!.createBufferSource();
    src.buffer = this.noise;
    src.loop = true;
    src.playbackRate.value = 0.9 + Math.random() * 0.2;
    src.start(0, Math.random() * 1.5);
    return src;
  }

  private scheduleCrickets() {
    const ctx = this.ctx!;
    const chirp = () => {
      const t0 = ctx.currentTime + 0.05;
      const pan = ctx.createStereoPanner();
      pan.pan.value = Math.random() * 2 - 1;
      const g = ctx.createGain();
      g.gain.value = 0;
      const o = ctx.createOscillator();
      o.frequency.value = 4200 + Math.random() * 600;
      o.connect(g).connect(pan).connect(this.master);
      const pulses = 3 + Math.floor(Math.random() * 3);
      const vol = 0.012 + Math.random() * 0.02;
      for (let i = 0; i < pulses; i++) {
        const t = t0 + i * 0.055;
        g.gain.setValueAtTime(0, t);
        g.gain.linearRampToValueAtTime(vol, t + 0.008);
        g.gain.linearRampToValueAtTime(0, t + 0.04);
      }
      o.start(t0);
      o.stop(t0 + pulses * 0.055 + 0.1);
      setTimeout(chirp, 300 + Math.random() * 1600);
    };
    chirp();
    setTimeout(chirp, 700);
  }

  private scheduleOwl() {
    const ctx = this.ctx!;
    const hoot = () => {
      const t0 = ctx.currentTime + 0.05;
      const pan = ctx.createStereoPanner();
      pan.pan.value = Math.random() * 1.6 - 0.8;
      for (const [dt, dur] of [[0, 0.35], [0.55, 0.18], [0.8, 0.6]]) {
        const o = ctx.createOscillator();
        o.type = 'sine';
        const g = ctx.createGain();
        const t = t0 + dt;
        o.frequency.setValueAtTime(390, t);
        o.frequency.linearRampToValueAtTime(350, t + dur);
        g.gain.setValueAtTime(0, t);
        g.gain.linearRampToValueAtTime(0.035, t + 0.06);
        g.gain.linearRampToValueAtTime(0, t + dur);
        o.connect(g).connect(pan).connect(this.master);
        o.start(t);
        o.stop(t + dur + 0.05);
      }
      setTimeout(hoot, 14000 + Math.random() * 20000);
    };
    setTimeout(hoot, 6000);
  }

  step(wood: boolean, run: boolean) {
    const ctx = this.ctx;
    if (!ctx) return;
    const t = ctx.currentTime;
    const src = ctx.createBufferSource();
    src.buffer = this.noise;
    const f = ctx.createBiquadFilter();
    const g = ctx.createGain();
    const v = run ? 0.5 : 0.32;
    if (wood) {
      f.type = 'lowpass';
      f.frequency.value = 500;
      const o = ctx.createOscillator();
      o.frequency.setValueAtTime(140, t);
      o.frequency.exponentialRampToValueAtTime(60, t + 0.12);
      const og = ctx.createGain();
      og.gain.setValueAtTime(v * 0.6, t);
      og.gain.exponentialRampToValueAtTime(0.001, t + 0.15);
      o.connect(og).connect(this.master);
      o.start(t);
      o.stop(t + 0.2);
    } else {
      f.type = 'bandpass';
      f.frequency.value = 900 + Math.random() * 900;
      f.Q.value = 0.7;
    }
    g.gain.setValueAtTime(0, t);
    g.gain.linearRampToValueAtTime(v, t + 0.012);
    g.gain.exponentialRampToValueAtTime(0.001, t + (wood ? 0.09 : 0.18));
    src.connect(f).connect(g).connect(this.master);
    src.start(t, Math.random() * 1.5);
    src.stop(t + 0.25);
  }

  click() {
    const ctx = this.ctx;
    if (!ctx) return;
    const t = ctx.currentTime;
    for (const [dt, fr] of [[0, 2400], [0.045, 1500]]) {
      const o = ctx.createOscillator();
      o.type = 'square';
      o.frequency.value = fr;
      const g = ctx.createGain();
      g.gain.setValueAtTime(0.08, t + dt);
      g.gain.exponentialRampToValueAtTime(0.001, t + dt + 0.025);
      o.connect(g).connect(this.master);
      o.start(t + dt);
      o.stop(t + dt + 0.03);
    }
  }

  setWaterProximity(v: number) {
    if (this.waterGain) this.waterGain.gain.value = 0.25 * v;
  }
}
