# BuildingManager phone app — iOS and Android

Jeff's direction: both platforms, from the start.

## Slice 1 (removed 22 Dec 2026): LAN web UI / PWA

The desktop app used to serve a phone PWA on the home Wi-Fi
(`buildingmanager --serve`). The 21 Dec 2026 code review found it
bound 0.0.0.0 with no authentication and accepted Bright credentials
over plain HTTP, so Jeff approved deleting it. The native GUI
(`bm-gui`) is the dashboard; phones wait for the native shells.

## Slice 7a (18 Dec 2026, done): alert decisions, no delivery yet

The notification *decision* engine is pure, tested code in `bm-core`:
house-cold / dog-home / frost-risk / heating-failure-suspected, with
hysteresis, a 6-hour repeat interval and quiet hours so it does not
nag, and plain-English wording with the model uncertainty shown.
Today it surfaces via `buildingmanager --alerts` and the native GUI;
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
against real house data before store review cycles start. 
