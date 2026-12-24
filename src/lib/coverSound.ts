import { getCoverSoundEnabled, type EggTier } from "./coverRitual";

let ctx: AudioContext | null = null;
let noiseBuf: AudioBuffer | null = null;
let lastTapAt = -Infinity;
let lastCrackAt = -Infinity;
let lastChimeAt = -Infinity;

function audioContext(): AudioContext | null {
  if (typeof window === "undefined") return null;
  try {
    if (!ctx) {
      const Ctor =
        window.AudioContext ??
        (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
      if (!Ctor) return null;
      ctx = new Ctor();
    }
    if (ctx.state === "suspended") {
      void ctx.resume().catch(() => {});
    }
    return ctx.state === "closed" ? null : ctx;
  } catch {
    return null;
  }
}

function noiseSource(c: AudioContext): AudioBufferSourceNode {
  if (!noiseBuf || noiseBuf.sampleRate !== c.sampleRate) {
    const len = Math.floor(c.sampleRate * 0.15);
    noiseBuf = c.createBuffer(1, len, c.sampleRate);
    const data = noiseBuf.getChannelData(0);
    for (let i = 0; i < len; i++) data[i] = Math.random() * 2 - 1;
  }
  const src = c.createBufferSource();
  src.buffer = noiseBuf;
  return src;
}

function noiseBurst(
  c: AudioContext,
  at: number,
  dur: number,
  peak: number,
  freq: number,
  q = 2.2
) {
  const src = noiseSource(c);
  const filter = c.createBiquadFilter();
  filter.type = "bandpass";
  filter.frequency.setValueAtTime(freq, at);
  filter.Q.setValueAtTime(q, at);
  const gain = c.createGain();
  gain.gain.setValueAtTime(0.0001, at);
  gain.gain.exponentialRampToValueAtTime(peak, at + 0.004);
  gain.gain.exponentialRampToValueAtTime(0.0001, at + dur);
  src.connect(filter);
  filter.connect(gain);
  gain.connect(c.destination);
  src.start(at);
  src.stop(at + dur + 0.02);
}

function tone(
  c: AudioContext,
  at: number,
  dur: number,
  peak: number,
  fromFreq: number,
  toFreq = fromFreq,
  type: OscillatorType = "sine"
) {
  const osc = c.createOscillator();
  osc.type = type;
  osc.frequency.setValueAtTime(fromFreq, at);
  if (toFreq !== fromFreq) osc.frequency.exponentialRampToValueAtTime(toFreq, at + dur);
  const gain = c.createGain();
  gain.gain.setValueAtTime(0.0001, at);
  gain.gain.exponentialRampToValueAtTime(peak, at + 0.004);
  gain.gain.exponentialRampToValueAtTime(0.0001, at + dur);
  osc.connect(gain);
  gain.connect(c.destination);
  osc.start(at);
  osc.stop(at + dur + 0.02);
}

/** 木槌轻叩蛋壳：短促瓷壳脆响，带轻微音高抖动避免机械感。 */
export function playEggTap(intensity = 0.8): void {
  if (!getCoverSoundEnabled()) return;
  const c = audioContext();
  if (!c) return;
  const now = c.currentTime;
  if (now - lastTapAt < 0.055) return;
  lastTapAt = now;
  const jitter = 0.94 + Math.random() * 0.12;
  const p = Math.max(0.2, Math.min(1.2, intensity));
  noiseBurst(c, now, 0.032, 0.085 * p, 2500 * jitter, 2.6);
  tone(c, now, 0.04, 0.055 * p, 1750 * jitter, 950 * jitter, "triangle");
}

const TIER_NOTES: Record<EggTier, number[]> = {
  gold: [1046.5, 1318.5, 1568.0],
  silver: [987.77, 1174.66, 1479.98],
  bronze: [783.99, 987.77, 1174.66],
};

/** 碎壳揭晓：双层碎裂噪声 + 低音壳震；空壳（tier 为 null）只响壳声，品质泛音在连锁敲蛋时自动限流防刺耳。 */
export function playEggCrack(tier: EggTier | null): void {
  if (!getCoverSoundEnabled()) return;
  const c = audioContext();
  if (!c) return;
  const now = c.currentTime;
  if (now - lastCrackAt < 0.08) return;
  lastCrackAt = now;

  noiseBurst(c, now, 0.055, 0.14, 3400, 1.8);
  noiseBurst(c, now + 0.032, 0.075, 0.1, 2100, 1.6);
  if (!tier) {
    tone(c, now, 0.11, 0.085, 205, 88, "triangle");
    return;
  }
  tone(c, now, 0.08, 0.08, 250, 105, "triangle");

  if (now - lastChimeAt >= 0.32) {
    lastChimeAt = now;
    const notes = TIER_NOTES[tier] ?? TIER_NOTES.bronze;
    notes.forEach((f, i) => {
      tone(c, now + 0.06 + i * 0.065, 0.42, 0.042 - i * 0.006, f, f, "sine");
    });
  }
}
