# GHA Visualisation — Proposed Architecture

A desktop app (Rust + GPUI) that shows GitHub Actions runs as a Concourse-style pipeline graph and updates live as runs progress.

## Goals

- Show a pipeline as a graph of jobs (`needs:` edges), with live status as each job and step progresses.
- Join several workflows chained by `workflow_run` / `workflow_dispatch` into **one pipeline view**, as Concourse did. GitHub's own UI can't do this.
- Use webhooks for near-instant updates, and polling only to fill gaps.
- **Store no customer data on the server.** Runs, logs and code stay between GitHub and the user's machine.
- **Read-only, on every platform, now and later.** The app never triggers, re-runs, cancels or approves anything. The GitHub App asks for read permissions only, which makes it easy for org admins to approve. Wherever a user would want to take an action, the app offers an "Open on GitHub" link instead.

## Constraints from GitHub

| Constraint | What it means for the design |
|---|---|
| The jobs API doesn't return `needs:` edges | Parse the workflow YAML at the run's `head_sha` to build the graph, then overlay job status from the API. Called reusable workflows are read at the `sha` in the run's `referenced_workflows`, never at the `@ref` written in `uses:` (a `@main` moves) |
| Jobs that haven't been scheduled yet (blocked on `needs`, or matrices built from another job's outputs) may not appear in the jobs API | Draw the static graph from the YAML and attach API jobs to it as they appear |
| Matrix jobs are named like `build (ubuntu-latest, 20)`; reusable workflow jobs like `caller / inner` | Match API job names back to YAML job ids |
| No webhook for step changes | Poll `/runs/{id}/jobs` while a job is in progress |
| No public API for live logs | Fetch logs after each job finishes. True live logs need self-hosted runners that send their output to us (out of scope for v1) |
| Webhooks need a public HTTPS endpoint | A desktop app can't receive them, so a small hosted relay is needed |
| Rate limit: 5,000 req/hr per user token (higher on Enterprise Cloud) | Send ETag conditional requests (a `304` doesn't count against the limit) and poll at different speeds |

## Components

1. **GitHub App (public).** Installed by each org. One webhook URL for all installations.
   - Permissions (all **read-only**; no write permission is ever requested): Actions (read), Contents (read, for the workflow YAML), Metadata (read), and optionally Deployments (read) to show approval gates.
   - Events: `workflow_run`, `workflow_job`, `installation`, `installation_repositories`, and optionally `deployment_review`.
   - Device flow turned on, so the desktop app can sign users in without a client secret.
2. **Webhook ingress (Cloudflare Worker).** Checks the signature, strips the payload down, and passes the event to the relay object for that installation. Answers GitHub well within its 10-second timeout.
3. **Relay (Cloudflare Durable Objects).** One object per installation (org), using the WebSocket Hibernation API.
   - Holds the open sockets from desktop clients.
   - Forwards each event only to clients allowed to see that repo.
   - May keep a short in-memory buffer of recent events so a reconnecting client can catch up.
   - **No database.**
4. **Token endpoint (Cloudflare Worker route).** Holds the GitHub App client secret and refreshes users' tokens for them.
5. **Desktop app (Rust + GPUI).**
   - Signs in with the device flow and keeps the token in the macOS Keychain.
   - Uses a local SQLite cache.
   - Calls the GitHub REST API directly with the user's own token.
   - Lays out and draws the graph.
   - Runs on macOS, Windows and Linux. All non-UI logic lives in a shared Rust core (see [Client platforms](#client-platforms)).
6. **Mobile apps (later).** SwiftUI (iOS) and Jetpack Compose (Android) on top of the same Rust core, through UniFFI bindings.
7. **Push Worker (mobile only).** Stores device tokens and subscriptions, and sends notifications through APNs / FCM.

## System diagram

```mermaid
flowchart LR
    subgraph GH["GitHub"]
        APP["GitHub App<br/>installed per org"]
        API["REST API<br/>runs, jobs, logs, contents"]
        IDP["github.com sign-in<br/>device flow"]
    end

    subgraph CF["Cloudflare"]
        ING["Ingress Worker<br/>verify HMAC, strip payload"]
        DO["Relay Durable Object<br/>one per installation<br/>WebSocket Hibernation"]
        TOK["Token Worker<br/>refresh, holds client secret"]
        PUSH["Push Worker<br/>device tokens, later"]
    end

    subgraph DESK["User machine: macOS, Windows, Linux"]
        UI["GPUI app<br/>graph view"]
        SYNC["Rust core sync engine<br/>adaptive polling + ETags"]
        DB[("SQLite cache")]
        KC[("OS secret store<br/>user token")]
    end

    subgraph MOB["Mobile, later"]
        MAPP["SwiftUI / Compose app<br/>same Rust core via UniFFI"]
    end

    APNS["APNs / FCM"]

    APP -- "webhooks: workflow_run, workflow_job" --> ING
    ING -- "event for installation" --> DO
    DO -- "WebSocket: change events" --> SYNC
    SYNC -- "connect + user token for access check" --> DO
    DO -. "access check: GET /user/installations" .-> API

    SYNC -- "fetch details with user token" --> API
    SYNC <--> DB
    DB --> UI
    SYNC -- "refresh token" --> TOK
    TOK -- "exchange refresh token" --> API
    KC --- SYNC

    UI -. "device flow sign-in" .-> IDP

    MAPP -- "WebSocket while open" --> DO
    MAPP -- "fetch details with user token" --> API
    MAPP -- "register device token" --> PUSH
    DO -. "matching event" .-> PUSH
    PUSH -- "content-free push" --> APNS
    APNS --> MAPP
```

## Live update flow

```mermaid
sequenceDiagram
    autonumber
    participant GH as GitHub
    participant ING as Ingress Worker
    participant DO as Relay Durable Object
    participant APP as Desktop app
    participant DB as SQLite

    APP->>DO: Open WebSocket with user token
    DO->>GH: GET /user/installations (+ repos)
    GH-->>DO: Repos this user can see
    Note over DO: Access list cached for a few minutes,<br/>token never stored

    GH->>ING: workflow_job (in_progress)
    ING->>ING: Verify X-Hub-Signature-256
    ING->>DO: {repo_id, run_id, job_id, status, action}
    DO->>APP: Event (only if user can see repo_id)

    APP->>GH: GET /runs/{id}/jobs (If-None-Match)
    GH-->>APP: 200 with steps, or 304
    APP->>DB: Upsert run, jobs, steps
    Note over APP: Poll this run every 3–5 seconds for step detail<br/>until a "completed" event arrives

    GH->>ING: workflow_job (completed)
    ING->>DO: Event
    DO->>APP: Event
    APP->>GH: GET /jobs/{id}/logs
    APP->>DB: Store logs on disk, mark job complete
```

## Views

Wireframes (greyscale, no styling yet) live in Paper: [GHA Visualisation → Wireframes](https://app.paper.design/file/01M8F9Q2478JPY64ZQSJV1JWYY/p-1-0). All signed-in views share one layout:
- **Title bar:** breadcrumb and ⌘K search.
- **Sidebar:** org switcher, pinned items, repo → workflow tree.
- **Status bar:** relay connection, last sync, API calls remaining.

Statuses are told apart by symbol and label, not colour alone: ✓ succeeded, ✕ failed, ● running, ○ pending, ⏸ waiting for approval, ⊘ cancelled.

| # | View | Notes |
|---|---|---|
| 01 | Sign in | Read-only promise up front. Link to set a GitHub Enterprise Server URL |
| 02 | Sign in: device code | Code with a copy button, "waiting for approval" with expiry countdown, reopen GitHub |
| 03 | No installations | Per org: install (admins) or copy a request for an admin (members) |
| 04 | Overview | Pinned pipeline cards with mini graphs, recent runs across all repos |
| 05 | Repo | Workflow tabs, filters (branch, event, status, date), runs table |
| 06 | Pipeline run graph | Main view: job graph, matrix groups, approval gate, legend, zoom. Toggle to Timeline |
| 07 | Job detail panel | Steps accordion. A running step shows "Watch live on GitHub ↗" instead of a log (no live logs in the API) |
| 08 | Log viewer | Finished jobs only: step list, search with match count, collapsible groups, error lines highlighted |
| 09 | Multi-workflow pipeline | One box per workflow run, linked by `workflow_run` edges |
| 10 | Manage pinned | Searchable dialog to pin repos and workflows |
| 11 | Settings | Account, server URL, relay status, polling speeds, notifications, theme, local cache |
| 12 | System states | Banners (reconnecting, SAML not supported, rate limit low), "run failed" toast |
| 13 | Command palette (⌘K) | See [Command palette](#command-palette) |
| 14 | Pipeline run timeline | See [Timeline view](#timeline-view) |

Not drawn yet: comparing run attempts, mobile layouts.

## Desktop app

### Auth

- **Sign-in:** GitHub App device flow with a normal github.com account. **SAML SSO isn't supported in v1** (see [Not in v1](#not-in-v1)).
- **Token storage:** the user token and refresh token go in the OS secret store through the core's `SecretStore` trait: `keyring` on desktop (Keychain, Credential Manager, Secret Service), the iOS Keychain or the Android Keystore on mobile.
- **Refresh:** goes through the Token Worker, because refreshing seems to need the client secret. Check this against the current GitHub docs: if refresh works without the secret, drop the Token Worker.
- **Fallback:** turn off token expiry in the GitHub App settings. That removes the Token Worker but is less secure.
- **Prototype shortcut:** borrow the token from `gh auth token`. It can't list GitHub App installations: `/user/installations` only accepts a GitHub App user token and returns `403` otherwise. So until sign-in exists, the repo list comes from `/user/repos`.

### Local storage (SQLite)

| Table | Key | Notes |
|---|---|---|
| `workflow_defs` | `(repo_id, path, sha)` | Parsed YAML, per file. Never changes, so cache it forever. The graph is rebuilt for each run from these files, because two runs on one commit can call different commits of a `@main` workflow |
| `runs` | `run_id, attempt` | Status, conclusion, `head_sha`, event, timestamps |
| `jobs` | `job_id` | Linked to its graph node (matrix/reusable name matching), status, runner |
| `steps` | `(job_id, number)` | Status, conclusion, timestamps |
| `etags` | `url` | The ETag for every endpoint we poll |
| `pipelines` | `id` | Pipeline definitions that join several workflows (see below) |
| `job_stats` | `(repo_id, workflow_path, job_name)` | Rolling duration history (median and p90 of recent successful runs) for timeline estimates. Rebuilt from `jobs` |
| `search_index` | FTS5 virtual table | Repos, workflows, pipelines and runs (number, title, branch, SHA) for the command palette |

Logs are stored as files on disk, keyed by `job_id`.

### Sync engine

- **Webhook events** come in over the relay socket and only tell the app when to fetch. The app then fetches details with the user's token.
- **Adaptive polling** fills the gaps:
  - Runs being watched while in progress: `/runs/{id}/jobs` every 3–5 seconds.
  - Pipelines being watched while idle: every 15–30 seconds.
  - Everything else: every few minutes, or only when the user opens it.
- **Reconciliation:** on start-up and on every socket reconnect, the app polls everything it's watching with ETags to catch any missed events.
- Runs on the core's own Tokio runtime (see [Notes on the core](#notes-on-the-core)), never on GPUI's executor, so mobile can use it too. It writes to SQLite and then sends a change event naming what changed. The desktop app turns those events into GPUI model updates, so views re-render only when something changed.

### Pipelines that span several workflows

A file in a repo (for example `.github/pipelines.yml`) lists which workflows chain together into one pipeline. Like a Concourse pipeline config, it's versioned and reviewed in the repo, and no server is needed to share it. The app also works out links on its own from `on: workflow_run` triggers.

### Mock pipeline

The fixtures and demos come from a sleep-only mock pipeline in this repo (`.github/workflows/mock-*.yml`, plus one reusable workflow in `bojectify/gha-mock-shared-workflows`). It's modelled on a large monorepo deployment pipeline: brand lanes, sharded tests, four environments, two approval gates and about 116 jobs per run. Tests build their GitHub data with typed builders (the `gha-core-testing` crate, a dev-dependency of `gha-core` only) on the typed API models in `gha_core::github::actions`. Two real captures in `crates/core/tests/fixtures/`, saved with `scripts/capture-fixture.py`, are contract tests for those models. See [docs/mock-pipeline.md](docs/mock-pipeline.md).

### Workflow graph

The graph comes from the workflow files at the commits the run used: the run's own file at `head_sha`, plus every reusable workflow in `referenced_workflows` at its recorded `sha`. Files are read through a `Source` trait ("this file at this SHA"). It has an in-memory version for tests and fixture mode, and a GitHub version on the REST client. Parsing uses `serde-saphyr`, which resolves YAML anchors and is built not to panic.

- **Nodes:** one per YAML job, with an id made of YAML job ids (`test-develop/e2e/shard`), never display names.
- **Edges:** come from `needs:`.
- **Calls:** a call to a reusable workflow is a group holding that file's graph. A file that can't be read becomes one unresolved node, and the rest of the run still draws.
- **Matrices:** stay on their node. Written-out matrices are expanded with GitHub's `include`/`exclude` rules. Ones from an expression are marked "only known at run time".
- **Inputs:** plain `${{ inputs.x }}` values are filled in, in names and environments, so each environment's gate reads its own name.

Design: [docs/superpowers/specs/2026-11-29-workflow-graph-design.md](docs/superpowers/specs/2026-11-29-workflow-graph-design.md).

### Graph drawing

GPUI provides low-level painting but no graph or node-layout widgets. Needed:

- A layered (Sugiyama-style) layout, from a crate or written ourselves.
- A canvas that can pan and zoom.
- Nodes for jobs, with matrix jobs grouped together.
- Edges for `needs:` links.

The layout runs in the shared core (see below), so every client gets the same node positions and edge paths and only has to draw them.

### Timeline view

A Gantt-style view of one run, switched to from the graph with the **Graph · Timeline** toggle. It shows the same data laid out against time, which shows what the graph can't: where the time went.

**What it shows:**

- **One row per job** on a shared time axis, with matrix jobs grouped under their parent. A "now" line is drawn while the run is in progress.
- **Queued time** as a light lead-in before each bar, `started_at − created_at` from the jobs API. It shows time spent waiting for a runner, which matters most for self-hosted runners and macOS runners.
- **Running jobs:** solid up to "now", then a dashed extension to the job's usual duration ("2m 06s so far · usually ~2m 40s").
- **Jobs that haven't started:** dashed bars placed by the graph and each job's usual duration. Approval gates are diamonds with no estimate, because a person decides when they pass.
- **Critical path:** the chain of jobs that decides how long the run takes, outlined and labelled.
- **Summary strip:** elapsed time, estimated finish, total job time (jobs run in parallel and each is billed separately), total time waiting for runners, and the critical path.

**Where the numbers come from (all calculated in the core):**

- **Timestamps:** `created_at`, `started_at` and `completed_at` per job come from `/runs/{id}/jobs`, which we already poll. No extra API calls.
- **Estimates:** the median of a job's recent successful runs, from `job_stats`. Match on repo, workflow path and job name, and on matrix values for matrix jobs. With fewer than ~3 past runs, show no estimate rather than a guess. A fresh install has none until history syncs.
- **Critical path:** for finished jobs, walk the `needs:` graph using actual finish times. For jobs still running or not started, use the estimates. Recalculate on every sync, since it can shift as jobs finish.
- **Same result everywhere:** layout positions and critical-path flags go to the UI as plain data, as the graph view does, so desktop and mobile always agree.

### Command palette

⌘K opens a palette for jumping to any pipeline, workflow, run or repo, plus commands for the current view.

- **Scope chips:** All, Pipelines, Runs, Repositories, Commands. Tab switches between them.
- **Results** come back grouped, with the matched characters highlighted. Runs show their status and duration.
- **Keys:** ↵ opens a result in the app. ⌘↵ opens it on GitHub.
- **Commands stay read-only.** Open on GitHub, copy link, jump to the first failed job. Never re-run, cancel or approve.
- **Search is local first, then GitHub (decided).** Local results come from the SQLite FTS5 `search_index` and appear instantly, at no API cost. For results that aren't cached, the palette also searches GitHub after a short pause in typing:
  - While it runs, a **"Searching GitHub…"** row with a spinner sits at the end of the affected group(s).
  - GitHub results merge into their groups as they arrive and are written to the local cache.
  - GitHub has no search for runs across repos, so the GitHub search covers only repo names (`/user/installations/{id}/repositories`) and run numbers or SHAs in known repos. It uses ETags and the normal rate-limit budget.
  - If it finds nothing, the row changes to "Nothing more on GitHub". If the budget is low or the relay is offline, it says why instead of failing silently.
- **What's in the index:** every run the sync engine has seen. Older history only appears once the user has opened that repo or workflow.

### UI toolkit: gpui-kit

The desktop app uses **[gpui-kit](https://github.com/longbridge/gpui-kit)** (Longbridge, Apache-2.0) for everything except the graph canvas and the log viewer. It gives a clean, shadcn-style look with light and dark themes, so v1 needs no design work beyond the canvas and logs. Zed's own `ui` crate is ruled out because of its GPL licence and because it's tied to Zed.

**What it depends on (checked Nov 2026):**

- **Default backend: `gpui-pre`.** These are weekly snapshots of upstream Zed GPUI, published to crates.io with the Zed commit named in each release (for example `0.3.14` = `zed@f126950`, 2026-11-23). gpui-kit pins it exactly (`=0.3.14`), so it trails Zed's `main` by about a week at most. **Current pin:** `gpui-kit = "=0.11.0"` in the root `Cargo.toml`, which resolves `gpui-pre` 0.3.14. (The gpui-kit README still shows older version numbers. Trust crates.io and `cargo tree`.)
- **Optional backend: `gpui-fast`.** Longbridge's experimental, performance-focused **fork** of GPUI. It's opt-in through a feature flag.
- **Why not the official `gpui` crate:** the one on crates.io is still 0.2.2 (Oct 2025), so it's far behind.

**Risks:**

- **One publisher:** every `gpui-pre` release was published by one crates.io account (the gpui-kit maintainer's), and so was `gpui-pre-reqwest`, which gpui-kit also pulls in.
- **Packaging patches (checked for 0.3.14):** the snapshots are Zed's source plus a few labelled patches that let them build from crates.io under the gpui-kit name. There are no hidden changes. The differences from Zed that matter:
  - On Linux, `wgpu` is the crates.io release (30.0.1), which is older than the git commit Zed pins.
  - A few of Zed's exact `=` pins are relaxed. For example, we get `taffy` 0.15.1 where Zed uses 0.15.0.

  Full record: [docs/audits/gpui-pre-0.3.14.md](docs/audits/gpui-pre-0.3.14.md). `scripts/audit-gpui-pre.py` repeats the check at each upgrade.
- **Upstream focus:** Zed declines GPUI changes it considers out of scope for the editor, so gpui-kit could drift toward a fork in future.
- **API churn:** GPUI is pre-1.0, so each gpui-kit upgrade may include API changes.

**How we use it:**

1. **Default backend only.** Don't turn on `gpui-fast`.
2. **Commit `Cargo.lock` and upgrade on purpose,** roughly monthly, not every weekly snapshot. Upgrade gpui-kit and its pinned GPUI together in one PR, with the Zed commit in the PR description.
3. **Build the graph canvas on plain GPUI** (`canvas`, paths, elements), not gpui-kit widgets. Then the most important part of the app depends only on GPUI and survives a change of component library.
4. **Keep gpui-kit use contained in `crates/desktop`.** `crates/core` never depends on GPUI or gpui-kit, so mobile and the core aren't affected.
5. **Add dependency checks to CI:** `cargo-deny` for licences, advisories and allowed sources, and `cargo-vet` (or at least an audit when upgrading) for the single-publisher snapshot crates. Run `scripts/audit-gpui-pre.py` on every upgrade (see [docs/audits/gpui-pre-0.3.14.md](docs/audits/gpui-pre-0.3.14.md#how-to-repeat-this-at-the-next-upgrade)).

## Client platforms

| Platform | Interface | Status |
|---|---|---|
| macOS | GPUI (Metal) | v1 |
| Windows | GPUI (DirectX) | v1 |
| Linux | GPUI (Vulkan, X11 + Wayland) | v1 |
| iOS / iPadOS | SwiftUI on top of the shared Rust core | Later |
| Android | Jetpack Compose on top of the shared Rust core | Later |

GPUI has no official mobile or web support. Pin it to a specific Zed git commit and check platform status before upgrading.

### Shared Rust core with UniFFI bindings

All logic that doesn't depend on the interface lives in one Rust crate. The desktop app uses it directly. iOS and Android use it through Swift and Kotlin bindings generated by [UniFFI](https://mozilla.github.io/uniffi-rs/). The hard parts are written once, and the mobile apps are thin native interfaces.

```
gha-visualisation/
├── crates/
│   ├── core/          # no UI: sync, GitHub client, relay client, YAML → graph, layout, SQLite
│   ├── desktop/       # GPUI app (macOS, Windows, Linux)
│   └── ffi/           # UniFFI wrapper over core → Swift + Kotlin bindings
├── apps/
│   ├── ios/           # SwiftUI app, links the core as an XCFramework
│   └── android/       # Kotlin / Compose app, links the core as .so libraries via JNI
└── workers/           # Cloudflare Workers (ingress, relay, token, push)
```

```mermaid
flowchart TB
    subgraph CORE["crates/core (Rust, no UI)"]
        GHC["GitHub REST client<br/>ETags, rate limits"]
        RLY["Relay WebSocket client"]
        SYN["Sync engine<br/>adaptive polling, catch-up"]
        PAR["Workflow YAML parser<br/>graph + name matching"]
        LAY["Graph layout<br/>layered, Sugiyama-style"]
        STO["SQLite store<br/>rusqlite, bundled"]
        SEC["SecretStore trait"]
    end

    FFI["crates/ffi<br/>UniFFI: async fns + callback interfaces"]
    DESK["crates/desktop<br/>GPUI"]
    IOS["apps/ios<br/>SwiftUI"]
    AND["apps/android<br/>Jetpack Compose"]

    CORE --> DESK
    CORE --> FFI
    FFI -- "Swift bindings + XCFramework" --> IOS
    FFI -- "Kotlin bindings + .so via JNI" --> AND

    DESK -. "implements SecretStore with keyring" .-> SEC
    IOS -. "implements SecretStore with iOS Keychain" .-> SEC
    AND -. "implements SecretStore with Android Keystore" .-> SEC
```

#### What lives where

| Concern | Core (Rust) | Implemented by each platform |
|---|---|---|
| GitHub API, ETags, rate-limit budgeting | ✅ | |
| Relay WebSocket and catch-up | ✅ | |
| Workflow YAML → graph, matrix and reusable-workflow name matching | ✅ | |
| Graph layout (node positions, edge paths) | ✅ | |
| Timeline layout, duration estimates, critical path | ✅ | |
| Search index and ranking (command palette) | ✅ | |
| SQLite cache | ✅ | |
| Storing secrets | Trait only | Keychain / Credential Manager / Secret Service (desktop, via `keyring`), iOS Keychain, Android Keystore |
| Sign-in browser step | Device flow logic | Open the browser: system browser on desktop, `ASWebAuthenticationSession` on iOS, Custom Tabs on Android |
| Drawing, gestures, navigation | | GPUI / SwiftUI / Compose |
| Push notifications | | APNs / FCM registration |

#### Notes on the core

- **Async:** the core runs its own Tokio runtime. UniFFI turns its async functions into Swift `async` functions and Kotlin coroutines.
- **Platform services through callbacks:** UniFFI callback interfaces let each platform pass in its own implementations (`SecretStore`, a logger, a network-status reporter). The core never depends on platform-specific crates such as `keyring` directly.
- **Data across the boundary:** the core sends interfaces plain data, such as a `PipelineSnapshot` with nodes, edges, positions and status, plus a change stream. The interfaces never call the GitHub API themselves.
- **Mobile-safe dependencies:** use `reqwest` with `rustls` (not OpenSSL), `tokio-tungstenite`, `rusqlite` with the `bundled` feature, and `serde` (with `serde_json`) for API types. All of them cross-compile to `aarch64-apple-ios` and the Android targets.
- **Build tooling:**
  - iOS: `cargo` per target, then `xcodebuild -create-xcframework`, shipped as a Swift package.
  - Android: `cargo-ndk` producing `jniLibs`, plus the generated Kotlin.
  - CI builds both on every core change.

### Mobile-only concerns

- **Background updates:** iOS and Android close WebSockets once the app is in the background, so live updates only work while the app is open. Alerts such as "pipeline failed" or "approval needed" need push notifications.
- **Push Worker:** an extra Cloudflare Worker that stores device tokens in D1 or Durable Object storage. The relay Durable Object sends a push through APNs or FCM (HTTP v1) when an event matches a user's subscription.
- **Privacy in push payloads:** don't put repo or workflow names in the push itself, or they pass through Apple and Google. Send an empty push instead. The app fills in the details using its own token: on iOS a Notification Service Extension fetches them, on Android a data message wakes the app to do it.
- **Access checks for push:** check the user's access to the repo when they subscribe, and again regularly. Drop any subscription the user can no longer see.
- **Sign-in on mobile:** the device flow works, but the web flow through `ASWebAuthenticationSession` or Custom Tabs feels better. The code exchange goes through the Token Worker, which already holds the client secret.

## Hosted side (Cloudflare)

### Ingress Worker

1. Check `X-Hub-Signature-256` against the webhook secret. Reject anything that fails.
2. Handle `installation` / `installation_repositories` events by updating the installation record in a small KV namespace.
3. Reduce `workflow_run` / `workflow_job` payloads to `{installation_id, repo_id, run_id, run_attempt, job_id, status, conclusion, action}`. Including the job's steps array saves clients an API call, at the cost of moving more data through the relay.
4. Pass the event to the Durable Object for that installation (`idFromName(installation_id)`).

### Relay Durable Object

- Clients connect with `?installation=<id>` and present their user token.
- Access list: `GET /user/installations` plus the repos for that installation, cached for about 5 minutes per connection. **The token is never stored.**
- Hibernation keeps idle sockets almost free.
- An optional in-memory buffer of the last N minutes of events lets a reconnecting client catch up. If an event is lost, the client's reconciliation recovers it.

### Data stored on the server

- The installation list (installation id, account login). It can be rebuilt from the GitHub API.
- **Only once mobile ships:** push device tokens and each user's subscriptions (repo and workflow ids) in D1 or Durable Object storage.
- Nothing else: no runs, logs, code or GitHub tokens.

## Ways to deploy

| Mode | Who | How |
|---|---|---|
| **Single organisation** | One org on github.com | Register a private GitHub App on that org and deploy the Workers to its own Cloudflare account (or ours) |
| **Free product (SaaS)** | Many orgs on github.com | One public GitHub App and one shared Cloudflare deployment |
| **Self-hosted** | GitHub Enterprise Server customers | The relay packaged as a single container. The app manifest flow registers their own GitHub App in one click. The desktop app has a setting for which server to connect to |

## Estimated costs (free product)

| Item | Estimate |
|---|---|
| Cloudflare Workers paid plan | ~$5/month base, which covers millions of requests. Check current pricing for Durable Objects and KV |
| Webhook volume | About 4–5 events per job. A busy org running 10k jobs/day sends about 50k events/day |
| Apple Developer Program | $99/year to sign and notarise the Mac app |
| Windows code signing | Needed for the Windows build (certificate or Azure Trusted Signing) |
| Google Play developer account | $25 one-off, only once Android ships |
| Linux packaging | No fee. Ongoing upkeep for AppImage / Flatpak |
| Domain and privacy policy | Needed for the GitHub Marketplace listing (free for free apps) |

## Not in v1

- **SAML SSO, and orgs that enforce it (including Enterprise Managed Users).** When an org enforces SAML, a user's token only works there while they have an active SAML session. Otherwise requests to that org fail with `403` and an `X-GitHub-SSO` header. v1 doesn't handle this. As a minimum, catch that `403` and show "this organisation requires SAML SSO, not supported yet" rather than a generic error or a silently missing org. Supporting it later means reading the `X-GitHub-SSO` header and showing a "Re-authorise for {org}" prompt that opens the link it contains.
- **Live log streaming** (needs self-hosted runners that send their output to us).
- **Mobile apps and push notifications** (see [Client platforms](#client-platforms)).

## Open questions

- Can a user token from the device flow be refreshed without the client secret? This decides whether the Token Worker is needed.
- Can we reliably match API job names back to YAML job ids for nested reusable workflows and dynamic matrices?
- Should the relay forward the job's steps array to save client API calls, or send only the minimal event?
- Do we want live logs from self-hosted runners (v2+)?
- Which layout crate should the core use, or do we write the layered layout ourselves? It has to compile for mobile targets too.
- Can gpui-kit's editor component work as a read-only log viewer (ANSI colours, 100k+ lines, folding), or do we build our own?
- How should timeline estimates be calculated: median of the last N successful runs, or weighted towards recent runs? And how many runs before an estimate is shown?
- How far back should the first sync go for a newly pinned workflow? This sets how quickly estimates and palette search become useful, and what it costs in API calls.
