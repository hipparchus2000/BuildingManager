# BuildingManager phone app — iOS and Android

Jeff's direction: both platforms, from the start.

## Slice 1 (now): installable PWA, both phones today

The desktop app serves the phone UI on the home Wi-Fi:

```
buildingmanager --serve
```

- **iPhone:** open the address in Safari → Share → Add to Home Screen.
- **Android:** open it in Chrome → ⋮ → Install app.

Same wizard steps, same house model (`bm-core`), responsive layout,
offline shell via service worker. No app-store gate, no account, data
stays in the house. This is the honest first phone app: it works on both
platforms immediately while the native shells are built. The dashboard
includes the slice-7a alerts card (preview only).

## Slice 7a (18 Dec 2026, done): alert decisions, no delivery yet

The notification *decision* engine is pure, tested code in `bm-core`:
house-cold / dog-home / frost-risk / heating-failure-suspected, with
hysteresis, a 6-hour repeat interval and quiet hours so it does not
nag, and plain-English wording with the model uncertainty shown.
Today it surfaces via `buildingmanager --alerts` and the dashboard;
the native shells will push exactly these decisions, unchanged.

## Slice 7b (blocked on Jeff/store): native shells + push

Tauri Mobile (Rust) for iOS + Android, wrapping `bm-core` unchanged:

- same onboarding wizard + Settings screens as desktop/PWA
- push delivery of the slice-7a alerts ("house cold, dog home")
- presence (home/away) from phone location, opt-in, on-device
- App Store + Google Play builds; UK first (£, °C, postcode weather)

`src-tauri/tauri.conf.json` is a config scaffold only: placeholder
identifier (`uk.example.buildingmanager` — must be replaced with a
real one Jeff owns), no Tauri Cargo project, no frontend build, and
**unverified on any device**. It is inert: nothing in the workspace
build depends on it. Completing 7b needs things only Jeff can supply:
a Mac (or CI with macOS) for iOS builds, Apple/Google developer
accounts, signing identities and store submission. Do not attempt
store submission or purchases without him.

Native is deliberately after the learning loop: the screens settled
against real house data before store review cycles start. The PWA
remains the fallback for any phone.
