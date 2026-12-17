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
platforms immediately while the native shells are built.

## Slice 4: native shells, same core

Tauri Mobile (Rust) for iOS + Android, wrapping `bm-core` unchanged:

- same onboarding wizard + Settings screens as desktop/PWA
- push notifications ("house at 15 °C, dog home — start heat?")
- presence (home/away) from phone location, opt-in, on-device
- App Store + Google Play builds; UK first (£, °C, postcode weather)

Native is deliberately after the learning loop (slice 3): the screens
should settle against real house data before store review cycles start.
The PWA remains the fallback for any phone.
