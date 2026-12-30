# jff-mcp

Lets an AI see [jff](https://github.com/JFF-WM/jff), and use a jff of its own. It is a server for the
[Model Context Protocol](https://modelcontextprotocol.io), one program without a service or a setup file.

- **Your session is only read:** windows, monitors, stats, logs and Wayland protocols. For a screenshot you are
  asked every time.
- **It can ask to use your session.** jff shows a popup, and only your own mouse and keyboard answer it, see
  [below](#your-session).
- **The test jff** is a second jff in a window. The AI can open apps, click and type there. It is in a sandbox:
  no network, no home folder, no way to your session. Closing its window ends it.
- **The AI desktop** is the same with internet and the folders you share. It is off until you turn it on.

## Install

```
cargo install --locked --git https://github.com/JFF-WM/jff-mcp
~/.cargo/bin/jff-mcp install
```

`install` adds it to Claude Desktop, quit that completely and open it again. Any other app that takes an MCP
server only needs the path of the program. `jff-mcp check` tries it without an AI, `jff-mcp uninstall` takes it
out of Claude Desktop.

The test jff needs `bubblewrap`, using apps by name `at-spi2-core`, and screenshots of your session need `notify-send`. The AI desktop needs `passt`.

## Your session

With `jff_control` an AI asks to use your real session: to see the screen, click, type and open apps. Nothing of it
works before you say yes in the popup.

- It ends after the time in the popup, 15 minutes unless the AI asks for less or more (60 at most), when you lock
  the session, and when the AI app closes.
- A pill at the top of every screen shows that it is on. Click it or press Ctrl+Alt+Esc to stop.
- The window the AI runs in is left alone, so it cannot answer its own questions there. With the AI in a web page
  jff cannot tell which window that is.
- It uses your apps and accounts as you do, and what it reads on a page can talk it into things. The test jff is
  the safer place for what works there.

## The AI desktop

```
jff-mcp desktop on
jff-mcp share ~/Pictures/holiday
jff-mcp share --write ~/Projects/site
```

Quit the AI app and open it again after the first line. `jff-mcp desktop` shows how things are, `jff-mcp unshare`
takes a folder back, and `jff-mcp desktop off` turns it off.

- Without `--write` a folder can only be read. Hidden folders and your whole home folder cannot be shared.
- It has a home folder of its own, `~/.local/share/jff-mcp/desktop`. What it downloads and where it is logged in
  stays there. Delete it to start afresh.
- It gets to the internet and to other devices in your network, such as the router, but not to what listens on
  your computer.

A web page can talk an AI into things. Whatever is in a folder you share, or in an account you log in to there, can
be sent away, so share what you could live with losing. Look through what it wrote in a `--write` folder before you
run it.

## Tools

| Tool | |
| --- | --- |
| `jff_query` | the state of jff: windows, monitors, workspaces, stats and more |
| `jff_protocols` | the Wayland protocols it offers, also as one program sees them |
| `jff_log` | its logs, made short |
| `jff_screenshot` | a window or a monitor, or a part of it, after you allow it |
| `jff_control` | ask to use your session, or give it back |
| `jff_do` | use it, with the same steps as `jff_test_do`, and `open Firefox` |
| `jff_test_start`, `jff_test_stop` | open and close the test jff, with a config, or the AI desktop |
| `jff_test_kill` | crash it, to see what survives |
| `jff_test_do` | use its apps by name (below), and every `jff msg` request |
| `jff_test_run` | run an app or a script in it |
| `jff_test_screenshot`, `jff_test_log` | see it, and what it said |
| `jff_test_build`, `jff_test_build_status` | build jff from its source for the test, when that is in `~/Git/jff` or `$JFF_SOURCE` |

## By name

An AI does not have to guess where to click from a picture. `jff_test_do` takes steps like these:

```
look
press "Save"
fill "Full name" Ana Lima
press 12
look
```

`look` lists what is on the windows, as apps tell it to screen readers: buttons, fields and what is in them, menus,
links and words. It waits until nothing changes any more, so one call acts and sees what came of it.
The numbers stay, and a second `look` gives only what is new. `look all` gives everything, also the bars of a browser.
GTK, Qt and
Firefox do this by themselves, Chromium and Electron with `--force-renderer-accessibility`. Games and other apps that
draw everything themselves tell nothing, there is `jff_test_screenshot` for them.
