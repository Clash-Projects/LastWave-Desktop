export type RepeatMode = 'off' | 'all' | 'one';
export type AudioQualityTier = 'dataSaver' | 'high' | 'cdFlac' | 'hiRes96' | 'hiRes192' | 'atmos';
export type NowPlayingStyle = 'standard' | 'minimal' | 'fullBleed';

export interface Track {
  id: string;
  videoId: string;
  title: string;
  artist: string;
  artists: string[];
  album: string;
  albumId?: string;
  durationSec: number;
  artworkUrl: string;
  accentColor: string;
  qualityTier: AudioQualityTier;
  sampleRateHz: number;
  bitDepth: number;
  codec: string;
  bitrateKbps: number;
  isExplicit?: boolean;
  /** As YouTube Music words it, e.g. "227M plays". */
  playCount?: string;
  isLocal?: boolean;
  localPath?: string;
  isDownloaded?: boolean;
  isPodcast?: boolean;
  bpm?: number;
  key?: string;
  canvasUrl?: string;
  playedAt?: string;
}

export interface Album {
  id: string;
  title: string;
  artist: string;
  year: number;
  artworkUrl: string;
  accentColor: string;
  trackIds: string[];
  type: 'Album' | 'EP' | 'Single';
}

export interface Artist {
  id: string;
  name: string;
  monthlyListeners: string;
  artworkUrl: string;
  bannerUrl: string;
  accentColor: string;
  bio: string;
  topTrackIds: string[];
  albumIds: string[];
  isFollowing?: boolean;
}

export type SearchResult =
  | { kind: 'track'; item: Track }
  | { kind: 'album'; item: Album }
  | { kind: 'artist'; item: Artist };

export type SearchHistoryEntry = { key: string } & (SearchResult | { kind: 'query'; query: string });

export interface Playlist {
  id: string;
  dbId?: number;
  name: string;
  description: string;
  artworkUrl: string;
  customCoverUrl?: string;
  accentColor: string;
  trackIds: string[];
  source: 'local' | 'youtube' | 'spotify' | 'generated';
  pinned?: boolean;
  owner: string;
  updatedAt: string;
}

export interface LyricWord {
  text: string;
  startMs: number;
  endMs: number;
  isBackground?: boolean;
}

export interface LyricLine {
  startMs: number;
  endMs: number;
  text: string;
  translation?: string;
  romanized?: string;
  words?: LyricWord[];
  agent?: string;
  /** First line of a new verse/chorus (blank line in the source, or a ≥2.5s pause). */
  stanzaStart?: boolean;
}

export interface LyricsDocument {
  trackId: string;
  provider: string;
  synced: boolean;
  wordSynced: boolean;
  isInstrumental?: boolean;
  lines: LyricLine[];
}

export interface PodcastEpisode {
  id: string;
  showId: string;
  showTitle?: string;
  title: string;
  description: string;
  publishedAt: string;
  durationSec: number;
  resumeSec: number;
  artworkUrl: string;
}

export interface PodcastShow {
  id: string;
  title: string;
  publisher: string;
  artworkUrl: string;
  description: string;
  episodes: PodcastEpisode[];
}

export interface PodcastShelfItem {
  title: string;
  shows: PodcastShow[];
  episodes: PodcastEpisode[];
}

export interface HomeEntityItem {
  kind: 'album' | 'artist' | 'playlist' | 'mix';
  id: string;
  name: string;
  subtitle: string;
  browseId: string;
  playlistId: string;
  artworkUrl: string;
}

export interface HomeShelfItem {
  title: string;
  subtitle: string;
  tracks: Track[];
  trackCards: Track[];
  entities: HomeEntityItem[];
}

export interface GenreItem {
  id: string;
  name: string;
  color: string;
  subtitle: string;
  trackIds: string[];
}

export interface AudioDevice {
  id: string;
  name: string;
  driver: 'WASAPI' | 'CoreAudio' | 'PipeWire' | 'ALSA' | 'PulseAudio';
  maxSampleRateHz: number;
  maxBitDepth: number;
  supportsExclusive: boolean;
  isDefault: boolean;
}

export interface DownloadItem {
  trackId: string;
  key?: string;
  title?: string;
  artist?: string;
  artworkUrl?: string;
  error?: string;
  status: 'queued' | 'downloading' | 'completed' | 'failed';
  progress: number;
  sizeMb: number;
  format: string;
  localPath: string;
  playlistFolder?: string;
}

export interface ToastMessage {
  id: string;
  title: string;
  subtitle?: string;
  severity: 'info' | 'success' | 'warning' | 'error';
  actionLabel?: string;
  onAction?: () => void;
}
