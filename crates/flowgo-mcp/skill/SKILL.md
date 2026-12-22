---
name: flowgo
description: Use flowGo MCP to search files, folders, document contents, apps and bookmarks across this Windows PC via its instant index, or operate flowGo itself (settings, theme, shortcuts, home layout, search behavior, managed apps, aliases and favorites). Prefer over find, dir /s, Get-ChildItem -Recurse or slow disk scans for full-disk, cross-drive, large-directory, Office/PDF OCR, duplicate, history, size/date or pinyin searches. Triggers: 找文件, 文件在哪, 全盘搜索, 跨盘搜索, 大文件, 最近修改, 变更历史, 重复文件, 搜索文档, PDF搜索, 拼音找文件, 查应用, 查书签, flowGo 设置, 改主题, 改快捷键, 管理收藏, 管理别名, 隐藏应用.
---

# flowGo

flowGo maintains a live local index across all authorized drives and folders on this Windows PC and exposes both instant search and controlled desktop management through the `flowgo` MCP server.

## When to use flowGo

- **Wide-scope & instant search**: Prefer `flowgo` MCP tools over shell scans (`find`, `dir /s`, `Get-ChildItem -Recurse`) for full-disk, cross-drive, multi-folder, user-directory (Desktop, Downloads, Documents), or large-directory lookups, file/folder counts, size audits, recent files, and installed app or bookmark title lookups.
- **Capabilities beyond built-in project tools**: Even inside the current workspace, use `flowgo` when you need Office/PDF content search (including OCR of scanned PDF pages), SHA-256 duplicate detection, index change history (`created`/`modified`/`renamed`/`moved`), Chinese pinyin/initial name matching, or instant tree/size rollups. Keep using the agent's built-in tools for routine small-scope code editing and reading inside the active repo.
- **Operating flowGo itself**: Use the management tools to inspect and update flowGo preferences, rename or hide/restore managed apps, manage ordinary app aliases, organize home favorites, and diagnose index/MCP status.

## Before you start

- Only tools enabled by the user appear in the tool list. If a required tool is missing, tell the user to enable it in **flowGo → Settings → MCP → Edit permissions**. Do not silently fall back to a slow disk scan.
- Every file path must lie inside an authorized root. Call `list_volumes` or `get_index_status` (or `server_diagnostics`) first when you need to discover authorized drives/folders or when a path returns `PATH_DENIED`.
- If the `flowgo` server is disconnected, tell the user to start the MCP service in flowGo and reload the client.

## Pick the right tool

### Search, inspect & analyze (read-only)

| Need | Tool |
|---|---|
| Search across all authorized roots by name/path/filters | `search_everywhere` |
| Search inside a specific folder (supports `content:` suffix) | `search_in_folder` |
| Count matches without returning paths | `count` |
| List direct children of a folder | `list_folder` |
| Folder tree or total logical size (`max_depth` 1..64) | `get_folder_tree`, `get_folder_size` |
| Most recently modified files under a folder | `search_recent` |
| Track created, modified, renamed or moved files | `index_changes` |
| Metadata of a single indexed path | `get_file_info` |
| Regex text/code search across files | `grep` |
| Search inside PDF (text + OCR), Office (`.docx`/`.xlsx`/`.pptx`/`.odt`) & text docs | `search_documents` |
| Read a plain text file by line range or tail | `read_file` |
| Find exact duplicate files (size + SHA-256) | `find_duplicates` |
| Look up visible installed app or browser bookmark titles | `search_apps`, `search_bookmarks` |
| Check authorized drives, indexed roots or MCP health | `list_volumes`, `get_index_status`, `server_diagnostics` |

### Operate flowGo itself (management)

| Need | Tool |
|---|---|
| Read current settings, allowed values and `version` | `get_settings` |
| Atomically update one or more flowGo settings | `update_settings` |
| Find included or hidden apps (`app_id`, display name, aliases) | `list_managed_apps` |
| Rename an app's display name or hide/restore it | `set_app_display` |
| Add, rename or remove an ordinary single-target alias | `set_app_alias` |
| List home favorites with 1-based positions and availability | `list_favorites` |
| Add, remove or reorder a favorite on the home screen | `set_favorite` |

## Query syntax & wide-scope search

Combine terms in `pattern` with spaces (AND), `|` (OR), `<…>` (grouping), `!` (NOT) and `"..."` (exact phrase):

- **Drive/root & path scope**: Start with `@f` / `@alias` (e.g. `@f ext:rs`) or an absolute path prefix (`C:\Users\name\Downloads\ *.pdf`); use `path:src\config` or `!path:node_modules` to match or exclude path fragments.
- **Name matching**: Wildcards `report*.docx`, `<*.docx | *.pdf>`; exact modifiers `case:README` (case-sensitive), `ww:main` (whole word), `wfn:Cargo.toml` (whole filename), `regex:^main\.rs$`.
- **Chinese pinyin**: `py:xiangmu` (full pinyin), `pysx:xm` (pinyin initials).
- **Categories & extensions**: `ext:pdf`, `ext:jpg;png`, plus `file:`, `folder:`, `pic:`, `audio:`, `video:`, `doc:`, `zip:`, `exe:` (optionally followed by a name, e.g. `pic:banner`, `doc:2026`).
- **Size & dates**: `size:>100mb`, `size:<=50kb`, `size:1kb..2kb` (`b`/`k`/`kb`/`m`/`mb`/`g`/`gb`); `dm:today`, `dm:yesterday`, `dm:last7days`, `dm:lastweek`, `dm:2026-12-01..2026-12-15` (use `dc:` for creation date).
- **Inline text predicate** (`search_in_folder` / `count` only, requires content grant): Put a positive `content:keyword` or `content:"exact phrase"` at the end of `pattern`. Never use `content:` in `search_everywhere`, `exclude` or `filter`.

Examples:
- Largest files across all drives: `search_everywhere` with `pattern: "size:>100mb"`, `sort: "size"`, `descending: true`.
- Recent spreadsheets excluding temp/build folders: `ext:xlsx dm:last7days !path:Temp !path:node_modules`.
- Cross-drive content/document/duplicate sweep: Call `get_index_status` to list all ready roots, then run `grep`, `search_documents`, `find_duplicates` or `get_folder_size` per root and merge results.

### Search tips & tool options

- `search_everywhere` and `search_in_folder` support `sort` (`name`, `path`, `size`, `modified`, `created`) and `descending`.
- Enabling `match_case`, `match_whole_word` or `match_regex` treats the entire `pattern` as a plain filename text/regex (disabling `@alias` and query syntax). Use inline `case:`, `ww:`, `regex:` when combining with other filters.
- For `grep`, narrow candidates with `filter` (e.g. `ext:rs;toml dm:last7days`) and pick `output_mode` (`content`, `filesWithMatches`, `count`), `context_lines` (0..5), `case_insensitive` and `head_limit`.
- For `read_file`, use either `start_line` + `max_lines` or `tail_lines` (never both); set `line_numbers: true` when citing lines.
- For `search_documents`, supported formats include `.pdf` (first 512 pages text + local OCR on up to 8 textless pages, returning `page` and `source`=`text`/`ocr`), `.docx`, `.xlsx`, `.pptx`, `.odt` and common text/code files.
- For `index_changes`, filter by `action` (`created`, `modified`, `renamed`, `moved`, `any`), `path`, `name`, `since`/`until` (RFC 3339). Querying `deleted` returns `HISTORY_UNAVAILABLE` because removed paths are never disclosed.
- Check `truncated`, `partial`, `next_offset` and `truncated_reason` before concluding. Use `count` first on large scopes, set `max_results`, and exclude noisy trees (`node_modules`, `target`, `.git`).
- `query` and `search_everywhere` `pattern` require at least 2 characters. Index updates arrive within ~1 second; retry briefly for brand-new files.

## Operating flowGo itself

### Safe write workflow

1. **Read first**: Call `get_settings`, `list_managed_apps` or `list_favorites` to inspect current state, allowed options and `version`.
2. **Preview before applying**: Pass the latest `version` and `dry_run: true` first. Review `changes` and `requires_approval` (show the user before applying impactful changes), then call again with `dry_run: false`.
3. **Track versions & refresh**: Reuse the new `version` returned by each write. After `set_favorite`, re-read `list_favorites` if further position edits are needed.
4. **Desktop approval**: Changes to `shortcut`, `autostart`, `no_history`, `windows`, `window_scope`, and all `set_app_alias` writes prompt the user in flowGo (30 s timeout). Allow at least 35 seconds and tell the user to confirm in flowGo.
5. **Conflicts & rejections**: On `VERSION_CONFLICT` or `SETTINGS_BUSY`, re-read and rebuild the request—never resend an old `version`. On `REVIEW_DENIED`, stop and do not retry automatically.

### Settings (`get_settings` / `update_settings`)

Patch one or more fields atomically (items marked `*` require desktop approval; verify allowed values in `get_settings`):

- **General & appearance**: `appearance` (`System` | `Dark` | `Light`), `accent` (`Green` | `Indigo` | `Violet` | `Amber` | `Windows` | `#RRGGBB`), `language` (`System` | `SimplifiedChinese` | `English`), `hide_on_blur` (bool), `shortcut`* (`AltSpace` | `CtrlSpace` | `CtrlShiftSpace` | `AltQ`), `autostart`* (bool).
- **Home layout**: `home` (`Grid` | `List` | `Minimal`), `columns` (4..7), `recent` (0..10), `frequent` (bool), `hide_favorites` (bool), `no_history`* (bool).
- **Search behavior**: `files` (bool — show indexed files in ordinary search without toggling indexing), `grouped` (bool), `smart_ranking` (bool), `match_mode` (`Strict` | `Relaxed`), `windows`* (bool), `window_scope`* (`Included` | `CurrentUser`).

### Managed apps, aliases & favorites

- **Locate targets**: Always use `list_managed_apps` (not `search_apps`) to obtain session-scoped `app_id`, `title`, `original_title`, `hidden`, `aliases` and `aliases_partial`. Re-fetch `app_id` after any flowGo restart, and disambiguate with the user if multiple apps share a name.
- **Display & visibility (`set_app_display`)**: Set `display_name` (up to 64 chars; pass `""` to restore the original name) and/or `hidden` (`true` to hide, `false` to restore—re-checks inclusion rules).
- **Ordinary aliases (`set_app_alias`)**: Set `action: "set"` + `alias` (1..32 chars, no spaces/reserved prefixes/quick-exec) to add; also pass `previous_alias` to rename; use `action: "remove"` + `alias` (without `previous_alias`) to delete. Special multi-target, quick-execution or parameter bindings are protected (`ALIAS_CONFLICT`).
- **Home favorites (`set_favorite`)**: Use `action: "add"` (optional 1-based `position`), `action: "move"` (required 1-based `position`), or `action: "remove"` (no `position`).

## Limits & error handling

- **Read-only file boundary**: File tools never create, edit, move, delete, open or launch files/apps. Use the agent's own tools with user consent for those actions.
- **Management boundary**: Management tools cannot change MCP permissions, launch/kill apps, run commands, or disclose bookmark URLs or app file paths.
- **Budgets**: List/search pages cap at 2000 items / 512 KiB; `read_file` caps at 8 MiB file / 128 KiB output; `grep` scans up to 2000 candidates / 64 MiB; `search_documents` caps at 8 MiB per document; `find_duplicates` reads up to 128 MiB.
- **Mode & error reporting**: In private mode (`PRIVATE_MODE`), app and favorite management are disabled; in portable mode (`PORTABLE_MODE`), `autostart` cannot be changed. Report errors such as `TOOL_DISABLED`, `PATH_DENIED`, `GLOBAL_SEARCH_DISABLED`, `HISTORY_DISABLED`, `INDEX_DISABLED`, `INDEX_NOT_READY`, `ALIAS_CONFLICT`, `APP_UNAVAILABLE` or `SAVE_FAILED` directly to the user instead of working around them.
