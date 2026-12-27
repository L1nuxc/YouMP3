import { neutralPalette } from './ym-palette.js';

const MOOD_PALETTES = {
  balance: { primary: [142, 158, 194], secondary: [180, 128, 168] },
  discovery: { primary: [120, 146, 232], secondary: [88, 198, 214] },
  familiar: { primary: [224, 118, 146], secondary: [216, 162, 112] },
  calm: { primary: [108, 168, 186], secondary: [134, 144, 198] },
  sad: { primary: [88, 116, 178], secondary: [118, 102, 168] },
  energetic: { primary: [242, 114, 96], secondary: [242, 178, 88] },
  focus: { primary: [118, 176, 152], secondary: [128, 152, 182] },
  work: { primary: [96, 168, 162], secondary: [132, 158, 206] },
};

/**
 * Audio-reactive ribbon wave visualizer adapted from YaMusic.
 * Reacts smoothly to live spectrum bands (both WASAPI native & Web Audio)
 * and morphs between mood ambient palettes and the active track's cover palette.
 */
export class WaveVisualizer {
  constructor(canvas, { isPlaying, getAudio, getMoodPaletteKey } = {}) {
    this.canvas = canvas;
    this.isPlaying = isPlaying || (() => false);
    this.getAudio =
      getAudio ||
      (() => ({ bass: 0, mids: 0, highs: 0, pulse: 0, pace: 0, palette: neutralPalette }));
    this.getMoodPaletteKey = getMoodPaletteKey || (() => 'balance');

    this.frame = 0;
    this.last = 0;
    this.time = Math.random() * 12;
    this.bands = [0, 0, 0];
    this.pulse = 0;
    this.celebrationAt = -Infinity;
    this.colors = [[...MOOD_PALETTES.balance.primary], [...MOOD_PALETTES.balance.secondary]];
    this.enabled = true;
    this.visible = !document.hidden;
    this.onscreen = true;
    this.motion = window.matchMedia('(prefers-reduced-motion: reduce)');

    this.onVisibility = () => {
      this.visible = !document.hidden;
      this.schedule();
    };
    this.onSchedule = () => this.schedule();

    this.observer = new ResizeObserver(() => {
      this.resize();
      this.draw();
    });
    this.observer.observe(canvas);

    this.intersection = new IntersectionObserver(([entry]) => {
      this.onscreen = Boolean(entry?.isIntersecting);
      this.schedule();
    });
    this.intersection.observe(canvas);

    document.addEventListener('visibilitychange', this.onVisibility);
    this.motion.addEventListener('change', this.onSchedule);

    this.resize();
    this.schedule();
  }

  setEnabled(enabled) {
    this.enabled = Boolean(enabled);
    this.schedule();
  }

  celebrate() {
    if (this.enabled && this.visible && this.onscreen && !this.motion.matches) {
      this.celebrationAt = performance.now();
    }
  }

  resize() {
    // 1x logical resolution keeps atmospheric ribbons silky smooth with >2x lower GPU/VRAM load
    const w = Math.max(1, Math.round(this.canvas.clientWidth));
    const h = Math.max(1, Math.round(this.canvas.clientHeight));
    if (this.canvas.width !== w || this.canvas.height !== h) {
      this.canvas.width = w;
      this.canvas.height = h;
    }
  }

  schedule() {
    cancelAnimationFrame(this.frame);
    this.last = 0;
    this.nextFrame = 0;
    if (this.enabled && this.visible && this.onscreen && !this.motion.matches) {
      this.frame = requestAnimationFrame(this.animate);
    } else {
      this.draw();
    }
  }

  animate = (at) => {
    const playing = Boolean(this.isPlaying());
    const minInterval = playing ? 1000 / 30 : 1000 / 16;
    // Keep cadence across fractional vsync timestamps (e.g. 33.3 vs 33.333 ms).
    if (at + 0.5 >= this.nextFrame) {
      this.nextFrame = Math.max(at, (this.nextFrame || at) + minInterval);
      if (this.nextFrame === at) this.nextFrame += minInterval;
      const input = (playing && this.getAudio()) || {};
      const rawBands = [Number(input.bass || 0), Number(input.mids || 0), Number(input.highs || 0)];
      for (let layer = 0; layer < 3; layer++) {
        const target = playing ? rawBands[layer] : 0;
        const current = this.bands[layer];
        this.bands[layer] += (target - current) * (target > current ? 0.52 : 0.2);
      }
      this.pulse = playing ? Number(input.pulse || 0) : 0;

      const moodKey = this.getMoodPaletteKey();
      const moodPal = MOOD_PALETTES[moodKey] || MOOD_PALETTES.balance;
      const trackPal = input.palette;
      const useTrackPal =
        playing &&
        trackPal &&
        Array.isArray(trackPal.primary) &&
        Array.isArray(trackPal.secondary) &&
        trackPal !== neutralPalette;
      const targetPal = useTrackPal ? trackPal : moodPal;

      [targetPal.primary, targetPal.secondary].forEach((color, layer) => {
        for (let ch = 0; ch < 3; ch++) {
          this.colors[layer][ch] += (color[ch] - this.colors[layer][ch]) * 0.065;
        }
      });

      const [bass, mids, highs] = this.bands;
      const dt = Math.min((at - (this.last || at)) / 1000, 0.08);
      const pace = playing ? Number(input.pace || 0) : 0;
      const moodSpeed =
        moodKey === 'energetic'
          ? 0.34
          : moodKey === 'calm' || moodKey === 'sad'
            ? 0.16
            : moodKey === 'work' || moodKey === 'focus'
              ? 0.21
              : 0.24;
      this.time += dt * (moodSpeed + bass * 0.72 + mids * 0.65 + highs * 0.35 + pace * 1.4);
      this.last = at;
      this.draw();
    }
    this.frame = requestAnimationFrame(this.animate);
  };

  draw() {
    const ctx = this.canvas.getContext('2d');
    if (!ctx) return;
    const w = this.canvas.width;
    const h = this.canvas.height;
    if (w < 2 || h < 2) return;
    ctx.clearRect(0, 0, w, h);

    const light = document.documentElement.dataset.theme === 'light';
    const steps = Math.min(96, Math.max(48, Math.ceil(w / 14)));
    const age =
      this.enabled && !this.motion.matches
        ? (performance.now() - this.celebrationAt) / 1000
        : Infinity;
    const cheer =
      age < 0.9
        ? Math.sin(Math.min(1, age / 0.12) * (Math.PI / 2)) * Math.exp(-age * 3) +
          (age > 0.16
            ? 0.42 *
              Math.sin(Math.min(1, (age - 0.16) / 0.09) * (Math.PI / 2)) *
              Math.exp(-(age - 0.16) * 5)
            : 0)
        : 0;

    // Precompute envelope values for this width/step count (avoids repeated Math.sin in inner loops)
    if (!this._env || this._env.length !== steps + 1) {
      this._env = new Float32Array(steps + 1);
      for (let i = 0; i <= steps; i++) {
        this._env[i] = Math.sin((Math.PI * i) / steps);
      }
    }
    const envArr = this._env;

    for (let layer = 0; layer < 3; layer++) {
      const level = this.bands[layer];
      const beat = this.pulse * [1, 0.6, 0.25][layer] + cheer * [0.95, 0.7, 0.52][layer];
      const phase = this.time * (1 + layer * 0.26) + layer * 1.65;
      const c = this.colors[layer % 2];
      const mixTarget = light ? 25 : 230;
      const r = Math.round(c[0] * 0.8 + mixTarget * 0.2);
      const g = Math.round(c[1] * 0.8 + mixTarget * 0.2);
      const b = Math.round(c[2] * 0.8 + mixTarget * 0.2);
      const color = `${r},${g},${b}`;

      const glow = ctx.createRadialGradient(
        w * (0.38 + layer * 0.12),
        h * 0.48,
        0,
        w * 0.5,
        h * 0.5,
        w * 0.48,
      );
      glow.addColorStop(
        0,
        `rgba(${color},${(light ? 0.05 : 0.085) + level * 0.14 + beat * 0.055})`,
      );
      glow.addColorStop(1, `rgba(${color},0)`);
      ctx.globalAlpha = 1;
      ctx.fillStyle = glow;
      ctx.fillRect(0, 0, w, h);

      // Single horizontal fade gradient per layer (3 gradients/frame instead of 96)
      const strokeGrad = ctx.createLinearGradient(0, 0, w, 0);
      strokeGrad.addColorStop(0, `rgba(${color},0)`);
      strokeGrad.addColorStop(0.08, `rgba(${color},0)`);
      strokeGrad.addColorStop(0.24, `rgba(${color},0.65)`);
      strokeGrad.addColorStop(0.5, `rgba(${color},1)`);
      strokeGrad.addColorStop(0.76, `rgba(${color},0.65)`);
      strokeGrad.addColorStop(0.92, `rgba(${color},0)`);
      strokeGrad.addColorStop(1, `rgba(${color},0)`);
      ctx.strokeStyle = strokeGrad;

      const lines = w < 850 ? 12 : 16;
      const half = (lines - 1) / 2;
      const baseAlpha = (layer ? 0.15 : 0.28) * (1 + level * 1.15 + beat * 0.7);
      const bodyAmp = 0.115 + level * 0.12 + beat * 0.065;
      const ripAmp = 0.024 + level * 0.05;
      const spreadAmp = 0.13 + level * 0.075 + beat * 0.045;
      const kBody = Math.PI * (2.2 + layer * 0.52);
      const kRip = Math.PI * (4.5 + layer * 2.5);
      const phaseRip = phase * 0.78;
      const phaseSpread = phase * 0.55 + 0.7;

      for (let line = 0; line < lines; line++) {
        const spread = (line - half) / half;
        ctx.globalAlpha = Math.min(1, (1 - Math.abs(spread) * 0.65) * baseAlpha);
        ctx.lineWidth = line % 4 === 0 ? 1.35 : 0.85;
        ctx.beginPath();

        for (let i = 0; i <= steps; i++) {
          const u = i / steps;
          const x = u * w;
          const body = Math.sin(u * kBody + phase + spread * 0.28);
          const ripples = Math.cos(u * kRip - phaseRip + spread * 1.1);
          const y =
            h * 0.51 +
            envArr[i] *
              h *
              (body * bodyAmp +
                ripples * ripAmp +
                spread * spreadAmp * Math.sin(u * Math.PI * 2 + phaseSpread));
          if (i === 0) ctx.moveTo(x, y);
          else ctx.lineTo(x, y);
        }
        ctx.stroke();
      }
    }

    ctx.globalAlpha = 1;

    if (cheer > 0) {
      const c = this.colors[0];
      const mixTarget = light ? 35 : 250;
      const color = `${Math.round(c[0] * 0.74 + mixTarget * 0.26)},${Math.round(c[1] * 0.74 + mixTarget * 0.26)},${Math.round(c[2] * 0.74 + mixTarget * 0.26)}`;
      const radius = Math.min(w * 0.32, h * 0.49) * Math.pow(age / 0.9, 0.68);
      for (let i = 0; i < 12; i++) {
        const angle = (i * Math.PI) / 6;
        const distance = radius * (i % 2 ? 1 : 1.25);
        ctx.fillStyle = `rgba(${color},${cheer * (i % 2 ? 0.45 : 0.72)})`;
        ctx.beginPath();
        ctx.arc(
          w * 0.5 + Math.cos(angle) * distance * 1.8,
          h * 0.5 + Math.sin(angle) * distance * 0.76,
          ((i % 3) + 1) * 0.85,
          0,
          Math.PI * 2,
        );
        ctx.fill();
      }
    }
  }

  destroy() {
    cancelAnimationFrame(this.frame);
    this.observer.disconnect();
    this.intersection.disconnect();
    document.removeEventListener('visibilitychange', this.onVisibility);
    this.motion.removeEventListener('change', this.onSchedule);
  }
}
