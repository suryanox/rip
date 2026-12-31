# rip

A Rust TUI to browse running apps, ports and processes, and kill them. macOS.

## Demo
![Demo](demo.png)

## Install

```
brew tap suryanox/tap
brew install rip
```

## Views

- **Apps**: every running app, with all of its helper processes rolled into one row
- **Ports**: everything listening on a TCP port or bound to a UDP port
- **All processes**: the full process list

Ports belonging to other users are only visible with `sudo rip`.

## Controls

- `↑/k` `↓/j` `PgUp` `PgDn` `g` `G` - Move
- `Tab` `←/→` `1` `2` `3` - Switch view
- `/` - Search by name, command, PID or port (`:3000` for an exact port)
- `s` - Sort by memory, CPU, name or port
- `Enter/d` - Kill, then `y` to quit gracefully (SIGTERM) or `f` to force (SIGKILL)
- `r` - Refresh now (it also refreshes every 2 seconds)
- `q` - Quit

Killing includes child processes. rip refuses to kill itself or its terminal.
