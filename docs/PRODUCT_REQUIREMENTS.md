# Product Requirements
## How the finished program is used

**Status:** requirements stated by the author (2026-12-05 and later), recorded in one place.  
**Scope:** applies to the **final program**. The engine steps (identity, parser, storage, composition root) are built; this document constrains how they are delivered to the user.  
**Marking:** *Stated* items were said by the author. *Proposed* items are Claude's reading of how to meet them and need his decision.

---

## 1. Stated requirements

| ID | Requirement | Source |
|---|---|---|
| UI-1 | The final program **opens in the browser**, the way the author's Aegis project does. Running it starts a local server and opens the page. | stated |
| UI-2 | The user works **in the browser**, not in a command line. A CLI is not a delivery goal ("let us not get stuck on a CLI"). | stated |
| UI-3 | The program **asks the user for the vault address** (the folder path) in the browser. | stated |
| UI-4 | The program **finds the Ollama address and the list of Ollama models by itself** and **shows them in the browser**. The user is not asked to type them. | stated |
| UI-5 | The author may supply the **Aegis code, specifically its model part** (Ollama integration), for reuse. | offered |
| UI-6 | Settings are opened by a **gear icon**, as in Aegis. | stated |
| UI-7 | The settings contain **at least**: (a) the **active model**, shown, with a way to **choose among the Ollama models**; (b) the **port**, changeable; (c) the **vault folder address**; (d) the **interface language**, English or Persian. | stated |
| UI-8 | The program is **bilingual**: English and Persian. | stated |
| UI-9 | The vault **folder path can be changed from the browser at any time**, and every operation then runs on the folder that is set. A vault has many folders and the scan walks all of them, so what matters is the **path**. | stated |
| UI-10 | While a scan is running, the folder **cannot** be changed. | stated |
| UI-11 | There is a **Stop** button that stops a running scan. | stated |
| UI-12 | The program has a **backend that handles background work** and links the web interface to the Rust program: long operations run as jobs in the backend, and the page starts, observes and controls them. | stated |
| UI-13 | There is a button to **start (activate) or pause** the analysis process. | stated |
| UI-14 | While a job is running, changing the **Ollama model, the folder or the language** is **locked**, or refused with a message. The user must **stop** first. | stated |

## 2. What these requirements change

* ARCHITECTURE §2.9 already describes an Axum local API with a UI that is a client of it. This document makes that the **primary and only delivery surface** for end users. The setup screen and the settings panel are part of the first runnable program.
* The composition root is `nie-app` (DEC-011, proposed). The browser step adds two crates: `nie-ollama` (finding Ollama and its models) and `nie-server` (the local web server, the embedded UI and the `nie` binary). `nie-app` gains a persisted **settings** model that both use.
* The contract's guarantees are unchanged and bind the UI too: the vault is read-only (R1), NIE's data lives outside every vault root (R2), nothing leaves the machine unless explicitly configured (ARCHITECTURE §9).
* The **active model is stored and shown, but nothing in the engine uses it yet**: analysis features that call a model come later. Selecting a model now only records the choice.
* **Long work runs in the backend, not in a request.** Ingesting a vault becomes a **job** that can be started, paused, resumed and stopped, and whose progress the page reads (UI-11 to UI-13). That needs cooperation points inside the scan and parse steps; see §3, *Jobs, control and locking*, and DEC-013.

## 3. Proposed design (needs the author's decision)

**Start-up**
1. One binary, `nie`. Running it binds to **loopback only** (`127.0.0.1`) on the configured port (default `7878`). If the port is taken it says so and offers the next free one; it never exits silently. It opens the page in the default browser.
2. On Termux/Android the browser is opened with `termux-open-url` when `termux-api` is installed, otherwise with the system opener if there is one; if none works the program prints the address. It never fails because a browser could not be opened.

**First-run setup page**
3. **Vault path.** A browser cannot read an absolute path from the user's disk, so the server offers a small folder browser (it lists directory names only, starting from the home directory) next to a text field. The path is validated on the server: it exists, it is a directory, it is readable, and it is **not inside NIE's own data directory** (R2). The page shows what a scan would see before the user confirms. Listing directories never reads file contents.
4. **Ollama.** The server probes the configured address, then `OLLAMA_HOST`, then `http://127.0.0.1:11434` and `http://localhost:11434`, by asking for the installed models (`GET /api/tags`) **with timeouts**. It shows which address answered, the model list with sizes, and, when nothing answers, each address tried and why it failed (refused, timed out, HTTP error, malformed answer). It offers **Retry** and an advanced field for another address. Ollama is **optional**: the engine is fully usable without a model.
5. **Privacy.** If the Ollama address is not loopback, the page shows a clear warning that note text would leave this machine and requires an explicit confirmation before any model call (ARCHITECTURE §9).

**Settings panel (gear icon, UI-6, UI-7)**
6. A gear icon in the page header opens the panel. In right-to-left mode it sits on the left, mirrored with the rest of the layout. Sections, all required by UI-7:
   * **Model:** the active model (name, size) and a list of the discovered Ollama models to choose from; a refresh button; the Ollama address in use. The choice is saved at once.
   * **Port:** a number field. It is validated (1024 to 65535, and free); changing it restarts the listener on the new port and moves the page to the new address.
   * **Vault folder:** the current folder path and the folder browser of item 3. A change applies at once (UI-9) unless a job is running (UI-10).
   * **Language:** English or Persian (UI-8). The change applies at once, without a reload.
7. Settings are stored in a file in NIE's own data directory, outside the vault, and are validated on load and on save. A corrupt file never silently overwrites the user's settings: defaults are used, a warning is shown, and nothing is written until the user changes something.

**Bilingual interface (UI-8)**
8. Every user-visible string comes from one of two catalogs, English and Persian, embedded in the binary. Persian sets `dir="rtl"` and `lang="fa"` on the page, and the layout mirrors. A missing key falls back to English and is reported by a test, not at run time: a test fails if the two catalogs do not have exactly the same keys. File names, paths, model names and code stay left-to-right inside right-to-left text.
9. The first-run language follows the browser's `Accept-Language`; an explicit choice in the settings always wins and is remembered.

**Jobs, control and locking (UI-9 to UI-14)**

A. **The backend runs jobs.** One job at a time. Today the job is the **analysis pipeline** that exists: scan the folder, match identities, parse what is new, store everything. Later model-based stages join the same job and the same buttons. The page never does the work: it asks the backend to start, pause, resume or stop, and reads its status.

B. **States and buttons.** `Idle`, `Running`, `Paused`, `Stopping`, then the outcome `Finished`, `Stopped` or `Failed`. **Start** begins a job on the folder that is currently set; **Pause** holds it; **Resume** continues it; **Stop** ends it. Progress is shown per phase: files found while scanning, files parsed out of the total, then saving.

C. **What Stop and Pause guarantee.**
   * **Stop discards what is not yet saved.** The scan is saved in **one short transaction at the very end** (contract P3), so a stopped job leaves the store exactly as it was (new contract rule P4). The page says "stopped, nothing was changed".
   * If Stop arrives after saving has begun, the save completes and the result says so ("finished; the stop arrived too late"). A save is never cut in half.
   * **Pause** holds the job between files, during the scan and the parse. A paused job holds no database transaction open and keeps no lock on the vault.
   * Closing the browser does not stop a job; reopening the page shows its status. If the program itself exits, the unsaved work is lost and nothing partial exists.

D. **Locking (UI-14).** While a job is `Running`, `Paused` or `Stopping`, these cannot change: the **Ollama model** and address, the **vault folder**, the **language**, and, proposed, the **port** (restarting the listener would cut the connection that controls the job). The controls are disabled with the reason shown, **and** the server refuses the change with a message ("Stop the running analysis first"). The server is authoritative; the disabled controls are a courtesy.

E. **The folder is a path.** The canonical path identifies a vault. Setting a path equal to the folder of a vault already known switches to that vault, history kept; a new path starts a new vault. The scan always walks the folder and everything beneath it. If the folder that is set has disappeared, a scan fails without changing anything and the page offers **"same vault, moved here"** (history kept) or **"a different vault"**.

**Technology**
10. Axum for the local API (already in ARCHITECTURE). The UI is plain HTML, CSS and a little JavaScript **embedded in the binary**: no npm, no bundler, no separate front-end build. This keeps it buildable on Termux and matches the author's preference for minimal UX.
11. The Ollama client is a small blocking HTTP client over plain `http`, written on the standard library (DEC-012): Ollama is local, so no TLS stack and no HTTP framework are pulled in. A library (`ureq`) was tried first and rejected: through its URL handling it required an ICU stack that needs Rust 1.88, above the workspace minimum of 1.85. Talking to Ollama over `https` is not supported in the first release.
12. The same API serves everything the UI shows, so the UI never contains business logic (ARCHITECTURE §2.9).

## 4. Open questions

1. **Aegis code.** The Aegis repository is public and MIT-licensed, so nothing has to be pasted. Its relevant parts (read on 2026-12-05): Axum 0.7 with a route table in `src/web/mod.rs`; the browser is opened with the `open` crate (`open::that(&url)`) unless `--cli` is passed; one embedded page `static/index.html`; model discovery `fetch_ollama_models` in `src/selection.rs`, which calls `GET {base}/api/tags` and returns model names; `src/provider/ollama.rs`; `/api/provider` and `/api/models` endpoints. Gaps to fix, not to copy: the discovery call has **no timeout**, it returns **names only**, a failure is indistinguishable from "no models", and `open::that` relies on `xdg-open`, which Termux usually lacks. Proposed: write `nie-ollama` fresh with Aegis as the reference, unless the author prefers copying specific parts.
2. **Crate names:** `nie-app` (DEC-011), plus `nie-ollama` and `nie-server`. Renaming is cheap.
3. **The language is locked while a job runs**, as stated, although it only changes the display. Implemented as stated; say if it should stay changeable.
4. **More than one vault.** `SourceRootId` already allows several roots. Does the first release need a vault chooser, or exactly one vault?
5. **Where NIE keeps its data by default** (database, blobs, settings). Proposed: the platform data directory (on Termux `~/.local/share/nie`), overridable with `NIE_DATA_DIR`, never inside a vault.
6. **Default port.** Proposed `7878`.
7. **Use of the active model.** Stored and shown now; consumed by later analysis features. Acceptable?
8. **Port during a job.** Proposed: locked too (restarting the listener would cut the connection that controls the job).
9. **Stop during the final save.** Proposed: the save completes and the result says the stop arrived too late; a save is never interrupted.
10. **What "analysis" is today.** The only process that exists is scan, identity, parse and store. Start and Pause control that now; model-based analysis will join the same job later. Acceptable?

## 5. What this does not change

* The order of engine work: identity, parser, storage and the composition root are built; the browser step sits on top of them.
* Any contract invariant, decision (DEC-001 to DEC-011) or test.
