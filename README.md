# GSICM

A local satellite acquisition and Sanchez composition manager for Windows. React dashboard, TypeScript/Node backend, SQLite persistence, and a user-provided `bin/Sanchez.exe`.

## Start

Manually upload the Sanchez distribution into `bin/`, including `Sanchez.exe` and its supporting files and resources. The `bin/` directory is ignored by Git and is not included in GitHub pushes.

The Rust migration is in progress. The current launcher still runs the Node/React application; Rust models and a compatible SQLite store are being introduced incrementally. Run `cargo test --lib` to test the Rust migration slice.

Install **Node.js 24 or newer**, then double-click `Start-GSICM.cmd`. The launcher installs locked dependencies if needed, builds the dashboard, starts a hidden local server, and opens **http://127.0.0.1:3210**. Processing continues after the browser closes. It is not installed as a Windows startup service.

For a visible server with diagnostic logs:

```powershell
npm ci
npm run build
npm start
```

Press Ctrl+C to stop a foreground server. For a launcher-started server, use `Stop-GSICM.ps1`.

For frontend development, run `npm start` and `npx vite` in separate terminals. Vite proxies `/api` to the local backend. `npm run build` checks TypeScript and generates `dist/`.

## Login

Login is optional for the local dashboard. To enable it for launcher starts, run:

```powershell
.\Set-GSICM-Password.ps1
.\Stop-GSICM.ps1
.\Start-GSICM.ps1
```

The launcher stores the password in a local, git-ignored `.gsicm-password` file and passes it to the server as `GSICM_PASSWORD`. To disable login again, run:

```powershell
.\Set-GSICM-Password.ps1 -Clear
.\Stop-GSICM.ps1
```

For foreground or service-style starts, set `GSICM_PASSWORD` in the process environment before running `npm start`.

## First run

The five regional source entries are **disabled placeholders**. Public sample feeds inspected so far contain annotations or enhanced colours and are unsuitable for the chosen clean-imagery policy. See [feed verification notes](docs/FEEDS.md). No live global composite is claimed or fabricated.

Configure sources, test and inspect previews, confirm clean full-disc geometry, then enable and retest. Edit the map/globe profiles to select required sources and enable scheduling. “Run now” follows the same strict source requirements as scheduled runs.

HTTP templates support `{YYYY}`, `{MM}`, `{DD}`, `{DDD}`, `{HH}`, `{mm}`, `{ss}` in UTC. FTP/FTPS lists directories and S3 lists bucket prefixes; both support date templates. FTPS uses explicit TLS on port 21 unless a port is specified. Only anonymous access is supported. Regex capture group 1 must hold an observation timestamp in compact UTC, ISO UTC, or year/day-of-year format. A `latest.jpg` filename alone is insufficient.

Source tests validate decoding, dimensions, and timestamp compatibility. Visual cleanliness and satellite geometry require operator confirmation; software cannot infer them from dimensions alone. Missing or out-of-tolerance inputs fail the job without publishing a partial composite. Output details list the actual included observations and attribution.

## Dashboard

Overview puts the latest imagery beside current activity and setup issues. Use **New profile** to create a map, globe, or full-disc profile. Jobs and Files support search and filters; job logs can follow new output automatically. Configuration forms keep unsaved changes while data updates.

Use **View progress** during a stitch to see each satellite input's status, observation time, and preview. The progress view shows elapsed time, time in the current stage, and recent process activity; skipped or failed inputs include expandable explanations. You can refresh progress or cancel the stitch from this view, then open the latest composite after a successful run.

Open an overview image to zoom and pan, inspect source times and offsets, browse retained composites, and play them in sequence. New composites offer attributed and map-only downloads, plus a JSON source-details file. The optional map coverage guide estimates satellite visibility from nominal geostationary geometry; it does not show actual blend seams or account for source cropping. Older composites remain viewable but do not have map-only exports or coverage guides.

State, visible files, and open job logs refresh every four seconds, and immediately when the browser reconnects or returns to the foreground. The connection indicator shows freshness; temporary failures retain the last successful data and retry automatically. Dashboard navigation uses bookmarkable URL fragments.

## Defaults and files

- Poll every 10 minutes; target the previous completed interval boundary; accept observations within ±30 minutes.
- Map and globe at 4 km, JPEG, globe centred at 180°; bundled underlay, configurable colour controls.
- One compositor at a time. Downloads use temporary files, bounded retries, size limits, and timeouts. Queued/running jobs become interrupted after a restart.
- Retain successful composites until deleted in Files, a two-hour acquisition cache, and seven days of job history/logs. Retained composites include both attributed and map-only images, so storage use grows over time. Cache cleanup waits while processing or source testing is active. File cleanup is confined to manager-owned directories.
- State lives in `data/manager.sqlite`; cache, work files, and outputs live beneath `data/`. Preserve this directory to keep configuration. `GSICM_DATA_DIR` overrides it for isolated instances/tests. `PORT` overrides port 3210.
- The web server listens on loopback only. Optional password login is for local dashboard access, not remote/public deployment.

## API

`GET /api/state` returns configuration, blockers, job summaries without logs, and output metadata without filesystem paths. It includes `locked`, `testingSourceIds`, and `canRunJobs` so clients can explain operation availability; jobs may still be queued while another job runs. `PUT /api/sources/:id`, `PUT /api/profiles/:id`, and `PUT /api/settings` validate JSON configuration. `POST /api/sources/:id/test` retrieves and checks a sample. `POST /api/profiles/:id/run` queues work; `POST /api/jobs/:id/cancel` cancels it. `GET /api/jobs/:id` includes logs; `/api/images/:id` and `/api/outputs/:profileId` serve preview/output files. Configuration edits are locked while tests or jobs are active.

## Validation

```powershell
npm run build
npm test
npm run test:refresh
npm run test:ui
npm run smoke
```

Unit/integration tests cover HTTP, FTP, certificate-verified FTPS, anonymous paginated S3, timestamps, invalid images, retries, cancellation, recovery, cleanup, and API validation. Smoke tests require the manually supplied Sanchez distribution in `bin/` and run it for both projections against explicitly synthetic full-disc fixtures in temporary storage. Refresh tests exercise polling, timeout/recovery, request races, live logs/images/files, session expiry, and unsaved drafts using mocked browser requests. Browser workflow tests use an isolated database and synthetic imagery; install Chromium with `npx playwright install chromium` if needed.

Raw scientific decoding is supported for the verified public GOES-18/19, GK-2A, and Himawari-9 products. Meteosat Europe/Africa and Indian Ocean coverage remain setup blockers because no clean, account-free, timestamped feed has been verified. Provider credentials, live feed guarantees, polar cloud observations, historical archives, and OS startup integration remain outside this release.

Meteosat-9 Indian Ocean IR10.8 imagery is supported through the `eumetview-iodc` preset. The manager downloads the latest EUMETView observation within the profile time tolerance and reprojects its geographic image to the Sanchez satellite grid using the existing decoder environment. It is a rendered infrared visualization; see [feed verification](docs/FEEDS.md) for tested access and coverage limits.
