# Product Requirements
## How the finished program is used

**Status:** requirements stated by the author (2026-12-05), recorded in one place before work continues.  
**Scope:** applies to the **final program**. The engine steps (identity, parser, storage) continue unchanged; this document constrains how they are finally delivered.  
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

## 2. What these requirements change

* ARCHITECTURE §2.9 already describes an Axum local API with a UI that is a client of it. This document makes that the **primary and only delivery surface** for end users, and moves it earlier: the setup screen (vault path, Ollama detection) is part of the first runnable program.
* SOURCE_CONTRACT §10 lists a `nie-cli` composition-root crate. Its job (wiring identity, storage and parsing, reading configuration) stays; its **face** becomes the local web server. Whether the crate keeps the name `nie-cli` or becomes `nie-app` is an open naming decision (§4).
* Milestone 0 step C ("`nie-storage` and `nie-cli`") is read as "`nie-storage` and the composition root that serves the browser UI".
* The contract's guarantees are unchanged and bind the UI too: the vault is read-only (R1), NIE's data lives outside every vault root (R2), nothing leaves the machine unless explicitly configured (ARCHITECTURE §9).

## 3. Proposed design (needs the author's decision)

**Start-up**
1. One binary. Running it binds to **loopback only** (`127.0.0.1`), on a fixed default port with an automatic fallback if it is taken, and opens the page in the default browser.
2. On Termux/Android the browser is opened with `termux-open-url` when `termux-api` is installed; if no opener is available the program prints the address. Never fails because a browser could not be opened.

**First-run setup page**
3. **Vault path.** A browser cannot read an absolute path from the user's disk, so the server offers a small folder browser (it lists directory names only, starting from the home directory) next to a text field. The chosen path is validated on the server: it exists, it is a directory, it is readable, and it is **not inside NIE's own data directory** (R2). The page shows what a scan would see (file count, ignored folders) before the user confirms. Listing directories never reads file contents.
4. **Ollama.** The server probes `OLLAMA_HOST` if set, otherwise `http://127.0.0.1:11434`, by asking for the installed models (`GET /api/tags`), and shows: the address it used, whether it answered, and the model list with sizes. If nothing answers, the page says so plainly and offers **Retry** and an optional advanced field for a different address. Ollama is **optional**: with no model the engine is fully usable (README principle 5).
5. **Privacy.** If the detected Ollama address is not loopback, the page shows a clear warning that note text would leave this machine, and requires an explicit confirmation before any model call (ARCHITECTURE §9, "what leaves this machine?").
6. The chosen vault path and Ollama choice are stored in NIE's own configuration, outside the vault.

**Technology**
7. Axum for the local API (already in ARCHITECTURE). The UI is plain HTML, CSS and a little JavaScript **embedded in the binary**: no npm, no bundler, no separate front-end build. This keeps it buildable on Termux and matches the author's preference for minimal UX.
8. The same API serves everything the UI shows, so the UI never contains business logic (ARCHITECTURE §2.9).

## 4. Open questions

1. **Aegis code.** The Aegis repository is public and MIT-licensed, so nothing has to be pasted. Its relevant parts (read on 2026-12-05): Axum 0.7 with a route table in `src/web/mod.rs`; the browser is opened with the `open` crate (`open::that(&url)`) unless `--cli` is passed; one embedded page `static/index.html`; model discovery `fetch_ollama_models` in `src/selection.rs`, which calls `GET {base}/api/tags` and returns model names; `src/provider/ollama.rs` (126 lines); `/api/provider` and `/api/models` endpoints. Gaps to fix when reusing, not to copy: the discovery call has **no timeout** (an unreachable address would hang the page), it returns **names only** (no size), a failure is indistinguishable from "no models", and `open::that` relies on `xdg-open`, which Termux usually lacks (see §3 item 2). Still to decide: reuse by copying those parts into a NIE crate, or write the equivalent fresh.
2. **Crate name:** the composition root is built as `nie-app` (DEC-011, proposed); renaming it is cheap if another name is preferred.
3. **Port policy:** fixed default with fallback (proposed), or random every run.
4. **More than one vault.** `SourceRootId` already allows several roots. Does the first release need a vault chooser, or exactly one vault?
5. **Language of the UI.** Persian, English, or both; right-to-left layout for Persian text is required if Persian is shown.

## 5. What this does not change

* The order of engine work: identity (step B2), the parser (B3), storage (C) come first, because the browser UI is only useful on top of them.
* Any contract invariant, decision (DEC-001 to DEC-008) or test.
