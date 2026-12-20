# The admin page: the app, its live feed, the login

The root's page in a browser (§4.9): the tree, live readings, updates as they proceed, the configuration. Its HTTPS server, certificate, headers and redirect are in [`network.md`](network.md) ("The admin page's HTTPS server"); what a release's upload must pass is in [`updates.md`](updates.md) ("Signed releases"). "The owner" is the project's owner.

**State (20.12.2026):** decided, nothing built. The server answers with a placeholder page.

## What it is for (owner, 20.12.2026)

The page matters to the owner: it is to be good-looking, light, animated and live. It shows the whole tree, the readings as they change, what is being updated and how far it is, and it holds the configuration. The devices-and-updates view the owner asked for on 2026-12-15 is in [`next.md`](next.md) ("The admin panel: devices and updates in view").

## Decided (owner, 20.12.2026, on Claude's proposals)

**The live feed is a WebSocket.** One socket carries a snapshot when it opens, then the changes (readings, the zones' state, the tree, the rollout), and the configuration's writes going up. Why this rather than requests and polling: the root serves 2 TLS connections at once and tells a third it is busy (`network.md`), and a handshake is costly on the RP2350, so the app keeps one connection open for everything and leaves the other for loading the page and for an upload. "Live" is about a second, the bus's own poll (1 Hz at 9600 baud); the page animates between values. The root keeps no history: a graph shows what arrived since the page opened, and long history is Home Assistant's.

**The app is Svelte 5 with Vite and TypeScript,** not SvelteKit. Chosen over Solid and Preact with signals for what it has built in: transitions, springs, list animations and scoped CSS, where the others take a library or hand work; its reactivity is fine-grained, which suits a feed of small changes. React and Vue are several times larger with nothing to show for it here. Plain JavaScript was ruled out by the owner: no human could maintain it.

**Everything is served by the root, nothing from a CDN.** The CSP is `default-src 'self'`, and the page must work with no way out of the house. So: one font file committed with the app, graphs drawn as SVG by the app itself and no chart library, few files.

**The bundle is built by `heatbus-release` and by CI, and is not committed.** A firmware build runs the app's build only where the app changed: the coordinator's `build.rs` names the app's sources, `package.json` and the lockfile to Cargo (`cargo:rerun-if-changed`), so an untouched page costs a firmware build nothing. A `cargo build` in `firmware/` therefore needs Node.

**The login is an HTTP POST that sets a cookie.** The login screen is the app's first view. The static files are served to anyone: they are this repository's code, with no secret in them. Everything else needs the session: the WebSocket at its upgrade, an upload, every change.

**The session is a cookie, `HttpOnly; Secure; SameSite=Strict`.** The page's own JavaScript can never read it, so a session that lasts weeks cannot leak through a bug in the page; that is why not `localStorage`, and `sessionStorage` would ask for the password at every visit. The owner frames the page from a proxy on the same site as Home Assistant, where a `Strict` cookie is sent. A page framed from another site would not stay logged in: not supported until someone needs it.

**`Origin` is checked on the upgrade and on every POST.** A browser attaches the cookie by itself, and it does not apply the same-origin policy to a WebSocket, so without the check any page open in a browser on the LAN could drive the root. This settles the "check of `Origin` or a token on every change" that `next.md` left open.

**The cookie holds a signed token, and the root keeps no table of sessions.** The root signs it with a key it keeps in flash, so a restart does not log anyone out: the root restarts into new firmware in the middle of a rollout, and the page is to reconnect and go on showing it, not ask for the password.

- **Renewed on use:** a token carries the time it was issued; a request with one older than a day is answered with a fresh one. A session ends **30 days after its last use**, and **a year after its login** whatever its use.
- **"Log out" clears the cookie in that browser.** A copy of the token taken before stays good until it lapses.
- **"Log out everywhere" and a change of the password** raise a counter in flash that every token carries, so every older token ends at once.
- **Sessions listed and ended one by one** would take a table in flash. Left out until the owner misses it.
- **While the clock is not set, a stored session is refused** and the password is asked for, since a lifetime means nothing without the time.

No access and refresh token pair: that split serves where the short token goes to many services and the long one stays somewhere safer. Here both would sit in the same browser, and whoever takes one takes the other.

## The order of work (owner, 20.12.2026)

1. **The server:** the WebSocket, the login's POST, signed sessions, the limit on attempts; the model in `heatbus-node`, tested on the host.
2. **The app:** the Svelte skeleton with the login view and the live connection.
3. **The views:** the tree and readings, then updates, then the configuration.

## Proposals (Claude's, 20.12.2026; they stand until something blocks)

- **The feed's model lives in `heatbus-node`** (sans-I/O, as `heatbus_node::http` is), so `node-sim` can serve the same WebSocket on a PC: the page is then designed against a simulated tree with Vite's hot reload and no board.
- **The app's message types are generated from `spec/registers.toml`,** so the page cannot drift from the register map.
- **The bundle is stored compressed in the firmware image** and served with `Content-Encoding: gzip`: the board never compresses, and the page is versioned and signed with its firmware.
- **The font is Inter,** one variable file cut down to Latin with the Polish letters, about 20–30 KB (an estimate); its figures are of one width, for readings that tick. Its licence (OFL) is committed beside it and goes into `CLAUDE.md`'s licence rule with the other third-party parts.
- **The token is signed with HMAC-SHA-256** (SHA-256 is already in the image for TLS).
- **An upgrade without a good session is refused** with 401 before a socket exists, so nobody who has not logged in holds one of the two connections.

## Open

- **How many wrong passwords** before a wait, and how long the wait is.
- **How the first password is set.** Claude's suggestion: over the bus with `heatbus network`, as the Wi-Fi password is, and through the recovery AP once the button exists (§4.9).
- **What the WebSocket's messages look like** (JSON as MQTT's, or binary): with step 1.
- **The upload:** the release file and its `.sig`, or one file holding both (`next.md`).
- **Where the app's sources live** in the layout, and what CI needs to build them.
- **Sizes are estimates, not measured:** the app at 30–60 KB compressed, against a firmware image of 831 KB.
