import type { CardRenderer } from './shareCardRenderer';
import type { Clip } from './shareClip';

export interface ClipJob {
  renderer: CardRenderer;
  clip: Clip;
  offsetMs: number;
  /** The Canvas loop, when it is the background. */
  motion: Blob | null;
  /** Shown instead when the loop can't be decoded. */
  still: CanvasImageSource | null;
  high: boolean;
  signal: AbortSignal;
  onProgress: (done: number, frame: HTMLCanvasElement) => void;
}

const SAMPLE_RATE = 48_000;
const GIF_FRAME_MS = 80; // GIF delays are whole hundredths of a second

function canvasFor(renderer: CardRenderer, shortSide: number): HTMLCanvasElement {
  const k = shortSide / Math.min(renderer.width, renderer.height);
  const canvas = document.createElement('canvas');
  // H.264 needs even sizes.
  canvas.width = Math.round((renderer.width * k) / 2) * 2;
  canvas.height = Math.round((renderer.height * k) / 2) * 2;
  return canvas;
}

/** Lets the page paint and take clicks between frames; unlike a timer it isn't slowed when hidden. */
function breathe(): Promise<void> {
  return new Promise((resolve) => {
    const { port1, port2 } = new MessageChannel();
    port1.onmessage = () => {
      port1.close();
      resolve();
    };
    port2.postMessage(0);
  });
}

/** One Canvas frame per time in `times` (seconds), looping the clip. */
async function* backdropFrames(
  job: ClipJob,
  times: number[],
  canvas: HTMLCanvasElement
): AsyncGenerator<CanvasImageSource | null> {
  if (job.motion) {
    const { BlobSource, CanvasSink, Input, MP4, QTFF } = await import('mediabunny');
    const input = new Input({ source: new BlobSource(job.motion), formats: [MP4, QTFF] });
    try {
      const track = await input.getPrimaryVideoTrack();
      if (track && (await track.canDecode())) {
        const first = await track.getFirstTimestamp();
        const length = (await track.computeDuration()) - first;
        const sink = new CanvasSink(track, {
          width: canvas.width,
          height: canvas.height,
          fit: 'cover',
          poolSize: 2,
        });
        let last = job.still;
        for await (const frame of sink.canvasesAtTimestamps(times.map((s) => first + (length > 0 ? s % length : 0)))) {
          if (frame) last = frame.canvas;
          yield last;
        }
        return;
      }
    } finally {
      input.dispose();
    }
  }
  for (let i = 0; i < times.length; i++) yield job.still;
}

/** Draws every frame of the clip onto `canvas` and hands each to `encode`. */
async function drawClip(
  job: ClipJob,
  canvas: HTMLCanvasElement,
  ctx: CanvasRenderingContext2D,
  frameSec: number,
  encode: (atSec: number) => Promise<void> | void
) {
  const { clip } = job;
  const count = Math.max(1, Math.floor((clip.endMs - clip.startMs) / 1000 / frameSec));
  const times = Array.from({ length: count }, (_, i) => i * frameSec);
  let i = 0;
  for await (const backdrop of backdropFrames(job, times, canvas)) {
    job.signal.throwIfAborted();
    const t = clip.startMs + times[i] * 1000;
    job.renderer.draw(ctx, t, backdrop, t + job.offsetMs);
    await encode(times[i]);
    i++;
    if (i % 3 === 0) {
      job.onProgress(i / count, canvas);
      await breathe();
    }
  }
}

/** Interleaved s16 samples as an AudioBuffer, with short fades so the cut doesn't click. */
function toAudioBuffer(pcm: ArrayBuffer, maxMs: number): AudioBuffer {
  const samples = new Int16Array(pcm);
  const length = Math.min(samples.length >> 1, Math.floor((maxMs / 1000) * SAMPLE_RATE));
  const buffer = new AudioBuffer({ length, numberOfChannels: 2, sampleRate: SAMPLE_RATE });
  const fadeIn = SAMPLE_RATE * 0.15;
  const fadeOut = SAMPLE_RATE * 0.4;
  for (let ch = 0; ch < 2; ch++) {
    const out = buffer.getChannelData(ch);
    for (let i = 0; i < length; i++) {
      out[i] = (samples[i * 2 + ch] / 32768) * Math.min(1, i / fadeIn, (length - i) / fadeOut);
    }
  }
  return buffer;
}

export async function renderVideo(job: ClipJob, fps: number, pcm: ArrayBuffer | null): Promise<Blob> {
  const { AudioBufferSource, BufferTarget, CanvasSource, getFirstEncodableAudioCodec, getFirstEncodableVideoCodec, Mp4OutputFormat, Output } =
    await import('mediabunny');
  const canvas = canvasFor(job.renderer, job.high ? 1080 : 720);
  const { width, height } = canvas;
  const bitrate = Math.round(width * height * (fps > 30 ? 4.5 : 3));
  const codec = await getFirstEncodableVideoCodec(['avc', 'vp9', 'av1'], { width, height, bitrate, frameRate: fps });
  if (!codec) throw new Error("This system can't make videos. Try a GIF instead.");
  const audioCodec = pcm
    ? await getFirstEncodableAudioCodec(['aac', 'opus', 'pcm-s16'], { numberOfChannels: 2, sampleRate: SAMPLE_RATE, bitrate: 192_000 })
    : null;
  if (pcm && !audioCodec) throw new Error("This system can't add sound. Turn off song audio to save without it.");

  const target = new BufferTarget();
  const output = new Output({ format: new Mp4OutputFormat({ fastStart: 'in-memory' }), target });
  const video = new CanvasSource(canvas, { codec, bitrate, keyFrameInterval: 2 });
  output.addVideoTrack(video, { frameRate: fps });
  const audio = audioCodec
    ? new AudioBufferSource(audioCodec === 'pcm-s16' ? { codec: audioCodec } : { codec: audioCodec, bitrate: 192_000 })
    : null;
  if (audio) output.addAudioTrack(audio);
  await output.start();
  try {
    await drawClip(job, canvas, canvas.getContext('2d')!, 1 / fps, (at) => video.add(at, 1 / fps));
    video.close();
    if (audio && pcm) {
      await audio.add(toAudioBuffer(pcm, job.clip.endMs - job.clip.startMs));
      audio.close();
    }
    await output.finalize();
  } catch (err) {
    await output.cancel().catch(() => {});
    throw err;
  }
  if (!target.buffer) throw new Error('The video came out empty');
  return new Blob([target.buffer], { type: 'video/mp4' });
}

export async function renderGif(job: ClipJob): Promise<Blob> {
  const { GIFEncoder, applyPalette, quantize } = await import('gifenc');
  const canvas = canvasFor(job.renderer, job.high ? 540 : 360);
  const { width, height } = canvas;
  const ctx = canvas.getContext('2d', { willReadFrequently: true })!;
  const gif = GIFEncoder();
  await drawClip(job, canvas, ctx, GIF_FRAME_MS / 1000, () => {
    const { data } = ctx.getImageData(0, 0, width, height);
    const palette = quantize(data, 256);
    gif.writeFrame(applyPalette(data, palette), width, height, { palette, delay: GIF_FRAME_MS });
  });
  gif.finish();
  return new Blob([gif.bytes()], { type: 'image/gif' });
}

export async function renderImage(
  renderer: CardRenderer,
  backdrop: CanvasImageSource | null,
  songMs: number,
  high: boolean
): Promise<Blob> {
  const canvas = canvasFor(renderer, high ? 2160 : 1080);
  renderer.draw(canvas.getContext('2d')!, null, backdrop, songMs);
  const blob = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, 'image/png'));
  if (!blob) throw new Error("Couldn't render the card");
  return blob;
}
