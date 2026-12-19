---
name: flowgo
description: Find files anywhere on this Windows PC through the flowGo MCP server's instant index instead of walking the disk. Use when the user asks where a file is, wants to locate, list or count files by name, extension, size or date outside the current project, look for recently changed or duplicate files, search inside documents or PDFs, look up installed apps or bookmarks, or change flowGo settings, favorites and aliases. Also use for 找文件, 文件在哪, 全盘搜索, 最近修改, 重复文件, 搜索文档内容, flowGo 设置. Prefer this over find, dir /s, Get-ChildItem -Recurse or any recursive scan.
---

# flowGo

flowGo keeps a live index of every authorized folder on this PC and serves it through the `flowgo` MCP server. A name lookup returns in tens of milliseconds, while `find`, `dir /s` or `Get-ChildItem -Recurse` must walk the disk and can take minutes. Call the `flowgo` MCP tools instead of shell commands whenever the target is outside the current project or its location is unknown.

Inside the project you are already working in, keep using the agent's built-in file, search and read tools.

## Before you start

- Only tools the user enabled in flowGo are listed. If a tool named below is missing, it is disabled. Tell the user to enable it in flowGo under Settings → MCP → Edit permissions. Do not fall back to a slow disk scan without saying so.
- Every path must sit inside an authorized root. Call `get_index_status` (or `server_diagnostics`) to see the roots when a path is rejected.
- If the `flowgo` server is not connected, tell the user to start the MCP service in flowGo and reload the client.

## Pick the tool

| Need | Tool |
|---|---|
| Find a file by name anywhere | `search_everywhere` |
| Find files under a known folder | `search_in_folder` |
| How many files match | `count` (no list) |
| Direct children of a folder | `list_folder` |
| Folder structure or total size | `get_folder_tree`, `get_folder_size` |
| Recently modified files | `search_recent`, or `index_changes` for created, renamed, moved or deleted files |
| Metadata of one path | `get_file_info` |
| Text or code content in files | `grep` with a `filter` such as `ext:rs;toml` |
| Text in Word or PDF documents, including OCR of scanned pages | `search_documents` |
| Read a text file | `read_file` with `start_line` + `max_lines`, or `tail_lines` |
| Duplicate files | `find_duplicates` |
| Installed apps or browser bookmarks by title | `search_apps`, `search_bookmarks` |
| Which drives are indexed | `list_volumes`, `get_index_status` |

## Query syntax for `pattern`

Combine terms with spaces (AND), `|` (OR), `<…>` (grouping) and `!` (NOT):

- `report*.docx`, `<*.docx | *.pdf>`: wildcards and alternatives
- `ext:pdf`, `ext:jpg;png`: extensions
- `file:`, `folder:`: only files or only folders
- `size:>100mb`, `size:1kb..2kb`: size
- `dm:today`, `dm:yesterday`, `dm:last7days`, `dm:lastweek`, `dm:2026-12-01..2026-12-15`: modified date. Use `dc:` for the created date
- `path:invoice`, `!path:node_modules`: match or exclude the full path
- `regex:^main\.rs$`: regular expression on the name
- `"Big File"`: exact phrase

Example: `ext:xlsx dm:last7days !path:Temp`.

## Work efficiently

- Ask only for what you need. Set `max_results` and use `count` first when the result set may be large.
- When a response has `truncated: true`, `partial: true` or `next_offset`, the result is incomplete. Page with `offset`, or narrow the query, before you draw conclusions.
- Use `exclude` or `!path:` to drop caches, `node_modules`, `target` and temp folders.
- `query` arguments need at least two characters.
- The index updates within about a second of a change. A file created moments ago may need a short retry.

## Change flowGo settings, favorites and aliases

1. Read first with `get_settings`, `list_managed_apps` or `list_favorites`. Each read returns a `version`.
2. Send that `version` with every write. Run with `dry_run: true` first, then show the user the `changes` before you apply them.
3. On `VERSION_CONFLICT` or `SETTINGS_BUSY`, read again and rebuild the request. Never resend an old version.
4. Shortcut, autostart, history, window search and alias changes wait up to 30 seconds for the user to approve on the desktop. Allow at least 35 seconds and tell the user to look at flowGo.
5. `REVIEW_DENIED` means the user rejected the change or let it time out. Stop and do not retry on your own.
6. `app_id` values are valid only for the current flowGo session. Look them up again after a restart, and confirm the target when several apps share a name.

## Limits

- File tools are read-only. They never move, delete, open or launch anything. Use the agent's own tools, with the user's consent, for that.
- `read_file` is for text files only. Use `search_documents` for Word and PDF content.
- In private or portable mode, some management tools are unavailable. Report the error to the user instead of working around it.
