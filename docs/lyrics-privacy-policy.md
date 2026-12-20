# Lyrics Privacy Policy

**Last updated:** December 20, 2026

This policy explains how **LastWave Desktop** (and companion LastWave apps) handles lyrics data—specifically how lyrics are fetched, contributed, and stored, and the controls you have over this feature.

---

## 1. Overview

LastWave is an open-source music client built with transparency and user control at its core. The lyrics feature relies entirely on **open-source (OSS) providers** and **open-source public storage**. Its purpose is to make synchronized and plain lyrics freely available to the community—not to collect personal information about you or your listening habits.

---

## 2. Completely Open Source

- **OSS Providers:** Lyrics are sourced from public, open-source-friendly lyrics providers and community-maintained databases (such as LRCLIB and similar OSS sources configured in the app).
- **OSS Storage:** Contributed and cached lyrics metadata are stored in open-source, publicly accessible storage—including the [LastWaveLyricsAPI](https://github.com/Clash-Projects/LastWaveLyricsAPI) backend—rather than on closed, proprietary data brokers or private advertising databases.
- **Transparent Code:** Because LastWave is open source, you can inspect the exact source code responsible for fetching, caching, and submitting lyrics at any time in the [LastWave-Desktop](https://github.com/Clash-Projects/LastWave-Desktop) and [LastWaveLyricsAPI](https://github.com/Clash-Projects/LastWaveLyricsAPI) repositories.

---

## 3. What Is Collected (and What Is Not)

When lyrics fetching or public contribution is enabled, only the minimum **non-personal track data** required to match and store lyrics is processed:

- **Processed:** Track title, artist name, album name (when available), track duration, and the corresponding lyrics content (plain or timestamped).
- **Not Collected:** Your name, email address, account credentials, private playlists, personal listening profile, IP-based tracking profiles, or any other personally identifiable information (PII) is **never** attached to lyrics contributions or sold to third parties.

---

## 4. Public Contributions & Ownership

Lyrics data **does not belong to individual users** and is **not** stored as private user data:

- Any lyrics contributed or relayed through LastWave apps are treated strictly as **public, community-facing contributions** meant to improve shared lyrics availability for everyone.
- LastWave does not claim ownership over copyrighted song lyrics, nor do contributors acquire personal ownership or account-linked rights over lyrics entries stored in public OSS repositories.
- Submissions are shared in the spirit of open community collaboration; because they are public and decoupled from user accounts, they are not tied to an individual identity.

---

## 5. User Control & Opt-Out

Participating in lyrics collection and contribution is completely optional:

- You can **turn off** lyrics fetching or lyrics contributions at any time in the app settings.
- Disabling the feature immediately stops the app from sending or contributing lyrics data from your device.
- Locally cached lyrics on your device remain under your control and can be cleared along with app cache/data.

---

## 6. Third-Party Services & Copyright

Lyrics displayed or fetched through the app come from independent, community-maintained, or third-party OSS providers, each of which may have its own terms and privacy practices. Rights to original song lyrics remain with their respective copyright holders, artists, and publishers. If a rights holder has a concern about specific lyrics hosted by an upstream provider, requests should be directed to that provider or via the project repository.

---

## 7. Changes to This Policy

This policy may be updated from time to time to reflect changes in lyrics providers, OSS storage infrastructure, or app features. Any updates will be published in this document with a revised **Last updated** date.

---

## 8. Contact

For questions, feedback, or issues regarding this policy or LastWave's lyrics handling, please reach out through the project repository:

- **App Repository:** [Clash-Projects/LastWave-Desktop](https://github.com/Clash-Projects/LastWave-Desktop)
- **Lyrics API Repository:** [Clash-Projects/LastWaveLyricsAPI](https://github.com/Clash-Projects/LastWaveLyricsAPI)
