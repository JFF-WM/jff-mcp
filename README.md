# jff-mcp

Lets an AI see [jff](https://github.com/JFF-WM/jff), and use a jff of its own. It is a server for the
[Model Context Protocol](https://modelcontextprotocol.io), one program without a service or a setup file.

- **Your session is only read:** windows, monitors, stats, logs and Wayland protocols. For a screenshot you are
  asked every time.
- **The test jff** is a second jff in a window. The AI can open apps, click and type there. It is in a sandbox:
  no network, no home folder, no way to your session. Closing its window ends it.

## Install

```
cargo install --locked --git https://github.com/JFF-WM/jff-mcp
~/.cargo/bin/jff-mcp install
```

`install` adds it to Claude Desktop, quit that completely and open it again. Any other app that takes an MCP
server only needs the path of the program. `jff-mcp check` tries it without an AI, `jff-mcp uninstall` takes it
out of Claude Desktop.

The test jff needs `bubblewrap`, and screenshots of your session need `notify-send` and `grim`.

## Tools

| Tool | |
| --- | --- |
| `jff_query` | the state of jff: windows, monitors, workspaces, stats and more |
| `jff_protocols` | the Wayland protocols it offers, also as one program sees them |
| `jff_log` | its logs, made short |
| `jff_screenshot` | a window or a monitor, after you allow it |
| `jff_test_start`, `jff_test_stop` | open and close the test jff, with a config |
| `jff_test_kill` | crash it, to see what survives |
| `jff_test_do` | clicks, keys and every other `jff msg` request |
| `jff_test_run` | run an app or a script in it |
| `jff_test_screenshot`, `jff_test_log` | see it, and what it said |
| `jff_test_build`, `jff_test_build_status` | build jff from its source for the test, when that is in `~/Git/jff` or `$JFF_SOURCE` |
