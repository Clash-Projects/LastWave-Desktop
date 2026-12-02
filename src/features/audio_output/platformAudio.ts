export type HostPlatform = 'windows' | 'macos' | 'linux';

export interface PlatformAudioCopy {
  driverName: string;
  exclusiveTitle: string;
  exclusiveDescription: string;
  exclusiveOffReason: string;
  mediaControlsTitle: string;
}

export function detectHostPlatform(): HostPlatform {
  if (typeof navigator === 'undefined') return 'windows';
  const ua = navigator.userAgent.toLowerCase();
  if (ua.includes('mac os') || ua.includes('macintosh')) return 'macos';
  if (ua.includes('linux') && !ua.includes('android')) return 'linux';
  return 'windows';
}

export function getPlatformAudioCopy(platform: HostPlatform): PlatformAudioCopy {
  if (platform === 'macos') {
    return {
      driverName: 'CoreAudio',
      exclusiveTitle: 'CoreAudio Hog Mode',
      exclusiveDescription: 'Claim exclusive DAC access and switch hardware sample rate',
      exclusiveOffReason: 'CoreAudio Hog mode is off',
      mediaControlsTitle: 'macOS Media Controls (Now Playing)',
    };
  }
  if (platform === 'linux') {
    return {
      driverName: 'ALSA / PipeWire',
      exclusiveTitle: 'Direct Hardware Output (ALSA / PipeWire)',
      exclusiveDescription: 'Bypass desktop mixer for native sample-rate bit-perfect output',
      exclusiveOffReason: 'Direct bit-perfect output is off',
      mediaControlsTitle: 'Linux Media Controls (MPRIS)',
    };
  }
  return {
    driverName: 'WASAPI',
    exclusiveTitle: 'WASAPI Exclusive Mode',
    exclusiveDescription: 'Bypass Windows mixer for direct bit-perfect DAC output',
    exclusiveOffReason: 'WASAPI Exclusive mode is off',
    mediaControlsTitle: 'Windows Media Controls (SMTC)',
  };
}

export interface OutputPathReasonInput {
  reason?: string;
  error?: string | null;
  exclusiveRequested?: boolean;
  exclusiveActive?: boolean;
  softwareVolume?: boolean;
  hardwareVolume?: boolean;
  peqActive?: boolean;
  dspActive?: boolean;
  crossfade?: boolean;
  speed?: number;
  resampling?: boolean;
  bitPerfectEnabled: boolean;
  exclusiveMode: boolean;
  eqEnabled: boolean;
  supportsExclusive: boolean;
  volumeRatio: number;
}

export function formatDriverMode(
  platform: HostPlatform,
  driver: string | undefined,
  exclusiveMode: boolean
): string {
  const drv =
    driver ?? (platform === 'macos' ? 'CoreAudio' : platform === 'linux' ? 'PipeWire' : 'WASAPI');
  if (!exclusiveMode) return `${drv} · Shared`;
  if (platform === 'macos') return `${drv} · Hog Mode`;
  if (platform === 'linux') {
    return drv === 'ALSA' ? 'ALSA · Direct Exclusive' : `${drv} · Passthrough`;
  }
  return `${drv} · Exclusive`;
}

export function describeOutputPath(
  platform: HostPlatform,
  input: OutputPathReasonInput
): { bitPerfect: boolean; badge: string; detail: string | null } {
  const copy = getPlatformAudioCopy(platform);
  if (input.error) {
    return { bitPerfect: false, badge: 'Exclusive Error', detail: input.error };
  }

  switch (input.reason) {
    case 'bitPerfect':
      return { bitPerfect: true, badge: 'Bit-Perfect', detail: null };
    case 'sharedMode':
      return {
        bitPerfect: false,
        badge: 'Shared / Mixer',
        detail: `${copy.driverName} shared mixer in path`,
      };
    case 'exclusiveUnavailable':
      return {
        bitPerfect: false,
        badge: 'Shared / Mixer',
        detail: 'Exclusive output unavailable on selected device',
      };
    case 'deviceUnavailable':
      return { bitPerfect: false, badge: 'Unavailable', detail: 'Output device unavailable' };
    case 'peqActive':
      return {
        bitPerfect: false,
        badge: 'DSP Active',
        detail: 'Parametric EQ DSP is active — disable EQ for bit-perfect pass-through',
      };
    case 'dspActive':
      return { bitPerfect: false, badge: 'DSP Active', detail: 'Audio DSP processing is active' };
    case 'loudnessActive':
      return {
        bitPerfect: false,
        badge: 'DSP Active',
        detail: 'Loudness normalization is on — turn Off for bit-perfect output',
      };
    case 'autoMixActive':
      return {
        bitPerfect: false,
        badge: 'DSP Active',
        detail: 'Timed AutoMix is active',
      };
    case 'crossfadeActive':
      return {
        bitPerfect: false,
        badge: 'DSP Active',
        detail: 'Crossfade is enabled — turn Off for bit-perfect output',
      };
    case 'speedNotUnity':
      return {
        bitPerfect: false,
        badge: 'DSP Active',
        detail: 'Playback speed ≠ 1.0x',
      };
    case 'pitchNotUnity':
      return {
        bitPerfect: false,
        badge: 'DSP Active',
        detail: 'Playback pitch ≠ 1.0x',
      };
    case 'softwareVolume':
      return {
        bitPerfect: false,
        badge: 'Software Vol',
        detail: `Software volume at ${Math.round(input.volumeRatio * 100)}% — set 100% for bit-perfect`,
      };
    case 'resampling':
      return {
        bitPerfect: false,
        badge: 'Resampling',
        detail: 'Sample rate converted to match device capabilities',
      };
    case 'formatConversion':
    case 'formatUnsupported':
      return {
        bitPerfect: false,
        badge: 'Converted',
        detail: 'Native PCM format unavailable on selected device',
      };
    default: {
      const hasDsp = Boolean(
        input.eqEnabled || input.peqActive || input.dspActive || input.crossfade || (input.speed && Math.abs(input.speed - 1) > 0.005)
      );
      const swVolBlocked = !input.hardwareVolume && input.volumeRatio < 0.999;
      const bitPerfect = Boolean(
        input.exclusiveActive &&
          input.exclusiveMode &&
          input.bitPerfectEnabled &&
          input.supportsExclusive &&
          !hasDsp &&
          !input.resampling &&
          !swVolBlocked
      );
      const detail = hasDsp
        ? 'Audio DSP processing is active'
        : !input.bitPerfectEnabled || !input.exclusiveMode
          ? copy.exclusiveOffReason
          : !input.supportsExclusive
            ? 'Selected device does not support exclusive output'
            : swVolBlocked
              ? `Software volume at ${Math.round(input.volumeRatio * 100)}% — set 100% for bit-perfect`
              : null;
      return {
        bitPerfect,
        badge: bitPerfect ? 'Bit-Perfect' : hasDsp ? 'DSP Active' : 'Shared / Mixer',
        detail,
      };
    }
  }
}

export interface SignalMetricsInput {
  bitPerfect: boolean;
  exclusiveActive: boolean;
  sourceIsLossless: boolean;
  sourceSampleRateHz: number;
  outputSampleRateHz: number;
  resampling: boolean;
  dspStageCount: number;
  hardwareVolume: boolean;
  volumeRatio: number;
  deviceAvailable: boolean;
}

export interface SignalCheckItem {
  id: string;
  label: string;
  detail: string;
  passed: boolean;
}

export interface SignalMetrics {
  fidelityScore: number;
  fidelityNote: string;
  dspScore: string;
  dspSummary: string;
  dspDetail: string;
  gainDbLabel: string;
  flags: string[];
  checks: SignalCheckItem[];
}

export function isLosslessTrackSource(codec?: string, qualityTier?: string): boolean {
  if (qualityTier === 'cdFlac' || qualityTier === 'hiRes96' || qualityTier === 'hiRes192') {
    return true;
  }
  const c = (codec || '').toUpperCase();
  return c.includes('FLAC') || c.includes('ALAC') || c.includes('WAV') || c.includes('PCM') || c.includes('AIFF');
}

export function formatGainDb(volumeRatio: number): string {
  const clamped = Math.max(0, Math.min(1, volumeRatio));
  if (clamped >= 0.999) return '0.0 dB';
  if (clamped <= 0.0001) return '-∞ dB';
  const db = 20 * Math.log10(clamped);
  return `${db.toFixed(1)} dB`;
}

export function computeSignalMetrics(input: SignalMetricsInput): SignalMetrics {
  const hasDsp = input.dspStageCount > 0;
  const unityVol = input.volumeRatio >= 0.999;
  const hwVol = input.exclusiveActive && input.hardwareVolume;
  const volClean = hwVol || unityVol;
  const rateMatched =
    input.sourceSampleRateHz > 0 &&
    input.outputSampleRateHz > 0 &&
    input.sourceSampleRateHz === input.outputSampleRateHz &&
    !input.resampling;

  // Fidelity score calibrated after LastWave-Native (only 100 on true lossless bit-perfect pass-through).
  let fidelity = input.sourceIsLossless ? 100 : 78;
  if (!input.exclusiveActive) fidelity -= 20;
  if (hasDsp) fidelity -= 10;
  if (input.resampling) fidelity -= 8;
  if (!hwVol && !unityVol) fidelity -= 5;
  if (!input.bitPerfect && fidelity === 100) fidelity = 95;
  fidelity = Math.max(15, Math.min(100, fidelity));

  const fidelityNote = input.bitPerfect
    ? 'Untouched lossless pass-through'
    : !input.exclusiveActive && hasDsp
      ? 'Shared OS mixer · DSP active'
      : !input.exclusiveActive
        ? 'Shared OS mixer in path'
        : hasDsp
          ? 'Exclusive path · DSP active'
          : input.resampling
            ? 'Exclusive path · Resampled'
            : 'Lossy stream transport';

  const dspScore = hasDsp ? 'Float32' : '—';
  const dspSummary = hasDsp ? 'Float32 · Active DSP' : 'Float64/Float32 · No DSP';
  const dspDetail = hasDsp
    ? `${input.dspStageCount} active stage${input.dspStageCount === 1 ? '' : 's'}`
    : 'Bypassed';

  const flags: string[] = [];
  if (rateMatched) flags.push('FOLLOW_SR');
  if (input.exclusiveActive) flags.push('EXCLUSIVE');
  else flags.push('SHARED_MIXER');
  if (hasDsp) flags.push('FLOAT32_DSP');
  else flags.push('BYPASS_DSP');
  if (hwVol) flags.push('HW_VOLUME');
  else if (unityVol) flags.push('UNITY_GAIN');
  else flags.push('SW_GAIN');
  if (input.sourceIsLossless) flags.push('LOSSLESS');
  if (input.bitPerfect) flags.push('BIT_PERFECT');

  const gainDb = formatGainDb(input.volumeRatio);
  const gainDbLabel = hwVol
    ? `Hardware · ${gainDb}`
    : unityVol
      ? '0.0 dB (Unity)'
      : `${gainDb} (${Math.round(input.volumeRatio * 100)}%)`;

  const checks: SignalCheckItem[] = [
    {
      id: 'source',
      label: 'Source Stream',
      detail: input.sourceIsLossless ? 'Lossless PCM source' : 'Lossy compressed stream decoded to PCM',
      passed: input.sourceIsLossless,
    },
    {
      id: 'clock',
      label: 'Sample Rate Clock',
      detail: rateMatched
        ? 'Native rate match (no resampler)'
        : input.exclusiveActive
          ? 'Resampled to nearest supported DAC rate'
          : 'OS mixer rate active',
      passed: rateMatched,
    },
    {
      id: 'dsp',
      label: 'DSP Pipeline',
      detail: hasDsp ? `${input.dspStageCount} processing stage(s) active` : 'All DSP bypassed cleanly',
      passed: !hasDsp,
    },
    {
      id: 'mixer',
      label: 'OS Mixer Bypass',
      detail: input.exclusiveActive ? 'Exclusive hardware output active' : 'Shared OS audio mixer in path',
      passed: input.exclusiveActive,
    },
    {
      id: 'volume',
      label: 'Volume Stage',
      detail: hwVol
        ? 'DAC hardware volume control'
        : input.exclusiveActive && unityVol
          ? '100% digital unity gain'
          : unityVol
            ? 'Mixed through OS gain staging'
            : `Software attenuation (${Math.round(input.volumeRatio * 100)}%)`,
      passed: input.exclusiveActive && volClean,
    },
    {
      id: 'device',
      label: 'Output Hardware',
      detail: input.deviceAvailable ? 'Output endpoint ready' : 'No audio endpoint detected',
      passed: input.deviceAvailable,
    },
  ];

  return {
    fidelityScore: fidelity,
    fidelityNote,
    dspScore,
    dspSummary,
    dspDetail,
    gainDbLabel,
    flags,
    checks,
  };
}
