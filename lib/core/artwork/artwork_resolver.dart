import 'package:cached_network_image/cached_network_image.dart';
import 'package:flutter/widgets.dart';

import 'artwork_cache.dart';

/// Central artwork pipeline — the ONLY place artwork URLs are normalized,
/// sized, deduplicated, preloaded, and fallen back.
///
/// Pipeline: metadata source → model field → [ArtworkResolver] →
/// [CachedNetworkImage] → widget. Every stage is audited here:
///
/// - null / "null" / "undefined" / "N/A" / empty → rejected, never fetched.
/// - whitespace / newlines trimmed; schemeless `//host/…` → `https:`;
///   missing scheme with known host → `https://`. Query parameters are
///   NEVER stripped (CDN signatures live there; stripping expires URLs).
/// - http → https upgrade for image CDNs (ytimg, googleusercontent,
///   last.fm, deezer, spotify, apple). Plain http kept only for
///   unrecognized hosts to avoid breaking LAN servers.
/// - redirects: left to the HTTP client (CachedNetworkImage follows them).
/// - resolution: [sized] rewrites ONLY recognized size patterns
///   (googleusercontent `=wX-hY` / `/wX-hY/`, ytimg `hqdefault→mq/sd/maxres`
///   for large targets); unknown patterns return the original so we never
///   404 a hand-built URL. Small rows ≈96px, grids ≈300px, Now Playing
///   ≈640px (backing pixels, clamped).
/// - cache: memory via image cache + disk via cached_network_image.
///   Failures are NEVER permanently cached: on error we evict that URL
///   and advance the fallback chain; a single timed retry is allowed for
///   transient blips.
/// - dedup: identical in-flight preloads share one future.
/// - race: widgets carry a generation counter; rapid A→B→C→D switches can
///   never let B/C overwrite D when an older request finishes late.
/// - preload: [preload] warms current + next artwork off the critical path.
enum ArtworkKind { track, album, artist }

class ArtworkRequest {
  final ArtworkKind kind;
  final List<String> candidates;
  final String label;
  final double targetPx;
  final String videoId;
  const ArtworkRequest({
    required this.kind,
    required this.candidates,
    this.label = '',
    this.targetPx = 300,
    this.videoId = '',
  });
}

class ResolvedArtwork {
  final List<String> urls;
  final bool isFallback;
  const ResolvedArtwork(this.urls, {this.isFallback = false});
}

class ArtworkResolver {
  ArtworkResolver._();

  static const _badTokens = {
    '',
    'null',
    'undefined',
    'n/a',
    'na',
    'none',
  };

  static final Map<String, Future<void>> _inflightPreloads = {};

  /// Track hierarchy: track → album → related → generated fallback.
  static ArtworkRequest track({
    String trackArt = '',
    String albumArt = '',
    String relatedArt = '',
    String label = '',
    double targetPx = 160,
  }) =>
      ArtworkRequest(
        kind: ArtworkKind.track,
        candidates: [trackArt, albumArt, relatedArt],
        label: label,
        targetPx: targetPx,
      );

  /// Album hierarchy: album → representative track → generated.
  static ArtworkRequest album({
    String albumArt = '',
    String representativeArt = '',
    String label = '',
    double targetPx = 300,
  }) =>
      ArtworkRequest(
        kind: ArtworkKind.album,
        candidates: [albumArt, representativeArt],
        label: label,
        targetPx: targetPx,
      );

  /// Artist hierarchy: real image → associated → generated.
  /// (Collages compose at the widget layer from multiple resolved URLs.)
  static ArtworkRequest artist({
    String artistImage = '',
    String associatedArt = '',
    String label = '',
    double targetPx = 256,
  }) =>
      ArtworkRequest(
        kind: ArtworkKind.artist,
        candidates: [artistImage, associatedArt],
        label: label,
        targetPx: targetPx,
      );

  static ResolvedArtwork resolve(ArtworkRequest request) {
    final primary = <String>{};
    final fallback = <String>{};
    for (final raw in request.candidates) {
      final n = normalize(raw);
      if (n == null) continue;
      final host = Uri.parse(n).host;
      final isYoutube = ['ytimg.com', 'googleusercontent.com', 'ggpht.com']
          .any((domain) => host == domain || host.endsWith('.$domain'));
      // High-authority official artwork CDNs (Apple/iTunes, Qobuz, Spotify, Deezer)
      // take primary priority; YouTube video stills and thumbnails are fallbacks.
      final target = isYoutube ? fallback : primary;
      target.add(sized(n, request.targetPx));
      target.add(n);
      if (host == 'i.ytimg.com' || host.endsWith('.ytimg.com')) {
        final uri = Uri.parse(n);
        if (uri.pathSegments.length == 3) {
          final id = uri.pathSegments[1];
          if (RegExp(r'^[\w-]{11}$').hasMatch(id)) {
            // 16:9 with no letterbox bars (hqdefault is 4:3 with bars),
            // so a missing hq720 still squeezes cleanly into 1:1.
            fallback.add('https://i.ytimg.com/vi/$id/mqdefault.jpg');
            fallback.add('https://i.ytimg.com/vi/$id/hqdefault.jpg');
          }
        }
      }
    }
    final id = request.videoId.trim();
    if (RegExp(r'^[\w-]{11}$').hasMatch(id)) {
      fallback.add('https://i.ytimg.com/vi/$id/hqdefault.jpg');
      fallback.add('https://i.ytimg.com/vi/$id/mqdefault.jpg');
      if (request.targetPx >= 400) {
        fallback.add('https://i.ytimg.com/vi/$id/maxresdefault.jpg');
      }
    }
    final urls = {...primary, ...fallback}.toList();
    return ResolvedArtwork(urls, isFallback: urls.isEmpty);
  }

  /// Normalize without destroying CDN signatures. Returns null when the
  /// URL is unusable so callers advance the chain instead of fetching it.
  static String? normalize(String raw) {
    var s = raw.trim().replaceAll(RegExp(r'\s+'), '');
    if (s.isEmpty) return null;
    final lower = s.toLowerCase();
    if (_badTokens.contains(lower)) return null;
    if (lower.contains('2a96cbd8') ||
        lower.contains('default_album') ||
        lower.contains('noimage')) {
      return null;
    }
    if (s.startsWith('//')) s = 'https:$s';
    Uri? uri;
    try {
      uri = Uri.parse(s);
    } catch (_) {
      return null;
    }
    if (!uri.hasScheme) {
      // Bare host/path (e.g. "i.ytimg.com/…") → https.
      try {
        uri = Uri.parse('https://$s');
      } catch (_) {
        return null;
      }
    }
    if (uri.scheme != 'http' && uri.scheme != 'https') return null;
    final host = uri.host.toLowerCase();
    if (host.isEmpty) return null;
    if (uri.scheme == 'http' && _tlsHosts.any(host.contains)) {
      uri = uri.replace(scheme: 'https');
    }
    final out = uri.toString();
    if (out.length < 12 || !out.contains('.')) return null;
    return out;
  }

  static const _tlsHosts = [
    'ytimg.com',
    'googleusercontent.com',
    'ggpht.com',
    'last.fm',
    'lastfm',
    'deezer.com',
    'dzcdn.net',
    'spotifycdn.com',
    'scdn.co',
    'mzstatic.com',
    'apple.com',
    'i.scdn.co',
    'qobuz.com',
    'static.qobuz.com',
  ];

  /// Pick an appropriate rendition for recognized patterns only.
  static String sized(String url, double targetPx) {
    // Snapped to the shared ladder: a free-running `size × dpr` here gave
    // every layout width (and every frame of a size animation) its own
    // URL — a new download, disk file and decode for the same cover.
    final px = ArtworkCache.bucket(targetPx.clamp(64, 1024)) ?? 64;
    // Apple Music / iTunes: is1-ssl.mzstatic.com or apple.com /100x100bb.jpg or /{w}x{h}bb.jpg
    if (url.contains('mzstatic.com') || url.contains('apple.com')) {
      var next = url.replaceAllMapped(
        RegExp(r'\d+x\d+bb'),
        (_) => '${px}x${px}bb',
      );
      next = next
          .replaceAll('{w}', '$px')
          .replaceAll('{h}', '$px')
          .replaceAll('{f}', 'jpg');
      return next;
    }
    // Qobuz: static.qobuz.com/images/covers/..._\d+.jpg
    if (url.contains('qobuz.com')) {
      if (px >= 400) {
        return url.replaceAll(RegExp(r'_\d+\.jpg$'), '_600.jpg');
      }
    }
    // googleusercontent / ggpht: =wX-hY[-c] or /wX-hY/.
    if (url.contains('googleusercontent.com') ||
        url.contains('ggpht.com')) {
      var next = url.replaceAllMapped(
        RegExp(r'=w\d+(-h\d+)?(-c)?(-p)?(-l\d+)?(-rj)?'),
        (_) => '=w$px-h$px-l90-rj',
      );
      if (next == url) {
        next = url.replaceAllMapped(
          RegExp(r'/w\d+(-h\d+)?/'),
          (_) => '/w$px-h$px/',
        );
      }
      if (next != url) return next;
    }
    // YouTube thumbs: hqdefault is 480x360 and reliably returns 200 OK.
    // Small rows (px < 300) can use mqdefault (320x180).
    // sddefault / maxresdefault often 404 on YouTube Music tracks, causing
    // artwork drop-off and eviction; keep hqdefault as reliable source.
    if (url.contains('ytimg.com')) {
      if (px < 300 && url.contains('hqdefault')) {
        return url.replaceAll('hqdefault', 'mqdefault');
      }
    }
    return url;
  }

  /// Warm current + next artwork. Deduplicates identical in-flight work,
  /// never throws (preload is best-effort, off the critical path).
  ///
  /// [targetPx] is PHYSICAL pixels. The URL and decode size go through the
  /// same ladder as [WaveArtwork], so the warmed entry is exactly the one
  /// the widget will look up (it used to warm a different URL + key).
  static Future<void> preload(
      BuildContext context, Iterable<String> urls,
      {double targetPx = 300}) {
    final tasks = <Future<void>>[];
    final px = ArtworkCache.bucket(targetPx.clamp(64, 1024));
    for (final raw in urls) {
      final n = normalize(raw);
      if (n == null) continue;
      final finalUrl = sized(n, targetPx);
      final key = '$finalUrl|$px';
      if (_inflightPreloads.containsKey(key)) {
        tasks.add(_inflightPreloads[key]!);
        continue;
      }
      final provider = ArtworkCache.provider(finalUrl, decodePx: px);
      final task = precacheImage(provider, context).catchError((_) {});
      _inflightPreloads[key] = task;
      task.whenComplete(() => _inflightPreloads.remove(key));
      tasks.add(task);
    }
    return Future.wait(tasks).then((_) {});
  }

  /// Decoded images kept resident regardless of imageCache pressure
  /// (current + upcoming Now Playing covers), so closing and reopening the
  /// page never re-decodes or re-downloads them. A listened image stream is
  /// "live" to the ImageCache and is never evicted by its size budget.
  static final Map<String, (ImageStream, ImageStreamListener)> _pins = {};

  static void _unpin(String key) {
    final pin = _pins.remove(key);
    if (pin != null) pin.$1.removeListener(pin.$2);
  }

  /// Pin exactly [urls] at [targetPx] physical px; anything pinned before
  /// and not in this set is released.
  static void pinOnly(Iterable<String> urls, {required double targetPx}) {
    final px = ArtworkCache.bucket(targetPx.clamp(64, 1024));
    final wanted = <String, ImageProvider<Object>>{};
    for (final raw in urls) {
      final n = normalize(raw);
      if (n == null) continue;
      final finalUrl = sized(n, targetPx);
      wanted['$finalUrl|$px'] = ArtworkCache.provider(finalUrl, decodePx: px);
    }
    for (final key in _pins.keys.toList()) {
      if (!wanted.containsKey(key)) _unpin(key);
    }
    wanted.forEach((key, provider) {
      if (_pins.containsKey(key)) return;
      final stream = provider.resolve(ImageConfiguration.empty);
      final listener = ImageStreamListener(
        (_, _) {},
        // A failed load must not stay pinned (or be retried forever).
        onError: (_, _) => _unpin(key),
      );
      _pins[key] = (stream, listener);
      stream.addListener(listener);
    });
  }

  static Future<void> evict(String url) async {
    try {
      await CachedNetworkImage.evictFromCache(
        url,
        cacheManager: ArtworkCache.instance,
      );
    } catch (_) {}
  }

  /// Disk bounding lives in [ArtworkCache] (object-count LRU + 60-day
  /// stale period). Kept as the single startup call site.
  static void trimDiskCacheIfNeeded() {}
}
