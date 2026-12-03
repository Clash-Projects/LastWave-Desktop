import 'package:flutter_test/flutter_test.dart';
import 'package:lastwave_desktop/core/l10n/app_language.dart';
import 'package:lastwave_desktop/core/l10n/app_localizations.dart';
import 'package:lastwave_desktop/core/l10n/translations.dart';

void main() {
  test('Desktop search resources have Chinese and English fallback', () {
    final keys = appTranslations['en']!.keys.where(
      (key) => key.startsWith('desktop_search_'),
    );
    expect(keys, isNotEmpty);
    for (final key in keys) {
      expect(appTranslations['zh-CN']![key], isNotEmpty, reason: key);
      for (final language in AppLanguage.values) {
        if (language == AppLanguage.system) continue;
        final expected =
            appTranslations[language.tag]?[key] ?? appTranslations['en']![key];
        expect(resolveTranslation(language.tag, key), expected, reason: key);
      }
    }
  });

  test('Recent search descriptions preserve artist names literally', () {
    const artist = r'Artist $100 [Live]';
    const english = AppLocalizations(AppLanguage.english);
    const chinese = AppLocalizations(AppLanguage.chineseSimplified);
    expect(english.tr('desktop_search_song_1_s', [artist]), 'Song · $artist');
    expect(chinese.tr('desktop_search_song_1_s', [artist]), '歌曲 · $artist');
    expect(chinese.tr('desktop_search_album_1_s', [artist]), '专辑 · $artist');
  });
}
