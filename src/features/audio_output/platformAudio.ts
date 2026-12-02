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
      const bitPerfect =
        input.exclusiveMode && input.bitPerfectEnabled && input.supportsExclusive && !input.eqEnabled;
      const detail =
        !input.bitPerfectEnabled || !input.exclusiveMode
          ? copy.exclusiveOffReason
          : !input.supportsExclusive
            ? 'Selected device does not support exclusive output'
            : input.eqEnabled
              ? 'Parametric EQ DSP is active'
              : null;
      return {
        bitPerfect,
        badge: bitPerfect ? 'Bit-Perfect' : 'Shared / Mixer',
        detail,
      };
    }
  }
}
