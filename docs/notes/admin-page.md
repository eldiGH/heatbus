# The admin page: the app, its live feed, the login

The root's page in a browser (§4.9): the tree, live readings, updates as they proceed, the configuration. Its HTTPS server, certificate, headers and redirect are in [`network.md`](network.md) ("The admin page's HTTPS server"); what a release's upload must pass is in [`updates.md`](updates.md) ("Signed releases"). "The owner" is the project's owner.

**State (20.12.2026):** the server side built (step 1 below, "The server as built"): the login, the session's cookie, the limit on wrong passwords, the WebSocket and its first messages, in `heatbus_node::admin`, tested on the host and wired into `firmware/coordinator/src/https.rs`. The page's files are still the placeholder: the app is step 2.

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

## The server as built (20.12.2026; proposals where the decisions above left it open)

`heatbus_node::admin` answers each request ([`Server::answer`]); the firmware reads it in, gives it the time, the session key and the password's hash, and writes what it says. Its tests send whole requests through it, as a browser would.

- **Routes:** the page's files (any other `GET` or `HEAD`) to anyone; `POST /login` with the password as a form (`password=…`, so it also works from a plain `<form>`), 204 and the cookie; `POST /logout`, the cookie cleared; `POST /logout-everywhere`; `GET /session`, 204 while the session holds (with a renewed cookie once a day old) and 401 when not, so the app knows whether to show the login before it opens the feed, as a browser hides a WebSocket's refusal from the page; `GET /feed`, the WebSocket (version 13, else 426). Errors are a status and a short text body; 429 carries `Retry-After`. A body over 256 bytes is 413, `Transfer-Encoding` or a doubled `Content-Length` 400, so a proxy and the root cannot read a body differently.
- **`Origin`** (`admin::same_origin`): on every `POST` and the upgrade it must be `https://` and the host the request was sent to: `X-Forwarded-Host` where a proxy passes it on, else `Host`. A page cannot set either. A proxy that rewrites `Host` and sends no `X-Forwarded-Host` gets 403 on every change.
- **The password** is set over the bus, as the Wi-Fi's is (`admin_password`, 0x0C60–0x0C7F, 8 to 64 bytes, write-only; `heatbus network --admin-password`, `--no-admin-password`), which answers "how the first password is set" until the recovery AP exists. It is never stored as written: it waits in RAM until core 1 hashes it with PBKDF2-HMAC-SHA-256, 10,000 rounds and a salt of 16 bytes from the TRNG (`admin::password`), and only the hash goes to flash (tag 0x2014); the rounds are stored with it, so a later release may raise them. A hash takes 0.59 s on the RP2350 (bench, 20.12.2026: a login answered 0.60 s after its handshake, a session check 0.01 s; the log says `admin: the password hashed in N ms`). A restart before the hash loses the new password and keeps the old. A new password, or none, logs everyone out. `network_set` bit 13 shows one is set; `heatbus network` says so.
- **Wrong passwords** (`admin::password::Attempts`): five in a row are free, then each costs a wait before the next is even checked, 30 s doubling to 15 min; forgotten after the right one or a day without a wrong one. One count for every client, not one an address (on a LAN an address costs nothing to change): whoever guesses can keep the owner waiting too, at most 15 min at a time, and a restart of the root ends it. RAM only. This answers "how many wrong passwords".
- **The token** (`admin::session`): its format byte, the login's and the issue's time (Unix seconds), HMAC-SHA-256 over them, in base64url: 66 characters. The cookie is `__Host-heatbus` (`Max-Age` 30 days, `Path=/; Secure; HttpOnly; SameSite=Strict`), the prefix making a browser insist on those. A token more than 5 minutes ahead of the clock is refused, so a clock set back cannot keep one alive.
- **"Log out everywhere" drops the session key** (the page's `POST`, or `admin_logout` 0x0C02 over the bus, `heatbus network --log-out-everywhere`), and core 1 makes another within a second: every older token fails its signature. The decision named a counter in flash that every token carries; a new key has the same effect with nothing to count. The key is in region 2 (tag 0x2015), never read over the bus, nor in a backup.
- **The feed** (`admin::websocket`, `admin::feed`): text messages whole in one frame of at most 512 bytes, and the control frames; a fragmented or binary message, or a longer one, closes it with RFC 6455's code. The messages are **JSON objects with a `type`** (this answers "the messages' format"): `hello` first (`firmware` and `protocol` as `[major, minor]`, `login` in ISO 8601 UTC), then `clock` each second (`utc`, `null` while unset). The readings, the zones, the tree and the rollout join as types of their own with the views, so the app ignores a type it does not know. What the page sends is not acted on yet; pings are answered. Each second the feed checks that the session key is the one it opened under and that the year since the login has not passed, else closes with 4001, upon which the app asks for the password.
- **The firmware** (`https.rs`) reads a whole request within 10 s, then answers; a login's PBKDF2 runs on core 1, holding its executor (MQTT, the other connection) for those 0.59 s; the bus's core is not touched. A TLS read is not cancel-safe (it may be sending what rustls owes the peer), so the feed asks `TlsStream::read_ready` every 50 ms before it reads, and sends the clock between.

Not built yet: node-sim serving the feed; the page itself.

**On the bench (20.12.2026, releases 0.108 and 0.109, K1 on Wi-Fi, from the PC with curl and a stdlib WebSocket client):** the password set over the bus, `heatbus network` showing it; a right login 204 with the cookie, a wrong one 401, from another origin 403; the session 204 with the cookie and 401 without; five wrong passwords, then 429 with `Retry-After: 30` even for the right one, which was taken after the wait; `POST /logout-everywhere` and `heatbus network --log-out-everywhere` each ending the old cookie (401), and over the bus a feed open at the time closed with 4001 within a second; a session that held through `cmd=reboot` of the root; the feed's `hello`, a `clock` each second, a pong, a clean close; two feeds at once, and a third connection meanwhile told 503; a body over 256 bytes 413. The configuration as before (a backup compared), and the test password cleared after: **K1 has no admin password**, so nobody can log in until the owner sets one. 0.108's acceptor tasks had grown core 0's stack out of room (it reported none of it unused); 0.109 has 7.8 KB of 43.6 KB never used (`firmware/CLAUDE.md`, "Memory"). Code grew by 27 KB (to 1.49 MB of the 1.79 MB partition), RAM by 2.5 KB.

## Proposals (Claude's, 20.12.2026; they stand until something blocks)

- **The feed's model lives in `heatbus-node`** (sans-I/O, as `heatbus_node::http` is), so `node-sim` can serve the same WebSocket on a PC: the page is then designed against a simulated tree with Vite's hot reload and no board.
- **The app's message types are generated from `spec/registers.toml`,** so the page cannot drift from the register map.
- **The bundle is stored compressed in the firmware image** and served with `Content-Encoding: gzip`: the board never compresses, and the page is versioned and signed with its firmware.
- **The font is Inter,** one variable file cut down to Latin with the Polish letters, about 20–30 KB (an estimate); its figures are of one width, for readings that tick. Its licence (OFL) is committed beside it and goes into `CLAUDE.md`'s licence rule with the other third-party parts.
- **The token is signed with HMAC-SHA-256** (SHA-256 is already in the image for TLS). Built, with HMAC and PBKDF2 written over the `sha2` the node crate takes (`admin::hmac`, checked against RFC 4231's and RFC 7914's vectors), since RustCrypto's `hmac` for that `sha2` is not released.
- **An upgrade without a good session is refused** with 401 before a socket exists, so nobody who has not logged in holds one of the two connections. Built. Holding the connection takes only a TCP handshake and TLS's, though: the two slots are taken by whoever connects, logged in or not, until each request's 10 s runs out.

## Open

- **The first password through the recovery AP,** once the button exists (§4.9); over the bus it is built.
- **The upload:** the release file and its `.sig`, or one file holding both (`next.md`).
- **Where the app's sources live** in the layout, and what CI needs to build them.
- **Sizes are estimates, not measured:** the app at 30–60 KB compressed, against a firmware image of 831 KB.
