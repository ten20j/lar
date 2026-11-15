# Lar web UI: UX improvement plan

*Companion to [rust-home-hub-plan.md](rust-home-hub-plan.md) ("the main plan") and the Phase 1–7 plans. This is a side project between Phase 7 and Phase 8, not a new roadmap phase. Drafted 2026-11-15 (revision 1) with Jim's three answers already applied (D115–D117). The work is cut into small, parallel chunks, and a Sonnet subagent can finish each one on its own. Status: waves 1–2 merged and checked in the browser on 2026-11-15; deployed to the live service the same day. See §11.*

---

## 1. What this delivers

Jim, 2026-11-15: *"I'd like to make some UX improvements to the webapp."* He chose all seven recommendations.

In one line: the web pages answer "what is happening in my house right now?" at a glance, on a phone as well as on a computer, and they stay current without full-page reloads.

The seven improvements:

1. **A "right now" home page.** The alarm state, who is home, the next automation and any problem, at the top. Diagnostics move to a new System page.
2. **Readable entity names, grouped by plugin**, with a filter box.
3. **Updates in place.** Pages that change while you look at them update their parts without a full reload, so a phone never loses its scroll position or a tap.
4. **A phone layout** for every page, larger tap targets, and a home-screen icon.
5. **One-tap on/off controls** in the entity list, and plain-English labels for controls on the entity page.
6. **Relative times** ("5 min ago", "in 3 h"), with the exact time on hover or long-press.
7. **Dark mode**, which follows the phone's or computer's setting.

### 1.1 What "done" means

- `/ui/` is the new home page. At 375 px wide (an iPhone), the alarm state, who is home and the next automation are visible without scrolling.
- `/ui/system` shows plugin health, every automation, the history file's statistics and the grouped entity list.
- Every entity is shown by its `friendly_name` when it has one, otherwise by its id. Entities are grouped by the plugin that owns them. `?q=` filters the list by name or id.
- With JavaScript on: the home page, the System page, the Alarm page and the live run page update in place. No `<meta refresh>` reload happens. A form you are typing in is never replaced.
- With JavaScript off: every page still works, and the Alarm page and the live run page still reload themselves as they do today.
- Every `<time>` element shows a relative time when JavaScript is on, and the exact time when it is off.
- No page scrolls sideways at 375 px, except wide data tables, which scroll inside their own box.
- Adding Lar to the iPhone home screen gives a Lar icon and opens without Safari's address bar.
- Every switch-like entity has an On/Off button in the entity list. The entity page labels its controls in words ("Set temperature", not `climate.set_temperature`).
- Dark mode follows `prefers-color-scheme`, and every page is readable in it, including charts and the alarm's red Disarm button.
- Release binary growth is under 60 KB. Idle memory doesn't change, because pages only cost anything when opened.

### 1.2 Decisions this plan makes

Numbering continues from the Phase 7 plan's D94–D114.

| # | Decision | Why |
|---|---|---|
| D115 | **One small script, relaxing D6.** The web UI gets one hand-written script, `/ui/app.js`, of at most 4 KB unminified, with no library and no build step. Every page still works with JavaScript off; the script only improves pages that already work. Nothing else in D6 changes: plain forms, post-redirect-get, templates compiled in with `include_str!`. | Jim's choice (2026-11-15). Full reloads lose the scroll position and can swallow a tap, which matters on the Alarm page during the 60 s entry delay. htmx (~14 KB) does far more than we need. |
| D116 | **Entities are grouped by the plugin that owns them.** Rooms are not added. Entities that no plugin owns go in an "Other" group at the end. | Jim's choice (2026-11-15). It works today with no new config. |
| D117 | **Quick controls are on/off only.** An entity gets a one-tap button in the list only when its owner has a plain `<domain>.turn_on` and `<domain>.turn_off` action for it and its state is `on` or `off`. Modes, numbers and everything else stay on the entity page. Automations keep their "Run now?" confirmation page. | Jim's choice (2026-11-15). One tap is safe for an on/off switch; a mode or a number needs a look first. |
| D118 | **How updates in place work.** A page marks each region that may change with `data-live` and a unique `id`. Every N seconds (N from `data-live-every` on `<main>`, 5 by default) the script fetches the same URL, parses the reply with `DOMParser`, and replaces each live region whose `id` matches. It skips a region that contains the focused element or a form being submitted, pauses while the tab is hidden, and stops after a reply that isn't 200 (for example after the session ends). The server needs no new routes: it renders the same page it always does. | One rendering path means no JSON API to keep in step with the templates, and the tests that check the HTML also check what the script will show. |
| D119 | **`<meta refresh>` stays as the no-JavaScript fallback**, inside `<noscript>`, on the pages that have it today (the Alarm page while not settled, the live run page, the connect page). | The Alarm page must stay current on a phone with JavaScript off. |
| D120 | **Relative times are made in the browser.** The server keeps writing `<time datetime="UTC">exact local time</time>`. The script replaces the text with a relative time, puts the exact time in `title`, and refreshes the text every 30 s. Rules: under 1 min "just now"; under 1 h "N min ago" / "in N min"; under 24 h "N h ago" / "in N h"; otherwise the exact time stays as it is. | No template changes on every page, and a page left open never shows a stale "5 min ago". |
| D121 | **The stylesheet is split into parts, joined at compile time.** `/ui/style.css` stays one response, built with `concat!` from `templates/css/*.css`. Colors are CSS custom properties (`--fg`, `--bg`, `--muted`, `--ok`, `--warn`, `--bad`, `--accent`, `--line`, `--notice-bg`, `--warning-bg`, `--errors-bg`, chart series `--s0`…`--s7`) defined only in `css/base.css`. No other part may use a literal color. | Each card owns its own CSS file, so cards don't collide. Dark mode then only redefines the properties in one place. |
| D122 | **The home-screen icon** is a 180×180 PNG and a matching SVG, served at `/ui/icon.png` and `/ui/icon.svg`, plus `/ui/manifest.webmanifest` (`display: standalone`). These three routes and `/ui/app.js` need no login, like `/ui/style.css`. | iOS needs a PNG `apple-touch-icon`; the icon and manifest hold no private data. |
| D123 | **Navigation** is Home, Alarm (when configured), Who's home (when configured), System, and Sign out. The current page is marked with `aria-current="page"`. | Today's nav has only Status and Alarm; Who's home and the System page need a way in. |

### 1.3 Out of scope

Rooms and areas, dashboards or custom layouts, editing automations in the browser, charts on the home page, server-sent events or WebSockets, a service worker or offline mode, push notifications from the browser, and translations.

---

## 2. Findings (2026-11-15)

- **Where the UI lives:** `crates/lar-api/src/ui/` (`mod.rs` is 1,100 lines with every handler except alarm, presence and history) and `crates/lar-api/templates/` (16 templates and one 54-line `style.css`). Templates use minijinja with auto-escaping, compiled in with `include_str!` in `mod.rs` lines 31–62.
- **The status page** (`status.html`) shows, in order: the alarm line, plugin health, who's home, automations, every entity by raw id in one flat table, and the history file's statistics.
- **Names:** the Dyson, Deco and alarm plugins set `friendly_name`; Z-Wave and Home Connect may not, so the id fallback matters.
- **Controls:** `ui/controls.rs` turns an entity and its owner's actions into forms. Labels are built from action names.
- **Reloads:** `alarm.html` has `<meta refresh content=5>` while not settled; `run_live.html` every 1 s; `connect.html` while waiting.
- **Phone:** only the Alarm page has a phone layout (`.alarm` in `style.css`). The presence devices table has five columns including MAC addresses.
- **No Content-Security-Policy header** is sent today, so a same-origin script needs no header change.
- **Tests:** `crates/lar-api/tests/ui.rs` (858 lines), `ui_alarm.rs`, `ui_entities.rs`, `ui_history.rs` and `ui_presence.rs` check page HTML. `status_page_renders_everything` in `ui.rs` checks the old status page and must move with it.
- **The live service** runs on port 8124. The alarm is live, with the midnight auto-arm on. Restarts are safe by design (Phase 7 D104 and D110: the alarm state and web sessions survive).

---

## 3. How the work is split

### 3.1 Waves

```
Wave 1   F0  contracts and skeletons: split mod.rs, split the CSS into parts,
             new base.html and nav, empty app.js, icon routes, move the status tests       (1 agent)
         │
Wave 2   HM  home page                      ┐
         SY  System page and entity list     │ 4 agents at once
         LV  app.js: updates in place, times │
         PH  phone layout, dark mode, icon   ┘
         QC  quick controls, control labels    (starts when a slot frees)
         │
Wave 3   E   main session with Jim: browser checks, footprint, docs, deploy
```

Critical path: F0 → (HM, SY, LV, PH, QC in parallel) → E. Six agent cards.

### 3.2 Why this split works

- **F0 does every move that would make the others collide.** It splits `mod.rs`, so each page has its own Rust file; splits `style.css`, so each card has its own CSS file; and writes `base.html`, so the nav and the script tag exist before anyone needs them.
- **Every file has one owner** (§5.2). The only shared contract is §5: names, template variables and the `data-live` convention.
- **The script and the pages meet only at markup** (D118, D120). LV tests the script against fixed HTML; HM and SY only add `data-live` and `id`.
- **SY and QC meet at one function** (`controls::quick_toggle`, §5.4) and one partial template (`toggle.html`). F0 writes both as stubs.

### 3.3 Orchestrator checklist

Same as Phase 7 §3.3:
- Each chunk is an `Agent` call with `isolation: worktree`. Its prompt is **§4 + §5 + its card**.
- **Models (Jim, 2026-11-15: "the smallest model capable of each task"):** QC runs on Haiku (one function, one form and one redirect check, every case listed). F0, HM, SY, LV and PH run on Sonnet (a large refactor that must keep every test passing, page design, browser code no Rust test runs, and contrast maths plus a hand-made PNG). If a Haiku card fails review twice, it moves to Sonnet.
- Each brief starts with `git merge --ff-only main` and the card's own `CARGO_TARGET_DIR`.
- `df -h ~` before each batch; keep 15 GB free. Delete a card's target directory as soon as it is merged.
- **At most 4 agents at once** (8 GB of RAM).
- Review every diff against its card before merging. Send fixes back to the **same** agent with `SendMessage`.
- After each merge: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`, `cargo test --workspace --all-features`.
- **Nothing restarts the live service before wave 3.** No card touches a plugin, `lar-core` or the alarm's behaviour.

---

## 4. Rules for every chunk (paste into every brief)

1. **Read first:** main plan §5.4 (web UI); Phase 1 plan D6; this plan's §1, §2, §5 and your card. Before using a crate, read its docs.rs page for the pinned version (`axum` 0.8, `minijinja` 2, `jiff` 0.2, `serde_json` 1). For HTML, CSS and DOM facts, use MDN, and cite the page in a comment.
2. **Stay in your files** (§5.2). If you need a change anywhere else, don't make it. Finish what you can, and put a "contract change request" with the exact diff in your report.
3. **No new dependencies**, Rust or JavaScript. No CDN links, no web fonts, no images other than the icon.
4. **Every page works with JavaScript off.** Forms post and redirect as they do today. The script only improves.
5. **Phone first.** Design at 375 px wide, then check at 1,024 px. Tap targets are at least 44 px high. No page scrolls sideways; a wide data table scrolls inside a `.scroll` wrapper (§5.3).
6. **Colors only through the custom properties in §5.3.** No literal color outside `css/base.css`.
7. **Escaping:** minijinja's auto-escape everywhere. Never `|safe` on anything that came from a device, a plugin or the user. The script never assigns `innerHTML` from anything except a parsed same-origin page (D118).
8. **Accessibility:** every control has a label; state is never shown by color alone (a word goes with it); live regions that matter (the alarm state) use `role="status"`.
9. **Done** means all three pass in your worktree, and then you commit to your branch (replace `<card>` with your card's name in lowercase):
   ```
   CARGO_TARGET_DIR=/Users/jimhe/.cache/lar-target-<card> CARGO_PROFILE_DEV_DEBUG=0 CARGO_BUILD_JOBS=4 PATH=/Users/jimhe/.cargo/bin:/usr/bin:/bin cargo fmt --all --check
   CARGO_TARGET_DIR=/Users/jimhe/.cache/lar-target-<card> CARGO_PROFILE_DEV_DEBUG=0 CARGO_BUILD_JOBS=4 PATH=/Users/jimhe/.cargo/bin:/usr/bin:/bin cargo clippy -p lar-api --all-targets --all-features -- -D warnings
   CARGO_TARGET_DIR=/Users/jimhe/.cache/lar-target-<card> CARGO_PROFILE_DEV_DEBUG=0 CARGO_BUILD_JOBS=4 PATH=/Users/jimhe/.cargo/bin:/usr/bin:/bin cargo test -p lar-api --all-features
   ```
   Your shell rejects `source`, heredocs and `$HOME`; write files with the Write tool. Don't build `--release`.
10. **Report back** in at most 40 lines: what you built and the files you touched; the number of tests and their result; anything that differs from your card, and why; contract change requests and open questions; outside facts you looked up, with their sources.

---

## 5. Contracts (written by F0, frozen once it merges)

### 5.1 Routes

| Route | Handler file | Login | Notes |
|---|---|---|---|
| `GET /ui/` | `ui/home.rs` | yes | the home page (HM) |
| `GET /ui/system` | `ui/system.rs` | yes | the System page (SY); `?q=` filters entities |
| `GET /ui/entities/{id}`, `POST …/call` | `ui/entity.rs` | yes | moved from `mod.rs` unchanged; the call form gains an optional `next` field (QC) |
| `GET /ui/app.js` | `ui/assets.rs` | no | `text/javascript; charset=utf-8`, `Cache-Control: no-cache` |
| `GET /ui/style.css` | `ui/assets.rs` | no | moved from `mod.rs`; `concat!` of the parts in §5.3 |
| `GET /ui/icon.png`, `/ui/icon.svg`, `/ui/manifest.webmanifest` | `ui/assets.rs` | no | D122 |

All other routes stay where they are.

### 5.2 File ownership

| Card | Owns |
|---|---|
| F0 | `ui/mod.rs` (the router, `page()`, shared helpers), `ui/assets.rs`, `templates/base.html` (until PH), `templates/toggle.html` (stub, until QC), `controls::quick_toggle` (stub), moving `status_page_renders_everything` into `tests/ui_home.rs` |
| HM | `ui/home.rs`, `templates/home.html`, `templates/css/home.css`, `tests/ui_home.rs` |
| SY | `ui/system.rs`, `templates/system.html`, `templates/css/system.css`, `tests/ui_system.rs` |
| LV | `templates/app.js`, `templates/alarm.html`, `templates/run_live.html`, `templates/connect.html`, `templates/css/alarm.css`, `tests/ui_live.rs` |
| PH | `templates/base.html` (after F0), `templates/css/base.css`, `templates/presence.html`, `templates/icon.svg`, `templates/icon.png`, `templates/manifest.webmanifest`, `tests/ui_phone.rs` |
| QC | `ui/controls.rs`, `ui/entity.rs`, `templates/entity.html`, `templates/toggle.html` (after F0), `templates/css/entity.css`, `tests/ui_entities.rs` |

`tests/ui.rs` keeps its other tests; no wave 2 card edits it. If a card's change breaks a test there, it reports the test and the fix as a contract change request.

### 5.3 CSS parts and properties (D121)

`style.css` is `concat!(base.css, home.css, system.css, entity.css, alarm.css)`, in that order. F0 moves today's rules into the parts mechanically (the `.alarm` rules into `alarm.css`, the chart rules into `entity.css`, the rest into `base.css`), replaces every literal color with a property, and adds:

```css
:root { --fg:#111; --bg:#fff; --muted:#666; --line:#e4e4e4; --accent:#1f6feb;
        --ok:#1b6e2d; --warn:#8a5a00; --bad:#b00020; --running:#0b4fa8;
        --notice-bg:#e6f4ea; --warning-bg:#fff4d6; --errors-bg:#fde8ea; --running-bg:#e6f0ff;
        --button-bg:#f2f2f2; --button-line:#888; --disarm-bg:#c62828; --disarm-line:#8e0000;
        --s0:#1f6feb; --s1:#e8710a; --s2:#1b8a3a; --s3:#8e44ad; --s4:#c0392b; --s5:#16a2b8; --s6:#b8860b; --s7:#6c757d; }
.scroll { overflow-x: auto; }   /* wrap any table wider than a phone */
```

The light values are today's colors, so F0 changes nothing visible.

### 5.4 Shared helpers in `ui/mod.rs` (F0)

```rust
/// What to call an entity: its `friendly_name` attribute when it is a non-empty string, else its id.
pub(crate) fn display_name(s: &lar_plugin_api::State) -> String;
/// The plugin whose `entities` list contains the id (moved from mod.rs, unchanged).
pub(crate) fn entity_owner(state: &ApiState, entity_id: &str) -> Option<PluginInfo>;
/// The entity as the list row template value (used by HM for problems and SY for the list):
/// {"id", "name", "state", "label", "changed", "changed_utc", "unavailable": bool, "toggle": Toggle-or-null}
pub(crate) fn entity_row(state: &ApiState, s: &lar_plugin_api::State) -> serde_json::Value;
```

In `ui/controls.rs` (F0 writes the stub returning `None`; QC writes the body, D117):

```rust
/// A one-tap on/off button for the entity list, or None.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toggle { pub action: String, pub label: &'static str /* "Turn on" or "Turn off" */, pub on: bool }
pub fn quick_toggle(s: &State, actions: &[String]) -> Option<Toggle>;
```

`templates/toggle.html` is included once per row with `e` (the `entity_row` value), `csrf` and `next` (the current path and query, already URL-safe) in scope. F0's stub renders nothing. QC's version renders a small `POST /ui/entities/{id}/call` form with `csrf`, `action` and `next`.

### 5.5 Template variables every page gets (F0, in `page()`)

`alarm_nav` (as today), `presence_nav` (bool: a Deco plugin is configured), `nav` (the current page's key: `home`, `alarm`, `presence`, `system`, or empty), `csrf`.

### 5.6 Markup for updates in place (D118, D120)

```html
<main data-live-every="5">                 <!-- seconds; omit the attribute to turn updates off -->
  <section id="alarm-summary" data-live> … </section>
  <form …> … </form>                        <!-- not live: never replaced -->
</main>
<time datetime="2026-11-15T08:00:00Z">Sun 08:00</time>   <!-- the script makes it relative -->
<time datetime="…" data-exact>…</time>                   <!-- the script leaves this one alone -->
```

`base.html` ends with `<script src="/ui/app.js" defer></script>`. A page may put `{% block refresh %}` content in `<head>`; LV wraps the existing meta refreshes in `<noscript>`.

---

## 6. Wave 1

### F0: Contracts and skeletons

**Owns:** §5.2's F0 row. **Needs:** nothing.

- Move `status` out of `mod.rs` into `ui/home.rs` unchanged, and register it at `/ui/`. Add `ui/system.rs` with a handler that renders today's status template content as `system.html` (a copy), at `/ui/system`. HM and SY then rewrite their own pages.
- Move the entity handlers (`entity_page`, `entity`, `entity_call`) into `ui/entity.rs` unchanged. Move `stylesheet` into `ui/assets.rs`.
- Add §5.4's helpers, with unit tests for `display_name` (a string name, an empty name, a non-string name, none) and `entity_row`.
- Split `style.css` as in §5.3. Check by rendering every page before and after: the computed colors are the same (a test that the joined CSS contains every selector the old file had is enough).
- Write `base.html`: §5.5's nav (D123) with `aria-current`, a `<main>` wrapper is left to each page, `{% block refresh %}` in `<head>`, `<link rel="manifest">`, `<link rel="apple-touch-icon" href="/ui/icon.png">`, `<meta name="theme-color">`, and the script tag.
- Add `templates/app.js` with one comment line, `templates/toggle.html` empty, and placeholder `icon.svg` (a plain square) and `icon.png` (any valid 180×180 PNG; PH replaces both). Serve them as in §5.1 without a login, and test that each returns 200 with the right content type while signed out.
- Move `status_page_renders_everything` from `tests/ui.rs` into `tests/ui_home.rs`, with the helpers it needs copied. All existing tests pass.

---

## 7. Wave 2

### HM: The home page

**Owns:** §5.2's HM row. **Needs:** F0.

Rewrite `/ui/` to answer "what is happening right now?", top to bottom:

1. **Problems** (only when there are any), one red line each, linking to the details: a plugin whose health is `Down` or `Degraded`; an automation whose last run failed in the past 24 h; the alarm's `unavailable_sensors`; a history write error. When there are none, one green line: "Everything is working."
2. **Alarm:** the state in large text with its colour and word (reuse `alarm::status_line`), the auto-arm switch's state, and a link "Open alarm". When the alarm isn't `disarmed`, a Disarm button that posts to `/ui/alarm/disarm` like the Alarm page's.
3. **Who's home:** each person and where they are (reuse `presence`'s helpers), linking to the Who's home page.
4. **Coming up:** the next three automation fires, soonest first, each with its title and time.
5. A link "System: plugins, automations, all entities".

Sections 1–4 are each a `data-live` region with a stable `id`; `<main data-live-every="10">`. Hide sections 2 and 3 when the alarm or presence isn't configured.

**Tests (`tests/ui_home.rs`):** each section with data and without; problems listed in the order above; "Everything is working." when there are none; a failed run older than 24 h is not a problem; the Disarm button only when armed, with the CSRF field; every live region has an `id`; a device-supplied name with `<script>` is escaped.

### SY: The System page and the entity list

**Owns:** §5.2's SY row. **Needs:** F0.

`/ui/system`, in this order: plugin health (today's table), automations (today's table, with "Run now"), entities, history statistics (today's table).

**Entities:** grouped by owner plugin (D116), groups in the order of the plugin table, "Other" last. Within a group, sorted by `display_name`, case-insensitively. Each row: the name (linking to the entity page), the id in small muted text under it when it differs from the name, the state label, "changed" as a `<time>`, and `{% include "toggle.html" %}`. Unavailable or unknown entities are dimmed (`.muted` plus the word "unavailable"). Each group is a `<details open>` with its count in the summary. A GET form with `q` filters by name or id, case-insensitively, and keeps the value in the box; groups with no match are hidden; "No entities match" when nothing matches. Tables are inside `.scroll`.

The plugin and automation tables and the entity groups are `data-live` regions; `<main data-live-every="10">`. The filter form is not live.

**Tests (`tests/ui_system.rs`):** grouping and order; "Other"; name fallback; filter by name, by id, mixed case, no match, an empty `q`; the filter value is escaped; unavailable rows are dimmed and say so; the include gets `next` set to `/ui/system?q=…`.

### LV: The script: updates in place and relative times

**Owns:** §5.2's LV row. **Needs:** F0.

Write `templates/app.js` (D115, D118, D120): plain ES2020, no modules, at most 4 KB, wrapped in one IIFE with `"use strict"`.
- **Updates in place:** the loop in D118. Use `fetch(location.href, {credentials: "same-origin", headers: {"X-Lar-Live": "1"}})`. Stop on any non-200 reply or a redirect to `/login`. Back off to 60 s after a network error, and go back to normal on the next success. After replacing a region, run the relative-time pass on it.
- **Relative times:** D120's rules, using `Intl.RelativeTimeFormat` where it helps; skip `[data-exact]`.
- **Pending submits:** when a form is submitted, mark the page as busy and stop replacing regions until the next page load.

Convert `alarm.html`, `run_live.html` and `connect.html`: their meta refresh moves into `{% block refresh %}<noscript>…</noscript>{% endblock %}`, and their changing parts become `data-live` regions with the same interval as today (Alarm 5 s, live run 1 s, connect as today). On the Alarm page, the Disarm button and the arm buttons are **outside** the live regions, so a tap can never land on a replaced button. When a live run ends, the live run page redirects to the result as today; the script follows a reply whose final URL differs from the page (`response.redirected`) by setting `location.href`.

**Tests (`tests/ui_live.rs`):** `/ui/app.js` is under 4,096 bytes; it contains no `innerHTML =` except the one D118 path (check with a string search and a comment that names it); the Alarm, live run and connect pages have the meta refresh only inside `<noscript>`; their live regions have ids; the Disarm form is outside every `data-live` region. Then, in your report, list the manual browser checks the main session must do in wave 3, because no Rust test runs the script.

### PH: Phone layout, dark mode and the home-screen icon

**Owns:** §5.2's PH row. **Needs:** F0.

- **`base.css`:** phone-first base styles: 16 px body text; nav as a row that wraps, each link at least 44 px high; buttons at least 44 px high on narrow screens; `.scroll` tables; forms full width under 600 px. Keep the page width cap of 52 rem on wide screens.
- **Dark mode (D121):** `@media (prefers-color-scheme: dark)` redefines every property in §5.3. Check contrast: body text and every state colour against the background at least 4.5:1 (WCAG AA); write the pairs and ratios in a comment. Add `color-scheme: light dark` on `:root`. Charts must stay readable (their colours come from `--s0`…`--s7` and `--line`).
- **`presence.html`:** on screens under 600 px, hide the MAC and Connection columns (a class on those cells, a media query in `base.css`); wrap tables in `.scroll`.
- **Icon:** a simple house shape in `--accent` blue on white, as `icon.svg`. Write `icon.png` (180×180) from it. If no tool on the machine can make a PNG from an SVG, make the PNG with a short Rust test helper that writes it (no new crates: an uncompressed PNG with zlib stored blocks is enough) and report how. `manifest.webmanifest`: name "Lar", `start_url` `/ui/`, `display` `standalone`, the two icons.
- **`base.html`:** finish the nav look; add `<meta name="theme-color">` for light and dark.

**Tests (`tests/ui_phone.rs`):** the manifest is valid JSON with the required fields; the PNG starts with the PNG signature and its header says 180×180; the dark media query redefines every property `:root` defines (parse both blocks and compare the names); no literal colour (`#…`, `rgb(`) outside `base.css`'s two `:root` blocks in the joined stylesheet; presence's hidden columns carry the class.

### QC: Quick controls and control labels

**Owns:** §5.2's QC row. **Needs:** F0.

- **`quick_toggle`** (D117): `Some` only when the state is `on` or `off` and `actions` contains both `<domain>.turn_on` and `<domain>.turn_off`, where `<domain>` is the part of the entity id before the dot. When on: `turn_off`, "Turn off". When off: `turn_on`, "Turn on".
- **`toggle.html`:** a one-button form posting `csrf`, `action` and `next`. The button text says the action and names the entity for screen readers (`aria-label="Turn off Living room heater"`).
- **`entity_call`** gains the optional `next` field. It is honoured only when it starts with `/ui/` and has no `//`, `\` or control characters; otherwise the redirect goes to the entity page as today. On success, the redirect adds `done=`, as today.
- **Labels:** each control's label is words from the action name, not the name itself: drop the domain, turn `_` into spaces, capitalise the first letter ("climate.set_temperature" → "Set temperature", "fan.oscillate" → "Oscillate"). Keep the full action name in a small muted line under the control.
- **`entity.html`:** show `display_name` as the heading and the id under it in muted text; wrap tables in `.scroll`; the "Done" notice gets `role="status"`.

**Tests (`tests/ui_entities.rs`, extend):** `quick_toggle` for on, off, `unavailable`, a missing `turn_off`, a different domain; `next` honoured for `/ui/system?q=x`, refused for `https://evil`, `//evil`, `/ui/\evil`, `/elsewhere`; a refused `next` still runs the action; labels for each kind of control; the heading uses the friendly name.

---

## 8. Wave 3: Checks and going live (main session with Jim)

1. Merge all cards; run the full workspace checks and `cargo deny check`.
2. **Browser checks** against a dev instance (`dev/ci-config`, mock plugins) in the built-in browser: each page at 375 px and 1,024 px, light and dark; JavaScript on and off; the Alarm page through arm away, the exit delay and disarm against the mock (never the real alarm); LV's manual check list; a live region never replaces the focused filter box.
3. **Footprint:** a release build and `cargo xtask budgets`. Binary growth under 60 KB (the ratchet is 3 %); if over, decide with Jim.
4. **Docs:** add D115–D123 to the main plan's decisions and amend D6 there.
5. **Deploy, on Jim's go:** rebuild and reinstall the service (`rm` the old binary first; see the dev environment notes). The alarm state and web sessions survive the restart (Phase 7 D104, D110). Jim checks the home page on his phone and adds it to the home screen.

## 9. What Jim needs to provide

- A review of this plan, especially the home page's order (HM) and the problem list.
- The go-ahead for the restart in wave 3, at a time when the alarm isn't armed.
- His phone, for the home-screen check.

## 10. Risks

| Risk | What we do |
|---|---|
| The script replaces a button just as it is tapped. | Buttons that act stay outside live regions (LV); a submitted form stops all replacing. |
| A stale or broken script on a phone after deploy. | `Cache-Control: no-cache` on `/ui/app.js`; every page works with it off. |
| The open redirect through `next`. | Strict check in QC, with tests for the known tricks. |
| Five cards editing one crate collide. | F0 splits files first; §5.2 gives every file one owner. |
| Dark mode makes a state colour unreadable. | PH checks every pair at 4.5:1 and writes the numbers down. |

## 11. Progress log

- 2026-11-15: revision 1 drafted, with Jim's answers on JavaScript, grouping and quick controls (D115–D117).
- 2026-11-15: Jim chose "the smallest model capable of each task": QC on Haiku, the rest on Sonnet. F0 merged (it also moved the asset routes outside the login check: `/ui/style.css` had been behind it). Wave 2 merged: HM, SY, LV, PH (Sonnet) and QC (Haiku, first try). Main-session fixes after review: four old status-page tests repointed; `app.js` only swaps a live region when its server HTML changed (the home page's Disarm button sits in one) and keeps `<details>` open or closed; the unused `presence::home_line` removed.
- 2026-11-15, wave 3 browser checks against a test hub (port 18124, mock devices), at 375 px and desktop, dark and light: the home, System and Alarm pages; a one-tap toggle; arm away → exit delay updated in place with no reload → the page reloaded itself on the change to armed away → disarm. Fixes found there: toggles now return to the tapped row (`#row-<id>`, highlighted); entity rows use three fixed columns on a phone with the changed time under the state; `style.css` is sent `no-cache` (the browser kept the old stylesheet); quiet alarm sensors are listed once on the home page. Not checked by hand: JavaScript off, the live run and connect pages, sign-out while polling, a server outage.
- 2026-11-15: footprint. Release binary 7,338,064 bytes, +33,264 (+0.46 %) over the aarch64 baseline: inside the 60 KB target and the 3 % ratchet, so the baseline stays. Idle memory is not affected (pages render only when opened) and was not re-measured. Workspace: fmt, clippy and 1,692 tests pass. D115–D123 summarised in the main plan's web UI section.
- 2026-11-15: deployed on Jim's go ("Please deploy now") while the alarm was disarmed. Release binary from 548fe30 installed, service restarted. After the restart every plugin is ok, the alarm is still disarmed with auto-arm on, and the new assets are served (`/ui/app.js` and `/ui/style.css` with no-cache, the icon). Jim checks the pages on his phone.
- 2026-11-15: Jim: "It asks for login way too frequently." The hub had 5 valid logins from one phone in 16 hours, none expired: the browser was not sending the cookie, not the hub forgetting it. Cause: `SameSite=Strict`, which Safari leaves off a page opened from another app, a restored tab or history. D124: the login cookie is `SameSite=Lax` (still never sent with a cross-site form post; CSRF tokens and the Origin check are unchanged) and lives 365 days, renewed when under 335 days are left (so at most one write a month). Supersedes D110's 90/45 days.
