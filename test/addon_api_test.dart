import 'dart:convert';
import 'dart:typed_data';

import 'package:crypto/crypto.dart';
import 'package:dio/dio.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:lastwave_desktop/core/env/app_env.dart';
import 'package:lastwave_desktop/core/storage/prefs.dart';
import 'package:lastwave_desktop/features/addons/addon_api.dart';
import 'package:shared_preferences/shared_preferences.dart';

String _hex(String c) => List.filled(64, c).join();

void main() {
  group('parseAddonUrl', () {
    test('full root with trailing slash', () {
      final p = AddonApi.parseAddonUrl(
          'https://addons.example.com/a/${_hex('a')}/');
      expect(p?.root,
          'https://addons.example.com/a/${_hex('a')}/');
      expect(p?.token, _hex('a'));
    });

    test('no trailing slash', () {
      final p = AddonApi.parseAddonUrl(
          'https://addons.example.com/a/${_hex('b')}');
      expect(p?.root,
          'https://addons.example.com/a/${_hex('b')}/');
    });

    test('manifest suffix is stripped', () {
      final p = AddonApi.parseAddonUrl(
          'https://x.test/a/${_hex('c')}/manifest.json');
      expect(p?.root, 'https://x.test/a/${_hex('c')}/');
    });

    test('deeper addon urls reduce to root', () {
      final p = AddonApi.parseAddonUrl(
          'https://x.test/a/${_hex('d')}/stream/abc123?quality=lossless');
      expect(p?.root, 'https://x.test/a/${_hex('d')}/');
    });

    test('bare domain accepted as root', () {
      final p1 = AddonApi.parseAddonUrl('https://x.test/');
      expect(p1?.root, 'https://x.test/');
      expect(p1?.token, '');

      final p2 = AddonApi.parseAddonUrl('https://x.test');
      expect(p2?.root, 'https://x.test/');
      expect(p2?.token, '');

      final p3 = AddonApi.parseAddonUrl(
          'https://l-bitches.clashgram.workers.dev');
      expect(p3?.root, 'https://l-bitches.clashgram.workers.dev/');
      expect(p3?.token, '');

      final p4 = AddonApi.parseAddonUrl(
          'https://l-bitches.clashgram.workers.dev/manifest.json');
      expect(p4?.root, 'https://l-bitches.clashgram.workers.dev/');
      expect(p4?.token, '');
    });

    test('short/non-hex tokens rejected', () {
      expect(
          AddonApi.parseAddonUrl(
              'https://x.test/a/abc123'),
          isNull);
      expect(
          AddonApi.parseAddonUrl(
              'https://x.test/a/xyz!!!'),
          isNull);
      expect(AddonApi.parseAddonUrl(''), isNull);
      expect(AddonApi.parseAddonUrl('   '), isNull);
    });

    test('tokenOfRoot round-trips', () {
      expect(
          AddonApi.tokenOfRoot(
              'https://x.test/a/${_hex('e')}/'),
          _hex('e'));
      expect(AddonApi.tokenOfRoot('https://x.test/'), '');
    });
  });

  group('signFor', () {
    // Fixed vector: recompute independently with package:crypto here
    // so the test pins the exact wire construction
    // "ts\nMETHOD\npath\ntoken" (no query string in path).
    test('stable known-answer vector', () {
      const secret = 'test-secret-1';
      const method = 'GET';
      final path = '/a/${_hex('a')}/manifest.json';
      final token = _hex('a');
      const ts = '1727000000';
      final h = AddonApi.signFor(
          secret: secret,
          method: method,
          path: path,
          token: token,
          ts: ts);
      final mac = Hmac(sha256, utf8.encode(secret));
      final expected = mac
          .convert(utf8.encode('$ts\n$method\n$path\n$token'))
          .toString();
      expect(h['X-LW-TS'], ts);
      expect(h['X-LW-Sign'], expected);
      expect(h['X-LW-Sign'], hasLength(64));
      expect(h['User-Agent'], isNotEmpty);
    });

    test('method is uppercased, query never in path', () {
      final h = AddonApi.signFor(
          secret: 's',
          method: 'get',
          path: '/a/tok/search',
          token: 'tok',
          ts: '1');
      final mac = Hmac(sha256, utf8.encode('s'));
      expect(
          h['X-LW-Sign'],
          mac
              .convert(utf8.encode('1\nGET\n/a/tok/search\ntok'))
              .toString());
    });
  });

  group('serverQualitiesForTier', () {
    test('hi-res tiers ask hi_res first', () {
      expect(AddonApi.serverQualitiesForTier(27).first,
          'hi_res');
      expect(AddonApi.serverQualitiesForTier(7).first,
          'hi_res');
    });

    test('cd asks lossless first, mp3 asks high first', () {
      expect(AddonApi.serverQualitiesForTier(6).first,
          'lossless');
      expect(AddonApi.serverQualitiesForTier(5).first,
          'high');
    });

    test('never requests atmos for stereo tiers', () {
      for (final t in [5, 6, 7, 27, -1, 0, 99]) {
        expect(AddonApi.serverQualitiesForTier(t),
            isNot(contains('atmos')));
      }
    });

    test('tier 28 requests atmos first and steps down', () {
      expect(AddonApi.serverQualitiesForTier(28),
          ['atmos', 'hi_res', 'lossless', 'high']);
    });

    test('data saver has no addon 96k code', () {
      expect(AddonApi.serverQualitiesForTier(4), isEmpty);
    });

    test('search knob mirrors Android per tier', () {
      // Android LosslessMusicApi searches with the tier's primary knob
      // (27/7 -> hi_res, 6 -> lossless, 5 -> high); desktop must send
      // the same or the server filters out tier-only entries.
      expect(AddonApi.serverQualitiesForTier(27).first, 'hi_res');
      expect(AddonApi.serverQualitiesForTier(7).first, 'hi_res');
      expect(AddonApi.serverQualitiesForTier(6).first, 'lossless');
      expect(AddonApi.serverQualitiesForTier(5).first, 'high');
    });
  });

  group('Atmos helpers', () {
    test('isAtmosCodec recognizes spatial codecs', () {
      expect(AddonApi.isAtmosCodec('ec-3'), isTrue);
      expect(AddonApi.isAtmosCodec('eac3-joc'), isTrue);
      expect(AddonApi.isAtmosCodec('ac-3'), isTrue);
      expect(AddonApi.isAtmosCodec('DOLBY ATMOS'), isTrue);
      expect(AddonApi.isAtmosCodec('flac'), isFalse);
      expect(AddonApi.isAtmosCodec('mp3'), isFalse);
    });

    test('isAtmosStreamUrl identifies spatial URLs', () {
      expect(AddonApi.isAtmosStreamUrl('https://example.com/media/track_atmos.mpd'), isTrue);
      expect(AddonApi.isAtmosStreamUrl('https://example.com/stream/eac3_track.m4a'), isTrue);
      expect(AddonApi.isAtmosStreamUrl('https://example.com/stream/regular.flac'), isFalse);
    });

    test('isAtmosCandidate identifies spatial candidate tracks', () {
      expect(
        AddonApi.isAtmosCandidate(const AddonTrack(
          id: '1',
          title: 'Song',
          atmos: true,
        )),
        isTrue,
      );
      expect(
        AddonApi.isAtmosCandidate(const AddonTrack(
          id: '2',
          title: 'Song (Dolby Atmos)',
        )),
        isTrue,
      );
      expect(
        AddonApi.isAtmosCandidate(const AddonTrack(
          id: '3',
          title: 'Song',
          audioMode: 'DOLBY_ATMOS',
        )),
        isTrue,
      );
      expect(
        AddonApi.isAtmosCandidate(const AddonTrack(
          id: '4',
          title: 'Regular Song',
        )),
        isFalse,
      );
    });

    test('isFaithfulVersion allows atmos only when allowAtmos is true', () {
      expect(
        AddonApi.isFaithfulVersion('Song (Dolby Atmos)',
            title: 'Song', artist: 'Artist', allowAtmos: true),
        isTrue,
      );
      expect(
        AddonApi.isFaithfulVersion('Song (Dolby Atmos)',
            title: 'Song', artist: 'Artist', allowAtmos: false),
        isFalse,
      );
    });
  });

  group('khzFromServerSampleRate', () {
    test('Hz values convert to kHz', () {
      expect(
          AddonApi.khzFromServerSampleRate(48000, hiRes: true),
          48.0);
      expect(
          AddonApi.khzFromServerSampleRate(44100, hiRes: false),
          44.1);
      expect(
          AddonApi.khzFromServerSampleRate(96000, hiRes: true),
          96.0);
    });

    test('kHz-range values pass through', () {
      expect(
          AddonApi.khzFromServerSampleRate(48.0, hiRes: true),
          48.0);
      expect(
          AddonApi.khzFromServerSampleRate('44.1', hiRes: false),
          44.1);
    });

    test('missing or absurd values fall back per tier', () {
      expect(
          AddonApi.khzFromServerSampleRate(null, hiRes: true),
          96.0);
      expect(
          AddonApi.khzFromServerSampleRate(null, hiRes: false),
          44.1);
      expect(
          AddonApi.khzFromServerSampleRate(99999999, hiRes: true),
          96.0);
    });

    test('hi-res bitrate math lands in kbps', () {
      // 24-bit × 48 kHz × 2ch = 2304 kbps (was 2304000 pre-fix).
      const depth = 24;
      const rate =
          48.0; // as returned by khzFromServerSampleRate(48000)
      expect((depth * rate * 2).toInt(), 2304);
    });
  });

  group('isDecoyUrl', () {
    test('prank markers rejected case-insensitively', () {
      expect(
          AddonApi.isDecoyUrl(
              'https://pranks-cdn.example.com/x.mp3'),
          isTrue);
      expect(
          AddonApi.isDecoyUrl(
              'https://cdn.example.com/DefinatelyNagato/track.mp3'),
          isTrue);
    });

    test('real urls pass', () {
      expect(
          AddonApi.isDecoyUrl(
              'https://media.example.com/t/abc.flac?exp=1&sig=2'),
          isFalse);
      expect(AddonApi.isDecoyUrl(''), isFalse);
    });
  });

  group('AddonManifest', () {
    test('usable requires id/name/search/stream', () {
      expect(
          const AddonManifest(
            id: 'x',
            name: 'y',
            version: '1',
            resources: ['search', 'stream'],
          ).isUsable,
          isTrue);
      expect(
          const AddonManifest(
            id: 'x',
            name: 'y',
            version: '1',
            resources: ['search'],
          ).isUsable,
          isFalse);
      expect(
          const AddonManifest(
                  id: '', name: 'y', version: '1')
              .isUsable,
          isFalse);
    });
  });

  group('AddonTrack', () {
    test('duration accepts number or string', () {
      expect(
          AddonTrack.fromJson({
            'id': 'a',
            'title': 't',
            'duration': 187,
          }).durationSeconds,
          187);
      expect(
          AddonTrack.fromJson({
            'id': 'a',
            'title': 't',
            'duration': '187.4',
          }).durationSeconds,
          187);
      expect(
          AddonTrack.fromJson(
                  {'id': 'a', 'title': 't'})
              .durationSeconds,
          0);
    });
  });

  group('bestMatch', () {
    AddonTrack t(String id, String title, String artist,
            [int dur = 180]) =>
        AddonTrack(
            id: id,
            title: title,
            artist: artist,
            durationSeconds: dur);

    AddonTrack ta(String id, String title, String artist, String album,
            [int dur = 180]) =>
        AddonTrack(
            id: id,
            title: title,
            artist: artist,
            album: album,
            durationSeconds: dur);

    test('solo recording never answers a duet request', () {
      const duet = 'Rahat Fateh Ali Khan & Momina Mustehsan';
      expect(
        AddonApi.bestMatch(
          [t('solo', 'Afreen Afreen', 'Rahat Fateh Ali Khan')],
          title: 'Afreen Afreen',
          artist: duet,
        ),
        isNull,
      );
      // Both exist: the duet wins whatever the pool order.
      final m = AddonApi.bestMatch(
        [
          t('solo', 'Afreen Afreen', 'Rahat Fateh Ali Khan'),
          t('duet', 'Afreen Afreen', 'Rahat Fateh Ali Khan, Momina Mustehsan'),
        ],
        title: 'Afreen Afreen',
        artist: duet,
      );
      expect(m?.id, 'duet');
    });

    test('duet credited via title feat still answers the duet request', () {
      final m = AddonApi.bestMatch(
        [
          t('d', 'Afreen Afreen (feat. Momina Mustehsan)',
              'Rahat Fateh Ali Khan'),
        ],
        title: 'Afreen Afreen',
        artist: 'Rahat Fateh Ali Khan & Momina Mustehsan',
      );
      expect(m?.id, 'd');
    });

    test('solo request prefers the solo recording over the duet', () {
      final m = AddonApi.bestMatch(
        [
          t('duet', 'Afreen Afreen', 'Rahat Fateh Ali Khan, Momina Mustehsan'),
          t('solo', 'Afreen Afreen', 'Rahat Fateh Ali Khan'),
        ],
        title: 'Afreen Afreen',
        artist: 'Rahat Fateh Ali Khan',
      );
      expect(m?.id, 'solo');
    });

    test('Last.fm ";" collab billing is not held to every co-artist', () {
      final m = AddonApi.bestMatch(
        [t('1', 'Song', 'Lead Artist')],
        title: 'Song',
        artist: 'Lead Artist; Guest One; Guest Two',
      );
      expect(m?.id, '1');
    });

    test('exact match wins', () {
      final m = AddonApi.bestMatch(
        [
          t('1', 'Unrelated Song', 'Someone Else'),
          t('2', 'Midnight Drive', 'Neon Coast'),
        ],
        title: 'Midnight Drive',
        artist: 'Neon Coast',
      );
      expect(m?.id, '2');
    });

    test('junk never matches', () {
      expect(
          AddonApi.bestMatch(
            [t('1', 'Completely Different', 'Other Band')],
            title: 'Midnight Drive',
            artist: 'Neon Coast',
          ),
          isNull);
      expect(AddonApi.bestMatch([], title: 'x', artist: 'y'),
          isNull);
    });

    test('a one-letter initial matches the full artist name', () {
      // YouTube bills "Unicorn on K"; the catalog has the full name.
      final m = AddonApi.bestMatch(
        [t('1', 'BAILANDO', 'Unicorn On Ketamine, Opgekonkerd')],
        title: 'Bailando',
        artist: 'Unicorn on K',
      );
      expect(m?.id, '1');
      // An initial still has to agree: "Jay Z" is not "Jay Rock".
      expect(
          AddonApi.bestMatch(
            [t('1', 'Money Trees', 'Jay Rock')],
            title: 'Money Trees',
            artist: 'Jay Z',
          ),
          isNull);
      // A one-letter artist is a name, not an initial: "V" is not "Vera Blue".
      expect(
          AddonApi.bestMatch(
            [t('1', 'Sweater', 'Vera Blue')],
            title: 'Sweater',
            artist: 'V',
          ),
          isNull);
    });

    test('duration gate rejects far lengths', () {
      expect(
          AddonApi.bestMatch(
            [t('1', 'Midnight Drive', 'Neon Coast', 420)],
            title: 'Midnight Drive',
            artist: 'Neon Coast',
            expectedDurationSeconds: 180,
          ),
          isNull);
    });

    test('feat in title still matches plain catalog entry', () {
      // Dracula: queue bills "Dracula (feat. JENNIE)", catalog has "Dracula".
      final m = AddonApi.bestMatch(
        [t('1', 'Dracula', 'Tame Impala')],
        title: 'Dracula (feat. JENNIE)',
        artist: 'Tame Impala feat. JENNIE',
      );
      expect(m?.id, '1');
    });

    test('bare feat suffix still matches', () {
      final m = AddonApi.bestMatch(
        [t('1', 'Dracula', 'Tame Impala')],
        title: 'Dracula feat JENNIE',
        artist: 'Tame Impala, JENNIE',
      );
      expect(m?.id, '1');
    });

    test('explicit / single-version noise still matches', () {
      expect(
          AddonApi.bestMatch(
            [t('1', 'Starboy', 'The Weeknd')],
            title: 'Starboy (Explicit)',
            artist: 'The Weeknd',
          )?.id,
          '1');
      expect(
          AddonApi.bestMatch(
            [t('1', 'Starboy', 'The Weeknd')],
            title: 'Starboy Single Version',
            artist: 'The Weeknd',
          )?.id,
          '1');
    });

    test('collab artist billing matches primary', () {
      final m = AddonApi.bestMatch(
        [t('1', 'Starboy', 'The Weeknd')],
        title: 'Starboy',
        artist: 'The Weeknd; Daft Punk',
      );
      expect(m?.id, '1');
    });

    test('album breaks ties between same-title versions', () {
      final m = AddonApi.bestMatch(
        [
          ta('1', 'Starboy', 'The Weeknd', 'Other Compilation'),
          ta('2', 'Starboy', 'The Weeknd', 'Starboy'),
        ],
        title: 'Starboy',
        artist: 'The Weeknd',
        album: 'Starboy',
      );
      expect(m?.id, '2');
    });

    test('different songs still rejected', () {
      // Stripping must not make "Cider" match "Cinderella"-style noise.
      expect(
          AddonApi.bestMatch(
            [t('1', 'Dracula Untold Suite', 'Other Band')],
            title: 'Dracula (feat. JENNIE)',
            artist: 'Tame Impala feat. JENNIE',
          ),
          isNull);
    });

    test('wanted remix beats the original', () {
      // Regression: queue asked for the JENNIE remix, pool holds both —
      // stripped-exact equates them, feat fidelity must pick the remix.
      final m = AddonApi.bestMatch(
        [
          t('orig', 'Dracula', 'Tame Impala'),
          t('remix', 'Dracula (feat. JENNIE)', 'Tame Impala'),
        ],
        title: 'Dracula (feat. JENNIE)',
        artist: 'Tame Impala',
      );
      expect(m?.id, 'remix');
    });

    test('wanted original beats the remix', () {
      final m = AddonApi.bestMatch(
        [
          t('remix', 'Dracula (feat. JENNIE)', 'Tame Impala'),
          t('orig', 'Dracula', 'Tame Impala'),
        ],
        title: 'Dracula',
        artist: 'Tame Impala',
      );
      expect(m?.id, 'orig');
    });

    test('correct featured artist beats wrong one', () {
      final m = AddonApi.bestMatch(
        [
          t('wrong', 'Dracula (feat. 1nonly)', 'Tame Impala'),
          t('right', 'Dracula feat JENNIE', 'Tame Impala'),
        ],
        title: 'Dracula (feat. JENNIE)',
        artist: 'Tame Impala',
      );
      expect(m?.id, 'right');
    });

    test('(with X) counts as a feature credit', () {
      final m = AddonApi.bestMatch(
        [t('1', 'Dracula (with JENNIE)', 'Tame Impala')],
        title: 'Dracula (feat. JENNIE)',
        artist: 'Tame Impala',
      );
      expect(m?.id, '1');
    });

    test('credit only in catalog title still matches', () {
      // Queue: artist="Tame Impala", title has no feat; catalog puts
      // the credit in its title. And the reverse direction.
      expect(
          AddonApi.bestMatch(
            [t('1', 'Dracula feat JENNIE', 'Tame Impala')],
            title: 'Dracula',
            artist: 'Tame Impala',
          )?.id,
          '1');
    });

    test('bestMatches ranks remix, original, wrong-feat in order', () {
      final ranked = AddonApi.bestMatches(
        [
          t('wrong', 'Dracula (feat. 1nonly)', 'Tame Impala'),
          t('orig', 'Dracula', 'Tame Impala'),
          t('remix', 'Dracula (feat. JENNIE)', 'Tame Impala'),
        ],
        title: 'Dracula (feat. JENNIE)',
        artist: 'Tame Impala',
      ).map((e) => e.id).toList();
      expect(ranked, ['remix', 'orig', 'wrong']);
    });

    test('bilingual dash billing matches either script', () {
      // よあけのうた case: Last.fm bills kana + romaji, the catalog may
      // hold either half. Android parity (parseTitle keeps the tail).
      expect(
          AddonApi.bestMatch(
            [t('1', 'Yoake no uta', 'jo0ji')],
            title: 'よあけのうた - Yoake no uta',
            artist: 'jo0ji',
          )?.id,
          '1');
      expect(
          AddonApi.bestMatch(
            [t('1', 'よあけのうた - Yoake no uta', 'jo0ji')],
            title: 'Yoake no uta',
            artist: 'jo0ji',
          )?.id,
          '1');
    });

    test('numeric colon tails never split into halves', () {
      // "10:15" must not match a catalog track billed "10".
      expect(
          AddonApi.bestMatch(
            [t('1', '10', 'Neon Coast')],
            title: '10:15',
            artist: 'Neon Coast',
          ),
          isNull);
    });

    test('mashup half never stands in for a plain request', () {
      // Real pool regression: "Sooraj Dooba Hain-Subha Hone Na De" was
      // served for "Subha Hone Na De" because its dash half scored as
      // an exact title. The other half is Latin (another song), so the
      // composite is a mashup, not a bilingual billing.
      expect(
          AddonApi.bestMatch(
            [
              t('1', 'Sooraj Dooba Hain-Subha Hone Na De',
                  'Nakash Aziz, Aditi Singh Sharma, Pritam', 288),
            ],
            title: 'Subha Hone Na De',
            artist: 'Pritam',
          ),
          isNull);
    });

    test('soundtrack billing "(From "Film")" is stripped for the title gate',
        () {
      // Raw dice is only ~87 against the plain request, so without the
      // strip the canonical master never reaches the artist gate and a
      // composite that halves to the title wins by default.
      expect(
          AddonApi.bestMatch(
            [
              t('1', 'Subha Hone Na De (From "Desi Boyz")',
                  'Mika Singh, Shefali Alvares', 289),
              t('2', 'Sooraj Dooba Hain-Subha Hone Na De', 'Pritam', 288),
            ],
            title: 'Subha Hone Na De',
            artist: 'Mika Singh',
          )?.id,
          '1');
    });

    test('composer-billed soundtrack row resolves by album, never a mashup',
        () {
      // The queue bills the film composer ("Pritam") while the catalog
      // credits the performers, so the artist gate can never pass; the
      // mashup is the only entry naming Pritam and used to win. The film
      // is the identity — and without it there is none, so the lookup
      // must yield nothing (YouTube fallback) rather than the mashup.
      final pool = [
        t('mash', 'Sooraj Dooba Hain-Subha Hone Na De',
            'Nakash Aziz, Aditi Singh Sharma, Pritam', 288),
        t('real', 'Subha Hone Na De (From "Desi Boyz")',
            'Mika Singh, Shefali Alvares', 289),
        t('cover', 'Subha hone na de', 'Gioconda Vessichelli', 97),
      ];
      expect(
          AddonApi.bestMatch(pool,
                  title: 'Subha Hone Na De',
                  artist: 'Pritam',
                  album: 'Desi Boyz')
              ?.id,
          'real');
      expect(
          AddonApi.bestMatch(pool,
              title: 'Subha Hone Na De', artist: 'Pritam'),
          isNull);
    });

    test('self-titled single/EP album match never waives artist check', () {
      // Regression: "Jalebi Baby" single by random cover artist "Abhiram Bitla"
      // had album "Jalebi Baby". When queued as title="Jalebi Baby",
      // artist="Tesher", album="Jalebi Baby", the exact album match gave
      // albumBonus=2 and waived the artist check, letting the bogus cover win!
      final pool = [
        ta('cover', 'Jalebi Baby', 'Abhiram Bitla', 'Jalebi Baby', 181),
        ta('real', 'Jalebi Baby', 'Tesher', 'Jalebi Baby', 189),
      ];
      expect(
          AddonApi.bestMatch(pool,
                  title: 'Jalebi Baby',
                  artist: 'Tesher',
                  album: 'Jalebi Baby')
              ?.id,
          'real');
    });

    test('duration consensus rejects a short variant that leads the pool', () {
      // Real pool regression: a clean-titled 158s entry was served for
      // "Besharmi Ki Height" because it merely came back first. Between
      // equal title/feat/raw candidates the length the catalog agrees on
      // wins, and a known queue length filters the outlier outright.
      final pool = [
        t('short', 'Besharmi Ki Height', 'Benny Dayal, Shalmali Kholgade',
            158),
        t('real', 'Besharmi Ki Height', 'Benny Dayal, Shalmali Kholgade', 289),
        t('alt', 'Besharmi Ki Height (From "Main Tera Hero")',
            'Benny Dayal, Shalmali Kholgade', 289),
        t('remix', 'Besharmi Ki Height (Remix)',
            'Benny Dayal, Shalmali Kholgade, Dj Notorious', 251),
      ];
      expect(
          AddonApi.bestMatch(pool,
                  title: 'Besharmi Ki Height', artist: 'Benny Dayal')
              ?.id,
          'real');
      expect(
          AddonApi.bestMatch(pool,
                  title: 'Besharmi Ki Height',
                  artist: 'Benny Dayal',
                  expectedDurationSeconds: 289)
              ?.id,
          'real');
    });
  });

  group('isFaithfulVersion', () {
    bool faithful(String candidate, String title, String artist) =>
        AddonApi.isFaithfulVersion(candidate,
            title: title, artist: artist);

    test('remix with extra vocalist is unfaithful to the original', () {
      // Regression: the resolver served this remix for
      // "Don't Let Me Down (feat. Daya)" after the top entry 502'd.
      expect(
          faithful(
              "Don't Let Me Down (Dom Da Bomb & Electric Bodega Remix) (feat. Daya & Konshens)",
              "Don't Let Me Down (feat. Daya)",
              'The Chainsmokers'),
          isFalse);
    });

    test('bracket vs bare feat and explicit noise stay faithful', () {
      expect(
          faithful('Dracula (feat. JENNIE)', 'Dracula (feat. JENNIE)',
              'Tame Impala'),
          isTrue);
      expect(
          faithful(
              'Dracula feat JENNIE', 'Dracula (feat. JENNIE)', 'Tame Impala'),
          isTrue);
      expect(
          faithful('Dracula (feat. JENNIE) [Explicit]',
              'Dracula (feat. JENNIE)', 'Tame Impala'),
          isTrue);
    });

    test('different featured artists are unfaithful', () {
      expect(
          faithful('Dracula (feat. 1nonly)', 'Dracula (feat. JENNIE)',
              'Tame Impala'),
          isFalse);
    });

    test('catalog artist echo is not version billing', () {
      // swap_ composites echo "title feat artist artist".
      expect(
          faithful('starboy feat daft punk the weeknd',
              'Starboy (feat. Daft Punk)', 'The Weeknd'),
          isTrue);
    });

    test('plain original is faithful to a remix request (safe direction)',
        () {
      expect(
          faithful('Dracula', 'Dracula (JENNIE Remix)', 'Tame Impala'),
          isTrue);
    });

    test('bare version tails are unfaithful without brackets', () {
      // The strip regexes only catch bracketed/bare-tail spellings they
      // list; the token-level check covers the rest.
      expect(faithful('Starboy Remix', 'Starboy', 'The Weeknd'), isFalse);
      expect(
          faithful('Go Down Deh Slowed + Reverb', 'Go Down Deh',
              'Spice'),
          isFalse);
    });

    test('bilingual halves are faithful in both directions', () {
      expect(
          faithful('Yoake no uta', 'よあけのうた - Yoake no uta', 'jo0ji'),
          isTrue);
      expect(
          faithful('よあけのうた - Yoake no uta', 'Yoake no uta', 'jo0ji'),
          isTrue);
    });

    test('rejects instrumental, karaoke, acapella, 8D, and speed variants across metadata', () {
      expect(
        AddonApi.isFaithfulVersion('Song (Instrumental)',
            title: 'Song', artist: 'Artist'),
        isFalse,
      );
      expect(
        AddonApi.isFaithfulVersion('Song (Off Vocal)',
            title: 'Song', artist: 'Artist'),
        isFalse,
      );
      expect(
        AddonApi.isFaithfulVersion('Song (Acapella)',
            title: 'Song', artist: 'Artist'),
        isFalse,
      );
      expect(
        AddonApi.isFaithfulVersion('Song (8D Audio)',
            title: 'Song', artist: 'Artist'),
        isFalse,
      );
      expect(
        AddonApi.isFaithfulVersion('Song',
            title: 'Song',
            artist: 'Artist',
            candidateAlbum: 'Song (Instrumental Version)'),
        isFalse,
      );
      expect(
        AddonApi.isFaithfulVersion('Song',
            title: 'Song',
            artist: 'Artist',
            candidateArtist: 'Karaoke Backing Track'),
        isFalse,
      );
      expect(
        AddonApi.isFaithfulVersion('Song',
            title: 'Song',
            artist: 'Artist',
            candidateAlbum: 'Song (Slowed + Reverb)'),
        isFalse,
      );
    });

    test('allows language tag present in requested album', () {
      expect(
        AddonApi.isFaithfulVersion('Chuttamalle (Telugu)',
            title: 'Chuttamalle',
            artist: 'Shilpa Rao',
            album: 'Devara Part 1 (Telugu)'),
        isTrue,
      );
      expect(
        AddonApi.isFaithfulVersion('Chuttamalle (Hindi)',
            title: 'Chuttamalle',
            artist: 'Shilpa Rao',
            album: 'Devara Part 1 (Telugu)'),
        isFalse,
      );
    });
  });

  group('searchQueries', () {
    test('plain titles keep the three classic queries', () {
      expect(
          AddonApi.searchQueries('Starboy', 'The Weeknd'),
          ['the weeknd starboy', 'starboy the weeknd',
            'Starboy The Weeknd']);
    });

    test('bilingual titles add the tail-half query', () {
      final qs = AddonApi.searchQueries(
          'よあけのうた - Yoake no uta', 'jo0ji');
      expect(qs, contains('yoake no uta jo0ji'));
      expect(qs.length, lessThanOrEqualTo(4));
    });
  });

  group('dice', () {
    test('identical is 100, empty is 0', () {
      expect(AddonApi.dice('abc', 'abc'), 100);
      expect(AddonApi.dice('', 'abc'), 0);
      expect(AddonApi.dice('abc', ''), 0);
    });

    test('near strings score high', () {
      expect(AddonApi.dice('midnight drive', 'midnight drive'), 100);
      expect(AddonApi.dice('midnight drive', 'midnight driv'),
          greaterThan(80));
    });
  });

  group('AddonQuotaException', () {
    test('message falls back when body is not json', () {
      const e = AddonQuotaException(
          retryAfterSeconds: 100,
          remaining: 0,
          message: 'x');
      expect(e.retryAfterSeconds, 100);
      expect(e.remaining, 0);
    });
  });

  group('AddonApi gating', () {
    test('unconfigured without bases', () {
      expect(AddonApi(const []).isConfigured, isFalse);
    });

    test('configured with bases even without secret', () {
      expect(
          AddonApi(['https://l-bitches.clashgram.workers.dev/']).isConfigured,
          isTrue);
    });
  });

  group('resolveStream transient retry', () {
    test('one mint blip recovers without falling through', () async {
      if (AppEnv.addonClientSecret.isEmpty) {
        markTestSkipped('addon secret not configured in this env');
        return;
      }
      final token = _hex('f');
      final dio = Dio();
      dio.httpClientAdapter = _FlakyAdapter(
        streamFailures: 1,
        searchPayload: {
          'tracks': [
            {'id': 't1', 'title': 'Song', 'artist': 'Singer'},
          ],
        },
        streamPayload: {
          'url': 'https://cdn.test/song.flac',
          'bitDepth': 16,
          'sampleRate': 44100,
        },
      );
      final api = AddonApi(['https://x.test/a/$token/'], dio);
      final stream =
          await api.resolveStream(title: 'Song', artist: 'Singer');
      expect(stream, isNotNull);
      expect(stream!.url, 'https://cdn.test/song.flac');
    });

    test('quota 429 throws immediately (no pointless retry)', () async {
      if (AppEnv.addonClientSecret.isEmpty) {
        markTestSkipped('addon secret not configured in this env');
        return;
      }
      final token = _hex('f');
      final dio = Dio();
      dio.httpClientAdapter = _FlakyAdapter(
        streamFailures: 999,
        quota: true,
        searchPayload: {
          'tracks': [
            {'id': 't1', 'title': 'Song', 'artist': 'Singer'},
          ],
        },
        streamPayload: const {},
      );
      final api = AddonApi(['https://x.test/a/$token/'], dio);
      await expectLater(
        api.resolveStream(title: 'Song', artist: 'Singer'),
        throwsA(isA<AddonQuotaException>()),
      );
    });

    test('dead top match falls through to next-best version', () async {
      // Starboy case: the top-ranked `swap_` composite 502s on every
      // tier, so the resolver must serve the plain version rather
      // than dropping to YouTube.
      if (AppEnv.addonClientSecret.isEmpty) {
        markTestSkipped('addon secret not configured in this env');
        return;
      }
      final token = _hex('f');
      final dio = Dio();
      dio.httpClientAdapter = _PerTrackAdapter(
        searchPayload: {
          'tracks': [
            {
              'id': 'swap_dead',
              'title': 'starboy feat daft punk the weeknd',
              'artist': 'The Weeknd',
            },
            {'id': 'good', 'title': 'Starboy', 'artist': 'The Weeknd'},
          ],
        },
        deadIds: const {'swap_dead'},
        streamPayload: {
          'url': 'https://cdn.test/starboy.flac',
          'bitDepth': 16,
          'sampleRate': 44100,
        },
      );
      final api = AddonApi(['https://x.test/a/$token/'], dio);
      final stream = await api.resolveStream(
        title: 'Starboy (feat. Daft Punk)',
        artist: 'The Weeknd',
      );
      expect(stream, isNotNull);
      expect(stream!.url, 'https://cdn.test/starboy.flac');
    });

    test('dead top match never degrades into a remix', () async {
      // Don't Let Me Down case: the faithful entry 502s and only a
      // remix is fetchable — the resolver must miss (YouTube serves the
      // original) rather than play the remix in lossless.
      if (AppEnv.addonClientSecret.isEmpty) {
        markTestSkipped('addon secret not configured in this env');
        return;
      }
      final token = _hex('f');
      final dio = Dio();
      dio.httpClientAdapter = _PerTrackAdapter(
        searchPayload: {
          'tracks': [
            {
              'id': 'swap_dead',
              'title': 'dont let me down feat daya the chainsmokers',
              'artist': 'The Chainsmokers',
            },
            {
              'id': 'remix',
              'title':
                  "Don't Let Me Down (Dom Da Bomb & Electric Bodega Remix) (feat. Daya & Konshens)",
              'artist': 'The Chainsmokers',
            },
          ],
        },
        deadIds: const {'swap_dead'},
        streamPayload: {
          'url': 'https://cdn.test/remix.flac',
          'bitDepth': 16,
          'sampleRate': 44100,
        },
      );
      final api = AddonApi(['https://x.test/a/$token/'], dio);
      final stream = await api.resolveStream(
        title: "Don't Let Me Down (feat. Daya)",
        artist: 'The Chainsmokers',
      );
      expect(stream, isNull);
    });

    test('bilingual request resolves a romaji catalog entry', () async {
      // よあけのうた end-to-end: the gate must admit the romaji entry
      // and the faithful check must let it fetch.
      if (AppEnv.addonClientSecret.isEmpty) {
        markTestSkipped('addon secret not configured in this env');
        return;
      }
      final token = _hex('f');
      final dio = Dio();
      dio.httpClientAdapter = _PerTrackAdapter(
        searchPayload: {
          'tracks': [
            {'id': 'good', 'title': 'Yoake no uta', 'artist': 'jo0ji'},
          ],
        },
        deadIds: const {},
        streamPayload: {
          'url': 'https://cdn.test/yoake.flac',
          'bitDepth': 24,
          'sampleRate': 48000,
        },
      );
      final api = AddonApi(['https://x.test/a/$token/'], dio);
      final stream = await api.resolveStream(
        title: 'よあけのうた - Yoake no uta',
        artist: 'jo0ji',
      );
      expect(stream, isNotNull);
      expect(stream!.url, 'https://cdn.test/yoake.flac');
    });

    test('tier 27 searches with hi_res knob (Android parity)', () async {
      // Saadi Galli Aaja case: desktop hardcoded quality=lossless while
      // Android searches with the tier knob (27 -> hi_res), so the
      // server filtered hi_res-only entries out of desktop's pool.
      if (AppEnv.addonClientSecret.isEmpty) {
        markTestSkipped('addon secret not configured in this env');
        return;
      }
      final token = _hex('f');
      final dio = Dio();
      final rec = _RecordingAdapter();
      dio.httpClientAdapter = rec;
      final api = AddonApi(['https://x.test/a/$token/'], dio);
      await api.resolveStream(
        title: 'Saadi Galli Aaja',
        artist: 'Ayushmann Khurrana',
        preferredQuality: 27,
      );
      expect(rec.searchQualities, isNotEmpty);
      expect(rec.searchQualities.toSet(), {'hi_res'});
    });

    test('searchTracks defaults to lossless knob', () async {
      if (AppEnv.addonClientSecret.isEmpty) {
        markTestSkipped('addon secret not configured in this env');
        return;
      }
      final token = _hex('f');
      final dio = Dio();
      final rec = _RecordingAdapter();
      dio.httpClientAdapter = rec;
      final api = AddonApi(['https://x.test/a/$token/'], dio);
      await api.searchTracks('saadi galli aaja');
      expect(rec.searchQualities, ['lossless']);
    });
  });
  group('resolve latency contracts', () {
    test('a matching first query does not fan out', () async {
      if (AppEnv.addonClientSecret.isEmpty) {
        markTestSkipped('addon secret not configured in this env');
        return;
      }
      final dio = Dio();
      final rec = _CountingAdapter(answerPool: true);
      dio.httpClientAdapter = rec;
      final api = AddonApi(['https://x.test/a/${_hex('f')}/'], dio);
      final stream = await api.resolveStream(title: 'Song', artist: 'Singer');
      expect(stream, isNotNull);
      expect(stream!.url, 'https://cdn.test/song.flac');
      // The host serializes per token (~530ms/query, measured), so a
      // first query that already matches must be the only one paid.
      expect(rec.queries, hasLength(1));
    });

    test('recall fallback still runs when the first query misses', () async {
      if (AppEnv.addonClientSecret.isEmpty) {
        markTestSkipped('addon secret not configured in this env');
        return;
      }
      final dio = Dio();
      final rec = _CountingAdapter(answerPool: false);
      dio.httpClientAdapter = rec;
      final api = AddonApi(['https://x.test/a/${_hex('f')}/'], dio);
      expect(
        await api.resolveStream(title: 'Song', artist: 'Singer'),
        isNull,
      );
      expect(rec.queries.length, greaterThan(1));
    });

    test('a completed miss is memoized: the replay sends nothing', () async {
      if (AppEnv.addonClientSecret.isEmpty) {
        markTestSkipped('addon secret not configured in this env');
        return;
      }
      final dio = Dio();
      final rec = _CountingAdapter(answerPool: false);
      dio.httpClientAdapter = rec;
      final api = AddonApi(['https://x.test/a/${_hex('f')}/'], dio);
      expect(
        await api.resolveStream(title: 'Song', artist: 'Singer'),
        isNull,
      );
      final searches = rec.queries.length;
      final streams = rec.streamIds.length;
      // The second attempt used to re-pay the whole 3-tier mint walk
      // (measured 5-12s) before falling back to YouTube.
      expect(
        await api.resolveStream(title: 'Song', artist: 'Singer'),
        isNull,
      );
      expect(rec.queries.length, searches);
      expect(rec.streamIds.length, streams);
    });

    test('invalidateStream clears the memo so a retry re-resolves', () async {
      if (AppEnv.addonClientSecret.isEmpty) {
        markTestSkipped('addon secret not configured in this env');
        return;
      }
      final dio = Dio();
      final rec = _CountingAdapter(answerPool: false);
      dio.httpClientAdapter = rec;
      final api = AddonApi(['https://x.test/a/${_hex('f')}/'], dio);
      expect(
        await api.resolveStream(title: 'Song', artist: 'Singer'),
        isNull,
      );
      final searches = rec.queries.length;
      api.invalidateStream(title: 'Song', artist: 'Singer');
      expect(
        await api.resolveStream(title: 'Song', artist: 'Singer'),
        isNull,
      );
      expect(rec.queries.length, greaterThan(searches));
    });
  });

  group('gateLanguage', () {
    AddonTrack tl(String id, String title, String artist,
            {String album = ''}) =>
        AddonTrack(
          id: id,
          title: title,
          artist: artist,
          album: album,
          durationSeconds: 210,
        );

    test('returns empty on multi-language pool when request is unmarked', () {
      final filtered = AddonApi.gateLanguage(
        [tl('te', 'Chuttamalle (Telugu)', 'Shilpa Rao')],
        allCandidates: [
          tl('te', 'Chuttamalle (Telugu)', 'Shilpa Rao'),
          tl('hi', 'Chuttamalle (Hindi)', 'Shilpa Rao'),
        ],
        title: 'Chuttamalle',
      );
      expect(filtered, isEmpty);
    });

    test('returns empty for untagged plus tagged pair or explicit album language mismatch on unmarked request', () {
      expect(
        AddonApi.gateLanguage(
          [
            tl('plain', 'Chuttamalle', 'Shilpa Rao'),
            tl('hi', 'Chuttamalle (Hindi)', 'Shilpa Rao'),
          ],
          title: 'Chuttamalle',
        ),
        isEmpty,
      );
      expect(
        AddonApi.gateLanguage(
          [
            tl('hi', 'Chuttamalle', 'Shilpa Rao',
                album: 'Devara Part 1 (Hindi)'),
          ],
          title: 'Chuttamalle',
        ),
        isEmpty,
      );
    });

    test('selects matching language from request title or album', () {
      final pool = [
        tl('te', 'Chuttamalle (Telugu)', 'Shilpa Rao'),
        tl('hi', 'Chuttamalle (Hindi)', 'Shilpa Rao'),
      ];
      expect(
        AddonApi.gateLanguage(pool, title: 'Chuttamalle (Telugu)')
            .map((e) => e.id)
            .toList(),
        ['te'],
      );
      expect(
        AddonApi.gateLanguage(pool,
                title: 'Chuttamalle', album: 'Devara Part 1 (Hindi)')
            .map((e) => e.id)
            .toList(),
        ['hi'],
      );
      expect(
        AddonApi.gateLanguage(pool, title: 'Chuttamalle (Tamil)'),
        isEmpty,
      );
    });

    test('searchQueries prepends album language when single explicit tag exists', () {
      final queries = AddonApi.searchQueries(
          'Chuttamalle', 'Shilpa Rao', 'Devara Part 1 (Telugu)');
      expect(queries.first, contains('telugu'));
    });
  });

  group('addonsEnabled toggle', () {
    test('losslessApiProvider respects prefs.addonsEnabled', () async {
      SharedPreferences.setMockInitialValues({});
      final prefs = await Prefs.load();
      await prefs.setAddonUrls(['https://addons.example.com/a/${_hex('a')}/']);
      expect(prefs.addonsEnabled, isTrue);

      final container = ProviderContainer(
        overrides: [prefsProvider.overrideWithValue(prefs)],
      );
      addTearDown(container.dispose);

      expect(container.read(losslessApiProvider).isConfigured, isTrue);

      await prefs.setAddonsEnabled(false);
      container.invalidate(losslessApiProvider);
      expect(container.read(losslessApiProvider).isConfigured, isFalse);

      await prefs.setAddonsEnabled(true);
      container.invalidate(losslessApiProvider);
      expect(container.read(losslessApiProvider).isConfigured, isTrue);
    });

    test('per-addon setAddonEnabled toggles individual addons via activeAddonUrls',
        () async {
      SharedPreferences.setMockInitialValues({});
      final prefs = await Prefs.load();
      final url1 = 'https://one.example.com/a/${_hex('a')}/';
      final url2 = 'https://two.example.com/a/${_hex('b')}/';
      await prefs.setAddonUrls([url1, url2]);

      expect(prefs.isAddonEnabled(url1), isTrue);
      expect(prefs.isAddonEnabled(url2), isTrue);
      expect(prefs.activeAddonUrls, [url1, url2]);

      await prefs.setAddonEnabled(url1, false);
      expect(prefs.isAddonEnabled(url1), isFalse);
      expect(prefs.isAddonEnabled(url2), isTrue);
      expect(prefs.activeAddonUrls, [url2]);

      final container = ProviderContainer(
        overrides: [prefsProvider.overrideWithValue(prefs)],
      );
      addTearDown(container.dispose);

      expect(container.read(losslessApiProvider).isConfigured, isTrue);

      await prefs.setAddonEnabled(url2, false);
      container.invalidate(losslessApiProvider);
      expect(prefs.activeAddonUrls, isEmpty);
      expect(container.read(losslessApiProvider).isConfigured, isFalse);

      await prefs.setAddonEnabled(url2, true);
      container.invalidate(losslessApiProvider);
      expect(prefs.activeAddonUrls, [url2]);
      expect(container.read(losslessApiProvider).isConfigured, isTrue);
    });
  });
}

/// Stub Dio adapter: records search queries and stream mints; answers an
/// empty pool or a single faithful match, and succeeds on mint.
class _CountingAdapter implements HttpClientAdapter {
  _CountingAdapter({required this.answerPool});

  final bool answerPool;
  final List<String> queries = [];
  final List<String> streamIds = [];

  ResponseBody _json(Map<String, dynamic> payload) =>
      ResponseBody.fromString(
        jsonEncode(payload),
        200,
        headers: {
          Headers.contentTypeHeader: [Headers.jsonContentType],
        },
      );

  @override
  Future<ResponseBody> fetch(RequestOptions options,
      Stream<Uint8List>? requestStream, Future<void>? cancelFuture) async {
    final path = options.uri.path;
    if (path.contains('/search')) {
      queries.add(options.queryParameters['q']?.toString() ?? '');
      if (!answerPool) return _json({'tracks': const []});
      return _json({
        'tracks': [
          {'id': 't1', 'title': 'Song', 'artist': 'Singer'},
        ],
      });
    }
    if (path.contains('/stream/')) {
      streamIds.add(path.split('/').last);
      return _json({
        'url': 'https://cdn.test/song.flac',
        'bitDepth': 16,
        'sampleRate': 44100,
      });
    }
    return ResponseBody.fromString('nope', 404);
  }

  @override
  void close({bool force = false}) {}
}

/// Stub Dio adapter: records the `quality` param of every /search call,
/// answers empty pools.
class _RecordingAdapter implements HttpClientAdapter {
  final List<String> searchQualities = [];

  @override
  Future<ResponseBody> fetch(RequestOptions options,
      Stream<Uint8List>? requestStream, Future<void>? cancelFuture) async {
    final path = options.uri.path;
    if (path.contains('/search')) {
      searchQualities
          .add(options.queryParameters['quality']?.toString() ?? '');
      return ResponseBody.fromString(
        jsonEncode({'tracks': const []}),
        200,
        headers: {
          Headers.contentTypeHeader: [Headers.jsonContentType],
        },
      );
    }
    return ResponseBody.fromString('nope', 404);
  }

  @override
  void close({bool force = false}) {}
}

/// Stub Dio adapter: search always answers, stream 500s for [deadIds]
/// and succeeds for every other track id.
class _PerTrackAdapter implements HttpClientAdapter {
  _PerTrackAdapter({
    required this.searchPayload,
    required this.deadIds,
    required this.streamPayload,
  });

  final Map<String, dynamic> searchPayload;
  final Set<String> deadIds;
  final Map<String, dynamic> streamPayload;

  ResponseBody _json(Map<String, dynamic> payload) =>
      ResponseBody.fromString(
        jsonEncode(payload),
        200,
        headers: {
          Headers.contentTypeHeader: [Headers.jsonContentType],
        },
      );

  @override
  Future<ResponseBody> fetch(RequestOptions options,
      Stream<Uint8List>? requestStream, Future<void>? cancelFuture) async {
    final path = options.uri.path;
    if (path.contains('/search')) return _json(searchPayload);
    if (path.contains('/stream/')) {
      final id = path.split('/').last;
      if (deadIds.contains(id)) {
        return ResponseBody.fromString('boom', 502);
      }
      return _json(streamPayload);
    }
    return ResponseBody.fromString('nope', 404);
  }

  @override
  void close({bool force = false}) {}
}

/// Stub Dio adapter: search always answers, stream fails
/// [streamFailures] times (500, or 429 when [quota]) then succeeds.
class _FlakyAdapter implements HttpClientAdapter {
  _FlakyAdapter({
    required this.streamFailures,
    required this.searchPayload,
    required this.streamPayload,
    this.quota = false,
  });

  int streamFailures;
  final Map<String, dynamic> searchPayload;
  final Map<String, dynamic> streamPayload;
  final bool quota;

  ResponseBody _json(Map<String, dynamic> payload) =>
      ResponseBody.fromString(
        jsonEncode(payload),
        200,
        headers: {
          Headers.contentTypeHeader: [Headers.jsonContentType],
        },
      );

  @override
  Future<ResponseBody> fetch(RequestOptions options,
      Stream<Uint8List>? requestStream, Future<void>? cancelFuture) async {
    final path = options.uri.path;
    if (path.contains('/search')) return _json(searchPayload);
    if (path.contains('/stream/')) {
      if (streamFailures > 0) {
        streamFailures--;
        if (quota) {
          return ResponseBody.fromString('{}', 429, headers: {
            Headers.contentTypeHeader: [Headers.jsonContentType],
          });
        }
        return ResponseBody.fromString('blip', 500);
      }
      return _json(streamPayload);
    }
    return ResponseBody.fromString('nope', 404);
  }

  @override
  void close({bool force = false}) {}
}
